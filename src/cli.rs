use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    name = "snaprun",
    version,
    about = "Ctrl+Z and semantic diff for your workspace, local databases, and AI agent runs."
)]
pub struct Cli {
    /// Workspace root directory (defaults to current directory)
    #[arg(long, global = true)]
    pub root: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Snapshot state, execute a command, and print a semantic diff
    Run(RunArgs),
    /// Start an interactive shell session wrapped in a snapshot/diff/undo checkpoint
    Shell(ShellArgs),
    /// Show the semantic diff for a recorded run
    Diff(DiffArgs),
    /// Roll back workspace and/or database changes from a run
    Undo(UndoArgs),
    /// List recorded runs in this workspace
    List(ListArgs),
    /// Export or inspect portable .snap reproduction capsules
    Capsule(CapsuleArgs),
    /// Garbage-collect old runs and unreferenced snapshot blobs
    Gc(GcArgs),
}

#[derive(Args, Debug)]
pub struct RunArgs {
    /// Optional human-readable label for this run
    #[arg(long, short)]
    pub label: Option<String>,

    /// Additional files or directories outside the workspace to snapshot
    #[arg(long, short)]
    pub watch: Vec<PathBuf>,

    /// Include default-ignored build/dependency folders (target, node_modules, .venv, dist)
    #[arg(long)]
    pub all: bool,

    /// Command and arguments to execute (after --)
    #[arg(last = true, required = true)]
    pub cmd: Vec<String>,
}

#[derive(Args, Debug)]
pub struct ShellArgs {
    /// Optional human-readable label for this interactive session
    #[arg(long, short)]
    pub label: Option<String>,

    /// Additional files or directories outside the workspace to snapshot
    #[arg(long, short)]
    pub watch: Vec<PathBuf>,

    /// Include default-ignored build/dependency folders (target, node_modules, .venv, dist)
    #[arg(long)]
    pub all: bool,
}

#[derive(Args, Debug)]
pub struct DiffArgs {
    /// Run ID (defaults to the most recent run)
    pub run_id: Option<String>,

    /// Include line-level unified hunks for modified text files
    #[arg(long)]
    pub patch: bool,

    /// Emit machine-readable JSON output
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct UndoArgs {
    /// Run ID (defaults to the most recent active run)
    pub run_id: Option<String>,

    /// Restore only non-database files (keep database mutations)
    #[arg(long, conflicts_with = "db_only")]
    pub files_only: bool,

    /// Restore only SQLite database files (keep other file edits)
    #[arg(long, conflicts_with = "files_only")]
    pub db_only: bool,

    /// Preview files that would be restored or deleted without writing to disk
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Args, Debug)]
pub struct ListArgs {
    /// Maximum number of runs to display
    #[arg(long, short, default_value_t = 20)]
    pub limit: usize,

    /// Emit machine-readable JSON output
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct CapsuleArgs {
    #[command(subcommand)]
    pub action: CapsuleAction,
}

#[derive(Subcommand, Debug)]
pub enum CapsuleAction {
    /// Export a run into a portable .snap reproduction capsule
    Export {
        /// Run ID (defaults to the most recent run)
        run_id: Option<String>,
        /// Output path for the .snap bundle
        #[arg(long, short)]
        output: Option<PathBuf>,
        /// Omit text patches from the exported capsule
        #[arg(long)]
        no_patches: bool,
    },
    /// Inspect an exported .snap capsule file
    Inspect {
        /// Path to the .snap file
        file: PathBuf,
    },
}

#[derive(Args, Debug)]
pub struct GcArgs {
    /// Number of most recent runs to retain
    #[arg(long, default_value_t = 10)]
    pub keep: usize,
}
