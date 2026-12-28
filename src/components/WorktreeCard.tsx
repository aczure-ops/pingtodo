import { useEffect, useRef, useState } from "react";
import {
  Check,
  Code2,
  Copy,
  ExternalLink,
  FileDiff,
  FolderOpen,
  MoreHorizontal,
  Sparkles,
  Terminal,
} from "lucide-react";
import type {
  ActiveAgentSession,
  AgentConnectionStatus,
  ExternalTarget,
  HealthLevel,
  RepoWorktreeStatus,
  SourceTool,
} from "../types";
import {
  formatRelativeAge,
  getSafeSuggestedGitCommand,
  resolveSmartOpenAction,
} from "../utils/smartOpen";
import { revealInFileManagerLabel } from "../utils/platform";

export const SOURCE_TOOL_META: Record<
  SourceTool,
  { label: string; short: string }
> = {
  claude_code: { label: "Claude Code", short: "Claude" },
  codex: { label: "Codex", short: "Codex" },
  grok_build: { label: "Grok Build", short: "Grok" },
  cursor: { label: "Cursor", short: "Cursor" },
  dsh: { label: "DSH", short: "DSH" },
  opencode: { label: "OpenCode", short: "OpenCode" },
  vibe_kanban: { label: "Vibe Kanban", short: "Vibe" },
  main_worktree: { label: "主仓库", short: "主仓" },
  git_cli: { label: "Worktree", short: "分支" },
};

const HEALTH_DOT: Record<HealthLevel, string> = {
  red: "var(--mac-red)",
  yellow: "var(--mac-orange)",
  green: "var(--mac-green)",
};

interface WorktreeCardProps {
  worktree: RepoWorktreeStatus;
  activeSessions?: ActiveAgentSession[];
  agentConnectors?: AgentConnectionStatus[];
  preferredOpenTarget?: ExternalTarget | null;
  compact?: boolean;
  highlighted?: boolean;
  flat?: boolean;
  onOpenExternal: (target: ExternalTarget, path: string) => void;
  onOpenProgress?: (worktree: RepoWorktreeStatus) => void;
  onSelectProject?: (repoName: string) => void;
}

export function WorktreeCard({
  worktree,
  activeSessions = [],
  agentConnectors = [],
  preferredOpenTarget = null,
  compact = false,
  highlighted = false,
  flat = false,
  onOpenExternal,
  onOpenProgress,
  onSelectProject,
}: WorktreeCardProps) {
  const [menuOpen, setMenuOpen] = useState(false);
  const [openUpward, setOpenUpward] = useState(false);
  const [copied, setCopied] = useState(false);
  const menuContainerRef = useRef<HTMLDivElement | null>(null);
  const menuBtnRef = useRef<HTMLButtonElement | null>(null);

  const toolMeta = SOURCE_TOOL_META[worktree.source_tool];
  const safeCmd = getSafeSuggestedGitCommand(worktree);
  const smartOpen = resolveSmartOpenAction(
    worktree.source_tool,
    preferredOpenTarget,
    agentConnectors,
  );
  const totalDirty = worktree.dirty_count + worktree.untracked_count;
  const openPath =
    worktree.orphan_reason === "missing_worktree_dir"
      ? worktree.main_repo_path
      : worktree.worktree_path;

  const runningSession = activeSessions.find((s) => s.is_running) ?? null;

  useEffect(() => {
    if (!menuOpen) return;
    const onMouseDown = (e: MouseEvent) => {
      if (
        menuContainerRef.current &&
        !menuContainerRef.current.contains(e.target as Node)
      ) {
        setMenuOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setMenuOpen(false);
    };
    window.addEventListener("mousedown", onMouseDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onMouseDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [menuOpen]);

  const toggleMenu = () => {
    if (!menuOpen && menuBtnRef.current) {
      const rect = menuBtnRef.current.getBoundingClientRect();
      const spaceBelow = window.innerHeight - rect.bottom;
      setOpenUpward(spaceBelow < 260);
    }
    setMenuOpen((prev) => !prev);
  };

  const handleCopyCommand = async () => {
    try {
      await navigator.clipboard.writeText(safeCmd.command);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1400);
    } catch {
      // Ignore clipboard failure
    }
    setMenuOpen(false);
  };

  const friendlyBranch =
    worktree.branch === "(detached)"
      ? "临时分支"
      : worktree.branch === "(unborn)"
        ? "新仓库"
        : worktree.branch;

  const isClean =
    totalDirty === 0 &&
    worktree.conflict_count === 0 &&
    !worktree.is_orphan &&
    !worktree.probe_error &&
    !(worktree.is_detached && !worktree.has_upstream);

  return (
    <div
      style={{
        backgroundColor: highlighted
          ? "var(--mac-accent-soft)"
          : flat
            ? "transparent"
            : "var(--mac-card-bg)",
        borderColor: flat ? "transparent" : "var(--mac-separator)",
      }}
      className={`group relative transition-colors ${
        flat
          ? compact
            ? "px-2.5 py-2.5 hover:bg-[var(--mac-control-bg)] rounded-[10px]"
            : "px-2.5 -mx-2.5 py-2.5 hover:bg-[var(--mac-control-bg)] rounded-[10px]"
          : "flex flex-col justify-between rounded-[11px] border px-3 py-2 hover:bg-[var(--mac-card-hover)]"
      }`}
    >
      {/* Row 1: Crisp Apple status dot + Repo Name + Clean Capsule Badge */}
      <div className="flex items-center justify-between gap-2 min-w-0">
        <button
          type="button"
          onClick={() => onSelectProject?.(worktree.repo_name)}
          title={`点击按项目「${worktree.repo_name}」筛选`}
          className="flex items-center gap-2 min-w-0 flex-1 text-left cursor-pointer group/name"
        >
          <span
            className="h-[7px] w-[7px] shrink-0 rounded-full"
            style={{ backgroundColor: HEALTH_DOT[worktree.health_level] }}
          />
          <span
            className="text-[13px] font-semibold tracking-[-0.01em] truncate group-hover/name:underline"
            style={{ color: "var(--mac-label)" }}
          >
            {worktree.repo_name}
          </span>
        </button>

        <div className="flex items-center gap-1 shrink-0 tabular-nums">
          {worktree.probe_error ? (
            <span
              style={{
                backgroundColor: "var(--mac-red-soft)",
                color: "var(--mac-red)",
              }}
              className="rounded-full px-2 py-[1.5px] text-[10.5px] font-medium"
            >
              异常
            </span>
          ) : worktree.conflict_count > 0 ? (
            <span
              style={{
                backgroundColor: "var(--mac-red-soft)",
                color: "var(--mac-red)",
              }}
              className="rounded-full px-2 py-[1.5px] text-[10.5px] font-medium"
            >
              冲突 {worktree.conflict_count}
            </span>
          ) : worktree.is_orphan &&
            (worktree.orphan_reason === "missing_worktree_dir" ||
              worktree.orphan_reason === "broken_gitdir_link") ? (
            <span
              style={{
                backgroundColor: "var(--mac-red-soft)",
                color: "var(--mac-red)",
              }}
              className="rounded-full px-2 py-[1.5px] text-[10.5px] font-medium"
            >
              待清理
            </span>
          ) : totalDirty > 0 ? (
            <span
              style={{
                backgroundColor: "var(--mac-orange-soft)",
                color: "var(--mac-orange)",
              }}
              className="rounded-full px-2 py-[1.5px] text-[10.5px] font-medium"
            >
              改动 {worktree.dirty_count}M / {worktree.untracked_count}?
            </span>
          ) : isClean ? (
            <span
              style={{
                backgroundColor: "var(--mac-green-soft)",
                color: "var(--mac-green)",
              }}
              className="rounded-full px-2 py-[1.5px] text-[10.5px] font-medium"
            >
              干净
            </span>
          ) : (
            <span
              style={{
                backgroundColor: "var(--mac-red-soft)",
                color: "var(--mac-red)",
              }}
              className="rounded-full px-2 py-[1.5px] text-[10.5px] font-medium"
            >
              临时分支
            </span>
          )}

          {worktree.ahead > 0 && (
            <span
              style={{
                backgroundColor: "var(--mac-accent-soft)",
                color: "var(--mac-accent)",
              }}
              className="rounded-full px-2 py-[1.5px] text-[10.5px] font-medium"
            >
              领先 {worktree.ahead}
            </span>
          )}

          {worktree.behind > 0 && (
            <span
              style={{
                backgroundColor: "var(--mac-orange-soft)",
                color: "var(--mac-orange)",
              }}
              className="rounded-full px-2 py-[1.5px] text-[10.5px] font-medium"
            >
              落后 {worktree.behind}
            </span>
          )}
        </div>
      </div>

      {/* Row 2: Clean source · branch · relative time on left; 3 crisp macOS controls on hover */}
      <div className="mt-1 flex items-center justify-between gap-2 pl-[15px] min-w-0">
        <div
          className="flex items-center gap-1.5 text-[11.5px] min-w-0 flex-1"
          style={{ color: "var(--mac-secondary)" }}
        >
          <span className="shrink-0">
            {compact ? toolMeta.short : toolMeta.label}
          </span>
          <span style={{ color: "var(--mac-tertiary)" }}>·</span>
          <span
            className="truncate max-w-[116px] font-mono-code text-[11px]"
            title={worktree.branch}
          >
            {friendlyBranch}
          </span>
          <span
            className="shrink-0 text-[10.5px]"
            style={{ color: "var(--mac-tertiary)" }}
          >
            {formatRelativeAge(worktree.last_activity_at)}
          </span>
        </div>

        {/* 3 Clear Self-Explanatory Hover Controls: 进展 | Smart Open | ··· */}
        <div
          className={`flex items-center gap-1 shrink-0 transition-opacity ${
            menuOpen
              ? "opacity-100"
              : "opacity-0 group-hover:opacity-100 focus-within:opacity-100"
          }`}
        >
          {onOpenProgress && (
            <button
              type="button"
              onClick={() => onOpenProgress(worktree)}
              title="查看具体改动文件、最近提交与 AI 实时步骤"
              style={{
                backgroundColor: "var(--mac-recessed-bg)",
                color: "var(--mac-label)",
              }}
              className="rounded-full px-2 py-[1.5px] text-[11px] font-medium hover:bg-[var(--mac-control-hover)] cursor-pointer transition-colors"
            >
              进展
            </button>
          )}

          <button
            type="button"
            onClick={() => onOpenExternal(smartOpen.target, openPath)}
            title={`${smartOpen.drawerLabel}：${openPath}`}
            className="inline-flex items-center gap-0.5 rounded-full px-2 py-[1.5px] text-[11px] font-medium text-[var(--mac-accent)] hover:bg-[var(--mac-accent-soft)] cursor-pointer transition-colors"
          >
            <ExternalLink className="h-3 w-3 shrink-0" />
            <span>{smartOpen.cardLabel}</span>
          </button>

          {/* Native macOS ··· More Menu */}
          <div ref={menuContainerRef} className="relative">
            <button
              ref={menuBtnRef}
              type="button"
              onClick={toggleMenu}
              aria-haspopup="menu"
              aria-expanded={menuOpen}
              title="更多打开方式与 Git 命令"
              style={{
                backgroundColor: menuOpen
                  ? "var(--mac-control-hover)"
                  : undefined,
                color: "var(--mac-secondary)",
              }}
              className="inline-flex h-[20px] w-[22px] items-center justify-center rounded-full hover:bg-[var(--mac-control-hover)] hover:text-[var(--mac-label)] cursor-pointer transition-colors"
            >
              <MoreHorizontal className="h-3.5 w-3.5" />
            </button>

            {menuOpen && (
              <div
                role="menu"
                className={`apple-glass-menu absolute right-0 z-40 w-[198px] rounded-[11px] p-1 text-[12px] ${
                  openUpward ? "bottom-full mb-1.5" : "top-full mt-1.5"
                }`}
                style={{ color: "var(--mac-label)" }}
              >
                {onOpenProgress && (
                  <>
                    <button
                      type="button"
                      role="menuitem"
                      onClick={() => {
                        setMenuOpen(false);
                        onOpenProgress(worktree);
                      }}
                      className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                    >
                      <FileDiff className="h-3.5 w-3.5 shrink-0 opacity-80" />
                      <span>查看进展与改动文件</span>
                    </button>
                    <div
                      className="my-1 h-[0.5px]"
                      style={{ backgroundColor: "var(--mac-separator)" }}
                    />
                  </>
                )}

                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    onOpenExternal("antigravity", openPath);
                  }}
                  className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                >
                  <Sparkles className="h-3.5 w-3.5 shrink-0 opacity-80" />
                  <span>在 Antigravity 中打开</span>
                </button>

                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    onOpenExternal("cursor", openPath);
                  }}
                  className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                >
                  <ExternalLink className="h-3.5 w-3.5 shrink-0 opacity-80" />
                  <span>在 Cursor 中打开</span>
                </button>

                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    onOpenExternal("dsh", openPath);
                  }}
                  className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                >
                  <Sparkles className="h-3.5 w-3.5 shrink-0 opacity-80" />
                  <span>在 DSH 中打开</span>
                </button>

                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    onOpenExternal("opencode", openPath);
                  }}
                  className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                >
                  <Terminal className="h-3.5 w-3.5 shrink-0 opacity-80" />
                  <span>在 OpenCode 中打开</span>
                </button>

                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    onOpenExternal("vscode", openPath);
                  }}
                  className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                >
                  <Code2 className="h-3.5 w-3.5 shrink-0 opacity-80" />
                  <span>在 VS Code 中打开</span>
                </button>

                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    onOpenExternal("terminal", openPath);
                  }}
                  className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                >
                  <Terminal className="h-3.5 w-3.5 shrink-0 opacity-80" />
                  <span>在终端中打开</span>
                </button>

                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setMenuOpen(false);
                    onOpenExternal("finder", openPath);
                  }}
                  className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                >
                  <FolderOpen className="h-3.5 w-3.5 shrink-0 opacity-80" />
                  <span>{revealInFileManagerLabel}</span>
                </button>

                <div
                  className="my-1 h-[0.5px]"
                  style={{ backgroundColor: "var(--mac-separator)" }}
                />

                <button
                  type="button"
                  role="menuitem"
                  onClick={() => void handleCopyCommand()}
                  title={safeCmd.command}
                  className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                >
                  {copied ? (
                    <Check className="h-3.5 w-3.5 shrink-0" />
                  ) : (
                    <Copy className="h-3.5 w-3.5 shrink-0 opacity-80" />
                  )}
                  <span>{copied ? "已复制安全 Git 命令" : "复制安全 Git 命令"}</span>
                </button>
              </div>
            )}
          </div>
        </div>
      </div>

      {/* Live AI Running Session Pulse Strip (shown whenever an Agent is actively running here) */}
      {runningSession && (
        <button
          type="button"
          onClick={() => onOpenProgress?.(worktree)}
          className="mt-1.5 flex w-full items-center gap-1.5 pl-[15px] text-left text-[11px] hover:opacity-80 cursor-pointer min-w-0"
          style={{ color: "var(--mac-accent)" }}
          title={`${runningSession.agent_label} · 进行中 · ${runningSession.current_action}`}
        >
          <span
            className="h-[6px] w-[6px] shrink-0 rounded-full animate-doing-dot"
            style={{ backgroundColor: "var(--mac-accent)" }}
          />
          <span className="truncate font-medium">
            {runningSession.agent_label} · 进行中 · {runningSession.current_action}
          </span>
        </button>
      )}

      {/* Subtle 1-line commit summary when abnormal and no live session strip */}
      {!runningSession &&
        flat &&
        (totalDirty > 0 || worktree.ahead > 0 || worktree.is_orphan) &&
        worktree.head_subject && (
          <p
            className="mt-1 pl-[15px] truncate text-[11px]"
            style={{ color: "var(--mac-tertiary)" }}
            title={worktree.head_subject}
          >
            {worktree.head_subject}
          </p>
        )}
    </div>
  );
}
