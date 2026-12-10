use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use colored::Colorize;
use serde::{Deserialize, Serialize};

use crate::diff::{print_diff_summary, SemanticDiff};
use crate::error::Result;
use crate::store::RunRecord;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapCapsule {
    pub format_version: u32,
    pub exported_at: DateTime<Utc>,
    pub run_id: String,
    pub label: Option<String>,
    pub command: Vec<String>,
    pub os: String,
    pub arch: String,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub exit_code: i32,
    pub diff: SemanticDiff,
}

pub fn export_capsule(
    record: &RunRecord,
    output: Option<PathBuf>,
    include_patches: bool,
) -> Result<PathBuf> {
    let mut diff = record.diff.clone();
    for fc in &mut diff.file_changes {
        if !include_patches {
            fc.patch = None;
        } else if is_sensitive_filename(&fc.key) {
            fc.patch = Some("[redacted: sensitive file]".to_string());
        } else if let Some(patch) = &fc.patch {
            fc.patch = Some(redact_secrets(patch));
        }
    }

    let redacted_command = record
        .command
        .iter()
        .map(|arg| redact_secrets(arg))
        .collect();

    let capsule = SnapCapsule {
        format_version: 1,
        exported_at: Utc::now(),
        run_id: record.id.clone(),
        label: record.label.clone(),
        command: redacted_command,
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        started_at: record.started_at,
        finished_at: record.finished_at,
        exit_code: record.exit_code,
        diff,
    };

    let out_path = output.unwrap_or_else(|| PathBuf::from(format!("{}.snap", record.id)));
    let json = serde_json::to_vec_pretty(&capsule)?;
    fs::write(&out_path, json)?;
    Ok(out_path)
}

pub fn inspect_capsule(path: &Path) -> Result<()> {
    let bytes = fs::read(path)?;
    let capsule: SnapCapsule = serde_json::from_slice(&bytes)?;
    println!(
        "{} v{} — run {}",
        "SnapCapsule".cyan().bold(),
        capsule.format_version,
        capsule.run_id.bold()
    );
    if let Some(label) = &capsule.label {
        println!("  Label:   {label}");
    }
    println!("  Command: {}", capsule.command.join(" ").bold());
    println!("  Target:  {}/{}", capsule.os, capsule.arch);
    println!("  Exit:    {}", capsule.exit_code);
    println!("  Time:    {}", capsule.started_at.to_rfc3339());
    print_diff_summary(&capsule.diff, true);
    Ok(())
}

pub fn is_sensitive_filename(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    name == ".env"
        || name.starts_with(".env.")
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name.ends_with(".p12")
        || name.ends_with(".pfx")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.contains("secret")
        || name.contains("credential")
}

/// Redacts common token prefixes and `KEY=VALUE` secret assignments before capsule export.
pub fn redact_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (idx, line) in input.split_inclusive('\n').enumerate() {
        let _ = idx;
        out.push_str(&redact_line(line));
    }
    if out.is_empty() && !input.is_empty() {
        redact_line(input)
    } else {
        out
    }
}

fn redact_line(line: &str) -> String {
    let mut s = line.to_string();

    for prefix in [
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
        "sk-",
        "AIza",
        "AKIA",
        "xoxb-",
        "xoxp-",
    ] {
        while let Some(pos) = s.find(prefix) {
            let end = s[pos..]
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
                .map(|rel| pos + rel)
                .unwrap_or(s.len());
            if end > pos + prefix.len() {
                s.replace_range(pos..end, "[REDACTED]");
            } else {
                break;
            }
        }
    }

    for marker in ["Bearer ", "bearer "] {
        if let Some(pos) = s.find(marker) {
            let val_start = pos + marker.len();
            let end = s[val_start..]
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                .map(|rel| val_start + rel)
                .unwrap_or(s.len());
            if end > val_start {
                s.replace_range(val_start..end, "[REDACTED]");
            }
        }
    }

    let lower = s.to_ascii_lowercase();
    for key in ["password=", "api_key=", "apikey=", "secret=", "token="] {
        if let Some(pos) = lower.find(key) {
            let val_start = pos + key.len();
            let end = s[val_start..]
                .find(|c: char| c.is_whitespace() || c == '&' || c == '"' || c == '\'')
                .map(|rel| val_start + rel)
                .unwrap_or(s.len());
            if end > val_start {
                s.replace_range(val_start..end, "[REDACTED]");
            }
        }
    }

    s
}
