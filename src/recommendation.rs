//! Advice for a person deciding whether to keep a Try or allow its check.
//! Keep it outside the project so a downloaded copy can't bring its own endorsement.
//! The view and native popup show it. Advice can never grant permission.

use crate::{describe, hash, platform, sign, store, Store};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;

pub(crate) const MAX_REASON: usize = 400;

// One current answer per question. The same Keep can ask both questions.
fn path(store: &Store, name: &str, question: &str) -> Option<PathBuf> {
    let key = format!("{}\0{name}\0{question}", store.root().display());
    Some(sign::home()?.join("recommendations").join(hash::hex(&hash::of(key.as_bytes()))))
}

fn answer(data: &Value) -> Result<Value> {
    let choice = data["choice"].as_str().unwrap_or_default();
    if !matches!(choice, "proceed" | "leave_separate") {
        bail!("recommend either proceed or leave_separate");
    }
    let why = data["why"].as_str().unwrap_or_default().trim();
    if why.is_empty() || why.chars().count() > MAX_REASON || why.chars().any(|c| c.is_control() || describe::is_hidden(c)) {
        bail!("explain why in one line of up to {MAX_REASON} characters, without hidden characters");
    }
    Ok(json!({ "choice": choice, "why": why }))
}

/// Never retry Keep to submit advice. Even an ordinary Keep could now run a check or
/// combine work. Match the fingerprint when Asqu next asks the person instead.
pub(crate) fn record(store: &Store, data: &Value) -> Result<Value> {
    let name = store.try_named(data["name"].as_str().context("give the Try's name")?)?;
    if store.try_row(&name)?.status != "open" {
        bail!("Try “{name}” is no longer open");
    }
    let question = data["question"].as_str().unwrap_or_default();
    if !matches!(question, "check" | "keep") {
        bail!("say which question you reviewed, check or keep");
    }
    let fingerprint = data["fingerprint"].as_str().unwrap_or_default();
    if fingerprint.len() != 64 || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("use the fingerprint from the Keep that asked for a decision");
    }
    let note = json!({ "fingerprint": fingerprint, "answer": answer(data)? });
    let file = path(store, &name, question).context("can't find your Asqu folder for this recommendation")?;
    std::fs::create_dir_all(file.parent().unwrap())?;
    store::write_file_safely(&file, &serde_json::to_vec(&note)?)?;
    Ok(json!({ "recorded": true, "kept": false,
        "next": "Only advice was recorded. After all reviews, call asqu_try_ask with the same name, fingerprint and any original file choices. Wait for the person to decide in Asqu’s popup." }))
}

pub(crate) fn for_view(store: &Store, name: &str, question: &str, fingerprint: &str) -> Option<Value> {
    let bytes = platform::read_small_file(&path(store, name, question)?, 4096)?;
    let note: Value = serde_json::from_slice(&bytes).ok()?;
    if note["fingerprint"] != fingerprint {
        return None;
    }
    answer(&note["answer"]).ok()
}
