//! `asqu-helper.exe` (Windows): what the Startup folder starts at login. It has no
//! window of its own (a normal `asqu.exe` would open one), starts `asqu watch --service`
//! beside it with no window either, and ends.
//!
//! Built on every system but only shipped for Windows; elsewhere it does nothing.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let Some(asqu) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("asqu.exe"))) else {
            return;
        };
        let _ = std::process::Command::new(asqu)
            .args(["watch", "--service"])
            .env("ASQU_HELPER_CHILD", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
            .spawn();
    }
}
