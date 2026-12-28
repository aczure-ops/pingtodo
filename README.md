<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/pingtodo-logo-dark.svg">
    <img src="assets/pingtodo-logo-light.svg" alt="PingTodo" width="220">
  </picture>
</p>

<h1 align="center">PingTodo</h1>

<p align="center">
  <strong>给多开 AI 编程工具的 macOS 实时待办工作台</strong><br>
  一个 <code>5 MB</code> 本地原生小工具，管住你的 <b>Antigravity · Claude Code · Codex · Cursor · DSH · OpenCode</b> 交付验收、多仓库进度与每日 Markdown 清单
</p>

<p align="center">
  <a href="https://github.com/aczure-ops/pingtodo/releases"><img src="https://img.shields.io/badge/下载_macOS_安装包-v0.1.0_(.dmg)-FF5E1A?style=flat-square&logo=apple&logoColor=white" alt="下载 macOS .dmg"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/开源协议-MIT-2EA043?style=flat-square" alt="MIT License"></a>
  <img src="https://img.shields.io/badge/技术栈-Rust_%2B_Tauri_v2-111827?style=flat-square" alt="Rust + Tauri v2">
  <img src="https://img.shields.io/badge/数据格式-纯本地_Markdown-0EA5E9?style=flat-square" alt="Pure Markdown">
  <img src="https://img.shields.io/badge/隐私-免登录_·_零上传-6366F1?style=flat-square" alt="Zero Cloud Login">
</p>

<p align="center">
  <a href="#30-秒安装上手">30 秒安装上手</a> ·
  <a href="#它到底解决什么痛点">核心亮点</a> ·
  <a href="#命令行与架构说明">CLI 与架构</a> ·
  <a href="#ping4u-开源家族">Ping4U 家族</a> ·
  <a href="README_EN.md">English</a>
</p>

---

## 界面预览

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshot-cockpit-dark.png">
    <img src="assets/screenshot-cockpit-light.png" alt="PingTodo macOS 主控制台：左侧按分类/项目/优先级组织的本地 Markdown 待办，右侧待你验收收件箱、运营日报提醒与可折叠多仓库状态栏" width="100%">
  </picture>
</p>

<details>
<summary><b>展开查看更多界面：菜单栏悬浮小窗（⌥⇧T 秒开）· 浅色 / 深色原生双模式</b></summary>

<br>

<table>
  <tr>
    <td width="38%" align="center" valign="top">
      <b>菜单栏悬浮小窗（全局快捷键 <code>⌥⇧T</code>）</b><br><br>
      <img src="assets/screenshot-popover.png" alt="PingTodo macOS 菜单栏悬浮小窗" width="320">
    </td>
    <td width="62%" align="center" valign="top">
      <b>macOS 浅色模式主控制台（自动跟随系统明暗）</b><br><br>
      <img src="assets/screenshot-cockpit-light.png" alt="PingTodo macOS 浅色模式主控制台" width="100%">
    </td>
  </tr>
</table>

</details>

---

## 30 秒安装上手（macOS Apple Silicon）

1. 前往 **[GitHub Releases](https://github.com/aczure-ops/pingtodo/releases)** 下载 `PingTodo-v0.1.0-arm64.dmg`（仅 `5.3 MB`）。
2. 双击打开 `.dmg`，把 **`PingTodo.app`** 拖进 **`Applications`**（应用程序）。
3. **首次打开防拦截**（目前为开源自签版，尚未走 Apple 付费公证，若系统提示“无法验证开发者”或“已损坏”，在终端粘贴执行一次即可）：

```bash
xattr -cr /Applications/PingTodo.app
```

4. 双击打开 **PingTodo**：
   - **想直接看真实效果**：在引导页一键切入 **演示模式**，5 秒体验完整工作台，不碰你本机任何文件；
   - **正式接入自己项目**：选中你的代码目录与笔记目录，点一下授权已安装的 **Antigravity / Claude Code / Codex / Cursor / DSH / OpenCode** 即可无感同步。

> Intel Mac 或想从源码自己编？见下方 [从源码构建](#从源码构建)。

---

## 它到底解决什么痛点？

当你同时开着 **Antigravity、Claude Code、Codex、Cursor、DSH、OpenCode** 并行推进几个项目时，最让人头疼的早就不是“AI 写不出来”，而是：

- **后台跑完忘了验收**：开了一排窗口，哪个会话刚改完代码、哪个产出文档在等你拍板，根本顾不过来；
- **到处找刚才那个会话**：待办写着“修 XX 告警”，想继续聊却找不到原来在哪个窗口聊的，只能硬着头皮重开新对话；
- **隐藏 Worktree 漏交漏推**：`.claude/worktrees/`、`.codex/worktrees/`、`.dsh/worktrees/`、`.opencode/worktrees/` 里改了一堆文件忘了 Commit，或者提交完忘了 Push；
- **不想再被重型看板绑架**：很多工具要你登录云端账号、把数据锁进 SQLite、甚至强行接管你的终端——我们只想要一份 **Obsidian / VS Code 都能直接打开改的纯文本 Markdown**。

**PingTodo 做的是「不打扰的旁路副驾」**：你照常在自己习惯的软件里用任何 AI，PingTodo 安静常驻在 macOS 菜单栏，把 **待办清单 + AI 完工验收 + 多仓库红绿灯** 收在一屏里。

### 原生支持的 6 款 AI 编程工具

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

## 核心亮点

### 1. 真正的纯本地单文件 Markdown（零锁定、零格式破坏）
- 每天自动对应一份干净的标准 Markdown 文件（`todo-YYYY-MM-DD.md`），你在 PingTodo 里打勾、记笔记，或者在 Obsidian / VS Code 里直接编辑，两边毫秒级双向同步。
- **不破坏原文件排版**：打勾或标进行中只改对应那一行，你手写的标题、段落、空行、表格和缩进子备注 100% 原样保留。
- **凌晨 `04:00` 切日 + 3 天滞留提醒**：熬夜干活不会在零点被强制切走；连续拖延满 3 天的任务会温和提醒你“拆细 / 挪去冷冻池 `icebox.md` / 直接划掉”。

### 2. 「待你验收」收件箱：AI 干完活自动汇报，绝不污染待办列表
- 后台会话刚交付文档、改完代码或因卡点停下来等你拍板时，会自动亮在右侧 **「待你验收」**，并自动识别所属 **`@项目名`** 与核心结论。
- 你可以一键 **「回原会话 / 去看看 / 转入待办 / 已阅」**，保持左侧今日待办永远干净聚焦。

### 3. 「哪儿来的回哪儿去」：一键跳回原会话，不瞎新建
- 自动溯源每条待办对应的历史对话（仅匹配你授权接入的 Agent），卡片上直接亮出来源会话与专属色标。
- 点 **「回原会话 / 回 Claude / 回 Codex / 回 DSH / 回 OpenCode」** 直接切回原始上下文继续聊；只有你主动点旁边 `▾` 菜单时，才会新开对话。

### 4. 可折叠多 Worktree 雷达（只读安全、不抢锁）
- 平时默认折叠成右侧底部一条红绿灯摘要栏（如 `3 项待留意 · 2 干净`），完全不占空间；点开即可穿透查看主仓库以及 `.claude/worktrees/`、`.codex/worktrees/`、`.cursor/worktrees/`、`.dsh/worktrees/`、`.opencode/worktrees/` 里的未提交改动、未推送分支和 7 天以上的历史残留。
- 100% 只读探测（绝不执行写命令、绝不和正在干活的 AI 抢 `.git/index.lock`）。

### 5. 为一人公司准备的顺手小工具
- **菜单栏极速悬浮窗（`⌥⇧T`）**：随时唤起、随手记待办或勾选，松手即走。
- **同 Wi-Fi 手机扫码看盘**：不用装任何手机 App，设置里点一下生成局域网二维码，拿闲置手机/iPad 扫一下就能摆在桌角当实时状态屏（只读防误触）。
- **每日运营日报联动（可选）**：如果笔记目录里有当日运营/监控日报（`YYYY-MM-DD.md` 或 `ops-daily.md`），自动提取告警挂在右侧，点一下直接转为今日 `P0` 任务；没有则自动隐藏。
- **一键生成今日小结**：下班前 1 秒汇总今日完成待办与各仓库真实 Git 提交，直接复制发周报或 Build in Public。

---

## 命令行与架构说明

<details>
<summary><b>展开查看：内置 <code>pingtodo</code> CLI 命令速查 & 从源码构建指南</b></summary>

<br>

### 从源码构建（Apple Silicon / Intel macOS）

前置环境：macOS 13+、Rust 1.78+、Node.js 20+。

```bash
git clone https://github.com/aczure-ops/pingtodo.git
cd pingtodo

# 打包到 dist-release/（生成 PingTodo.app、.dmg 与 SHA256SUMS.txt）
./scripts/package-macos.sh

# 打包并直接安装到 /Applications/PingTodo.app，同时软链 CLI 到 ~/.local/bin/pingtodo
./scripts/package-macos.sh --install
```

### `pingtodo` 命令行速查

内置单二进制 Rust CLI（支持 `--json` 输出），桌面端运行时通过 `~/.pingtodo/pingtodo.sock` 实时联动界面，离线时自动使用排他文件锁安全读写 Markdown：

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

PingTodo 是 **[Ping4U](https://ping4u.cc/)** 面向独立开发者与 AI 工程实践者的开源工具家族成员之一（由 [data/open-source-family.json](data/open-source-family.json) 统一维护并跨仓自动同步）：

<!-- PING4U-FAMILY:START -->
| 项目 | 定位 | 仓库 / 入口 |
| :--- | :--- | :--- |
| **Ping4U** | 开源 AI 订阅透明比价、API 中转倍率与缓存监测、IP 纯净度体检与报错防封工具箱 | [l0vest0rm/ping4u](https://github.com/l0vest0rm/ping4u) · [ping4u.cc](https://ping4u.cc/) |
| **PingTodo** | 给多开 AI 编程工具的 macOS 实时待办工作台（交付验收 · 一键回原会话 · 本地 Markdown · 多 Worktree）（本仓库） | [aczure-ops/pingtodo](https://github.com/aczure-ops/pingtodo) |
| **MCPRuntime** | 纯 C23 单进程 macOS MCP 网关，让 ChatGPT / Gemini 网页端与手机 App 安全操作本机（2 工具省上下文） | `即将开源` |
| **global-ai-pricing-radar** | 全球主流 AI 官方订阅跨区价格与动态追踪雷达 | [l0vest0rm/global-ai-pricing-radar](https://github.com/l0vest0rm/global-ai-pricing-radar) |
| **ai-api-relay-benchmark** | 大模型 API 中转站透明度、倍率与 Prompt Cache 基准评测 | [l0vest0rm/ai-api-relay-benchmark](https://github.com/l0vest0rm/ai-api-relay-benchmark) |
<!-- PING4U-FAMILY:END -->

### 社区致谢

- 感谢 **[LINUX DO](https://linux.do/)** 社区（真诚、友善、团结、专业）对独立开发者开源项目的交流与实测反馈。如果你来自 LINUX DO，欢迎在 [Issues](https://github.com/aczure-ops/pingtodo/issues) 或原帖一起交流改进建议！

---

## 参与贡献与开源协议

- 欢迎提 Issue 或 PR，开发环境说明见 [CONTRIBUTING.md](CONTRIBUTING.md)，版本记录见 [CHANGELOG.md](CHANGELOG.md)。
- 全部代码采用 **[MIT License](LICENSE)** 开源。
