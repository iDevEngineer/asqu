//! The background helper: one per computer, started at login, saving the projects the
//! person switched on with `asqu setup`.
//!
//! The list of projects is in the person's own Asqu folder (`background.json`). The
//! helper is `asqu watch --service`, started by the system:
//! - Mac: a LaunchAgent (`~/Library/LaunchAgents/dev.asqu.watch.plist`);
//! - Linux: a systemd user service (`~/.config/systemd/user/asqu-watch.service`);
//! - Windows: a shortcut in the person's Startup folder (`asqu-watch.lnk`) to the
//!   windowless `asqu-helper.exe`, no admin rights (an `asqu-watch.cmd` if that's missing).
//!
//! Only the program's own path goes into those files; project paths stay in the list.
//! The helper stops by itself once the list is empty.
//!
//! Tests and development builds never touch the real login items: unless
//! `ASQU_SERVICE_FOR_REAL=1` is set (development builds) or whenever `ASQU_NO_SERVICE=1`
//! is set (any build), the helper's file goes under the person's Asqu folder in
//! `service-test/` and the system isn't told.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The LaunchAgent's label (Mac).
pub const LABEL: &str = "dev.asqu.watch";
/// The systemd unit's name (Linux).
pub const UNIT: &str = "asqu-watch.service";
/// The Startup folder file's name (Windows): a shortcut to the windowless starter.
pub const STARTUP_FILE: &str = "asqu-watch.lnk";
/// Used instead when the windowless starter isn't installed (its window flashes at login).
pub const STARTUP_CMD: &str = "asqu-watch.cmd";

/// Whether to write the real login item and tell the system.
pub fn for_real() -> bool {
    if std::env::var("ASQU_NO_SERVICE").is_ok_and(|v| v == "1") {
        return false;
    }
    !cfg!(debug_assertions) || std::env::var("ASQU_SERVICE_FOR_REAL").is_ok_and(|v| v == "1")
}

fn list_file() -> Option<PathBuf> {
    crate::sign::home().map(|h| h.join("background.json"))
}

/// Held while the helper runs: the system frees it if the helper stops in any way, so a
/// restarted helper never takes a stale sign of life for another one.
fn run_lock_file() -> Option<PathBuf> {
    crate::sign::home().map(|h| h.join("background.lock"))
}

/// Changes the list one at a time (two `asqu setup` runs at once never lose a project).
fn with_list_lock<T>(change: impl FnOnce() -> Result<T>) -> Result<T> {
    let path = crate::sign::home().context("can't find your own Asqu folder")?.join("background.list.lock");
    fs::create_dir_all(path.parent().context("no folder for the helper's list")?)?;
    let f = fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path)?;
    f.lock()?;
    let out = change();
    let _ = f.unlock();
    out
}

fn key(root: &Path) -> String {
    root.canonicalize().unwrap_or_else(|_| root.to_path_buf()).display().to_string()
}

/// The projects the helper saves.
pub fn projects() -> Vec<PathBuf> {
    list_file()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["projects"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|p| p.as_str().map(PathBuf::from))
        .collect()
}

fn write_list(list: &[PathBuf]) -> Result<()> {
    let path = list_file().context("can't find your own Asqu folder")?;
    fs::create_dir_all(path.parent().context("no folder for the helper's list")?)?;
    let v = json!({ "projects": list.iter().map(|p| p.display().to_string()).collect::<Vec<_>>() });
    crate::store::write_file_safely(&path, serde_json::to_string_pretty(&v)?.as_bytes())
}

/// Is this project on the helper's list?
pub fn listed(root: &Path) -> bool {
    let k = key(root);
    projects().iter().any(|p| p.display().to_string() == k)
}

/// Puts the project on the list. Returns false if it already was.
pub fn add(root: &Path) -> Result<bool> {
    with_list_lock(|| add_unlocked(root))
}

fn add_unlocked(root: &Path) -> Result<bool> {
    let mut list = projects();
    let k = PathBuf::from(key(root));
    if list.contains(&k) {
        return Ok(false);
    }
    list.push(k);
    write_list(&list)?;
    Ok(true)
}

/// Takes the project off the list; removes the helper when nothing is left on it.
/// Returns whether it was on the list.
pub fn remove(root: &Path) -> Result<bool> {
    let (had, empty) = with_list_lock(|| {
        let mut list = projects();
        let k = PathBuf::from(key(root));
        let had = list.contains(&k);
        list.retain(|p| p != &k);
        if had {
            write_list(&list)?;
        }
        Ok((had, list.is_empty()))
    })?;
    if empty && installed() {
        uninstall()?;
    }
    Ok(had)
}

/// Where the helper's file is on this system.
pub fn file() -> Option<PathBuf> {
    if !for_real() {
        let name = if cfg!(target_os = "macos") {
            format!("{LABEL}.plist")
        } else if cfg!(windows) {
            STARTUP_FILE.to_string()
        } else {
            UNIT.to_string()
        };
        return crate::sign::home().map(|h| h.join("service-test").join(name));
    }
    let home = crate::platform::home_dir()?;
    if cfg!(target_os = "macos") {
        Some(home.join("Library/LaunchAgents").join(format!("{LABEL}.plist")))
    } else if cfg!(windows) {
        let appdata = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData").join("Roaming"));
        Some(appdata.join(r"Microsoft\Windows\Start Menu\Programs\Startup").join(STARTUP_FILE))
    } else {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        Some(config.join("systemd/user").join(UNIT))
    }
}

/// Is the helper set to start at login?
pub fn installed() -> bool {
    file().is_some_and(|f| f.is_file() || (cfg!(windows) && f.with_file_name(STARTUP_CMD).is_file()))
}

/// Windows: the windowless starter beside the program, if it's there.
fn windowless_starter(program: &Path) -> Option<PathBuf> {
    // Beside the program itself, never beside a link to it.
    let real = program.canonicalize().ok()?;
    let s = real.with_file_name("asqu-helper.exe");
    (cfg!(windows) && s.is_file()).then_some(s)
}

/// Windows: makes the Startup folder shortcut. PowerShell is given the paths in its
/// environment, never in the command, so no path can be read as a command.
fn make_shortcut(link: &Path, target: &Path) -> Result<()> {
    let ps = std::env::var_os("SystemRoot")
        .map(|r| PathBuf::from(r).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("powershell"));
    let out = Command::new(ps)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:ASQU_LINK); \
             $s.TargetPath = $env:ASQU_TARGET; $s.WorkingDirectory = $env:ASQU_FOLDER; \
             $s.Description = 'Asqu: saves the projects you switched on with asqu setup'; $s.Save()",
        ])
        .env("ASQU_LINK", link)
        .env("ASQU_TARGET", target)
        .env("ASQU_FOLDER", target.parent().unwrap_or(Path::new(".")))
        .stdin(std::process::Stdio::null())
        .output()
        .context("couldn't run PowerShell to make the Startup shortcut")?;
    if !out.status.success() || !link.is_file() {
        bail!("couldn't make the Startup shortcut: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// The program the helper runs: the path the person runs Asqu by, not where it happens to
/// be stored, so an update that moves the program (Homebrew keeps each version in its own
/// folder and links to the newest) doesn't break the helper.
///
/// Never a path inside a project folder (or the folder Asqu was run from): what a project
/// holds can be changed by anything working on it (a pull, a package install, an AI tool),
/// and the helper runs as the person at every login.
pub fn program() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("can't tell where the Asqu program is")?;
    let real = exe.canonicalize().unwrap_or_else(|_| exe.clone());
    // (Tests write no real login item, and run a program built inside the repository.)
    if for_real() && in_a_project(&real) {
        bail!(
            "the Asqu program here ({}) is inside a project folder, so it can't be started at login \
             (anything working on the project could change it). Install Asqu in the usual way and run setup again",
            real.display()
        );
    }
    let same = |p: &Path| p.canonicalize().is_ok_and(|c| c == real);
    let fine = |p: &Path| p.is_absolute() && same(p) && !in_a_project(p);
    // As typed: a path with a folder in it.
    if let Some(arg0) = std::env::args_os().next().map(PathBuf::from) {
        if arg0.components().count() > 1 {
            let abs = if arg0.is_absolute() { arg0 } else { std::env::current_dir()?.join(arg0) };
            if fine(&abs) {
                return Ok(abs);
            }
        }
    }
    // Found on PATH.
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path).filter(|d| d.is_absolute()) {
            let candidate = dir.join(crate::platform::exe_name());
            if fine(&candidate) {
                return Ok(candidate);
            }
        }
    }
    Ok(real)
}

/// Is this path inside the folder Asqu was run from, a project on the helper's list, or
/// any folder with an Asqu history?
fn in_a_project(p: &Path) -> bool {
    let under = |dir: &Path| dir.canonicalize().is_ok_and(|d| p.starts_with(&d)) || p.starts_with(dir);
    if std::env::current_dir().is_ok_and(|c| under(&c)) || projects().iter().any(|d| under(d)) {
        return true;
    }
    p.ancestors().skip(1).any(|d| d.join(crate::store::DIR).join("store.db").exists())
}

fn path_text(p: &Path) -> Result<String> {
    let text = p.to_str().context("the Asqu program's path isn't plain text, so the helper can't name it")?.to_string();
    if text.chars().any(char::is_control) {
        bail!("the Asqu program's path holds a line break or other control character, so the helper can't name it");
    }
    Ok(text)
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// The Mac LaunchAgent. Started at login; started again only if it stopped by failing (it
/// stops on purpose, with success, when the list is empty).
pub fn plist(program: &Path) -> Result<String> {
    let exe = xml(&path_text(program)?);
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{exe}</string>
		<string>watch</string>
		<string>--service</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
	</dict>
	<key>ThrottleInterval</key>
	<integer>60</integer>
	<key>ProcessType</key>
	<string>Background</string>
</dict>
</plist>
"#
    ))
}

/// The Linux systemd user unit. `%` and `$` are special to systemd, `"` and `\` inside
/// quotes too.
pub fn unit(program: &Path) -> Result<String> {
    let exe = path_text(program)?.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('$', "$$");
    Ok(format!(
        "[Unit]\nDescription=Asqu: saves the projects you switched on with asqu setup\n\n\
         [Service]\nType=exec\nExecStart=\"{exe}\" watch --service\nRestart=on-failure\nRestartSec=60\n\n\
         [Install]\nWantedBy=default.target\n"
    ))
}

/// The Windows Startup folder file used when the windowless starter isn't there. Windows
/// paths can't hold `"`; inside quotes the command prompt still reads `%`, so it's
/// doubled. The helper starts itself again with no window, so this file's window only
/// flashes.
pub fn startup_cmd(program: &Path) -> Result<String> {
    let text = path_text(program)?;
    if text.contains('"') {
        bail!("the Asqu program's path holds a quote mark, so the helper can't name it");
    }
    // The command prompt reads this file in the computer's old code page, not UTF-8.
    if !text.is_ascii() {
        bail!("the Asqu program's path has letters the Startup file can't hold; reinstall Asqu with its installer, which adds asqu-helper.exe");
    }
    let exe = text.replace('%', "%%");
    Ok(format!(
        "@echo off\r\nsetlocal DisableDelayedExpansion\r\nrem Asqu: saves the projects you switched on with asqu setup.\r\n\"{exe}\" watch --service\r\n"
    ))
}

/// This system's helper file for this program.
fn contents(program: &Path) -> Result<String> {
    if cfg!(target_os = "macos") {
        plist(program)
    } else if cfg!(windows) {
        startup_cmd(program)
    } else {
        unit(program)
    }
}

fn quiet(program: &str, args: &[&str]) -> Result<std::process::Output> {
    Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("couldn't run {program}"))
}

fn uid() -> Result<String> {
    let out = quiet("id", &["-u"])?;
    let uid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if uid.is_empty() || !uid.chars().all(|c| c.is_ascii_digit()) {
        bail!("couldn't tell your user number");
    }
    Ok(uid)
}

/// Writes the helper's file (or refreshes it) and starts the helper now. Returns the file.
pub fn install() -> Result<PathBuf> {
    let file = file().context("can't find your home folder for the helper's file")?;
    let program = program()?;
    if let Some(starter) = windowless_starter(&program) {
        fs::create_dir_all(file.parent().context("no folder for the helper's file")?)?;
        let _ = fs::remove_file(file.with_file_name(STARTUP_CMD));
        make_shortcut(&file, &starter)?;
        if for_real() {
            start(&file)?;
        }
        return Ok(file);
    }
    let file = if cfg!(windows) { file.with_file_name(STARTUP_CMD) } else { file };
    let text = contents(&program)?;
    fs::create_dir_all(file.parent().context("no folder for the helper's file")?)?;
    if fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
        fs::write(&file, &text).with_context(|| format!("couldn't write {}", file.display()))?;
    }
    if for_real() {
        start(&file)?;
    }
    Ok(file)
}

/// Starts the helper now (it may have stopped when its list was empty).
fn start(file: &Path) -> Result<()> {
    if cfg!(target_os = "macos") {
        let domain = format!("gui/{}", uid()?);
        // Loaded already (perhaps stopped): unload first, so the fresh file is read.
        let _ = quiet("launchctl", &["bootout", &format!("{domain}/{LABEL}")]);
        let f = file.to_str().context("the helper's file path isn't plain text")?;
        let out = quiet("launchctl", &["bootstrap", &domain, f])?;
        if !out.status.success() {
            bail!("the Mac didn't start the helper: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
    } else if cfg!(windows) {
        let mut cmd = Command::new(program()?);
        cmd.args(["watch", "--service"]).env("ASQU_HELPER_CHILD", "1").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        crate::platform::detach(&mut cmd);
        cmd.spawn().context("couldn't start the helper")?;
    } else {
        let no_systemd = || {
            anyhow::anyhow!(
                "this computer has no systemd user services (common in containers, WSL and some Linux versions), \
                 so Asqu can't start the helper at login. Keep `asqu watch` running in this project instead"
            )
        };
        if quiet("systemctl", &["--user", "daemon-reload"]).map_or(true, |o| !o.status.success()) {
            return Err(no_systemd());
        }
        let out = quiet("systemctl", &["--user", "enable", "--now", UNIT])?;
        if !out.status.success() {
            bail!("systemd didn't start the helper: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
        // Already running from before (enable --now leaves it): start it again so it reads the fresh file.
        let _ = quiet("systemctl", &["--user", "restart", UNIT]);
    }
    Ok(())
}

/// Stops the helper and removes its file.
pub fn uninstall() -> Result<()> {
    let Some(file) = file() else { return Ok(()) };
    if for_real() {
        if cfg!(target_os = "macos") {
            if let Ok(uid) = uid() {
                let _ = quiet("launchctl", &["bootout", &format!("gui/{uid}/{LABEL}")]);
            }
        } else if !cfg!(windows) {
            let _ = quiet("systemctl", &["--user", "disable", "--now", UNIT]);
        }
        // Windows: the running helper finds its list empty and stops by itself.
    }
    let mut files = vec![file.clone()];
    if cfg!(windows) {
        files.push(file.with_file_name(STARTUP_CMD));
    }
    for f in files {
        match fs::remove_file(&f) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("couldn't remove {}", f.display())),
        }
    }
    if !for_real() {
        return Ok(());
    }
    if !cfg!(target_os = "macos") && !cfg!(windows) {
        let _ = quiet("systemctl", &["--user", "daemon-reload"]);
    }
    Ok(())
}

/// Is the helper running now? (It holds its lock for as long as it runs.)
pub fn running() -> bool {
    let Some(path) = run_lock_file() else { return false };
    let Ok(f) = fs::OpenOptions::new().write(true).open(&path) else { return false };
    match f.try_lock() {
        Ok(()) => {
            let _ = f.unlock();
            false
        }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(_) => false,
    }
}

/// Waits a little for the helper to start saving this project, so the next answer is right.
pub fn wait_until_saving(root: &Path, at_most: Duration) {
    let start = std::time::Instant::now();
    while start.elapsed() < at_most && !crate::recording::watching_now(root) {
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// A project the helper can still save: its folder and history are there.
fn usable(root: &Path) -> bool {
    root.join(crate::store::DIR).join("store.db").is_file()
}

/// What the helper watches for a project: its folder, and the folders of its open Tries
/// that are Git worktrees (an AI tool's own working folder, say). Only worktrees already
/// recorded as Tries (by any Asqu command or AI hook run there): the helper never runs git.
fn folders_of(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![root.to_path_buf()];
    // Never opened (and so never started) where the history has been taken out.
    if !usable(root) {
        return out;
    }
    if let Ok(store) = crate::store::Store::open_quietly(root) {
        out.extend(store.worktree_try_folders());
    }
    out
}

/// Is the helper saving this project's open worktree Tries? Only while it really is
/// saving the project itself.
pub fn saves(root: &Path) -> bool {
    listed(root) && installed() && (running() || !for_real()) && crate::recording::watching_now(root)
}

/// Polls a listed project may be missing for (a folder briefly swapped or a disk
/// reconnecting) before it's taken off the list: about a minute.
const MISSING_POLLS: u32 = 12;

/// `asqu watch --service`: saves every project on the list as its files settle; picks up
/// projects added meanwhile, drops ones whose folder or history has gone, and returns
/// once the list is empty. `save` saves one project.
pub fn serve<F>(settle: Duration, save: F) -> Result<()>
where
    F: Fn(&Path) -> Result<()> + Send + Sync + 'static,
{
    // One helper at a time. The lock goes with the process, however it stops.
    let lock_path = run_lock_file().context("can't find your own Asqu folder")?;
    fs::create_dir_all(lock_path.parent().context("no folder for the helper's lock")?)?;
    let lock = fs::OpenOptions::new().create(true).truncate(false).write(true).open(&lock_path)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            println!("The Asqu helper is already running.");
            return Ok(());
        }
        Err(std::fs::TryLockError::Error(e)) => return Err(e).context("couldn't take the helper's lock"),
    }
    let save = Arc::new(save);
    let poll = std::env::var("ASQU_SERVICE_POLL_MS")
        .ok()
        .filter(|_| cfg!(debug_assertions))
        .and_then(|v| v.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or(Duration::from_secs(5));
    let mut running: HashMap<PathBuf, (Arc<AtomicBool>, std::thread::JoinHandle<()>)> = HashMap::new();
    let mut missing: HashMap<PathBuf, u32> = HashMap::new();
    loop {
        let list = projects();
        let (keep, absent): (Vec<PathBuf>, Vec<PathBuf>) = list.iter().cloned().partition(|p| usable(p));
        missing.retain(|p, _| absent.contains(p));
        let mut gone = Vec::new();
        for p in absent {
            let n = missing.entry(p.clone()).or_insert(0);
            *n += 1;
            if *n >= MISSING_POLLS {
                gone.push(p);
            }
        }
        if !gone.is_empty() {
            for p in &gone {
                println!("Stopped saving {}: its folder or history is gone.", p.display());
            }
            // Re-read just before writing, so a project added meanwhile isn't lost.
            let _ = with_list_lock(|| {
                let now: Vec<PathBuf> = projects().into_iter().filter(|p| !gone.contains(p)).collect();
                write_list(&now)
            });
        }
        // Every folder to watch: each project, and its open worktree Tries.
        let folders: Vec<PathBuf> = keep.iter().flat_map(|p| folders_of(p)).collect();
        // Stop the ones no longer wanted.
        let off: Vec<PathBuf> = running.keys().filter(|p| !folders.contains(p)).cloned().collect();
        for p in off {
            if let Some((stop, handle)) = running.remove(&p) {
                stop.store(true, Ordering::Relaxed);
                let _ = handle.join();
            }
        }
        if list.is_empty() {
            println!("No projects left to save; the helper stops.");
            drop(lock);
            return Ok(());
        }
        // Start the new ones (and any whose watcher ended, e.g. its folder was replaced).
        running.retain(|_, (_, h)| !h.is_finished());
        for p in folders {
            if running.contains_key(&p) {
                continue;
            }
            let stop = Arc::new(AtomicBool::new(false));
            let (s, root, save) = (stop.clone(), p.clone(), save.clone());
            let handle = std::thread::spawn(move || {
                // Changes made while nothing was watching are saved first (once a keep
                // writing into the folder is done).
                loop {
                    match save(&root) {
                        Err(e) if e.is::<crate::watch::TryLater>() && !s.load(Ordering::Relaxed) => {
                            std::thread::sleep(Duration::from_secs(1));
                        }
                        Err(e) if e.is::<crate::watch::TryLater>() => break,
                        Err(e) => {
                            eprintln!("asqu: save failed in {}: {e:#}", root.display());
                            break;
                        }
                        Ok(()) => break,
                    }
                }
                if let Err(e) = crate::watch::run_until(&root, settle, &s, || save(&root)) {
                    eprintln!("asqu: stopped watching {}: {e:#}", root.display());
                }
            });
            running.insert(p, (stop, handle));
        }
        std::thread::sleep(poll);
    }
}
