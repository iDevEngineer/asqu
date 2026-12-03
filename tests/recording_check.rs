//! The recording check and one-step setup: Asqu always says whether it is saving a project
//! by itself, and `asqu setup` switches on everything that is off.
//!
//! Every test runs in throwaway folders with its own Asqu folder, and never touches the
//! real login items (`ASQU_NO_SERVICE=1`; development builds never do anyway).

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Env {
    _t: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
}

fn env() -> Env {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("own");
    let project = t.path().join("shop");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("app.js"), "v1").unwrap();
    Env { home, project, _t: t }
}

fn cmd(dir: &Path, home: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_asqu"));
    c.args(args)
        .current_dir(dir)
        .env("ASQU_HOME", home)
        .env("ASQU_NO_SERVICE", "1")
        .env("ASQU_TEST_NOT_AI", "1")
        .env("ASQU_AUTO_BACKUP", "0")
        .env("ASQU_WATCH_FRESH_MS", "3000")
        .env("ASQU_SERVICE_POLL_MS", "200")
        .env_remove("ASQU_SERVICE_FOR_REAL")
        .env_remove("ASQU_TEST_PERSON")
        .stdin(Stdio::null());
    c
}

fn run(dir: &Path, home: &Path, args: &[&str]) -> (bool, String) {
    let o: Output = cmd(dir, home, args).output().unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
}

fn ok(dir: &Path, home: &Path, args: &[&str]) -> String {
    let (ok, out) = run(dir, home, args);
    assert!(ok, "{args:?}: {out}");
    out
}

fn line_for<'a>(out: &'a str, what: &str) -> &'a str {
    out.lines().find(|l| l.contains(what)).unwrap_or_else(|| panic!("no line for {what:?} in:\n{out}"))
}

fn helper_list(home: &Path) -> Vec<String> {
    fs::read_to_string(home.join("background.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["projects"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|p| p.as_str().map(str::to_string))
        .collect()
}

fn helper_files(home: &Path) -> Vec<String> {
    fs::read_dir(home.join("service-test"))
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// 1
#[test]
fn the_first_save_says_what_is_off_and_how_to_switch_it_on() {
    let e = env();
    fs::create_dir_all(e.project.join(".cursor")).unwrap();
    let out = ok(&e.project, &e.home, &["save", "-w", "Start"]);
    assert!(out.contains("first save here") && out.contains("Recording:"), "{out}");
    for what in ["Cursor records each request", "Note for AI tools", "Other changes are saved by themselves", "Backed up"] {
        let l = line_for(&out, what);
        assert!(l.trim_start().starts_with("off") && l.contains("Fix:"), "{l}");
    }
    assert!(out.contains("Run `asqu setup`"), "{out}");

    // A later save: one reminder line, not the whole block.
    fs::write(e.project.join("app.js"), "v2").unwrap();
    let out = ok(&e.project, &e.home, &["save"]);
    assert!(!out.contains("Recording:") && out.contains("isn't saving everything here by itself") && out.contains("asqu setup"), "{out}");
}

// 2
#[test]
fn status_shows_each_thing_off_then_one_line_when_all_is_on() {
    let e = env();
    fs::create_dir_all(e.project.join(".claude")).unwrap();
    ok(&e.project, &e.home, &["save", "-w", "Start"]);
    let out = ok(&e.project, &e.home, &["status"]);
    for what in ["Claude Code records each request", "Other changes are saved by themselves", "Backed up"] {
        assert!(line_for(&out, what).trim_start().starts_with("off"), "{out}");
    }

    // All on: hooks and note (setup), something saving (watch), a backup.
    ok(&e.project, &e.home, &["setup", "--yes", "--no-background"]);
    let backups = e.home.parent().unwrap().join("backups");
    fs::create_dir_all(&backups).unwrap();
    let linked = cmd(&e.project, &e.home, &["link", backups.to_str().unwrap()]).env("ASQU_TEST_PERSON", "1").output().unwrap();
    assert!(linked.status.success(), "{}", String::from_utf8_lossy(&linked.stderr));
    let _watch = Running(cmd(&e.project, &e.home, &["watch"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    wait_for("the watcher", || e.project.join(".asqu/watching").is_file());
    let out = ok(&e.project, &e.home, &["status"]);
    assert!(out.contains("Recording: all on") && !out.contains("  off "), "{out}");
}

// 3
#[test]
fn status_follows_the_watcher_starting_and_stopping() {
    let e = env();
    ok(&e.project, &e.home, &["save", "-w", "Start"]);
    let off = || line_for(&ok(&e.project, &e.home, &["status"]), "Other changes").trim_start().starts_with("off");
    assert!(off());
    let watch = Running(cmd(&e.project, &e.home, &["watch"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    wait_for("the watcher to say it's on", || !off());
    assert!(line_for(&ok(&e.project, &e.home, &["status"]), "Other changes").contains("running now"));
    // Stopped without a chance to clean up (like Ctrl+C or a crash): off once its note is stale.
    drop(watch);
    wait_for("status to say it's off again", off);
}

// 4
#[test]
fn setup_switches_everything_on_for_the_tools_found_here() {
    let e = env();
    fs::create_dir_all(e.project.join(".claude")).unwrap();
    fs::create_dir_all(e.project.join(".cursor")).unwrap();
    let out = ok(&e.project, &e.home, &["setup", "--yes"]);
    assert!(out.contains("Switched on recording in Claude Code") && out.contains("Switched on recording in Cursor"), "{out}");
    assert!(e.project.join(".claude/settings.local.json").is_file() && e.project.join(".cursor/hooks.json").is_file());
    assert!(fs::read_to_string(e.project.join("AGENTS.md")).unwrap().contains("asqu intent"));
    let listed = helper_list(&e.home);
    assert_eq!(listed, vec![e.project.canonicalize().unwrap().display().to_string()]);
    assert_eq!(helper_files(&e.home).len(), 1, "one helper file for this system: {:?}", helper_files(&e.home));
    assert!(out.trim_end().ends_with("Undo all of this any time with `asqu setup --remove`."), "{out}");
    assert!(out.contains("Recording:") && line_for(&out, "Cursor records").trim_start().starts_with("on"), "{out}");

    // Again: nothing more to do.
    let again = ok(&e.project, &e.home, &["setup", "--yes"]);
    assert!(again.contains("Already set up") && again.contains("Recording:"), "{again}");

    // --no-background leaves the helper alone.
    let other = e.home.parent().unwrap().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("x.txt"), "x").unwrap();
    ok(&other, &e.home, &["setup", "--yes", "--no-background"]);
    assert_eq!(helper_list(&e.home).len(), 1);
}

// 5
#[test]
fn setup_run_by_a_program_without_yes_changes_nothing() {
    let e = env();
    fs::create_dir_all(e.project.join(".claude")).unwrap();
    let (good, out) = run(&e.project, &e.home, &["setup"]);
    assert!(!good && out.contains("nothing was changed") && out.contains("run `asqu setup` yourself in a terminal"), "{out}");
    assert!(!e.project.join(".asqu").exists(), "no history was started");
    assert!(!e.project.join("AGENTS.md").exists() && !e.project.join(".claude/settings.local.json").exists());
    assert!(helper_list(&e.home).is_empty() && helper_files(&e.home).is_empty());
}

// 6
#[cfg(unix)]
#[test]
fn a_step_that_cant_write_says_so_and_the_others_still_happen() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    let claude = e.project.join(".claude");
    fs::create_dir_all(&claude).unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o555)).unwrap();
    let (good, out) = run(&e.project, &e.home, &["setup", "--yes"]);
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!good, "a step that failed fails the command: {out}");
    assert!(out.contains("Couldn't switch on recording in Claude Code") && out.contains("run `asqu setup` yourself in a terminal"), "{out}");
    assert!(fs::read_to_string(e.project.join("AGENTS.md")).unwrap().contains("asqu intent"), "the note was still written");
    assert_eq!(helper_list(&e.home).len(), 1, "the helper was still set up");
}

// 7
#[test]
fn setup_remove_and_asqu_remove_take_projects_off_and_the_last_removes_the_helper() {
    let e = env();
    let other = e.home.parent().unwrap().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("x.txt"), "x").unwrap();
    ok(&e.project, &e.home, &["setup", "--yes"]);
    ok(&other, &e.home, &["setup", "--yes"]);
    assert_eq!(helper_list(&e.home).len(), 2);

    let out = ok(&e.project, &e.home, &["setup", "--remove", "--yes"]);
    assert!(out.contains("no longer saves this project"), "{out}");
    assert_eq!(helper_list(&e.home).len(), 1);
    assert_eq!(helper_files(&e.home).len(), 1, "still needed for the other project");

    let removed = cmd(&other, &e.home, &["remove"]).env("ASQU_TEST_PERSON", "1").output().unwrap();
    let text = String::from_utf8_lossy(&removed.stdout).to_string();
    assert!(removed.status.success() && text.contains("no longer saves this folder"), "{text}");
    assert!(helper_list(&e.home).is_empty());
    assert!(helper_files(&e.home).is_empty(), "the last project gone: no helper left");
}

// 8
#[test]
fn the_helper_files_name_an_awkward_program_path_exactly() {
    use asqu::helper::{plist, startup_cmd, unit};
    let odd = Path::new("/Users/Jo O'Neil/100% & more/bin/asqu");

    let p = plist(odd).unwrap();
    assert!(p.contains("<string>/Users/Jo O&apos;Neil/100% &amp; more/bin/asqu</string>"), "{p}");
    assert!(p.contains("<string>watch</string>") && p.contains("<string>--service</string>"));
    assert!(!p.contains("& more"), "no bare & in the XML");

    let u = unit(odd).unwrap();
    assert!(u.contains("ExecStart=\"/Users/Jo O'Neil/100%% & more/bin/asqu\" watch --service"), "{u}");
    let dollar = unit(Path::new("/opt/$HOME/a\"b\\c/asqu")).unwrap();
    assert!(dollar.contains("ExecStart=\"/opt/$$HOME/a\\\"b\\\\c/asqu\" watch --service"), "{dollar}");
    assert!(u.contains("Type=exec") && u.contains("WantedBy=default.target"));

    let c = startup_cmd(Path::new(r"C:\Users\Jo O'Neil\100% & more\asqu.exe")).unwrap();
    assert!(c.contains("\"C:\\Users\\Jo O'Neil\\100%% & more\\asqu.exe\" watch --service"), "{c}");
    assert!(startup_cmd(Path::new("C:\\a\"b\\asqu.exe")).is_err(), "a quote mark can't be named safely");

    for bad in ["/a\nb/asqu", "/a\rb/asqu"] {
        assert!(plist(Path::new(bad)).is_err() && unit(Path::new(bad)).is_err() && startup_cmd(Path::new(bad)).is_err());
    }
}

// 9
#[test]
fn the_helper_saves_each_listed_project_and_stops_when_none_are_left() {
    let e = env();
    let other = e.home.parent().unwrap().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("x.txt"), "x").unwrap();
    ok(&e.project, &e.home, &["setup", "--yes"]);

    let mut helper = cmd(&e.project, &e.home, &["watch", "--service", "--settle", "1"]).stdout(Stdio::piped()).spawn().unwrap();
    let entries = |dir: &Path| ok(dir, &e.home, &["log"]).lines().filter(|l| l.starts_with('#')).count();
    wait_for("the helper to watch the project", || e.project.join(".asqu/watching").is_file());
    let before = entries(&e.project);
    fs::write(e.project.join("app.js"), "v2 by hand").unwrap();
    wait_for("the change to be saved", || entries(&e.project) > before);

    // A project added while it runs is picked up.
    ok(&other, &e.home, &["setup", "--yes"]);
    wait_for("the new project to be watched", || other.join(".asqu/watching").is_file());
    let before = entries(&other);
    fs::write(other.join("x.txt"), "y").unwrap();
    wait_for("the new project's change to be saved", || entries(&other) > before);

    // A project whose folder is gone is dropped from the list.
    let gone = e.home.parent().unwrap().join("gone");
    fs::create_dir_all(&gone).unwrap();
    fs::write(gone.join("g.txt"), "g").unwrap();
    ok(&gone, &e.home, &["setup", "--yes"]);
    fs::rename(&gone, e.home.parent().unwrap().join("moved-away")).unwrap();
    wait_for("the gone project to be dropped", || helper_list(&e.home).len() == 2);

    // Nothing left: it stops by itself.
    ok(&e.project, &e.home, &["setup", "--remove", "--yes"]);
    ok(&other, &e.home, &["setup", "--remove", "--yes"]);
    let start = Instant::now();
    loop {
        if let Some(status) = helper.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "the helper didn't stop");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!e.project.join(".asqu/watching").exists(), "a helper that stops cleanly takes its note away");
}

#[test]
fn a_second_helper_doesnt_start_while_one_runs() {
    let e = env();
    ok(&e.project, &e.home, &["setup", "--yes"]);
    let _first = Running(cmd(&e.project, &e.home, &["watch", "--service"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    wait_for("the first helper", || e.project.join(".asqu/watching").is_file());
    let out = ok(&e.project, &e.home, &["watch", "--service"]);
    assert!(out.contains("already running"), "{out}");
}

// 10
#[test]
fn ai_tools_and_brief_json_carry_recording_and_keep_their_other_fields() {
    let e = env();
    fs::create_dir_all(e.project.join(".cursor")).unwrap();
    ok(&e.project, &e.home, &["save", "-w", "Start"]);
    let parse = |s: String| -> Value { serde_json::from_str(&s).unwrap() };

    let brief = parse(ok(&e.project, &e.home, &["brief", "--json"]));
    assert_eq!(brief["linked"], false);
    assert!(brief["note"].is_string());
    let rec = &brief["recording"];
    assert_eq!(rec["all_on"], false);
    assert_eq!(rec["saving_by_itself"], false);
    let cursor = rec["items"].as_array().unwrap().iter().find(|i| i["key"] == "hooks:cursor").unwrap();
    assert_eq!(cursor["on"], false);
    assert_eq!(cursor["fix"], "asqu setup");

    let status = parse(ok(&e.project, &e.home, &["call", "asqu_status"]));
    for field in ["added", "modified", "deleted"] {
        assert!(status[field].is_array(), "{status}");
    }
    assert!(status["recording"]["items"].is_array());

    let brief = parse(ok(&e.project, &e.home, &["call", "asqu_brief"]));
    assert_eq!(brief["linked"], false);
    assert!(brief["recording"]["items"].is_array());
}

// 11
#[test]
fn a_note_in_claude_local_md_counts_and_setup_remove_takes_it_out() {
    let e = env();
    fs::write(e.project.join("CLAUDE.md"), "# Team rules\n").unwrap();
    ok(&e.project, &e.home, &["setup", "--yes", "--no-background"]);
    let out = ok(&e.project, &e.home, &["status"]);
    assert!(line_for(&out, "Claude Code sees the note").trim_start().starts_with("off"), "{out}");

    // An AI tool copied the note into CLAUDE.local.md by itself.
    let agents = fs::read_to_string(e.project.join("AGENTS.md")).unwrap();
    fs::write(e.project.join("CLAUDE.local.md"), format!("# Mine\n\n{agents}")).unwrap();
    let out = ok(&e.project, &e.home, &["status"]);
    assert!(!out.contains("Claude Code sees the note"), "counted as visible: {out}");

    ok(&e.project, &e.home, &["setup", "--remove", "--yes"]);
    assert_eq!(fs::read_to_string(e.project.join("CLAUDE.local.md")).unwrap(), "# Mine\n");
    assert_eq!(fs::read_to_string(e.project.join("CLAUDE.md")).unwrap(), "# Team rules\n", "CLAUDE.md never changed");
}

#[test]
fn setup_remove_run_by_a_program_without_yes_changes_nothing() {
    let e = env();
    ok(&e.project, &e.home, &["setup", "--yes"]);
    let (good, out) = run(&e.project, &e.home, &["setup", "--remove"]);
    assert!(!good && out.contains("nothing was changed") && out.contains("asqu setup --remove"), "{out}");
    assert!(fs::read_to_string(e.project.join("AGENTS.md")).unwrap().contains("asqu intent"));
    assert_eq!(helper_list(&e.home).len(), 1);
}

#[test]
fn a_link_planted_at_the_watching_note_is_never_written_through() {
    let e = env();
    ok(&e.project, &e.home, &["save", "-w", "Start"]);
    let victim = e.home.parent().unwrap().join("victim.txt");
    fs::write(&victim, "precious").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&victim, e.project.join(".asqu/watching")).unwrap();
    #[cfg(windows)]
    if std::os::windows::fs::symlink_file(&victim, e.project.join(".asqu/watching")).is_err() {
        return; // making links needs Developer Mode on Windows
    }
    // Refused like any other planted link in the history folder...
    let (good, out) = run(&e.project, &e.home, &["status"]);
    assert!(!good && out.contains("is a link"), "{out}");
    // ...and the watcher's own writes replace a link, never follow it.
    asqu::recording::touch_marker(&e.project);
    assert_eq!(fs::read_to_string(&victim).unwrap(), "precious");
}

#[test]
fn a_helper_started_again_right_after_being_stopped_runs() {
    let e = env();
    ok(&e.project, &e.home, &["setup", "--yes"]);
    let first = Running(cmd(&e.project, &e.home, &["watch", "--service"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    wait_for("the first helper", || e.project.join(".asqu/watching").is_file());
    drop(first); // stopped with no chance to tidy up, as a restart by the system does
    let mut second = cmd(&e.project, &e.home, &["watch", "--service"]).stdout(Stdio::piped()).spawn().unwrap();
    std::thread::sleep(Duration::from_secs(2));
    assert!(second.try_wait().unwrap().is_none(), "the new helper keeps running");
    let _ = second.kill();
    let _ = second.wait();
}

#[test]
fn asqu_remove_while_the_helper_runs_doesnt_start_a_new_history() {
    let e = env();
    ok(&e.project, &e.home, &["setup", "--yes"]);
    let _helper = Running(
        cmd(&e.project, &e.home, &["watch", "--service", "--settle", "1"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap(),
    );
    wait_for("the helper", || e.project.join(".asqu/watching").is_file());
    let removed = cmd(&e.project, &e.home, &["remove"]).env("ASQU_TEST_PERSON", "1").output().unwrap();
    assert!(removed.status.success(), "{}", String::from_utf8_lossy(&removed.stderr));
    fs::write(e.project.join("app.js"), "edited after remove").unwrap();
    std::thread::sleep(Duration::from_secs(3));
    assert!(!e.project.join(".asqu/store.db").exists(), "no new history was started");
}

#[test]
fn a_folder_with_no_history_still_says_whether_it_is_recorded() {
    let e = env();
    let parse = |s: String| -> Value { serde_json::from_str(&s).unwrap() };
    for args in [&["brief", "--json"][..], &["call", "asqu_brief"], &["call", "asqu_status"]] {
        let v = parse(ok(&e.project, &e.home, args));
        assert_eq!(v["history"], false, "{args:?}: {v}");
        assert!(v["recording"]["items"].is_array(), "{args:?}: {v}");
    }
    assert!(!e.project.join(".asqu").exists(), "looking never starts a history");
}

#[test]
fn the_save_reminder_reads_as_a_plain_sentence() {
    let e = env();
    fs::create_dir_all(e.project.join(".cursor")).unwrap();
    ok(&e.project, &e.home, &["save", "-w", "Start"]);
    fs::write(e.project.join("app.js"), "v2").unwrap();
    let out = ok(&e.project, &e.home, &["save"]);
    let line = line_for(&out, "isn't saving everything");
    assert!(line.contains("Off: Cursor's hooks, the note for AI tools, saving other changes."), "{line}");
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

fn project_with_a_worktree(e: &Env) -> PathBuf {
    fs::write(e.project.join(".gitignore"), ".claude/\n").unwrap();
    git(&e.project, &["init", "-q"]);
    git(&e.project, &["add", "."]);
    git(&e.project, &["commit", "-qm", "start"]);
    ok(&e.project, &e.home, &["save", "-w", "Start"]);
    git(&e.project, &["worktree", "add", "-q", ".claude/worktrees/fast", "-b", "fast"]);
    e.project.join(".claude/worktrees/fast")
}

// Until worktrees can be read in a way links can't redirect, the helper (which runs outside
// any AI tool's sandbox) leaves them alone, and the worktree says plainly how it's saved.
#[test]
fn the_helper_leaves_worktrees_alone_and_the_worktree_says_how_its_saved() {
    let e = env();
    let wt = project_with_a_worktree(&e);
    ok(&e.project, &e.home, &["setup", "--yes"]);
    fs::write(wt.join("app.js"), "v2 in the worktree").unwrap();
    let out = ok(&wt, &e.home, &["status"]);
    assert!(out.contains("saved when an AI tool with Asqu's hooks finishes a request"), "{out}");
    assert!(out.contains("The background helper saves only the main project"), "{out}");

    let db = rusqlite::Connection::open(e.project.join(".asqu/store.db")).unwrap();
    let try_edits = || -> i64 { db.query_row("SELECT COUNT(*) FROM edits WHERE try_id IS NOT NULL", [], |r| r.get(0)).unwrap() };
    let before = try_edits();
    let _helper = Running(
        cmd(&e.project, &e.home, &["watch", "--service", "--settle", "1"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap(),
    );
    wait_for("the helper", || e.project.join(".asqu/watching").is_file());
    std::thread::sleep(Duration::from_millis(800));
    fs::write(wt.join("app.js"), "v3 in the worktree").unwrap();
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(try_edits(), before, "the helper must not save a worktree on its own");
    assert!(!wt.join(".asqu").exists(), "a worktree never gets a history of its own");

    // The AI tools say the same: saving by itself is off in a worktree, whatever the main project says.
    for tool in ["asqu_status", "asqu_brief"] {
        let v: Value = serde_json::from_str(&ok(&wt, &e.home, &["call", tool])).unwrap();
        assert_eq!(v["recording"]["saving_by_itself"], false, "{tool}: {v}");
    }

    // `asqu save` there still records it, and says how the folder is saved.
    let out = ok(&wt, &e.home, &["save", "-w", "Worktree edit"]);
    assert!(out.contains("Saved Try") && out.contains("Recording:"), "{out}");
}

// Two saves of one Try at once (an AI tool's hook and `asqu save`) record each edit once.
#[test]
fn two_saves_of_a_try_at_once_record_the_edit_once() {
    let e = env();
    let wt = project_with_a_worktree(&e);
    ok(&wt, &e.home, &["save", "-w", "Start the Try"]);
    fs::write(wt.join("g.txt"), "an edit").unwrap();
    // Hold the history's write lock, so both saves start before either can finish.
    let db = rusqlite::Connection::open(e.project.join(".asqu/store.db")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let a = cmd(&wt, &e.home, &["save", "-w", "by the hook"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let b = cmd(&wt, &e.home, &["save", "-w", "by hand"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    db.execute_batch("COMMIT").unwrap();
    for mut c in [a, b] {
        assert!(c.wait().unwrap().success());
    }
    let n: i64 = db.query_row("SELECT COUNT(*) FROM edits WHERE path = 'g.txt'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1, "the same edit was recorded {n} times");
}

// An AI tool can't set Asqu up (or take it out), even with --yes.
#[test]
fn an_ai_tool_cant_run_setup_even_with_yes() {
    let e = env();
    ok(&e.project, &e.home, &["save", "-w", "Start"]);
    for args in [&["setup", "--yes"][..], &["setup", "--remove", "--yes"]] {
        let out = cmd(&e.project, &e.home, args).env_remove("ASQU_TEST_NOT_AI").env("CLAUDECODE", "1").output().unwrap();
        let text = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(!out.status.success() && text.contains("run by Claude Code") && text.contains("nothing was changed"), "{text}");
    }
    assert!(!e.project.join("AGENTS.md").exists(), "nothing may change");
    assert!(!e.home.join("background.json").exists(), "the helper's list may not change");
}

#[test]
fn a_settings_file_asqu_cant_read_gets_a_fix_that_works() {
    let e = env();
    fs::create_dir_all(e.project.join(".cursor")).unwrap();
    fs::write(e.project.join(".cursor/hooks.json"), "{ not json").unwrap();
    ok(&e.project, &e.home, &["save", "-w", "Start"]);
    let out = ok(&e.project, &e.home, &["status"]);
    let l = line_for(&out, "Cursor records");
    assert!(l.contains("repair or move .cursor/hooks.json yourself"), "{l}");
}
