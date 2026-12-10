use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::cow::clone_or_copy;
use crate::diff::SemanticDiff;
use crate::error::{Result, SnapError};
use crate::sqlite_inspect::SqliteSummary;

const SNAPRUN_DIR: &str = ".snaprun";
const CAS_DIR: &str = "cas";
const RUNS_DIR: &str = "runs";
const STAT_CACHE_FILE: &str = "stat_cache.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatCacheEntry {
    pub size: u64,
    pub mtime_nanos: u128,
    pub hash: String,
    pub kind: FileKind,
    pub sqlite: Option<SqliteSummary>,
}

pub type StatCache = BTreeMap<String, StatCacheEntry>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum FileKind {
    Regular,
    SqliteDb,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotEntry {
    /// Logical key: relative path for workspace files, or "watch:<index>/<rel>" for watched paths
    pub key: String,
    /// Original absolute path on disk for restore
    pub abs_path: PathBuf,
    /// SHA-256 hex digest in CAS
    pub hash: String,
    pub size: u64,
    #[serde(default)]
    pub unix_mode: Option<u32>,
    pub kind: FileKind,
    pub sqlite: Option<SqliteSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateSnapshot {
    pub created_at: DateTime<Utc>,
    pub entries: BTreeMap<String, SnapshotEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum RunStatus {
    Active,
    Reverted,
    PartiallyReverted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,
    pub label: Option<String>,
    pub command: Vec<String>,
    pub root: PathBuf,
    pub watch_paths: Vec<PathBuf>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub exit_code: i32,
    pub status: RunStatus,
    pub env_keys_before: BTreeMap<String, String>,
    pub env_keys_after: BTreeMap<String, String>,
    pub pre_snapshot: StateSnapshot,
    pub post_snapshot: StateSnapshot,
    pub diff: SemanticDiff,
}

/// Manages `.snaprun/` storage layout, CAS blobs, and run records.
pub struct Store {
    root: PathBuf,
    snap_dir: PathBuf,
}

impl Store {
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = fs::canonicalize(root.as_ref())?;
        let snap_dir = root.join(SNAPRUN_DIR);
        fs::create_dir_all(snap_dir.join(CAS_DIR))?;
        fs::create_dir_all(snap_dir.join(RUNS_DIR))?;
        Ok(Self { root, snap_dir })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn cas_dir(&self) -> PathBuf {
        self.snap_dir.join(CAS_DIR)
    }

    pub fn runs_dir(&self) -> PathBuf {
        self.snap_dir.join(RUNS_DIR)
    }

    pub fn blob_path(&self, hash: &str) -> Result<PathBuf> {
        if hash.len() != 64 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(SnapError::CorruptData(format!("invalid CAS hash: {hash}")));
        }
        Ok(self.cas_dir().join(&hash[..2]).join(hash))
    }

    pub fn blob_exists(&self, hash: &str) -> bool {
        self.blob_path(hash).is_ok_and(|p| p.is_file())
    }

    pub fn load_stat_cache(&self) -> StatCache {
        let path = self.snap_dir.join(STAT_CACHE_FILE);
        fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<StatCache>(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save_stat_cache(&self, cache: &StatCache) -> Result<()> {
        let path = self.snap_dir.join(STAT_CACHE_FILE);
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec(cache)?)?;
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// Streams a file into the content-addressed store, returning `(sha256_hex, byte_len)`.
    pub fn store_file(&self, src: &Path) -> Result<(String, u64)> {
        let mut file = File::open(src)?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut total = 0u64;

        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            total += n as u64;
        }

        let hash = hex_encode(&hasher.finalize());
        let dest = self.blob_path(&hash)?;
        if !dest.exists() {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            let tmp = dest.with_extension("tmp");
            clone_or_copy(src, &tmp)?;
            if let Err(err) = fs::rename(&tmp, &dest) {
                let _ = fs::remove_file(&tmp);
                if !dest.exists() {
                    return Err(err.into());
                }
            }
        }
        Ok((hash, total))
    }

    /// Reads raw bytes of a stored blob (used for bounded text diffs).
    pub fn read_blob_bytes(&self, hash: &str, max_bytes: usize) -> Result<Vec<u8>> {
        let path = self.blob_path(hash)?;
        let file = File::open(path)?;
        let mut limited = file.take(max_bytes as u64);
        let mut out = Vec::new();
        limited.read_to_end(&mut out)?;
        Ok(out)
    }

    /// Restores a CAS blob safely to `dest` via atomic temp write + rename, preserving Unix mode bits.
    pub fn restore_blob(&self, hash: &str, dest: &Path, unix_mode: Option<u32>) -> Result<()> {
        let src = self.blob_path(hash)?;
        if !src.exists() {
            return Err(SnapError::NotFound(format!("missing CAS blob {hash}")));
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_name = format!(
            ".snaprun_restore_{}_{}",
            std::process::id(),
            dest.file_name().and_then(|n| n.to_str()).unwrap_or("file")
        );
        let tmp = dest.with_file_name(tmp_name);
        clone_or_copy(&src, &tmp)?;
        #[cfg(unix)]
        if let Some(mode) = unix_mode {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
        }
        #[cfg(not(unix))]
        let _ = unix_mode;
        if let Ok(meta) = fs::symlink_metadata(dest) {
            if meta.file_type().is_symlink() {
                let _ = fs::remove_file(&tmp);
                return Err(SnapError::InvalidInput(format!(
                    "refusing to overwrite symlink at {}",
                    dest.display()
                )));
            }
            #[cfg(windows)]
            #[allow(clippy::permissions_set_readonly_false)]
            {
                let mut perms = meta.permissions();
                if perms.readonly() {
                    perms.set_readonly(false);
                    let _ = fs::set_permissions(dest, perms);
                }
            }
            let _ = fs::remove_file(dest);
        }
        fs::rename(&tmp, dest)?;
        Ok(())
    }

    pub fn save_run(&self, record: &RunRecord) -> Result<()> {
        let path = self.runs_dir().join(format!("{}.json", record.id));
        let tmp = path.with_extension("json.tmp");
        let data = serde_json::to_vec_pretty(record)?;
        fs::write(&tmp, data)?;
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn load_run(&self, id: &str) -> Result<RunRecord> {
        let path = self.runs_dir().join(format!("{id}.json"));
        if !path.exists() {
            return Err(SnapError::NotFound(format!("run '{id}' does not exist")));
        }
        let bytes = fs::read(path)?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub fn list_runs(&self) -> Result<Vec<RunRecord>> {
        let mut runs = Vec::new();
        for entry in fs::read_dir(self.runs_dir())? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                let bytes = fs::read(&path)?;
                if let Ok(rec) = serde_json::from_slice::<RunRecord>(&bytes) {
                    runs.push(rec);
                }
            }
        }
        runs.sort_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        Ok(runs)
    }

    pub fn latest_run(&self, revertible_only: bool) -> Result<RunRecord> {
        let runs = self.list_runs()?;
        runs.into_iter()
            .find(|r| !revertible_only || r.status != RunStatus::Reverted)
            .ok_or_else(|| SnapError::NotFound("no matching recorded runs found".to_string()))
    }

    pub fn delete_run_file(&self, id: &str) -> Result<()> {
        let path = self.runs_dir().join(format!("{id}.json"));
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn resolve_workspace_root(start: &Path) -> PathBuf {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        if dir.join(SNAPRUN_DIR).is_dir() || dir.join(".git").exists() {
            return dir.to_path_buf();
        }
        cur = dir.parent();
    }
    start.to_path_buf()
}

pub fn generate_run_id() -> String {
    let now = Utc::now();
    let ts = now.format("%Y%m%d-%H%M%S");
    let nanos = now.timestamp_subsec_millis();
    format!("{ts}-{nanos:03}")
}
