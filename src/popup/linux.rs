//! Zenity displays the question. A button alone is never proof. Verification
//! is by the system fingerprint service, with no shell, caller-supplied user,
//! PATH lookup, terminal input or inherited D-Bus address.
use super::{Answer, Prompt};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn dialog() -> Command {
    let mut cmd = Command::new("/usr/bin/zenity");
    cmd.env_clear()
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::null());
    for key in [
        "DISPLAY",
        "XAUTHORITY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "LANG",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd.args(["--no-markup", "--title=Asqu", "--width=440"]);
    cmd
}

pub(crate) fn show(p: &Prompt) -> Answer {
    let result = dialog()
        .args([
            "--question",
            "--default-cancel",
            "--cancel-label=Leave separate",
            "--timeout=180",
        ])
        .arg(format!("--ok-label={}", p.action))
        .arg(format!(
            "--text={}\n\nYou’ll need your fingerprint to confirm.",
            p.message()
        ))
        .status();
    match result.as_ref().ok().and_then(|s| s.code()) {
        Some(0) => (),
        Some(1 | 5) => return Answer::Cancelled,
        _ => return Answer::Unavailable,
    }
    verify(&p.reason)
}

pub(crate) fn verify(reason: &str) -> Answer {
    let Ok(mut info) = dialog()
        .args(["--info", "--timeout=30", "--ok-label=Cancel"])
        .arg(format!("--text=Touch the fingerprint reader to confirm.\n\n{reason}"))
        .spawn()
    else {
        return Answer::Unavailable;
    };
    let result = scan_finger(&mut info).unwrap_or(Answer::Unavailable);
    let _ = info.kill();
    let _ = info.wait();
    result
}

fn scan_finger(info: &mut std::process::Child) -> std::io::Result<Answer> {
    let mut scan = Command::new("/usr/bin/fprintd-verify")
        .env_clear()
        .env("LC_ALL", "C")
        .current_dir("/")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let start = Instant::now();
    loop {
        if start.elapsed() >= Duration::from_secs(30) || !matches!(info.try_wait(), Ok(None)) {
            let _ = scan.kill();
            let _ = scan.wait();
            return Ok(Answer::Cancelled);
        }
        if scan.try_wait()?.is_some() {
            let output = scan.wait_with_output()?;
            // Do not rely on a helper's exit status alone.
            return Ok(if output.status.success() && matched(&output.stdout) {
                Answer::Verified
            } else {
                Answer::Unavailable
            });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn matched(output: &[u8]) -> bool {
    String::from_utf8_lossy(output).lines().last() == Some("Verify result: verify-match (done)")
}

#[test]
fn only_a_final_fingerprint_match_counts() {
    assert!(matched(b"Using device\nVerify result: verify-match (done)\n"));
    assert!(!matched(b"Verify result: verify-no-match (done)\n"));
    assert!(!matched(b"Verify result: verify-match (done)\nfailed\n"));
    assert!(!matched(b""));
}
