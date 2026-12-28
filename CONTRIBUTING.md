# Contributing to PingTodo

Thank you for considering contributing to **PingTodo**! PingTodo is 100% MIT open source and built around strict local-first, read-only Git safety, and plain-text Markdown sovereignty principles.

## Architecture Principles (Non-Negotiable)

Before proposing a feature or opening a PR, please ensure your change respects these core boundaries:

1. **No embedded terminal / PTY takeover**: PingTodo is a lightweight sidecar cockpit, never a terminal multiplexer or agent process wrapper.
2. **100% read-only Git probing**: Never invoke Git write operations (`commit`, `merge`, `rebase`, `push`, `reset`, `clean`, or deleting worktrees). All Git commands must include `--no-optional-locks -c core.fsmonitor=false -c core.hooksPath=/dev/null` with strict timeouts.
3. **Lossless GFM Markdown single-file storage**: Do not introduce SQLite or full-file AST rewrites for daily todo files. All edits must preserve surrounding user prose, headings, tables, comments, and blank lines byte-for-byte via line-level atomic patching.
4. **Zero cloud login & zero default telemetry**: Core functionality must remain 100% local and offline-capable.
5. **Zero personal data in repo**: Never commit personal paths (e.g., `/Users/<name>`), private repository names, tokens, or local runtime files.

## Development Setup

### Prerequisites
- **macOS 13+** (Apple Silicon or Intel)
- **Rust** `1.78+` (`rustup` with `rustfmt` and `clippy`)
- **Node.js** `20+` and `npm`

### Common Commands

```bash
# Install frontend dependencies
npm ci

# TypeScript check + Vite production build
npm run build

# Format & lint Rust workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# Run all Rust tests
cargo test --workspace

# Run the embedded CLI during development
cargo run -p tb-cli -- --help

# Build and package a local macOS .app + .dmg
./scripts/package-macos.sh
```

## Repository Layout

- `crates/sidecar-core/` — Shared Rust core engine (Markdown line patcher, hardened Git worktree probe, Waiting-on-You inbox scanner, historical session matcher, MCP/Hook agent connector, Ship Log, ops digest reader).
- `crates/tb-cli/` — Embedded single-binary `pingtodo` CLI, stdio MCP server, and fail-open agent hook handler.
- `src-tauri/` — Tauri v2 macOS desktop host, menu bar tray, Unix domain socket IPC daemon, and LAN read-only dashboard server.
- `src/` — React 19 + TypeScript + Tailwind CSS Liquid Glass UI.
- `scripts/package-macos.sh` — Reproducible macOS `.app` + `.dmg` build, codesign, and `--install` script.

## Pull Request Checklist

- [ ] `npm run build` passes with zero TypeScript or Vite errors.
- [ ] `cargo fmt --all -- --check` passes cleanly.
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes with zero warnings.
- [ ] `cargo test --workspace` passes with all tests green (and new behavior is covered by unit tests).
- [ ] No hardcoded personal paths, private repo names, or generated artifacts (`dist-release/`, `*.dmg`, `*.app/`) are included in the diff.

## Reporting Issues

When filing a bug report on [GitHub Issues](https://github.com/aczure-ops/pingtodo/issues), please include:
- macOS version and chip architecture (`arm64` / `x86_64`)
- PingTodo version (`0.1.0` or commit SHA)
- Steps to reproduce and any relevant redacted output from `pingtodo --verbose`
