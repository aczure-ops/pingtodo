<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/pingtodo-logo-dark.svg">
    <img src="assets/pingtodo-logo-light.svg" alt="PingTodo" width="220">
  </picture>
</p>

<h1 align="center">PingTodo</h1>

<p align="center">
  <strong>缓解多开 AI 编程时的「注意力稀释」——你的 macOS &amp; Windows 10/11 本地旁路副驾</strong><br>
  不再每隔两分钟 <code>⌘Tab</code> / <code>Alt+Tab</code> 巡场盯进度、翻聊天记录找原会话、下班前挨个查 Worktree。<br>
  一个约 <code>5 MB</code> 纯本地原生工具，把 <b>每日 Markdown 待办 · AI 完工验收 · 6 款工具一键回原会话 · 多仓库红绿灯</b> 收在一屏里。
</p>

<p align="center">
  <a href="https://github.com/aczure-ops/pingtodo/releases"><img src="https://img.shields.io/badge/下载_macOS-v0.1.0_(.dmg)-FF5E1A?style=flat-square&logo=apple&logoColor=white" alt="下载 macOS .dmg"></a>
  <a href="https://github.com/aczure-ops/pingtodo/releases"><img src="https://img.shields.io/badge/下载_Windows-v0.1.0_(.exe)-0078D6?style=flat-square&logo=windows&logoColor=white" alt="下载 Windows .exe"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/开源协议-MIT-2EA043?style=flat-square" alt="MIT License"></a>
  <img src="https://img.shields.io/badge/技术栈-Rust_%2B_Tauri_v2-111827?style=flat-square" alt="Rust + Tauri v2">
  <img src="https://img.shields.io/badge/数据格式-纯本地_Markdown-0EA5E9?style=flat-square" alt="Pure Markdown">
  <img src="https://img.shields.io/badge/隐私-免登录_·_零上传-6366F1?style=flat-square" alt="Zero Cloud Login">
</p>

<p align="center">
  <a href="#为什么会有-pingtodo注意力稀释才是多开-ai-的最大损耗">为什么做它</a> ·
  <a href="#四个每天都在发生的真实场景">真实应用场景</a> ·
  <a href="#30-秒安装上手macos-与-windows">30 秒上手</a> ·
  <a href="#原生支持的-6-款-ai-编程工具">支持工具</a> ·
  <a href="https://ping4u.cc/lab?utm_source=github&utm_medium=pingtodo&utm_campaign=readme-top">Ping4U AI Labs</a> ·
  <a href="https://ping4u.cc/calculator/subscription-vs-api?utm_source=github&utm_medium=pingtodo&utm_campaign=readme-top">订阅 vs API 回本计算器</a> ·
  <a href="README_EN.md">English</a>
</p>

---

## 为什么会有 PingTodo：注意力稀释才是多开 AI 的最大损耗

现在用 AI 写代码，瓶颈早就不是“模型写不出来”，而是**一个人同时管 4、5 个并行 AI 窗口时，注意力被切得粉碎**：

你把一个重活派给 Claude Code，顺手在 Antigravity 里写方案、开着 Codex 跑修复、在 DSH 或 OpenCode 里查另一个仓库的 Bug。接下来整天都在经历一种极其消耗精力的内耗——**怕漏看、怕忘事、怕漏交**：
- 干着手头的事，心里总惦记着另外几个窗口跑完没有、是不是卡在某个确认弹窗上，忍不住每隔两分钟 `⌘Tab` / `Alt+Tab` 切过去瞄一眼；
- 隔半天看到待办里记了一句“排查 XX 告警”，想接着聊却忘了当时是在哪个工具、哪个窗口开的会话，最后只能硬着头皮重开新对话、重新喂一遍背景；
- 晚上准备收工，突然不确定今天各工具在隐藏目录里建的一堆 worktree，有没有哪个改完忘了 commit、或者提交完了忘了 push。

**PingTodo 不是又一个要接管你终端的重型编排器，而是一块帮你「收拢注意力」的旁路控制台。** 你照常在自己最顺手的软件里用任何 AI，PingTodo 安静常驻在 macOS 菜单栏或 Windows 系统托盘，把需要你留意的信号集中收到一屏，把不需要你盯的噪音全折叠起来。

---

## 界面预览

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshot-cockpit-dark.png">
    <img src="assets/screenshot-cockpit-light.png" alt="PingTodo macOS 主控制台：左侧按分类/项目/优先级组织的本地 Markdown 待办，右侧待你验收收件箱、运营日报提醒与可折叠多仓库状态栏" width="100%">
  </picture>
</p>

<details>
<summary><b>展开查看更多界面：菜单栏 / 托盘悬浮小窗（macOS ⌥⇧T · Windows Ctrl+Shift+T）· 浅色 / 深色双模式</b></summary>

<br>

<table>
  <tr>
    <td width="38%" align="center" valign="top">
      <b>菜单栏 / 托盘悬浮小窗（<code>⌥⇧T</code> / <code>Ctrl+Shift+T</code>）</b><br><br>
      <img src="assets/screenshot-popover.png" alt="PingTodo 悬浮小窗" width="320">
    </td>
    <td width="62%" align="center" valign="top">
      <b>浅色模式主控制台（自动跟随系统明暗）</b><br><br>
      <img src="assets/screenshot-cockpit-light.png" alt="PingTodo 浅色模式主控制台" width="100%">
    </td>
  </tr>
</table>

</details>

---

## 四个每天都在发生的真实场景

### 场景 1：同时放出 4 个 AI 干活，不再每隔两分钟 `⌘Tab` 巡场
把任务派给 Antigravity、Claude Code、Codex、DSH、OpenCode 之后，你大可以安心专注手头这一件事。哪个后台会话写完文档、改完代码、或者遇到卡点停下来等你拍板，会自动浮到右侧 **「待你验收」收件箱**，顺手标好所属 **`@项目名`** 和核心结论——既不弹窗打断思路，也不往你的正式待办里灌水，等你手头告一段落再统一批复（回原会话 / 转入待办 / 一键已阅）。

### 场景 2：隔半天甚至隔一天接着修问题，1 秒回到原会话现场
看到待办里躺着一条「排查某接口异常」或「继续改完导航栏」，以前得在好几个软件的侧边栏里翻历史记录，翻半天找不着就只能重开对话重贴上下文。PingTodo 会只读匹配你授权接入的本地会话记录，在任务卡片上直接标出来源，点 **「回原会话 / 回 Claude / 回 Codex / 回 OpenCode / 回 DSH」** 直接接回原始上下文继续聊；只有你主动点右侧 `▾` 下拉菜单时才会新开对话。

### 场景 3：既写代码又做产品、排查运营告警，所有事收在一份纯文本里
独立开发者的一天从来不只是写代码，还会穿插产品调研、数据异常、社区发帖和日常琐事。所有任务按天落在标准 `todo-YYYY-MM-DD.md` 里（支持按分类 / 项目 / 优先级切换视图），你在 PingTodo 里勾选、在 Obsidian 或 VS Code 里手写笔记，两边毫秒双向同步，**行级无损替换不破坏原有空行、标题和缩进备注**。凌晨 `04:00` 才切新一天，连续拖延 3 天的任务会温和提醒你拆细、挪去 `icebox.md` 或划掉；如果笔记目录里有当日运营/监控日报，告警也会自动浮在右侧，点一下转成今日 `P0`。

### 场景 4：晚上合上电脑前 10 秒，确认没漏提交、没漏推，顺手出日报
白天多开工具在 `.claude/worktrees/`、`.codex/worktrees/`、`.dsh/worktrees/`、`.opencode/worktrees/` 建了一堆分支，平时默认折叠成右下角一条红绿灯摘要栏（如 `2 项待留意 · 4 干净`），完全不抢白天注意力；下班前点开切到「只看异常」扫一眼确认全绿（100% 只读探测，绝不和 AI 抢 `.git/index.lock`），再点右上角 **「今日小结」** 1 秒汇总今天勾掉的待办和各仓库真实 Commit，踏实收工。

> 平时不想切大窗口，按全局快捷键 `⌥⇧T`（macOS）或 `Ctrl+Shift+T`（Windows，支持在设置中自定义）随时唤出悬浮小窗记完即走；桌面旁有闲置手机或 iPad，设置里点一下生成同 Wi-Fi 只读二维码，扫完就能当桌角实时状态屏（不装 App，物理无写接口）。

---

## 30 秒安装上手：macOS 与 Windows

### macOS（Apple Silicon · macOS 13+）

1. 前往 **[GitHub Releases](https://github.com/aczure-ops/pingtodo/releases)** 下载 `PingTodo-v0.1.0-arm64.dmg`（仅 `5.3 MB`）。
2. 双击打开 `.dmg`，把 **`PingTodo.app`** 拖进 **`Applications`**（应用程序）。
3. **首次打开防拦截**（开源自签版，尚未走 Apple 付费公证；若系统提示“无法验证开发者”或“已损坏”，终端粘贴跑一次即可）：

```bash
xattr -cr /Applications/PingTodo.app
```

4. 双击打开 **PingTodo**：
   - **先看效果不碰本机文件**：引导页一键进入 **演示模式**，5 秒在隔离沙盒里体验完整工作台；
   - **接入自己的项目**：选好代码目录与笔记目录，点一下授权本机已装的 **Antigravity / Claude Code / Codex / Cursor / DSH / OpenCode** 即可开始使用（修改前自动留 `.pingtodo.bak` 备份，随时可无损断开）。

### Windows 安装上手（Windows 10 / 11 · x64）

1. 前往 **[GitHub Releases](https://github.com/aczure-ops/pingtodo/releases)** 下载 **`PingTodo-v0.1.0-windows-x64-setup.exe`**（内置简体中文 / 英文双语安装向导与同目录 `pingtodo.exe` CLI，默认当前用户免管理员安装，缺少 WebView2 时自动引导安装；亦可单独下载同页的 `pingtodo-cli-v0.1.0-windows-x64.zip`）。
2. **SmartScreen 首次运行提示**：开源社区版尚未购买商用 EV 代码签名证书。若 Windows Defender SmartScreen 弹出“Windows 已保护你的电脑”，点击 **「更多信息」→「仍要运行」** 即可完成安装（可随时对照同页 `SHA256SUMS.txt` 校验安装包哈希）。
3. 启动 **PingTodo** 后常驻右下角系统托盘：
   - 点击托盘图标或按全局快捷键 **`Ctrl+Shift+T`**（支持在设置中自定义）在任务栏上方弹出悬浮小窗，秒记待办或一键回原会话；
   - CLI 类工具（Claude Code / Codex / OpenCode）自动通过 **Windows Terminal (`wt.exe`)** 或 PowerShell 无缝续接原会话。
4. **Windows 原生底盘专项优化**：
   - **Git Shim 穿透防残留**：自动穿透 `Git\cmd\git.exe` 与 `scoop\shims\git.exe` 包装器，直调底层 `mingw64\bin\git.exe`，高频多仓库只读探测绝不残留僵尸子进程；
   - **零黑框闪烁**：所有后台只读探测、会话解析与剪贴板交互均启用 `CREATE_NO_WINDOW`，全程不弹命令行黑框；
   - **本地令牌环回 IPC**：`pingtodo.exe`（CLI / MCP）与桌面端通过 `127.0.0.1` 随机端口 + 256-bit 随机令牌（`~/.pingtodo/ipc-endpoint.json`）实时联动。

> Intel Mac 或想从源码自己编译？见下方 [从源码构建（macOS 与 Windows）](#从源码构建macos-与-windows)。

---

## 原生支持的 6 款 AI 编程工具

| 工具 | 一键协议接入（自动备份无损断开） | 「待你验收」自动捕获 | 一键回原会话 / 续接 | 隐藏 Worktree 雷达 |
| :--- | :--- | :--- | :--- | :---: |
| **Antigravity** | 官方 `mcp_config.json` 直连 | 只读扫描交付文档与完工回复 | 自动唤起桌面端并直达原会话 | ✅ |
| **Claude Code** | 官方 MCP + 全局 Hooks | 实时 Stop Hook + 本地会话 | `claude --resume <id>` 精确续接 | ✅ `.claude/worktrees/` |
| **Codex** | 官方 MCP + 全局 Hooks | 实时 Hook + 本地会话索引 | `codex resume <id>` 精确续接 | ✅ `.codex/worktrees/` |
| **Cursor** | 全局 `mcp.json` + `hooks.json` | 实时 Stop Hook | 切回 Cursor 原项目目录 | ✅ `.cursor/worktrees/` |
| **DSH**<sub> (DeepSeek Harness)</sub> | `cordis.patch.yml` 无损注入 `@deepseek-ai/dsh-mcp-client` | 只读扫描 `session_projcache` 完工回复与卡点 | 切回 DeepSeek Harness 桌面端并定位原会话 | ✅ `.dsh/worktrees/` |
| **OpenCode** | `opencode.json` 官方本地 MCP 直连 | 只读查询 `opencode.db`（不抢写锁） | `opencode --session <id>` 精确续接或切回桌面端 | ✅ `.opencode/worktrees/` |

### 和同类工具有什么不一样？

| 对比维度 | **PingTodo（旁路副驾）** | 重型多 Agent 编排器<br><sub>Conductor / Vibe Kanban / Superset</sub> | 静态 Markdown 看板<br><sub>Obsidian Kanban / kanban-cli</sub> | 云端项目工单<br><sub>Linear / Notion</sub> |
| :--- | :---: | :---: | :---: | :---: |
| **是否劫持你的终端 / IDE** | ✅ 不劫持，照常使用原工具 | ❌ 强行托管终端与沙盒 | ✅ 不劫持 | ✅ 不劫持 |
| **数据存储格式** | ✅ 每日单文件纯 Markdown（行级无损） | ❌ SQLite 黑盒 | ✅ 本地 Markdown | ❌ 云端私有库 |
| **穿透感知隐藏 Worktree 脏文件 / 未推送** | ✅ 自动只读雷达（不抢锁） | ✅ 支持 | ❌ 完全感知不到 | ❌ 完全感知不到 |
| **AI 完工「待你验收」+ 一键回原会话** | ✅ 原生支持 | ⚠️ 仅限自家托管窗口 | ❌ 不支持 | ❌ 不支持 |
| **免登录 / 零云端依赖 / 体积** | ✅ 纯本地免登录 · `~5 MB` | ⚠️ 多需登录或重型容器 | ✅ 本地运行 | ❌ 强依赖云端账号 |

---

## 它是怎么做到零打扰实时更新的？

**不劫持终端、不录屏、不传云端，所有同步全部发生在你本机：**

```mermaid
flowchart LR
  A["Obsidian / VS Code 编辑 todo.md"] -->|"文件监听 + SHA-256 去重"| E["PingTodo 本地核心 (Rust)"]
  B["6 款 AI 工具 (MCP / Hooks / 只读会话指纹)"] -->|"本地 IPC + mtime 指纹"| E
  C["多仓库 & 隐藏 Worktree (.git/HEAD, index)"] -->|"硬化只读探针 (不抢锁)"| E
  E -->|"单行无损落盘 + 排他锁"| F["todo-YYYY-MM-DD.md"]
  E -->|"事件实时推送"| G["桌面主窗 · 菜单栏/托盘 · 局域网手机 SSE"]
```

- **待办清单双向秒级同步（不毁排版、不冲突）**：无论是在 PingTodo 勾选、在 Obsidian / VS Code 保存，还是 AI 通过 `pingtodo mcp` / CLI 改状态（macOS 经 `~/.pingtodo/pingtodo.sock`，Windows 经 `127.0.0.1` 256-bit 令牌环回 IPC），全部走同一把**文件排他锁 + 单行无损替换 + 原子重命名**，并用 **SHA-256 哈希守卫**屏蔽自写回环，改完毫秒级刷新桌面窗与菜单栏 / 系统托盘。
- **「待你验收」实时捕获（推 + 轻量指纹）**：Claude Code / Codex / Cursor 在收工时通过官方 `Stop` Hook 秒级推入；Antigravity / DSH / OpenCode 则只比对本地会话目录与 `opencode.db-wal` 的 `mtime + 文件大小` 指纹——**没变动时不读任何文件内容**，有变动才增量只读解析。
- **多 Worktree 雷达（按需探测、绝不抢锁）**：只监听 `.git/HEAD`、`index` 等核心元数据变化，按需触发硬化只读 `git status`（强制 `--no-optional-locks`、`core.fsmonitor=false`、`3s` 超时；Windows 额外穿透 Git / Scoop shim 直调 `mingw64\bin\git.exe` 并加 `CREATE_NO_WINDOW`），去抖后差分更新界面，绝不和正在提交代码的 AI 抢 `.git/index.lock`。
- **同 Wi-Fi 手机看盘（单向 SSE 实时推）**：开启局域网看盘后，桌面端通过 **SSE（Server-Sent Events）** 将状态实时推到手机浏览器，服务端物理上不存在任何写接口。

---

## 命令行与架构说明

<details>
<summary><b>展开查看：内置 <code>pingtodo</code> CLI 命令速查 & 从源码构建指南</b></summary>

<br>

### 从源码构建（macOS 与 Windows）

#### macOS（Apple Silicon / Intel）

前置环境：macOS 13+、Rust 1.78+、Node.js 20+。

```bash
git clone https://github.com/aczure-ops/pingtodo.git
cd pingtodo

# 打包到 dist-release/（生成 PingTodo.app、.dmg 与 SHA256SUMS.txt）
./scripts/package-macos.sh

# 打包并直接安装到 /Applications/PingTodo.app，同时软链 CLI 到 ~/.local/bin/pingtodo
./scripts/package-macos.sh --install
```

#### Windows 10 / 11（x64）

前置环境：Windows 10/11、Visual Studio Build Tools (MSVC)、WebView2 Runtime、Rust 1.78+、Node.js 20+。

```powershell
git clone https://github.com/aczure-ops/pingtodo.git
cd pingtodo

# 构建前端、pingtodo.exe 与 Tauri v2 NSIS 安装包，输出到 dist-release\
.\scripts\package-windows.ps1

# 打包并安装 pingtodo.exe 到 %USERPROFILE%\.local\bin，同时拉起安装向导
.\scripts\package-windows.ps1 -Install
```

### `pingtodo` 命令行速查

内置单二进制 Rust CLI（支持 `--json` 输出），桌面端运行时自动通过本地 IPC（macOS `~/.pingtodo/pingtodo.sock` / Windows `127.0.0.1` 令牌环回）实时联动界面，离线时自动使用排他文件锁安全读写 Markdown：

| 命令 | 用途 |
| :--- | :--- |
| `pingtodo list [--status pending\|doing\|done]` | 查看今日待办 |
| `pingtodo add "<标题>" [-p P0\|P1\|P2] [--repo 仓库名]` | 新增一条待办 |
| `pingtodo doing <序号或ID>` | 标记为进行中 |
| `pingtodo done <序号或ID> [--commit HEAD]` | 勾选完成并附带 Commit 哈希 |
| `pingtodo ship-log [--copy]` | 汇总今日完成项与跨仓 Git 提交 |
| `pingtodo init [--hooks claude,codex,cursor]` | 为项目注入 `AGENTS.md`（并自动桥接已有 `CLAUDE.md`） |
| `pingtodo mcp` | 以标准 MCP Server（stdio）模式供 AI 调用 |
| `pingtodo demo` | 创建/清理隔离演示沙盒 |

### 隐私与安全边界
- **默认零网络请求**：核心看板、仓库探测、历史会话匹配与日报汇总全部在本地运行，断网可用。
- **硬化只读 Git 探测**：强制传入 `--no-optional-locks -c core.fsmonitor=false -c core.hooksPath=/dev/null` 并设 `3s` 硬超时，防止恶意仓库钩子执行。
- **100% 纯开源**：MIT 协议，无闭源模块、无付费墙、无遥测埋点。

</details>

---

## Ping4U 开源家族

PingTodo 是 **[Ping4U AI Labs](https://ping4u.cc/lab)**（[ping4u.cc](https://ping4u.cc/) 官方开源工具与零后端在线诊断商店）家族成员之一，由 [data/open-source-family.json](data/open-source-family.json) 统一维护并跨仓自动同步：

<!-- PING4U-FAMILY:START -->
| 项目 | 定位 | 仓库 / 入口 |
| :--- | :--- | :--- |
| **Ping4U** | 开源 AI 订阅透明比价、API 中转倍率与缓存监测、IP 纯净度体检与报错防封工具箱 | [l0vest0rm/ping4u](https://github.com/l0vest0rm/ping4u) · [AI Labs (ping4u.cc/lab)](https://ping4u.cc/lab) |
| **PingTodo** | 给多开 AI 编程工具的 macOS 实时待办工作台（交付验收 · 一键回原会话 · 本地 Markdown · 多 Worktree）（本仓库） | [aczure-ops/pingtodo](https://github.com/aczure-ops/pingtodo) |
| **mcpd (mcp-server)** | 纯 C23 单进程 macOS MCP 网关，让 ChatGPT / Gemini 网页端与手机 App 安全操作本机（2 工具省上下文） | [l0vest0rm/mcp-server](https://github.com/l0vest0rm/mcp-server) |
| **ai-split-tunnel-and-antiban-kit** | AI 双层精准分流规则（Clash / Surge / Sing-box）、终端 IP 守卫脚本与 58+ 报错码速查库 | [l0vest0rm/ai-split-tunnel-and-antiban-kit](https://github.com/l0vest0rm/ai-split-tunnel-and-antiban-kit) |
| **global-ai-pricing-radar** | 全球主流 AI 官方订阅跨区价格与动态追踪雷达 | [l0vest0rm/global-ai-pricing-radar](https://github.com/l0vest0rm/global-ai-pricing-radar) |
| **ai-api-relay-benchmark** | 大模型 API 中转站透明度、倍率与 Prompt Cache 基准评测 | [l0vest0rm/ai-api-relay-benchmark](https://github.com/l0vest0rm/ai-api-relay-benchmark) |
<!-- PING4U-FAMILY:END -->

### 社区致谢

- 感谢 **[LINUX DO](https://linux.do/)** 社区（真诚、友善、团结、专业）对独立开发者开源项目的交流与实测反馈。如果你来自 LINUX DO，欢迎在 [Issues](https://github.com/aczure-ops/pingtodo/issues) 或原帖一起交流改进建议！

---

## 参与贡献与开源协议

- 欢迎提 Issue 或 PR，开发环境说明见 [CONTRIBUTING.md](CONTRIBUTING.md)，版本记录见 [CHANGELOG.md](CHANGELOG.md)。
- 全部代码采用 **[MIT License](LICENSE)** 开源。
