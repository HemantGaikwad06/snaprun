# Security Policy & Privacy Guarantees

## 1. Repository Safety (For Maintainers & Cloners)

- **One-way public source:** Cloning this repository downloads only the source files committed on GitHub. It never opens a network connection back to any author's or contributor's machine.
- **Zero local state committed:** `.snaprun/` snapshots and `*.snap` capsules are excluded via `.gitignore` and `Cargo.toml`'s `exclude` list.

## 2. Offline-Only Execution

- `snaprun` contains **zero network client dependencies** and **zero telemetry**. All snapshots, diffs, and rollbacks happen strictly on your local filesystem.

## 3. Built-in Defenses

- **Path-traversal & symlink guards:** Workspace restoration validates relative paths inside the workspace root, verifies SHA-256 CAS blob identifiers are strict 64-character lowercase hex strings, and refuses to follow, overwrite, or delete symlinks.
- **Environment variable hygiene:** `snaprun` hashes environment variable values with SHA-256 in memory so it can detect added, changed, or removed keys without writing plaintext secrets to `.snaprun/` or `.snap` capsules.
- **Automatic `.snap` capsule redaction:** When exporting `.snap` bundles (`snaprun capsule export`), patches for sensitive files (`.env*`, `*.pem`, `*.key`, `id_rsa*`, `*secret*`, `*credential*`) are replaced with `[redacted: sensitive file]`, and common token/password patterns in command arguments and diffs are scrubbed to `[REDACTED]`.

## Reporting a Vulnerability

Please open a private security advisory on GitHub or report details without posting live credentials or private data in public issues.
