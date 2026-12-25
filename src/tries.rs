//! Tries: safe, separate attempts at a change.
//!
//! A Try starts from the latest Timeline entry and gets its own working folder at
//! `.asqu/tries/<name>/`, so a person or any AI can work there without touching the
//! main project. Many Tries can run at once. When one is good, **Keep** combines it
//! into the main project (after the Check and the risk rule); otherwise **Toss** it.

use crate::config;
use crate::describe;
use crate::hash::{self, Hash};
use crate::popup::{self, Answer, Prompt, Stop};
use crate::risk::{self, Level, Risk};
use crate::store::{Changes, FileRef, Manifest, Store, Why, DIR};
use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct TryInfo {
    pub name: String,
    pub base_seq: i64,
    pub status: String,
    pub request: String,
    pub path: PathBuf,
    /// Files that differ from where the Try started.
    pub changed: usize,
    /// A git worktree (e.g. one an AI tool made) linked as this Try: its folder is git's,
    /// and Asqu never removes it.
    pub worktree: bool,
    /// The worktree's folder is gone (or no longer a worktree of this project): the Try
    /// stands as it was last saved.
    pub folder_gone: bool,
}

/// What `asqu try update` did (or would do).
#[derive(Debug)]
pub enum UpdateOutcome {
    /// The Try already has everything the main project has.
    UpToDate,
    /// The Try's folder now holds the main project's changes too (`changes` is what was
    /// written there). With `dry_run`, nothing was written.
    Updated { changes: Changes, dry_run: bool },
    /// Both sides changed the same lines: nothing was changed. Choose per file with `take`.
    Clash { files: Vec<String>, questions: Vec<Clash> },
}

#[derive(Debug, Clone)]
pub struct CheckResult {
    pub command: String,
    pub passed: bool,
    /// The last lines of the check's output.
    pub output: String,
}

#[derive(Debug)]
pub enum KeepOutcome {
    /// Combined into the main project.
    /// `receipt`: signed proof that the kept files passed the check (see `receipt`).
    Kept { seq: Option<i64>, risk: Risk, changes: Changes, check: Option<CheckResult>, receipt: Option<crate::receipt::Receipt> },
    /// The Try and the main project changed the same lines differently. `questions` says
    /// what clashes in each file, in plain words; choose a side per file with `take`.
    Clash { files: Vec<String>, questions: Vec<Clash> },
    /// High risk: a person has to approve (`approve: true`). `fingerprint` identifies the
    /// exact result they're shown; pass it back as `expect` so the approval only counts
    /// for that result.
    NeedsApproval { risk: Risk, changes: Changes, fingerprint: String, pending_check: Option<String> },
    /// The Check failed; nothing was combined.
    CheckFailed { check: CheckResult },
    /// The project asks to run a check command the person hasn't allowed yet.
    /// A project can't vouch for itself, so a person must OK it once (`trust_check`).
    CheckNeedsTrust { command: String, fingerprint: String },
}

/// Which version of a clashing file to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Try,
    Main,
}

impl Side {
    pub fn parse(word: &str) -> Option<Side> {
        match word.trim().to_ascii_lowercase().as_str() {
            "try" => Some(Side::Try),
            "main" => Some(Side::Main),
            _ => None,
        }
    }
}

/// One file the Try and the main project both changed in a way that can't be combined.
#[derive(Debug, Clone)]
pub struct Clash {
    pub path: String,
    /// In plain words, e.g. "both changed the same lines".
    pub what: String,
    /// The clashing parts of a text file (empty for other kinds of clash).
    pub parts: Vec<ClashPart>,
}

#[derive(Debug, Clone)]
pub struct ClashPart {
    /// Roughly where it is, counting lines in the combined file.
    pub line: usize,
    /// What the main project has there now.
    pub main: String,
    /// What the Try has there.
    pub try_text: String,
}

/// Long enough that no real file has a line like it.
/// Where Asqu lists Tries set aside after a restore from backup (a JSON list of names).
/// They're stored as tossed (so they go after 7 days, like any tossed Try), and only the
/// person can bring them back.
const SET_ASIDE_META: &str = "tries_from_backup";

const MARKER_LEN: usize = 31;
/// How much of each side of a clashing part is shown.
const PART_LINES: usize = 20;

#[derive(Debug, Default, Clone)]
pub struct KeepOptions {
    /// The fingerprint the person approved (from `NeedsApproval` / `CheckNeedsTrust`). If
    /// the Try has changed since, the approval doesn't count and the question comes back.
    pub expect: Option<String>,
    /// The person has approved a high-risk keep.
    pub approve: bool,
    /// Skip the Check (e.g. there's no test command yet).
    pub skip_check: bool,
    /// Where both sides changed a file differently, use the Try's version.
    pub prefer_try: bool,
    /// The version to keep of particular clashing files (path → side).
    pub take: BTreeMap<String, Side>,
    /// The person allows the project's check command to run (remembered for next time).
    pub trust_check: bool,
}

// A native approval is borrowed by one recheck, never serialized as a flag
// an AI tool could set or a token it could read back and replay.
enum KeepRoute<'a> {
    Usual,
    View,
    VerifiedView(&'a str),
    Ask(&'a str, &'a dyn Fn(&Prompt) -> Answer),
    Recheck(&'a Prompt),
}

/// A Try's row as stored: starting entry, status, request, files, folder, starting point.
type StoredRow = (i64, String, String, Vec<u8>, Option<String>, Option<Vec<u8>>, Option<String>);

pub(crate) struct Row {
    pub base_seq: i64,
    pub status: String,
    pub request: String,
    pub manifest: Hash,
    /// For a git worktree linked as a Try: its folder.
    pub path: Option<PathBuf>,
    /// Which worktree that is (`worktree::identity`). A folder is only this Try's while
    /// it holds that same worktree.
    pub wt_id: Option<String>,
    /// Where the Try started, as a stored set of files (None: the entry `base_seq`).
    pub base: Option<Hash>,
}

fn valid_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 40
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok {
        bail!("Try names use letters, numbers, - and _ (up to 40), e.g. \"blue-header\"");
    }
    if name.eq_ignore_ascii_case("main") {
        // The main project's own edits are recorded under this name.
        bail!("\"main\" is the main project's own name; pick another name for the Try");
    }
    Ok(())
}

impl Store {
    /// The folder Asqu makes for a Try inside `.asqu`. The only Try folder Asqu ever removes.
    fn own_folder(&self, name: &str) -> PathBuf {
        debug_assert!(valid_name(name).is_ok());
        self.root().join(DIR).join("tries").join(name)
    }

    /// A Try's folder: the one inside `.asqu`, or for a linked git worktree, the worktree.
    /// Callers only pass names that passed `valid_name` (via `try_row`).
    pub fn try_dir(&self, name: &str) -> PathBuf {
        match self.try_row(name) {
            Ok(Row { path: Some(p), .. }) => p,
            _ => self.own_folder(name),
        }
    }

    /// Removes the folder Asqu made for a Try. A linked worktree's folder belongs to git
    /// (and to whoever is working there): it is never removed or emptied.
    fn remove_own_folder(&self, name: &str) {
        if valid_name(name).is_ok() && !matches!(self.try_row(name), Ok(Row { path: Some(_), .. })) {
            let _ = fs::remove_dir_all(self.own_folder(name));
        }
    }

    /// Is the Try's folder there to read and write? Always for a Try inside `.asqu`. A
    /// linked worktree must still be a confirmed worktree of this project: the stored path
    /// alone is never trusted (it could come from a changed backup, or the folder may have
    /// been removed or replaced).
    pub(crate) fn folder_ok(&self, row: &Row) -> bool {
        match &row.path {
            None => true,
            Some(p) => {
                crate::worktree::main_of(p).is_some_and(|main| main == self.root())
                    && row.wt_id.is_some()
                    && crate::worktree::identity(p) == row.wt_id
            }
        }
    }

    /// The files a Try started from.
    pub(crate) fn base_of(&self, row: &Row) -> Result<Manifest> {
        match &row.base {
            Some(h) => self.manifest_from_hash(h),
            None => self.manifest_at(row.base_seq),
        }
    }

    /// The Try a linked worktree is recorded as, if it has been linked. `top` is the
    /// worktree's top folder in its full, real form. A worktree is known by what it is,
    /// not where: one that was moved keeps its Try (the new folder is noted), and a new
    /// worktree made where an old one used to be is a new Try, never the old one's.
    pub(crate) fn worktree_try(&self, top: &Path) -> Result<Option<String>> {
        let Some(id) = crate::worktree::identity(top) else { return Ok(None) };
        let found: Option<(String, Option<String>)> = self
            .conn
            .query_row("SELECT name, path FROM tries WHERE wt_id = ?1", [&id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((name, path)) = found.filter(|(n, _)| valid_name(n).is_ok()) else { return Ok(None) };
        let here = top.to_string_lossy();
        if path.as_deref() != Some(&*here) {
            self.conn.execute("UPDATE tries SET path = ?1 WHERE name = ?2", params![here, name])?;
        }
        Ok(Some(name))
    }

    /// The Try whose folder contains `path`, if any: an open Try inside `.asqu`, or a
    /// linked worktree (open or not: more work there opens it again).
    pub fn try_for_path(&self, path: &Path) -> Option<String> {
        let path = path.canonicalize().ok()?;
        if let Ok(rest) = path.strip_prefix(self.root().join(DIR).join("tries")) {
            let name = rest.components().next()?.as_os_str().to_string_lossy().into_owned();
            return self.try_row(&name).ok().filter(|r| r.status == "open" && r.path.is_none()).map(|_| name);
        }
        let top = path.ancestors().find(|d| crate::store::is_working_copy(d))?;
        if top == self.root() {
            return None;
        }
        let name = self.worktree_try(top).ok()??;
        self.try_row(&name).ok().filter(|r| self.folder_ok(r)).map(|_| name)
    }

    pub(crate) fn try_row(&self, name: &str) -> Result<Row> {
        valid_name(name)?; // never build a folder path from an unsafe name, wherever it came from
        self.conn
            .query_row(
                "SELECT base_seq, status, request, manifest, path, base, wt_id FROM tries WHERE name = ?1",
                [name],
                |r| {
                    let m: Vec<u8> = r.get(3)?;
                    let path: Option<String> = r.get(4)?;
                    let base: Option<Vec<u8>> = r.get(5)?;
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, m, path, base, r.get(6)?))
                },
            )
            .optional()?
            .map(|(base_seq, status, request, m, path, base, wt_id): StoredRow| {
                Ok::<_, anyhow::Error>(Row {
                    base_seq,
                    status,
                    request,
                    manifest: hash::from_slice(&m).context("bad hash")?,
                    path: path.map(PathBuf::from),
                    wt_id,
                    base: base.map(|b| hash::from_slice(&b).context("bad hash")).transpose()?,
                })
            })
            .transpose()?
            .with_context(|| format!("there's no Try called \"{name}\" (see `asqu try list`)"))
            .map(|row| self.follow_moved_worktree(name, row))
    }

    /// A worktree that was moved (`git worktree move`): git's own entry says where it is
    /// now. Confirmed like any worktree before the new folder is used.
    fn follow_moved_worktree(&self, name: &str, mut row: Row) -> Row {
        if let (Some(_), Some(id)) = (&row.path, &row.wt_id) {
            if !self.folder_ok(&row) {
                if let Some(now) = crate::worktree::find_by_identity(self.root(), id) {
                    if self.conn.execute("UPDATE tries SET path = ?1 WHERE name = ?2", params![now.to_string_lossy(), name]).is_ok() {
                        row.path = Some(now);
                    }
                }
            }
        }
        row
    }

    /// The folders of open Tries that are Git worktrees, confirmed and still there, for the
    /// background helper to save as well. Read through link-proof folder handles when saved.
    pub fn worktree_try_folders(&self) -> Vec<PathBuf> {
        let Ok(mut stmt) = self.conn.prepare("SELECT name FROM tries WHERE status = 'open' AND path IS NOT NULL ORDER BY name")
        else {
            return Vec::new();
        };
        let names: Vec<String> = stmt.query_map([], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default();
        names
            .into_iter()
            .filter_map(|n| self.try_row(&n).ok())
            .filter(|row| self.folder_ok(row))
            .filter_map(|row| row.path.clone())
            .collect()
    }

    /// A Try's state ("open", "kept" or "tossed"), if there is such a Try.
    pub fn try_status(&self, name: &str) -> Option<String> {
        self.try_row(name).ok().map(|r| r.status)
    }

    /// Is the background helper saving this Try's folder by itself? Only while it is saving
    /// the main project and the Try is open: it never opens a kept or tossed Try again.
    pub fn helper_saves_try(&self, name: &str) -> bool {
        self.is_worktree_try(name)
            && crate::helper::saves(self.root())
            && self.try_status(name).as_deref() == Some("open")
            // A keep stopped on the way: the next `asqu save` or AI hook there puts the
            // Try's own files back; until then the helper leaves it alone.
            && self.combined_note(name).is_none()
    }

    /// Is this Try a Git worktree whose folder is there? The helper saves only those (a Try
    /// in Asqu's own folder is saved by AI hooks and `asqu save`).
    pub fn is_worktree_try(&self, name: &str) -> bool {
        self.try_row(name).is_ok_and(|r| r.path.is_some() && self.folder_ok(&r))
    }

    /// The lock `asqu try keep` and `asqu try update` hold while they write into a Try's
    /// folder, in the person's own Asqu folder (never inside a project).
    fn busy_lock_path(&self, name: &str) -> Option<PathBuf> {
        let key = hash::hex(&hash::of(format!("{}\0{name}", self.root().display()).as_bytes()));
        crate::sign::home().map(|h| h.join("busy").join(format!("{key}.lock")))
    }

    /// Marks a Try as being written into until the returned lock is dropped. A system file
    /// lock: it is freed however the command stops (done, failed, Ctrl+C or killed), so the
    /// helper is never kept away by a note left behind.
    fn hold_busy(&self, name: &str) -> Result<fs::File> {
        let path = self.busy_lock_path(name).context("can't find your own Asqu folder")?;
        fs::create_dir_all(path.parent().context("no folder for the lock")?)?;
        let f = fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path)?;
        let mut tries = 0;
        loop {
            match f.try_lock() {
                Ok(()) => return Ok(f),
                // Only just let go of (see `refuse_if_busy`): wait up to about a second.
                Err(std::fs::TryLockError::WouldBlock) if tries < 20 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    bail!("another keep or update of Try \"{name}\" is running; wait for it to finish, then try again")
                }
                Err(std::fs::TryLockError::Error(e)) => return Err(e).context("couldn't take the Try's lock"),
            }
        }
    }

    /// Notes that the Try's folder is about to hold `merged` (the combined result a keep
    /// checks) in place of its own `theirs`, until the keep puts them back or is done. If
    /// the keep stops on the way (an error, Ctrl+C, killed), the next save puts them back.
    ///
    /// The note is kept in the person's own Asqu folder, beside the Try's lock, never in the
    /// project: a program that can write inside the project can't make one up and so get a
    /// later save to write files.
    fn note_combined(&self, name: &str, merged: &Manifest, theirs: &Manifest) -> Result<()> {
        let m = self.put_blob_near(&self.conn, &Store::encode_manifest(merged), None)?;
        let t = self.put_blob_near(&self.conn, &Store::encode_manifest(theirs), None)?;
        let path = self.combined_note_path(name).context("can't find your own Asqu folder")?;
        fs::create_dir_all(path.parent().context("no folder for the note")?)?;
        fs::write(&path, format!("{}:{}", hash::hex(&m), hash::hex(&t)))?;
        Ok(())
    }

    fn combined_note_path(&self, name: &str) -> Option<PathBuf> {
        self.busy_lock_path(name).map(|p| p.with_extension("stopped-keep"))
    }

    /// The note a keep that stopped on the way left for this Try, if any.
    pub fn combined_note(&self, name: &str) -> Option<String> {
        let path = self.combined_note_path(name)?;
        let v = fs::read_to_string(path).ok()?;
        let v = v.trim();
        (v.len() <= 200).then(|| v.to_string())
    }

    /// Every stopped keep's note for this project's Tries (for the tidy).
    pub(crate) fn combined_notes(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT name FROM tries")?;
        let names: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(names.iter().filter_map(|n| self.combined_note(n)).collect())
    }

    fn clear_combined(&self, name: &str) {
        if let Some(p) = self.combined_note_path(name) {
            let _ = fs::remove_file(p);
        }
    }

    /// A keep that stopped on the way left the combined result in the Try's folder: its own
    /// files go back (only those still exactly as the keep wrote them) before it is saved.
    /// Never by the background helper: it only reads.
    fn put_back_after_a_stopped_keep(&self, name: &str) -> Result<()> {
        let Some(v) = self.combined_note(name) else { return Ok(()) };
        // Under the Try's lock, so a keep starting meanwhile is never written over.
        let Ok(_lock) = self.hold_busy(name) else { return Ok(()) };
        if self.try_status(name).as_deref() == Some("open") && self.folder_ok(&self.try_row(name)?) {
            let lists = v.split_once(':').and_then(|(m, t)| Some((crate::tidy::hex_hash(m)?, crate::tidy::hex_hash(t)?)));
            match lists.map(|(m, t)| Ok::<_, anyhow::Error>((self.manifest_from_hash(&m)?, self.manifest_from_hash(&t)?))) {
                Some(Ok((merged, theirs))) => self.put_back_try_files(name, &merged, &theirs)?,
                _ => eprintln!(
                    "asqu: a keep of Try \"{name}\" stopped on the way, and Asqu no longer knows exactly what it wrote \
                     into the Try's folder. Look over the folder before keeping it."
                ),
            }
        }
        // Only this note: a keep started since has a note of its own.
        if self.combined_note(name).as_deref() == Some(v.as_str()) {
            self.clear_combined(name);
        }
        Ok(())
    }

    /// Stops a keep or update of a Try another one is already working on, before it records anything.
    fn refuse_if_busy(&self, name: &str) -> Result<()> {
        // A keep that has only just finished can leave its lock held for a moment (by a
        // program it was starting), so wait up to about a second before saying no.
        for _ in 0..20 {
            if !self.is_busy(name) {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if self.is_busy(name) {
            bail!("another keep or update of Try \"{name}\" is running; wait for it to finish, then try again");
        }
        Ok(())
    }

    /// Is a keep or update writing into this Try's folder right now?
    fn is_busy(&self, name: &str) -> bool {
        let Some(path) = self.busy_lock_path(name) else { return false };
        let Ok(f) = fs::OpenOptions::new().write(true).open(&path) else { return false };
        match f.try_lock() {
            Ok(()) => {
                let _ = f.unlock();
                false
            }
            Err(std::fs::TryLockError::WouldBlock) => true,
            Err(_) => false,
        }
    }

    /// Open Tries by name, and whether each one's folder is missing. Reads no files.
    pub fn open_tries(&self) -> Result<Vec<(String, bool)>> {
        let mut stmt = self.conn.prepare("SELECT name FROM tries WHERE status = 'open' ORDER BY name")?;
        let names: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(names
            .into_iter()
            .filter_map(|n| self.try_row(&n).ok().map(|row| (n, !self.folder_ok(&row))))
            .collect())
    }

    /// The Try a person means by `asked`: its name, or for a worktree, its folder's name
    /// or path. Says so when two worktrees' folders share that name.
    pub fn try_named(&self, asked: &str) -> Result<String> {
        if valid_name(asked).is_ok() && self.try_row(asked).is_ok() {
            return Ok(asked.to_string());
        }
        // The same name in other capitals (names are unique whatever the capitals).
        if valid_name(asked).is_ok() {
            let other: Option<String> =
                self.conn.query_row("SELECT name FROM tries WHERE name = ?1 COLLATE NOCASE", params![asked], |r| r.get(0)).optional()?;
            if let Some(name) = other {
                return Ok(name);
            }
        }
        // (Never looked up when written like a place on another computer.)
        let as_path = Some(asked).filter(|a| !crate::worktree::names_another_computer(a)).and_then(|a| Path::new(a).canonicalize().ok());
        let mut stmt = self.conn.prepare("SELECT name FROM tries WHERE path IS NOT NULL ORDER BY name")?;
        let names: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        let found: Vec<String> = names
            .into_iter()
            .filter(|n| {
                self.try_row(n).ok().and_then(|r| r.path).is_some_and(|p| {
                    as_path.as_deref() == Some(p.as_path()) || p.file_name().is_some_and(|f| f == std::ffi::OsStr::new(asked))
                })
            })
            .collect();
        // Several: the one whose folder is really there now (an earlier Try of a worktree
        // that was removed keeps the folder's name).
        let live: Vec<&String> =
            found.iter().filter(|n| self.try_row(n).is_ok_and(|r| r.status == "open" && self.folder_ok(&r))).collect();
        if let ([_, _, ..], [one]) = (found.as_slice(), live.as_slice()) {
            return Ok((*one).clone());
        }
        match found.as_slice() {
            [one] => Ok(one.clone()),
            [] => Ok(asked.to_string()), // not a folder either: the usual "no Try called" follows
            many => bail!(
                "more than one Try's folder is called \"{asked}\": {}. Use the Try's own name (see `asqu try list`).",
                many.join(", ")
            ),
        }
    }

    /// Links a confirmed git worktree as a Try of this project, starting from `commit`
    /// (see `worktree::base_commit`). Nothing in the worktree is changed. `None` when the
    /// starting point can't be confirmed from files inside the project (the worktree then
    /// stays a project of its own; nothing is created).
    ///
    /// Git only says which files the starting point has and their ids. Each file's
    /// contents come from a copy inside the project (the worktree's file read through its
    /// opened folder, or the main project's saved versions), used only when it matches
    /// git's id: what git itself hands over could come from another repository.
    pub(crate) fn link_worktree(&mut self, top: &Path, commit: &str) -> Result<Option<String>> {
        if let Some(name) = self.worktree_try(top)? {
            return Ok(Some(name));
        }
        // A project used for the first time through a worktree: start its history now.
        if self.head_seq()?.is_none() {
            self.save(&Why { actor: "asqu".into(), ..Default::default() })?;
        }
        let cfg = config::load(self.root())?;
        let head = self.head_manifest()?;
        let listed = crate::worktree::list_commit(top, commit, |rel, size| !cfg.too_big(rel, size) || head.contains_key(rel))?;
        let folder = self.open_top(top)?;
        // Earlier saved versions of the main project, newest first (read only if needed).
        let head_seq = self.head_seq()?.unwrap_or(0);
        let mut older: Vec<Manifest> = Vec::new();
        const LOOK_BACK: i64 = 200;

        // The starting point's files, stored in batches so other saves never wait long.
        let mut base = Manifest::new();
        let mut batch: Vec<(String, bool, Vec<u8>)> = Vec::new();
        let mut batch_bytes = 0usize;
        const BATCH_BYTES: usize = 32 * 1024 * 1024;
        let store_batch = |store: &Store, batch: &mut Vec<(String, bool, Vec<u8>)>, base: &mut Manifest| -> Result<()> {
            let tx = Transaction::new_unchecked(&store.conn, TransactionBehavior::Immediate)?;
            for (path, exec, data) in batch.drain(..) {
                let h = store.put_blob_near(&tx, &data, head.get(&path).map(|r| &r.hash))?;
                // Windows keeps no "can be run" mark, so nothing there ever has one.
                base.insert(path, FileRef { hash: h, exec: exec && cfg!(unix) });
            }
            tx.commit()?;
            Ok(())
        };
        for f in listed {
            let matches = |d: &[u8]| {
                (d.len() as u64 <= f.size.saturating_mul(2) + 2 && crate::worktree::has_git_id(d, &f.id))
                    || (f.size < 1024 && crate::worktree::is_lfs_pointer_for(d, &f.id))
            };
            let main_copy = head.get(&f.path).and_then(|r| self.get_blob(&r.hash).ok());
            let mut found: Option<Vec<u8>> = main_copy.clone().filter(|d| matches(d));
            // Over the size limit and left out by the main project (a Git LFS file, say):
            // left out of the Try too, without reading it.
            if found.is_none() && !head.contains_key(&f.path) {
                if let Ok(m) = folder.stat(&f.path) {
                    if cfg.too_big(&f.path, m.len()) {
                        continue;
                    }
                }
            }
            // The worktree's own copy, read through its opened folder (so from inside it),
            // only when the main project's copy didn't already match.
            let wt_copy: Option<Vec<u8>> = if found.is_some() { None } else { match folder.read(&f.path) {
                Ok(Some((d, _))) => Some(d),
                Ok(None) => None,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) if crate::store::is_escape(&e) => {
                    return Err(e).context("reading the worktree"); // led outside it
                }
                Err(_) => None,
            } };
            if found.is_none() {
                found = wt_copy.clone().filter(|d| matches(d));
            }
            if found.is_none() {
                // Git keeps some files differently from how they sit in folders (clean/smudge
                // filters other than Git LFS), so no copy matches git's id. When the
                // worktree's copy is exactly the main project's current saved copy, the
                // worktree hasn't changed that file: that copy is its starting point. Only
                // the current copy: an older one could be a change the worktree made (put
                // back to an earlier version), which must still show as the Try's work.
                if let (Some(w), Some(main)) = (&wt_copy, &main_copy) {
                    if w == main || crate::worktree::same_but_line_endings(main, w) {
                        found = Some(main.clone());
                    }
                }
            }
            if found.is_none() {
                if older.is_empty() {
                    for seq in (head_seq.saturating_sub(LOOK_BACK).max(1)..head_seq).rev() {
                        if let Ok(m) = self.manifest_at(seq) {
                            older.push(m);
                        }
                    }
                }
                let mut seen = std::collections::HashSet::new();
                found = older
                    .iter()
                    .filter_map(|m| m.get(&f.path))
                    .filter(|r| seen.insert(r.hash))
                    .filter_map(|r| self.get_blob(&r.hash).ok())
                    .find(|d| matches(d));
            }
            if let Some(d) = &found {
                if cfg.too_big(&f.path, d.len() as u64) && !head.contains_key(&f.path) {
                    // Over the size limit (a Git LFS file, say), and the main project leaves
                    // it out too: so does the Try.
                    continue;
                }
            }
            let Some(mut data) = found else {
                // Nothing inside the project is that file as it was at the starting point,
                // so the worktree isn't linked: it stays a project of its own (its work is
                // still recorded there). Said once, in plain words.
                let shown: String = f.path.chars().map(|c| if c.is_control() { '?' } else { c }).collect();
                eprintln!(
                    "Asqu couldn't confirm where this Git worktree started ({shown} doesn't match the copy Asqu saved in {}), so it isn't a Try of that project: its work is recorded in this folder on its own. To have new worktrees join as Tries, let Asqu see them before their files change (Asqu's AI hooks do this).",
                    self.root().display()
                );
                return Ok(None);
            };
            // Kept the way the main project has the file (line endings), as the Try's own
            // files are read (see `snapshot_try`), so only real changes ever show.
            if let Some(main) = main_copy {
                if crate::worktree::same_but_line_endings(&main, &data) {
                    data = main;
                } else if let Some(converted) = crate::worktree::in_line_endings_of(&data, &main) {
                    data = converted;
                }
            }
            batch_bytes += data.len();
            batch.push((f.path, f.exec, data));
            if batch_bytes > BATCH_BYTES {
                batch_bytes = 0;
                store_batch(self, &mut batch, &mut base)?;
            }
        }
        store_batch(self, &mut batch, &mut base)?;

        let id = crate::worktree::identity(top).context("this folder is no longer a Git worktree of the project")?;
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        // Another command may have linked it while the files were being read.
        let linked: Option<String> =
            tx.query_row("SELECT name FROM tries WHERE wt_id = ?1", [&id], |r| r.get(0)).optional()?;
        if let Some(name) = linked {
            tx.commit()?;
            return Ok(Some(name));
        }
        let wanted = crate::worktree::try_name_for(top);
        let mut name = wanted.clone();
        let mut n = 1;
        while tx.query_row("SELECT 1 FROM tries WHERE name = ?1 COLLATE NOCASE", [&name], |_| Ok(())).optional()?.is_some() {
            n += 1;
            let tail = format!("-{n}");
            name = format!("{}{tail}", &wanted[..wanted.len().min(40 - tail.len())]);
        }
        let mh = self.put_blob_near(&tx, &Store::encode_manifest(&base), None)?;
        let base_seq: i64 = tx.query_row("SELECT COALESCE(MAX(seq), 0) FROM timeline", [], |r| r.get(0))?;
        tx.execute(
            "INSERT INTO tries (name, base_seq, created, status, request, manifest, path, base, wt_id)
             VALUES (?1, ?2, ?3, 'open', '', ?4, ?5, ?4, ?6)",
            params![name, base_seq, chrono::Utc::now().timestamp(), &mh[..], top.to_string_lossy(), id],
        )?;
        tx.commit()?;
        Ok(Some(name))
    }

    /// The person's current request, said inside a Try's folder: the Try's next saves are
    /// labelled with it (until the Try is kept or the request is cleared), and it becomes
    /// what a linked worktree's Try is for, if nothing was said before.
    pub fn set_try_intent(&self, name: &str, request: &str) -> Result<()> {
        let request = request.trim();
        if request.is_empty() {
            return Ok(());
        }
        valid_name(name)?;
        self.set_meta(&format!("try_intent:{name}"), request)?;
        self.conn.execute(
            "UPDATE tries SET request = ?1 WHERE name = ?2 AND request = '' AND path IS NOT NULL",
            params![request, name],
        )?;
        Ok(())
    }

    /// Forgets the request set with `set_try_intent`.
    pub fn clear_try_intent(&self, name: &str) -> Result<()> {
        self.conn.execute("DELETE FROM meta WHERE key = ?1", [format!("try_intent:{name}")])?;
        Ok(())
    }

    /// Who reopened a Try the person had tossed, by working on in its folder (if that is
    /// how it came back).
    pub fn reopened_by(&self, name: &str) -> Option<String> {
        self.meta(&format!("try_reopened:{name}")).ok().flatten()
    }

    /// A worktree that holds only part of the project (git left files out on purpose, or
    /// has written none yet): those files would read as removed, so it is never combined.
    fn refuse_partly_checked_out(&self, name: &str, row: &Row) -> Result<()> {
        if let Some(path) = row.path.as_ref().filter(|_| self.folder_ok(row)) {
            if crate::worktree::partly_checked_out(path) {
                bail!(
                    "Try \"{name}\" is a Git worktree that holds only part of the project (a sparse checkout), \
                     so Asqu can't tell files that were removed from files that were never there. \
                     Have Git fill in the whole project there (`git sparse-checkout disable` in {}) and try again.",
                    path.display()
                );
            }
        }
        Ok(())
    }

    /// What is in a Try's folder now. For a worktree, each file is read in the line-ending
    /// style its starting point has: git may write a file into the worktree with Windows
    /// line endings although the main project has it without (or the other way round),
    /// and that alone is never a change.
    fn snapshot_try(&self, conn: &rusqlite::Connection, row: &Row, dir: &Path, store: bool) -> Result<Manifest> {
        // A file that can't be read just now stays as this Try last had it.
        let last_saved = self.manifest_from_hash(&row.manifest)?;
        // One opened folder for the whole save: nothing read can come from elsewhere.
        let top = self.open_top(dir)?;
        let mut now = self.snapshot_top(conn, &top, dir, store, Some(&last_saved))?;
        if row.path.is_none() {
            return Ok(now);
        }
        let base = self.base_of(row)?;
        for (path, file) in now.iter_mut() {
            let Some(start) = base.get(path).filter(|start| start.hash != file.hash) else { continue };
            // Still an ordinary file, read through the opened folder. A path that leads
            // out of it stops the save, as everywhere else.
            let cur = match top.read(path) {
                Ok(Some((cur, _))) => cur,
                Ok(None) => continue,
                Err(e) if crate::store::is_escape(&e) => return Err(e.into()), // already says it led outside
                Err(_) => continue,
            };
            let Ok(was) = self.get_blob(&start.hash) else { continue };
            // The same text whatever the line endings (also where one of them mixes the two).
            if crate::worktree::same_but_line_endings(&cur, &was) {
                file.hash = start.hash;
                continue;
            }
            let Some(same_style) = crate::worktree::in_line_endings_of(&cur, &was) else { continue };
            file.hash = if same_style == was {
                start.hash
            } else if store {
                self.put_blob_near(conn, &same_style, Some(&start.hash))?
            } else {
                crate::hash::of(&same_style)
            };
        }
        Ok(now)
    }

    /// The files in a Try's folder that differ from where it started, saved or not.
    pub fn try_changes(&self, name: &str) -> Result<Changes> {
        let row = self.try_row(name)?;
        let dir = self.try_dir(name);
        let now = if self.folder_ok(&row) && dir.is_dir() {
            self.snapshot_try(&self.conn, &row, &dir, false)?
        } else {
            self.manifest_from_hash(&row.manifest)?
        };
        Ok(Store::diff(&self.base_of(&row)?, &now))
    }

    /// Why commands that change the main project are refused inside a Try's folder.
    pub fn main_only_note(&self, name: &str) -> String {
        let drop = if matches!(self.try_row(name), Ok(Row { path: Some(_), .. })) {
            format!("To set this Try's work aside: `asqu try toss {name}` (the files in this folder stay as they are).")
        } else {
            format!("To drop this Try's work instead: `asqu try toss {name}`.")
        };
        format!(
            "You're in the folder of Try \"{name}\". Undo and going back change the main project, so run them from its folder: {}\n{drop}",
            self.root().display()
        )
    }

    fn open_try(&self, name: &str) -> Result<Row> {
        let row = self.try_row(name)?;
        if row.status != "open" {
            bail!("Try \"{name}\" was already {} (see `asqu try list`)", row.status);
        }
        Ok(row)
    }

    /// After a restore from backup: Tries aren't covered by the signed Timeline, so a
    /// changed backup could slip in a Try nobody made. Every open Try is set aside (tossed,
    /// its folder not written), and every Try not yet kept, tossed ones included, can only
    /// be brought back by the person (`asqu try reopen`). Returns the open ones set aside.
    pub(crate) fn set_aside_restored_tries(&mut self) -> Result<Vec<String>> {
        let list = |status: &str| -> Result<Vec<String>> {
            let mut stmt = self.conn.prepare("SELECT name FROM tries WHERE status = ?1 ORDER BY name")?;
            let rows = stmt.query_map([status], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
            Ok(rows)
        };
        let open = list("open")?;
        self.conn.execute(
            "UPDATE tries SET status = 'tossed', closed = ?1 WHERE status = 'open'",
            params![chrono::Utc::now().timestamp()],
        )?;
        // A worktree's folder named in a backup is never used: on this computer it may be
        // someone else's folder, or nothing. Such a Try is brought back as an ordinary one.
        self.conn.execute("UPDATE tries SET path = NULL, wt_id = NULL", [])?;
        // Replaces whatever list came in the backup: that list isn't signed either.
        self.set_meta(SET_ASIDE_META, &serde_json::to_string(&list("tossed")?)?)?;
        Ok(open)
    }

    fn set_aside_names(&self) -> Result<Vec<String>> {
        Ok(self.meta(SET_ASIDE_META)?.and_then(|m| serde_json::from_str(&m).ok()).unwrap_or_default())
    }

    /// Whether a Try was set aside after a restore (only the person can bring it back).
    pub fn try_is_set_aside(&self, name: &str) -> Result<bool> {
        Ok(self.try_row(name)?.status == "tossed" && self.set_aside_names()?.iter().any(|n| n == name))
    }

    /// Refuses a name that can't be used for a new Try: not a valid one, or already taken
    /// by a Try of any status. Names are one whatever their capitals ("Foo" and "foo"),
    /// because most Macs and Windows keep both in the same folder: starting the second
    /// would wipe the first one's files.
    fn refuse_taken_name(&self, name: &str) -> Result<()> {
        valid_name(name)?;
        let taken: Option<String> =
            self.conn.query_row("SELECT name FROM tries WHERE name = ?1 COLLATE NOCASE", [name], |r| r.get(0)).optional()?;
        if let Some(taken) = taken {
            bail!("a Try called \"{taken}\" already exists; pick another name");
        }
        Ok(())
    }

    /// Starts several Tries at once (e.g. one per AI), or none if any name can't be used.
    pub fn start_tries(&mut self, names: &[String], request: &str, actor: &str) -> Result<Vec<PathBuf>> {
        for (i, name) in names.iter().enumerate() {
            valid_name(name)?;
            // Whatever the capitals: on most Macs and Windows, "Foo" and "foo" are one folder.
            if names[..i].iter().any(|n| n.eq_ignore_ascii_case(name)) {
                bail!("\"{name}\" is listed twice; give each Try its own name");
            }
            self.refuse_taken_name(name)?;
        }
        names.iter().map(|n| self.start_try(n, request, actor)).collect()
    }

    /// Starts a Try from the latest Timeline entry and returns its working folder.
    pub fn start_try(&mut self, name: &str, request: &str, actor: &str) -> Result<PathBuf> {
        self.refuse_taken_name(name)?;
        // Start from exactly what's on disk now.
        self.save(&Why { actor: actor.into(), ..Default::default() })?;
        let base = self.head_seq()?.context("nothing to try yet: the project has no files")?;
        let manifest_hash = self.manifest_hash_at(base)?;
        let manifest = self.manifest_from_hash(&manifest_hash)?;

        let dir = self.own_folder(name);
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        fs::create_dir_all(&dir)?;
        self.materialize(&dir, &manifest)?;
        link_packages(self.root(), &dir);

        self.conn.execute(
            "INSERT INTO tries (name, base_seq, created, status, request, manifest) VALUES (?1, ?2, ?3, 'open', ?4, ?5)",
            params![name, base, chrono::Utc::now().timestamp(), request, &manifest_hash[..]],
        )?;
        Ok(dir)
    }

    /// Starts a Try holding `files`, counted as starting from `base` (not the latest entry):
    /// used for the Hub's version of files that clashed, so keeping the Try later combines
    /// from the version both sides last had. The main project is not changed.
    pub(crate) fn start_try_with(&mut self, name: &str, request: &str, base: &Manifest, files: &Manifest) -> Result<PathBuf> {
        self.refuse_taken_name(name)?;
        let base_seq = self.head_seq()?.unwrap_or(0);
        let base_hash = self.put_blob_near(&self.conn, &Store::encode_manifest(base), None)?;
        let manifest_hash = self.put_blob_near(&self.conn, &Store::encode_manifest(files), Some(&base_hash))?;
        let dir = self.own_folder(name);
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        fs::create_dir_all(&dir)?;
        self.materialize(&dir, files)?;
        link_packages(self.root(), &dir);
        self.conn.execute(
            "INSERT INTO tries (name, base_seq, created, status, request, manifest, base) VALUES (?1, ?2, ?3, 'open', ?4, ?5, ?6)",
            params![name, base_seq, chrono::Utc::now().timestamp(), request, &manifest_hash[..], &base_hash[..]],
        )?;
        Ok(dir)
    }

    /// Records what's in a Try's folder now. Returns what changed since its last save.
    ///
    /// A linked worktree whose folder is gone has nothing new to record: the Try stands as
    /// it was last saved (a missing folder is never read as "every file was removed"). One
    /// that was kept or tossed opens again when its folder has changed since.
    pub fn save_try(&mut self, name: &str, why: &Why) -> Result<Changes> {
        self.save_try_as(name, why, false)
    }

    /// The background helper's save of a worktree Try: only while it is open and no keep or
    /// update is writing into it, both checked under the write lock, and it never opens a
    /// kept or tossed Try again (that saves nothing). While a keep or update is writing
    /// there, the answer is [`crate::watch::TryLater`].
    pub fn save_try_by_helper(&mut self, name: &str, why: &Why) -> Result<Changes> {
        self.save_try_as(name, why, true)
    }

    fn save_try_as(&mut self, name: &str, why: &Why, by_helper: bool) -> Result<Changes> {
        let found = self.try_row(name)?;
        if by_helper && found.status != "open" {
            return Ok(Changes::default());
        }
        let busy = self.is_busy(name);
        if by_helper && busy {
            return Err(crate::watch::TryLater.into());
        }
        if by_helper && self.combined_note(name).is_some() {
            // A keep stopped on the way. The helper only reads, so it leaves the put-back
            // (and this save) to the next `asqu save` or AI hook there.
            return Ok(Changes::default());
        }
        if !busy && !by_helper {
            self.put_back_after_a_stopped_keep(name)?;
        }
        if found.path.is_some() {
            if !self.folder_ok(&found) {
                return Ok(Changes::default());
            }
            if found.status != "open" {
                // Only the person brings back a Try that came from a backup.
                if self.try_is_set_aside(name)? {
                    bail!("Try \"{name}\" was already {}", found.status);
                }
                let dir = self.try_dir(name);
                let now = self.snapshot_try(&self.conn, &found, &dir, false)?;
                if Store::diff(&self.manifest_from_hash(&found.manifest)?, &now).is_empty() {
                    return Ok(Changes::default()); // nothing new there since it was closed
                }
                self.conn.execute(
                    "UPDATE tries SET status = 'open', closed = NULL, kept_seq = NULL WHERE name = ?1",
                    [name],
                )?;
                if found.status == "tossed" {
                    // The person tossed it: say plainly that it is back, and why.
                    self.set_meta(&format!("try_reopened:{name}"), &why.actor)?;
                }
            }
        }
        // Take the write lock before reading the Try's last saved state, so two saves at
        // once (an AI tool's hook and `asqu save`, say) never both record the same edit.
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if by_helper && self.try_row(name)?.status != "open" {
            tx.commit()?;
            return Ok(Changes::default()); // kept or tossed meanwhile: left alone
        }
        let row = self.open_try(name)?;
        let dir = self.try_dir(name);
        let ts = chrono::Utc::now().timestamp();
        let old = self.manifest_from_hash(&row.manifest)?;
        let new = self.snapshot_try(&tx, &row, &dir, true)?;
        // A keep or update takes its lock before it writes into the folder, so if none
        // holds it now, nothing it wrote is in what was just read.
        if by_helper && self.is_busy(name) {
            tx.commit()?;
            return Err(crate::watch::TryLater.into());
        }
        let changes = Store::diff(&old, &new);
        if changes.is_empty() {
            tx.commit()?;
            return Ok(changes);
        }

        let request = if !why.request.trim().is_empty() {
            why.request.clone()
        } else {
            self.meta(&format!("try_intent:{name}"))?.unwrap_or_else(|| row.request.clone())
        };
        let summary = describe::summarize(&changes, self.line_totals(&old, &new, &changes)?);
        tx.execute(
            "INSERT INTO why (ts, request, actor, agent, session, summary) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![ts, request, why.actor, why.agent, why.session, summary],
        )?;
        let why_id = tx.last_insert_rowid();
        {
            let mut ins = tx.prepare(
                "INSERT INTO edits (ts, try_id, path, kind, blob, why_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (path, kind) in changes
                .added
                .iter()
                .map(|p| (p, "add"))
                .chain(changes.modified.iter().map(|p| (p, "modify")))
                .chain(changes.deleted.iter().map(|p| (p, "delete")))
            {
                ins.execute(params![ts, name, path, kind, new.get(path).map(|f| f.hash.to_vec()), why_id])?;
            }
        }
        let mh = self.put_blob_near(&tx, &Store::encode_manifest(&new), Some(&row.manifest))?;
        tx.execute("UPDATE tries SET manifest = ?1 WHERE name = ?2", params![&mh[..], name])?;
        tx.commit()?;
        Ok(changes)
    }

    /// All Tries, newest first.
    pub fn list_tries(&self) -> Result<Vec<TryInfo>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM tries ORDER BY created DESC, name")?;
        let names: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        names
            .into_iter()
            .filter(|n| valid_name(n).is_ok())
            .map(|name| {
                let row = self.try_row(&name)?;
                let base = self.base_of(&row)?;
                // Open Tries: count what's in the folder right now, saved or not.
                let dir = self.try_dir(&name);
                let there = self.folder_ok(&row);
                let live = row.status == "open" || (row.path.is_some() && !self.try_is_set_aside(&name)?);
                let now = if live && there && dir.is_dir() {
                    self.snapshot_try(&self.conn, &row, &dir, false)?
                } else {
                    self.manifest_from_hash(&row.manifest)?
                };
                Ok(TryInfo {
                    path: dir,
                    changed: Store::diff(&base, &now).count(),
                    worktree: row.path.is_some(),
                    folder_gone: !there,
                    name,
                    base_seq: row.base_seq,
                    status: row.status,
                    request: row.request,
                })
            })
            .collect()
    }

    /// Throws a Try away. Its edits stay in history (for a while) but its folder is removed.
    /// A linked worktree's folder is left exactly as it is: it belongs to git.
    pub fn toss_try(&mut self, name: &str, actor: &str) -> Result<()> {
        self.save_try(name, &Why { actor: actor.into(), ..Default::default() })?;
        self.open_try(name)?;
        self.conn.execute(
            "UPDATE tries SET status = 'tossed', closed = ?1 WHERE name = ?2",
            params![chrono::Utc::now().timestamp(), name],
        )?;
        self.remove_own_folder(name);
        Ok(())
    }

    /// Brings back a tossed Try (until tidy removes it, 7 days after tossing), with its
    /// folder exactly as it was last saved. A Try set aside after a restore can't be
    /// brought back this way: see `reopen_set_aside_try`.
    pub fn reopen_try(&mut self, name: &str) -> Result<PathBuf> {
        let row = self.try_row(name)?;
        if self.try_is_set_aside(name)? {
            bail!(
                "Try \"{name}\" came from a backup and can't be checked, so only the person can bring it back: \
                 run `asqu try reopen {name}` yourself in a terminal"
            );
        }
        if row.status != "tossed" {
            bail!("Try \"{name}\" is {}, not tossed", row.status);
        }
        self.bring_back(name, &row.manifest)
    }

    /// Brings back a Try set aside after a restore. Only call this once the person has
    /// confirmed it (`platform::person_confirms`).
    pub fn reopen_set_aside_try(&mut self, name: &str) -> Result<PathBuf> {
        let row = self.try_row(name)?;
        if !self.try_is_set_aside(name)? {
            bail!("Try \"{name}\" is {}, not set aside", row.status);
        }
        let dir = self.bring_back(name, &row.manifest)?;
        let rest: Vec<String> = self.set_aside_names()?.into_iter().filter(|n| n != name).collect();
        self.set_meta(SET_ASIDE_META, &serde_json::to_string(&rest)?)?;
        Ok(dir)
    }

    fn bring_back(&mut self, name: &str, manifest: &Hash) -> Result<PathBuf> {
        let row = self.try_row(name)?;
        if let Some(path) = &row.path {
            // A worktree's folder is never rewritten: it is open again just as it stands.
            if !self.folder_ok(&row) {
                bail!(
                    "Try \"{name}\" was a Git worktree at {}, and that folder is gone, so it can't be brought back",
                    path.display()
                );
            }
            self.conn.execute("UPDATE tries SET status = 'open', closed = NULL WHERE name = ?1", [name])?;
            return Ok(path.clone());
        }
        let dir = self.own_folder(name);
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        fs::create_dir_all(&dir)?;
        let manifest = self.manifest_from_hash(manifest)?;
        self.materialize(&dir, &manifest)?;
        link_packages(self.root(), &dir);
        self.conn.execute("UPDATE tries SET status = 'open', closed = NULL WHERE name = ?1", [name])?;
        Ok(dir)
    }

    /// Combines a Try into the main project: records it, combines it with anything that
    /// changed in the main project meanwhile, applies the risk rule, runs the Check,
    /// then applies it and records a Timeline entry.
    pub fn keep_try(&mut self, name: &str, opts: KeepOptions, actor: &str) -> Result<KeepOutcome> {
        self.keep_via(name, opts, actor, KeepRoute::Usual)
    }

    pub(crate) fn keep_from_view(&mut self, name: &str, opts: KeepOptions, actor: &str) -> Result<KeepOutcome> {
        self.keep_via(name, opts, actor, KeepRoute::View)
    }

    pub(crate) fn ask_to_keep(&mut self, name: &str, opts: KeepOptions, actor: &str, fingerprint: &str) -> Result<KeepOutcome> {
        self.keep_via(name, opts, actor, KeepRoute::Ask(fingerprint, &popup::show))
    }

    fn keep_via(&mut self, name: &str, opts: KeepOptions, actor: &str, route: KeepRoute<'_>) -> Result<KeepOutcome> {
        self.refuse_if_busy(name)?;
        let who = Why { actor: actor.into(), ..Default::default() };
        // More work in a worktree that was kept or tossed before opens its Try again.
        if matches!(self.try_row(name), Ok(Row { path: Some(_), ref status, .. }) if status != "open") {
            let _ = self.save_try(name, &who);
        }
        let row = self.open_try(name)?;
        self.save_try(name, &who)?;
        // Keep any unsaved work in the main project first. When this Try holds the Hub's
        // side of a clash, that work is the clash being settled, and is labelled so.
        let first = Why { request: crate::hub::settling_request(self, name).unwrap_or_default(), ..who.clone() };
        self.save(&first)?;
        let row = Row { manifest: self.try_row(name)?.manifest, ..row };
        // A worktree whose folder is gone: kept from its last saved state.
        let folder_there = self.folder_ok(&row);
        self.refuse_partly_checked_out(name, &row)?;

        let base = self.base_of(&row)?;
        let ours = self.current_manifest()?;
        let theirs = self.manifest_from_hash(&row.manifest)?;
        for path in opts.take.keys() {
            if !base.contains_key(path) && !ours.contains_key(path) && !theirs.contains_key(path) {
                bail!("\"{path}\" isn't a file in this Try or the main project; use the file names exactly as listed");
            }
        }
        let (merged, clashes) = self.combine(&base, &ours, &theirs, opts.prefer_try, &opts.take)?;
        if !clashes.is_empty() {
            let questions = clashes
                .iter()
                .map(|p| self.explain_clash(p, &base, &ours, &theirs))
                .collect::<Result<_>>()?;
            return Ok(KeepOutcome::Clash { files: clashes, questions });
        }

        let changes = Store::diff(&ours, &merged);
        let cfg = config::load(self.root())?;
        // What exactly would be kept, and the check that would run: an approval given for
        // anything else doesn't count.
        let mut seen = Store::encode_manifest(&merged);
        // And what it would replace: if the main project has changed since the person was
        // shown the result, they are asked again.
        seen.extend_from_slice(b"\0over:");
        seen.extend_from_slice(&Store::encode_manifest(&ours));
        seen.extend_from_slice(b"\0check:");
        let check_cmd = cfg.check_command(cfg.clean);
        seen.extend_from_slice(check_cmd.as_deref().unwrap_or("").as_bytes());
        let fingerprint = crate::hash::hex(&crate::hash::of(&seen));
        let mut opts = opts;
        if opts.expect.as_ref().is_some_and(|e| *e != fingerprint) {
            opts.skip_check = false;
            opts.approve = false;
            opts.trust_check = false;
        }
        let lines = self.line_totals_with_added(&ours, &merged, &changes)?;
        let risk = crate::decide::review_risk(risk::assess(&changes, lines, &cfg), &changes, &row.request);
        // Before *any* side effect of keeping (even closing an empty Try),
        // require the exact pending decision, then rebuild it after the person
        // returns. Never fall through to a newly low-risk or already trusted Keep.
        let allowed_once = match route {
            KeepRoute::Usual => false,
            KeepRoute::View => {
                let mut actions = Vec::new();
                opts.approve &= risk.level == Level::High;
                opts.trust_check &= !opts.skip_check && check_cmd.as_deref()
                    .is_some_and(|cmd| !crate::trust::check_is_trusted(self.root(), cmd));
                if opts.approve {
                    actions.push(format!("Keep the high-risk changes in “{name}”"));
                }
                if let Some(cmd) = check_cmd.as_deref() {
                    if opts.skip_check {
                        actions.push(format!("Keep “{name}” without running “{cmd}”"));
                    } else if opts.trust_check {
                        actions.push(format!("Run “{cmd}” for “{name}” and allow this command in future"));
                    }
                }
                if !actions.is_empty() {
                    crate::platform::verify_decision(self.root(), &format!("{} (review {})?", actions.join(". "), &fingerprint[..8]))?;
                    return self.keep_via(name, opts, actor, KeepRoute::VerifiedView(&fingerprint));
                }
                false
            }
            KeepRoute::VerifiedView(shown) => {
                if shown != fingerprint {
                    bail!("The project changed during verification. Please review the changes again.");
                }
                false
            }
            KeepRoute::Ask(expected, show) => {
                if fingerprint != expected || opts.skip_check || opts.trust_check || opts.approve {
                    bail!(Stop::Changed);
                }
                let prompt = Prompt::new(self, name, &fingerprint, &changes, &risk, check_cmd.as_deref())?;
                prompt.confirm(show)?;
                return self.keep_via(name, opts, actor, KeepRoute::Recheck(&prompt));
            }
            KeepRoute::Recheck(shown) => {
                if !shown.matches(&fingerprint)
                    || &Prompt::new(self, name, &fingerprint, &changes, &risk, check_cmd.as_deref())? != shown
                {
                    bail!(Stop::Changed);
                }
                true
            }
        };
        if changes.is_empty() {
            if Store::diff(&base, &theirs).is_empty() {
                self.mark_kept(name, None, &theirs)?; // it never changed anything
            } else {
                // Its changes were all set aside (the person chose the main project's version):
                // closed as tossed, so it can still be brought back for a while.
                self.conn.execute(
                    "UPDATE tries SET status = 'tossed', closed = ?1 WHERE name = ?2",
                    params![chrono::Utc::now().timestamp(), name],
                )?;
                self.remove_own_folder(name);
            }
            return Ok(KeepOutcome::Kept { seq: None, risk, changes, check: None, receipt: None });
        }
        if risk.level == Level::High && !opts.approve && !allowed_once {
            // The person's second decision can be reviewed at the same time, but
            // permission to keep the changes never grants permission to run a check.
            let pending_check = check_cmd.filter(|cmd| {
                !opts.skip_check && !cmd.chars().any(describe::is_hidden) && !crate::trust::check_is_trusted(self.root(), cmd)
            });
            return Ok(KeepOutcome::NeedsApproval { risk, changes, fingerprint, pending_check });
        }

        let mut check = None;
        let mut checked = None;
        // What Asqu knows the Try's folder holds: its saved files, or the combined result
        // once that has been written there for the check.
        let mut in_folder = &theirs;
        let mut wrote_combined = false;
        let mut _busy: Option<fs::File> = None; // held while the folder holds the combined result
        if let (Some(cmd), false) = (&check_cmd, opts.skip_check) {
            if !allowed_once && !crate::trust::check_is_trusted(self.root(), cmd) {
                if cmd.chars().any(describe::is_hidden) {
                    // It could be made to read as something else: never offered, never run.
                    bail!(
                        "this project's check command contains hidden characters, so Asqu won't run it. \
                         Look at `check` in asqu.toml. A person can keep without the check \
                         (`asqu try keep {name} --no-check`, or in the Asqu view)"
                    );
                }
                if !opts.trust_check {
                    return Ok(KeepOutcome::CheckNeedsTrust { command: cmd.clone(), fingerprint });
                }
                if let Err(e) = crate::trust::trust_check(self.root(), cmd) {
                    eprintln!("asqu: allowed for now, but couldn't remember it ({e:#})");
                }
            }
            // Check the combined result: inside the Try's folder, or (a clean check) in a
            // fresh copy holding only those files.
            let dir = self.try_dir(name);
            if folder_there {
                // Until the keep is done, however it ends, the background helper leaves
                // this Try alone (the lock is freed when `_busy` goes).
                _busy = Some(self.hold_busy(name)?);
                self.note_combined(name, &merged, &theirs)?;
                self.apply(&dir, &Store::diff(&theirs, &merged), &merged)?;
                in_folder = &merged;
                wrote_combined = true;
            }
            let ran = if cfg.clean || !folder_there {
                self.run_check_clean(&merged, cmd).map(|(result, files)| (result, Some(files)))
            } else {
                let files = crate::receipt::Checked::of(&dir).ok();
                run_check(cmd, &dir).map(|r| (r, files))
            };
            // Nothing kept: the Try's folder gets its own files back, or its next save
            // would count the main project's files as the Try's work.
            if wrote_combined && !ran.as_ref().is_ok_and(|(r, _)| r.passed) {
                let put_back = self.put_back_try_files(name, &merged, &theirs);
                if put_back.is_ok() {
                    self.clear_combined(name);
                }
                // The check's own error first: it is what the person needs to fix.
                let ran = ran?;
                put_back?;
                return Ok(KeepOutcome::CheckFailed { check: ran.0 });
            }
            let (result, files) = ran?;
            if !result.passed {
                return Ok(KeepOutcome::CheckFailed { check: result });
            }
            check = Some(result);
            checked = files;
        }

        // A check can take a while. Anything changed in the main project meanwhile is
        // saved now (so it can't be lost) and never written over: the result was worked
        // out, shown and checked without it.
        if check.is_some() {
            self.save(&first)?;
            if self.current_manifest()? != ours {
                // The Try's folder holds the combined result it was checked on. Put its own
                // files back, or keeping again would count the main project's files as the
                // Try's work and write over what the main project did meanwhile.
                // Only files still exactly as Asqu wrote them: anything written there during
                // the check (an AI still working, the check itself) stays as new work.
                if wrote_combined {
                    self.put_back_try_files(name, &merged, &theirs)?;
                    self.clear_combined(name);
                }
                bail!(
                    "the main project changed while the check was running, so nothing was kept. \
                     Those changes are saved. Run the keep again to combine the Try with them"
                );
            }
        }
        let root = self.root().to_path_buf();
        self.apply(&root, &changes, &merged)?;
        let request = if row.request.trim().is_empty() { format!("Kept try \"{name}\"") } else { row.request.clone() };
        // Every file the keep brings in is recorded, however big: a file the Try saved
        // while it was small is already in its history.
        *self.keep_any_size.borrow_mut() = merged.keys().cloned().collect();
        let saved = self.save(&Why {
            request,
            actor: actor.into(),
            session: Some(format!("try:{name}")),
            ..Default::default()
        });
        self.keep_any_size.borrow_mut().clear();
        let saved = saved?;
        let seq = saved.map(|r| r.seq);
        self.mark_kept(name, seq, in_folder)?;
        // The check passed on exactly these files: sign a receipt saying so.
        let receipt = match (&check_cmd, checked) {
            (Some(cmd), Some(files)) => crate::receipt::issue(&root, files, cmd, cfg.clean || !folder_there).ok(),
            _ => None,
        };
        Ok(KeepOutcome::Kept { seq, risk, changes, check, receipt })
    }

    /// After a keep that didn't happen: the Try's folder holds the combined result
    /// (`merged`) it was checked on. Its own files (`theirs`) go back, but only files still
    /// exactly as Asqu wrote them: anything written there meanwhile (an AI still working,
    /// the check itself) stays as new work.
    fn put_back_try_files(&self, name: &str, merged: &Manifest, theirs: &Manifest) -> Result<()> {
        let dir = self.try_dir(name);
        let now = self.snapshot_dir(&self.conn, &dir, false, Some(merged))?;
        let untouched = |p: &String| now.get(p) == merged.get(p);
        let mut back = Store::diff(merged, theirs);
        back.added.retain(untouched);
        back.modified.retain(untouched);
        back.deleted.retain(untouched);
        self.apply(&dir, &back, theirs)
    }

    /// `in_folder`: the files Asqu last saw or wrote in the Try's folder, all of them now
    /// kept. Never a fresh look at the folder: anything written there while the keep was
    /// going on (by a slow check, or an AI still working) hasn't been kept, and must still
    /// show as new work.
    fn mark_kept(&mut self, name: &str, seq: Option<i64>, in_folder: &Manifest) -> Result<()> {
        let row = self.try_row(name)?;
        let _ = self.conn.execute(
            "DELETE FROM meta WHERE key IN (?1, ?2)",
            params![format!("try_intent:{name}"), format!("try_reopened:{name}")],
        );
        self.clear_combined(name);
        self.conn
            .execute(
                "UPDATE tries SET status = 'kept', kept_seq = ?1, closed = ?2 WHERE name = ?3",
                params![seq, chrono::Utc::now().timestamp(), name],
            )?;
        if row.path.is_some() {
            // The worktree stays. What was kept is where any further work there starts
            // from (the Try opens again when the folder holds something else).
            let mh = self.put_blob_near(&self.conn, &Store::encode_manifest(in_folder), Some(&row.manifest))?;
            self.conn.execute(
                "UPDATE tries SET manifest = ?1, base = ?1, base_seq = COALESCE(?2, base_seq) WHERE name = ?3",
                params![&mh[..], self.head_seq()?, name],
            )?;
        } else {
            self.remove_own_folder(name);
        }
        Ok(())
    }

    /// Brings a Try up to date: what changed in the main project since the Try started is
    /// combined into the Try's folder, and the Try then starts from the main project as it
    /// is now. The main project is not changed. If both sides changed the same lines,
    /// nothing is changed and the clashes are returned; `take` chooses a side per file.
    /// The Try is saved first, so whatever is replaced can still be found in its history.
    pub fn update_try(
        &mut self,
        name: &str,
        take: &BTreeMap<String, Side>,
        dry_run: bool,
        actor: &str,
    ) -> Result<UpdateOutcome> {
        self.refuse_if_busy(name)?;
        let who = Why { actor: actor.into(), ..Default::default() };
        if matches!(self.try_row(name), Ok(Row { path: Some(_), ref status, .. }) if status != "open") {
            let _ = self.save_try(name, &who);
        }
        let row = self.open_try(name)?;
        if !self.folder_ok(&row) {
            bail!(
                "Try \"{name}\" is a Git worktree whose folder is gone ({}), so there is nothing to bring up to date.\n\
                 Asqu still has its work as last saved: keep that with `asqu try keep {name}`, or drop it with `asqu try toss {name}`.",
                self.try_dir(name).display()
            );
        }
        self.refuse_partly_checked_out(name, &row)?;
        self.save_try(name, &who)?;
        self.save(&who)?; // the main project exactly as it is now
        let row = self.try_row(name)?;
        let base = self.base_of(&row)?;
        let ours = self.current_manifest()?;
        let theirs = self.manifest_from_hash(&row.manifest)?;
        for path in take.keys() {
            if !base.contains_key(path) && !ours.contains_key(path) && !theirs.contains_key(path) {
                bail!("\"{path}\" isn't a file in this Try or the main project; use the file names exactly as listed");
            }
        }
        let (merged, clashes) = self.combine(&base, &ours, &theirs, false, take)?;
        if !clashes.is_empty() {
            let questions = clashes
                .iter()
                .map(|p| self.explain_clash(p, &base, &ours, &theirs))
                .collect::<Result<_>>()?;
            return Ok(UpdateOutcome::Clash { files: clashes, questions });
        }
        let changes = Store::diff(&theirs, &merged);
        let head = self.head_seq()?;
        let already = changes.is_empty() && Store::diff(&base, &ours).is_empty();
        if already {
            return Ok(UpdateOutcome::UpToDate);
        }
        if dry_run {
            return Ok(UpdateOutcome::Updated { changes, dry_run: true });
        }
        let dir = self.try_dir(name);
        // While the folder is half written, the background helper leaves it alone.
        let _busy = self.hold_busy(name)?;
        self.apply(&dir, &changes, &merged)?;
        // From here on the Try starts from the main project as it is now.
        self.conn.execute(
            "UPDATE tries SET base_seq = COALESCE(?1, base_seq), base = NULL WHERE name = ?2",
            params![head, name],
        )?;
        self.save_try(name, &Why { request: "Brought up to date with the main project".into(), actor: actor.into(), ..Default::default() })?;
        Ok(UpdateOutcome::Updated { changes, dry_run: false })
    }

    /// Three-way combine: `base` is where the Try started, `ours` the main project now,
    /// `theirs` the Try. Changes on one side only are taken as they are; text files changed
    /// on both sides are combined line by line. Returns the result and any clashing files.
    pub(crate) fn combine(
        &self,
        base: &Manifest,
        ours: &Manifest,
        theirs: &Manifest,
        prefer_try: bool,
        take: &BTreeMap<String, Side>,
    ) -> Result<(Manifest, Vec<String>)> {
        let mut paths: Vec<&String> = base.keys().chain(ours.keys()).chain(theirs.keys()).collect();
        paths.sort();
        paths.dedup();

        let mut out = Manifest::new();
        let mut clashes = Vec::new();
        for path in paths {
            let (b, o, t) = (base.get(path), ours.get(path), theirs.get(path));
            let pick = if o == t {
                o.copied() // the same on both sides
            } else if let Some(side) = take.get(path).filter(|_| b != t) {
                // The person's choice for a file the Try changed wins, whatever else is set.
                if *side == Side::Try { t.copied() } else { o.copied() }
            } else if b == t {
                o.copied() // the Try didn't touch it
            } else if b == o || prefer_try {
                t.copied() // only the Try changed it (or the person chose the Try's versions)
            } else {
                match (b, o, t) {
                    (Some(b), Some(o), Some(t)) => match self.combine_text(b, o, t)? {
                        // "Can be run" is combined like the text: a change to it on either side is kept.
                        Some(h) => Some(FileRef { hash: h, exec: if t.exec != b.exec { t.exec } else { o.exec } }),
                        None => {
                            clashes.push(path.clone());
                            continue;
                        }
                    },
                    _ => {
                        // Removed on one side and changed on the other, or added twice differently.
                        clashes.push(path.clone());
                        continue;
                    }
                }
            };
            if let Some(f) = pick {
                out.insert(path.clone(), f);
            }
        }
        Ok((out, clashes))
    }

    /// Runs a check in a brand-new folder holding only `files` (no ignored files, no
    /// borrowed packages), then removes the folder. Returns the result and the
    /// fingerprint of what was checked.
    pub(crate) fn run_check_clean(&self, files: &Manifest, cmd: &str) -> Result<(CheckResult, crate::receipt::Checked)> {
        let dir = self.fresh_copy(files)?;
        let out = (|| {
            let checked = crate::receipt::Checked::of(&dir)?;
            Ok((run_check(cmd, &dir)?, checked))
        })();
        let _ = fs::remove_dir_all(&dir);
        out
    }

    /// Makes a brand-new private folder holding exactly `files`. The caller removes it.
    pub(crate) fn fresh_copy(&self, files: &Manifest) -> Result<PathBuf> {
        let mut r = [0u8; 8];
        getrandom::getrandom(&mut r).map_err(|e| anyhow::anyhow!("{e}"))?;
        let dir = std::env::temp_dir().join(format!("asqu-copy-{}", hash::hex(&r)));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut make = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        make.create(&dir).with_context(|| format!("making {}", dir.display()))?;
        if let Err(e) = self.materialize(&dir, files) {
            let _ = fs::remove_dir_all(&dir);
            return Err(e);
        }
        Ok(dir)
    }

    /// Describes one clashing file in plain words, with its clashing parts.
    fn explain_clash(&self, path: &str, base: &Manifest, ours: &Manifest, theirs: &Manifest) -> Result<Clash> {
        let (b, o, t) = (base.get(path), ours.get(path), theirs.get(path));
        let what = match (b, o, t) {
            (Some(_), None, Some(_)) => "the main project removed it; the Try changed it",
            (Some(_), Some(_), None) => "the Try removed it; the main project changed it",
            (None, Some(_), Some(_)) => "both added it, with different contents",
            _ => "both changed the same lines",
        };
        let mut clash = Clash { path: path.to_string(), what: what.to_string(), parts: Vec::new() };
        let (Some(b), Some(o), Some(t)) = (b, o, t) else { return Ok(clash) };
        let (b, o, t) = (self.get_blob(&b.hash)?, self.get_blob(&o.hash)?, self.get_blob(&t.hash)?);
        let (Ok(b), Ok(o), Ok(t)) = (std::str::from_utf8(&b), std::str::from_utf8(&o), std::str::from_utf8(&t)) else {
            clash.what = "both changed it (it isn't text, so it can't be combined line by line)".into();
            return Ok(clash);
        };
        if o.lines().zip(t.lines()).all(|(a, b)| a == b) && o.lines().count() == t.lines().count() {
            clash.what = "both changed it the same way, apart from line endings".into();
            return Ok(clash);
        }
        let mut opts = diffy::MergeOptions::new();
        opts.set_conflict_style(diffy::ConflictStyle::Merge).set_conflict_marker_length(MARKER_LEN);
        // Markers only start a line of their own if the text before them ends with one.
        let line_end = |s: &str| if s.is_empty() || s.ends_with('\n') { s.to_string() } else { format!("{s}\n") };
        let (b, o, t) = (line_end(b), line_end(o), line_end(t));
        let Err(marked) = opts.merge(&b, &o, &t) else { return Ok(clash) };
        let (start, mid, end) = ("<".repeat(MARKER_LEN), "=".repeat(MARKER_LEN), ">".repeat(MARKER_LEN));
        let mut line = 0;
        let mut part: Option<(usize, Vec<&str>, Vec<&str>, bool)> = None;
        for l in marked.lines() {
            match &mut part {
                None if l.starts_with(&start) => part = Some((line + 1, Vec::new(), Vec::new(), false)),
                None => line += 1,
                Some(p) if l == mid => p.3 = true,
                Some(_) if l.starts_with(&end) => {
                    let (at, main, tried, _) = part.take().unwrap_or_default();
                    line += main.len().max(tried.len());
                    clash.parts.push(ClashPart { line: at, main: shorten(&main), try_text: shorten(&tried) });
                }
                Some((_, main, _, false)) => main.push(l),
                Some((_, _, tried, true)) => tried.push(l),
            }
        }
        Ok(clash)
    }

    fn combine_text(&self, b: &FileRef, o: &FileRef, t: &FileRef) -> Result<Option<Hash>> {
        let o_hash = o.hash;
        let (b, o, t) = (self.get_blob(&b.hash)?, self.get_blob(&o.hash)?, self.get_blob(&t.hash)?);
        let (Ok(b), Ok(o), Ok(t)) = (std::str::from_utf8(&b), std::str::from_utf8(&o), std::str::from_utf8(&t)) else {
            return Ok(None); // binary files can't be combined line by line
        };
        match diffy::merge(b, o, t) {
            Ok(merged) => Ok(Some(self.put_blob_near(&self.conn, merged.as_bytes(), Some(&o_hash))?)),
            Err(_) => Ok(None),
        }
    }
}

fn shorten(lines: &[&str]) -> String {
    let mut out = lines.iter().take(PART_LINES).copied().collect::<Vec<_>>().join("\n");
    if lines.len() > PART_LINES {
        out += &format!("\n…and {} more line(s)", lines.len() - PART_LINES);
    }
    out
}

/// Lets a Try use the main project's downloaded packages without copying them.
fn link_packages(root: &Path, dir: &Path) {
    #[cfg(unix)]
    {
        let (src, dst) = (root.join("node_modules"), dir.join("node_modules"));
        if src.is_dir() && !dst.exists() {
            let _ = std::os::unix::fs::symlink(&src, &dst);
        }
    }
}

pub(crate) fn run_check(cmd: &str, dir: &Path) -> Result<CheckResult> {
    let out = crate::platform::shell(cmd)
        .current_dir(dir)
        .output()
        .with_context(|| format!("couldn't run the check `{cmd}`"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    let lines: Vec<&str> = text.lines().collect();
    let tail = lines[lines.len().saturating_sub(20)..].join("\n");
    Ok(CheckResult { command: cmd.to_string(), passed: out.status.success(), output: tail })
}

#[cfg(test)]
#[path = "popup/tests.rs"]
mod popup_tests;
