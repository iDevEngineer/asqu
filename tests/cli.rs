//! Runs the real `asqu` program, the way a person would.

use std::fs;
use std::path::Path;
use std::process::Command;

fn asqu(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_asqu")).args(args).current_dir(dir).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    (out.status.success(), text)
}

#[test]
fn dry_run_never_changes_files_wherever_the_flag_goes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("signup.js"), "4 steps").unwrap();
    asqu(root, &["save", "-w", "Start"]);
    fs::write(root.join("signup.js"), "2 steps").unwrap();
    asqu(root, &["save", "-w", "Make signup faster"]);

    let (ok, out) = asqu(root, &["back", "before", "the", "signup", "change", "--dry-run"]);
    assert!(ok, "{out}");
    assert!(out.contains("would"), "{out}");
    let (_, out2) = asqu(root, &["back", "--dry-run", "#1"]);
    assert!(out2.contains("would"), "{out2}");
    let (_, out3) = asqu(root, &["undo", "--dry-run"]);
    assert!(out3.contains("would"), "{out3}");
    assert_eq!(fs::read_to_string(root.join("signup.js")).unwrap(), "2 steps");
}

#[test]
fn back_then_undo_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("a.txt"), "one").unwrap();
    asqu(root, &["save", "-w", "first"]);
    fs::write(root.join("a.txt"), "two").unwrap();
    asqu(root, &["save", "-w", "second"]);

    let (ok, out) = asqu(root, &["back", "#1"]);
    assert!(ok, "{out}");
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "one");
    let (ok, out) = asqu(root, &["undo"]);
    assert!(ok, "{out}");
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "two");
    assert!(asqu(root, &["verify"]).1.contains("intact"));
}

#[test]
fn clear_messages_when_nothing_matches() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), "x").unwrap();
    asqu(dir.path(), &["save"]);
    let (ok, out) = asqu(dir.path(), &["back", "3", "weeks", "ago"]);
    assert!(!ok);
    assert!(out.contains("Nothing was saved as far back"), "{out}");
    let (ok, out) = asqu(dir.path(), &["undo"]);
    assert!(!ok);
    assert!(out.contains("nothing earlier"), "{out}");
}

/// macOS's built-in `sh` (bash 3.2), with normal UTF-8 language settings, reads a
/// non-ASCII character straight after `$name` as part of the variable name. Keep every
/// shell script people run plain ASCII.
#[test]
fn shell_scripts_are_plain_ascii() {
    let root = env!("CARGO_MANIFEST_DIR");
    for s in ["install.sh", "demo.sh", "scripts/release.sh", "scripts/brew-formula.sh", "scripts/brew.sh"] {
        let text = fs::read(format!("{root}/{s}")).unwrap();
        let bad: Vec<usize> = text.iter().enumerate().filter(|(_, b)| **b > 0x7f).map(|(i, _)| i).collect();
        assert!(bad.is_empty(), "{s} has non-ASCII bytes at {bad:?}");
    }
}

#[test]
fn install_script_runs_under_macos_sh_with_utf8_settings() {
    if !std::path::Path::new("/bin/sh").exists() {
        return;
    }
    // Point it at a folder with no downloads: it must fail cleanly at the download step,
    // not crash earlier on a variable-name mix-up.
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new("/bin/sh")
        .arg(format!("{}/install.sh", env!("CARGO_MANIFEST_DIR")))
        .env("LANG", "en_US.UTF-8")
        .env("LC_ALL", "en_US.UTF-8")
        .env("ASQU_DOWNLOAD_BASE", format!("file://{}/none", dir.path().display()))
        .env("ASQU_INSTALL_DIR", dir.path().join("bin"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr).to_string() + &String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Downloading Asqu for"), "{text}");
    assert!(!text.contains("unbound variable"), "{text}");
    assert!(text.contains("couldn't download"), "{text}");
}

#[test]
fn an_ai_cant_approve_or_link_backups_from_the_command_line() {
    // Like an AI's tool call: no terminal, no person at the keyboard.
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.js"), "v1").unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_asqu"))
            .args(args)
            .current_dir(dir.path())
            .env("ASQU_HOME", home.path())
            .env("ASQU_TEST_PERSON", "1") // even the old test shortcut must be ignored
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr))
    };
    std::fs::write(dir.path().join("old.txt"), "x").unwrap();
    assert!(run(&["save"]).0);
    // A high-risk Try (it removes a file): approving it needs the person.
    assert!(run(&["try", "start", "risky"]).0);
    std::fs::remove_file(dir.path().join(".asqu/tries/risky/old.txt")).unwrap();
    let (ok, out) = run(&["try", "keep", "risky"]);
    assert!(!ok && out.contains("removes") && out.contains("asqu_try_ask") && out.contains("recommend"), "{out}");
    assert!(!out.contains("--yes"), "{out}");
    let (ok, out) = run(&["try", "keep", "risky", "--yes"]);
    assert!(!ok && out.contains("only the person can do this"), "{out}");
    assert!(dir.path().join("old.txt").exists(), "nothing kept");
    // A check command the person hasn't allowed: allowing it needs the person too.
    std::fs::write(dir.path().join("asqu.toml"), "check = \"echo ok\"\n").unwrap();
    assert!(run(&["save"]).0);
    assert!(run(&["try", "start", "checked"]).0);
    std::fs::write(dir.path().join(".asqu/tries/checked/app.js"), "v2").unwrap();
    let (ok, out) = run(&["try", "keep", "checked", "--trust-check"]);
    assert!(!ok && out.contains("only the person can do this"), "{out}");
    let place = home.path().join("elsewhere");
    let (ok, out) = run(&["link", place.to_str().unwrap()]);
    assert!(!ok && out.contains("only the person can do this"), "{out}");
    let (ok, out) = run(&["link", "--all", place.to_str().unwrap()]);
    assert!(!ok && out.contains("only the person can do this"), "{out}");

    assert!(!place.exists(), "even creating the destination waits for verification");

    // A project the person took out of a shared place can't be put back by an AI either.
    std::fs::create_dir_all(&place).unwrap();
    std::fs::write(
        home.path().join("backups.json"),
        serde_json::json!({
            "*": [{ "folder": place.canonicalize().unwrap() }],
            format!("skip:{}", dir.path().canonicalize().unwrap().display()): [{ "folder": place.canonicalize().unwrap() }],
        })
        .to_string(),
    )
    .unwrap();
    let (ok, out) = run(&["link", "--all", place.to_str().unwrap()]);
    assert!(!ok && out.contains("only the person can do this"), "{out}");
    assert!(run(&["link"]).1.contains("isn't backed up anywhere"));
    assert!(!place.join("app").exists() && std::fs::read_dir(&place).map(|mut d| d.next().is_none()).unwrap_or(true));
}

#[test]
fn a_blocked_keep_guides_the_ai_without_giving_it_permission() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_asqu"))
            .args(args)
            .current_dir(root)
            .env("ASQU_HOME", home.path())
            .env("ASQU_AUTO_UPDATE", "0")
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8(out.stdout).unwrap())
    };
    // The name of the check alone can't tell the AI what this Try would run.
    fs::write(root.join("package.json"), r#"{"scripts":{"test":"echo original"}}"#).unwrap();
    assert!(run(&["try", "start", "redesign"]).0);
    let changed = r#"{"scripts":{"test":"echo changed"}}"#;
    fs::write(root.join(".asqu/tries/redesign/package.json"), changed).unwrap();
    let (ok, out) = run(&["try", "keep", "redesign"]);
    assert!(!ok && out.contains("npm test --silent"), "{out}");
    let (ok, json) = run(&["call", "asqu_try_keep", r#"{"name":"redesign","trust_check":true,"skip_check":true}"#]);
    assert!(ok, "{json}");
    let result: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(result["reason"], "check_needs_trust");
    assert_eq!(result["command"], "npm test --silent");
    assert!(result["fingerprint"].is_string());
    for message in [out.as_str(), result["next"].as_str().unwrap()] {
        for word in ["redesign", "scripts", "without running", "recommend", "for this run only", "asqu_try_ask", "popup", "Only the person", "Wait"] {
            assert!(message.contains(word), "missing {word} in {message}");
        }
        assert!(message.contains(result["fingerprint"].as_str().unwrap()));
        assert!(message.find("asqu_try_recommend").unwrap() < message.find("asqu_try_ask").unwrap());
        assert!(!message.contains("--trust-check") && !message.contains("--no-check"), "{message}");
    }
    let advice = serde_json::json!({
        "name":"redesign", "fingerprint":result["fingerprint"], "question":"check",
        "choice":"leave_separate", "why":"The change replaces the tests. I can’t verify what the new check does."
    });
    let (ok, json) = run(&["call", "asqu_try_recommend", &advice.to_string()]);
    assert!(ok, "{json}");
    let saved: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(saved["recorded"] == true && saved["kept"] == false);
    assert!(saved["next"].as_str().unwrap().contains("asqu_try_ask"));
    let mut request = serde_json::json!({"name":"redesign","fingerprint":result["fingerprint"]});
    for key in ["approve", "trust_check", "skip_check", "confirmed", "answer", "dialog", "verified"] {
        let mut forged = request.clone();
        forged[key] = true.into();
        let (ok, response) = run(&["call", "asqu_try_ask", &forged.to_string()]);
        assert!(!ok && response.contains("only the person"), "{response}");
    }
    request["fingerprint"] = "a".repeat(64).into();
    let (ok, response) = run(&["call", "asqu_try_ask", &request.to_string()]);
    assert!(ok && response.contains("review_changed"), "{response}");
    assert!(!home.path().join("trusted_checks").exists());
    assert!(fs::read_to_string(root.join("package.json")).unwrap().contains("original"));
}

#[test]
fn a_clash_is_asked_about_and_answered_per_file_from_the_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let odd = "a$(touch pwned).js"; // a name an AI could pick
    fs::write(root.join(odd), "one\ntwo\nthree\n").unwrap();
    asqu(root, &["save", "-w", "Start"]);
    asqu(root, &["try", "start", "t"]);
    fs::write(root.join(".asqu/tries/t").join(odd), "one\nTRY \x1b]0;owned\x07\nthree\n").unwrap();
    fs::write(root.join(odd), "one\nMAIN\nthree\n").unwrap();

    let (ok, out) = asqu(root, &["try", "keep", "t"]);
    assert!(!ok);
    assert!(out.contains("Around line 2, the main project now has:") && out.contains("| MAIN"), "{out}");
    assert!(!out.contains('\x1b') && !out.contains('\x07'), "control codes never reach the terminal");
    assert!(out.contains("--take try:'a$(touch pwned).js'"), "pasting the suggestion runs nothing: {out}");

    let (ok, out) = asqu(root, &["try", "keep", "t", "--take", &format!("main:{odd}")]);
    assert!(ok, "{out}");
    assert_eq!(fs::read_to_string(root.join(odd)).unwrap(), "one\nMAIN\nthree\n");
    assert!(!root.join("pwned").exists());
}

#[test]
fn several_tries_are_started_and_compared_from_the_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("app.txt"), "v1\n").unwrap();
    asqu(root, &["save", "-w", "Start"]);
    let (ok, out) = asqu(root, &["try", "start", "a", "b", "--why", "Make it better"]);
    assert!(ok && out.contains("asqu try compare"), "{out}");
    fs::write(root.join(".asqu/tries/b/app.txt"), "v2\n").unwrap();
    let (ok, out) = asqu(root, &["try", "compare", "--no-check"]);
    assert!(ok, "{out}");
    assert!(out.contains("Suggested: b"), "{out}");
    let (ok, out) = asqu(root, &["tidy", "--dry-run"]);
    assert!(ok && out.contains("Every Timeline entry is kept"), "{out}");
}

/// Runs `asqu` as someone whose home folder is `home`.
fn asqu_at_home(dir: &Path, home: &Path, args: &[&str], input: Option<&str>) -> (bool, String) {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_asqu"))
        .args(args)
        .current_dir(dir)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("ASQU_HOME", home.join(".asqu-settings"))
        .env("ASQU_AUTO_UPDATE", "0")
        .env("ASQU_AUTO_BACKUP", "0")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.unwrap_or("").as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr))
}

#[test]
fn the_home_folder_is_never_recorded_as_a_project() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("users").join("scott");
    fs::create_dir_all(home.join("Documents")).unwrap();
    fs::write(home.join("notes.txt"), "mine").unwrap();
    // In the home folder, and in the folder that holds it: refused, and nothing is made.
    for dir in [&home, &t.path().join("users")] {
        for args in [&["save", "-w", "Start"][..], &["setup"], &["status"]] {
            let (ok, out) = asqu_at_home(dir, &home, args, None);
            assert!(!ok && out.contains("not a project") && out.contains("Go into a project's folder"), "{args:?}: {out}");
        }
        assert!(!dir.join(".asqu").exists());
    }
    // An AI tool started there is left alone: nothing is recorded and nothing is said.
    let (ok, out) = asqu_at_home(&home, &home, &["event", "edit", "--ai", "Any AI"], Some("{}"));
    assert!(ok && out.trim().is_empty(), "{out}");
    assert!(!home.join(".asqu").exists());
    // A folder inside it that isn't a project of anything else is one.
    let (ok, out) = asqu_at_home(&home.join("Documents"), &home, &["save", "-w", "Start"], None);
    assert!(ok, "{out}");
    assert!(home.join("Documents/.asqu/store.db").is_file());
}

#[test]
fn a_history_once_started_in_the_home_folder_is_no_longer_used() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("users").join("scott");
    let project = home.join("code").join("shop");
    fs::create_dir_all(&project).unwrap();
    fs::write(home.join("notes.txt"), "mine").unwrap();
    fs::write(project.join("app.js"), "one").unwrap();
    // As an earlier version did: a history for the whole home folder. (Made here by
    // running Asqu as someone whose home is elsewhere.)
    let (ok, out) = asqu_at_home(&home, &t.path().join("elsewhere"), &["save", "-w", "Start"], None);
    assert!(ok, "{out}");
    let before = fs::read(home.join(".asqu/store.db")).unwrap();

    // There, Asqu says what happened and how to remove it, and changes nothing.
    let (ok, out) = asqu_at_home(&home, &home, &["status"], None);
    assert!(!ok && out.contains("by mistake") && out.contains("asqu remove"), "{out}");
    // In a folder it used to cover, it is said to be there, not hidden.
    let (ok, out) = asqu_at_home(&project, &home, &["status"], None);
    assert!(ok && out.contains("No history here yet") && out.contains("no longer") && out.contains("asqu remove"), "{out}");
    // A project below it gets a history of its own instead of being recorded into it.
    let (ok, out) = asqu_at_home(&project, &home, &["save", "-w", "Start"], None);
    assert!(ok && out.contains("1 added"), "{out}");
    assert!(project.join(".asqu/store.db").is_file());
    assert_eq!(fs::read(home.join(".asqu/store.db")).unwrap(), before, "the old history is untouched");
}

#[test]
fn a_home_folder_kept_in_git_is_still_a_project() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("users").join("scott");
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join(".profile"), "settings").unwrap();
    assert!(Command::new("git").args(["init", "-q"]).current_dir(&home).status().unwrap().success());
    let (ok, out) = asqu_at_home(&home, &home, &["save", "-w", "Start"], None);
    assert!(ok, "{out}");
    assert!(home.join(".asqu/store.db").is_file());
}

/// Runs `asqu` with no terminal, a given home folder and a given own-settings folder.
fn asqu_as(dir: &Path, home: &Path, settings: &Path, person: bool, args: &[&str]) -> (bool, String) {
    let bin = if person || args.first() == Some(&"setup") {
        env!("CARGO_BIN_EXE_asqu-test-person")
    } else {
        env!("CARGO_BIN_EXE_asqu")
    };
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .current_dir(dir)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("ASQU_HOME", settings)
        .env("ASQU_AUTO_UPDATE", "0")
        .env("ASQU_AUTO_BACKUP", "0")
        .env("ASQU_TEST_NOT_AI", "1")
        .stdin(std::process::Stdio::null());
    let out = cmd.output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr))
}

#[test]
fn looking_never_starts_a_history() {
    let t = tempfile::tempdir().unwrap();
    let (home, settings, dir) = (t.path().join("home"), t.path().join("settings"), t.path().join("somewhere"));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a.txt"), "one").unwrap();
    for args in [&["status"][..], &["log"], &["summary"], &["try", "list"], &["try", "compare"], &["tidy"], &["show", "1"], &["link"], &["intent"], &["receipt"]] {
        let (ok, out) = asqu_as(&dir, &home, &settings, false, args);
        assert!(ok && out.contains("No history here yet"), "{args:?}: {out}");
    }
    // Asked to change something there is nothing of: said plainly, as a failure.
    // (`verify` among them: nothing to check is never "the history is intact".)
    for args in [&["undo"][..], &["back", "#1"], &["mark", "v1"], &["verify"]] {
        let (ok, out) = asqu_as(&dir, &home, &settings, false, args);
        assert!(!ok && out.contains("No history here yet"), "{args:?}: {out}");
    }
    // The same for an AI tool that only looks.
    let (ok, out) = asqu_as(&dir, &home, &settings, false, &["call", "asqu_status", "{}"]);
    assert!(ok && out.contains("\"history\": false"), "{out}");
    let (ok, out) = asqu_as(&dir, &home, &settings, false, &["call", "asqu_summary", "{}"]);
    assert!(ok && out.contains("No history here yet"), "{out}");
    let (ok, out) = asqu_as(&dir, &home, &settings, false, &["call", "asqu_log", "{}"]);
    assert!(ok && out.trim() == "[]", "{out}");
    // The tool list needs no project at all.
    assert!(asqu_as(&dir, &home, &settings, false, &["tools"]).0);
    assert!(!dir.join(".asqu").exists(), "nothing was made");
    // Saving is what starts one.
    let (ok, out) = asqu_as(&dir, &home, &settings, false, &["save", "-w", "Start"]);
    assert!(ok && dir.join(".asqu/store.db").is_file(), "{out}");
    assert!(asqu_as(&dir, &home, &settings, false, &["log"]).1.contains("Start"));
}

#[test]
fn remove_moves_the_history_aside_and_only_a_person_can_do_it() {
    let t = tempfile::tempdir().unwrap();
    let (home, settings, dir) = (t.path().join("home"), t.path().join("settings"), t.path().join("shop"));
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("a.txt"), "one").unwrap();
    asqu_as(&dir, &home, &settings, false, &["save", "-w", "Start"]);
    asqu_as(&dir, &home, &settings, false, &["setup", "--yes"]);
    assert!(fs::read_to_string(dir.join("AGENTS.md")).unwrap().contains("asqu"));

    // A preview changes nothing.
    let (ok, out) = asqu_as(&dir, &home, &settings, false, &["remove", "--dry-run"]);
    assert!(ok && out.contains("Timeline entr") && out.contains("nothing is deleted") && out.contains("Nothing was changed"), "{out}");
    // An AI or a script can't do it, and it isn't one of the AI tools.
    let (ok, out) = asqu_as(&dir, &home, &settings, false, &["remove"]);
    assert!(!ok && out.contains("only the person"), "{out}");
    assert!(!asqu_as(&dir, &home, &settings, false, &["call", "asqu_remove", "{}"]).0);
    assert!(!asqu_as(&dir, &home, &settings, false, &["tools"]).1.contains("asqu_remove"));
    assert!(dir.join(".asqu/store.db").is_file());

    // The person does it, from a subfolder: the history is moved, not deleted.
    let (ok, out) = asqu_as(&dir.join("src"), &home, &settings, true, &["remove"]);
    assert!(ok && out.contains("Done."), "{out}");
    assert!(!dir.join(".asqu").exists());
    assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "one", "the person's files are untouched");
    assert!(!fs::read_to_string(dir.join("AGENTS.md")).unwrap_or_default().contains("asqu"), "set-up undone");
    let kept: Vec<_> = fs::read_dir(settings.join("removed")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(kept.len(), 1);
    assert!(kept[0].file_name().unwrap().to_string_lossy().starts_with("shop-") && kept[0].join("store.db").is_file());
    assert!(asqu_as(&dir, &home, &settings, false, &["status"]).1.contains("No history here yet"));
    let (ok, out) = asqu_as(&dir, &home, &settings, true, &["remove"]);
    assert!(ok && out.contains("nothing to remove"), "{out}");

    // Moved back, it is the same history again.
    fs::rename(&kept[0], dir.join(".asqu")).unwrap();
    assert!(asqu_as(&dir, &home, &settings, false, &["log"]).1.contains("Start"));
}

#[test]
fn remove_in_the_home_folder_keeps_asqus_own_keys_and_settings() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("users").join("scott");
    let settings = home.join(".asqu"); // where Asqu's own keys live by default
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("notes.txt"), "mine").unwrap();
    // As an earlier version did: a history for the whole home folder.
    let (ok, out) = asqu_as(&home, &t.path().join("elsewhere"), &settings, false, &["save", "-w", "Start"]);
    assert!(ok, "{out}");
    assert!(settings.join("store.db").is_file() && settings.join("identity.key").is_file());

    let (ok, out) = asqu_as(&home, &home, &settings, true, &["remove"]);
    assert!(ok && out.contains("Done."), "{out}");
    assert!(!settings.join("store.db").exists(), "the history is gone from here");
    assert!(settings.join("identity.key").is_file(), "Asqu's own key stays");
    let kept: Vec<_> = fs::read_dir(settings.join("removed")).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(kept.len() == 1 && kept[0].join("store.db").is_file());
    assert_eq!(fs::read_to_string(home.join("notes.txt")).unwrap(), "mine");
}

#[test]
fn histories_moved_aside_never_land_on_each_other() {
    let t = tempfile::tempdir().unwrap();
    let (home, settings) = (t.path().join("home"), t.path().join("settings"));
    // Several projects whose folders share a name, removed one straight after another
    // (within the same second, which is all the moved folder's name tells apart).
    let projects: Vec<_> = (0..5).map(|i| t.path().join(format!("p{i}")).join("app")).collect();
    for (i, dir) in projects.iter().enumerate() {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("a.txt"), format!("project {i}")).unwrap();
        assert!(asqu_as(dir, &home, &settings, false, &["save", "-w", &format!("project {i}")]).0);
    }
    for dir in &projects {
        let (ok, out) = asqu_as(dir, &home, &settings, true, &["remove"]);
        assert!(ok && out.contains("Done."), "{out}");
    }
    let kept: Vec<_> = fs::read_dir(settings.join("removed")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(kept.len(), 5, "each history has a place of its own: {kept:?}");
    // And each is still the history it was: moved back, it shows its own entry.
    for (i, dir) in projects.iter().enumerate() {
        let mine = kept.iter().find(|k| {
            fs::rename(k, dir.join(".asqu")).unwrap();
            let found = asqu_as(dir, &home, &settings, false, &["log"]).1.contains(&format!("project {i}"));
            fs::rename(dir.join(".asqu"), k).unwrap();
            found
        });
        assert!(mine.is_some(), "project {i}'s history survived");
    }
}

#[test]
fn setup_list_and_ai_tools_that_only_look_never_start_a_history() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("app.js"), "v1").unwrap();

    let (ok, out) = asqu(root, &["setup", "--list"]);
    assert!(ok && out.contains("AI tools Asqu can set up"), "{out}");
    // AI tools that only look at, or change, a history that is already there.
    for tool in ["asqu_show", "asqu_undo", "asqu_back", "asqu_try_compare", "asqu_try_keep", "asqu_mark", "asqu_made_up"] {
        let (ok, out) = asqu(root, &["call", tool, "{}"]);
        assert!(!ok, "{tool}: {out}");
        assert!(!root.join(".asqu").exists(), "{tool} started a history");
    }
    let (_, out) = asqu(root, &["call", "asqu_show", "{}"]);
    assert!(out.contains("No history here yet"), "{out}");

    // Saving is what starts one.
    let (ok, out) = asqu(root, &["call", "asqu_save", "{\"why\":\"Start\"}"]);
    assert!(ok && root.join(".asqu/store.db").is_file(), "{out}");
}

#[test]
fn only_the_person_keeps_a_try_without_its_check() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("app.js"), "v1").unwrap();
    fs::write(root.join("asqu.toml"), "check = \"exit 1\"\n").unwrap();
    asqu(root, &["save", "-w", "Start"]);
    asqu(root, &["try", "start", "quick"]);
    fs::write(root.join(".asqu/tries/quick/app.js"), "v2").unwrap();

    // An AI or a script (no terminal) can't skip the project's check.
    let (ok, out) = asqu(root, &["try", "keep", "quick", "--no-check"]);
    assert!(!ok && out.contains("only the person"), "{out}");
    assert_eq!(fs::read_to_string(root.join("app.js")).unwrap(), "v1");

    let home = tempfile::tempdir().unwrap();
    let by_person = Command::new(env!("CARGO_BIN_EXE_asqu-test-person"))
        .env("ASQU_HOME", home.path())
        .args(["try", "keep", "quick", "--no-check"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(by_person.status.success(), "{}", String::from_utf8_lossy(&by_person.stderr));
    assert_eq!(fs::read_to_string(root.join("app.js")).unwrap(), "v2");

    // With no check set up, there is nothing to skip and nothing to ask.
    fs::write(root.join("asqu.toml"), "check = \"\"\n").unwrap();
    asqu(root, &["try", "start", "plain"]);
    fs::write(root.join(".asqu/tries/plain/app.js"), "v3").unwrap();
    let (ok, out) = asqu(root, &["try", "keep", "plain", "--no-check"]);
    assert!(ok, "{out}");
}

/// A settings file that is there but can't be read is never treated as "no settings".
#[cfg(unix)]
#[test]
fn an_unreadable_settings_file_stops_the_command_rather_than_dropping_the_rules() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("app.js"), "v1").unwrap();
    asqu(root, &["save", "-w", "Start"]);
    fs::write(root.join("asqu.toml"), "check = \"exit 1\"\n").unwrap();
    fs::set_permissions(root.join("asqu.toml"), fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(root.join("asqu.toml")).is_ok() {
        return; // running as an administrator, who can read anything
    }
    let (ok, out) = asqu(root, &["check"]);
    fs::set_permissions(root.join("asqu.toml"), fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!ok && out.contains("couldn't read asqu.toml"), "{out}");
}

/// Ignore rules this person can't read stop the save: they are never treated as "no
/// rules", which would save `.env` and the like.
#[cfg(unix)]
#[test]
fn ignore_rules_that_cant_be_read_stop_the_save() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("app.js"), "v1").unwrap();
    fs::write(root.join(".gitignore"), ".env\n").unwrap();
    fs::write(root.join(".env"), "SECRET=1").unwrap();
    let (ok, out) = asqu(root, &["save", "-w", "Start"]);
    assert!(ok && out.contains("2 added"), "{out}");

    fs::set_permissions(root.join(".gitignore"), fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(root.join(".gitignore")).is_ok() {
        fs::set_permissions(root.join(".gitignore"), fs::Permissions::from_mode(0o644)).unwrap();
        return; // running as an administrator, who can read anything
    }
    fs::write(root.join("app.js"), "v2").unwrap();
    let (ok, out) = asqu(root, &["save", "-w", "Edit"]);
    fs::set_permissions(root.join(".gitignore"), fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!ok && out.contains("couldn't read the ignore rules in .gitignore"), "{out}");
    let (_, out) = asqu(root, &["show", "1"]);
    assert!(!out.contains(".env"), "{out}");
    let (ok, out) = asqu(root, &["save", "-w", "Edit"]);
    assert!(ok && out.contains("0 added, 1 changed"), "{out}");
}

/// The same for git's own exclude list, on the very first save.
#[cfg(unix)]
#[test]
fn an_unreadable_git_exclude_list_stops_the_first_save() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join(".git/info")).unwrap();
    let exclude = root.join(".git/info/exclude");
    fs::write(&exclude, ".env\n").unwrap();
    fs::write(root.join("app.js"), "v1").unwrap();
    fs::write(root.join(".env"), "SECRET=1").unwrap();
    fs::set_permissions(&exclude, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&exclude).is_ok() {
        fs::set_permissions(&exclude, fs::Permissions::from_mode(0o644)).unwrap();
        return; // running as an administrator, who can read anything
    }
    let (ok, out) = asqu(root, &["save", "-w", "Start"]);
    fs::set_permissions(&exclude, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!ok && out.contains("couldn't read the ignore rules in .git/info/exclude"), "{out}");
    let (ok, out) = asqu(root, &["save", "-w", "Start"]);
    assert!(ok && out.contains("1 added"), "{out}");
}

#[test]
fn a_project_is_scanned_whatever_its_own_folder_is_called() {
    // Names Asqu leaves out inside a project (downloaded packages, a folder below one
    // called `.asqu`) are fine as the project's own place.
    for place in ["node_modules", ".asqu/work/site"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(place);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("app.js"), "v1").unwrap();
        fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        fs::write(root.join("debug.log"), "noise").unwrap();
        let (ok, out) = asqu(&root, &["save", "-w", "Start"]);
        assert!(ok && out.contains("2 added"), "{place}: {out}");
    }
}

/// A folder this person may not look inside doesn't stop saves, and its files aren't
/// recorded as removed.
#[cfg(unix)]
#[test]
fn a_folder_that_cant_be_read_doesnt_stop_saves() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("private")).unwrap();
    fs::write(root.join("private/keys.txt"), "k").unwrap();
    fs::write(root.join("app.js"), "v1").unwrap();
    asqu(root, &["save", "-w", "Start"]);

    fs::set_permissions(root.join("private"), fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(root.join("private")).is_ok() {
        fs::set_permissions(root.join("private"), fs::Permissions::from_mode(0o755)).unwrap();
        return; // running as an administrator, who can read anything
    }
    fs::write(root.join("app.js"), "v2").unwrap();
    let (ok, out) = asqu(root, &["save", "-w", "Edit"]);
    fs::set_permissions(root.join("private"), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(ok, "{out}");
    assert!(out.contains("0 added, 1 changed, 0 removed"), "{out}");
    assert!(out.contains("couldn't look inside the folder private") && out.contains("stay as last saved"), "{out}");
    // Readable again: nothing to save, the file never left the history.
    let (_, out) = asqu(root, &["save"]);
    assert!(out.contains("Nothing changed"), "{out}");
}

#[test]
fn a_save_inside_a_try_records_which_ai_made_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("app.js"), "v1").unwrap();
    asqu(root, &["save", "-w", "Start"]);
    asqu(root, &["try", "start", "idea"]);
    let folder = root.join(".asqu/tries/idea");
    fs::write(folder.join("app.js"), "v2").unwrap();
    let (ok, out) = asqu(&folder, &["save", "-w", "Try it", "--agent", "Some AI"]);
    assert!(ok && out.contains("Saved Try \"idea\""), "{out}");
    let conn = rusqlite::Connection::open(root.join(".asqu/store.db")).unwrap();
    let agents: i64 = conn
        .query_row("SELECT COUNT(*) FROM edits e JOIN why w ON w.id = e.why_id WHERE e.try_id = 'idea' AND w.agent = 'Some AI'", [], |r| r.get(0))
        .unwrap();
    assert!(agents > 0, "the Try's save says which AI made it");
}
