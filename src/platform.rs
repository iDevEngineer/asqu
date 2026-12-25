//! The few things that differ between Mac, Linux and Windows, in one place.

use std::path::PathBuf;
use std::process::Command;

/// The person's home folder.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|h| !h.is_empty()))
        .map(PathBuf::from)
}

/// The person's login name, for "who made this change".
pub fn user_name() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "unknown".into())
}

/// The computer's name as people know it, e.g. "Scott's MacBook" (best effort).
pub fn computer_name() -> String {
    let from = |program: &str, args: &[&str]| {
        Command::new(program)
            .args(args)
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let name = if cfg!(windows) {
        std::env::var("COMPUTERNAME").ok()
    } else if cfg!(target_os = "macos") {
        from("scutil", &["--get", "ComputerName"]).or_else(|| from("hostname", &[]))
    } else {
        from("hostname", &[])
    };
    name.filter(|n| !n.is_empty()).unwrap_or_else(|| "this computer".into())
}

/// Opens a web address in the person's browser (best effort, quietly).
pub fn open_url(url: &str) {
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(url);
        c
    } else if cfg!(windows) {
        // Not `cmd /c start`, which would read `&` and `^` in the address as commands.
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler").arg(url);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    // On Linux the opener can stay running for as long as the browser it started does:
    // never wait for it there.
    if cfg!(any(target_os = "macos", windows)) {
        let _ = cmd.status();
    } else {
        let _ = cmd.stdin(std::process::Stdio::null()).spawn();
    }
}

/// Lets a background process carry on on its own: not stopped by Ctrl+C in the
/// terminal, and on Windows without flashing a window.
pub fn detach(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
}

/// A command line run by the system's shell (`sh -c` or `cmd /C`), e.g. a project's check.
pub fn shell(command_line: &str) -> Command {
    if cfg!(windows) {
        let mut c = Command::new("cmd");
        // Hand the line over exactly as written. The usual way of passing it would put a
        // backslash before every quote mark, which the command prompt doesn't understand,
        // so a command with a quoted path would fail. `/S` with one pair of outer quotes
        // makes it take everything between them as it is.
        c.arg("/S").arg("/C");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.raw_arg(format!("\"{command_line}\""));
        }
        #[cfg(not(windows))]
        c.arg(command_line);
        c
    } else {
        let mut c = Command::new("sh");
        c.arg("-c").arg(command_line);
        c
    }
}

/// Where to send output nobody needs.
pub fn null_device() -> &'static str {
    if cfg!(windows) {
        "NUL"
    } else {
        "/dev/null"
    }
}

/// The program's file name: `asqu` or `asqu.exe`.
pub fn exe_name() -> &'static str {
    if cfg!(windows) {
        "asqu.exe"
    } else {
        "asqu"
    }
}

/// True if a program of this name is in one of the folders on the PATH.
pub fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|all| std::env::split_paths(&all).any(|dir| dir.join(program).is_file()))
}

// HTTP integration tests run their own server on a dedicated thread.
// Only Rust test code can install a stand-in. There is no HTTP, CLI or
// environment option for supplying the result of a browser or popup decision.
#[cfg(all(debug_assertions, feature = "integration-fixtures"))]
std::thread_local! {
    static TEST_DEVICE: std::cell::Cell<Option<fn(&str) -> anyhow::Result<()>>> = const { std::cell::Cell::new(None) };
}

#[cfg(all(debug_assertions, feature = "integration-fixtures"))]
#[doc(hidden)]
pub fn set_test_device(check: fn(&str) -> anyhow::Result<()>) {
    TEST_DEVICE.with(|slot| slot.set(Some(check)));
}

/// A session secret or a terminal answer is insufficient. Have the operating
/// system identify the person again, naming the actual action and project.
pub fn verify_decision(root: &std::path::Path, action: &str) -> anyhow::Result<()> {
    use crate::popup::Answer;
    let reason = format!("{action}  ({})", root.display());
    if reason.chars().count() > 1024 || reason.chars().any(|c| c.is_control() || crate::describe::is_hidden(c)) {
        anyhow::bail!("Asqu can’t show the full decision safely. Nothing was approved.");
    }
    #[cfg(all(debug_assertions, feature = "integration-fixtures"))]
    if let Some(check) = TEST_DEVICE.with(|slot| slot.get()) {
        return check(&reason);
    }
    match crate::popup::verify(&reason) {
        Answer::Verified => Ok(()),
        Answer::Cancelled => anyhow::bail!("Verification cancelled. Nothing was approved."),
        Answer::Unavailable => anyhow::bail!("Device verification is unavailable. Nothing was approved."),
    }
}

/// Asks the person at the keyboard, then verifies their decision on the device.
/// Protecting against software able to replace Asqu or rewrite its data still
/// requires OS isolation, such as a separate account or sandbox.
pub fn person_confirms(question: &str) -> anyhow::Result<bool> {
    use std::io::{BufRead, IsTerminal, Write};
    #[cfg(all(debug_assertions, feature = "integration-fixtures"))]
    if TEST_DEVICE.with(|slot| slot.get().is_some()) {
        verify_decision(&std::env::current_dir()?, question)?;
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        anyhow::bail!(
            "only the person can do this, so it has to be run by you in a terminal \
             (or done in the Asqu view: asqu open). An AI or script can't confirm it."
        );
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    if !matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        return Ok(false);
    }
    let cwd = std::env::current_dir()?;
    let root = crate::Store::find_root(&cwd).unwrap_or(cwd);
    verify_decision(&root, question)?;
    Ok(true)
}

/// The AI tool running Asqu, by the sign each one leaves in its programs' surroundings, when
/// no person is at a terminal. Used to refuse what only the person may do (setting Asqu up
/// or taking it out), even when the AI passes `--yes`. Like `person_confirms`, it stops
/// mistakes and instructions hidden in a project, not a program set on cheating.
pub fn ai_tool_running() -> Option<&'static str> {
    use std::io::IsTerminal;
    // Tests run inside AI tools too: development builds can say they're the person's script.
    if cfg!(debug_assertions) && std::env::var("ASQU_TEST_NOT_AI").is_ok_and(|v| v == "1") {
        return None;
    }
    if std::io::stdin().is_terminal() {
        return None;
    }
    const SIGNS: [(&str, &str); 6] = [
        ("CLAUDECODE", "Claude Code"),
        ("CLAUDE_CODE_ENTRYPOINT", "Claude Code"),
        ("CURSOR_AGENT", "Cursor"),
        ("CODEX_SANDBOX", "Codex"),
        ("CODEX_THREAD_ID", "Codex"),
        ("GEMINI_CLI", "Gemini CLI"),
    ];
    SIGNS.iter().find(|(var, _)| std::env::var_os(var).is_some_and(|v| !v.is_empty())).map(|(_, name)| *name)
}

/// A small file read by its path, at most `max` bytes: `None` if it isn't an ordinary
/// file (a link, a pipe or a device is never followed or waited on) or is bigger.
pub fn read_small_file(path: &std::path::Path, max: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    // Windows has no "don't follow" flag here: a link there is refused by looking first.
    #[cfg(not(unix))]
    if std::fs::symlink_metadata(path).ok()?.file_type().is_symlink() {
        return None;
    }
    let file = opts.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    let mut data = Vec::new();
    file.take(max + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= max).then_some(data)
}

/// A path as other programs expect it. Windows' long form (`\\?\C:\...`) is exact, but
/// the command prompt and many tools can't use it, so it's shortened to `C:\...` when
/// handing a path to a project's own commands. Other paths are left as they are.
pub fn plain_path(path: &std::path::Path) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}
