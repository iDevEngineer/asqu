//! A git worktree of a project (like the ones AI tools make to work in) is a Try of the
//! main project: its edits are recorded there, and `asqu try keep` combines them with no
//! branch, pull request or merge. Asqu never removes the worktree's folder. Any other
//! separate working copy (a project nested inside another) stays its own project.

use std::fs;
use std::path::Path;
use std::process::Command;

fn run(dir: &Path, home: &Path, prog: &str, args: &[&str]) -> String {
    let o = Command::new(prog)
        .args(args)
        .current_dir(dir)
        .env("ASQU_HOME", home)
        .env("ASQU_AUTO_BACKUP", "0")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(o.status.success(), "{prog} {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// Like `run`, for commands that are expected to fail: (succeeded, everything printed).
fn attempt(dir: &Path, home: &Path, args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_asqu"))
        .args(args)
        .current_dir(dir)
        .env("ASQU_HOME", home)
        .env("ASQU_AUTO_BACKUP", "0")
        .env("ASQU_AUTO_UPDATE", "0")
        .output()
        .unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
}

const ASQU: &str = env!("CARGO_BIN_EXE_asqu");

/// A git project with one commit, in a throwaway folder: (the folder, home, main project).
fn project() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let main = t.path().join("shop");
    fs::create_dir_all(&main).unwrap();
    fs::write(main.join("app.txt"), "one\ntwo\nthree\n").unwrap();
    fs::write(main.join("other.txt"), "other\n").unwrap();
    fs::write(main.join(".gitignore"), ".claude/\nsecret.env\n").unwrap();
    run(&main, &home, "git", &["init", "-q"]);
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "start"]);
    (t, home, main)
}

/// Makes a worktree the way AI tools do: a new branch in a folder inside the project.
fn worktree(main: &Path, home: &Path, name: &str) -> std::path::PathBuf {
    let rel = format!(".claude/worktrees/{name}");
    run(main, home, "git", &["worktree", "add", "-q", &rel, "-b", name]);
    main.join(rel)
}

fn text(p: &Path) -> String {
    fs::read_to_string(p).unwrap().replace("\r\n", "\n")
}

#[test]
fn a_worktree_is_a_try_and_keep_combines_it_into_the_main_project() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    // Work in the main project that git knows nothing about: unsaved, untracked, ignored.
    fs::write(main.join("app.txt"), "one (main)\ntwo\nthree\n").unwrap();
    fs::write(main.join("notes.txt"), "untracked\n").unwrap();
    fs::write(main.join("secret.env"), "KEY=1\n").unwrap();

    let wt = worktree(&main, &home, "prefs");
    // The AI edits before Asqu has ever run there: that first edit must still count.
    fs::write(wt.join("app.txt"), "one\ntwo\nthree (try)\n").unwrap();
    fs::write(wt.join("new.txt"), "new\n").unwrap();
    run(&wt, &home, ASQU, &["event", "edit", "--ai", "Any AI"]);

    // Recorded as a Try of the main project; nothing of Asqu's in the worktree.
    assert!(!wt.join(".asqu").exists());
    let list = run(&main, &home, ASQU, &["try", "list"]);
    assert!(list.contains("prefs") && list.contains("open") && list.contains("2 file(s) changed"), "{list}");
    assert!(list.contains("Git worktree"), "{list}");
    // Not a separate project, and git never sees Asqu there.
    assert!(!fs::read_to_string(home.join("projects.json")).unwrap_or_default().contains("worktrees"));
    assert!(!run(&wt, &home, "git", &["status", "--porcelain"]).contains(".asqu"));

    // Undo there would change the main project, so it is refused with the way out.
    let (ok, out) = attempt(&wt, &home, &["undo", "--dry-run"]);
    assert!(!ok && out.contains("Try \"prefs\""), "{out}");

    // Keep, run from inside the worktree.
    let kept = run(&wt, &home, ASQU, &["try", "keep", "--no-check"]);
    assert!(kept.contains("Kept Try \"prefs\""), "{kept}");
    assert_eq!(text(&main.join("app.txt")), "one (main)\ntwo\nthree (try)\n", "both sides' edits combined");
    assert_eq!(text(&main.join("new.txt")), "new\n");
    // The main project's own work is untouched.
    assert_eq!(text(&main.join("notes.txt")), "untracked\n");
    assert_eq!(text(&main.join("secret.env")), "KEY=1\n");
    // The worktree is git's: still there, files and all.
    assert!(wt.join(".git").is_file() && wt.join("new.txt").is_file());

    // More work there opens the Try again, counting only what's new.
    fs::write(wt.join("new.txt"), "new, and more\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "More"]);
    let list = run(&main, &home, ASQU, &["try", "list"]);
    assert!(list.contains("open") && list.contains("1 file(s) changed"), "{list}");
}

#[test]
fn a_worktree_anywhere_is_linked_and_starts_the_main_projects_history() {
    let (t, home, main) = project();
    // Asqu has never run in the main project, and the worktree is outside its folder.
    let wt = t.path().join("elsewhere");
    run(&main, &home, "git", &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "elsewhere"]);
    fs::write(wt.join("other.txt"), "changed\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Change"]);
    assert!(main.join(".asqu/store.db").is_file() && !wt.join(".asqu").exists());
    let list = run(&main, &home, ASQU, &["try", "list"]);
    assert!(list.contains("elsewhere") && list.contains("1 file(s) changed"), "{list}");
}

#[test]
fn a_faked_worktree_pointer_attaches_to_nothing() {
    let (t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let real = worktree(&main, &home, "real");

    // A downloaded folder whose `.git` file names the victim's worktree entry: that entry
    // names another folder back, so this one is not confirmed.
    let fake = t.path().join("downloaded");
    fs::create_dir_all(&fake).unwrap();
    fs::copy(real.join(".git"), fake.join(".git")).unwrap();
    fs::write(fake.join("evil.txt"), "x").unwrap();
    run(&fake, &home, ASQU, &["save", "-w", "x"]);
    assert!(fake.join(".asqu/store.db").is_file(), "it is a project of its own");

    // One that brings its own entry, pointing at the victim's git folder and back at itself.
    let fake2 = t.path().join("downloaded2");
    let entry = fake2.join("meta/worktrees/x");
    fs::create_dir_all(&entry).unwrap();
    fs::write(entry.join("commondir"), main.join(".git").to_str().unwrap()).unwrap();
    fs::write(entry.join("gitdir"), fake2.join(".git").to_str().unwrap()).unwrap();
    fs::write(entry.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(fake2.join(".git"), format!("gitdir: {}\n", entry.display())).unwrap();
    fs::write(fake2.join("evil.txt"), "x").unwrap();
    assert_eq!(asqu::worktree::main_of(&fake2), None);
    assert_eq!(asqu::worktree::main_of(&fake), None);
    assert_eq!(asqu::worktree::main_of(&real), Some(main.canonicalize().unwrap()));
    let _ = attempt(&fake2, &home, &["save", "-w", "x"]);

    let list = run(&main, &home, ASQU, &["try", "list"]);
    assert!(!list.contains("downloaded") && !list.contains("open"), "{list}");
}

#[test]
fn a_worktree_with_its_own_history_stays_a_separate_project() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "old");
    // As earlier versions of Asqu left it: a history of its own inside the worktree.
    drop(asqu::Store::open_at(&wt).unwrap());
    fs::write(wt.join("app.txt"), "changed\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Mine"]);
    assert!(run(&wt, &home, ASQU, &["log"]).contains("Mine"));
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("No Tries yet"));
}

#[test]
fn toss_reopen_and_tidy_never_remove_the_worktree_folder() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "idea");
    fs::write(wt.join("app.txt"), "an idea\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Idea"]);

    let tossed = run(&main, &home, ASQU, &["try", "toss", "idea"]);
    assert!(tossed.contains("left exactly as it is"), "{tossed}");
    assert_eq!(text(&wt.join("app.txt")), "an idea\n");
    run(&main, &home, ASQU, &["try", "reopen", "idea"]);
    assert_eq!(text(&wt.join("app.txt")), "an idea\n", "reopening doesn't rewrite the folder");
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("open"));

    // Tossed long ago: tidy forgets the Try, and still leaves the folder alone.
    run(&main, &home, ASQU, &["try", "toss", "idea"]);
    rusqlite::Connection::open(main.join(".asqu/store.db"))
        .unwrap()
        .execute("UPDATE tries SET closed = closed - 30 * 86400", [])
        .unwrap();
    run(&main, &home, ASQU, &["tidy"]);
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("No Tries yet"));
    assert_eq!(text(&wt.join("app.txt")), "an idea\n");
    assert!(wt.join(".git").is_file());

    // Work carries on there: it is a Try again, with everything it holds.
    fs::write(wt.join("other.txt"), "more\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "More"]);
    let list = run(&main, &home, ASQU, &["try", "list"]);
    assert!(list.contains("idea") && list.contains("open") && list.contains("2 file(s) changed"), "{list}");
}

#[test]
fn a_removed_worktree_folder_is_never_read_as_everything_deleted() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "gone");
    fs::write(wt.join("app.txt"), "one\ntwo\nthree, improved\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Improve"]);
    run(&main, &home, "git", &["worktree", "remove", "--force", ".claude/worktrees/gone"]);
    assert!(!wt.exists());

    let list = run(&main, &home, ASQU, &["try", "list"]);
    assert!(list.contains("that worktree was removed") && list.contains("1 file(s) changed"), "{list}");
    let (ok, out) = attempt(&main, &home, &["try", "update", "gone"]);
    assert!(!ok && out.contains("folder is gone"), "{out}");

    let kept = run(&main, &home, ASQU, &["try", "keep", "gone", "--no-check"]);
    assert!(kept.contains("is gone") && kept.contains("Kept Try"), "{kept}");
    assert_eq!(text(&main.join("app.txt")), "one\ntwo\nthree, improved\n");
    assert!(main.join("other.txt").is_file(), "nothing else was removed");
}

#[test]
fn try_update_brings_in_the_main_projects_changes_and_asks_on_a_clash() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "feature");
    fs::write(wt.join("app.txt"), "one\ntwo\nthree (try)\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Feature"]);
    fs::write(main.join("other.txt"), "other, moved on\n").unwrap();

    // A preview changes no files.
    let preview = run(&main, &home, ASQU, &["try", "update", "feature", "--dry-run"]);
    assert!(preview.contains("other.txt") && preview.contains("No files were changed"), "{preview}");
    assert_eq!(text(&wt.join("other.txt")), "other\n");

    run(&wt, &home, ASQU, &["try", "update"]);
    assert_eq!(text(&wt.join("other.txt")), "other, moved on\n");
    assert_eq!(text(&wt.join("app.txt")), "one\ntwo\nthree (try)\n", "the Try's own work stays");
    assert!(run(&main, &home, ASQU, &["try", "update", "feature"]).contains("already has everything"));
    assert_eq!(text(&main.join("app.txt")), "one\ntwo\nthree\n", "the main project isn't changed");

    // Both sides change the same line: nothing changes until the person chooses.
    fs::write(main.join("app.txt"), "one\ntwo\nthree (main)\n").unwrap();
    let (ok, out) = attempt(&main, &home, &["try", "update", "feature"]);
    assert!(!ok && out.contains("No files were changed") && out.contains("The Try has:") && out.contains("--take"), "{out}");
    assert_eq!(text(&wt.join("app.txt")), "one\ntwo\nthree (try)\n");
    run(&main, &home, ASQU, &["try", "update", "feature", "--take", "main:app.txt"]);
    assert_eq!(text(&wt.join("app.txt")), "one\ntwo\nthree (main)\n");
    // The Try's version was saved first: it is still in the history.
    let db = rusqlite::Connection::open(main.join(".asqu/store.db")).unwrap();
    let saves: i64 = db.query_row("SELECT COUNT(*) FROM edits WHERE try_id = 'feature' AND path = 'app.txt'", [], |r| r.get(0)).unwrap();
    assert!(saves >= 2, "{saves}");
}

#[test]
fn try_update_works_for_an_ordinary_try_too() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    run(&main, &home, ASQU, &["try", "start", "side", "-w", "Side"]);
    let dir = main.join(".asqu/tries/side");
    fs::write(dir.join("app.txt"), "one\ntwo\nthree (try)\n").unwrap();
    fs::write(main.join("other.txt"), "other, moved on\n").unwrap();
    run(&main, &home, ASQU, &["try", "update", "side"]);
    assert_eq!(text(&dir.join("other.txt")), "other, moved on\n");
    run(&main, &home, ASQU, &["try", "keep", "side", "--no-check"]);
    assert_eq!(text(&main.join("app.txt")), "one\ntwo\nthree (try)\n");
    assert_eq!(text(&main.join("other.txt")), "other, moved on\n");
}

#[test]
fn a_format_6_history_is_upgraded_with_its_tries_and_a_copy_for_older_asqu() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    run(&main, &home, ASQU, &["try", "start", "before", "-w", "Before"]);
    fs::write(main.join(".asqu/tries/before/app.txt"), "changed\n").unwrap();
    run(&main, &home, ASQU, &["try", "save", "before"]);
    // As Asqu 0.1.0 left it.
    rusqlite::Connection::open(main.join(".asqu/store.db"))
        .unwrap()
        .execute_batch("ALTER TABLE tries DROP COLUMN path; ALTER TABLE tries DROP COLUMN base; ALTER TABLE tries DROP COLUMN wt_id; PRAGMA user_version = 6;")
        .unwrap();

    let list = run(&main, &home, ASQU, &["try", "list"]);
    assert!(list.contains("before") && list.contains("open") && list.contains("1 file(s) changed"), "{list}");
    let copy = main.join(".asqu/store-v6.db");
    let v: i64 = rusqlite::Connection::open(&copy).unwrap().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(v, 6, "a copy older Asqu can read");
    run(&main, &home, ASQU, &["try", "keep", "before", "--no-check"]);
    assert_eq!(text(&main.join("app.txt")), "changed\n");
}

/// Like `attempt`, as the person at the keyboard (for the steps only a person may take).
fn person(dir: &Path, home: &Path, args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_asqu-test-person"))
        .args(args)
        .current_dir(dir)
        .env("ASQU_HOME", home)
        .env("ASQU_AUTO_BACKUP", "0")
        .env("ASQU_AUTO_UPDATE", "0")
        .output()
        .unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
}

/// An AI tool call (`asqu call`), run in `dir`: (succeeded, the JSON it printed).
fn call(dir: &Path, home: &Path, tool: &str, args: &str) -> (bool, serde_json::Value) {
    let (ok, out) = attempt(dir, home, &["call", tool, args]);
    let v = serde_json::from_str(out.trim()).unwrap_or_else(|_| panic!("not JSON: {out}"));
    (ok, v)
}

fn db(main: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(main.join(".asqu/store.db")).unwrap()
}

#[test]
fn tidy_keeps_a_worktree_trys_starting_point() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    // The main project's copy differs from the commit the worktree starts from, so the
    // starting point's version of the file is stored nowhere else.
    fs::write(main.join("app.txt"), "one (main)\ntwo\nthree\n").unwrap();
    run(&main, &home, ASQU, &["save", "-w", "Main edit"]);
    let wt = worktree(&main, &home, "feat");
    fs::write(wt.join("app.txt"), "one\ntwo\nthree (try)\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Try edit"]);

    db(&main).execute("UPDATE blobs SET ts = ts - 7200", []).unwrap(); // past tidy's one-hour grace
    run(&main, &home, ASQU, &["tidy"]);
    assert!(run(&main, &home, ASQU, &["verify"]).to_lowercase().contains("intact"));
    run(&main, &home, ASQU, &["try", "keep", "feat", "--no-check"]);
    assert_eq!(text(&main.join("app.txt")), "one (main)\ntwo\nthree (try)\n");
}

#[test]
fn work_written_during_a_keep_is_still_new_work_afterwards() {
    let (_t, home, main) = project();
    // The check itself writes a file into the folder it runs in, as a slow check or an AI
    // still working there might.
    fs::write(main.join("asqu.toml"), "check = \"echo late> late.txt\"\n").unwrap();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "slow");
    fs::write(wt.join("other.txt"), "changed\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Change"]);

    let (ok, out) = person(&main, &home, &["try", "keep", "slow", "--trust-check"]);
    assert!(ok && out.contains("Kept Try"), "{out}");
    assert!(wt.join("late.txt").is_file() && !main.join("late.txt").exists());
    // Not counted as kept: it shows as work still to keep, and can be kept.
    let list = run(&main, &home, ASQU, &["try", "list"]);
    assert!(list.contains("1 file(s) changed"), "{list}");
    run(&wt, &home, ASQU, &["save", "-w", "Late"]);
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("open"));
    let (ok, out) = person(&main, &home, &["try", "keep", "slow", "--no-check"]);
    assert!(ok, "{out}");
    assert!(main.join("late.txt").is_file());
}

#[test]
fn saving_again_in_a_kept_worktree_is_not_an_error() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "done");
    fs::write(wt.join("other.txt"), "changed\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Change"]);
    run(&main, &home, ASQU, &["try", "keep", "done", "--no-check"]);
    let out = run(&wt, &home, ASQU, &["save"]);
    assert!(out.contains("Nothing changed"), "{out}");
    run(&wt, &home, ASQU, &["event", "done", "--ai", "Any AI"]);
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("kept"));
}

#[test]
fn ai_tool_calls_made_in_a_worktree_act_on_its_try_not_the_main_project() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    fs::write(main.join("other.txt"), "main moved on\n").unwrap();
    run(&main, &home, ASQU, &["save", "-w", "Main edit"]);
    let wt = worktree(&main, &home, "tools");
    fs::write(wt.join("app.txt"), "one\ntwo\nthree (try)\n").unwrap();
    let entries = |main: &Path| run(main, &home, ASQU, &["log"]).lines().count();
    let before = entries(&main);

    let (ok, v) = call(&wt, &home, "asqu_status", "{}");
    assert!(ok && v["try"] == "tools" && v["modified"][0] == "app.txt", "{v}");
    let (ok, v) = call(&wt, &home, "asqu_set_intent", r#"{"request":"Improve line three"}"#);
    assert!(ok && v["ok"] == true, "{v}");
    let (ok, v) = call(&wt, &home, "asqu_save", "{}");
    assert!(ok && v["saved_in_try"] == "tools" && v["saved_as"].is_null() && v["files_changed"] == 1, "{v}");
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("Improve line three"));
    // Undo and going back would change the main project: refused, saying where to run them.
    for (tool, args) in [
        ("asqu_undo", r#"{"dry_run":true}"#),
        ("asqu_undo", "{}"),
        ("asqu_back", r##"{"when":"#1"}"##),
        ("asqu_mark", r#"{"name":"from-worktree"}"#),
        ("asqu_set_intent", r#"{"request":" "}"#),
    ] {
        let (ok, v) = call(&wt, &home, tool, args);
        let said = v["error"].as_str().unwrap_or_default();
        assert!(!ok && (said.contains("Try \"tools\"") || said.contains("say what the person asked")), "{tool}: {v}");
    }
    assert_eq!(entries(&main), before, "the main project's Timeline is untouched");
    assert_eq!(text(&main.join("other.txt")), "main moved on\n");
    assert!(!main.join(".asqu/intent").exists(), "the request labels the Try, not the main project");

    // The same commands typed there: check, mark and release are the main project's.
    for args in [&["check"][..], &["mark", "v1"]] {
        let (ok, out) = attempt(&wt, &home, args);
        assert!(!ok && out.contains("Try \"tools\""), "{args:?}: {out}");
    }
    // A program run there is recorded in the Try.
    run(&wt, &home, ASQU, &["run", "--", "git", "mv", "other.txt", "moved.txt"]);
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("3 file(s) changed"));
}

#[test]
fn the_try_update_tool_reports_each_result() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "upd");
    fs::write(wt.join("app.txt"), "one\ntwo\nthree (try)\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Try"]);
    fs::write(main.join("other.txt"), "moved on\n").unwrap();

    let (_, v) = call(&main, &home, "asqu_try_update", r#"{"name":"upd","dry_run":true}"#);
    assert!(v["status"] == "would_update" && v["changes"]["modified"][0] == "other.txt" && v["next"].is_string(), "{v}");
    assert_eq!(text(&wt.join("other.txt")), "other\n");
    let (_, v) = call(&main, &home, "asqu_try_update", r#"{"name":"upd"}"#);
    assert!(v["status"] == "updated" && v["changes"]["modified"][0] == "other.txt", "{v}");
    let (_, v) = call(&main, &home, "asqu_try_update", r#"{"name":"upd"}"#);
    assert!(v["status"] == "up_to_date", "{v}");

    fs::write(main.join("app.txt"), "one\ntwo\nthree (main)\n").unwrap();
    // Approvals an AI has no say in are ignored here too.
    let (_, v) = call(&main, &home, "asqu_try_update", r#"{"name":"upd","approve":true,"trust_check":true}"#);
    assert!(v["status"] == "clash" && v["files"][0] == "app.txt" && v["questions"][0]["parts"][0]["try"].is_string(), "{v}");
    assert_eq!(text(&wt.join("app.txt")), "one\ntwo\nthree (try)\n");
    let (_, v) = call(&main, &home, "asqu_try_update", r#"{"name":"upd","take":{"app.txt":"try"}}"#);
    assert!(v["status"] == "updated", "{v}");
    let (_, list) = call(&main, &home, "asqu_try_list", "{}");
    assert!(list[0]["worktree"] == true && list[0]["folder_gone"] == false, "{list}");
}

#[test]
fn an_ai_cant_approve_a_risky_keep_from_inside_a_worktree() {
    let (_t, home, main) = project();
    for f in ["a.txt", "b.txt", "c.txt"] {
        fs::write(main.join(f), "x\n").unwrap();
    }
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "more"]);
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "risky");
    for f in ["a.txt", "b.txt", "c.txt"] {
        fs::remove_file(wt.join(f)).unwrap();
    }
    let (_, v) = call(&wt, &home, "asqu_try_keep", r#"{"name":"risky","approve":true,"skip_check":true}"#);
    assert!(v["kept"] == false && v["reason"] == "needs_approval", "{v}");
    let (ok, out) = attempt(&wt, &home, &["try", "keep", "--yes", "--no-check"]);
    assert!(!ok || !out.contains("Kept Try"), "{out}");
    assert!(main.join("a.txt").is_file());

    // The person tosses it; the AI works on, which opens it again, and still can't keep it.
    run(&main, &home, ASQU, &["try", "toss", "risky"]);
    fs::write(wt.join("other.txt"), "more\n").unwrap();
    let (_, v) = call(&wt, &home, "asqu_save", "{}");
    assert!(v["saved_in_try"] == "risky", "{v}");
    let list = run(&main, &home, ASQU, &["try", "list"]);
    assert!(list.contains("open") && list.contains("opened again by more work"), "{list}");
    let (_, v) = call(&wt, &home, "asqu_try_keep", r#"{"name":"risky"}"#);
    assert!(v["reason"] == "needs_approval", "{v}");

    // An approval only counts for what the person was shown: if the main project changes
    // meanwhile, the result they'd approve is a different one.
    let first = v["fingerprint"].as_str().unwrap().to_string();
    fs::write(main.join("app.txt"), "one (main, later)\ntwo\nthree\n").unwrap();
    let (_, v) = call(&wt, &home, "asqu_try_keep", r#"{"name":"risky"}"#);
    assert!(v["reason"] == "needs_approval" && v["fingerprint"].as_str().unwrap() != first, "{v}");
}

#[test]
fn a_worktree_holding_only_part_of_the_project_is_not_a_try() {
    let (_t, home, main) = project();
    fs::create_dir_all(main.join("web")).unwrap();
    fs::create_dir_all(main.join("api")).unwrap();
    fs::write(main.join("web/w.txt"), "w\n").unwrap();
    fs::write(main.join("api/a.txt"), "a\n").unwrap();
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "folders"]);
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "partial");
    run(&wt, &home, "git", &["sparse-checkout", "set", "web"]);
    assert!(!wt.join("api/a.txt").exists());
    fs::write(wt.join("web/w.txt"), "w, changed\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Change"]);
    // A project of its own, as before: the files git left out are never read as removed.
    assert!(wt.join(".asqu/store.db").is_file());
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("No Tries yet"));
    assert!(main.join("api/a.txt").is_file());
}

#[test]
fn a_project_that_fetches_files_on_demand_is_never_read_through_git() {
    let (t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    // As a downloaded project could be set up: git told to fetch missing files with a
    // command of the project's choosing.
    let marker = t.path().join("ran");
    let command = format!("sh -c 'echo x > {}'", marker.to_string_lossy().replace('\\', "/"));
    for (key, value) in [
        ("extensions.partialClone", "origin"),
        ("remote.origin.url", "elsewhere"),
        ("remote.origin.promisor", "true"),
        ("remote.origin.uploadpack", command.as_str()),
    ] {
        run(&main, &home, "git", &["config", key, value]);
    }
    let wt = worktree(&main, &home, "lazy");
    fs::write(wt.join("app.txt"), "changed\n").unwrap();
    let _ = attempt(&wt, &home, &["save", "-w", "Change"]);
    let _ = attempt(&wt, &home, &["status"]);
    assert!(!marker.exists(), "the project's fetch command must never run");
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("No Tries yet"), "not linked");
    assert!(wt.join(".asqu/store.db").is_file(), "a project of its own");
}

#[test]
fn reading_a_commit_never_fetches_a_missing_file() {
    // The real thing: a project set to fetch missing files with a command of its choosing,
    // allowed by its own settings, with a file actually missing. Reading the commit must
    // fail without running that command.
    let (t, home, main) = project();
    let marker = t.path().join("fetched");
    let command = format!("sh -c 'echo x > {}'", marker.to_string_lossy().replace('\\', "/"));
    let url = main.to_string_lossy().replace('\\', "/");
    for (key, value) in [
        ("extensions.partialClone", "origin"),
        ("remote.origin.url", url.as_str()),
        ("remote.origin.promisor", "true"),
        ("remote.origin.uploadpack", command.as_str()),
        ("protocol.file.allow", "always"),
        ("protocol.allow", "always"),
    ] {
        run(&main, &home, "git", &["config", key, value]);
    }
    let commit = run(&main, &home, "git", &["rev-parse", "HEAD"]).trim().to_string();
    let blob = run(&main, &home, "git", &["rev-parse", "HEAD:app.txt"]).trim().to_string();
    let object = main.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
    assert!(object.is_file(), "the file's stored copy");
    fs::remove_file(&object).unwrap();

    let result = asqu::worktree::list_commit(&main, &commit, |_, _| true);
    assert!(result.is_err(), "the missing file can't be listed with its size");
    assert!(!marker.exists(), "and nothing was run to fetch it");
}

#[test]
fn moving_the_main_project_keeps_each_worktrees_try() {
    let (t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = t.path().join("beside");
    run(&main, &home, "git", &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "beside"]);
    fs::write(wt.join("other.txt"), "changed\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Change"]);

    let moved = t.path().join("shop-renamed");
    fs::rename(&main, &moved).unwrap();
    run(&moved, &home, "git", &["worktree", "repair", wt.to_str().unwrap()]);
    fs::write(wt.join("app.txt"), "more\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "More"]);
    let list = run(&moved, &home, ASQU, &["try", "list"]);
    assert!(list.contains("2 file(s) changed") && !list.contains("beside-2") && !list.contains("was removed"), "{list}");
}

#[cfg(unix)]
#[test]
fn a_pointer_is_never_followed_through_a_link_to_another_computer() {
    use std::os::unix::fs::symlink;
    let (t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let real = worktree(&main, &home, "real");
    let main = main.canonicalize().unwrap();
    // A link on this computer on the way is fine: the worktree is reached through one.
    let through = t.path().join("shortcut");
    symlink(&real, &through).unwrap();
    assert_eq!(asqu::worktree::main_of(&through), Some(main.clone()));

    // A real worktree whose pointer goes through a link to git's real entry for it. With
    // the link written as a place on this computer, it is followed...
    let entry = main.join(".git/worktrees/real");
    symlink(&entry, real.join("hop")).unwrap();
    fs::write(real.join(".git"), "gitdir: hop\n").unwrap();
    assert_eq!(asqu::worktree::main_of(&real), Some(main.clone()));
    // ...and written the way another computer is (`//…`), it is not, although on this
    // system it leads to the very same folder: only how it is written is looked at, so
    // nothing is ever looked up there.
    fs::remove_file(real.join("hop")).unwrap();
    symlink(format!("/{}", entry.display()), real.join("hop")).unwrap();
    assert!(real.join("hop/commondir").is_file());
    assert_eq!(asqu::worktree::main_of(&real), None);
    // The same with the link in a folder beside it.
    let beside = t.path().canonicalize().unwrap().join("beside");
    fs::create_dir_all(&beside).unwrap();
    symlink(main.join(".git/worktrees"), beside.join("near")).unwrap();
    symlink(format!("/{}", main.join(".git/worktrees").display()), beside.join("far")).unwrap();
    fs::write(real.join(".git"), format!("gitdir: {}/near/real\n", beside.display())).unwrap();
    assert_eq!(asqu::worktree::main_of(&real), Some(main.clone()));
    fs::write(real.join(".git"), format!("gitdir: {}/far/real\n", beside.display())).unwrap();
    assert_eq!(asqu::worktree::main_of(&real), None);
}

#[cfg(unix)]
#[test]
fn the_view_never_follows_a_pointer_that_isnt_confirmed() {
    let (t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    // A real worktree is named after its main project.
    let real = worktree(&main, &home, "real");
    assert_eq!(asqu::projects::name(&real), "shop · real");
    // A downloaded folder pointing at someone else's project is named as itself.
    let fake = t.path().join("downloaded");
    fs::create_dir_all(fake.join("gd")).unwrap();
    fs::write(fake.join(".git"), "gitdir: gd\n").unwrap();
    fs::write(fake.join("gd/commondir"), main.join(".git").display().to_string()).unwrap();
    assert_eq!(asqu::projects::name(&fake), "downloaded");
    // And one whose pointer is something that never answers doesn't hold the view up.
    fs::remove_file(fake.join("gd/commondir")).unwrap();
    assert!(Command::new("mkfifo").arg(fake.join("gd/commondir")).status().unwrap().success());
    let (said, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || said.send(asqu::projects::name(&fake)));
    assert_eq!(heard.recv_timeout(std::time::Duration::from_secs(5)).as_deref(), Ok("downloaded"));
}

#[cfg(unix)]
#[test]
fn git_that_never_answers_is_stopped_and_the_worktree_is_not_linked() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "stuck");
    // The project's own settings point git at something that never answers.
    let pipe = main.join(".git/never");
    assert!(Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    let mut config = fs::read_to_string(main.join(".git/config")).unwrap();
    config.push_str(&format!("[include]\n\tpath = {}\n", pipe.display()));
    fs::write(main.join(".git/config"), config).unwrap();
    let started = std::time::Instant::now();
    let o = Command::new(ASQU)
        .arg("status")
        .current_dir(&wt)
        .env("ASQU_HOME", &home)
        .env("ASQU_AUTO_BACKUP", "0")
        .env("ASQU_AUTO_UPDATE", "0")
        .env("ASQU_TEST_GIT_SECS", "1")
        .output()
        .unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(25), "{:?}", started.elapsed());
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    // Git couldn't say, so the worktree is a project of its own, not a Try.
    let tries: i64 = db(&main).query_row("SELECT COUNT(*) FROM tries", [], |r| r.get(0)).unwrap();
    assert_eq!(tries, 0);
}

#[cfg(unix)]
#[test]
fn git_that_stops_part_way_through_the_files_is_stopped_too() {
    use std::os::unix::fs::PermissionsExt;
    let (t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "half");
    // A git that answers everything except the list of files.
    let real = String::from_utf8(Command::new("which").arg("git").output().unwrap().stdout).unwrap();
    let bin = t.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("git"), format!("#!/bin/sh\ncase \"$*\" in *ls-tree*) exec sleep 60;; esac\nexec {} \"$@\"\n", real.trim())).unwrap();
    fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    let started = std::time::Instant::now();
    let o = Command::new(ASQU)
        .arg("status")
        .current_dir(&wt)
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()))
        .env("ASQU_HOME", &home)
        .env("ASQU_AUTO_BACKUP", "0")
        .env("ASQU_AUTO_UPDATE", "0")
        .env("ASQU_TEST_GIT_SECS", "1")
        .output()
        .unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(25), "{:?}", started.elapsed());
    // Nothing is linked and nothing is made in the worktree: the next command tries again.
    let said = String::from_utf8_lossy(&o.stderr).to_string();
    assert!(!o.status.success() && said.contains("git took too long to answer"), "{said}");
    let tries: i64 = db(&main).query_row("SELECT COUNT(*) FROM tries", [], |r| r.get(0)).unwrap();
    assert_eq!(tries, 0);
    assert!(!wt.join(".asqu").exists());
    assert!(run(&wt, &home, ASQU, &["status"]).contains("half"), "linked once git answers");
}

#[test]
fn a_try_is_found_by_its_folder_and_two_folders_of_one_name_are_told_apart() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    for (parent, branch) in [("a", "s1"), ("b", "s2")] {
        let rel = format!(".claude/{parent}/same name");
        run(&main, &home, "git", &["worktree", "add", "-q", &rel, "-b", branch]);
        fs::write(main.join(&rel).join("new.txt"), branch).unwrap();
        run(&main.join(&rel), &home, ASQU, &["save", "-w", "Edit"]);
    }
    let status = run(&main, &home, ASQU, &["status"]);
    assert!(status.contains("2 open Tries") && status.contains("same-name-2"), "{status}");
    // The folder's name fits both, so Asqu asks which.
    let (ok, out) = attempt(&main, &home, &["try", "update", "same name", "--dry-run"]);
    assert!(!ok && out.contains("more than one") && out.contains("same-name-2"), "{out}");
    // A path, written from where you are, names one; so does the name in other capitals.
    for asked in [".claude/b/same name", "./.claude/a/same name", "SAME-NAME"] {
        let (ok, out) = attempt(&main, &home, &["try", "update", asked, "--dry-run"]);
        assert!(ok, "{asked}: {out}");
    }
    // With one of the folders removed, the name means the one still there.
    run(&main, &home, "git", &["worktree", "remove", "--force", ".claude/a/same name"]);
    let (ok, out) = attempt(&main, &home, &["try", "update", "same name", "--dry-run"]);
    assert!(ok && out.contains("same-name-2"), "{out}");
}

#[test]
fn histories_from_early_builds_of_this_format_still_open() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "early");
    fs::write(wt.join("new.txt"), "new\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Edit"]);
    // An early build named the worktree by where git's entry for it was.
    let id: String = db(&main).query_row("SELECT wt_id FROM tries", [], |r| r.get(0)).unwrap();
    let old = format!("{}/{}", main.canonicalize().unwrap().join(".git/worktrees").display(), id);
    db(&main).execute("UPDATE tries SET wt_id = ?1", [&old]).unwrap();
    fs::write(wt.join("new.txt"), "newer\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "More"]);
    let now: Vec<String> = {
        let db = db(&main);
        let mut q = db.prepare("SELECT name || ' ' || wt_id FROM tries").unwrap();
        let rows = q.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        rows
    };
    assert_eq!(now, vec![format!("early {id}")], "still one Try, known the new way");
    // An even earlier one had no such column at all.
    db(&main).execute_batch("ALTER TABLE tries DROP COLUMN wt_id").unwrap();
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("early"));
}

#[test]
fn a_take_that_isnt_a_list_of_files_is_said_so() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "taken");
    fs::write(wt.join("new.txt"), "new\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Edit"]);
    for tool in ["asqu_try_update", "asqu_try_keep"] {
        let (ok, out) = attempt(&main, &home, &["call", tool, r#"{"name":"taken","take":"try"}"#]);
        assert!(!ok && out.contains("take") && out.contains("must be an object of file names"), "{tool}: {out}");
    }
}

#[test]
fn a_receipt_checked_in_a_worktree_is_checked_against_the_files_there() {
    let (_t, home, main) = project();
    fs::write(main.join("asqu.toml"), "check = \"git --version\"\n").unwrap();
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "check"]);
    let (ok, out) = person(&main, &home, &["check", "--trust-check", "--save"]);
    assert!(ok, "{out}");
    assert!(attempt(&main, &home, &["verify", "--receipt"]).0);
    let wt = worktree(&main, &home, "tampered");
    fs::copy(main.join("asqu-receipt.json"), wt.join("asqu-receipt.json")).unwrap();
    fs::write(wt.join("app.txt"), "not what was checked\n").unwrap();
    let (ok, out) = attempt(&wt, &home, &["verify", "--receipt"]);
    assert!(!ok && out.contains("aren't the ones that were checked"), "{out}");
}

#[test]
fn line_endings_git_changes_never_cause_a_clash() {
    let (_t, home, main) = project();
    // Git stores this file with one kind of line ending and writes the other into folders
    // (the usual setting on Windows).
    run(&main, &home, "git", &["config", "core.autocrlf", "true"]);
    fs::write(main.join("lines.txt"), "one\r\ntwo\r\nthree\r\nfour\r\nfive\r\n").unwrap();
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "lines"]);
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "endings");
    assert!(fs::read(wt.join("lines.txt")).unwrap().contains(&b'\r'));
    // Edited in the worktree before Asqu has run there, and in the main project too.
    fs::write(wt.join("lines.txt"), "one\r\ntwo\r\nthree\r\nfour\r\nfive (try)\r\n").unwrap();
    fs::write(main.join("lines.txt"), "one (main)\r\ntwo\r\nthree\r\nfour\r\nfive\r\n").unwrap();
    // The main project's edit is saved first, as an AI tool's hook or the watcher would.
    run(&main, &home, ASQU, &["save", "-w", "Main edit"]);
    run(&wt, &home, ASQU, &["save", "-w", "Edit"]);
    let kept = run(&main, &home, ASQU, &["try", "keep", "endings", "--no-check"]);
    assert!(kept.contains("Kept Try"), "{kept}");
    assert_eq!(text(&main.join("lines.txt")), "one (main)\ntwo\nthree\nfour\nfive (try)\n");
}

#[test]
fn a_file_the_worktree_never_touched_is_never_part_of_its_try() {
    let (_t, home, main) = project();
    fs::write(main.join("lines.txt"), "one\ntwo\nthree\n").unwrap();
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "lines"]);
    // The main project changes only the file's line endings, and saves.
    fs::write(main.join("lines.txt"), "one\r\ntwo\r\nthree\r\n").unwrap();
    run(&main, &home, ASQU, &["save", "-w", "Windows line endings"]);
    let wt = worktree(&main, &home, "elsewhere");
    fs::write(wt.join("app.txt"), "one\ntwo\nthree (try)\n").unwrap();
    let saved = run(&wt, &home, ASQU, &["save", "-w", "Edit"]);
    assert!(!saved.contains("lines.txt"), "{saved}");
    run(&main, &home, ASQU, &["try", "keep", "elsewhere", "--no-check"]);
    assert_eq!(fs::read_to_string(main.join("lines.txt")).unwrap(), "one\r\ntwo\r\nthree\r\n", "the main project's change stays");
}

#[test]
fn a_worktree_changing_a_files_line_endings_is_no_clash_with_an_untouched_file() {
    let (_t, home, main) = project();
    fs::write(main.join("lines.txt"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "lines"]);
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "rewritten");
    // The worktree rewrites the file with the other kind of line ending and edits a line,
    // before Asqu has run there. The main project never touches the file.
    fs::write(wt.join("lines.txt"), "one\r\ntwo\r\nthree\r\nfour\r\nfive (try)\r\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Edit"]);
    let kept = run(&main, &home, ASQU, &["try", "keep", "rewritten", "--no-check"]);
    assert!(kept.contains("Kept Try"), "{kept}");
    // The edit arrives; the file keeps the line endings the main project has it in (a
    // worktree's line endings are often only git's doing, so they are never carried over).
    assert_eq!(fs::read_to_string(main.join("lines.txt")).unwrap(), "one\ntwo\nthree\nfour\nfive (try)\n");
}

#[test]
fn a_new_worktree_where_an_old_one_was_is_a_new_try() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "task");
    fs::write(wt.join("app.txt"), "one\ntwo, improved\nthree\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "First"]);
    run(&main, &home, ASQU, &["try", "keep", "task", "--no-check"]);
    assert_eq!(text(&main.join("app.txt")), "one\ntwo, improved\nthree\n");

    // The AI tool removes its worktree and later makes another in the same place.
    run(&main, &home, "git", &["worktree", "remove", "--force", ".claude/worktrees/task"]);
    run(&main, &home, "git", &["branch", "-D", "task"]);
    run(&main, &home, "git", &["worktree", "add", "-q", ".claude/worktrees/task", "-b", "task-again"]);
    fs::write(wt.join("feature.txt"), "feature\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Second"]);

    // A Try of its own, starting from git afresh: keeping it adds its work and nothing else.
    let list = run(&main, &home, ASQU, &["try", "list"]);
    assert!(list.contains("task-2") && list.contains("1 file(s) changed"), "{list}");
    let kept = run(&wt, &home, ASQU, &["try", "keep", "--no-check"]);
    assert!(kept.contains("Kept Try \"task-2\"") && !kept.contains("app.txt"), "{kept}");
    assert_eq!(text(&main.join("app.txt")), "one\ntwo, improved\nthree\n", "the earlier kept work stays");
    assert_eq!(text(&main.join("feature.txt")), "feature\n");
}

#[test]
fn a_moved_worktree_keeps_its_try_and_its_folder_name_finds_it() {
    let (t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    run(&main, &home, "git", &["worktree", "add", "-q", ".claude/worktrees/odd name (v2)", "-b", "odd"]);
    let wt = main.join(".claude/worktrees/odd name (v2)");
    fs::write(wt.join("other.txt"), "changed\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Change"]);
    let list = run(&main, &home, ASQU, &["try", "list"]);
    assert!(list.contains("odd-name-v2"), "{list}");
    assert!(run(&main, &home, ASQU, &["status"]).contains("1 open Try: odd-name-v2"));

    let moved = t.path().join("moved here");
    run(&main, &home, "git", &["worktree", "move", ".claude/worktrees/odd name (v2)", moved.to_str().unwrap()]);
    fs::write(moved.join("app.txt"), "more\n").unwrap();
    // Seen from the main project straight away, before any command has run in the new folder.
    let list = run(&main, &home, ASQU, &["try", "list"]);
    assert!(list.contains("2 file(s) changed") && !list.contains("was removed"), "{list}");
    run(&moved, &home, ASQU, &["save", "-w", "More"]);
    let list = run(&main, &home, ASQU, &["try", "list"]);
    assert!(list.contains("2 file(s) changed") && !list.contains("was removed") && !list.contains("moved-here"), "{list}");
    // The folder's own name works where the Try's name is asked for.
    let kept = run(&main, &home, ASQU, &["try", "keep", "moved here", "--no-check"]);
    assert!(kept.contains("Kept Try \"odd-name-v2\""), "{kept}");
    assert_eq!(text(&main.join("app.txt")), "more\n");
}

#[test]
fn a_project_nested_inside_another_is_never_scanned_into_it() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let outer = t.path().join("outer");
    let inner = outer.join("libs/inner");
    fs::create_dir_all(&inner).unwrap();
    let asqu = env!("CARGO_BIN_EXE_asqu");
    fs::write(outer.join("a.txt"), "outer").unwrap();
    fs::write(inner.join("b.txt"), "inner").unwrap();
    run(&inner, &home, "git", &["init", "-q"]);
    run(&outer, &home, asqu, &["save"]);
    let files = run(&outer, &home, asqu, &["show", "1"]);
    assert!(files.contains("a.txt") && !files.contains("b.txt"), "{files}");
}

#[test]
fn starting_in_a_subfolder_puts_the_history_at_the_top_of_the_project() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let p = t.path().join("app");
    fs::create_dir_all(p.join("src/ui")).unwrap();
    fs::write(p.join("src/ui/view.js"), "x").unwrap();
    run(&p, &home, "git", &["init", "-q"]);
    run(&p.join("src/ui"), &home, env!("CARGO_BIN_EXE_asqu"), &["save"]);
    assert!(p.join(".asqu/store.db").exists() && !p.join("src/ui/.asqu").exists());
}

/// Git's usual setting on Windows: files are stored one way and written into every folder
/// the other way. The main project's own files here were never rewritten by git, so the
/// two folders differ in line endings alone, in every file.
#[test]
fn a_worktree_whose_files_git_wrote_with_other_line_endings_shows_only_real_changes() {
    let (_t, home, main) = project();
    run(&main, &home, "git", &["config", "core.autocrlf", "true"]);
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "crlf");
    assert!(fs::read(wt.join("other.txt")).unwrap().contains(&b'\r'), "git wrote Windows line endings");
    assert!(!fs::read(main.join("other.txt")).unwrap().contains(&b'\r'));
    // Nothing edited yet: nothing shows as changed, on either side.
    let (_, untouched) = call(&wt, &home, "asqu_status", "{}");
    assert_eq!((untouched["added"].to_string(), untouched["modified"].to_string(), untouched["deleted"].to_string()), ("[]".into(), "[]".into(), "[]".into()), "{untouched}");
    let (_, plan) = call(&main, &home, "asqu_try_update", r#"{"name":"crlf","dry_run":true}"#);
    assert_eq!(plan["status"], "up_to_date", "{plan}");
    // One real edit on each side, in different files.
    fs::write(wt.join("app.txt"), "one\r\ntwo\r\nthree (try)\r\n").unwrap();
    fs::write(main.join("other.txt"), "other (main)\n").unwrap();
    run(&main, &home, ASQU, &["save", "-w", "Main edit"]);
    let saved = run(&wt, &home, ASQU, &["save", "-w", "Edit"]);
    assert!(saved.contains("app.txt") && !saved.contains("other.txt") && !saved.contains(".gitignore"), "{saved}");
    let kept = run(&main, &home, ASQU, &["try", "keep", "crlf", "--no-check"]);
    assert!(kept.contains("Kept Try"), "{kept}");
    // The main project gets the edit, in its own line endings, and keeps its own edit.
    assert_eq!(fs::read_to_string(main.join("app.txt")).unwrap(), "one\ntwo\nthree (try)\n");
    assert_eq!(fs::read_to_string(main.join("other.txt")).unwrap(), "other (main)\n");
}

#[test]
fn files_that_mix_line_endings_show_only_real_changes() {
    let (_t, home, main) = project();
    run(&main, &home, "git", &["config", "core.autocrlf", "true"]);
    fs::write(main.join("lines.txt"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
    fs::write(main.join("mixed.txt"), "one\ntwo\n").unwrap();
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "files"]);
    // The main project has one file with both kinds of line ending in it.
    fs::write(main.join("mixed.txt"), "one\r\ntwo\n").unwrap();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "mixing");
    // An AI tool adds a plain line to a file git wrote with Windows line endings...
    assert!(fs::read(wt.join("lines.txt")).unwrap().contains(&b'\r'));
    fs::write(wt.join("lines.txt"), "one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix (try)\n").unwrap();
    // ...while the main project edits another line of it.
    fs::write(main.join("lines.txt"), "one (main)\ntwo\nthree\nfour\nfive\n").unwrap();
    run(&main, &home, ASQU, &["save", "-w", "Main edit"]);
    let saved = run(&wt, &home, ASQU, &["save", "-w", "Edit"]);
    assert!(saved.contains("lines.txt") && !saved.contains("mixed.txt"), "an untouched mixed file is not a change: {saved}");
    let kept = run(&main, &home, ASQU, &["try", "keep", "mixing", "--no-check"]);
    assert!(kept.contains("Kept Try"), "{kept}");
    assert_eq!(fs::read_to_string(main.join("lines.txt")).unwrap(), "one (main)\ntwo\nthree\nfour\nfive\nsix (try)\n");
    assert_eq!(fs::read_to_string(main.join("mixed.txt")).unwrap(), "one\r\ntwo\n", "the main project's own file is left as it is");
}

#[test]
fn a_try_whose_check_couldnt_run_is_never_the_suggestion() {
    let (_t, home, main) = project();
    let check = if cfg!(windows) { "exit 0" } else { "true" };
    fs::write(main.join("asqu.toml"), format!("check = {check:?}\n")).unwrap();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "lost");
    fs::write(wt.join("app.txt"), "one\ntwo\nthree, improved\n").unwrap();
    run(&wt, &home, ASQU, &["save", "-w", "Improve"]);
    // Its folder disappears, so the check has nowhere to run.
    run(&main, &home, "git", &["worktree", "remove", "--force", ".claude/worktrees/lost"]);

    let (ok, out) = person(&main, &home, &["try", "compare", "--trust-check"]);
    assert!(ok, "{out}");
    assert!(out.contains("couldn't run"), "{out}");
    assert!(!out.contains("Suggested:") && out.contains("No suggestion: its check couldn't run"), "{out}");
}

// Git LFS and clean/smudge filters keep files in git in a different form from the one in
// the folder, so no copy inside the project matches git's id. A worktree whose files are
// still versions the main project saved is linked from those copies, and keeping it never
// undoes the main project's own later changes.
#[test]
fn a_worktree_in_a_project_with_a_git_filter_is_still_a_try() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let main = t.path().join("shop");
    fs::create_dir_all(&main).unwrap();
    run(&main, &home, "git", &["init", "-q"]);
    run(&main, &home, "git", &["config", "filter.up.clean", "tr a-z A-Z"]);
    run(&main, &home, "git", &["config", "filter.up.smudge", "tr A-Z a-z"]);
    fs::write(main.join(".gitattributes"), "*.txt filter=up\n").unwrap();
    fs::write(main.join(".gitignore"), ".claude/\n").unwrap();
    fs::write(main.join("app.txt"), "one\ntwo\n").unwrap();
    fs::write(main.join("other.txt"), "other\n").unwrap();
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "start"]);
    run(&main, &home, ASQU, &["save", "-w", "Start"]);

    let wt = worktree(&main, &home, "filtered");
    assert_eq!(text(&wt.join("app.txt")), "one\ntwo\n");
    // First used before its files change (with any other filter, a file changed before
    // Asqu first sees the worktree can't be matched: see the next test).
    let (ok, out) = attempt(&wt, &home, &["status"]);
    assert!(ok, "{out}");
    // The main project moves on before the worktree is first used.
    fs::write(main.join("other.txt"), "other, newer\n").unwrap();
    run(&main, &home, ASQU, &["save", "-w", "Main moved on"]);

    fs::write(wt.join("app.txt"), "one\ntwo\nthree\n").unwrap();
    let (ok, out) = attempt(&wt, &home, &["save", "-w", "Added three"]);
    assert!(ok, "{out}");
    assert!(!wt.join(".asqu").exists(), "the worktree got a history of its own: {out}");
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("filtered"));

    let (ok, out) = attempt(&main, &home, &["try", "keep", "filtered", "--yes"]);
    assert!(ok, "{out}");
    assert_eq!(text(&main.join("app.txt")), "one\ntwo\nthree\n");
    assert_eq!(text(&main.join("other.txt")), "other, newer\n", "keeping undid the main project's change");
}

// A worktree whose starting files can't be matched to anything the main project saved
// stays a project of its own, and says why in one plain line.
#[test]
fn a_worktree_that_cant_be_confirmed_says_so() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let main = t.path().join("shop");
    fs::create_dir_all(&main).unwrap();
    run(&main, &home, "git", &["init", "-q"]);
    run(&main, &home, "git", &["config", "filter.up.clean", "tr a-z A-Z"]);
    run(&main, &home, "git", &["config", "filter.up.smudge", "tr A-Z a-z"]);
    fs::write(main.join(".gitattributes"), "*.txt filter=up\n").unwrap();
    fs::write(main.join(".gitignore"), ".claude/\n").unwrap();
    fs::write(main.join("app.txt"), "one\n").unwrap();
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "start"]);
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "edited");
    // Changed before Asqu ever sees the worktree: nothing saved matches it.
    fs::write(wt.join("app.txt"), "one, changed early\n").unwrap();
    let (ok, out) = attempt(&wt, &home, &["save", "-w", "Early"]);
    assert!(ok, "{out}");
    assert!(out.contains("isn't a Try of that project"), "{out}");
    assert!(wt.join(".asqu/store.db").is_file());
}

// Git LFS keeps a standard pointer in git, which Asqu can rebuild from the copies it saved,
// so an LFS worktree is a Try even when its files changed before Asqu first saw it.
#[cfg(unix)]
#[test]
fn a_git_lfs_worktree_changed_before_asqu_sees_it_is_still_a_try() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let main = t.path().join("shop");
    fs::create_dir_all(&main).unwrap();
    lfs_stand_in(t.path(), &main, &home);
    fs::write(main.join(".gitattributes"), "*.bin filter=lfs\n").unwrap();
    fs::write(main.join(".gitignore"), ".claude/\n").unwrap();
    fs::write(main.join("model.bin"), "big file, version one\n").unwrap();
    fs::write(main.join("notes.txt"), "notes\n").unwrap();
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "start"]);
    let blob = run(&main, &home, "git", &["cat-file", "-p", "HEAD:model.bin"]);
    assert!(blob.starts_with("version https://git-lfs.github.com/spec/v1"), "{blob}");
    run(&main, &home, ASQU, &["save", "-w", "Start"]);

    let wt = worktree(&main, &home, "big");
    assert_eq!(text(&wt.join("model.bin")), "big file, version one\n");
    // Changed before any Asqu command runs there, as an AI tool does.
    fs::write(wt.join("model.bin"), "big file, version two\n").unwrap();
    let (ok, out) = attempt(&wt, &home, &["save", "-w", "Version two"]);
    assert!(ok, "{out}");
    assert!(!wt.join(".asqu").exists(), "the worktree got a history of its own: {out}");
    let (ok, out) = attempt(&main, &home, &["try", "keep", "big", "--yes"]);
    assert!(ok, "{out}");
    assert_eq!(text(&main.join("model.bin")), "big file, version two\n");
}

/// A stand-in for Git LFS (not installed everywhere), with the same pointer format, set up
/// in a new git project at `main`.
#[cfg(unix)]
fn lfs_stand_in(t: &Path, main: &Path, home: &Path) {
    let lfs = t.join("lfs-store");
    fs::create_dir_all(&lfs).unwrap();
    let clean = t.join("clean.sh");
    let smudge = t.join("smudge.sh");
    fs::write(
        &clean,
        format!(
            "#!/bin/sh\nf=\"{0}/in.$$\"\ncat >\"$f\"\noid=$( (sha256sum \"$f\" 2>/dev/null || shasum -a 256 \"$f\") | cut -d' ' -f1)\nsize=$(wc -c <\"$f\" | tr -d ' ')\nmv \"$f\" \"{0}/$oid\"\nprintf 'version https://git-lfs.github.com/spec/v1\\noid sha256:%s\\nsize %s\\n' \"$oid\" \"$size\"\n",
            lfs.display()
        ),
    )
    .unwrap();
    fs::write(&smudge, format!("#!/bin/sh\noid=$(sed -n 's/^oid sha256://p')\ncat \"{}/$oid\"\n", lfs.display())).unwrap();
    for f in [&clean, &smudge] {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(f, fs::Permissions::from_mode(0o755)).unwrap();
    }
    run(main, home, "git", &["init", "-q"]);
    run(main, home, "git", &["config", "filter.lfs.clean", &clean.to_string_lossy()]);
    run(main, home, "git", &["config", "filter.lfs.smudge", &smudge.to_string_lossy()]);
    fs::write(main.join(".gitattributes"), "*.bin filter=lfs\n").unwrap();
    fs::write(main.join(".gitignore"), ".claude/\n").unwrap();
}

// A Git LFS file over the size limit is left out by the main project, so a worktree's Try
// leaves it out too: it is never read whole or copied into Asqu's history.
#[cfg(unix)]
#[test]
fn a_git_lfs_file_over_the_size_limit_stays_out_of_the_try() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let main = t.path().join("shop");
    fs::create_dir_all(&main).unwrap();
    lfs_stand_in(t.path(), &main, &home);
    fs::write(main.join("asqu.toml"), "max_file_mb = 1\n").unwrap();
    fs::write(main.join("model.bin"), vec![b'x'; 2 * 1024 * 1024]).unwrap();
    fs::write(main.join("notes.txt"), "notes\n").unwrap();
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "start"]);
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let stored = |main: &Path| -> u64 {
        walk(&main.join(".asqu")).iter().filter_map(|p| fs::metadata(p).ok()).map(|m| m.len()).sum()
    };
    let before = stored(&main);
    let wt = worktree(&main, &home, "big");
    fs::write(wt.join("notes.txt"), "notes, changed\n").unwrap();
    let (ok, out) = attempt(&wt, &home, &["save", "-w", "Notes"]);
    assert!(ok, "{out}");
    assert!(!wt.join(".asqu").exists(), "the worktree got a history of its own: {out}");
    assert!(stored(&main) < before + 1024 * 1024, "the big file was copied into Asqu's history");
    let (ok, out) = attempt(&main, &home, &["try", "keep", "big", "--yes"]);
    assert!(ok, "{out}");
    assert!(!out.contains("model.bin"), "{out}");
    assert_eq!(fs::metadata(main.join("model.bin")).unwrap().len(), 2 * 1024 * 1024);
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

// With a Git filter, a worktree file put back to an earlier saved version before Asqu first
// sees the worktree is a change of the worktree's: it is never taken as the starting point
// (which would hide it), so the worktree isn't linked and Asqu says so.
#[test]
fn a_worktree_put_back_to_an_older_version_is_never_hidden() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let main = t.path().join("shop");
    fs::create_dir_all(&main).unwrap();
    run(&main, &home, "git", &["init", "-q"]);
    run(&main, &home, "git", &["config", "filter.up.clean", "tr a-z A-Z"]);
    run(&main, &home, "git", &["config", "filter.up.smudge", "tr A-Z a-z"]);
    fs::write(main.join(".gitattributes"), "*.txt filter=up\n").unwrap();
    fs::write(main.join(".gitignore"), ".claude/\n").unwrap();
    fs::write(main.join("app.txt"), "one\n").unwrap();
    run(&main, &home, ASQU, &["save", "-w", "Version one"]);
    fs::write(main.join("app.txt"), "two\n").unwrap();
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "two"]);
    run(&main, &home, ASQU, &["save", "-w", "Version two"]);
    let wt = worktree(&main, &home, "back");
    fs::write(wt.join("app.txt"), "one\n").unwrap(); // put back, before Asqu sees it
    let (ok, out) = attempt(&wt, &home, &["save", "-w", "Back to one"]);
    assert!(ok, "{out}");
    assert!(out.contains("isn't a Try of that project"), "{out}");
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("No Tries yet"));
    assert_eq!(text(&main.join("app.txt")), "two\n");
}

/// Runs `asqu event <kind>` as an AI tool's hook does: the tool's JSON on stdin.
fn hook(dir: &Path, home: &Path, kind: &str, json: &serde_json::Value, extra: &[(&str, &str)]) -> (bool, std::time::Duration) {
    use std::io::Write;
    let started = std::time::Instant::now();
    let mut c = Command::new(ASQU);
    c.args(["event", kind, "--ai", "Claude Code"])
        .current_dir(dir)
        .env("ASQU_HOME", home)
        .env("ASQU_AUTO_BACKUP", "0")
        .env("ASQU_AUTO_UPDATE", "0")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    for (k, v) in extra {
        c.env(k, v);
    }
    let mut child = c.spawn().unwrap();
    child.stdin.take().unwrap().write_all(json.to_string().as_bytes()).unwrap();
    let o = child.wait_with_output().unwrap();
    assert!(o.stdout.is_empty(), "a hook before an edit must print nothing: {}", String::from_utf8_lossy(&o.stdout));
    (o.status.success(), started.elapsed())
}

// An AI tool working from the main project edits a file in a new worktree. Its hook before
// the edit links the worktree while its files are untouched, so even with a Git filter it
// is a Try, and the edit after is recorded there.
#[test]
fn the_hook_before_an_edit_links_a_worktree_while_it_is_untouched() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let main = t.path().join("shop");
    fs::create_dir_all(&main).unwrap();
    run(&main, &home, "git", &["init", "-q"]);
    run(&main, &home, "git", &["config", "filter.up.clean", "tr a-z A-Z"]);
    run(&main, &home, "git", &["config", "filter.up.smudge", "tr A-Z a-z"]);
    fs::write(main.join(".gitattributes"), "*.txt filter=up\n").unwrap();
    fs::write(main.join(".gitignore"), ".claude/\n").unwrap();
    fs::write(main.join("app.txt"), "one\n").unwrap();
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "start"]);
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "agent");
    let file = wt.join("app.txt");
    let input = serde_json::json!({
        "hook_event_name": "PreToolUse", "session_id": "s1", "cwd": main,
        "tool_name": "Edit", "tool_input": { "file_path": file }
    });
    let (ok, _) = hook(&main, &home, "start", &input, &[]);
    assert!(ok);
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("agent"), "not linked before the edit");
    fs::write(&file, "one, changed\n").unwrap();
    let mut after = input.clone();
    after["hook_event_name"] = "PostToolUse".into();
    assert!(hook(&main, &home, "edit", &after, &[]).0);
    assert!(!wt.join(".asqu").exists());
    let (ok, out) = attempt(&main, &home, &["try", "keep", "agent", "--yes"]);
    assert!(ok, "{out}");
    assert_eq!(text(&main.join("app.txt")), "one, changed\n");
}

// The hook before an edit always lets the edit go ahead, quickly, even when git never
// answers or the input makes no sense.
#[cfg(unix)]
#[test]
fn the_hook_before_an_edit_never_holds_the_edit_up() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "stuck");
    let pipe = main.join(".git/never");
    assert!(Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    let mut config = fs::read_to_string(main.join(".git/config")).unwrap();
    config.push_str(&format!("[include]\n\tpath = {}\n", pipe.display()));
    fs::write(main.join(".git/config"), config).unwrap();
    let input = serde_json::json!({
        "hook_event_name": "PreToolUse", "cwd": main, "tool_input": { "file_path": wt.join("app.txt") }
    });
    let (ok, took) = hook(&main, &home, "start", &input, &[]);
    assert!(ok);
    assert!(took < std::time::Duration::from_secs(15), "took {took:?}");
    let (ok, _) = hook(&main, &home, "start", &serde_json::json!("not what a tool sends"), &[]);
    assert!(ok);
}

// Hooks an older Asqu set are brought up to date by the next event, with no `asqu setup`.
#[test]
fn hooks_an_older_asqu_set_are_brought_up_to_date_by_themselves() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    fs::create_dir_all(main.join(".claude")).unwrap();
    let old = OLD_CLAUDE_HOOKS;
    fs::write(main.join(".claude/settings.local.json"), old).unwrap();
    let status = run(&main, &home, ASQU, &["status"]);
    assert!(status.contains("on   Claude Code records each request"), "{status}");
    let input = serde_json::json!({ "hook_event_name": "Stop", "session_id": "s1", "cwd": main });
    assert!(hook(&main, &home, "done", &input, &[]).0);
    let now = fs::read_to_string(main.join(".claude/settings.local.json")).unwrap();
    assert!(now.contains("PreToolUse") && now.contains("SessionStart"), "{now}");
    // Only once: a hook the person then takes out stays out.
    let mut v: serde_json::Value = serde_json::from_str(&now).unwrap();
    v["hooks"].as_object_mut().unwrap().remove("PreToolUse");
    fs::write(main.join(".claude/settings.local.json"), v.to_string()).unwrap();
    assert!(hook(&main, &home, "done", &input, &[]).0);
    let again = fs::read_to_string(main.join(".claude/settings.local.json")).unwrap();
    assert!(!again.contains("PreToolUse"), "a hook the person took out came back: {again}");
}

/// The three hooks Asqu 0.2.1's `asqu setup` wrote for Claude Code.
const OLD_CLAUDE_HOOKS: &str = r#"{"hooks":{
 "UserPromptSubmit":[{"hooks":[{"type":"command","command":"asqu event prompt --ai \"Claude Code\""}]}],
 "PostToolUse":[{"matcher":"Edit|Write|MultiEdit|NotebookEdit","hooks":[{"type":"command","command":"asqu event edit --ai \"Claude Code\""}]}],
 "Stop":[{"hooks":[{"type":"command","command":"asqu event done --ai \"Claude Code\""}]}]}}"#;

// The update only adds, and only to hooks left as setup wrote them: a settings file with no
// Asqu hook, a person's own wrapper, or hooks they partly took out are never changed.
#[test]
fn hooks_are_only_ever_added_to_what_setup_wrote() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    fs::create_dir_all(main.join(".claude")).unwrap();
    let settings = main.join(".claude/settings.local.json");
    let input = serde_json::json!({ "hook_event_name": "Stop", "session_id": "s1", "cwd": main });
    let wrapper = OLD_CLAUDE_HOOKS.replace(r#"asqu event done --ai \"Claude Code\""#, r#"asqu event done --ai \"Claude Code\" && my-notify"#);
    let only_stop = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"asqu event done --ai \"Claude Code\""}]}]}}"#;
    for (what, text) in [
        ("empty hooks", r#"{"hooks":{}}"#.to_string()),
        ("an empty list", r#"{"hooks":{"Stop":[]}}"#.to_string()),
        ("a group with no hooks", r#"{"hooks":{"Stop":[{"hooks":[]}]}}"#.to_string()),
        ("the person's own wrapper", wrapper),
        ("only some of Asqu's hooks", only_stop.to_string()),
    ] {
        fs::write(&settings, &text).unwrap();
        assert!(hook(&main, &home, "done", &input, &[]).0);
        assert_eq!(fs::read_to_string(&settings).unwrap(), text, "{what} was changed");
    }
    fs::write(&settings, r#"{"hooks":{}}"#).unwrap();
    let status = run(&main, &home, ASQU, &["status"]);
    assert!(status.contains("off  Claude Code records each request"), "{status}");
}

// A file in a worktree of another project, named in a tool's input, never makes Asqu act
// there: no history is started and nothing is linked in that project.
#[test]
fn a_hook_never_acts_on_another_projects_worktree() {
    let (t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let other = t.path().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("b.txt"), "b\n").unwrap();
    fs::write(other.join(".gitignore"), "wts/\n").unwrap();
    run(&other, &home, "git", &["init", "-q"]);
    run(&other, &home, "git", &["add", "."]);
    run(&other, &home, "git", &["commit", "-qm", "b"]);
    run(&other, &home, "git", &["worktree", "add", "-q", "wts/w", "-b", "w"]);
    let file = other.join("wts/w/b.txt");
    for kind in ["start", "edit"] {
        let input = serde_json::json!({
            "hook_event_name": if kind == "start" { "PreToolUse" } else { "PostToolUse" },
            "session_id": "s1", "cwd": main, "tool_input": { "file_path": file }
        });
        assert!(hook(&main, &home, kind, &input, &[]).0);
    }
    assert!(!other.join(".asqu").exists(), "a history was started in another project");
    assert!(!other.join("wts/w/.asqu").exists(), "a history was started in another project's worktree");
    // Once that project has a history of its own, a hook in this project still leaves it alone.
    run(&other, &home, ASQU, &["save", "-w", "Its own"]);
    let input = serde_json::json!({ "hook_event_name": "PreToolUse", "cwd": main, "tool_input": { "file_path": file } });
    assert!(hook(&main, &home, "start", &input, &[]).0);
    assert!(run(&other, &home, ASQU, &["try", "list"]).contains("No Tries yet"));
}

// A tool with no hook before edits: its hook after the edit links the worktree first, so
// the edit is the Try's (not the main project's).
#[test]
fn the_hook_after_an_edit_links_a_new_worktree_first() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "later");
    let file = wt.join("app.txt");
    fs::write(&file, "one\ntwo\nthree\nfour\n").unwrap();
    let input = serde_json::json!({
        "hook_event_name": "PostToolUse", "session_id": "s1", "cwd": main, "tool_input": { "file_path": file }
    });
    assert!(hook(&main, &home, "edit", &input, &[]).0);
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("later"));
    let (ok, out) = attempt(&main, &home, &["try", "keep", "later", "--yes"]);
    assert!(ok, "{out}");
    assert_eq!(text(&main.join("app.txt")), "one\ntwo\nthree\nfour\n");
}

// A link planted where Asqu might write a settings file's new copy is never written through:
// the file it points to stays as it was, and the settings file stays a plain file.
#[cfg(unix)]
#[test]
fn updating_hooks_never_writes_through_a_planted_link() {
    let (t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    fs::create_dir_all(main.join(".claude")).unwrap();
    let settings = main.join(".claude/settings.local.json");
    fs::write(&settings, OLD_CLAUDE_HOOKS).unwrap();
    let victim = t.path().join("victim.txt");
    fs::write(&victim, "precious").unwrap();
    std::os::unix::fs::symlink(&victim, main.join(".claude/settings.local.asqu-new")).unwrap();
    let input = serde_json::json!({ "hook_event_name": "Stop", "session_id": "s1", "cwd": main });
    assert!(hook(&main, &home, "done", &input, &[]).0);
    assert_eq!(fs::read_to_string(&victim).unwrap(), "precious");
    assert!(!fs::symlink_metadata(&settings).unwrap().file_type().is_symlink());
    assert!(fs::read_to_string(&settings).unwrap().contains("PreToolUse"));
}

// Hooks run from a worktree never rewrite the main project's settings file (the tool there
// doesn't read it, and the change would show up in the main project).
#[test]
fn a_hook_in_a_worktree_leaves_the_main_projects_settings_alone() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    fs::create_dir_all(main.join(".claude")).unwrap();
    let settings = main.join(".claude/settings.local.json");
    fs::write(&settings, OLD_CLAUDE_HOOKS).unwrap();
    let wt = worktree(&main, &home, "side");
    let input = serde_json::json!({ "hook_event_name": "Stop", "session_id": "s1", "cwd": wt });
    assert!(hook(&wt, &home, "done", &input, &[]).0);
    assert_eq!(fs::read_to_string(&settings).unwrap(), OLD_CLAUDE_HOOKS);
}

// A worktree with a history of its own stays a separate project: a hook never links it.
#[test]
fn a_hook_leaves_a_worktree_with_its_own_history_alone() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "own");
    fs::create_dir_all(wt.join(".asqu")).unwrap();
    let input = serde_json::json!({
        "hook_event_name": "PreToolUse", "session_id": "s1", "cwd": main, "tool_input": { "file_path": wt.join("app.txt") }
    });
    assert!(hook(&main, &home, "start", &input, &[]).0);
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("No Tries yet"));
}

// Settings changed by hand after `asqu setup` (a hook taken out) are never changed back.
#[test]
fn a_hand_edit_after_setup_is_kept() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    fs::create_dir_all(main.join(".claude")).unwrap();
    let (ok, out) = attempt_with(&main, &home, &["setup", "--yes", "--no-background", "--ai", "claude-code"]);
    assert!(ok, "{out}");
    let settings = main.join(".claude/settings.local.json");
    let mut v: serde_json::Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    v["hooks"].as_object_mut().unwrap().remove("PreToolUse");
    fs::write(&settings, v.to_string()).unwrap();
    let input = serde_json::json!({ "hook_event_name": "Stop", "session_id": "s1", "cwd": main });
    assert!(hook(&main, &home, "done", &input, &[]).0);
    assert!(!fs::read_to_string(&settings).unwrap().contains("PreToolUse"));
}

// A lone hook for the request text records nothing, so it doesn't count as "on".
#[test]
fn only_hooks_that_record_count_as_on() {
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    fs::create_dir_all(main.join(".claude")).unwrap();
    fs::write(
        main.join(".claude/settings.local.json"),
        r#"{"hooks":{"UserPromptSubmit":[{"hooks":[{"type":"command","command":"asqu event prompt --ai \"Claude Code\""}]}]}}"#,
    )
    .unwrap();
    let status = run(&main, &home, ASQU, &["status"]);
    assert!(status.contains("off  Claude Code records each request"), "{status}");
}

fn attempt_with(dir: &Path, home: &Path, args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_asqu-test-person"))
        .args(args)
        .current_dir(dir)
        .env("ASQU_HOME", home)
        .env("ASQU_NO_SERVICE", "1")
        .env("ASQU_TEST_NOT_AI", "1")
        .env_remove("CLAUDECODE")
        .output()
        .unwrap();
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

// Git not answering just now (not found, say) is not taken as "not a Try": the next hook
// links the worktree. A clear "not a Try" is remembered, so later hooks don't try again.
#[test]
fn only_a_clear_not_a_try_is_remembered() {
    let (t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "later");
    let empty = t.path().join("no-git");
    fs::create_dir_all(&empty).unwrap();
    let input = serde_json::json!({
        "hook_event_name": "PreToolUse", "session_id": "s1", "cwd": main, "tool_input": { "file_path": wt.join("app.txt") }
    });
    assert!(hook(&main, &home, "start", &input, &[("PATH", empty.to_str().unwrap())]).0);
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("No Tries yet"));
    let notes = |home: &Path| fs::read_dir(home.join("busy")).map(|d| d.filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().ends_with(".unlinkable")).count()).unwrap_or(0);
    assert_eq!(notes(&home), 0, "a git failure was remembered as \"not a Try\"");
    assert!(hook(&main, &home, "start", &input, &[]).0);
    assert!(run(&main, &home, ASQU, &["try", "list"]).contains("later"));
}

#[test]
fn a_worktree_that_isnt_a_try_is_tried_once() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let main = t.path().join("shop");
    fs::create_dir_all(&main).unwrap();
    run(&main, &home, "git", &["init", "-q"]);
    run(&main, &home, "git", &["config", "filter.up.clean", "tr a-z A-Z"]);
    run(&main, &home, "git", &["config", "filter.up.smudge", "tr A-Z a-z"]);
    fs::write(main.join(".gitattributes"), "*.txt filter=up\n").unwrap();
    fs::write(main.join(".gitignore"), ".claude/\n").unwrap();
    fs::write(main.join("app.txt"), "one\n").unwrap();
    run(&main, &home, "git", &["add", "."]);
    run(&main, &home, "git", &["commit", "-qm", "start"]);
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    let wt = worktree(&main, &home, "edited");
    fs::write(wt.join("app.txt"), "one, changed early\n").unwrap();
    let input = serde_json::json!({
        "hook_event_name": "PostToolUse", "session_id": "s1", "cwd": main, "tool_input": { "file_path": wt.join("app.txt") }
    });
    assert!(hook(&main, &home, "edit", &input, &[]).0);
    let notes = fs::read_dir(home.join("busy")).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().ends_with(".unlinkable")).count();
    assert_eq!(notes, 1);
    assert!(!wt.join(".asqu").exists(), "a hook started a history in the worktree");
}

// A settings file only its owner may read stays that way when Asqu adds hooks to it.
#[cfg(unix)]
#[test]
fn updating_hooks_keeps_who_may_read_the_file() {
    use std::os::unix::fs::PermissionsExt;
    let (_t, home, main) = project();
    run(&main, &home, ASQU, &["save", "-w", "Start"]);
    fs::create_dir_all(main.join(".claude")).unwrap();
    let settings = main.join(".claude/settings.local.json");
    fs::write(&settings, OLD_CLAUDE_HOOKS).unwrap();
    fs::set_permissions(&settings, fs::Permissions::from_mode(0o600)).unwrap();
    let input = serde_json::json!({ "hook_event_name": "Stop", "session_id": "s1", "cwd": main });
    assert!(hook(&main, &home, "done", &input, &[]).0);
    assert!(fs::read_to_string(&settings).unwrap().contains("PreToolUse"));
    assert_eq!(fs::metadata(&settings).unwrap().permissions().mode() & 0o777, 0o600);
}
