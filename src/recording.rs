//! The recording check: is Asqu saving this project by itself, and if not, what's off?
//!
//! Answers four plain questions, each with what fixes it (often a command) when the answer
//! is "no": are AI tools' hooks on, is the note for AI tools in place (and visible to
//! Claude Code), is something saving the other changes, and is the project backed up.
//!
//! Cheap enough to run on every `asqu save`: it only reads a few small files and never
//! starts another program. It never fails a command: anything it can't read counts as off.

use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// The file a running watcher refreshes, inside the project's `.asqu` folder.
pub const MARKER: &str = "watching";
/// How often a watcher refreshes it: well inside the time it counts as fresh.
pub fn refresh() -> Duration {
    (fresh() / 3).min(Duration::from_secs(5))
}
/// Older than this, the watcher is taken to have stopped (Ctrl+C can't clean up).
fn fresh() -> Duration {
    // Development and test builds can shorten it, so tests needn't wait.
    if cfg!(debug_assertions) {
        if let Some(ms) = std::env::var("ASQU_WATCH_FRESH_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
            return Duration::from_millis(ms);
        }
    }
    Duration::from_secs(15)
}

/// Notes that something is saving this project right now. Never through a link planted
/// at the marker's name: the file is replaced, not written through.
pub fn touch_marker(root: &Path) {
    let dir = root.join(crate::store::DIR);
    if dir.is_dir() && !fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
        let _ = crate::store::write_file_safely(&dir.join(MARKER), std::process::id().to_string().as_bytes());
    }
}

/// Takes the note away again (a watcher that stops cleanly), unless another saver has
/// written it since.
pub fn clear_marker(root: &Path) {
    let path = root.join(crate::store::DIR).join(MARKER);
    if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        let _ = fs::remove_file(&path);
        return;
    }
    if fs::read_to_string(&path).is_ok_and(|t| t.trim() == std::process::id().to_string()) {
        let _ = fs::remove_file(&path);
    }
}

/// Is something saving this project right now (`asqu watch`, `asqu open`, the helper)?
pub fn watching_now(root: &Path) -> bool {
    // Only a plain file counts: a link could point at anything that changes often.
    fs::symlink_metadata(root.join(crate::store::DIR).join(MARKER))
        .ok()
        .filter(|m| m.is_file())
        .and_then(|m| m.modified().ok())
        .and_then(|t| SystemTime::now().duration_since(t).ok().or(Some(Duration::ZERO)))
        .is_some_and(|age| age < fresh())
}

/// One answer.
#[derive(Debug, Clone)]
pub struct Item {
    /// Short id for programs: `hooks:<tool>`, `note`, `claude`, `saving`, `backup`.
    pub key: String,
    pub on: bool,
    /// What it is, in plain words, e.g. "Cursor records each request".
    pub what: String,
    /// The same, as a short name for a list: "Cursor's hooks".
    pub short: String,
    /// When off: why, in a few words.
    pub why_off: Option<String>,
    /// When off: what fixes it, in plain words for the person (often a command).
    pub fix: Option<String>,
    /// Part of saving by itself (hooks, note, saving). Backup isn't: it's a copy elsewhere.
    pub saving: bool,
}

pub struct Recording {
    pub items: Vec<Item>,
}

impl Recording {
    pub fn all_on(&self) -> bool {
        self.items.iter().all(|i| i.on)
    }

    /// Only the parts of saving by itself that are off.
    pub fn saving_off(&self) -> Vec<&Item> {
        self.items.iter().filter(|i| i.saving && !i.on).collect()
    }

    /// The full block, as printed after the first save and by `asqu status`.
    pub fn block(&self) -> String {
        let mut out = vec!["Recording:".to_string()];
        for i in &self.items {
            if i.on {
                out.push(format!("  on   {}", i.what));
            } else {
                let why = i.why_off.as_deref().map(|w| format!(" ({w})")).unwrap_or_default();
                let fix = i.fix.as_deref().map(|f| format!(". Fix: {f}")).unwrap_or_default();
                out.push(format!("  off  {}{why}{fix}", i.what));
            }
        }
        out.join("\n")
    }

    /// One line: "Recording: all on." or what's off. For `asqu status` when nothing is off.
    pub fn line(&self) -> String {
        if self.all_on() {
            return "Recording: all on (AI requests, other changes and backup).".into();
        }
        let off: Vec<&str> = self.items.iter().filter(|i| !i.on).map(|i| i.what.as_str()).collect();
        format!("Recording: off for {}. See `asqu status`.", off.join("; "))
    }

    /// The reminder after a later `asqu save`, only while saving by itself is off.
    pub fn save_reminder(&self) -> Option<String> {
        let off = self.saving_off();
        if off.is_empty() {
            return None;
        }
        let what: Vec<&str> = off.iter().map(|i| i.short.as_str()).collect();
        Some(format!(
            "Asqu isn't saving everything here by itself. Off: {}. The person can switch {} on with `asqu setup` (`asqu status` shows the details).",
            what.join(", "),
            if off.len() == 1 { "it" } else { "them" }
        ))
    }

    /// For a Try's own folder (a Git worktree): saved by itself only while the background
    /// helper is saving the main project and the Try is open (it saves open Tries too).
    pub fn for_worktree(mut self, store: &crate::store::Store, name: &str) -> Self {
        if store.helper_saves_try(name) {
            return self;
        }
        let status = store.try_status(name).unwrap_or_default();
        let closed = status == "kept" || status == "tossed";
        let own_folder = !store.is_worktree_try(name);
        let stopped_keep = store.combined_note(name).is_some();
        for i in self.items.iter_mut().filter(|i| i.key == "saving") {
            i.on = false;
            i.what = "Other changes in this folder are saved by themselves".into();
            if own_folder {
                i.why_off = Some("the background helper saves only the main project and its Git worktrees".into());
                i.fix = Some("edits here are saved when an AI tool with Asqu's hooks finishes a request, or with `asqu save` here".into());
            } else if stopped_keep {
                i.why_off = Some("a keep of this Try stopped on the way, and the helper waits for its files to be put back".into());
                i.fix = Some("run `asqu save` here (or let an AI hook do it): the Try's own files go back, then it is saved by itself again".into());
            } else if closed {
                i.why_off = Some(format!("this Try was {status}, so the background helper leaves it alone"));
                i.fix = Some("run `asqu save` here to open the Try again and record the edits".into());
            } else {
                i.why_off = Some("the background helper isn't saving this project".into());
                i.fix = Some(format!(
                    "the person can run `asqu setup` in {}; until then edits here are saved when an AI tool with Asqu's hooks finishes a request, or with `asqu save` here",
                    store.root().display()
                ));
            }
        }
        self
    }

    pub fn to_json(&self) -> Value {
        json!({
            "all_on": self.all_on(),
            "saving_by_itself": self.saving_off().is_empty(),
            "items": self.items.iter().map(|i| json!({
                "key": i.key,
                "on": i.on,
                "what": i.what,
                "why_off": i.why_off,
                "fix": i.fix,
            })).collect::<Vec<_>>(),
        })
    }
}

/// The recording check for the project at `root` (the main project, never a Try's folder).
pub fn check(root: &Path) -> Recording {
    let mut items = Vec::new();

    // AI tools found here: is Asqu's hook switched on in each?
    for tool in crate::aitools::detected(root) {
        let plan = crate::aitools::plan(root, tool);
        // Hooks an older Asqu set still record; the next event brings them up to date.
        let on = plan.as_ref().is_ok_and(|p| p.up_to_date) || (plan.is_ok() && crate::aitools::has_ours(root, tool));
        // A settings file Asqu can't read or won't change: setup can't fix that by itself.
        let (why_off, fix) = match &plan {
            Ok(_) if on => (None, None),
            Ok(_) => (Some("its hooks aren't set".to_string()), Some("asqu setup".to_string())),
            Err(e) => (Some(format!("{e:#}")), Some(format!("repair or move {} yourself, then run asqu setup", tool.file))),
        };
        items.push(Item {
            key: format!("hooks:{}", tool.id),
            on,
            what: format!("{} records each request", tool.name),
            short: format!("{}'s hooks", tool.name),
            why_off,
            fix,
            saving: true,
        });
    }

    // The note for AI tools.
    let note = crate::setup::note_state(root);
    let (on, why_off) = match note {
        crate::setup::NoteState::Current => (true, None),
        crate::setup::NoteState::Old => (false, Some("an older version".to_string())),
        crate::setup::NoteState::Missing => (false, Some("not there".to_string())),
    };
    items.push(Item {
        key: "note".into(),
        on,
        what: "Note for AI tools in AGENTS.md".into(),
        short: "the note for AI tools".into(),
        fix: (!on).then(|| "asqu setup".to_string()),
        why_off,
        saving: true,
    });
    // Claude Code reads CLAUDE.md instead of AGENTS.md when there is one.
    if crate::setup::claude_md_hides_note(root) {
        items.push(Item {
            key: "claude".into(),
            on: false,
            what: "Claude Code sees the note".into(),
            short: "Claude Code seeing the note".into(),
            why_off: Some("it reads CLAUDE.md, which doesn't include AGENTS.md".into()),
            fix: Some("asqu setup (it adds the line @AGENTS.md to the top of CLAUDE.md)".into()),
            saving: true,
        });
    }

    // Saving the other changes (made by people, or AI tools without hooks). Only a sign of
    // life counts: a login item the person switched off still has its file.
    let now = watching_now(root);
    let set_up = crate::helper::listed(root) && crate::helper::installed();
    let why_off = if now {
        None
    } else if set_up {
        Some(if cfg!(target_os = "macos") {
            "the background helper isn't saving it: it may be switched off in System Settings > General > \
             Login Items & Extensions, or not allowed into this folder (System Settings > Privacy & Security > Files and Folders)"
        } else if cfg!(windows) {
            "the background helper isn't saving it: it may be switched off in Settings > Apps > Startup"
        } else {
            "the background helper isn't saving it"
        }
        .to_string())
    } else {
        Some("nothing is watching this folder".to_string())
    };
    items.push(Item {
        key: "saving".into(),
        on: now,
        what: if now && set_up {
            "Other changes are saved by themselves (background helper, from login)".into()
        } else if now {
            "Other changes are saved by themselves (running now)".into()
        } else {
            "Other changes are saved by themselves".into()
        },
        short: "saving other changes".into(),
        fix: (!now).then(|| if set_up { "allow it in the place named above, then run `asqu setup` again" } else { "asqu setup (or keep `asqu watch` running)" }.to_string()),
        why_off,
        saving: true,
    });

    // A copy somewhere else.
    let (on, why_off, fix) = match crate::backup::last_result(root) {
        crate::backup::Last::NoPlace => {
            (false, Some("no backup place linked".to_string()), Some("asqu link <folder or s3://…> (or asqu link hub)".to_string()))
        }
        crate::backup::Last::Failed(e) => (false, Some(format!("the last backup failed: {e}")), Some("asqu backup".to_string())),
        crate::backup::Last::NotYet => (false, Some("not backed up yet".to_string()), Some("asqu backup".to_string())),
        crate::backup::Last::Ok => (true, None, None),
    };
    items.push(Item {
        key: "backup".into(),
        on,
        // Says where, when a place is linked: "another place" tells the person nothing.
        what: match crate::backup::place_names(root).as_slice() {
            [] => "Backed up to another place".into(),
            names => format!("Backed up to {}", names.join(" and ")),
        },
        short: "backup".into(),
        why_off,
        fix,
        saving: false,
    });

    Recording { items }
}
