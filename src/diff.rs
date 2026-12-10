use std::collections::{BTreeMap, BTreeSet};

use colored::Colorize;
use serde::{Deserialize, Serialize};
use similar::{ChangeTag, TextDiff};

use crate::store::{FileKind, SnapshotEntry, StateSnapshot, Store};

const MAX_TEXT_DIFF_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum ChangeKind {
    Created,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileChange {
    pub key: String,
    pub kind: ChangeKind,
    pub before_size: Option<u64>,
    pub after_size: Option<u64>,
    pub lines_added: usize,
    pub lines_removed: usize,
    pub patch: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableDelta {
    pub table: String,
    pub status: String,
    pub rows_before: Option<u64>,
    pub rows_after: Option<u64>,
    pub row_delta: i64,
    pub schema_changed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatabaseDiff {
    pub key: String,
    pub status: ChangeKind,
    #[serde(default)]
    pub wal_present: bool,
    pub table_deltas: Vec<TableDelta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvDelta {
    pub added_keys: Vec<String>,
    pub removed_keys: Vec<String>,
    pub changed_keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SemanticDiff {
    pub file_changes: Vec<FileChange>,
    pub database_diffs: Vec<DatabaseDiff>,
    pub env_delta: EnvDelta,
}

impl SemanticDiff {
    pub fn is_empty(&self) -> bool {
        self.file_changes.is_empty()
            && self.database_diffs.is_empty()
            && self.env_delta.added_keys.is_empty()
            && self.env_delta.removed_keys.is_empty()
            && self.env_delta.changed_keys.is_empty()
    }
}

pub fn compute_diff(
    store: &Store,
    pre: &StateSnapshot,
    post: &StateSnapshot,
    env_before: &BTreeMap<String, String>,
    env_after: &BTreeMap<String, String>,
) -> SemanticDiff {
    let all_keys: BTreeSet<&String> = pre.entries.keys().chain(post.entries.keys()).collect();
    let mut file_changes = Vec::new();
    let mut database_diffs = Vec::new();

    for key in all_keys {
        match (pre.entries.get(key), post.entries.get(key)) {
            (None, Some(after)) => {
                if after.kind == FileKind::SqliteDb {
                    database_diffs.push(diff_database(key, ChangeKind::Created, None, Some(after)));
                }
                let (lines_added, patch) = text_preview_created(store, after);
                file_changes.push(FileChange {
                    key: key.clone(),
                    kind: ChangeKind::Created,
                    before_size: None,
                    after_size: Some(after.size),
                    lines_added,
                    lines_removed: 0,
                    patch,
                });
            }
            (Some(before), None) => {
                if before.kind == FileKind::SqliteDb {
                    database_diffs.push(diff_database(
                        key,
                        ChangeKind::Deleted,
                        Some(before),
                        None,
                    ));
                }
                file_changes.push(FileChange {
                    key: key.clone(),
                    kind: ChangeKind::Deleted,
                    before_size: Some(before.size),
                    after_size: None,
                    lines_added: 0,
                    lines_removed: 0,
                    patch: None,
                });
            }
            (Some(before), Some(after)) if before.hash != after.hash => {
                if before.kind == FileKind::SqliteDb || after.kind == FileKind::SqliteDb {
                    database_diffs.push(diff_database(
                        key,
                        ChangeKind::Modified,
                        Some(before),
                        Some(after),
                    ));
                }
                let (lines_added, lines_removed, patch) = compute_text_patch(store, before, after);
                file_changes.push(FileChange {
                    key: key.clone(),
                    kind: ChangeKind::Modified,
                    before_size: Some(before.size),
                    after_size: Some(after.size),
                    lines_added,
                    lines_removed,
                    patch,
                });
            }
            _ => {}
        }
    }

    let env_delta = diff_env(env_before, env_after);

    SemanticDiff {
        file_changes,
        database_diffs,
        env_delta,
    }
}

fn diff_database(
    key: &str,
    status: ChangeKind,
    before: Option<&SnapshotEntry>,
    after: Option<&SnapshotEntry>,
) -> DatabaseDiff {
    let before_tables = before.and_then(|e| e.sqlite.as_ref()).map(|s| &s.tables);
    let after_tables = after.and_then(|e| e.sqlite.as_ref()).map(|s| &s.tables);

    let mut table_names = BTreeSet::new();
    if let Some(bt) = before_tables {
        table_names.extend(bt.keys().cloned());
    }
    if let Some(at) = after_tables {
        table_names.extend(at.keys().cloned());
    }

    let mut table_deltas = Vec::new();
    for tname in table_names {
        let bt = before_tables.and_then(|m| m.get(&tname));
        let at = after_tables.and_then(|m| m.get(&tname));
        match (bt, at) {
            (None, Some(a)) => table_deltas.push(TableDelta {
                table: tname,
                status: "created".to_string(),
                rows_before: None,
                rows_after: Some(a.row_count),
                row_delta: a.row_count as i64,
                schema_changed: true,
            }),
            (Some(b), None) => table_deltas.push(TableDelta {
                table: tname,
                status: "dropped".to_string(),
                rows_before: Some(b.row_count),
                rows_after: None,
                row_delta: -(b.row_count as i64),
                schema_changed: true,
            }),
            (Some(b), Some(a)) => {
                let schema_changed = b.sql != a.sql;
                let data_changed = b.content_hash != a.content_hash || b.row_count != a.row_count;
                if schema_changed || data_changed {
                    table_deltas.push(TableDelta {
                        table: tname,
                        status: "modified".to_string(),
                        rows_before: Some(b.row_count),
                        rows_after: Some(a.row_count),
                        row_delta: a.row_count as i64 - b.row_count as i64,
                        schema_changed,
                    });
                }
            }
            (None, None) => {}
        }
    }

    let wal_present = after
        .and_then(|e| e.sqlite.as_ref())
        .is_some_and(|s| s.wal_present)
        || before
            .and_then(|e| e.sqlite.as_ref())
            .is_some_and(|s| s.wal_present);

    DatabaseDiff {
        key: key.to_string(),
        status,
        wal_present,
        table_deltas,
    }
}

fn text_preview_created(store: &Store, entry: &SnapshotEntry) -> (usize, Option<String>) {
    if entry.kind == FileKind::SqliteDb || entry.size as usize > MAX_TEXT_DIFF_BYTES {
        return (0, None);
    }
    let Ok(bytes) = store.read_blob_bytes(&entry.hash, MAX_TEXT_DIFF_BYTES) else {
        return (0, None);
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return (0, None);
    };
    let lines = text.lines().count();
    let patch: String = text.lines().take(50).map(|l| format!("+{l}\n")).collect();
    (lines, if patch.is_empty() { None } else { Some(patch) })
}

fn compute_text_patch(
    store: &Store,
    before: &SnapshotEntry,
    after: &SnapshotEntry,
) -> (usize, usize, Option<String>) {
    if before.kind == FileKind::SqliteDb
        || after.kind == FileKind::SqliteDb
        || before.size as usize > MAX_TEXT_DIFF_BYTES
        || after.size as usize > MAX_TEXT_DIFF_BYTES
    {
        return (0, 0, None);
    }
    let (Ok(b_bytes), Ok(a_bytes)) = (
        store.read_blob_bytes(&before.hash, MAX_TEXT_DIFF_BYTES),
        store.read_blob_bytes(&after.hash, MAX_TEXT_DIFF_BYTES),
    ) else {
        return (0, 0, None);
    };
    let (Ok(b_text), Ok(a_text)) = (std::str::from_utf8(&b_bytes), std::str::from_utf8(&a_bytes))
    else {
        return (0, 0, None);
    };

    let diff = TextDiff::from_lines(b_text, a_text);
    let mut added = 0usize;
    let mut removed = 0usize;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => added += 1,
            ChangeTag::Delete => removed += 1,
            ChangeTag::Equal => {}
        }
    }
    let unified = diff
        .unified_diff()
        .context_radius(2)
        .header(&format!("a/{}", before.key), &format!("b/{}", after.key))
        .to_string();

    (
        added,
        removed,
        if unified.is_empty() {
            None
        } else {
            Some(unified)
        },
    )
}

fn diff_env(before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) -> EnvDelta {
    let mut added_keys = Vec::new();
    let mut removed_keys = Vec::new();
    let mut changed_keys = Vec::new();

    for (k, v) in after {
        match before.get(k) {
            None => added_keys.push(k.clone()),
            Some(prev) if prev != v => changed_keys.push(k.clone()),
            _ => {}
        }
    }
    for k in before.keys() {
        if !after.contains_key(k) {
            removed_keys.push(k.clone());
        }
    }

    EnvDelta {
        added_keys,
        removed_keys,
        changed_keys,
    }
}

pub fn print_diff_summary(diff: &SemanticDiff, show_patch: bool) {
    if diff.is_empty() {
        println!(
            "{}",
            "  No workspace or database changes detected.".dimmed()
        );
        return;
    }

    let created = diff
        .file_changes
        .iter()
        .filter(|c| c.kind == ChangeKind::Created)
        .count();
    let modified = diff
        .file_changes
        .iter()
        .filter(|c| c.kind == ChangeKind::Modified)
        .count();
    let deleted = diff
        .file_changes
        .iter()
        .filter(|c| c.kind == ChangeKind::Deleted)
        .count();

    println!(
        "  {} {} created, {} modified, {} deleted",
        "Files:".bold(),
        created.to_string().green(),
        modified.to_string().yellow(),
        deleted.to_string().red()
    );

    for change in &diff.file_changes {
        let tag = match change.kind {
            ChangeKind::Created => "+".green().bold(),
            ChangeKind::Modified => "~".yellow().bold(),
            ChangeKind::Deleted => "-".red().bold(),
        };
        let stats = if change.lines_added > 0 || change.lines_removed > 0 {
            format!(" (+{} -{})", change.lines_added, change.lines_removed)
        } else {
            String::new()
        };
        println!("    {tag} {}{}", change.key, stats.dimmed());
        if show_patch {
            if let Some(patch) = &change.patch {
                for line in patch.lines() {
                    if line.starts_with('+') && !line.starts_with("+++") {
                        println!("      {}", line.green());
                    } else if line.starts_with('-') && !line.starts_with("---") {
                        println!("      {}", line.red());
                    } else {
                        println!("      {}", line.dimmed());
                    }
                }
            }
        }
    }

    if !diff.database_diffs.is_empty() {
        println!("  {}", "Databases (SQLite):".bold());
        for db in &diff.database_diffs {
            let wal_note = if db.wal_present {
                " [WAL active: uncheckpointed writes may live in -wal]"
                    .yellow()
                    .to_string()
            } else {
                String::new()
            };
            println!("    {} {}{}", "DB".cyan().bold(), db.key, wal_note);
            if db.table_deltas.is_empty() {
                println!(
                    "      {}",
                    "(metadata/header changed; table rows unchanged)".dimmed()
                );
            }
            for td in &db.table_deltas {
                let schema_note = if td.schema_changed { " [schema]" } else { "" };
                println!(
                    "      - table `{}` {}: {:?} -> {:?} (delta {:+}){}",
                    td.table.bold(),
                    td.status,
                    td.rows_before.unwrap_or(0),
                    td.rows_after.unwrap_or(0),
                    td.row_delta,
                    schema_note.yellow()
                );
            }
        }
    }

    let env = &diff.env_delta;
    if !env.added_keys.is_empty() || !env.changed_keys.is_empty() || !env.removed_keys.is_empty() {
        println!("  {}", "Environment (keys only):".bold());
        for k in &env.added_keys {
            println!("    {} {k}", "+".green().bold());
        }
        for k in &env.changed_keys {
            println!("    {} {k}", "~".yellow().bold());
        }
        for k in &env.removed_keys {
            println!("    {} {k}", "-".red().bold());
        }
    }
}
