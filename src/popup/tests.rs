//! Exercise the two passes using an in-process substitute for the OS only in
//! unit tests. No environment switch or executable can supply a popup answer.
use super::*;
use serde_json::json;

struct Project {
    store: Store,
    _dir: tempfile::TempDir,
    path: PathBuf,
    version: String,
}

impl Project {
    fn new(high: bool, check: Option<&str>) -> Self {
        static INIT: std::sync::Once = std::sync::Once::new();
        INIT.call_once(|| std::env::set_var("ASQU_HOME", std::env::temp_dir().join("asqu-test-home")));
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("app.js"), "before").unwrap();
        if let Some(cmd) = check {
            fs::write(root.join("asqu.toml"), format!("check = '{cmd}'\n")).unwrap();
        }
        let mut store = Store::open_or_create(root).unwrap();
        let path = store.start_try("layout", "Change layout", "test").unwrap();
        fs::write(path.join("app.js"), "after").unwrap();
        if high {
            fs::write(path.join("payments.js"), "new").unwrap();
        }
        let version = match store.keep_try("layout", KeepOptions::default(), "ai").unwrap() {
            KeepOutcome::NeedsApproval { fingerprint, .. } | KeepOutcome::CheckNeedsTrust { fingerprint, .. } => {
                fingerprint
            }
            other => panic!("expected a decision, got {other:?}"),
        };
        Self {
            store,
            _dir: dir,
            path,
            version,
        }
    }

    fn advise(&self, question: &str, choice: &str, why: &str) {
        crate::recommendation::record(
            &self.store,
            &json!({
                "name":"layout", "question":question, "choice":choice, "why":why,
                "fingerprint":self.version
            }),
        )
        .unwrap();
    }

    fn ask(&mut self, show: impl Fn(&Prompt) -> Answer) -> Result<KeepOutcome> {
        self.store.keep_via(
            "layout",
            KeepOptions::default(),
            "ai",
            KeepRoute::Ask(&self.version, &show),
        )
    }

    fn separate(&self) {
        assert_eq!(fs::read_to_string(self.store.root().join("app.js")).unwrap(), "before");
        assert_eq!(self.store.try_row("layout").unwrap().status, "open");
        assert!(!self.path.join("ran.txt").exists());
    }
}

#[test]
fn check_and_keep_must_each_have_advice_and_both_are_visible() {
    let mut p = Project::new(true, Some("echo ran > ran.txt"));
    p.advise("keep", "leave_separate", "Payments need more testing.");
    assert_eq!(
        p.ask(|_| panic!("incomplete review"))
            .unwrap_err()
            .downcast::<Stop>()
            .unwrap(),
        Stop::Missing("check")
    );
    p.advise("check", "proceed", "I reviewed the check.");
    let rejected = p
        .ask(|prompt| {
            let text = prompt.message();
            for detail in [
                "layout",
                "payments.js",
                "Leave these changes separate",
                "Payments need more testing.",
                "Run the check",
                "I reviewed the check.",
                "echo ran > ran.txt",
                "once",
            ] {
                assert!(text.contains(detail), "{text}");
            }
            Answer::Cancelled
        })
        .unwrap_err()
        .downcast::<Stop>()
        .unwrap();
    assert_eq!(rejected, Stop::Cancelled);
    assert_eq!(rejected.response()["kept"], false);
    p.separate();
    assert_eq!(
        p.ask(|_| Answer::Unavailable).unwrap_err().downcast::<Stop>().unwrap(),
        Stop::Unavailable
    );
    p.separate();
}

#[test]
fn verified_keep_runs_the_reviewed_check_once_without_trusting_it() {
    for high in [true, false] {
        let mut p = Project::new(high, Some("echo ok"));
        if high {
            p.advise("keep", "proceed", "I reviewed the payment changes.");
        }
        p.advise("check", "proceed", "This prints a message.");
        let calls = std::cell::Cell::new(0);
        let result = p
            .ask(|_| {
                calls.set(calls.get() + 1);
                Answer::Verified
            })
            .unwrap();
        assert_eq!(calls.get(), 1);
        assert!(matches!(
            result,
            KeepOutcome::Kept {
                check: Some(CheckResult { passed: true, .. }),
                ..
            }
        ));
        assert!(!crate::trust::check_is_trusted(p.store.root(), "echo ok"));
        assert_eq!(fs::read_to_string(p.store.root().join("app.js")).unwrap(), "after");
        assert_eq!(p.store.try_row("layout").unwrap().status, "kept");
        assert!(p.ask(|_| panic!("closed")).is_err());
    }
}

#[test]
fn verified_risky_keep_without_check_and_failed_check_are_distinct() {
    let mut p = Project::new(true, None);
    p.advise("keep", "proceed", "I reviewed this.");
    assert!(matches!(
        p.ask(|prompt| {
            assert!(prompt.message().contains("No check"));
            Answer::Verified
        })
        .unwrap(),
        KeepOutcome::Kept { check: None, .. }
    ));

    let mut p = Project::new(false, Some("exit 1"));
    p.advise("check", "proceed", "This only exits.");
    assert!(matches!(
        p.ask(|_| Answer::Verified).unwrap(),
        KeepOutcome::CheckFailed { .. }
    ));
    p.separate();
    assert!(!crate::trust::check_is_trusted(p.store.root(), "exit 1"));
}

#[test]
fn changes_while_the_popup_is_open_invalidate_even_a_verified_answer() {
    for change in ["try", "main", "check", "no_check", "advice"] {
        let mut p = Project::new(false, Some("echo ran > ran.txt"));
        p.advise("check", "proceed", "This writes one file.");
        let root = p.store.root().to_owned();
        let path = p.path.clone();
        let version = p.version.clone();
        let err = p
            .ask(|_| {
                match change {
                    "try" => fs::write(path.join("app.js"), "different").unwrap(),
                    "main" => fs::write(root.join("other.txt"), "new").unwrap(),
                    "check" => fs::write(root.join("asqu.toml"), "check = 'echo other > ran.txt'").unwrap(),
                    "no_check" => fs::write(root.join("asqu.toml"), "").unwrap(),
                    "advice" => {
                        crate::recommendation::record(
                            &Store::open_at(&root).unwrap(),
                            &json!({
                                "name":"layout", "question":"check", "choice":"leave_separate",
                                "why":"I changed my mind.", "fingerprint":version
                            }),
                        )
                        .unwrap();
                    }
                    _ => unreachable!(),
                }
                Answer::Verified
            })
            .unwrap_err();
        assert_eq!(err.downcast::<Stop>().unwrap(), Stop::Changed, "{change}");
        p.separate();
    }
}

#[test]
fn stale_request_never_turns_into_a_routine_keep_or_closes_an_empty_try() {
    let mut p = Project::new(true, None);
    p.advise("keep", "proceed", "I reviewed this.");
    fs::remove_file(p.path.join("payments.js")).unwrap();
    for text in ["after", "before"] {
        fs::write(p.path.join("app.js"), text).unwrap();
        assert_eq!(
            p.ask(|_| panic!("stale")).unwrap_err().downcast::<Stop>().unwrap(),
            Stop::Changed
        );
        p.separate();
    }
}
