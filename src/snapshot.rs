use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use walkdir::WalkDir;

use crate::error::Result;
use crate::sqlite_inspect::{inspect_sqlite, is_sqlite_file};
use crate::store::{FileKind, SnapshotEntry, StateSnapshot, Store};

/// Captures a full state snapshot of the workspace and any `--watch` paths.
pub fn capture_snapshot(store: &Store, watch_paths: &[PathBuf]) -> Result<StateSnapshot> {
    let mut entries = BTreeMap::new();
    let custom_ignores = load_snapignore(store.root());

    for entry in WalkDir::new(store.root())
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !should_ignore(store.root(), e.path(), &custom_ignores))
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
        if let Ok(snap_entry) = build_entry(store, key.clone(), &path) {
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
            if let Ok(snap_entry) = build_entry(store, key.clone(), &canonical) {
                entries.insert(key, snap_entry);
            }
            capture_sqlite_sidecars(store, idx, &canonical, &mut entries);
        } else if canonical.is_dir() {
            for entry in WalkDir::new(&canonical).follow_links(false).into_iter().flatten() {
                if !entry.file_type().is_file() {
                    continue;
                }
                let path = entry.path().to_path_buf();
                let Ok(rel) = path.strip_prefix(&canonical) else {
                    continue;
                };
                let key = format!("watch:{idx}/{}", normalize_key(rel));
                if let Ok(snap_entry) = build_entry(store, key.clone(), &path) {
                    entries.insert(key, snap_entry);
                }
            }
        }
    }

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
) -> Result<RestoreReport> {
    let mut restored = 0usize;
    let mut deleted = 0usize;

    let should_touch = |key: &str, entry: &SnapshotEntry| -> bool {
        let is_db_related = entry.kind == FileKind::SqliteDb || is_sqlite_sidecar_key(key, pre, post);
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
            if post_entry.abs_path.exists() {
                fs::remove_file(&post_entry.abs_path)?;
                deleted += 1;
                prune_empty_parents(&post_entry.abs_path, store.root());
            }
        }
    }

    // 2. Restore modified or deleted files from pre-snapshot CAS blobs
    for (key, pre_entry) in &pre.entries {
        if !should_touch(key, pre_entry) {
            continue;
        }
        let unchanged = post
            .entries
            .get(key)
            .is_some_and(|p| p.hash == pre_entry.hash && pre_entry.abs_path.exists());
        if !unchanged {
            store.restore_blob(&pre_entry.hash, &pre_entry.abs_path)?;
            restored += 1;
        }
    }

    Ok(RestoreReport { restored, deleted })
}

pub struct RestoreReport {
    pub restored: usize,
    pub deleted: usize,
}

fn build_entry(store: &Store, key: String, path: &Path) -> Result<SnapshotEntry> {
    let (hash, size) = store.store_file(path)?;
    let is_sqlite = is_sqlite_file(path);
    let (kind, sqlite) = if is_sqlite {
        (FileKind::SqliteDb, inspect_sqlite(path))
    } else {
        (FileKind::Regular, None)
    };
    Ok(SnapshotEntry {
        key,
        abs_path: path.to_path_buf(),
        hash,
        size,
        kind,
        sqlite,
    })
}

fn capture_sqlite_sidecars(
    store: &Store,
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
            if let Ok(entry) = build_entry(store, key.clone(), &sidecar) {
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

fn load_snapignore(root: &Path) -> Vec<String> {
    let path = root.join(".snapignore");
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.trim_end_matches('/').replace('\\', "/"))
        .collect()
}

fn should_ignore(root: &Path, path: &Path, custom_ignores: &[String]) -> bool {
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
    custom_ignores.iter().any(|pat| {
        rel_str == *pat
            || rel_str.starts_with(&format!("{pat}/"))
            || path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n == pat)
    })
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
