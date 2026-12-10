use std::collections::BTreeMap;
use std::fs;

use snaprun::capsule::export_capsule;
use snaprun::diff::{compute_diff, ChangeKind};
use snaprun::gc::collect_garbage;
use snaprun::snapshot::{capture_snapshot, restore_snapshot};
use snaprun::sqlite_inspect::inspect_sqlite;
use snaprun::store::Store;

/// Builds a valid minimal 2-page SQLite format-3 database with a `users(name TEXT)` table.
fn build_test_sqlite(rows: &[&str]) -> Vec<u8> {
    const PAGE_SIZE: usize = 4096;
    let mut buf = vec![0u8; PAGE_SIZE * 2];

    // 100-byte SQLite header on page 1
    buf[0..16].copy_from_slice(b"SQLite format 3\0");
    buf[16..18].copy_from_slice(&(PAGE_SIZE as u16).to_be_bytes());
    buf[18] = 1;
    buf[19] = 1;
    buf[21] = 64;
    buf[22] = 32;
    buf[23] = 32;
    buf[24..28].copy_from_slice(&1u32.to_be_bytes());
    buf[28..32].copy_from_slice(&2u32.to_be_bytes());

    // Build sqlite_schema row for table `users` pointing to rootpage 2
    let schema_rec = encode_schema_record("users", 2, "CREATE TABLE users(name TEXT)");

    // Place cell at end of page 1
    let mut cell1 = Vec::new();
    push_varint(&mut cell1, schema_rec.len() as u64);
    push_varint(&mut cell1, 1); // rowid 1
    cell1.extend_from_slice(&schema_rec);
    let cell1_off = PAGE_SIZE - cell1.len();
    buf[cell1_off..PAGE_SIZE].copy_from_slice(&cell1);

    // Page 1 B-tree leaf header at offset 100
    buf[100] = 0x0d;
    buf[103..105].copy_from_slice(&1u16.to_be_bytes());
    buf[105..107].copy_from_slice(&(cell1_off as u16).to_be_bytes());
    buf[108..110].copy_from_slice(&(cell1_off as u16).to_be_bytes());

    // Page 2 B-tree leaf header + row cells
    let page2 = &mut buf[PAGE_SIZE..PAGE_SIZE * 2];
    page2[0] = 0x0d;
    page2[3..5].copy_from_slice(&(rows.len() as u16).to_be_bytes());

    let mut cursor = PAGE_SIZE;
    let mut ptrs = Vec::with_capacity(rows.len());
    for (idx, row_text) in rows.iter().enumerate() {
        let rec = encode_text_record(&[Some(row_text)]);
        let mut cell = Vec::new();
        push_varint(&mut cell, rec.len() as u64);
        push_varint(&mut cell, (idx + 1) as u64);
        cell.extend_from_slice(&rec);
        cursor -= cell.len();
        page2[cursor..cursor + cell.len()].copy_from_slice(&cell);
        ptrs.push(cursor as u16);
    }
    page2[5..7].copy_from_slice(&(cursor as u16).to_be_bytes());
    for (i, ptr) in ptrs.into_iter().enumerate() {
        let pos = 8 + i * 2;
        page2[pos..pos + 2].copy_from_slice(&ptr.to_be_bytes());
    }

    buf
}

fn encode_schema_record(name: &str, rootpage: i64, sql: &str) -> Vec<u8> {
    let type_s = "table".as_bytes();
    let name_s = name.as_bytes();
    let sql_s = sql.as_bytes();
    let mut hdr = Vec::new();
    push_varint(&mut hdr, (type_s.len() * 2 + 13) as u64);
    push_varint(&mut hdr, (name_s.len() * 2 + 13) as u64);
    push_varint(&mut hdr, (name_s.len() * 2 + 13) as u64);
    push_varint(&mut hdr, 1); // 1-byte signed int for rootpage
    push_varint(&mut hdr, (sql_s.len() * 2 + 13) as u64);

    let total_hdr = hdr.len() + 1;
    let mut out = Vec::new();
    push_varint(&mut out, total_hdr as u64);
    out.extend_from_slice(&hdr);
    out.extend_from_slice(type_s);
    out.extend_from_slice(name_s);
    out.extend_from_slice(name_s);
    out.push(rootpage as u8);
    out.extend_from_slice(sql_s);
    out
}

fn encode_text_record(fields: &[Option<&str>]) -> Vec<u8> {
    let mut hdr = Vec::new();
    for f in fields {
        match f {
            None => push_varint(&mut hdr, 0),
            Some(s) => push_varint(&mut hdr, (s.len() * 2 + 13) as u64),
        }
    }
    let total_hdr = hdr.len() + 1;
    let mut out = Vec::new();
    push_varint(&mut out, total_hdr as u64);
    out.extend_from_slice(&hdr);
    for f in fields.iter().flatten() {
        out.extend_from_slice(f.as_bytes());
    }
    out
}

fn push_varint(out: &mut Vec<u8>, v: u64) {
    if v < 0x80 {
        out.push(v as u8);
    } else if v < 0x4000 {
        out.push(((v >> 7) as u8) | 0x80);
        out.push((v & 0x7f) as u8);
    } else {
        panic!("test varint helper expects values < 16384");
    }
}

#[test]
fn sqlite_inspector_reads_tables_and_row_counts() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("app.db");
    fs::write(&db_path, build_test_sqlite(&["alice", "bob"])).unwrap();

    let summary = inspect_sqlite(&db_path).expect("valid sqlite file");
    let users = summary.tables.get("users").expect("users table present");
    assert_eq!(users.row_count, 2);
    assert!(users.sql.as_deref().unwrap().contains("CREATE TABLE users"));
}

#[test]
fn snapshot_diff_and_surgical_undo_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let code_path = root.join("config.txt");
    let db_path = root.join("local.db");
    let doomed_path = root.join("old.txt");

    fs::write(&code_path, "mode=safe\n").unwrap();
    fs::write(&doomed_path, "keep me\n").unwrap();
    fs::write(&db_path, build_test_sqlite(&["alice"])).unwrap();

    let store = Store::open(root).unwrap();
    let pre = capture_snapshot(&store, &[], false).unwrap();

    // Mutate workspace: edit config, delete old.txt, create new.txt, insert DB row
    fs::write(&code_path, "mode=broken\n").unwrap();
    fs::remove_file(&doomed_path).unwrap();
    fs::write(root.join("new.txt"), "temp artifact\n").unwrap();
    fs::write(&db_path, build_test_sqlite(&["alice", "bob", "charlie"])).unwrap();

    let post = capture_snapshot(&store, &[], false).unwrap();
    let diff = compute_diff(&store, &pre, &post, &BTreeMap::new(), &BTreeMap::new());

    assert!(diff
        .file_changes
        .iter()
        .any(|c| c.key == "new.txt" && c.kind == ChangeKind::Created));
    assert!(diff
        .file_changes
        .iter()
        .any(|c| c.key == "old.txt" && c.kind == ChangeKind::Deleted));
    assert!(diff
        .file_changes
        .iter()
        .any(|c| c.key == "config.txt" && c.kind == ChangeKind::Modified));

    let db_diff = diff
        .database_diffs
        .iter()
        .find(|d| d.key == "local.db")
        .expect("sqlite diff recorded");
    assert_eq!(db_diff.table_deltas[0].table, "users");
    assert_eq!(db_diff.table_deltas[0].row_delta, 2);

    // Dry-run undo previews changes without mutating disk
    let dry = restore_snapshot(&store, &pre, &post, false, false, true).unwrap();
    assert_eq!(dry.deleted, 1);
    assert_eq!(dry.restored, 3);
    assert!(root.join("new.txt").exists());
    assert_eq!(fs::read_to_string(&code_path).unwrap(), "mode=broken\n");

    // Surgical rollback: revert ONLY the database, keep file edits
    restore_snapshot(&store, &pre, &post, false, true, false).unwrap();
    let restored_db = inspect_sqlite(&db_path).unwrap();
    assert_eq!(restored_db.tables["users"].row_count, 1);
    assert_eq!(fs::read_to_string(&code_path).unwrap(), "mode=broken\n");
    assert!(root.join("new.txt").exists());

    // Now full rollback from pre -> post restores files too
    restore_snapshot(&store, &pre, &post, false, false, false).unwrap();
    assert_eq!(fs::read_to_string(&code_path).unwrap(), "mode=safe\n");
    assert_eq!(fs::read_to_string(&doomed_path).unwrap(), "keep me\n");
    assert!(!root.join("new.txt").exists());
}

#[test]
fn capsule_export_and_gc_work() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("hello.txt"), "v1\n").unwrap();

    let store = Store::open(root).unwrap();
    let pre = capture_snapshot(&store, &[], false).unwrap();
    fs::write(root.join("hello.txt"), "v2\n").unwrap();
    let post = capture_snapshot(&store, &[], false).unwrap();
    let diff = compute_diff(&store, &pre, &post, &BTreeMap::new(), &BTreeMap::new());

    let rec = snaprun::store::RunRecord {
        id: "20261210-000001-001".to_string(),
        label: Some("unit-test".to_string()),
        command: vec!["echo".into(), "hi".into()],
        root: root.to_path_buf(),
        watch_paths: vec![],
        started_at: chrono::Utc::now(),
        finished_at: chrono::Utc::now(),
        exit_code: 0,
        status: snaprun::store::RunStatus::Active,
        env_keys_before: BTreeMap::new(),
        env_keys_after: BTreeMap::new(),
        pre_snapshot: pre,
        post_snapshot: post,
        diff,
    };
    store.save_run(&rec).unwrap();

    let cap_path = export_capsule(&rec, Some(root.join("repro.snap")), true).unwrap();
    let cap_text = fs::read_to_string(&cap_path).unwrap();
    assert!(cap_text.contains("\"format_version\": 1"));
    assert!(cap_text.contains("hello.txt"));

    let gc = collect_garbage(&store, 0).unwrap();
    assert_eq!(gc.runs_removed, 1);
    assert!(gc.blobs_removed >= 2);
}

#[test]
fn stat_cache_and_ignore_rules_work() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
    fs::write(root.join("node_modules/pkg/index.js"), "ignored").unwrap();
    fs::write(root.join("app.rs"), "fn main() {}\n").unwrap();

    let store = Store::open(root).unwrap();
    let snap1 = capture_snapshot(&store, &[], false).unwrap();
    assert!(snap1.entries.contains_key("app.rs"));
    assert!(!snap1.entries.contains_key("node_modules/pkg/index.js"));
    assert!(root.join(".snaprun/stat_cache.json").exists());

    // Passing include_all captures default-ignored directories too
    let snap_all = capture_snapshot(&store, &[], true).unwrap();
    assert!(snap_all.entries.contains_key("node_modules/pkg/index.js"));
}

#[test]
fn cli_binary_end_to_end_json_and_dry_run() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("data.txt"), "before\n").unwrap();

    let bin = env!("CARGO_BIN_EXE_snaprun");
    let script_cmd = if cfg!(windows) {
        vec!["cmd", "/C", "echo after > data.txt"]
    } else {
        vec!["sh", "-c", "echo after > data.txt"]
    };

    let run_out = std::process::Command::new(bin)
        .arg("--root")
        .arg(root)
        .arg("run")
        .arg("--label")
        .arg("e2e")
        .arg("--")
        .args(&script_cmd)
        .output()
        .unwrap();
    assert!(run_out.status.success());

    let list_out = std::process::Command::new(bin)
        .arg("--root")
        .arg(root)
        .arg("list")
        .arg("--json")
        .output()
        .unwrap();
    assert!(list_out.status.success());
    let list_json = String::from_utf8_lossy(&list_out.stdout);
    assert!(list_json.contains("\"label\": \"e2e\""));

    let diff_out = std::process::Command::new(bin)
        .arg("--root")
        .arg(root)
        .arg("diff")
        .arg("--json")
        .output()
        .unwrap();
    assert!(diff_out.status.success());
    let diff_json = String::from_utf8_lossy(&diff_out.stdout);
    assert!(diff_json.contains("data.txt"));

    let dry_out = std::process::Command::new(bin)
        .arg("--root")
        .arg(root)
        .arg("undo")
        .arg("--dry-run")
        .output()
        .unwrap();
    assert!(dry_out.status.success());
    assert!(fs::read_to_string(root.join("data.txt"))
        .unwrap()
        .contains("after"));

    // Partial undo (--db-only) leaves the run PartiallyReverted, so a follow-up `undo` still finds it
    let partial_out = std::process::Command::new(bin)
        .arg("--root")
        .arg(root)
        .arg("undo")
        .arg("--db-only")
        .output()
        .unwrap();
    assert!(partial_out.status.success());
    assert!(fs::read_to_string(root.join("data.txt"))
        .unwrap()
        .contains("after"));

    let undo_out = std::process::Command::new(bin)
        .arg("--root")
        .arg(root)
        .arg("undo")
        .output()
        .unwrap();
    assert!(undo_out.status.success());
    assert_eq!(
        fs::read_to_string(root.join("data.txt")).unwrap(),
        "before\n"
    );
}

#[test]
fn security_redacts_secrets_and_blocks_traversal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    fs::write(root.join(".env"), "OPENAI_API_KEY=sk-secret999\n").unwrap();
    fs::write(root.join("notes.txt"), "safe line\n").unwrap();

    let store = Store::open(root).unwrap();
    assert!(store.blob_path("../../../etc/passwd").is_err());

    let pre = capture_snapshot(&store, &[], false).unwrap();
    fs::write(root.join(".env"), "OPENAI_API_KEY=sk-newsecret123\n").unwrap();
    fs::write(root.join("notes.txt"), "token=my_secret_value\n").unwrap();
    let post = capture_snapshot(&store, &[], false).unwrap();
    let diff = compute_diff(&store, &pre, &post, &BTreeMap::new(), &BTreeMap::new());

    let rec = snaprun::store::RunRecord {
        id: "20261210-000002-002".to_string(),
        label: Some("sec-test".to_string()),
        command: vec![
            "curl".into(),
            "-H".into(),
            "Authorization: Bearer ghp_abc123456789".into(),
        ],
        root: root.to_path_buf(),
        watch_paths: vec![],
        started_at: chrono::Utc::now(),
        finished_at: chrono::Utc::now(),
        exit_code: 0,
        status: snaprun::store::RunStatus::Active,
        env_keys_before: BTreeMap::new(),
        env_keys_after: BTreeMap::new(),
        pre_snapshot: pre,
        post_snapshot: post,
        diff,
    };

    let cap_path = export_capsule(&rec, Some(root.join("sec.snap")), true).unwrap();
    let cap_text = fs::read_to_string(&cap_path).unwrap();
    assert!(!cap_text.contains("sk-newsecret123"));
    assert!(!cap_text.contains("ghp_abc123456789"));
    assert!(!cap_text.contains("my_secret_value"));
    assert!(cap_text.contains("[redacted: sensitive file]"));
    assert!(cap_text.contains("[REDACTED]"));
}

#[test]
fn sqlite_wal_overlay_and_root_discovery_work() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // 1. Subdirectory root discovery walks up to `.snaprun`
    let _store = Store::open(root).unwrap();
    let nested = root.join("src/api/v1");
    fs::create_dir_all(&nested).unwrap();
    assert_eq!(snaprun::store::resolve_workspace_root(&nested), root);

    // 2. Uncheckpointed WAL frame overrides page 2 of app.db
    let db_path = root.join("wal_app.db");
    let wal_path = root.join("wal_app.db-wal");
    let base_db = build_test_sqlite(&["alice"]);
    let updated_db = build_test_sqlite(&["alice", "bob", "charlie"]);
    fs::write(&db_path, &base_db).unwrap();

    // Construct a minimal valid SQLite WAL header (32B) + 1 committed frame (24B + 4096B) for page 2
    let mut wal = vec![0u8; 32 + 24 + 4096];
    wal[0..4].copy_from_slice(&0x377f_0682u32.to_be_bytes());
    wal[8..12].copy_from_slice(&4096u32.to_be_bytes());
    wal[16..20].copy_from_slice(&0x1122_3344u32.to_be_bytes()); // salt1
    wal[20..24].copy_from_slice(&0x5566_7788u32.to_be_bytes()); // salt2

    // Frame header at offset 32: page_num=2, commit_db_size=2, salt1, salt2
    wal[32..36].copy_from_slice(&2u32.to_be_bytes());
    wal[36..40].copy_from_slice(&2u32.to_be_bytes());
    wal[40..44].copy_from_slice(&0x1122_3344u32.to_be_bytes());
    wal[44..48].copy_from_slice(&0x5566_7788u32.to_be_bytes());
    wal[56..56 + 4096].copy_from_slice(&updated_db[4096..8192]);
    fs::write(&wal_path, &wal).unwrap();

    let summary = inspect_sqlite(&db_path).unwrap();
    assert!(summary.wal_present);
    assert_eq!(summary.tables["users"].row_count, 3);
}
