use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use chrono::Utc;
use colored::Colorize;
use sha2::{Digest, Sha256};

use crate::diff::{compute_diff, print_diff_summary};
use crate::error::{Result, SnapError};
use crate::snapshot::capture_snapshot;
use crate::store::{generate_run_id, hex_encode, RunRecord, RunStatus, Store};

pub struct RunOutcome {
    pub record: RunRecord,
}

pub fn execute_run(
    store: &Store,
    cmd: &[String],
    label: Option<String>,
    watch_paths: &[PathBuf],
    include_all: bool,
) -> Result<RunOutcome> {
    if cmd.is_empty() {
        return Err(SnapError::InvalidInput("missing command after `--`".into()));
    }

    let id = generate_run_id();
    let started_at = Utc::now();
    let env_before = capture_env_digests();
    let pre_snapshot = capture_snapshot(store, watch_paths, include_all)?;

    let status = spawn_command(store.root(), cmd)?;
    let exit_code = status.code().unwrap_or(1);
    let finished_at = Utc::now();

    let env_after = capture_env_digests();
    let post_snapshot = capture_snapshot(store, watch_paths, include_all)?;
    let diff = compute_diff(
        store,
        &pre_snapshot,
        &post_snapshot,
        &env_before,
        &env_after,
    );

    let record = RunRecord {
        id: id.clone(),
        label,
        command: cmd.to_vec(),
        root: store.root().to_path_buf(),
        watch_paths: watch_paths.to_vec(),
        started_at,
        finished_at,
        exit_code,
        status: RunStatus::Active,
        env_keys_before: env_before,
        env_keys_after: env_after,
        pre_snapshot,
        post_snapshot,
        diff,
    };

    store.save_run(&record)?;

    println!();
    println!(
        "{} {} (exit {})",
        "snaprun".cyan().bold(),
        record.id.bold(),
        if exit_code == 0 {
            exit_code.to_string().green()
        } else {
            exit_code.to_string().red()
        }
    );
    print_diff_summary(&record.diff, false);
    if !record.diff.is_empty() {
        println!(
            "  {} `{}`",
            "Rollback:".dimmed(),
            format!("snaprun undo {}", record.id).bold()
        );
    }

    Ok(RunOutcome { record })
}

pub fn execute_shell(
    store: &Store,
    label: Option<String>,
    watch_paths: &[PathBuf],
    include_all: bool,
) -> Result<RunOutcome> {
    let shell_cmd = default_interactive_shell();
    println!(
        "{} Starting checkpointed shell (`{}`) — type `exit` when done.",
        "snaprun".cyan().bold(),
        shell_cmd.join(" ").dimmed()
    );
    execute_run(
        store,
        &shell_cmd,
        label.or_else(|| Some("shell".to_string())),
        watch_paths,
        include_all,
    )
}

fn default_interactive_shell() -> Vec<String> {
    #[cfg(windows)]
    {
        let shell = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string());
        vec![shell]
    }
    #[cfg(not(windows))]
    {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
        vec![shell]
    }
}

fn spawn_command(cwd: &std::path::Path, cmd: &[String]) -> Result<std::process::ExitStatus> {
    let direct = Command::new(&cmd[0])
        .args(&cmd[1..])
        .current_dir(cwd)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status();

    match direct {
        Ok(status) => Ok(status),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            #[cfg(windows)]
            {
                let mut shell = Command::new("cmd");
                shell
                    .arg("/C")
                    .args(cmd)
                    .current_dir(cwd)
                    .stdin(Stdio::inherit())
                    .stdout(Stdio::inherit())
                    .stderr(Stdio::inherit());
                Ok(shell.status()?)
            }
            #[cfg(not(windows))]
            {
                Err(err.into())
            }
        }
        Err(err) => Err(err.into()),
    }
}

/// Captures hashed env values so diffs detect changes without storing plaintext secrets.
fn capture_env_digests() -> BTreeMap<String, String> {
    std::env::vars()
        .map(|(k, v)| {
            let digest = hex_encode(&Sha256::digest(v.as_bytes()));
            (k, digest)
        })
        .collect()
}
