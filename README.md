# snaprun

**Ctrl+Z and semantic diff for your workspace, local databases, and AI agent runs.**

`git` protects committed source files. `snaprun` protects everything around them—untracked configs, binaries, local SQLite databases, and watched directories—with zero containers, zero config files, and instant rollback.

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

## Why `snaprun`?

- **Zero workflow migration:** No `Dockerfile`, no Nix flakes, no VMs. Run any command in your real workspace.
- **Database-aware diffs:** Pure-Rust SQLite format-3 B-tree inspection detects table creations, drops, schema edits, and row count/content changes without needing external `sqlite3` binaries.
- **Surgical rollback:** Undo everything (`snaprun undo`), or keep code edits while rolling back only a broken database (`snaprun undo --db-only`) or vice versa (`--files-only`).
- **`.snap` repro capsules:** Export any failed run into a portable, secret-redacted `.snap` JSON bundle (`snaprun capsule export`) to attach directly to bug reports and GitHub Issues.
- **Content-addressed storage (CAS):** Unchanged files are deduplicated by SHA-256 hash inside `.snaprun/cas/`.

---

## Quick Start

### Build from source

```bash
git clone https://github.com/HemantGaikwad06/snaprun.git
cd snaprun
cargo build --release
```

### Core Commands

```bash
# Wrap any command, migration, install script, or AI agent
snaprun run --label "test-migration" -- npm run migrate

# Also watch external files/directories (e.g. a local DB outside the repo)
snaprun run --watch ~/.myapp/state.db -- ./agent-task.sh

# Inspect semantic diff (add --patch for line-level text hunks)
snaprun diff --patch

# Roll back the last active run completely
snaprun undo

# Surgical rollback: revert only SQLite DBs, keep source edits
snaprun undo --db-only

# List run history
snaprun list

# Export & inspect a portable .snap reproduction capsule
snaprun capsule export -o repro.snap
snaprun capsule inspect repro.snap

# Clean up old runs and unreferenced CAS blobs (keep newest 10 runs)
snaprun gc --keep 10
```

### `.snapignore`

`snaprun` ignores `.snaprun/` and `.git/` automatically. Add a `.snapignore` file at your workspace root to skip large build artifacts:

```text
target
node_modules
dist
```

---

## Security & Secret Hygiene

- Environment diffs store **SHA-256 digests** of variable values during capture so `snaprun` detects when keys changed without writing plaintext API keys or tokens into `.snaprun/` or `.snap` capsules.

---

## Roadmap

- [x] **v0.1:** Content-addressed workspace snapshots, pure-Rust SQLite B-tree diffing, surgical `undo`, `.snap` capsules, `gc`
- [ ] **v0.2:** Native OS Copy-on-Write (`clonefile` on APFS, `FICLONE` on Linux, ReFS block cloning on Windows)
- [ ] **v0.3:** PostgreSQL / DuckDB local state inspection & shell session hook (`snaprun shell`)
- [ ] **v0.4:** Process & outbound network provenance summary (eBPF / ETW / Endpoint Security)

---

## License

MIT
