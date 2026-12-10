use std::collections::HashSet;
use std::fs;

use walkdir::WalkDir;

use crate::error::Result;
use crate::store::Store;

pub struct GcReport {
    pub runs_removed: usize,
    pub blobs_removed: usize,
    pub bytes_freed: u64,
}

pub fn collect_garbage(store: &Store, keep: usize) -> Result<GcReport> {
    let runs = store.list_runs()?;
    let mut runs_removed = 0usize;

    let (retained, expired) = if runs.len() > keep {
        runs.split_at(keep)
    } else {
        (&runs[..], &[][..])
    };

    for old in expired {
        store.delete_run_file(&old.id)?;
        runs_removed += 1;
    }

    let mut live_hashes = HashSet::new();
    for rec in retained {
        for entry in rec.pre_snapshot.entries.values() {
            live_hashes.insert(entry.hash.clone());
        }
        for entry in rec.post_snapshot.entries.values() {
            live_hashes.insert(entry.hash.clone());
        }
    }

    let mut blobs_removed = 0usize;
    let mut bytes_freed = 0u64;

    for entry in WalkDir::new(store.cas_dir()).into_iter().flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str() else {
            continue;
        };
        if !live_hashes.contains(name) {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            if fs::remove_file(entry.path()).is_ok() {
                blobs_removed += 1;
                bytes_freed += size;
            }
        }
    }

    Ok(GcReport {
        runs_removed,
        blobs_removed,
        bytes_freed,
    })
}
