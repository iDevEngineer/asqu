//! A Keep request can reach the desktop from any tool. The only positive
//! answer comes straight back from the OS on this call's stack. Never accept
//! a decision, a callback address, a helper path or a proof from the caller.

use crate::{
    describe, recommendation,
    risk::{Level, Risk},
    store::Changes,
    Store,
};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Prompt {
    fingerprint: String,
    heading: String,
    summary: String,
    advice: String,
    details: String,
    action: &'static str,
    reason: String,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Answer {
    Verified,
    Cancelled,
    Unavailable,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    Changed,
    Missing(&'static str),
    Cancelled,
    Unavailable,
}

impl Stop {
    pub(crate) fn response(&self) -> Value {
        let reason = match self {
            Self::Changed => "review_changed",
            Self::Missing(_) => "recommendation_needed",
            Self::Cancelled => "left_separate",
            Self::Unavailable => "verification_unavailable",
        };
        json!({"kept": false, "reason": reason, "next": self.to_string()})
    }
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Changed => write!(f, "The decision changed. Leave the work separate until the latest version is reviewed."),
            Self::Missing(question) => write!(f, "First give your recommendation for “{question}” on this version with asqu_try_recommend."),
            Self::Cancelled => write!(f, "The work is still separate. Do not ask again unless the person requests it."),
            Self::Unavailable => write!(f, "Asqu couldn't verify the decision on this computer. The work is still separate. Do not approve or skip the check for the person."),
        }
    }
}

impl std::error::Error for Stop {}

impl Prompt {
    pub(crate) fn new(
        store: &Store,
        name: &str,
        fingerprint: &str,
        changes: &Changes,
        risk: &Risk,
        command: Option<&str>,
    ) -> Result<Self> {
        let high = risk.level == Level::High;
        let needs_check = command.is_some_and(|cmd| !crate::trust::check_is_trusted(store.root(), cmd));
        if changes.is_empty() || (!high && !needs_check) {
            bail!(Stop::Changed);
        }
        let root = store.root().display().to_string();
        // Don't abbreviate or reinterpret a command or project name to make it fit.
        if [root.as_str(), command.unwrap_or_default()]
            .iter()
            .any(|s| s.chars().count() > 512 || s.chars().any(|c| c.is_control() || describe::is_hidden(c)))
        {
            bail!("Asqu can't show the full project name or check safely. The work is still separate.");
        }
        let mut notes = Vec::new();
        let mut add = |question: &'static str, positive: &str, negative: &str| -> Result<()> {
            let note = recommendation::for_view(store, name, question, fingerprint).ok_or(Stop::Missing(question))?;
            let choice = if note["choice"] == "proceed" {
                positive
            } else {
                negative
            };
            notes.push(format!("{choice}\n{}", note["why"].as_str().unwrap_or_default()));
            Ok(())
        };
        if high {
            add("keep", "Keep these changes", "Leave these changes separate")?;
        }
        if needs_check {
            add("check", "Run the check", "Do not run the check")?;
        }
        let project = store.root().file_name().unwrap_or_default().to_string_lossy();
        let heading = format!("Keep “{name}” in “{project}”?");
        let action = if command.is_some() {
            "Run check and keep"
        } else {
            "Keep changes"
        };
        let mut summary = match command {
            Some(_) => "Asqu will run the project’s check once on your computer. It runs project code and adds the changes only if the check passes.",
            None => "Asqu will add these changes to your main project. No check is configured.",
        }.to_string();
        if high {
            let reasons = describe::printable(&risk.reasons.join(", ")).replace("file(s)", "files");
            let short = reasons.chars().take(160).collect::<String>();
            let end = if short.len() < reasons.len() { "…" } else { "." };
            summary.push_str(&format!("\n\nThis change {short}{end}"));
        }
        let mut details = format!("Project folder\n{root}");
        if let Some(cmd) = command {
            details = format!("Check command\n{cmd}\n\n{details}");
        }
        let counts = format!(
            "{} added, {} edited, {} removed",
            changes.added.len(),
            changes.modified.len(),
            changes.deleted.len()
        );
        details.push_str(&format!("\n\nFiles — {counts}\nReview {}", &fingerprint[..8]));
        let reason = format!("{action} for “{name}” in “{project}” ({})", &fingerprint[..8]);
        Ok(Self {
            fingerprint: fingerprint.to_owned(),
            heading,
            summary,
            advice: notes.join("\n\n"),
            details,
            action,
            reason,
        })
    }

    pub(crate) fn matches(&self, fingerprint: &str) -> bool {
        self.fingerprint == fingerprint
    }

    pub(crate) fn confirm(&self, show: &dyn Fn(&Prompt) -> Answer) -> Result<()> {
        let start = Instant::now();
        match show(self) {
            Answer::Verified if start.elapsed() < Duration::from_secs(240) => Ok(()),
            Answer::Unavailable => Err(Stop::Unavailable.into()),
            _ => Err(Stop::Cancelled.into()),
        }
    }

    #[cfg(any(test, not(target_os = "macos")))]
    pub(crate) fn message(&self) -> String {
        format!(
            "{}\n\n{}\n\nYour AI recommends\n{}\n\n{}",
            self.heading, self.summary, self.advice, self.details
        )
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn show(p: &Prompt) -> Answer {
    use std::ffi::{c_char, CString};
    extern "C" {
        fn asqu_decide(
            heading: *const c_char,
            summary: *const c_char,
            advice: *const c_char,
            details: *const c_char,
            action: *const c_char,
            reason: *const c_char,
        ) -> i32;
    }
    let [Ok(heading), Ok(summary), Ok(advice), Ok(details), Ok(action), Ok(reason)] =
        [&*p.heading, &p.summary, &p.advice, &p.details, p.action, &p.reason].map(CString::new)
    else {
        return Answer::Unavailable;
    };
    // All strings stay alive until the synchronous, in-process dialog returns.
    match unsafe {
        asqu_decide(
            heading.as_ptr(),
            summary.as_ptr(),
            advice.as_ptr(),
            details.as_ptr(),
            action.as_ptr(),
            reason.as_ptr(),
        )
    } {
        1 => Answer::Verified,
        0 => Answer::Cancelled,
        _ => Answer::Unavailable,
    }
}

#[cfg(windows)]
pub(crate) use self::windows::{show, verify};
#[cfg(target_os = "linux")]
pub(crate) use linux::{show, verify};
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub(crate) fn show(_: &Prompt) -> Answer {
    Answer::Unavailable
}

#[cfg(target_os = "macos")]
pub(crate) fn verify(reason: &str) -> Answer {
    use std::ffi::{c_char, CString};
    extern "C" {
        fn asqu_verify(reason: *const c_char) -> i32;
    }
    let Ok(reason) = CString::new(reason) else {
        return Answer::Unavailable;
    };
    // The string is borrowed only for this synchronous call.
    match unsafe { asqu_verify(reason.as_ptr()) } {
        1 => Answer::Verified,
        0 => Answer::Cancelled,
        _ => Answer::Unavailable,
    }
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
pub(crate) fn verify(_: &str) -> Answer {
    Answer::Unavailable
}
