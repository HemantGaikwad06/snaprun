# Contributing to `snaprun`

Contributions are welcome! Please follow these steps before opening a pull request:

## Development Setup

- Install Rust (`stable`) via [rustup](https://rustup.rs/).
- Clone the repository and run the checks:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Module Overview

- `src/cli.rs` — `clap` command definitions
- `src/store.rs` — `.snaprun/` layout, SHA-256 CAS blobs, run manifests, stat cache
- `src/snapshot.rs` — workspace/watched traversal, `.snapignore` rules, restore & dry-run
- `src/sqlite_inspect.rs` — pure-Rust SQLite format-3 B-tree inspector
- `src/diff.rs` — file, unified text, SQLite table/row, and env-key semantic diff
- `src/runner.rs` — command execution wrapper and hashed env capture
- `src/capsule.rs` — `.snap` bundle export and inspection
- `src/gc.rs` — run retention and unreferenced CAS blob cleanup
- `tests/integration.rs` — integration and CLI end-to-end tests
