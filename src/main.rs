use std::path::PathBuf;
use std::process;

use clap::Parser;
use colored::Colorize;

use snaprun::capsule::{export_capsule, inspect_capsule};
use snaprun::cli::{CapsuleAction, Cli, Commands};
use snaprun::diff::print_diff_summary;
use snaprun::error::Result;
use snaprun::gc::collect_garbage;
use snaprun::runner::{execute_run, execute_shell};
use snaprun::snapshot::restore_snapshot;
use snaprun::store::{resolve_workspace_root, RunStatus, Store};

fn main() {
    match run_cli() {
        Ok(code) => {
            if code != 0 {
                process::exit(code);
            }
        }
        Err(err) => {
            eprintln!("{} {err}", "error:".red().bold());
            process::exit(1);
        }
    }
}

fn run_cli() -> Result<i32> {
    let cli = Cli::parse();
    let root = match cli.root {
        Some(p) => p,
        None => resolve_workspace_root(&std::env::current_dir()?),
    };

    if let Commands::Capsule(args) = &cli.command {
        if let CapsuleAction::Inspect { file } = &args.action {
            inspect_capsule(file)?;
            return Ok(0);
        }
    }

    let store = Store::open(root)?;

    match cli.command {
        Commands::Run(args) => {
            let outcome = execute_run(&store, &args.cmd, args.label, &args.watch, args.all)?;
            Ok(outcome.record.exit_code)
        }
        Commands::Shell(args) => {
            let outcome = execute_shell(&store, args.label, &args.watch, args.all)?;
            Ok(outcome.record.exit_code)
        }
        Commands::Diff(args) => {
            let record = match args.run_id {
                Some(id) => store.load_run(&id)?,
                None => store.latest_run(false)?,
            };
            if args.json {
                println!("{}", serde_json::to_string_pretty(&record.diff)?);
            } else {
                println!(
                    "{} {} — `{}`",
                    "Run".cyan().bold(),
                    record.id.bold(),
                    record.command.join(" ")
                );
                print_diff_summary(&record.diff, args.patch);
            }
            Ok(0)
        }
        Commands::Undo(args) => {
            let mut record = match args.run_id {
                Some(id) => store.load_run(&id)?,
                None => store.latest_run(true)?,
            };
            let report = restore_snapshot(
                &store,
                &record.pre_snapshot,
                &record.post_snapshot,
                args.files_only,
                args.db_only,
                args.dry_run,
            )?;
            if args.dry_run {
                println!(
                    "{} Dry run for {} — would restore {} files and remove {} created files:",
                    "•".cyan().bold(),
                    record.id.bold(),
                    report.restored,
                    report.deleted
                );
                for key in &report.restored_keys {
                    println!("    ~ restore {key}");
                }
                for key in &report.deleted_keys {
                    println!("    - remove  {key}");
                }
            } else {
                record.status = if args.files_only || args.db_only {
                    RunStatus::PartiallyReverted
                } else {
                    RunStatus::Reverted
                };
                store.save_run(&record)?;
                println!(
                    "{} Reverted run {} ({} files restored, {} created files removed)",
                    "✓".green().bold(),
                    record.id.bold(),
                    report.restored,
                    report.deleted
                );
            }
            Ok(0)
        }
        Commands::List(args) => {
            let runs: Vec<_> = store.list_runs()?.into_iter().take(args.limit).collect();
            if args.json {
                #[derive(serde::Serialize)]
                struct ListRow<'a> {
                    id: &'a str,
                    status: &'a RunStatus,
                    exit_code: i32,
                    label: Option<&'a str>,
                    command: &'a [String],
                    files_changed: usize,
                    dbs_changed: usize,
                }
                let summary: Vec<_> = runs
                    .iter()
                    .map(|r| ListRow {
                        id: &r.id,
                        status: &r.status,
                        exit_code: r.exit_code,
                        label: r.label.as_deref(),
                        command: &r.command,
                        files_changed: r.diff.file_changes.len(),
                        dbs_changed: r.diff.database_diffs.len(),
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&summary)?);
                return Ok(0);
            }
            if runs.is_empty() {
                println!("{}", "No runs recorded in this workspace yet.".dimmed());
                return Ok(0);
            }
            for rec in runs {
                let status = match rec.status {
                    RunStatus::Active => "active".green(),
                    RunStatus::Reverted => "reverted".dimmed(),
                    RunStatus::PartiallyReverted => "partial".yellow(),
                };
                let label = rec
                    .label
                    .as_deref()
                    .map(|l| format!(" [{l}]"))
                    .unwrap_or_default();
                println!(
                    "{} ({}) exit={} files={} dbs={}{} — {}",
                    rec.id.bold(),
                    status,
                    rec.exit_code,
                    rec.diff.file_changes.len(),
                    rec.diff.database_diffs.len(),
                    label.cyan(),
                    rec.command.join(" ").dimmed()
                );
            }
            Ok(0)
        }
        Commands::Capsule(args) => match args.action {
            CapsuleAction::Export {
                run_id,
                output,
                no_patches,
            } => {
                let record = match run_id {
                    Some(id) => store.load_run(&id)?,
                    None => store.latest_run(false)?,
                };
                let out_path: PathBuf = export_capsule(&record, output, !no_patches)?;
                println!(
                    "{} Exported capsule to {}",
                    "✓".green().bold(),
                    out_path.display()
                );
                Ok(0)
            }
            CapsuleAction::Inspect { .. } => unreachable!(),
        },
        Commands::Gc(args) => {
            let report = collect_garbage(&store, args.keep)?;
            println!(
                "{} Removed {} old runs and {} unused blobs ({} bytes freed)",
                "✓".green().bold(),
                report.runs_removed,
                report.blobs_removed,
                report.bytes_freed
            );
            Ok(0)
        }
    }
}
