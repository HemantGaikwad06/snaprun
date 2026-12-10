use std::path::PathBuf;
use std::process;

use clap::Parser;
use colored::Colorize;

use snaprun::capsule::{export_capsule, inspect_capsule};
use snaprun::cli::{CapsuleAction, Cli, Commands};
use snaprun::diff::print_diff_summary;
use snaprun::error::Result;
use snaprun::gc::collect_garbage;
use snaprun::runner::execute_run;
use snaprun::snapshot::restore_snapshot;
use snaprun::store::{RunStatus, Store};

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
        None => std::env::current_dir()?,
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
            let outcome = execute_run(&store, &args.cmd, args.label, &args.watch)?;
            Ok(outcome.record.exit_code)
        }
        Commands::Diff(args) => {
            let record = match args.run_id {
                Some(id) => store.load_run(&id)?,
                None => store.latest_run(false)?,
            };
            println!(
                "{} {} — `{}`",
                "Run".cyan().bold(),
                record.id.bold(),
                record.command.join(" ")
            );
            print_diff_summary(&record.diff, args.patch);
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
            )?;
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
            Ok(0)
        }
        Commands::List(args) => {
            let runs = store.list_runs()?;
            if runs.is_empty() {
                println!("{}", "No runs recorded in this workspace yet.".dimmed());
                return Ok(0);
            }
            for rec in runs.into_iter().take(args.limit) {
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
