//! `asqu event`: one way in for every AI tool, with nothing specific to any of them.
//!
//! Most AI coding tools can run a command when something happens ("hooks"). Each points
//! the same command at Asqu:
//!
//! ```text
//! asqu event prompt --ai "Codex"    # the person sent a request
//! asqu event edit   --ai "Codex"    # the AI changed files
//! asqu event done   --ai "Codex"    # the AI finished its turn
//! ```
//!
//! Whatever the tool sends on its input (usually JSON) is read generously: the request
//! text, a session id, the edited file and the folder are picked out from the field names
//! tools commonly use, so no tool needs its own code. Without the kind argument, it's
//! worked out from the tool's own event name where one is given.
//!
//! An event never gets in the AI's way: problems are reported quietly and it always
//! succeeds, and nothing is printed on standard output (some tools show that to the AI).

use crate::store::{Store, Why};
use anyhow::Result;
use serde_json::Value;
use std::path::PathBuf;

const MAX_REQUEST_CHARS: usize = 500;
/// How long a hook run before an edit may take, at most: the edit then goes ahead anyway.
pub const START_LIMIT: std::time::Duration = std::time::Duration::from_secs(8);
/// How long an AI's request waits, at most, for newer work from the Hub.
const PROMPT_HUB_LIMIT: std::time::Duration = std::time::Duration::from_secs(4);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Before the AI changes files (a session starting, or just before an edit): only
    /// links a Git worktree as a Try while its files are still untouched. Never saves.
    Start,
    Prompt,
    Edit,
    Done,
}

impl Kind {
    pub fn parse(word: &str) -> Option<Kind> {
        // Our own words, plus the event names tools commonly use for the same moments.
        let w: String = word.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        match w.as_str() {
            "start" | "sessionstart" | "pretooluse" | "beforetool" | "prewritecode" | "pretool" | "beforefileedit" => {
                Some(Kind::Start)
            }
            "prompt" | "userpromptsubmit" | "beforesubmitprompt" | "promptsubmit" | "userprompt" | "beforeagent" => {
                Some(Kind::Prompt)
            }
            "edit" | "posttooluse" | "afterfileedit" | "aftertool" | "afteredit" | "fileedit" | "filechange"
            | "posttool" | "aftertooluse" => Some(Kind::Edit),
            "done" | "stop" | "afteragent" | "sessionend" | "turnend" | "agentstop" | "taskcomplete" | "end" => {
                Some(Kind::Done)
            }
            _ => None,
        }
    }
}

/// The kind of event a tool's input names, when its settings don't say.
pub fn kind_in(input: &str) -> Option<Kind> {
    let v: Value = serde_json::from_str(input.trim()).ok()?;
    top_str(&v, &["hook_event_name", "hookEventName", "event", "event_name", "eventName", "agent_action_name", "hook", "type"])
        .and_then(|e| Kind::parse(&e))
}

/// The first text value found under any of `keys`, at the top level only. Used for what
/// decides where and how Asqu acts (folder, event, session): never taken from inside the
/// AI's own tool input, which the AI controls.
fn top_str(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_str).map(str::to_string))
}

/// The first text value found under any of `keys`, at the top level or one level down
/// (for the request text and the edited file, which some tools nest).
fn find_str(v: &Value, keys: &[&str]) -> Option<String> {
    let direct = |obj: &Value| keys.iter().find_map(|k| obj.get(*k).and_then(Value::as_str).map(str::to_string));
    if let Some(s) = direct(v) {
        return Some(s);
    }
    v.as_object()?.values().filter(|x| x.is_object()).find_map(direct)
}

fn find_path(v: &Value) -> Option<PathBuf> {
    if let Some(p) = find_str(v, &["file_path", "filePath", "path", "file", "target_file"]) {
        return Some(PathBuf::from(p));
    }
    // A list of edited files: the first one is enough to tell which folder it's in.
    ["files", "edited_files", "paths", "file_paths"]
        .iter()
        .find_map(|k| v.get(*k).and_then(Value::as_array))
        .and_then(|a| a.first())
        .and_then(|f| f.as_str().map(str::to_string).or_else(|| f.get("path").and_then(Value::as_str).map(str::to_string)))
        .map(PathBuf::from)
}

/// Takes out notes some AI tools add to the person's message behind the scenes (blocks
/// like `<system-reminder>…</system-reminder>`), keeping only what the person wrote.
fn person_words(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find("<system-reminder>") {
        out.push_str(&rest[..start]);
        match rest[start..].find("</system-reminder>") {
            Some(end) => rest = &rest[start + end + "</system-reminder>".len()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

fn shorten(s: &str) -> String {
    let s = person_words(s);
    let s = s.trim();
    if s.chars().count() <= MAX_REQUEST_CHARS {
        s.to_string()
    } else {
        s.chars().take(MAX_REQUEST_CHARS).collect::<String>() + "…"
    }
}

/// Handles one event. `kind` comes from the command line if the tool's settings name it;
/// otherwise from the tool's own event name in `input`.
pub fn handle(kind: Option<Kind>, ai: Option<&str>, input: &str, actor: &str) -> Result<()> {
    let v: Value = serde_json::from_str(input.trim()).unwrap_or(Value::Null);
    let kind = kind.or_else(|| {
        top_str(&v, &["hook_event_name", "hookEventName", "event", "event_name", "eventName", "agent_action_name", "hook", "type"])
            .and_then(|e| Kind::parse(&e))
    });
    let Some(kind) = kind else { return Ok(()) }; // not an event Asqu needs
    let session = top_str(
        &v,
        &["session_id", "sessionId", "conversation_id", "conversationId", "trajectory_id", "thread_id", "threadId", "chat_id"],
    )
    .unwrap_or_else(|| "default".into());
    let here = std::env::current_dir()?;
    let cwd = v
        .get("workspace_roots")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| top_str(&v, &["cwd", "working_directory", "workingDirectory", "project_dir", "projectDir"]))
        .map(PathBuf::from)
        .unwrap_or_else(|| here.clone());
    // A history is only ever started in the folder the tool ran Asqu from; elsewhere,
    // Asqu only records into a project that already has one.
    let same_place = cwd.canonicalize().ok() == here.canonicalize().ok();
    if !same_place && Store::find_root(&cwd).is_none() {
        return Ok(());
    }
    // An AI tool started in the home folder (not in any project): nothing to record, and
    // nothing to say about it on every edit.
    if Store::find_root(&cwd).is_none() {
        let top = cwd.ancestors().find(|d| crate::store::is_working_copy(d)).unwrap_or(&cwd);
        if Store::not_a_project(top).is_some() {
            return Ok(());
        }
    }
    let why = |store: &Store| -> Result<Why> {
        Ok(Why {
            request: store.session_prompt(&session)?.unwrap_or_default(),
            actor: actor.into(),
            agent: ai.map(str::to_string),
            session: Some(session.clone()),
            ..Default::default()
        })
    };

    // The file the tool is about to change or has changed, if it names one.
    let named = find_path(&v).map(|p| if p.is_relative() { cwd.join(p) } else { p });
    // Asqu's hooks this tool already has are kept up to date (new steps added) by themselves.
    // Only from the project's own folder: from a worktree, the main project's settings file
    // (which the tool there doesn't read) is left alone.
    let in_worktree = {
        let canon = |p: Option<PathBuf>| p.and_then(|p| p.canonicalize().ok());
        canon(Store::find_root(&cwd)) != canon(Store::files_root(&cwd))
    };
    if let (Some(ai), Some(root), false) = (ai, Store::find_root(&cwd), in_worktree) {
        crate::aitools::refresh_if_ours(&root, ai);
    }

    match kind {
        Kind::Start => {
            // A Git worktree of this project about to be changed: linked as a Try now, while
            // its files are still the ones it started from. Nothing else: no save, and no
            // history is started.
            link_worktree_at(named.as_deref().unwrap_or(&cwd), &cwd, true);
        }
        Kind::Prompt => {
            // Some tools pass the request in an environment variable instead.
            let prompt = find_str(&v, &["prompt", "user_prompt", "userPrompt", "message", "text", "input", "query"])
                .or_else(|| std::env::var("USER_PROMPT").ok())
                .unwrap_or_default();
            if prompt.trim().is_empty() {
                return Ok(());
            }
            let mut store = Store::open_or_create(&cwd)?;
            if store.try_for_path(&cwd).is_none() {
                // The AI starts from everyone's latest work: newer saves on the Hub are
                // brought in first (briefly, quietly; whatever doesn't arrive in time comes
                // later). Then files aren't changed under it until its turn ends.
                let _ = crate::hub::receive_and_record(&mut store, Some(PROMPT_HUB_LIMIT), Some(&session));
                crate::hub::turn_started(store.root(), &session);
            }
            store.set_session_prompt(&session, &shorten(&prompt))?;
            if let Some(name) = store.try_for_path(&cwd) {
                // Asked inside a Try's folder (a worktree, say): it labels that Try's saves,
                // not the main project's.
                store.set_try_intent(&name, &shorten(&prompt))?;
            } else {
                // Also label saves by anything else (the watcher, say) during this task.
                store.set_intent(&shorten(&prompt))?;
            }
        }
        Kind::Edit => {
            // A worktree changed by a tool working from the main project: linked first (a
            // tool with no hook before edits gets here first).
            if let Some(p) = &named {
                link_worktree_at(p, &cwd, false);
            }
            let mut store = Store::open_or_create(&cwd)?;
            let why = why(&store)?;
            // An edit inside a Try's folder belongs to that Try, not the main project.
            // The edited file says which it is; only when the tool names none, the folder the
            // tool is working in does.
            let in_try = match find_path(&v) {
                Some(p) => store.try_for_path(&p),
                None => store.try_for_path(&cwd),
            };
            if let Some(name) = in_try {
                store.save_try(&name, &why)?;
            } else {
                store.save(&why)?;
            }
        }
        Kind::Done => {
            let mut store = Store::open_or_create(&cwd)?;
            let why = why(&store)?;
            if let Some(name) = store.try_for_path(&cwd) {
                store.save_try(&name, &why)?; // work done in a Try's folder belongs to that Try
                store.clear_try_intent(&name)?; // the task is finished
            } else {
                crate::hub::turn_ended(store.root(), &session); // work from the Hub may come in again
                store.save(&why)?;
                store.clear_intent(); // the task is finished
            }
        }
    }
    Ok(())
}

/// Links the Git worktree holding `path` as a Try of its main project, if it isn't linked
/// yet (when it is, this returns at once). Only a worktree of the project the tool is
/// working in (`cwd`), or the worktree the tool runs in itself: a file named in a tool's
/// input never makes Asqu act on another project. Only links: it never starts a history
/// and never saves. Problems are left to the next save.
///
/// `quick`: the run before an edit, which has a time limit. If an earlier such run was cut
/// off part-way, the link is left to the hook after the edit (with no limit), so a slow
/// link never holds up each edit.
fn link_worktree_at(path: &std::path::Path, cwd: &std::path::Path, quick: bool) {
    let Some(top) = path.ancestors().find(|d| crate::store::is_working_copy(d)) else { return };
    if !top.join(".git").is_file() || top.join(crate::store::DIR).exists() {
        return; // a project of its own (not a worktree, or a worktree with its own history)
    }
    let Some(main) = crate::worktree::main_of(top) else { return };
    let canon = |p: &std::path::Path| p.canonicalize().ok();
    let tools_project = Store::find_root(cwd).and_then(|r| canon(&r));
    let runs_in_it = canon(cwd).zip(canon(top)).is_some_and(|(c, t)| c.starts_with(t));
    if !(runs_in_it || (tools_project.is_some() && tools_project == canon(&main))) {
        return;
    }
    if runs_in_it && !quick {
        return; // after an edit inside it, the save that follows links it (said once)
    }
    // Keyed on which worktree this is, so a new worktree made later at the same place is
    // tried afresh.
    let id = crate::worktree::identity(top);
    let note = |what: &str| {
        canon(top).zip(id.clone()).and_then(|(t, id)| {
            let key = crate::hash::hex(&crate::hash::of(format!("{}\n{id}", t.to_string_lossy()).as_bytes()));
            crate::sign::home().map(|h| h.join("busy").join(format!("{key}.{what}")))
        })
    };
    let recent = |m: &Option<PathBuf>| {
        m.as_ref().is_some_and(|m| {
            std::fs::metadata(m)
                .and_then(|md| md.modified())
                .is_ok_and(|t| t.elapsed().is_ok_and(|e| e < std::time::Duration::from_secs(24 * 3600)))
        })
    };
    let write = |m: &Option<PathBuf>| {
        if let Some(m) = m {
            let _ = m.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(m, b"");
        }
    };
    // A worktree tried in full and found not to be a Try isn't tried again (or said again)
    // on every edit; a new day, or a manual `asqu save` there, tries again.
    let unlinkable = note("unlinkable");
    let slow = note("linking");
    if recent(&unlinkable) || (quick && recent(&slow)) {
        return;
    }
    if quick {
        write(&slow);
    }
    let result = Store::link_only(&main, top);
    if let Some(m) = &slow {
        let _ = std::fs::remove_file(m);
    }
    // Only a clear "not a Try" is remembered; no answer just now (git missing or slow, a
    // link that failed part-way) is tried again.
    if matches!(result, crate::store::Link::NotATry) {
        write(&unlinkable);
    }
}
