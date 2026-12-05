//! A program that can write inside a project swaps a folder for a link to somewhere else
//! in the middle of a save. Nothing from outside the project may reach its history.
#![cfg(unix)]

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

const SECRET: &[u8] = b"a secret that lives outside the project";

fn asqu(dir: &Path, home: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_asqu"));
    c.args(args)
        .current_dir(dir)
        .env("ASQU_HOME", home)
        .env("ASQU_NO_SERVICE", "1")
        .env("ASQU_TEST_NOT_AI", "1")
        .env("ASQU_AUTO_BACKUP", "0")
        .env("ASQU_AUTO_UPDATE", "0")
        .stdin(Stdio::null());
    c
}

fn ok(dir: &Path, home: &Path, args: &[&str]) -> String {
    let o = asqu(dir, home, args).output().unwrap();
    let text = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "asqu {args:?}: {text}");
    text
}

fn secret_is_stored(project: &Path) -> bool {
    let db = rusqlite::Connection::open(project.join(".asqu/store.db")).unwrap();
    let h = asqu::hash::of(SECRET);
    db.query_row("SELECT COUNT(*) FROM blobs WHERE hash = ?1", [&h[..]], |r| r.get::<_, i64>(0)).unwrap() > 0
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

/// Waits until the save has listed the files and is pausing before it reads them.
fn wait_for_pause(marker: &Path) {
    let start = std::time::Instant::now();
    while !marker.exists() {
        assert!(start.elapsed() < Duration::from_secs(20), "the save never paused");
        std::thread::sleep(Duration::from_millis(20));
    }
    // A marker is left from an earlier save in the same test: start each one fresh.
    let _ = fs::remove_file(marker);
}

/// Runs a save that pauses between listing the files and reading them, and swaps `folder`
/// for a link to `outside` during that pause. Returns the save's output and whether it worked.
fn save_while_swapping(cwd: &Path, home: &Path, args: &[&str], folder: &Path, outside: &Path) -> (bool, String) {
    let marker = home.with_extension("paused");
    let child = asqu(cwd, home, args)
        .env("ASQU_TEST_PAUSE_BEFORE_READ_MS", "1500")
        .env("ASQU_TEST_PAUSE_MARKER", &marker)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for_pause(&marker);
    let aside = folder.with_extension("aside");
    fs::rename(folder, &aside).unwrap();
    std::os::unix::fs::symlink(outside, folder).unwrap();
    let o = child.wait_with_output().unwrap();
    // Put things back as they were.
    fs::remove_file(folder).unwrap();
    fs::rename(&aside, folder).unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
}

#[test]
fn a_folder_swapped_for_a_link_mid_save_brings_nothing_in() {
    let t = tempfile::tempdir().unwrap();
    let (home, project, outside) = (t.path().join("home"), t.path().join("shop"), t.path().join("elsewhere"));
    fs::create_dir_all(project.join("sub")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(project.join("sub/secret.txt"), "ours").unwrap();
    fs::write(outside.join("secret.txt"), SECRET).unwrap();
    ok(&project, &home, &["save", "-w", "Start"]);
    fs::write(project.join("sub/secret.txt"), "ours, changed").unwrap();

    let (saved, out) = save_while_swapping(&project, &home, &["save", "-w", "Swap"], &project.join("sub"), &outside);
    assert!(!secret_is_stored(&project), "a file from outside the project reached its history: {out}");
    assert!(!saved && out.contains("led outside the folder being saved"), "the save should stop and say why: {out}");
    // Afterwards, saving works as before, and the swap left no entry behind.
    let out = ok(&project, &home, &["save", "-w", "After"]);
    assert!(out.contains("Saved #2") && out.contains("1 changed"), "{out}");
}

#[test]
fn a_worktree_whose_parent_is_swapped_mid_save_brings_nothing_in() {
    let t = tempfile::tempdir().unwrap();
    let (home, project, outside) = (t.path().join("home"), t.path().join("shop"), t.path().join("elsewhere"));
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("app.js"), "v1").unwrap();
    fs::write(project.join(".gitignore"), "wts/\n").unwrap();
    git(&project, &["init", "-q"]);
    git(&project, &["add", "."]);
    git(&project, &["commit", "-qm", "start"]);
    ok(&project, &home, &["save", "-w", "Start"]);
    git(&project, &["worktree", "add", "-q", "wts/w", "-b", "w"]);
    let wt = project.join("wts/w");
    ok(&wt, &home, &["save", "-w", "Start the Try"]);
    // Somewhere else, a folder of the same name holding a file of the same name.
    fs::create_dir_all(outside.join("w")).unwrap();
    fs::write(outside.join("w/app.js"), SECRET).unwrap();
    fs::write(wt.join("app.js"), "v2 in the worktree").unwrap();

    let name = ok(&project, &home, &["try", "list"]).split_whitespace().next().unwrap().to_string();
    let (_, out) = save_while_swapping(&project, &home, &["try", "save", &name], &project.join("wts"), &outside);
    assert!(!secret_is_stored(&project), "a file from outside the project reached its history: {out}");
}

#[test]
fn a_file_swapped_for_a_pipe_is_never_waited_on() {
    let t = tempfile::tempdir().unwrap();
    let (home, project) = (t.path().join("home"), t.path().join("shop"));
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("a.txt"), "one").unwrap();
    ok(&project, &home, &["save", "-w", "Start"]);
    fs::write(project.join("a.txt"), "two").unwrap();
    let marker = home.with_extension("paused");
    let child = asqu(&project, &home, &["save", "-w", "Pipe"])
        .env("ASQU_TEST_PAUSE_BEFORE_READ_MS", "1500")
        .env("ASQU_TEST_PAUSE_MARKER", &marker)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for_pause(&marker);
    fs::remove_file(project.join("a.txt")).unwrap();
    let made = Command::new("mkfifo").arg(project.join("a.txt")).status().unwrap();
    assert!(made.success());
    let start = std::time::Instant::now();
    let mut child = child;
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if start.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            panic!("the save waited on a pipe");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

// Files inside a project can point git at another repository (an `alternates` file, a link
// in `.git`). Linking a worktree as a Try must never store what git hands over from there.
#[test]
fn git_pointed_at_another_repository_brings_nothing_in() {
    let t = tempfile::tempdir().unwrap();
    let (home, project, other) = (t.path().join("home"), t.path().join("shop"), t.path().join("other"));
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("secret.txt"), SECRET).unwrap();
    git(&other, &["init", "-q", "-b", "main"]);
    git(&other, &["add", "."]);
    git(&other, &["commit", "-qm", "theirs"]);

    fs::write(project.join("app.js"), "v1").unwrap();
    fs::write(project.join(".gitignore"), "wts/\n").unwrap();
    git(&project, &["init", "-q", "-b", "main"]);
    git(&project, &["add", "."]);
    git(&project, &["commit", "-qm", "start"]);
    ok(&project, &home, &["save", "-w", "Start"]);
    git(&project, &["worktree", "add", "-q", "wts/w", "-b", "w"]);
    // Only writing inside the project: borrow the other repository's objects, and a branch
    // that is a link to its branch.
    let dot_git = project.join(".git");
    fs::create_dir_all(dot_git.join("objects/info")).unwrap();
    fs::write(dot_git.join("objects/info/alternates"), format!("{}\n", other.join(".git/objects").display())).unwrap();
    std::os::unix::fs::symlink(other.join(".git/refs/heads/main"), dot_git.join("refs/heads/evil")).unwrap();
    fs::write(dot_git.join("HEAD"), "ref: refs/heads/evil\n").unwrap();
    fs::write(dot_git.join("worktrees/w/HEAD"), "ref: refs/heads/evil\n").unwrap();

    let wt = project.join("wts/w");
    let _ = asqu(&wt, &home, &["status"]).output().unwrap();
    let _ = asqu(&wt, &home, &["save", "-w", "In the worktree"]).output().unwrap();
    assert!(!secret_is_stored(&project), "another repository's file reached the project's history");
    if wt.join(".asqu/store.db").exists() {
        assert!(!secret_is_stored(&wt), "another repository's file reached the worktree's history");
    }
}

#[test]
fn a_try_folder_that_is_a_link_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let (home, project) = (t.path().join("home"), t.path().join("shop"));
    fs::create_dir_all(project.join("inproj")).unwrap();
    fs::write(project.join("a.txt"), "one").unwrap();
    fs::write(project.join("inproj/q.txt"), "another folder").unwrap();
    ok(&project, &home, &["save", "-w", "Start"]);
    ok(&project, &home, &["try", "start", "t1"]);
    let folder = project.join(".asqu/tries/t1");
    fs::rename(&folder, folder.with_extension("aside")).unwrap();
    std::os::unix::fs::symlink("../../inproj", &folder).unwrap();
    let o = asqu(&project, &home, &["try", "save", "t1"]).output().unwrap();
    let text = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success() && text.contains("a link to somewhere else"), "{text}");
}

#[test]
fn a_file_nobody_may_read_is_not_called_an_attack() {
    use std::os::unix::fs::PermissionsExt;
    let t = tempfile::tempdir().unwrap();
    let (home, project) = (t.path().join("home"), t.path().join("shop"));
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("a.txt"), "one").unwrap();
    ok(&project, &home, &["save", "-w", "Start"]);
    fs::write(project.join("b.txt"), "private").unwrap();
    fs::set_permissions(project.join("b.txt"), fs::Permissions::from_mode(0o000)).unwrap();
    let o = asqu(&project, &home, &["save", "-w", "Private"]).output().unwrap();
    fs::set_permissions(project.join("b.txt"), fs::Permissions::from_mode(0o600)).unwrap();
    let text = String::from_utf8_lossy(&o.stderr).to_string();
    assert!(!text.contains("led outside"), "{text}");
    assert!(text.contains("b.txt") && text.contains("ermission denied"), "{text}");
}
