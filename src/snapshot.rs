use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use chrono::Utc;
use walkdir::WalkDir;

use crate::error::{Result, SnapError};
use crate::sqlite_inspect::{inspect_sqlite, is_sqlite_file};
use crate::store::{FileKind, SnapshotEntry, StatCache, StatCacheEntry, StateSnapshot, Store};

const DEFAULT_ARTIFACT_IGNORES: &[&str] = &[
    "target",
    "node_modules",
    ".venv",
    "__pycache__",
    ".pytest_cache",
    ".next",
    "dist",
];

/// Captures a full state snapshot of the workspace and any `--watch` paths.
pub fn capture_snapshot(
    store: &Store,
    watch_paths: &[PathBuf],
    include_all: bool,
) -> Result<StateSnapshot> {
    let mut entries = BTreeMap::new();
    let ignore_rules = IgnoreRules::load(store.root(), include_all);
    let mut stat_cache = store.load_stat_cache();

    for entry in WalkDir::new(store.root())
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !ignore_rules.is_ignored(store.root(), e.path()))
    {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path().to_path_buf();
        let Ok(rel) = path.strip_prefix(store.root()) else {
            continue;
        };
        let key = normalize_key(rel);
        if let Ok(snap_entry) = build_entry(store, &mut stat_cache, key.clone(), &path) {
            entries.insert(key, snap_entry);
        }
    }

    for (idx, watch) in watch_paths.iter().enumerate() {
        if !watch.exists() {
            continue;
        }
        let canonical = fs::canonicalize(watch).unwrap_or_else(|_| watch.clone());
        if canonical.is_file() {
            let name = canonical
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file");
            let key = format!("watch:{idx}/{name}");
            if let Ok(snap_entry) = build_entry(store, &mut stat_cache, key.clone(), &canonical) {
                entries.insert(key, snap_entry);
            }
            capture_sqlite_sidecars(store, &mut stat_cache, idx, &canonical, &mut entries);
        } else if canonical.is_dir() {
            for entry in WalkDir::new(&canonical)
                .follow_links(false)
                .into_iter()
                .flatten()
            {
                if !entry.file_type().is_file() {
                    continue;
                }
                let path = entry.path().to_path_buf();
                let Ok(rel) = path.strip_prefix(&canonical) else {
                    continue;
                };
                let key = format!("watch:{idx}/{}", normalize_key(rel));
                if let Ok(snap_entry) = build_entry(store, &mut stat_cache, key.clone(), &path) {
                    entries.insert(key, snap_entry);
                }
            }
        }
    }

    let _ = store.save_stat_cache(&stat_cache);

    Ok(StateSnapshot {
        created_at: Utc::now(),
        entries,
    })
}

/// Restores workspace & watched state back to `pre`, removing newly created files in `post`.
pub fn restore_snapshot(
    store: &Store,
    pre: &StateSnapshot,
    post: &StateSnapshot,
    files_only: bool,
    db_only: bool,
    dry_run: bool,
) -> Result<RestoreReport> {
    let mut restored_keys = Vec::new();
    let mut deleted_keys = Vec::new();

    let should_touch = |key: &str, entry: &SnapshotEntry| -> bool {
        let is_db_related =
            entry.kind == FileKind::SqliteDb || is_sqlite_sidecar_key(key, pre, post);
        if files_only {
            !is_db_related
        } else if db_only {
            is_db_related
        } else {
            true
        }
    };

    // 1. Delete files created during the run
    for (key, post_entry) in &post.entries {
        if !pre.entries.contains_key(key) && should_touch(key, post_entry) {
            let target = resolve_safe_target(store.root(), key, &post_entry.abs_path)?;
            if let Ok(meta) = fs::symlink_metadata(&target) {
                if meta.file_type().is_symlink() {
                    return Err(SnapError::InvalidInput(format!(
                        "refusing to delete symlink at {}",
                        target.display()
                    )));
                }
                if !dry_run {
                    fs::remove_file(&target)?;
                    prune_empty_parents(&target, store.root());
                }
                deleted_keys.push(key.clone());
            }
        }
    }

    // 2. Restore modified or deleted files from pre-snapshot CAS blobs
    for (key, pre_entry) in &pre.entries {
        if !should_touch(key, pre_entry) {
            continue;
        }
        let target = resolve_safe_target(store.root(), key, &pre_entry.abs_path)?;
        let unchanged = post
            .entries
            .get(key)
            .is_some_and(|p| p.hash == pre_entry.hash && target.exists());
        if !unchanged {
            if !dry_run {
                store.restore_blob(&pre_entry.hash, &target, pre_entry.unix_mode)?;
            }
            restored_keys.push(key.clone());
        }
    }

    Ok(RestoreReport {
        restored: restored_keys.len(),
        deleted: deleted_keys.len(),
        restored_keys,
        deleted_keys,
    })
}

pub struct RestoreReport {
    pub restored: usize,
    pub deleted: usize,
    pub restored_keys: Vec<String>,
    pub deleted_keys: Vec<String>,
}

fn build_entry(
    store: &Store,
    stat_cache: &mut StatCache,
    key: String,
    path: &Path,
) -> Result<SnapshotEntry> {
    let meta = fs::metadata(path)?;
    let size = meta.len();
    #[cfg(unix)]
    let unix_mode = {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode())
    };
    #[cfg(not(unix))]
    let unix_mode: Option<u32> = None;
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    if let Some(cached) = stat_cache.get(&key) {
        if cached.size == size
            && cached.mtime_nanos == mtime_nanos
            && mtime_nanos > 0
            && store.blob_exists(&cached.hash)
        {
            return Ok(SnapshotEntry {
                key,
                abs_path: path.to_path_buf(),
                hash: cached.hash.clone(),
                size,
                unix_mode,
                kind: cached.kind.clone(),
                sqlite: cached.sqlite.clone(),
            });
        }
    }

    let (hash, actual_size) = store.store_file(path)?;
    let is_sqlite = is_sqlite_file(path);
    let (kind, sqlite) = if is_sqlite {
        (FileKind::SqliteDb, inspect_sqlite(path))
    } else {
        (FileKind::Regular, None)
    };

    stat_cache.insert(
        key.clone(),
        StatCacheEntry {
            size: actual_size,
            mtime_nanos,
            hash: hash.clone(),
            kind: kind.clone(),
            sqlite: sqlite.clone(),
        },
    );

    Ok(SnapshotEntry {
        key,
        abs_path: path.to_path_buf(),
        hash,
        size: actual_size,
        unix_mode,
        kind,
        sqlite,
    })
}

fn capture_sqlite_sidecars(
    store: &Store,
    stat_cache: &mut StatCache,
    watch_idx: usize,
    base: &Path,
    entries: &mut BTreeMap<String, SnapshotEntry>,
) {
    let Some(name) = base.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    for suffix in ["-wal", "-shm", "-journal"] {
        let sidecar = base.with_file_name(format!("{name}{suffix}"));
        if sidecar.is_file() {
            let key = format!("watch:{watch_idx}/{name}{suffix}");
            if let Ok(entry) = build_entry(store, stat_cache, key.clone(), &sidecar) {
                entries.insert(key, entry);
            }
        }
    }
}

fn is_sqlite_sidecar_key(key: &str, pre: &StateSnapshot, post: &StateSnapshot) -> bool {
    for suffix in ["-wal", "-shm", "-journal"] {
        if let Some(base) = key.strip_suffix(suffix) {
            if pre
                .entries
                .get(base)
                .is_some_and(|e| e.kind == FileKind::SqliteDb)
                || post
                    .entries
                    .get(base)
                    .is_some_and(|e| e.kind == FileKind::SqliteDb)
            {
                return true;
            }
        }
    }
    false
}

struct IgnoreRules {
    include_all: bool,
    ignores: Vec<String>,
    unignores: Vec<String>,
}

impl IgnoreRules {
    fn load(root: &Path, include_all: bool) -> Self {
        let mut ignores = Vec::new();
        let mut unignores = Vec::new();

        if let Ok(text) = fs::read_to_string(root.join(".snapignore")) {
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                if let Some(rest) = trimmed.strip_prefix('!') {
                    unignores.push(rest.trim_end_matches('/').replace('\\', "/"));
                } else {
                    ignores.push(trimmed.trim_end_matches('/').replace('\\', "/"));
                }
            }
        }

        Self {
            include_all,
            ignores,
            unignores,
        }
    }

    fn is_ignored(&self, root: &Path, path: &Path) -> bool {
        let Ok(rel) = path.strip_prefix(root) else {
            return false;
        };
        if rel.as_os_str().is_empty() {
            return false;
        }
        let rel_str = normalize_key(rel);
        if rel_str == ".snaprun"
            || rel_str.starts_with(".snaprun/")
            || rel_str == ".git"
            || rel_str.starts_with(".git/")
        {
            return true;
        }

        if matches_any(&rel_str, path, &self.unignores) {
            return false;
        }

        if !self.include_all
            && DEFAULT_ARTIFACT_IGNORES
                .iter()
                .any(|pat| matches_pattern(&rel_str, path, pat))
        {
            return true;
        }

        matches_any(&rel_str, path, &self.ignores)
    }
}

fn matches_any(rel_str: &str, path: &Path, patterns: &[String]) -> bool {
    patterns
        .iter()
        .any(|pat| matches_pattern(rel_str, path, pat))
}

fn matches_pattern(rel_str: &str, path: &Path, pat: &str) -> bool {
    rel_str == pat
        || rel_str.starts_with(&format!("{pat}/"))
        || path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == pat)
}

fn resolve_safe_target(root: &Path, key: &str, recorded_abs: &Path) -> Result<PathBuf> {
    if key.starts_with("watch:") {
        return Ok(recorded_abs.to_path_buf());
    }
    let rel = Path::new(key);
    if rel.is_absolute()
        || rel.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(SnapError::InvalidInput(format!(
            "unsafe workspace path key `{key}`"
        )));
    }
    Ok(root.join(rel))
}

fn normalize_key(rel: &Path) -> String {
    rel.to_string_lossy().replace('\\', "/")
}

fn prune_empty_parents(path: &Path, stop_at: &Path) {
    let mut cur = path.parent();
    while let Some(dir) = cur {
        if dir == stop_at {
            break;
        }
        let is_empty = fs::read_dir(dir)
            .ok()
            .is_some_and(|mut it| it.next().is_none());
        if is_empty {
            let _ = fs::remove_dir(dir);
            cur = dir.parent();
        } else {
            break;
        }
    }
}
