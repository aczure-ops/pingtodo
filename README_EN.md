<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/pingtodo-logo-dark.svg">
    <img src="assets/pingtodo-logo-light.svg" alt="PingTodo" width="240">
  </picture>
</p>

<h1 align="center">PingTodo</h1>

<p align="center">
  <strong>Local-first Markdown Todo + Live Multi-Agent &amp; Multi-Worktree Cockpit for macOS</strong><br>
  Built in Rust + Tauri v2 · <code>&lt; 5 MB</code> · Zero Cloud Login · Zero SQLite Lock-in · 100% MIT Open Source
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-2EA043?style=flat-square" alt="MIT License"></a>
  <a href="https://github.com/aczure-ops/pingtodo/releases"><img src="https://img.shields.io/badge/macOS-13%2B_Apple_Silicon-111827?style=flat-square&logo=apple" alt="macOS 13+"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Stack-Rust_%2B_Tauri_v2-DEA584?style=flat-square" alt="Rust + Tauri v2"></a>
  <img src="https://img.shields.io/badge/Data-Pure_GFM_Markdown-0EA5E9?style=flat-square" alt="Pure GFM Markdown">
  <img src="https://img.shields.io/badge/Telemetry-Zero_Cloud_Login-6366F1?style=flat-square" alt="Zero Cloud Login">
</p>

<p align="center">
  <a href="https://github.com/aczure-ops/pingtodo/releases">Download macOS .dmg</a> ·
  <a href="#installation--build-from-source">Build from Source</a> ·
  <a href="#pingtodo-cli-quick-reference">CLI Reference</a> ·
  <a href="#ping4u-open-source-family--community">Ping4U Family</a> ·
  <a href="README.md">中文文档</a>
</p>

---

## Why PingTodo?

When you run **Antigravity, Claude Code, Codex, and Cursor** in parallel across multiple repositories and Git worktrees, the bottleneck quickly shifts from code generation to situational awareness:

- Finished agent turns and generated artifacts get buried behind terminal tabs while waiting for your review.
- Hidden worktrees under `.claude/worktrees/` or `.codex/worktrees/` accumulate dirty edits, unpushed commits, or detached orphan worktrees.
- Heavy agent orchestrators hijack your terminal PTY or lock your task history inside proprietary databases and cloud accounts.

**PingTodo is a lightweight local sidecar built on plain-text sovereignty**: it never wraps your terminal, never runs Git write operations, and never requires a cloud account. Your daily tasks live in standard GFM Markdown while your live agent inbox and multi-worktree radar stay one shortcut away in the macOS menu bar.

---

## Key Features (v0.1.0)

### 1. Single-File Standard GFM `todo-YYYY-MM-DD.md`
- **Plain-text single source of truth**: Daily tasks live in `<notes_dir>/todo-YYYY-MM-DD.md` (with `icebox.md` for parked items) — zero SQLite, zero vendor lock-in, 100% editable in Obsidian, VS Code, or any editor.
- **Lossless in-place line patching**: Toggling status or attaching a commit SHA patches only the target line using atomic `.tmp` + `fsync` + `rename` and a SHA-256 self-write guard, preserving your headings, freeform notes, tables, comments, and blank lines byte-for-byte.
- **`04:00` logical day rollover & 3-day carryover triage**: Late-night work between `00:00–03:59` stays in yesterday's slice. Tasks carried over 3 consecutive days enter a triage gate prompting you to split them, move them to `icebox.md`, or drop them.

### 2. 1-Click Agent Connect (MCP + Hooks)
- Official protocol integration for **Antigravity**, **Claude Code**, **Codex**, and **Cursor**:
  - Registers a standard JSON-RPC 2.0 stdio **MCP server** (`pingtodo mcp`) and fail-open lifecycle **Hooks** (`pingtodo hook`).
  - Automatically backs up existing user configs (`.pingtodo.bak`) before atomic updates, with clean 1-click disconnect.
  - `pingtodo init` idempotently writes `AGENTS.md` and injects `@AGENTS.md` at the top of any existing `CLAUDE.md` so Claude Code never shadows repository rules.

### 3. Waiting-on-You Delivery Inbox
- Automatically surfaces finished AI turns and deliverables (Antigravity brain artifacts, recent Codex sessions, and Agent Stop hook outputs) with `@repo` badges, elapsed wait time, and concise summaries.
- **Zero `todo.md` pollution**: Review deliveries in a dedicated inbox with 1-click **Open / Dismiss / Promote to Todo** actions instead of cluttering your daily task list.

### 4. 1-Click Return to Origin Session
- Read-only local historical session tracing across **Antigravity**, **Codex**, and **Claude Code** links tasks and deliveries back to their originating conversations.
- Clicking into a task focuses the right agent and returns you straight to the originating session instead of opening an empty chat.

### 5. Collapsible Multi-Worktree Git Radar
- **Hardened read-only probe**: Every Git check runs with `git --no-optional-locks -c core.fsmonitor=false -c core.hooksPath=/dev/null` and a hard `3s` timeout — zero `.git/index.lock` contention and zero RCE risk from untrusted repo hooks or fsmonitor configs.
- **Cross-tool discovery**: Finds main repos, `.claude/worktrees/`, `.codex/worktrees/`, `.vibe-kanban-workspaces/`, and linked external worktrees; highlights dirty files, unpushed commits, detached HEADs, and orphan worktrees while auto-folding stale (>7 days) branches.

### 6. Apple macOS Liquid Glass UI · Menu Bar Popover · `--demo` · LAN Read-Only View
- **Native macOS Liquid Glass interface**: Translucent desktop cockpit + menu bar traffic-light status capsule + global shortcut `⌥⇧T` (`Alt+Shift+T`) for instant popover access.
- **`--demo` sandbox**: Try the full multi-agent, multi-worktree workflow in an isolated temp directory without touching real repos or configs.
- **Same-Wi-Fi mobile read-only view (`--lan`)**: Generates an ephemeral random-token QR code with TTL so you can check progress from your phone on the same Wi-Fi (with `$HOME` paths automatically redacted).

### 7. Optional Daily Ops Digest Bar & Deterministic Evening Ship Log
- **Daily Ops Digest Bar**: Read-only watcher for `<notes_dir>/YYYY-MM-DD.md` or `ops-daily.md` extracting `[!CRITICAL]` / `[!WARNING]` alerts and status bullets with 1-click promote to `P0` (completely hidden when absent).
- **Evening Ship Log**: Deterministic local aggregation of cross-repo Git commits and completed todos across the `[04:00, next 04:00)` logical day window — zero cloud LLM API keys required.
- **Optional AES-256-GCM E2EE Snapshot Webhook** (off by default): Push end-to-end encrypted read-only status snapshots to your own HTTPS endpoint when desired.

---

## Installation & Build from Source

### Option 1: Download `.dmg` from GitHub Releases (Recommended)

1. Download the latest `PingTodo-v0.1.0-arm64.dmg` (and `SHA256SUMS.txt`) from **[GitHub Releases](https://github.com/aczure-ops/pingtodo/releases)**.
2. Open the `.dmg` and drag **`PingTodo.app`** into **`Applications`**.
3. Launch **PingTodo** to connect your coding agents and install the embedded `pingtodo` CLI.

> [!NOTE]
> Community release builds are ad-hoc signed with macOS `codesign` (not Apple-notarized). If macOS Gatekeeper warns on first launch, run:
> ```bash
> xattr -cr /Applications/PingTodo.app
> ```
> To expose the embedded CLI manually if you skipped in-app installation:
> ```bash
> mkdir -p ~/.local/bin
> ln -sfn /Applications/PingTodo.app/Contents/MacOS/pingtodo ~/.local/bin/pingtodo
> ```

### Option 2: Build & Install from Source (Apple Silicon macOS)

Prerequisites: **macOS 13+**, **Rust 1.78+** (`rustup`), **Node.js 20+** (`npm`), plus built-in `/usr/bin/codesign` and `/usr/bin/hdiutil`.

```bash
git clone https://github.com/aczure-ops/pingtodo.git
cd pingtodo

# Build PingTodo.app, PingTodo-v0.1.0-arm64.dmg, and SHA256SUMS.txt under dist-release/
./scripts/package-macos.sh

# Build, install to /Applications/PingTodo.app, and symlink ~/.local/bin/pingtodo
./scripts/package-macos.sh --install
```

> **Seamless migration from `~/.sidecar/`**: If `~/.pingtodo/config.json` does not exist on first launch while a legacy `~/.sidecar/config.json` is present, PingTodo atomically copies your configuration without modifying or deleting the legacy directory.

---

## `pingtodo` CLI Quick Reference

`pingtodo` is an embedded single-binary Rust CLI. When the desktop app is running, it communicates over `~/.pingtodo/pingtodo.sock` for sub-second UI sync; when offline, it transparently falls back to POSIX `flock` direct atomic Markdown writes.

Global flags: `--json`, `--notes-dir <PATH>`, `--verbose`. Exit codes: `0` ok, `2` invalid args, `3` task not found, `4` concurrent modification, `5` not initialized, `6` Git context/timeout error, `7` desktop daemon required.

| Command | Description |
| :--- | :--- |
| `pingtodo init [--global] [--hooks claude,codex,cursor] [--dry-run] [--uninstall]` | Idempotently inject `AGENTS.md`, `@AGENTS.md` into existing `CLAUDE.md`, and optional hooks |
| `pingtodo list [--date YYYY-MM-DD] [--status pending\|doing\|done\|dropped\|all] [--priority P0\|P1\|P2]` | List todos for the current logical day (`04:00` rollover) |
| `pingtodo add "<title>" [-p P0\|P1\|P2] [--repo repo/branch \| --auto-repo] [--tag <tag>]` | Atomically append a todo to today's Markdown file |
| `pingtodo doing <id_or_index> [--branch repo/branch]` | Mark a task in-progress (`- [~]`) and bind the active worktree branch |
| `pingtodo done <id_or_index> [--commit HEAD\|<sha>] [--note "<summary>"]` | Mark a task completed (`- [x]`) with optional commit SHA and sub-note |
| `pingtodo ship-log [--date YYYY-MM-DD] [--author <email>] [--format md\|json] [--copy]` | Synthesize the deterministic evening Ship Log for the logical day window |
| `pingtodo mcp` | Start the JSON-RPC 2.0 stdio MCP server |
| `pingtodo hook --agent <claude\|codex\|cursor> --event <prompt\|tool\|stop>` | Fail-open lifecycle hook endpoint for coding agents |
| `pingtodo demo [--dir <path>] [--cleanup]` | Create or clean up an isolated `--demo` sandbox |
| `pingtodo lan --enable [--port <port>] [--ttl <minutes>]` / `--status` / `--disable` | Control the same-Wi-Fi read-only QR dashboard (requires running desktop app) |

---

## Privacy & Security Principles

- **Zero outbound telemetry by default**: All task storage, Git probing, historical session tracing, and Ship Log generation happen 100% locally and work offline.
- **Strictly read-only Git inspection**: PingTodo never runs `git merge`, `rebase`, `reset`, `clean`, `commit`, or `push`.
- **Pure MIT open source**: No proprietary modules, no license checks, and no cloud account requirements.

---

## Ping4U Open-Source Family & Community

PingTodo is part of the **[Ping4U](https://ping4u.cc/)** open-source developer tool family:

| Project | Focus | Repository / Link |
| :--- | :--- | :--- |
| **Ping4U** | Transparent AI subscription pricing, API relay multiplier & Prompt Cache monitoring, IP purity diagnostics & anti-ban error lookup | [l0vest0rm/ping4u](https://github.com/l0vest0rm/ping4u) · [ping4u.cc](https://ping4u.cc/) |
| **PingTodo** | Local-first Markdown Todo + live multi-agent & multi-worktree cockpit for macOS (this repo) | [aczure-ops/pingtodo](https://github.com/aczure-ops/pingtodo) |
| **global-ai-pricing-radar** | Global official AI subscription & regional pricing tracker | [l0vest0rm/global-ai-pricing-radar](https://github.com/l0vest0rm/global-ai-pricing-radar) |
| **ai-api-relay-benchmark** | Open API relay transparency, multiplier & Prompt Cache benchmark | [l0vest0rm/ai-api-relay-benchmark](https://github.com/l0vest0rm/ai-api-relay-benchmark) |

### Community Acknowledgment

- Special thanks to the **[LINUX DO](https://linux.do/)** community for its open-source culture, practical feedback, and real-world testing from indie developers.

---

## Contributing & License

- Issues and pull requests are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md) and [CHANGELOG.md](CHANGELOG.md).
- Released under the **[MIT License](LICENSE)**.
