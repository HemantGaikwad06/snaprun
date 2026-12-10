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
    if !include_patches {
        for fc in &mut diff.file_changes {
            fc.patch = None;
        }
    }

    let capsule = SnapCapsule {
        format_version: 1,
        exported_at: Utc::now(),
        run_id: record.id.clone(),
        label: record.label.clone(),
        command: record.command.clone(),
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
