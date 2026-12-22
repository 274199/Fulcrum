//! Session-scoped file change tracking and structured diff generation.

use agent_protocol::{
    DiffHunk, DiffLine, DiffLineKind, DiffScope, FileChangeStatus, FileChangeView, FileDiffView,
};
use ignore::WalkBuilder;
use similar::{ChangeTag, TextDiff};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;
use tempfile::TempDir;
use thiserror::Error;

const MAX_DIFF_BYTES: u64 = 1024 * 1024;
const MAX_DIFF_LINES: usize = 20_000;
const BINARY_SNIFF_BYTES: usize = 8 * 1024;
const EXCLUDED_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".venv",
    "dist",
    "build",
    ".cache",
    ".next",
    ".turbo",
    "coverage",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".idea",
    ".vscode",
];

#[derive(Debug, Error)]
pub enum TrackerError {
    #[error("project root is not a directory: {0}")]
    InvalidRoot(String),

    #[error("failed to access file tracker temporary directory: {0}")]
    Temp(String),

    #[error("git command failed: {0}")]
    Git(String),

    #[error("failed to read project file: {0}")]
    Io(String),

    #[error("no changes for the requested scope")]
    NoChanges,

    #[error("file not found in tracked changes: {0}")]
    FileNotFound(String),

    #[error("no baseline for the requested diff scope")]
    NoBaseline,

    #[error("file tracker internal error: {0}")]
    Internal(String),
}

/// Tracks files changed during a session and produces structured diffs.
pub struct FileTracker {
    backend: Backend,
    session_baseline: Baseline,
    turn_baseline: Option<Baseline>,
    last_changes: Vec<FileChangeView>,
}

enum Backend {
    Git(GitBackend),
    Plain(PlainBackend),
}

#[derive(Clone)]
enum Baseline {
    Git(String),
    Plain(PlainSnapshot),
}

struct ChangeRecord {
    path: String,
    old_path: Option<String>,
    status: FileChangeStatus,
    added_lines: u32,
    removed_lines: u32,
    detail: ChangeDetail,
}

enum ChangeDetail {
    Git {
        base_tree: String,
        current_tree: String,
        repo_path: String,
        old_repo_path: Option<String>,
    },
    Plain {
        base_entry: Option<PlainEntry>,
    },
}

impl FileTracker {
    pub fn new(project_root: impl Into<PathBuf>) -> Result<Self, TrackerError> {
        let root = project_root.into();
        if !root.is_dir() {
            return Err(TrackerError::InvalidRoot(root.display().to_string()));
        }
        if let Some(git) = GitBackend::detect(&root)? {
            let tree = git.generate_tree()?;
            return Ok(Self {
                backend: Backend::Git(git),
                session_baseline: Baseline::Git(tree),
                turn_baseline: None,
                last_changes: Vec::new(),
            });
        }
        let mut plain = PlainBackend::new(root)?;
        let snapshot = plain.capture()?;
        Ok(Self {
            backend: Backend::Plain(plain),
            session_baseline: Baseline::Plain(snapshot),
            turn_baseline: None,
            last_changes: Vec::new(),
        })
    }

    /// Captures the current worktree state as the baseline for `DiffScope::LastTurn`.
    pub fn begin_turn(&mut self) -> Result<(), TrackerError> {
        let baseline = match &mut self.backend {
            Backend::Git(git) => Baseline::Git(git.generate_tree()?),
            Backend::Plain(plain) => Baseline::Plain(plain.capture()?),
        };
        self.turn_baseline = Some(baseline);
        Ok(())
    }

    /// Refreshes changes relative to the session baseline, returning `None` when unchanged.
    pub fn refresh(&mut self) -> Result<Option<Vec<FileChangeView>>, TrackerError> {
        let baseline = self.session_baseline.clone();
        let records = self.compute_changes(&baseline)?;
        let views: Vec<FileChangeView> = records
            .iter()
            .map(|record| FileChangeView {
                path: record.path.clone(),
                status: record.status,
                added_lines: record.added_lines,
                removed_lines: record.removed_lines,
            })
            .collect();
        if views == self.last_changes {
            Ok(None)
        } else {
            self.last_changes = views.clone();
            Ok(Some(views))
        }
    }

    /// Rebuilds the session baseline after `NewSession` and clears tracked changes.
    pub fn reset_session(&mut self) -> Result<(), TrackerError> {
        let baseline = match &mut self.backend {
            Backend::Git(git) => Baseline::Git(git.generate_tree()?),
            Backend::Plain(plain) => Baseline::Plain(plain.capture()?),
        };
        self.session_baseline = baseline;
        self.turn_baseline = None;
        self.last_changes.clear();
        Ok(())
    }

    /// Produces a structured diff for a scope and optional project-relative file path.
    ///
    /// When `file` is `None`, the first changed file (sorted by path) is used.
    pub fn diff(
        &mut self,
        scope: DiffScope,
        file: Option<&str>,
    ) -> Result<FileDiffView, TrackerError> {
        let baseline = match scope {
            DiffScope::LastTurn => self.turn_baseline.clone().ok_or(TrackerError::NoBaseline)?,
            DiffScope::SessionBaseline => self.session_baseline.clone(),
        };
        let mut records = self.compute_changes(&baseline)?;
        if records.is_empty() {
            return Err(TrackerError::NoChanges);
        }
        let record = match file {
            Some(raw) => {
                let normalized = normalize_relative(raw);
                records
                    .into_iter()
                    .find(|record| {
                        record.path == normalized
                            || record.old_path.as_deref() == Some(normalized.as_str())
                    })
                    .ok_or(TrackerError::FileNotFound(normalized))?
            }
            None => records.remove(0),
        };
        self.build_diff_view(&record)
    }

    fn compute_changes(&mut self, baseline: &Baseline) -> Result<Vec<ChangeRecord>, TrackerError> {
        match (&mut self.backend, baseline) {
            (Backend::Git(git), Baseline::Git(base_tree)) => {
                let current_tree = git.generate_tree()?;
                let changes = git.changes(base_tree, &current_tree)?;
                Ok(changes
                    .into_iter()
                    .map(|change| ChangeRecord {
                        path: change.path,
                        old_path: change.old_path,
                        status: change.status,
                        added_lines: change.added_lines,
                        removed_lines: change.removed_lines,
                        detail: ChangeDetail::Git {
                            base_tree: base_tree.clone(),
                            current_tree: current_tree.clone(),
                            repo_path: change.repo_path,
                            old_repo_path: change.old_repo_path,
                        },
                    })
                    .collect())
            }
            (Backend::Plain(plain), Baseline::Plain(snapshot)) => {
                let changes = plain.changes(snapshot)?;
                Ok(changes
                    .into_iter()
                    .map(|change| ChangeRecord {
                        path: change.path,
                        old_path: None,
                        status: change.status,
                        added_lines: change.added_lines,
                        removed_lines: change.removed_lines,
                        detail: ChangeDetail::Plain {
                            base_entry: change.base_entry,
                        },
                    })
                    .collect())
            }
            _ => Err(TrackerError::Internal(
                "tracker backend does not match baseline kind".to_owned(),
            )),
        }
    }

    fn build_diff_view(&self, record: &ChangeRecord) -> Result<FileDiffView, TrackerError> {
        match (&self.backend, &record.detail) {
            (
                Backend::Git(git),
                ChangeDetail::Git {
                    base_tree,
                    current_tree,
                    repo_path,
                    old_repo_path,
                },
            ) => {
                let old_size = if record.status == FileChangeStatus::Added {
                    0
                } else {
                    let old_path = old_repo_path.as_deref().unwrap_or(repo_path);
                    git.blob_size(base_tree, old_path)?
                };
                let new_size = if record.status == FileChangeStatus::Deleted {
                    0
                } else {
                    git.blob_size(current_tree, repo_path)?
                };
                let old_bytes =
                    if old_size <= MAX_DIFF_BYTES && record.status != FileChangeStatus::Added {
                        let old_path = old_repo_path.as_deref().unwrap_or(repo_path);
                        Some(git.show_blob(base_tree, old_path)?)
                    } else {
                        None
                    };
                let new_bytes =
                    if new_size <= MAX_DIFF_BYTES && record.status != FileChangeStatus::Deleted {
                        Some(git.show_blob(current_tree, repo_path)?)
                    } else {
                        None
                    };
                Ok(make_diff_view(DiffViewInput {
                    path: record.path.clone(),
                    old_path: record.old_path.clone(),
                    status: record.status,
                    added_lines: record.added_lines,
                    removed_lines: record.removed_lines,
                    old_bytes: old_bytes.as_deref(),
                    new_bytes: new_bytes.as_deref(),
                    old_size,
                    new_size,
                }))
            }
            (Backend::Plain(plain), ChangeDetail::Plain { base_entry }) => {
                let old_size = base_entry.as_ref().map(|entry| entry.size).unwrap_or(0);
                let new_size = if record.status == FileChangeStatus::Deleted {
                    0
                } else {
                    fs::metadata(plain.root.join(&record.path))
                        .map(|meta| meta.len())
                        .unwrap_or(0)
                };
                let old_bytes =
                    if old_size <= MAX_DIFF_BYTES && record.status != FileChangeStatus::Added {
                        base_entry
                            .as_ref()
                            .and_then(|entry| entry.backup.as_ref())
                            .and_then(|path| fs::read(path).ok())
                    } else {
                        None
                    };
                let new_bytes =
                    if new_size <= MAX_DIFF_BYTES && record.status != FileChangeStatus::Deleted {
                        fs::read(plain.root.join(&record.path)).ok()
                    } else {
                        None
                    };
                Ok(make_diff_view(DiffViewInput {
                    path: record.path.clone(),
                    old_path: record.old_path.clone(),
                    status: record.status,
                    added_lines: record.added_lines,
                    removed_lines: record.removed_lines,
                    old_bytes: old_bytes.as_deref(),
                    new_bytes: new_bytes.as_deref(),
                    old_size,
                    new_size,
                }))
            }
            _ => Err(TrackerError::Internal(
                "tracker backend does not match change detail".to_owned(),
            )),
        }
    }
}

struct GitBackend {
    root: PathBuf,
    _temp: TempDir,
    objects_dir: PathBuf,
    index_path: PathBuf,
    alternate_objects: PathBuf,
    prefix: String,
}

struct GitChange {
    path: String,
    old_path: Option<String>,
    status: FileChangeStatus,
    added_lines: u32,
    removed_lines: u32,
    repo_path: String,
    old_repo_path: Option<String>,
}

impl GitBackend {
    fn detect(root: &Path) -> Result<Option<Self>, TrackerError> {
        let inside = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["rev-parse", "--is-inside-work-tree"])
            .output();
        let Ok(output) = inside else {
            return Ok(None);
        };
        if !output.status.success() || String::from_utf8_lossy(&output.stdout).trim() != "true" {
            return Ok(None);
        }
        let toplevel =
            run_git_raw(root, &["rev-parse", "--show-toplevel"]).map_err(TrackerError::Git)?;
        let toplevel = PathBuf::from(String::from_utf8_lossy(&toplevel).trim());
        let root_canonical = root
            .canonicalize()
            .map_err(|error| TrackerError::Io(error.to_string()))?;
        let toplevel_canonical = toplevel
            .canonicalize()
            .map_err(|error| TrackerError::Io(error.to_string()))?;
        let prefix = root_canonical
            .strip_prefix(&toplevel_canonical)
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let prefix = prefix.trim_matches('/').to_owned();
        let objects = run_git_raw(root, &["rev-parse", "--git-path", "objects"])
            .map_err(TrackerError::Git)?;
        let objects_text = String::from_utf8_lossy(&objects).trim().to_owned();
        let objects_path = PathBuf::from(&objects_text);
        let alternate_objects = if objects_path.is_absolute() {
            objects_path
        } else {
            root.join(objects_path)
        };
        let temp = tempfile::tempdir().map_err(|error| TrackerError::Temp(error.to_string()))?;
        let objects_dir = temp.path().join("objects");
        fs::create_dir_all(&objects_dir).map_err(|error| TrackerError::Io(error.to_string()))?;
        let index_path = temp.path().join("index");
        Ok(Some(Self {
            root: root.to_path_buf(),
            _temp: temp,
            objects_dir,
            index_path,
            alternate_objects,
            prefix,
        }))
    }

    fn command(&self) -> Command {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(&self.root)
            .env("GIT_INDEX_FILE", &self.index_path)
            .env("GIT_OBJECT_DIRECTORY", &self.objects_dir)
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &self.alternate_objects);
        command
    }

    fn run(&self, args: &[&str]) -> Result<Vec<u8>, TrackerError> {
        let output = self
            .command()
            .args(args)
            .output()
            .map_err(|error| TrackerError::Git(format!("failed to run git: {error}")))?;
        if !output.status.success() {
            return Err(TrackerError::Git(format!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(output.stdout)
    }

    fn generate_tree(&self) -> Result<String, TrackerError> {
        let _ = fs::remove_file(&self.index_path);
        self.run(&["add", "-A"])?;
        let tree = self.run(&["write-tree"])?;
        let tree = String::from_utf8_lossy(&tree).trim().to_owned();
        if tree.is_empty() {
            return Err(TrackerError::Git(
                "git write-tree returned empty tree".to_owned(),
            ));
        }
        Ok(tree)
    }

    fn blob_size(&self, tree: &str, repo_path: &str) -> Result<u64, TrackerError> {
        let spec = format!("{tree}:{repo_path}");
        let output = self.run(&["cat-file", "-s", &spec])?;
        String::from_utf8_lossy(&output)
            .trim()
            .parse::<u64>()
            .map_err(|error| TrackerError::Git(format!("invalid blob size for {spec}: {error}")))
    }

    fn show_blob(&self, tree: &str, repo_path: &str) -> Result<Vec<u8>, TrackerError> {
        let spec = format!("{tree}:{repo_path}");
        self.run(&["show", &spec])
    }

    fn changes(&self, base_tree: &str, current_tree: &str) -> Result<Vec<GitChange>, TrackerError> {
        let name_status =
            self.run(&["diff", "--name-status", "-z", "-M", base_tree, current_tree])?;
        let numstat = self.run(&["diff", "--numstat", "-z", "-M", base_tree, current_tree])?;
        let counts = parse_numstat(&String::from_utf8_lossy(&numstat));
        let entries = parse_name_status(&String::from_utf8_lossy(&name_status));
        let mut changes = Vec::new();
        for (code, old_repo, new_repo) in entries {
            let (new_project, old_project, status) = match code {
                'A' => {
                    let Some(new_project) = self.project_path(&new_repo) else {
                        continue;
                    };
                    (new_project, None, FileChangeStatus::Added)
                }
                'D' => {
                    let Some(project) = self.project_path(&new_repo) else {
                        continue;
                    };
                    (project, None, FileChangeStatus::Deleted)
                }
                'R' => {
                    let Some(new_project) = self.project_path(&new_repo) else {
                        continue;
                    };
                    let old_project = old_repo.as_deref().and_then(|p| self.project_path(p));
                    if old_project.is_none() {
                        (new_project, None, FileChangeStatus::Added)
                    } else {
                        (new_project, old_project, FileChangeStatus::Modified)
                    }
                }
                'C' => {
                    let Some(new_project) = self.project_path(&new_repo) else {
                        continue;
                    };
                    (new_project, None, FileChangeStatus::Added)
                }
                _ => {
                    let Some(project) = self.project_path(&new_repo) else {
                        continue;
                    };
                    (project, None, FileChangeStatus::Modified)
                }
            };
            let (added_lines, removed_lines) = counts
                .get(&new_repo)
                .or_else(|| old_repo.as_deref().and_then(|p| counts.get(p)))
                .copied()
                .unwrap_or((0, 0));
            let old_repo_path = if status == FileChangeStatus::Modified {
                old_repo.clone().or_else(|| Some(new_repo.clone()))
            } else {
                None
            };
            changes.push(GitChange {
                path: new_project,
                old_path: old_project,
                status,
                added_lines,
                removed_lines,
                repo_path: new_repo,
                old_repo_path,
            });
        }
        changes.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(changes)
    }

    fn project_path(&self, repo_path: &str) -> Option<String> {
        let normalized = repo_path.replace('\\', "/");
        let relative = if self.prefix.is_empty() {
            normalized
        } else {
            let prefix = format!("{}/", self.prefix);
            normalized.strip_prefix(&prefix)?.to_owned()
        };
        if relative.is_empty() || is_excluded_path(&relative) {
            None
        } else {
            Some(relative)
        }
    }
}

fn run_git_raw(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|error| format!("failed to run git: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(output.stdout)
}

fn parse_name_status(text: &str) -> Vec<(char, Option<String>, String)> {
    let tokens: Vec<&str> = text.split('\0').filter(|token| !token.is_empty()).collect();
    let mut entries = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let status = tokens[index];
        index += 1;
        let code = status.chars().next().unwrap_or('M');
        if code == 'R' || code == 'C' {
            if index + 1 >= tokens.len() {
                break;
            }
            entries.push((
                code,
                Some(tokens[index].to_owned()),
                tokens[index + 1].to_owned(),
            ));
            index += 2;
        } else {
            if index >= tokens.len() {
                break;
            }
            entries.push((code, None, tokens[index].to_owned()));
            index += 1;
        }
    }
    entries
}

fn parse_numstat(text: &str) -> HashMap<String, (u32, u32)> {
    let tokens: Vec<&str> = text.split('\0').filter(|token| !token.is_empty()).collect();
    let mut counts = HashMap::new();
    let mut index = 0;
    while index < tokens.len() {
        let parts: Vec<&str> = tokens[index].splitn(3, '\t').collect();
        if parts.len() != 3 {
            index += 1;
            continue;
        }
        let added = parts[0].parse::<u32>().unwrap_or(0);
        let removed = parts[1].parse::<u32>().unwrap_or(0);
        if parts[2].is_empty() && index + 2 < tokens.len() {
            counts.insert(tokens[index + 2].to_owned(), (added, removed));
            index += 3;
        } else {
            counts.insert(parts[2].to_owned(), (added, removed));
            index += 1;
        }
    }
    counts
}

struct PlainBackend {
    root: PathBuf,
    temp: TempDir,
    next_backup: u64,
}

#[derive(Clone)]
struct PlainEntry {
    size: u64,
    mtime: Option<SystemTime>,
    hash: u64,
    backup: Option<PathBuf>,
    is_binary: bool,
    line_count: Option<u32>,
}

#[derive(Clone)]
struct PlainSnapshot {
    entries: BTreeMap<String, PlainEntry>,
}

struct PlainChange {
    path: String,
    status: FileChangeStatus,
    added_lines: u32,
    removed_lines: u32,
    base_entry: Option<PlainEntry>,
}

impl PlainBackend {
    fn new(root: PathBuf) -> Result<Self, TrackerError> {
        let temp = tempfile::tempdir().map_err(|error| TrackerError::Temp(error.to_string()))?;
        Ok(Self {
            root,
            temp,
            next_backup: 0,
        })
    }

    fn capture(&mut self) -> Result<PlainSnapshot, TrackerError> {
        let metadata = walk_plain_files(&self.root)?;
        let mut entries = BTreeMap::new();
        for (relative, meta) in metadata {
            let entry = self.snapshot_entry(&relative, &meta)?;
            entries.insert(relative, entry);
        }
        Ok(PlainSnapshot { entries })
    }

    fn snapshot_entry(
        &mut self,
        relative: &str,
        meta: &fs::Metadata,
    ) -> Result<PlainEntry, TrackerError> {
        let size = meta.len();
        let mtime = meta.modified().ok();
        if size > MAX_DIFF_BYTES {
            return Ok(PlainEntry {
                size,
                mtime,
                hash: 0,
                backup: None,
                is_binary: false,
                line_count: None,
            });
        }
        let path = self.root.join(relative);
        let bytes = fs::read(&path)
            .map_err(|error| TrackerError::Io(format!("{}: {error}", path.display())))?;
        let hash = content_hash(&bytes);
        let is_binary = is_binary_bytes(&bytes);
        let line_count = if is_binary {
            None
        } else {
            Some(String::from_utf8_lossy(&bytes).lines().count() as u32)
        };
        let id = self.next_backup;
        self.next_backup += 1;
        let backup_path = self.temp.path().join(format!("backup-{id}"));
        fs::write(&backup_path, &bytes).map_err(|error| TrackerError::Io(error.to_string()))?;
        Ok(PlainEntry {
            size,
            mtime,
            hash,
            backup: Some(backup_path),
            is_binary,
            line_count,
        })
    }

    fn changes(&mut self, base: &PlainSnapshot) -> Result<Vec<PlainChange>, TrackerError> {
        let current = walk_plain_files(&self.root)?;
        let mut changes = Vec::new();
        for (relative, meta) in &current {
            let Some(base_entry) = base.entries.get(relative) else {
                let (added_lines, removed_lines) = self.added_counts(relative, meta)?;
                changes.push(PlainChange {
                    path: relative.clone(),
                    status: FileChangeStatus::Added,
                    added_lines,
                    removed_lines,
                    base_entry: None,
                });
                continue;
            };
            if base_entry.size == meta.len() && base_entry.mtime == meta.modified().ok() {
                continue;
            }
            if base_entry.size > MAX_DIFF_BYTES || meta.len() > MAX_DIFF_BYTES {
                changes.push(PlainChange {
                    path: relative.clone(),
                    status: FileChangeStatus::Modified,
                    added_lines: 0,
                    removed_lines: 0,
                    base_entry: Some(base_entry.clone()),
                });
                continue;
            }
            let path = self.root.join(relative);
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                Err(_) => continue,
            };
            if content_hash(&bytes) == base_entry.hash {
                continue;
            }
            let is_binary = is_binary_bytes(&bytes);
            let (added_lines, removed_lines) = if base_entry.is_binary || is_binary {
                (0, 0)
            } else {
                let old_text = base_entry
                    .backup
                    .as_ref()
                    .and_then(|path| fs::read(path).ok())
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .unwrap_or_default();
                let new_text = String::from_utf8_lossy(&bytes);
                diff_counts(&old_text, &new_text)
            };
            changes.push(PlainChange {
                path: relative.clone(),
                status: FileChangeStatus::Modified,
                added_lines,
                removed_lines,
                base_entry: Some(base_entry.clone()),
            });
        }
        for (relative, base_entry) in &base.entries {
            if current.contains_key(relative) {
                continue;
            }
            let removed_lines = if base_entry.is_binary || base_entry.size > MAX_DIFF_BYTES {
                0
            } else {
                base_entry.line_count.unwrap_or(0)
            };
            changes.push(PlainChange {
                path: relative.clone(),
                status: FileChangeStatus::Deleted,
                added_lines: 0,
                removed_lines,
                base_entry: Some(base_entry.clone()),
            });
        }
        changes.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(changes)
    }

    fn added_counts(
        &self,
        relative: &str,
        meta: &fs::Metadata,
    ) -> Result<(u32, u32), TrackerError> {
        if meta.len() > MAX_DIFF_BYTES {
            return Ok((0, 0));
        }
        let bytes = match fs::read(self.root.join(relative)) {
            Ok(bytes) => bytes,
            Err(_) => return Ok((0, 0)),
        };
        if is_binary_bytes(&bytes) {
            return Ok((0, 0));
        }
        let text = String::from_utf8_lossy(&bytes);
        let lines = text.lines().count();
        if lines > MAX_DIFF_LINES {
            return Ok((0, 0));
        }
        Ok((lines as u32, 0))
    }
}

fn walk_plain_files(root: &Path) -> Result<BTreeMap<String, fs::Metadata>, TrackerError> {
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .git_ignore(false)
        .git_global(false)
        .git_exclude(false)
        .parents(false)
        .follow_links(false)
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            if entry.file_type().is_some_and(|kind| kind.is_dir()) {
                let name = entry.file_name().to_string_lossy();
                !is_excluded_component(&name)
            } else {
                true
            }
        });
    let mut files = BTreeMap::new();
    for entry in builder.build() {
        let Ok(entry) = entry else { continue };
        if entry.depth() == 0 || !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(root) else {
            continue;
        };
        let relative = relative.to_string_lossy().replace('\\', "/");
        if is_excluded_path(&relative) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        files.insert(relative, meta);
    }
    Ok(files)
}

fn is_excluded_component(name: &str) -> bool {
    EXCLUDED_DIRS
        .iter()
        .any(|excluded| name.eq_ignore_ascii_case(excluded))
}

fn is_excluded_path(relative: &str) -> bool {
    relative.split('/').any(is_excluded_component)
}

fn normalize_relative(raw: &str) -> String {
    raw.replace('\\', "/").trim_start_matches("./").to_owned()
}

fn content_hash(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn is_binary_bytes(bytes: &[u8]) -> bool {
    if bytes.iter().take(BINARY_SNIFF_BYTES).any(|byte| *byte == 0) {
        return true;
    }
    std::str::from_utf8(bytes).is_err()
}

fn diff_counts(old: &str, new: &str) -> (u32, u32) {
    let diff = TextDiff::from_lines(old, new);
    let mut added = 0_u32;
    let mut removed = 0_u32;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => added += 1,
            ChangeTag::Delete => removed += 1,
            ChangeTag::Equal => {}
        }
    }
    (added, removed)
}

struct DiffViewInput<'a> {
    path: String,
    old_path: Option<String>,
    status: FileChangeStatus,
    added_lines: u32,
    removed_lines: u32,
    old_bytes: Option<&'a [u8]>,
    new_bytes: Option<&'a [u8]>,
    old_size: u64,
    new_size: u64,
}

fn make_diff_view(input: DiffViewInput<'_>) -> FileDiffView {
    let mut binary = false;
    let mut too_large = false;
    let mut hunks = Vec::new();
    let mut notice = None;
    let mut final_added = input.added_lines;
    let mut final_removed = input.removed_lines;

    if input.old_size > MAX_DIFF_BYTES || input.new_size > MAX_DIFF_BYTES {
        too_large = true;
        notice = Some(format!(
            "large file ({} -> {} bytes); diff omitted",
            input.old_size, input.new_size
        ));
    } else {
        let old = input.old_bytes.unwrap_or(&[]);
        let new = input.new_bytes.unwrap_or(&[]);
        if is_binary_bytes(old) || is_binary_bytes(new) {
            binary = true;
            notice = Some(format!(
                "binary file ({} -> {} bytes)",
                input.old_size, input.new_size
            ));
        } else {
            let old_text = String::from_utf8_lossy(old);
            let new_text = String::from_utf8_lossy(new);
            let old_lines = old_text.lines().count();
            let new_lines = new_text.lines().count();
            if old_lines > MAX_DIFF_LINES || new_lines > MAX_DIFF_LINES {
                too_large = true;
                notice = Some(format!(
                    "large file ({old_lines} -> {new_lines} lines); diff omitted"
                ));
            } else {
                let (built_hunks, added, removed) = build_hunks(&old_text, &new_text);
                hunks = built_hunks;
                final_added = added;
                final_removed = removed;
            }
        }
    }

    FileDiffView {
        path: input.path,
        old_path: input.old_path,
        status: input.status,
        added_lines: final_added,
        removed_lines: final_removed,
        binary,
        too_large,
        hunks,
        notice,
    }
}

fn build_hunks(old: &str, new: &str) -> (Vec<DiffHunk>, u32, u32) {
    let diff = TextDiff::from_lines(old, new);
    let mut hunks = Vec::new();
    let mut added = 0_u32;
    let mut removed = 0_u32;
    for hunk in diff.unified_diff().context_radius(3).iter_hunks() {
        let ops = hunk.ops();
        let Some(first) = ops.first() else { continue };
        let Some(last) = ops.last() else { continue };
        let old_range = first.old_range().start..last.old_range().end;
        let new_range = first.new_range().start..last.new_range().end;
        let old_lines = old_range.end.saturating_sub(old_range.start);
        let new_lines = new_range.end.saturating_sub(new_range.start);
        let old_start = if old_lines == 0 {
            old_range.start
        } else {
            old_range.start + 1
        } as u32;
        let new_start = if new_lines == 0 {
            new_range.start
        } else {
            new_range.start + 1
        } as u32;
        let old_lines = old_lines as u32;
        let new_lines = new_lines as u32;
        let header = format!(
            "@@ -{} +{} @@",
            format_range(old_start, old_lines),
            format_range(new_start, new_lines)
        );
        let mut lines = Vec::new();
        for change in hunk.iter_changes() {
            let tag = change.tag();
            let old_line = change.old_index().map(|index| (index + 1) as u32);
            let new_line = change.new_index().map(|index| (index + 1) as u32);
            let raw = change.value();
            let content = raw.strip_suffix('\n').unwrap_or(raw);
            let content = content.strip_suffix('\r').unwrap_or(content);
            let content = content.to_owned();
            let kind = match tag {
                ChangeTag::Equal => DiffLineKind::Context,
                ChangeTag::Delete => {
                    removed += 1;
                    DiffLineKind::Removed
                }
                ChangeTag::Insert => {
                    added += 1;
                    DiffLineKind::Added
                }
            };
            lines.push(DiffLine {
                kind,
                old_line,
                new_line,
                content,
            });
            if change.missing_newline() {
                lines.push(DiffLine {
                    kind: DiffLineKind::NoNewline,
                    old_line: None,
                    new_line: None,
                    content: "\\ No newline at end of file".to_owned(),
                });
            }
        }
        hunks.push(DiffHunk {
            header,
            old_start,
            old_lines,
            new_start,
            new_lines,
            lines,
        });
    }
    (hunks, added, removed)
}

fn format_range(start: u32, lines: u32) -> String {
    if lines == 1 {
        start.to_string()
    } else {
        format!("{start},{lines}")
    }
}
