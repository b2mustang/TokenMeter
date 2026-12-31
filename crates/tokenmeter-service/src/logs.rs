//! Finds session logs in each tool's own folder and imports them in batches.
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use tokenmeter_codex::archive::Archive;
use tokenmeter_core::log_import::{ImportError, ImportReport};
use tokenmeter_core::storage::{SourceRegistration, Store, StoreError, scoped_identity};
use tokenmeter_core::usage_store::{IngestBatch, StreamCheckpoint};

use crate::profile::{Gaps, SourceName};

const MAX_DEPTH: usize = 8;
const MAX_FILES: usize = 50_000;
/// Codex compresses older sessions. Claude Code does not.
const ARCHIVE_SUFFIX: &str = ".zst";

fn is_log(name: &str) -> bool {
    name.ends_with(".jsonl")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Stamp {
    length: u64,
    modified: Option<SystemTime>,
}

struct Pending {
    path: PathBuf,
    /// Identifies the file across runs. Only its digest is stored. A compressed
    /// session keeps the name that it had before.
    name: String,
    stamp: Stamp,
    compressed: bool,
    /// Stays open between batches, because it can only be read forward.
    archive: Option<Archive<File>>,
    /// Whether this run read it from the start.
    whole: bool,
    session_totals: usize,
    observations: usize,
}

/// The import state of one tool's logs during this run.
pub(crate) struct LogImporter {
    name: SourceName,
    pending: VecDeque<Pending>,
    seen: HashMap<String, Stamp>,
    pub folder_missing: bool,
    /// Files that could not be read, until they change or disappear.
    failed: HashSet<String>,
    /// Whether the folder was looked at, so that nothing pending means done.
    pub scanned: bool,
}

pub(crate) enum Step {
    Idle,
    /// More work may remain.
    Imported(Gaps),
}

impl LogImporter {
    pub fn new(name: SourceName) -> Self {
        Self {
            name,
            pending: VecDeque::new(),
            seen: HashMap::new(),
            folder_missing: false,
            failed: HashSet::new(),
            scanned: false,
        }
    }

    pub fn remaining(&self) -> usize {
        self.pending.len()
    }

    pub fn failed(&self) -> u64 {
        self.failed.len() as u64
    }

    /// Queue files that changed since they were last read in this run. Symbolic
    /// links are never followed, so nothing outside the tool's folder is read.
    pub fn scan(&mut self, home: &Path) {
        if !self.pending.is_empty() {
            return;
        }
        let roots: &[&str] = match self.name {
            SourceName::CodexHistory => &["sessions", "archived_sessions"],
            _ => &["projects"],
        };
        let mut files = Vec::new();
        self.folder_missing = true;
        self.scanned = true;
        for root in roots {
            let root = home.join(root);
            if fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir()) {
                self.folder_missing = false;
                self.walk(&root, 0, &mut files);
            }
        }
        // Oldest first, so an interrupted first import leaves no early hole.
        files.sort_by_key(|(_, stamp)| stamp.modified);
        let plain: HashSet<String> = (files.iter())
            .filter_map(|(path, _)| path.file_name()?.to_str())
            .filter(|name| !name.ends_with(ARCHIVE_SUFFIX))
            .map(str::to_owned)
            .collect();
        let mut present = HashSet::new();
        for (path, stamp) in files {
            let name = match self.name {
                // Codex moves a finished session to its archive folder under the
                // same unique file name. It must stay the same file here.
                SourceName::CodexHistory => path.file_name().map(PathBuf::from),
                _ => path.strip_prefix(home).ok().map(PathBuf::from),
            };
            let Some(mut name) = name.map(|n| n.to_string_lossy().replace('\\', "/")) else {
                continue;
            };
            let compressed = name.ends_with(ARCHIVE_SUFFIX);
            if compressed {
                name.truncate(name.len() - ARCHIVE_SUFFIX.len());
                // While Codex changes the form of a session, both can exist.
                if plain.contains(&name) {
                    continue;
                }
            }
            present.insert(name.clone());
            if self.seen.get(&name) != Some(&stamp) {
                self.failed.remove(&name);
                self.pending.push_back(Pending {
                    path,
                    name,
                    stamp,
                    compressed,
                    archive: None,
                    whole: false,
                    session_totals: 0,
                    observations: 0,
                });
            }
        }
        self.failed.retain(|name| present.contains(name));
    }

    fn walk(&mut self, directory: &Path, depth: usize, files: &mut Vec<(PathBuf, Stamp)>) {
        let Ok(entries) = fs::read_dir(directory) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                if depth < MAX_DEPTH {
                    self.walk(&path, depth + 1, files);
                }
            } else if kind.is_file() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let archive = self.name == SourceName::CodexHistory
                    && name.strip_suffix(ARCHIVE_SUFFIX).is_some_and(is_log);
                if (archive || is_log(&name))
                    && files.len() < MAX_FILES
                    && let Ok(meta) = entry.metadata()
                {
                    files.push((
                        path,
                        Stamp {
                            length: meta.len(),
                            modified: meta.modified().ok(),
                        },
                    ));
                }
            }
        }
    }

    /// Import one bounded batch. An unreadable file is skipped until it changes,
    /// and a storage failure is returned.
    pub fn step(
        &mut self,
        store: &mut Store,
        source: &SourceRegistration,
        key: &[u8; 32],
        now_ms: i64,
    ) -> Result<Step, StoreError> {
        let Some(mut file) = self.pending.pop_front() else {
            return Ok(Step::Idle);
        };
        let stream = scoped_identity(key, source.id, &[b"log-file-v1", file.name.as_bytes()]);
        let cursor = store.cursor(source.id, &stream)?;
        let committed = cursor.as_ref().map_or(0, |c| c.checkpoint.committed_offset);
        file.whole |= committed == 0;
        let mut generation = cursor.as_ref().map_or(0, |c| c.checkpoint.generation);
        // These logs only grow. A shorter file was replaced, and is read again.
        // Records that were already imported are recognized by their own IDs.
        let replaced = u64::try_from(committed).is_ok_and(|offset| offset > file.stamp.length);
        if replaced && !file.compressed {
            generation += 1;
        }
        let finished = scoped_identity(key, source.id, &[b"log-archive-v1", file.name.as_bytes()]);
        if file.compressed && file.archive.is_none() {
            // Reading an archive to its end only to find nothing new is slow.
            let length = store.cursor(source.id, &finished)?;
            let length = length.map(|c| c.checkpoint.committed_offset);
            if length.and_then(|n| u64::try_from(n).ok()) == Some(file.stamp.length) {
                self.seen.insert(file.name, file.stamp);
                return Ok(Step::Imported(Gaps::default()));
            }
            file.archive = open_regular(&file.path).map(Archive::new);
        }
        let result = self.import(store, &mut file, source, stream, generation, key, now_ms);
        let mut gaps = Gaps::default();
        match result {
            Ok((report, session_totals)) => {
                gaps.rejected = report.rejected as u64;
                gaps.oversized = report.oversized as u64;
                file.session_totals += session_totals;
                file.observations += report.observations;
                if report.more {
                    self.pending.push_front(file);
                } else {
                    if file.whole && file.session_totals > 0 && file.observations == 0 {
                        gaps.files_without_usage = 1;
                    }
                    if file.compressed {
                        mark_finished(store, source, finished, file.stamp.length, now_ms)?;
                    }
                    self.seen.insert(file.name, file.stamp);
                }
            }
            Err(ImportError::Storage(error)) => {
                file.archive = None;
                self.pending.push_front(file);
                return Err(error);
            }
            Err(_) => {
                self.failed.insert(file.name.clone());
                self.seen.insert(file.name, file.stamp);
            }
        }
        Ok(Step::Imported(gaps))
    }

    #[allow(clippy::too_many_arguments)]
    fn import(
        &self,
        store: &mut Store,
        file: &mut Pending,
        source: &SourceRegistration,
        stream: [u8; 32],
        generation: i64,
        identity_key: &[u8; 32],
        received_at_ms: i64,
    ) -> Result<(ImportReport, usize), ImportError> {
        let open = || open_regular(&file.path).ok_or(ImportError::Io);
        if self.name == SourceName::CodexHistory {
            use tokenmeter_codex::history::{HistoryImport, import_history};
            let request = HistoryImport {
                source,
                stream,
                generation,
                identity_key,
                received_at_ms,
            };
            let report = match &mut file.archive {
                Some(archive) => import_history(store, archive, &request)?,
                None if file.compressed => return Err(ImportError::Io),
                None => import_history(store, &mut BufReader::new(open()?), &request)?,
            };
            Ok((report.import, report.session_totals))
        } else {
            use tokenmeter_claude::history::{HistoryImport, import_history};
            let request = HistoryImport {
                source,
                stream,
                generation,
                identity_key,
                expected_version: None,
                received_at_ms,
            };
            Ok((import_history(store, &mut open()?, &request)?, 0))
        }
    }
}

/// Remember the length of an archive that was read to its end.
fn mark_finished(
    store: &mut Store,
    source: &SourceRegistration,
    stream: [u8; 32],
    length: u64,
    now_ms: i64,
) -> Result<(), StoreError> {
    let old = store.cursor(source.id, &stream)?;
    let next = StreamCheckpoint {
        // The new length can be smaller, which only a new generation allows.
        generation: old.as_ref().map_or(0, |c| c.checkpoint.generation + 1),
        committed_offset: i64::try_from(length).map_err(|_| StoreError::Invalid)?,
        parser_version: source.adapter_version,
        ..Default::default()
    };
    store.ingest(&IngestBatch {
        source: source.id,
        stream,
        expected_version: old.map_or(0, |c| c.state_version),
        next,
        committed_at_ms: now_ms,
        observations: Vec::new(),
    })?;
    Ok(())
}

/// Open without following a link that replaced the file after the scan.
fn open_regular(path: &Path) -> Option<File> {
    fs::symlink_metadata(path)
        .ok()
        .filter(fs::Metadata::is_file)?;
    let file = File::open(path).ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}
