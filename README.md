# snaprun

[![CI](https://github.com/HemantGaikwad06/snaprun/actions/workflows/ci.yml/badge.svg)](https://github.com/HemantGaikwad06/snaprun/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/HemantGaikwad06/snaprun)](https://github.com/HemantGaikwad06/snaprun/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**Ctrl+Z and semantic diff for your workspace, local databases, and AI agent runs.**

`git` protects committed source files. `snaprun` protects everything around them—untracked configs, binaries, local SQLite databases, environment key changes, and watched directories—with zero containers, zero config files, and instant rollback.

![snaprun terminal demo](assets/demo.gif)

---

## Key Features

- **Zero workflow migration:** No `Dockerfile`, no Nix flakes, no VMs. Wrap any command (`snaprun run`) or interactive terminal session (`snaprun shell`) directly in your real workspace.
- **Native OS Copy-on-Write + fast stat cache:** Uses APFS `clonefile` on macOS and Btrfs/XFS `FICLONE` on Linux (falling back cleanly to byte copy), paired with SHA-256 CAS deduplication and an `(mtime, size)` stat cache.
- **Pure-Rust SQLite B-tree + WAL diffing:** Parses SQLite format-3 databases and committed `-wal` frames directly (no external `sqlite3` or C dependencies) to report table creations, drops, schema edits, and row count/content changes.
- **Zero-friction subdirectory detection:** Automatically discovers `.snaprun/` or `.git/` in parent directories (like `git`) and preserves Unix `+x` file permissions across rollback.
- **Surgical rollback:** Undo everything (`snaprun undo`), preview changes first (`--dry-run`), or revert only SQLite databases while keeping code edits (`--db-only`) or vice versa (`--files-only`).
- **`.snap` repro capsules:** Export any run into a portable, secret-redacted `.snap` JSON bundle (`snaprun capsule export`) to attach directly to bug reports and GitHub Issues.
- **Agent & CI friendly:** `--json` output on `diff` and `list`, transparent child exit-code passthrough on `run` and `shell`.

---

## Installation

### Homebrew (macOS & Linux)

```bash
brew install HemantGaikwad06/tap/snaprun
```

### Prebuilt Binaries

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

# Start a checkpointed interactive shell session (type `exit` to diff/undo)
snaprun shell --label "agent-session"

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

## Security & Privacy

- **100% offline:** Zero network libraries, zero telemetry, zero remote connections.
- **Secret redaction:** Environment tracking stores SHA-256 digests (never plaintext values), and `.snap` capsule export automatically scrubs sensitive filenames (`.env*`, `*.pem`, `*.key`, `*secret*`) and common token/password patterns.
- **Safe restore:** Refuses symlink traversal and validates workspace paths before restoring or deleting files. See [SECURITY.md](SECURITY.md) for full details.

---

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for local setup, formatting, linting, and testing instructions.

## License

[MIT](LICENSE)
