# snaprun

[![CI](https://github.com/HemantGaikwad06/snaprun/actions/workflows/ci.yml/badge.svg)](https://github.com/HemantGaikwad06/snaprun/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/HemantGaikwad06/snaprun)](https://github.com/HemantGaikwad06/snaprun/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**Ctrl+Z and semantic diff for your workspace, local databases, and AI agent runs.**

`git` protects committed source files. `snaprun` protects everything around them—untracked configs, binaries, local SQLite databases, environment key changes, and watched directories—with zero containers, zero config files, and instant rollback.

```text
$ snaprun run -- python migrate.py

snaprun 20261210-123015-412 (exit 0)
  Files: 1 created, 2 modified, 0 deleted
    + migrations/004_users.sql (+18 -0)
    ~ src/schema.rs (+12 -3)
    ~ dev.db
  Databases (SQLite):
    DB dev.db
      - table `users` modified: Some(42) -> Some(0) (delta -42) [schema]
  Rollback: `snaprun undo 20261210-123015-412`
```

---

## Key Features

- **Zero workflow migration:** No `Dockerfile`, no Nix flakes, no VMs. Wrap any command directly in your real workspace.
- **Fast incremental snapshots:** SHA-256 content-addressed storage (`.snaprun/cas/`) paired with an `(mtime, size)` stat cache so unchanged files are never re-hashed.
- **Pure-Rust SQLite B-tree diffing:** Parses SQLite format-3 databases directly (no external `sqlite3` or C dependencies) to report table creations, drops, schema edits, and row count/content changes, plus flags active `-wal` journals.
- **Surgical rollback:** Undo everything (`snaprun undo`), preview changes first (`--dry-run`), or revert only SQLite databases while keeping code edits (`--db-only`) or vice versa (`--files-only`).
- **`.snap` repro capsules:** Export any run into a portable, secret-redacted `.snap` JSON bundle (`snaprun capsule export`) to attach directly to bug reports and GitHub Issues.
- **Agent & CI friendly:** `--json` output on `diff` and `list`, transparent child exit-code passthrough on `run`.

---

## Installation

### Prebuilt Binaries (Recommended)

Download the latest archive for Linux, macOS (Intel & Apple Silicon), or Windows from [GitHub Releases](https://github.com/HemantGaikwad06/snaprun/releases).

### From Source (Cargo)

```bash
cargo install --git https://github.com/HemantGaikwad06/snaprun.git
```

Or clone locally:

```bash
git clone https://github.com/HemantGaikwad06/snaprun.git
cd snaprun
cargo build --release
```

---

## Usage

```bash
# Wrap any command, migration, install script, or AI coding agent
snaprun run --label "test-migration" -- npm run migrate

# Watch external files or directories outside the repo (e.g. a local SQLite DB)
snaprun run --watch ~/.myapp/state.db -- ./agent-task.sh

# Include default-ignored artifact folders (target, node_modules, .venv, dist)
snaprun run --all -- npm install

# Inspect the semantic diff (add --patch for line hunks, or --json for scripting)
snaprun diff --patch
snaprun diff --json

# Preview rollback before touching disk
snaprun undo --dry-run

# Roll back the last active run completely
snaprun undo

# Surgical rollback: revert only SQLite databases, keep source edits
snaprun undo --db-only

# List recent runs (or emit JSON)
snaprun list
snaprun list --json

# Export & inspect a portable .snap reproduction capsule
snaprun capsule export -o repro.snap
snaprun capsule inspect repro.snap

# Clean up old runs and unreferenced CAS blobs (keep newest 10 runs)
snaprun gc --keep 10
```

---

## Ignore Rules (`.snapignore`)

By default, `snaprun` ignores `.snaprun/`, `.git/`, and heavy build/cache directories (`target`, `node_modules`, `.venv`, `__pycache__`, `.pytest_cache`, `.next`, `dist`).

- Pass `--all` to `snaprun run` to snapshot everything except `.snaprun/` and `.git/`.
- Add a `.snapignore` file at your workspace root to ignore extra paths or un-ignore defaults with `!`:

```text
# Ignore extra folders
logs
*.tmp

# Track a folder that is ignored by default
!dist
```

---

## Security & Secret Hygiene

- Environment diffs store **SHA-256 digests** of variable values during capture so `snaprun` reports which env keys were added, changed, or removed without writing plaintext API keys or tokens into `.snaprun/` or `.snap` capsules.

---

## Roadmap

- [x] **v0.1:** CAS snapshots + `(mtime, size)` stat cache, pure-Rust SQLite B-tree diffing, surgical `undo` + `--dry-run`, `--json` output, `.snap` capsules, `gc`
- [ ] **v0.2:** Native OS Copy-on-Write (`clonefile` on APFS, `FICLONE` on Linux, ReFS block cloning on Windows)
- [ ] **v0.3:** PostgreSQL / DuckDB local state inspection & interactive shell hook (`snaprun shell`)
- [ ] **v0.4:** Process & outbound network provenance summary (eBPF / ETW / Endpoint Security)

---

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for local setup, formatting, linting, and testing instructions.

## License

[MIT](LICENSE)
