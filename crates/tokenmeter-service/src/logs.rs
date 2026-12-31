//! Finds session logs in each tool's own folder and imports them in batches.
use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use tokenmeter_core::log_import::{ImportError, ImportReport};
use tokenmeter_core::storage::{SourceRegistration, Store, StoreError, scoped_identity};

use crate::profile::{Gaps, SourceName};

const MAX_DEPTH: usize = 8;
const MAX_FILES: usize = 50_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Stamp {
    length: u64,
    modified: Option<SystemTime>,
}

struct Pending {
    path: PathBuf,
    /// Identifies the file across runs. Only its digest is stored.
    name: String,
    stamp: Stamp,
    session_totals: usize,
    observations: usize,
}

/// The import state of one tool's logs during this run.
pub(crate) struct LogImporter {
    name: SourceName,
    pending: VecDeque<Pending>,
    seen: HashMap<String, Stamp>,
    /// Logs in a compressed form that is not read.
    pub compressed: u64,
    pub folder_missing: bool,
    pub failed_files: u64,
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
            compressed: 0,
            folder_missing: false,
            failed_files: 0,
            scanned: false,
        }
    }

    pub fn remaining(&self) -> usize {
        self.pending.len()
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
        self.compressed = 0;
        self.failed_files = 0;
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
        for (path, stamp) in files {
            let name = match self.name {
                // Codex moves a finished session to its archive folder under the
                // same unique file name. It must stay the same file here.
                SourceName::CodexHistory => path.file_name().map(PathBuf::from),
                _ => path.strip_prefix(home).ok().map(PathBuf::from),
            };
            let Some(name) = name.map(|n| n.to_string_lossy().replace('\\', "/")) else {
                continue;
            };
            if self.seen.get(&name) != Some(&stamp) {
                self.pending.push_back(Pending {
                    path,
                    name,
                    stamp,
                    session_totals: 0,
                    observations: 0,
                });
            }
        }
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
                if name.ends_with(".jsonl.zst") {
                    self.compressed += 1;
                } else if name.ends_with(".jsonl")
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
        let mut generation = cursor.as_ref().map_or(0, |c| c.checkpoint.generation);
        // These logs only grow. A shorter file was replaced, and is read again.
        // Records that were already imported are recognized by their own IDs.
        if u64::try_from(committed).is_ok_and(|offset| offset > file.stamp.length) {
            generation += 1;
        }
        let opened = open_regular(&file.path);
        let result = match opened {
            Some(mut input) => {
                self.import(store, &mut input, source, stream, generation, key, now_ms)
            }
            None => Err(ImportError::Io),
        };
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
                    if committed == 0 && file.session_totals > 0 && file.observations == 0 {
                        gaps.files_without_usage = 1;
                    }
                    self.seen.insert(file.name, file.stamp);
                }
            }
            Err(ImportError::Storage(error)) => {
                self.pending.push_front(file);
                return Err(error);
            }
            Err(_) => {
                self.failed_files += 1;
                self.seen.insert(file.name, file.stamp);
            }
        }
        Ok(Step::Imported(gaps))
    }

    #[allow(clippy::too_many_arguments)]
    fn import(
        &self,
        store: &mut Store,
        input: &mut File,
        source: &SourceRegistration,
        stream: [u8; 32],
        generation: i64,
        identity_key: &[u8; 32],
        received_at_ms: i64,
    ) -> Result<(ImportReport, usize), ImportError> {
        if self.name == SourceName::CodexHistory {
            use tokenmeter_codex::history::{HistoryImport, import_history};
            let request = HistoryImport {
                source,
                stream,
                generation,
                identity_key,
                received_at_ms,
            };
            let report = import_history(store, input, &request)?;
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
            Ok((import_history(store, input, &request)?, 0))
        }
    }
}

/// Open without following a link that replaced the file after the scan.
fn open_regular(path: &Path) -> Option<File> {
    fs::symlink_metadata(path)
        .ok()
        .filter(fs::Metadata::is_file)?;
    let file = File::open(path).ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}
