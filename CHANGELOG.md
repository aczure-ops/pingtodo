# Changelog

All notable changes to **PingTodo** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- **Windows 10 / 11 (x64) Cross-Platform Support**:
  - Added multi-resolution Windows icon (`src-tauri/icons/icon.ico`, 7 PNG-in-ICO frames from `16x16` to `256x256`) and Tauri v2 Windows NSIS bundle configuration (`currentUser` install mode, `SimpChinese` & `English` installer languages, automatic WebView2 bootstrapper).
  - Hardened Windows Git shim penetration (`Git\cmd\git.exe` / `scoop\shims\git.exe` -> `mingw64\bin\git.exe`), `CREATE_NO_WINDOW` background process spawning with zero console flash, and cross-platform token-authenticated loopback IPC (`127.0.0.1` + `~/.pingtodo/ipc-endpoint.json`).
  - Windows system tray popover positioning above the taskbar, `Ctrl+Shift+T` shortcut support, Windows Terminal / PowerShell session resume handoff (`.ps1`), Explorer reveal, and UTF-8 safe clipboard support.
- **Cross-Platform CI, Release & Packaging**:
  - Upgraded `.github/workflows/ci.yml` to a `[macos-latest, windows-latest]` build, `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, and CLI smoke-test matrix.
  - Upgraded `.github/workflows/release.yml` to build and publish both macOS ARM64 `.dmg` and Windows x64 NSIS setup `.exe` (with bundled `pingtodo.exe`) + standalone CLI `.zip` + unified `SHA256SUMS.txt` on `v*` tag pushes and manual `workflow_dispatch`.
  - Added reproducible Windows local packaging script `scripts/package-windows.ps1` mirroring `scripts/package-macos.sh`.

## [0.1.0] - 2026-12-28

Initial public open-source release of **PingTodo** for macOS (Apple Silicon / macOS 13+).

### Added
- **Local-First Daily Markdown Todo Engine**:
  - Single-file standard GFM `<notes_dir>/todo-YYYY-MM-DD.md` persistence with lossless in-place line patching, atomic `.tmp` + `fsync` + `rename`, and SHA-256 self-write loop prevention.
  - Configurable logical day rollover (default `04:00`) and 3-day carryover triage modal (`split`, move to `icebox.md`, or `drop`).
- **1-Click Agent Connect (MCP + Hooks)**:
  - Native setup and clean disconnect for **Antigravity**, **Claude Code**, **Codex**, **Cursor**, **DSH (DeepSeek Harness)**, and **OpenCode** via JSON-RPC 2.0 stdio MCP (`pingtodo mcp`) and fail-open lifecycle hooks (`pingtodo hook`), with automatic `.pingtodo.bak` backups.
  - `pingtodo init` idempotent `AGENTS.md` injection and `@AGENTS.md` bridge for existing `CLAUDE.md` files.
- **Waiting-on-You Delivery Inbox**:
  - Automatically surfaces completed AI agent turns and deliverables (Antigravity brain artifacts & replies, Codex sessions, DSH `session_projcache`, read-only OpenCode `opencode.db`, and Agent Stop hook outputs) with color-coded agent + `@repo` badges and 1-click Open / Dismiss / Promote to Todo actions without polluting `todo.md`.
- **1-Click Return to Origin Session**:
  - Read-only local historical session discovery across Antigravity, Codex, Claude Code, DSH, and OpenCode to focus and jump back to the originating conversation.
- **Collapsible Multi-Worktree Git Radar**:
  - Hardened read-only probe (`git --no-optional-locks -c core.fsmonitor=false -c core.hooksPath=/dev/null`, `3s` hard timeout) with zero `.git/index.lock` contention and zero RCE risk.
  - Automatic discovery across main repositories, `.claude/worktrees/`, `.codex/worktrees/`, `.cursor/worktrees/`, `.dsh/worktrees/`, `.opencode/worktrees/`, `.vibe-kanban-workspaces/`, and external linked worktrees with dirty, unpushed, detached HEAD, and orphan detection plus 7-day stale branch auto-folding.
- **macOS Liquid Glass UI, Menu Bar & Companion Modes**:
  - Native macOS Liquid Glass desktop cockpit, menu bar traffic-light status capsule, and global `⌥⇧T` (`Alt+Shift+T`) popover window.
  - Isolated `--demo` sandbox mode and same-Wi-Fi `--lan` read-only mobile QR dashboard with ephemeral tokens and `$HOME` path redaction.
- **Daily Ops Digest Bar & Evening Ship Log**:
  - Read-only `<notes_dir>/YYYY-MM-DD.md` / `ops-daily.md` alert parser with 1-click promote to `P0`.
  - Deterministic local cross-repo `Ship Log` synthesis over the `[04:00, next 04:00)` logical day window, plus optional disabled-by-default AES-256-GCM E2EE snapshot webhook.
- **Reproducible macOS Packaging**:
  - Added `scripts/package-macos.sh` to build, ad-hoc sign, verify, package into a drag-to-Applications `.dmg`, generate `SHA256SUMS.txt`, and optionally install with `--install`.
  - Seamless first-launch config migration from legacy `~/.sidecar/config.json` to `~/.pingtodo/config.json` without deleting existing data.
