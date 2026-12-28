<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/pingtodo-logo-dark.svg">
    <img src="assets/pingtodo-logo-light.svg" alt="PingTodo" width="240">
  </picture>
</p>

<h1 align="center">PingTodo</h1>

<p align="center">
  <strong>面向 macOS 开发者的本地优先 Markdown Todo + 多 Agent 实时交付与多 Worktree 态势控制台</strong><br>
  Rust + Tauri v2 原生构建 · 体积 <code>&lt; 5 MB</code> · 零云端登录 · 零 SQLite 锁定 · 100% MIT 开源
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-2EA043?style=flat-square" alt="MIT License"></a>
  <a href="https://github.com/aczure-ops/pingtodo/releases"><img src="https://img.shields.io/badge/macOS-13%2B_Apple_Silicon-111827?style=flat-square&logo=apple" alt="macOS 13+"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Stack-Rust_%2B_Tauri_v2-DEA584?style=flat-square" alt="Rust + Tauri v2"></a>
  <img src="https://img.shields.io/badge/Data-Pure_GFM_Markdown-0EA5E9?style=flat-square" alt="Pure GFM Markdown">
  <img src="https://img.shields.io/badge/Telemetry-Zero_Cloud_Login-6366F1?style=flat-square" alt="Zero Cloud Login">
</p>

<p align="center">
  <a href="https://github.com/aczure-ops/pingtodo/releases">下载 macOS 安装包 (.dmg)</a> ·
  <a href="#快速安装与构建">从源码构建</a> ·
  <a href="#pingtodo-cli-命令速查">CLI 速查</a> ·
  <a href="#ping4u-开源生态与社区致谢">Ping4U 生态</a> ·
  <a href="README_EN.md">English</a>
</p>

---

## 为什么做 PingTodo？

当你同时驱动 **Antigravity、Claude Code、Codex、Cursor** 在多个仓库与 Git Worktree 并行干活时，最常见的问题不是“模型写不出来”，而是：

- 终端与 IDE 窗口开了一排，某个 Agent 跑完交付了文档或代码，却被埋在后台半天没验收；
- 隐藏在 `.claude/worktrees/`、`.codex/worktrees/` 里的工作树改了代码忘了 Commit、提交了忘了 Push，或者残留了孤儿 Worktree；
- 传统任务看板强绑云端账号或私有数据库（SQLite / 多文件碎片），无法用 Obsidian / VS Code 直接编辑，还动辄要求接管你的终端 PTY。

**PingTodo 坚持「轻量旁路（Sidecar）+ 本地纯文本主权」**：不劫持你的终端、不托管你的 Agent 进程、不上传任何源码或笔记，把多 Agent 交付收件箱、多 Worktree 只读雷达与按日单文件 Markdown Todo 收敛进一个常驻 macOS 菜单栏的原生 Liquid Glass 工作台。

---

## 核心特性（v0.1.0）

### 1. 按日单文件标准 GFM Markdown（行级无损读写）
- **纯文本唯一真源**：所有待办直接落盘为 `<notes_dir>/todo-YYYY-MM-DD.md`（配合冷冻归档池 `icebox.md`），零 SQLite、零云端同步锁，随时可用 Obsidian、VS Code 或任意编辑器手改。
- **行级原地无损补丁（In-place Line Patch）**：勾选、标为进行中或绑定 Commit 时仅精确替换对应单行，配合同目录 `.tmp` + `fsync` + 原子 `rename` 与 SHA-256 自写防回环校验，**100% 保留你手写的标题、自由段落、表格、注释与空行**。
- **凌晨 `04:00` 逻辑日切分 + 3 日断舍离**：默认将 `00:00–03:59` 的深夜工作归入前一日切片，不打断熬夜心流；连续结转满 3 天的待办自动进入「断舍离待决区」，引导拆解子步骤、移入 `icebox.md` 或果断划掉。

### 2. 一键接入主流 Coding Agent（MCP + Hooks）
- 内置官方协议一键接入面板，原生支持 **Antigravity**、**Claude Code**、**Codex** 与 **Cursor**：
  - 自动注册标准 JSON-RPC 2.0 stdio **MCP Server**（`pingtodo mcp`）与 fail-open 生命周期 **Hooks**（`pingtodo hook`）；
  - 修改任何用户配置文件前自动备份为 `.pingtodo.bak` 并原子写入，支持随时一键干净断开；
  - `pingtodo init` 幂等注入项目级 `AGENTS.md` 协作约定；若仓库已存在 `CLAUDE.md`，自动在其首部无损注入 `@AGENTS.md` 桥接，避免 Claude Code 忽略同级 `AGENTS.md`。

### 3. 「待你验收（Waiting on You）」交付收件箱
- 自动汇聚后台已完成的 AI 回合与本地交付物（Antigravity 产物、Codex 近期会话、Agent Stop Hook 产出），带 `@repo` 仓库徽标、相对等待时长与精简摘要。
- **零污染 `todo.md`**：交付物先进入独立收件箱，由你一键选择 **「去看看 / 已处理 / 转入待办」**，绝不往你的每日待办列表里倾倒噪音。

### 4. 一键回到原会话（「哪儿来的回哪儿去」）
- 纯只读扫描 Antigravity、Codex、Claude Code 的本地历史会话索引，自动为待办与交付物追溯来源会话。
- 点击处理时直接聚焦并回到**对应的原始对话上下文**，而不是盲目新建一个空白聊天窗口。

### 5. 可折叠多 Worktree Git 态势雷达（硬化只读探针）
- **零抢锁、零 RCE 风险**：所有后台探测强制使用 `git --no-optional-locks -c core.fsmonitor=false -c core.hooksPath=/dev/null` 并设 `3s` 硬超时，绝不与并行 Agent 抢 `.git/index.lock`，绝不执行任何 Git 写操作或恶意仓库 Hook。
- **跨工具全穿透**：自动识别主仓库、`.claude/worktrees/`、`.codex/worktrees/`、`.vibe-kanban-workspaces/` 与外部 Linked Worktree，实时暴露脏文件（Dirty）、未推送提交（Unpushed）、Detached HEAD 与孤儿 Worktree；超过 7 天无变动的旧分支自动折叠减噪。

### 6. Apple macOS Liquid Glass 界面 · 菜单栏常驻 · `--demo` 沙盒 · 同 Wi-Fi 手机看盘
- **Apple macOS Liquid Glass 视觉语言**：原生半透毛玻璃桌面主控制台 + 顶部菜单栏红绿灯状态胶囊 + 全局快捷键 `⌥⇧T`（`Alt+Shift+T`）秒呼出迷你悬浮窗。
- **`--demo` 隔离沙盒**：零配置体验完整多 Agent、多 Worktree 与待办流转，不触碰真实配置与仓库。
- **同局域网手机只读监工（`--lan`）**：生成带一次性随机 Token 与自动过期时间（TTL）的局域网二维码，手机扫码即可在同 Wi-Fi 下实时只读查看任务与仓库状态，自动脱敏本机 `$HOME` 路径。

### 7. 可选每日运营日报栏 & 晚间确定性 Ship Log
- **每日运营日报栏**：100% 只读监听 `<notes_dir>/YYYY-MM-DD.md` 或 `ops-daily.md` 中的 `[!CRITICAL]` / `[!WARNING]` 告警与大盘灯号，支持一键将线上异常提升为今日 `P0` 待办；文件不存在时自动隐藏（零占位）。
- **晚间 Ship Log**：按 `[当日 04:00, 次日 04:00)` 逻辑日窗口纯本地确定性聚合跨仓 Git Commits 与已完成待办，1 秒生成可直接复用的日报 / Build-in-Public 摘要，零云端 API Token 消耗。
- **开放式 AES-256-GCM 加密快照 Webhook**（默认关闭）：可按需将本地端到端加密后的只读状态快照推送至你自建的 HTTPS 端点。

---

## 快速安装与构建

### 方式一：下载 GitHub Releases 预编译 `.dmg`（推荐）

1. 前往 **[Releases 页面](https://github.com/aczure-ops/pingtodo/releases)** 下载最新版 `PingTodo-v0.1.0-arm64.dmg`（可结合 `SHA256SUMS.txt` 校验完整性）。
2. 双击打开 `.dmg`，将 **`PingTodo.app`** 拖入 **`Applications`** 文件夹。
3. 首次启动打开 PingTodo，按照引导一键连接已安装的 Coding Agent 并安装 `pingtodo` CLI（或手动执行下方软链命令）。

> [!NOTE]
> 社区开源预编译版默认使用 macOS Ad-hoc 签名（未经过 Apple Developer 付费公证）。若首次打开时 macOS Gatekeeper 提示无法验证开发者，请在终端执行一次：
> ```bash
> xattr -cr /Applications/PingTodo.app
> ```
> 如需将内置 CLI 加入命令行环境（若尚未通过应用内一键安装）：
> ```bash
> mkdir -p ~/.local/bin
> ln -sfn /Applications/PingTodo.app/Contents/MacOS/pingtodo ~/.local/bin/pingtodo
> ```

### 方式二：从源码本地一键构建并安装（Apple Silicon macOS）

前置依赖：**macOS 13+**、**Rust 1.78+**（`rustup`）、**Node.js 20+**（`npm`）及系统自带 `/usr/bin/codesign` 与 `/usr/bin/hdiutil`。

```bash
git clone https://github.com/aczure-ops/pingtodo.git
cd pingtodo

# 仅打包到 dist-release/（生成 PingTodo.app、PingTodo-v0.1.0-arm64.dmg 与 SHA256SUMS.txt）
./scripts/package-macos.sh

# 打包并直接安装到 /Applications/PingTodo.app，同时软链 CLI 到 ~/.local/bin/pingtodo
./scripts/package-macos.sh --install
```

> **从旧版 `~/.sidecar/` 无损平滑升级**：如果你曾试用过早期内部版本，PingTodo 首次启动时若检测到 `~/.pingtodo/config.json` 尚未创建且存在 `~/.sidecar/config.json`，会自动原子迁移配置并完整保留原目录数据。

---

## `pingtodo` CLI 命令速查

`pingtodo` 是内置的单二进制 Rust 原子 CLI：桌面端在线时通过 `~/.pingtodo/pingtodo.sock` 毫秒级联动 UI，桌面端关闭时自动回退至 POSIX `flock` 排他锁无损直写 Markdown。

所有命令均支持全局参数 `--json`、`--notes-dir <PATH>` 与 `--verbose`，并返回标准退出码：`0` 成功、`2` 参数错误、`3` 任务未找到、`4` 并发冲突、`5` 未初始化、`6` Git 上下文/超时错误、`7` 需要桌面守护进程在线。

| 命令 | 说明 |
| :--- | :--- |
| `pingtodo init [--global] [--hooks claude,codex,cursor] [--dry-run] [--uninstall]` | 幂等写入 `AGENTS.md`、为既有 `CLAUDE.md` 注入 `@AGENTS.md` 桥接及可选 Hooks |
| `pingtodo list [--date YYYY-MM-DD] [--status pending\|doing\|done\|dropped\|all] [--priority P0\|P1\|P2]` | 列出当前逻辑日（默认 `04:00` 切日）的待办事项 |
| `pingtodo add "<title>" [-p P0\|P1\|P2] [--repo repo/branch \| --auto-repo] [--tag <tag>]` | 原子新增一条待办到当日 `todo-YYYY-MM-DD.md` |
| `pingtodo doing <id_or_index> [--branch repo/branch]` | 将待办标为进行中（`- [~]`）并绑定当前 Worktree 分支 |
| `pingtodo done <id_or_index> [--commit HEAD\|<sha>] [--note "<summary>"]` | 将待办标为已完成（`- [x]`），可选附加 Commit SHA 与缩进备注 |
| `pingtodo ship-log [--date YYYY-MM-DD] [--author <email>] [--format md\|json] [--copy]` | 按逻辑日窗口聚合跨仓提交与已完成事项，生成晚间 Ship Log |
| `pingtodo mcp` | 启动标准 JSON-RPC 2.0 stdio MCP Server |
| `pingtodo hook --agent <claude\|codex\|cursor> --event <prompt\|tool\|stop>` | 供 Coding Agent 调用的 fail-open 生命周期 Hook 入口 |
| `pingtodo demo [--dir <path>] [--cleanup]` | 创建或清理隔离的 `--demo` 演示沙盒 |
| `pingtodo lan --enable [--port <port>] [--ttl <minutes>]` / `--status` / `--disable` | 控制局域网二维码手机只读看盘（需桌面端在线） |

---

## 隐私与安全设计

- **默认零外联**：核心看板、Worktree 雷达、历史会话追踪与 Ship Log 全部 100% 本地运行，无需注册账号，飞行模式全功能可用。
- **物理只读 Git 探测**：绝不执行 `git merge` / `rebase` / `reset` / `clean` / `push` 等任何破坏性或写操作。
- **严格隔离商业边界**：仓库 100% MIT 开源，无闭源插件、无付费墙、无隐藏遥测。

---

## Ping4U 开源生态与社区致谢

PingTodo 是 **[Ping4U](https://ping4u.cc/)** 面向独立开发者与 AI 工程实践者的开源工具家族成员之一：

| 项目 | 定位 | 仓库 / 入口 |
| :--- | :--- | :--- |
| **Ping4U** | 开源 AI 订阅透明比价、API 中转倍率与 Prompt Cache 监测、IP 纯净度体检与报错防封工具箱 | [l0vest0rm/ping4u](https://github.com/l0vest0rm/ping4u) · [ping4u.cc](https://ping4u.cc/) |
| **PingTodo** | macOS 本地优先 Markdown Todo + 多 Agent 实时交付与多 Worktree 态势控制台（本仓库） | [aczure-ops/pingtodo](https://github.com/aczure-ops/pingtodo) |
| **global-ai-pricing-radar** | 全球主流 AI 官方订阅跨区价格与动态追踪雷达 | [l0vest0rm/global-ai-pricing-radar](https://github.com/l0vest0rm/global-ai-pricing-radar) |
| **ai-api-relay-benchmark** | 大模型 API 中转站透明度、倍率与 Prompt Cache 基准评测 | [l0vest0rm/ai-api-relay-benchmark](https://github.com/l0vest0rm/ai-api-relay-benchmark) |

### 社区致谢

- 特别感谢 **[LINUX DO](https://linux.do/)** 社区（真诚、友善、团结、专业）对独立开发者开源项目长期以来的交流、实测反馈与共建氛围。如果你来自 LINUX DO，欢迎在 [GitHub Issues](https://github.com/aczure-ops/pingtodo/issues) 或社区原帖留下使用体验与改进建议！

---

## 参与贡献与开源协议

- 欢迎提交 Issue 与 Pull Request，贡献流程与开发环境说明请参阅 [CONTRIBUTING.md](CONTRIBUTING.md)，版本变更记录见 [CHANGELOG.md](CHANGELOG.md)。
- 本项目全部源代码采用 **[MIT License](LICENSE)** 开源发布。
