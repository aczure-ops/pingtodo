<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/pingtodo-logo-dark.svg">
    <img src="assets/pingtodo-logo-light.svg" alt="PingTodo" width="220">
  </picture>
</p>

<h1 align="center">PingTodo</h1>

<p align="center">
  <strong>Stop losing your focus across parallel AI coding sessions.</strong><br>
  A <code>~5 MB</code> native <b>macOS &amp; Windows 10/11</b> sidecar cockpit built to fight <b>attention dilution</b> when running multiple AI agents.<br>
  Pure Daily Markdown · Waiting-on-You Delivery Inbox · 1-Click Return to Origin Session · Collapsible Multi-Worktree Radar
</p>

<p align="center">
  <a href="https://github.com/aczure-ops/pingtodo/releases"><img src="https://img.shields.io/badge/Download_macOS-v0.1.0_(.dmg)-FF5E1A?style=flat-square&logo=apple&logoColor=white" alt="Download macOS .dmg"></a>
  <a href="https://github.com/aczure-ops/pingtodo/releases"><img src="https://img.shields.io/badge/Download_Windows-v0.1.0_(.exe)-0078D6?style=flat-square&logo=windows&logoColor=white" alt="Download Windows .exe"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-2EA043?style=flat-square" alt="MIT License"></a>
  <img src="https://img.shields.io/badge/Stack-Rust_%2B_Tauri_v2-111827?style=flat-square" alt="Rust + Tauri v2">
  <img src="https://img.shields.io/badge/Data-Pure_Markdown-0EA5E9?style=flat-square" alt="Pure Markdown">
  <img src="https://img.shields.io/badge/Privacy-Zero_Cloud_Login-6366F1?style=flat-square" alt="Zero Cloud Login">
</p>

<p align="center">
  <a href="#why-pingtodo-fighting-attention-dilution">Why PingTodo</a> ·
  <a href="#four-real-world-scenarios">Real Scenarios</a> ·
  <a href="#quick-install-macos-and-windows">Quick Install</a> ·
  <a href="#native-6-agent-support-matrix">6 Supported Agents</a> ·
  <a href="#cli--architecture">CLI &amp; Architecture</a> ·
  <a href="README.md">中文文档</a>
</p>

---

## Why PingTodo: Fighting Attention Dilution

When you run 4–5 parallel AI coding agents at once — Antigravity drafting a spec, Claude Code refactoring a service, Codex running fixes, DSH or OpenCode debugging another repo — the real bottleneck is no longer code generation. It is **attention dilution**:

- **Compulsive `⌘Tab` / `Alt+Tab` babysitting**: Constantly flipping between windows every two minutes to check which agent finished or got stuck waiting for input.
- **Context amnesia**: Coming back to a todo item hours later, unable to remember which app or conversation thread owns it, and wasting minutes rebuilding context in a blank chat.
- **End-of-day Git anxiety**: Wondering which hidden worktree (`.claude/worktrees/`, `.codex/worktrees/`, `.dsh/worktrees/`, `.opencode/worktrees/`) still has uncommitted edits or unpushed commits.

**PingTodo is a non-intrusive macOS &amp; Windows sidecar designed to pull your attention back into one calm surface.** Keep using the terminals and IDEs you already love — PingTodo stays quietly in your macOS menu bar or Windows system tray, collects only the signals that need your decision, and folds everything else out of the way.

---

## Preview

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshot-cockpit-dark.png">
    <img src="assets/screenshot-cockpit-light.png" alt="PingTodo macOS Cockpit: color-coded local Markdown todos, Waiting-on-You delivery inbox, daily ops alert callout, and collapsible multi-worktree status bar" width="100%">
  </picture>
</p>

<details>
<summary><b>More Views: Tray Floating Popover (macOS ⌥⇧T · Windows Ctrl+Shift+T) · Light &amp; Dark Modes</b></summary>

<br>

<table>
  <tr>
    <td width="38%" align="center" valign="top">
      <b>Tray Popover (<code>⌥⇧T</code> / <code>Ctrl+Shift+T</code>)</b><br><br>
      <img src="assets/screenshot-popover.png" alt="PingTodo Tray Popover" width="320">
    </td>
    <td width="62%" align="center" valign="top">
      <b>Light Mode Cockpit (Follows System Theme)</b><br><br>
      <img src="assets/screenshot-cockpit-light.png" alt="PingTodo Light Mode" width="100%">
    </td>
  </tr>
</table>

</details>

---

## Four Real-World Scenarios

### 1. Dispatch 4 parallel agents — stop babysitting them every 2 minutes
Hand work off to Antigravity, Claude Code, Codex, DSH, or OpenCode and stay focused on what is right in front of you. Whenever a background turn finishes a deliverable or stalls waiting for your decision, it lands in the right-hand **Waiting-on-You Inbox** with its detected `@repo` badge and key takeaway — never interrupting you with noisy popups and never polluting your formal todo list. Batch-review on your own schedule: jump back, promote to todo, or dismiss.

### 2. Pick up a task hours later and return to the exact origin thread in 1 click
Instead of hunting across five chat sidebars to remember where you discussed a bug, PingTodo traces each todo back to the local conversation that worked on it (strictly scoped to agents you authorized). Click **Return to Session** to resume directly (`claude --resume`, `codex resume`, `opencode --session`, or focus Antigravity / DSH) instead of spawning a blank chat.

### 3. Code, product, ops alerts, and launches — unified in one plain Markdown file
Solo builders do not just ship code; they triage production alerts, track launches, and write notes in the same hour. Everything lives in a clean daily `todo-YYYY-MM-DD.md` (with `04:00` AM rollover and gentle 3-day carryover triage) using lossless single-line patching so Obsidian and VS Code stay in millisecond sync without ever breaking your formatting. Optional daily ops alerts surface cleanly on the side and promote to `P0` in one click.

### 4. Close your laptop in 10 seconds knowing zero worktrees were left dirty
Hidden agent worktrees stay collapsed in a compact traffic-light footer all day so they never steal visual space. Before wrapping up, expand **Abnormal Only** (hardened read-only Git probe, zero `.git/index.lock` contention) to verify every repo is clean and pushed, then click **Ship Log** to copy a deterministic summary of today's completed tasks and real cross-repo commits.

> Need a 2-second capture without leaving your editor? Hit `⌥⇧T` (macOS) or `Ctrl+Shift+T` (Windows, customizable in Settings) for the tray popover, or spin up a same-Wi-Fi read-only QR dashboard on a spare phone/iPad at the corner of your desk.

---

## Quick Install: macOS and Windows

### macOS (Apple Silicon · macOS 13+)

1. Download `PingTodo-v0.1.0-arm64.dmg` (`5.3 MB`) from **[GitHub Releases](https://github.com/aczure-ops/pingtodo/releases)**.
2. Open the `.dmg` and drag **`PingTodo.app`** into **`Applications`**.
3. **First launch note**: This community build is ad-hoc signed (not Apple notarized yet). If macOS Gatekeeper warns on first launch, run once in Terminal:

```bash
xattr -cr /Applications/PingTodo.app
```

4. Open **PingTodo** — try the isolated **Demo Mode** in 5 seconds without touching any real repo, or connect **Antigravity / Claude Code / Codex / Cursor / DSH / OpenCode** in one click (automatic `.pingtodo.bak` backups before any config edit).

### Windows 10 / 11 (x64)

1. Download **`PingTodo-v0.1.0-windows-x64-setup.exe`** from **[GitHub Releases](https://github.com/aczure-ops/pingtodo/releases)** (current-user NSIS installer with Simplified Chinese &amp; English UI, bundled `pingtodo.exe` CLI, and automatic WebView2 bootstrapper; a standalone `pingtodo-cli-v0.1.0-windows-x64.zip` is also published alongside it).
2. **Windows SmartScreen note**: Community builds are not EV code-signed yet. If Windows Defender SmartScreen shows *"Windows protected your PC"*, click **More info → Run anyway** (you can verify integrity against `SHA256SUMS.txt` on the release page).
3. Launch **PingTodo** from the system tray or press **`Ctrl+Shift+T`** (customizable in Settings) to toggle the floating popover above the taskbar; CLI agents resume cleanly in **Windows Terminal (`wt.exe`)** or PowerShell.
4. **Windows-native hardening built in**:
   - **Git shim penetration**: Resolves `Git\cmd\git.exe` and `scoop\shims\git.exe` directly to the real `mingw64\bin\git.exe` so high-frequency read-only probes never leave suspended shim orphan processes.
   - **Zero console flash**: Background Git probes, session scans, and UTF-8 clipboard operations run with `CREATE_NO_WINDOW`.
   - **Token-authenticated loopback IPC**: Local CLI / MCP calls sync live with the desktop app over `127.0.0.1` + a random 256-bit token (`~/.pingtodo/ipc-endpoint.json`).

---

## Native 6-Agent Support Matrix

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

## How Zero-Intrusion Real-Time Sync Works

**No hijacked terminals, no screen capture, and zero cloud uploads — everything runs locally on your Mac or Windows PC:**

```mermaid
flowchart LR
  A["Obsidian / VS Code editing todo.md"] -->|"FS watch + SHA-256 guard"| E["PingTodo Local Engine (Rust)"]
  B["6 AI Agents (MCP / Hooks / Read-Only Sessions)"] -->|"Local IPC + mtime fingerprint"| E
  C["Repos & Hidden Worktrees (.git/HEAD, index)"] -->|"Hardened read-only probe"| E
  E -->|"Exclusive lock + single-line patch"| F["todo-YYYY-MM-DD.md"]
  E -->|"Live event push"| G["Cockpit · Tray · Same-Wi-Fi SSE"]
```

- **Bidirectional Markdown Sync (Lossless & Conflict-Free)**: UI clicks, Obsidian/VS Code saves, and agent `pingtodo mcp` / CLI calls (via `~/.pingtodo/pingtodo.sock` on macOS or token-authenticated `127.0.0.1` loopback IPC on Windows) all pass through one **OS exclusive file lock + single-line lossless patcher + atomic rename**, with a **SHA-256 self-write guard** to prevent feedback loops.
- **Waiting-on-You Delivery Capture (Push + Lightweight Fingerprint)**: Claude Code, Codex, and Cursor push stop events over local IPC; Antigravity, DSH, and OpenCode are checked via lightweight `mtime + size` directory/`opencode.db-wal` fingerprints — **zero file contents are read unless something actually changed**.
- **Lock-Free Multi-Worktree Radar**: Watches lightweight `.git/HEAD` and `index` metadata changes and runs hardened read-only `git status` (`--no-optional-locks`, `core.fsmonitor=false`, `3s` timeout; on Windows penetrates Git/Scoop shims to `mingw64\bin\git.exe` with `CREATE_NO_WINDOW`), pushing debounced diffs without ever colliding with active agents on `.git/index.lock`.
- **Same-Wi-Fi Mobile View (Read-Only SSE)**: Streams live state over Server-Sent Events to any phone browser on your LAN with zero write endpoints exposed.

---

## CLI & Architecture

<details>
<summary><b>Expand: Built-in <code>pingtodo</code> CLI Reference &amp; Build from Source</b></summary>

<br>

### Build from Source

#### macOS (Apple Silicon / Intel)

Requires macOS 13+, Rust 1.78+, and Node.js 20+.

```bash
git clone https://github.com/aczure-ops/pingtodo.git
cd pingtodo

# Build PingTodo.app, DMG, and SHA256SUMS.txt into dist-release/
./scripts/package-macos.sh

# Build and install directly to /Applications/PingTodo.app + ~/.local/bin/pingtodo
./scripts/package-macos.sh --install
```

#### Windows 10 / 11 (x64)

Requires Windows 10/11, MSVC Build Tools, WebView2 Runtime, Rust 1.78+, and Node.js 20+.

```powershell
git clone https://github.com/aczure-ops/pingtodo.git
cd pingtodo

# Build frontend, pingtodo.exe, NSIS setup .exe, CLI zip, and SHA256SUMS into dist-release\
.\scripts\package-windows.ps1

# Build, install pingtodo.exe to %USERPROFILE%\.local\bin, and launch the NSIS installer
.\scripts\package-windows.ps1 -Install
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

PingTodo is part of **[Ping4U AI Labs](https://ping4u.cc/lab)** — Ping4U's open-source & zero-backend diagnostic toolkit showcase:

<!-- PING4U-FAMILY:START -->
| Project | Focus | Links |
| :--- | :--- | :--- |
| **Ping4U** | Open-source AI subscription pricing, API relay multiplier & Prompt Cache monitor, IP purity & anti-ban toolkit | [l0vest0rm/ping4u](https://github.com/l0vest0rm/ping4u) · [AI Labs (ping4u.cc/lab)](https://ping4u.cc/lab) |
| **PingTodo** | Local-first macOS Todo & live multi-agent / multi-worktree cockpit (Rust + Tauri v2) (this repo) | [aczure-ops/pingtodo](https://github.com/aczure-ops/pingtodo) |
| **mcpd (mcp-server)** | Pure C23 single-process macOS MCP gateway letting ChatGPT / Gemini web & mobile safely operate your Mac | [l0vest0rm/mcp-server](https://github.com/l0vest0rm/mcp-server) |
| **ai-split-tunnel-and-antiban-kit** | Two-tier AI split-tunnel rulesets (Clash / Surge / Sing-box), terminal IP guard & 58+ error-code lookup | [l0vest0rm/ai-split-tunnel-and-antiban-kit](https://github.com/l0vest0rm/ai-split-tunnel-and-antiban-kit) |
| **global-ai-pricing-radar** | Regional official pricing tracker across major AI subscriptions | [l0vest0rm/global-ai-pricing-radar](https://github.com/l0vest0rm/global-ai-pricing-radar) |
| **ai-api-relay-benchmark** | Transparency, multiplier & Prompt Cache benchmarks for LLM API relays | [l0vest0rm/ai-api-relay-benchmark](https://github.com/l0vest0rm/ai-api-relay-benchmark) |
<!-- PING4U-FAMILY:END -->

---

## Contributing &amp; License

- Issues and PRs are welcome! See [CONTRIBUTING.md](CONTRIBUTING.md) and [CHANGELOG.md](CHANGELOG.md).
- Released under the **[MIT License](LICENSE)**.
