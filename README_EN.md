<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/pingtodo-logo-dark.svg">
    <img src="assets/pingtodo-logo-light.svg" alt="PingTodo" width="220">
  </picture>
</p>

<h1 align="center">PingTodo</h1>

<p align="center">
  <strong>Local-first macOS Todo &amp; Live Multi-Agent Cockpit for AI Coding Workflows</strong><br>
  Native Rust + Tauri v2 (<code>~5 MB</code>) · Pure Markdown Truth · Waiting-on-You Delivery Inbox · Multi-Worktree Radar · 100% MIT
</p>

<p align="center">
  <a href="https://github.com/aczure-ops/pingtodo/releases"><img src="https://img.shields.io/badge/Download_macOS-v0.1.0_(.dmg)-FF5E1A?style=flat-square&logo=apple&logoColor=white" alt="Download macOS .dmg"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-2EA043?style=flat-square" alt="MIT License"></a>
  <img src="https://img.shields.io/badge/Stack-Rust_%2B_Tauri_v2-111827?style=flat-square" alt="Rust + Tauri v2">
  <img src="https://img.shields.io/badge/Data-Pure_Markdown-0EA5E9?style=flat-square" alt="Pure Markdown">
  <img src="https://img.shields.io/badge/Privacy-Zero_Cloud_Login-6366F1?style=flat-square" alt="Zero Cloud Login">
</p>

<p align="center">
  <a href="#quick-install-macos">Quick Install</a> ·
  <a href="#what-it-solves">Highlights</a> ·
  <a href="#cli--architecture">CLI &amp; Architecture</a> ·
  <a href="#ping4u-open-source-family">Ping4U Family</a> ·
  <a href="README.md">中文文档</a>
</p>

---

## Preview

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshot-cockpit-dark.png">
    <img src="assets/screenshot-cockpit-light.png" alt="PingTodo macOS Cockpit: color-coded local Markdown todos, Waiting-on-You delivery inbox, daily ops alert callout, and collapsible multi-worktree status bar" width="100%">
  </picture>
</p>

<details>
<summary><b>More Views: Menu Bar Floating Popover (⌥⇧T) · Light &amp; Dark Native macOS Modes</b></summary>

<br>

<table>
  <tr>
    <td width="38%" align="center" valign="top">
      <b>Menu Bar Popover (Global Shortcut <code>⌥⇧T</code>)</b><br><br>
      <img src="assets/screenshot-popover.png" alt="PingTodo macOS Menu Bar Popover" width="320">
    </td>
    <td width="62%" align="center" valign="top">
      <b>Native macOS Light Mode Cockpit</b><br><br>
      <img src="assets/screenshot-cockpit-light.png" alt="PingTodo macOS Light Mode" width="100%">
    </td>
  </tr>
</table>

</details>

---

## Quick Install (macOS)

1. Download `PingTodo-v0.1.0-arm64.dmg` (`5.3 MB`) from **[GitHub Releases](https://github.com/aczure-ops/pingtodo/releases)**.
2. Open the `.dmg` and drag **`PingTodo.app`** into **`Applications`**.
3. **First launch note**: This community build is ad-hoc signed (not Apple notarized yet). If macOS Gatekeeper warns on first launch, run once in Terminal:

```bash
xattr -cr /Applications/PingTodo.app
```

4. Open **PingTodo** — you can try the isolated **Demo Mode** in 5 seconds without touching any real repo or file, or connect **Antigravity / Claude Code / Codex / Cursor / DSH / OpenCode** in one click.

---

## What It Solves

When you run multiple **Antigravity, Claude Code, Codex, Cursor, DSH, and OpenCode** sessions across several repositories and Git worktrees, the real bottleneck is keeping human oversight without breaking flow:

- **No hijacked terminals or SQLite lock-in**: Keep using your favorite terminal and editor. Every task lives in a clean daily `todo-YYYY-MM-DD.md` file with lossless single-line patching that preserves all your notes, headings, and blank lines.
- **Waiting-on-You Delivery Inbox**: Completed AI turns and local artifacts surface in a dedicated review inbox with automatic `@repo` detection — zero noise dumped into your daily todo list.
- **Return to Origin Session**: Automatically traces which historical conversation created or worked on a task and takes you back to that thread instead of spawning a blank chat.
- **Collapsible Multi-Worktree Git Radar**: Hardened read-only probe (`--no-optional-locks`, `core.fsmonitor=false`, 3s timeout) watches main repos and hidden `.claude/worktrees/`, `.codex/worktrees/`, `.cursor/worktrees/`, `.dsh/worktrees/`, and `.opencode/worktrees/` without fighting agents for `.git/index.lock`.
- **Solo Builder Essentials**: Global menu bar popover (`⌥⇧T`), 04:00 AM logical day rollover with 3-day carryover triage, one-click same-Wi-Fi mobile read-only QR dashboard, optional daily ops alert bar, and instant deterministic evening Ship Log.

### Native 6-Agent Support Matrix

| Tool | 1-Click Official Connect (Lossless Backup) | Waiting-on-You Inbox | Return to Origin Session | Hidden Worktrees |
| :--- | :--- | :--- | :--- | :---: |
| **Antigravity** | Official `mcp_config.json` | Read-only artifacts & finished replies | Focus desktop app & jump to conversation | ✅ |
| **Claude Code** | Official MCP + global Hooks | Real-time Stop hook + local sessions | Exact `claude --resume <id>` | ✅ `.claude/worktrees/` |
| **Codex** | Official MCP + global Hooks | Real-time hooks + session index | Exact `codex resume <id>` | ✅ `.codex/worktrees/` |
| **Cursor** | Global `mcp.json` + `hooks.json` | Real-time Stop hook | Focus Cursor on origin project | ✅ `.cursor/worktrees/` |
| **DSH**<sub> (DeepSeek Harness)</sub> | Lossless `@deepseek-ai/dsh-mcp-client` patch in `cordis.patch.yml` | Read-only `session_projcache` scan | Focus DeepSeek Harness desktop app | ✅ `.dsh/worktrees/` |
| **OpenCode** | Official local MCP in `opencode.json` | Read-only `opencode.db` query (zero lock contention) | Exact `opencode --session <id>` or desktop focus | ✅ `.opencode/worktrees/` |

### How PingTodo Compares

| Dimension | **PingTodo (Sidecar Cockpit)** | Heavy Agent Orchestrators<br><sub>Conductor / Vibe Kanban / Superset</sub> | Static Markdown Boards<br><sub>Obsidian Kanban / kanban-cli</sub> | Cloud Trackers<br><sub>Linear / Notion</sub> |
| :--- | :---: | :---: | :---: | :---: |
| **Terminal / IDE Hijacking** | ✅ Non-intrusive sidecar | ❌ Takes over PTY / sandboxes | ✅ Non-intrusive | ✅ Non-intrusive |
| **Source of Truth** | ✅ Daily pure GFM Markdown | ❌ SQLite black box | ✅ Local Markdown | ❌ Cloud database |
| **Hidden Worktree Git Radar** | ✅ Hardened read-only probe | ✅ Supported | ❌ Blind to Git/worktrees | ❌ Blind to local Git |
| **AI Delivery Inbox &amp; Return to Session** | ✅ Native across agents | ⚠️ Own managed sessions only | ❌ None | ❌ None |
| **Account-Free &amp; Footprint** | ✅ 100% local · `~5 MB` | ⚠️ Heavy / login required | ✅ Local | ❌ Cloud login required |

---

## CLI & Architecture

<details>
<summary><b>Expand: Built-in <code>pingtodo</code> CLI Reference &amp; Build from Source</b></summary>

<br>

### Build from Source

Requires macOS 13+, Rust 1.78+, and Node.js 20+.

```bash
git clone https://github.com/aczure-ops/pingtodo.git
cd pingtodo

# Build PingTodo.app, DMG, and SHA256SUMS.txt into dist-release/
./scripts/package-macos.sh

# Build and install directly to /Applications/PingTodo.app + ~/.local/bin/pingtodo
./scripts/package-macos.sh --install
```

### `pingtodo` CLI Commands

| Command | Description |
| :--- | :--- |
| `pingtodo list [--status pending\|doing\|done]` | List today's todos (supports `--json`) |
| `pingtodo add "<title>" [-p P0\|P1\|P2] [--repo <repo>]` | Atomically append a todo |
| `pingtodo doing <id_or_index>` | Mark in-progress (`[~]`) |
| `pingtodo done <id_or_index> [--commit HEAD]` | Complete (`[x]`) with optional Commit SHA |
| `pingtodo ship-log [--copy]` | Generate deterministic daily Ship Log across repos |
| `pingtodo init [--hooks claude,codex,cursor]` | Inject `AGENTS.md` (with automatic `@AGENTS.md` bridge for `CLAUDE.md`) |
| `pingtodo mcp` | Run standard stdio MCP Server |
| `pingtodo demo` | Create/cleanup isolated demo sandbox |

</details>

---

## Ping4U Open-Source Family

<!-- PING4U-FAMILY:START -->
| Project | Focus | Links |
| :--- | :--- | :--- |
| **Ping4U** | Open-source AI subscription pricing, API relay multiplier & Prompt Cache monitor, IP purity & anti-ban toolkit | [l0vest0rm/ping4u](https://github.com/l0vest0rm/ping4u) · [ping4u.cc](https://ping4u.cc/) |
| **PingTodo** | Local-first macOS Todo & live multi-agent / multi-worktree cockpit (Rust + Tauri v2) (this repo) | [aczure-ops/pingtodo](https://github.com/aczure-ops/pingtodo) |
| **MCPRuntime** | Pure C23 single-process macOS MCP gateway letting ChatGPT / Gemini web & mobile safely operate your Mac | `Coming Soon` |
| **global-ai-pricing-radar** | Regional official pricing tracker across major AI subscriptions | [l0vest0rm/global-ai-pricing-radar](https://github.com/l0vest0rm/global-ai-pricing-radar) |
| **ai-api-relay-benchmark** | Transparency, multiplier & Prompt Cache benchmarks for LLM API relays | [l0vest0rm/ai-api-relay-benchmark](https://github.com/l0vest0rm/ai-api-relay-benchmark) |
<!-- PING4U-FAMILY:END -->

---

## Contributing &amp; License

- Issues and PRs are welcome! See [CONTRIBUTING.md](CONTRIBUTING.md) and [CHANGELOG.md](CHANGELOG.md).
- Released under the **[MIT License](LICENSE)**.
