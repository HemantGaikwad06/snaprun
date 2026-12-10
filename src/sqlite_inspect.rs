use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::store::hex_encode;

const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TableSummary {
    pub name: String,
    pub rootpage: u32,
    pub row_count: u64,
    pub content_hash: String,
    pub sql: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SqliteSummary {
    pub page_size: u32,
    pub page_count: u32,
    pub change_counter: u32,
    pub schema_cookie: u32,
    pub wal_present: bool,
    pub tables: BTreeMap<String, TableSummary>,
}

#[derive(Debug, Clone)]
enum FieldValue {
    Null,
    Int(i64),
    Text(String),
    Other,
}

pub fn is_sqlite_file(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 16];
    matches!(f.read_exact(&mut magic), Ok(())) && &magic == SQLITE_MAGIC
}

/// Inspects a SQLite format-3 database file directly in pure Rust (no C bindings).
pub fn inspect_sqlite(path: &Path) -> Option<SqliteSummary> {
    let mut file = File::open(path).ok()?;
    let mut header = [0u8; 100];
    file.read_exact(&mut header).ok()?;
    if &header[0..16] != SQLITE_MAGIC {
        return None;
    }

    let raw_page_size = u16::from_be_bytes([header[16], header[17]]) as u32;
    let page_size = if raw_page_size == 1 {
        65_536
    } else {
        raw_page_size
    };
    if !(512..=65_536).contains(&page_size) || !page_size.is_power_of_two() {
        return None;
    }

    let change_counter = u32::from_be_bytes([header[24], header[25], header[26], header[27]]);
    let page_count = u32::from_be_bytes([header[28], header[29], header[30], header[31]]);
    let schema_cookie = u32::from_be_bytes([header[40], header[41], header[42], header[43]]);

    let wal_path = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| path.with_file_name(format!("{n}-wal")));
    let wal_present = wal_path
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .is_some_and(|m| m.len() > 0);
    let wal_pages = wal_path
        .as_deref()
        .map(|p| read_wal_committed_pages(p, page_size))
        .unwrap_or_default();

    let schema_rows = collect_table_records(&mut file, &wal_pages, page_size, 1);
    let mut tables = BTreeMap::new();

    for payload in schema_rows {
        let fields = decode_record(&payload);
        if fields.len() < 5 {
            continue;
        }
        let kind = match &fields[0] {
            FieldValue::Text(s) => s.as_str(),
            _ => continue,
        };
        if kind != "table" {
            continue;
        }
        let name = match &fields[1] {
            FieldValue::Text(s) => s.clone(),
            _ => continue,
        };
        if name.starts_with("sqlite_") {
            continue;
        }
        let rootpage = match fields[3] {
            FieldValue::Int(v) if v > 0 => v as u32,
            _ => continue,
        };
        let sql = match &fields[4] {
            FieldValue::Text(s) => Some(s.clone()),
            _ => None,
        };

        let records = collect_table_records(&mut file, &wal_pages, page_size, rootpage);
        let mut hasher = Sha256::new();
        for rec in &records {
            hasher.update((rec.len() as u64).to_le_bytes());
            hasher.update(rec);
        }
        let content_hash = hex_encode(&hasher.finalize());

        tables.insert(
            name.clone(),
            TableSummary {
                name,
                rootpage,
                row_count: records.len() as u64,
                content_hash,
                sql,
            },
        );
    }

    Some(SqliteSummary {
        page_size,
        page_count,
        change_counter,
        schema_cookie,
        wal_present,
        tables,
    })
}

/// Parses committed frames from a SQLite `-wal` file so uncheckpointed writes are reflected.
fn read_wal_committed_pages(wal_path: &Path, expected_page_size: u32) -> HashMap<u32, Vec<u8>> {
    let mut committed = HashMap::new();
    let Ok(bytes) = std::fs::read(wal_path) else {
        return committed;
    };
    if bytes.len() < 32 {
        return committed;
    }
    let magic = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    if magic != 0x377f_0682 && magic != 0x377f_0683 {
        return committed;
    }
    let wal_page_size = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if wal_page_size != expected_page_size {
        return committed;
    }
    let header_salt1 = &bytes[16..20];
    let header_salt2 = &bytes[20..24];

    let frame_size = 24 + wal_page_size as usize;
    let mut pos = 32usize;
    let mut pending_tx: Vec<(u32, Vec<u8>)> = Vec::new();

    while pos + frame_size <= bytes.len() {
        let fh = &bytes[pos..pos + 24];
        if &fh[8..12] != header_salt1 || &fh[12..16] != header_salt2 {
            break;
        }
        let page_num = u32::from_be_bytes([fh[0], fh[1], fh[2], fh[3]]);
        let commit_db_size = u32::from_be_bytes([fh[4], fh[5], fh[6], fh[7]]);
        let page_data = bytes[pos + 24..pos + frame_size].to_vec();
        pending_tx.push((page_num, page_data));

        if commit_db_size > 0 {
            for (pnum, pdata) in pending_tx.drain(..) {
                committed.insert(pnum, pdata);
            }
        }
        pos += frame_size;
    }

    committed
}

fn read_page(
    file: &mut File,
    wal_pages: &HashMap<u32, Vec<u8>>,
    page_size: u32,
    page_num: u32,
) -> Option<Vec<u8>> {
    if page_num == 0 {
        return None;
    }
    if let Some(wal_page) = wal_pages.get(&page_num) {
        return Some(wal_page.clone());
    }
    let offset = (page_num as u64 - 1) * page_size as u64;
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = vec![0u8; page_size as usize];
    file.read_exact(&mut buf).ok()?;
    Some(buf)
}

/// Walks a SQLite table B-tree and collects inline row record payloads.
fn collect_table_records(
    file: &mut File,
    wal_pages: &HashMap<u32, Vec<u8>>,
    page_size: u32,
    rootpage: u32,
) -> Vec<Vec<u8>> {
    let mut visited = HashSet::new();
    let mut records = Vec::new();
    walk_btree_page(
        file,
        wal_pages,
        page_size,
        rootpage,
        &mut visited,
        &mut records,
    );
    records
}

fn walk_btree_page(
    file: &mut File,
    wal_pages: &HashMap<u32, Vec<u8>>,
    page_size: u32,
    page_num: u32,
    visited: &mut HashSet<u32>,
    out: &mut Vec<Vec<u8>>,
) {
    if !visited.insert(page_num) {
        return;
    }
    let Some(page) = read_page(file, wal_pages, page_size, page_num) else {
        return;
    };
    let header_offset = if page_num == 1 { 100 } else { 0 };
    if page.len() < header_offset + 8 {
        return;
    }

    let page_type = page[header_offset];
    let cell_count =
        u16::from_be_bytes([page[header_offset + 3], page[header_offset + 4]]) as usize;

    match page_type {
        0x0d => {
            // Leaf table B-tree page (8-byte header)
            let ptr_start = header_offset + 8;
            if page.len() < ptr_start + cell_count * 2 {
                return;
            }
            for i in 0..cell_count {
                let off = u16::from_be_bytes([page[ptr_start + i * 2], page[ptr_start + i * 2 + 1]])
                    as usize;
                if off >= page.len() {
                    continue;
                }
                let Some((payload_len, len_bytes)) = read_varint(&page[off..]) else {
                    continue;
                };
                let after_len = off + len_bytes;
                let Some((_rowid, rowid_bytes)) = read_varint(&page[after_len..]) else {
                    continue;
                };
                let payload_start = after_len + rowid_bytes;
                // Cap inline payload read cleanly at page boundary (large overflow pages still hashed by prefix)
                let avail = page.len().saturating_sub(payload_start);
                let take = (payload_len as usize).min(avail);
                out.push(page[payload_start..payload_start + take].to_vec());
            }
        }
        0x05 => {
            // Interior table B-tree page (12-byte header)
            if page.len() < header_offset + 12 {
                return;
            }
            let right_child = u32::from_be_bytes([
                page[header_offset + 8],
                page[header_offset + 9],
                page[header_offset + 10],
                page[header_offset + 11],
            ]);
            let ptr_start = header_offset + 12;
            if page.len() < ptr_start + cell_count * 2 {
                return;
            }
            for i in 0..cell_count {
                let off = u16::from_be_bytes([page[ptr_start + i * 2], page[ptr_start + i * 2 + 1]])
                    as usize;
                if off + 4 <= page.len() {
                    let left_child = u32::from_be_bytes([
                        page[off],
                        page[off + 1],
                        page[off + 2],
                        page[off + 3],
                    ]);
                    walk_btree_page(file, wal_pages, page_size, left_child, visited, out);
                }
            }
            walk_btree_page(file, wal_pages, page_size, right_child, visited, out);
        }
        _ => {}
    }
}

fn read_varint(buf: &[u8]) -> Option<(u64, usize)> {
    let mut value: u64 = 0;
    for (idx, &byte) in buf.iter().take(9).enumerate() {
        if idx == 8 {
            value = (value << 8) | (byte as u64);
            return Some((value, 9));
        }
        value = (value << 7) | ((byte & 0x7f) as u64);
        if byte & 0x80 == 0 {
            return Some((value, idx + 1));
        }
    }
    None
}

fn decode_record(payload: &[u8]) -> Vec<FieldValue> {
    let Some((header_size, first_bytes)) = read_varint(payload) else {
        return Vec::new();
    };
    let header_end = (header_size as usize).min(payload.len());
    let mut pos = first_bytes;
    let mut serial_types = Vec::new();

    while pos < header_end {
        let Some((stype, used)) = read_varint(&payload[pos..header_end]) else {
            break;
        };
        serial_types.push(stype);
        pos += used;
    }

    let mut data_pos = header_end;
    let mut values = Vec::with_capacity(serial_types.len());

    for stype in serial_types {
        let (val, len) = match stype {
            0 => (FieldValue::Null, 0),
            1 => {
                if data_pos < payload.len() {
                    (FieldValue::Int(payload[data_pos] as i8 as i64), 1)
                } else {
                    (FieldValue::Other, 0)
                }
            }
            2 => {
                if data_pos + 2 <= payload.len() {
                    let v = i16::from_be_bytes([payload[data_pos], payload[data_pos + 1]]) as i64;
                    (FieldValue::Int(v), 2)
                } else {
                    (FieldValue::Other, 0)
                }
            }
            3 => {
                if data_pos + 3 <= payload.len() {
                    let sign = if payload[data_pos] & 0x80 != 0 {
                        0xff
                    } else {
                        0x00
                    };
                    let v = i32::from_be_bytes([
                        sign,
                        payload[data_pos],
                        payload[data_pos + 1],
                        payload[data_pos + 2],
                    ]) as i64;
                    (FieldValue::Int(v), 3)
                } else {
                    (FieldValue::Other, 0)
                }
            }
            4 => {
                if data_pos + 4 <= payload.len() {
                    let v = i32::from_be_bytes([
                        payload[data_pos],
                        payload[data_pos + 1],
                        payload[data_pos + 2],
                        payload[data_pos + 3],
                    ]) as i64;
                    (FieldValue::Int(v), 4)
                } else {
                    (FieldValue::Other, 0)
                }
            }
            5 => {
                if data_pos + 6 <= payload.len() {
                    let sign = if payload[data_pos] & 0x80 != 0 {
                        0xff
                    } else {
                        0x00
                    };
                    let v = i64::from_be_bytes([
                        sign,
                        sign,
                        payload[data_pos],
                        payload[data_pos + 1],
                        payload[data_pos + 2],
                        payload[data_pos + 3],
                        payload[data_pos + 4],
                        payload[data_pos + 5],
                    ]);
                    (FieldValue::Int(v), 6)
                } else {
                    (FieldValue::Other, 0)
                }
            }
            6 => {
                if data_pos + 8 <= payload.len() {
                    let v = i64::from_be_bytes(payload[data_pos..data_pos + 8].try_into().unwrap());
                    (FieldValue::Int(v), 8)
                } else {
                    (FieldValue::Other, 0)
                }
            }
            7 => (FieldValue::Other, 8),
            8 => (FieldValue::Int(0), 0),
            9 => (FieldValue::Int(1), 0),
            10 | 11 => (FieldValue::Other, 0),
            n if n >= 12 && n % 2 == 0 => {
                let len = ((n - 12) / 2) as usize;
                (FieldValue::Other, len)
            }
            n => {
                let len = ((n - 13) / 2) as usize;
                let end = (data_pos + len).min(payload.len());
                let text = String::from_utf8_lossy(&payload[data_pos..end]).into_owned();
                (FieldValue::Text(text), len)
            }
        };
        values.push(val);
        data_pos = data_pos.saturating_add(len);
        if data_pos > payload.len() {
            break;
        }
    }

    values
}
