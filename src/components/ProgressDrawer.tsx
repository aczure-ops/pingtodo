import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Activity,
  Check,
  CheckCircle2,
  Copy,
  ExternalLink,
  FileDiff,
  FolderOpen,
  GitBranch,
  GitCommitHorizontal,
  Loader2,
  MessageSquare,
  RefreshCw,
  StopCircle,
  Terminal,
  Wrench,
  X,
} from "lucide-react";
import type {
  ActiveAgentSession,
  AgentActivityStepKind,
  AgentConnectionStatus,
  ExternalTarget,
  HealthLevel,
  RepoWorktreeStatus,
  WorktreeProgressDetail,
} from "../types";
import {
  fileManagerShortLabel,
  revealInFileManagerLabel,
} from "../utils/platform";
import {
  formatRelativeAge,
  formatRunningElapsed,
  formatShortClock,
  matchWorktreeSessions,
  resolveSmartOpenAction,
} from "../utils/smartOpen";
import { SOURCE_TOOL_META } from "./WorktreeCard";

const HEALTH_DOT: Record<HealthLevel, string> = {
  red: "var(--mac-red)",
  yellow: "var(--mac-orange)",
  green: "var(--mac-green)",
};

function getFileStatusStyle(status: string): {
  bg: string;
  color: string;
  title: string;
} {
  switch (status) {
    case "M":
      return {
        bg: "var(--mac-orange-soft)",
        color: "var(--mac-orange)",
        title: "已修改",
      };
    case "A":
      return {
        bg: "var(--mac-green-soft)",
        color: "var(--mac-green)",
        title: "新增文件",
      };
    case "D":
      return {
        bg: "var(--mac-red-soft)",
        color: "var(--mac-red)",
        title: "已删除",
      };
    case "R":
      return {
        bg: "var(--mac-accent-soft)",
        color: "var(--mac-accent)",
        title: "重命名",
      };
    case "U":
      return {
        bg: "var(--mac-red-soft)",
        color: "var(--mac-red)",
        title: "合并冲突",
      };
    case "?":
    default:
      return {
        bg: "var(--mac-recessed-bg)",
        color: "var(--mac-secondary)",
        title: "未跟踪新文件",
      };
  }
}

function StepIcon({ kind }: { kind: AgentActivityStepKind }) {
  switch (kind) {
    case "prompt":
      return <MessageSquare className="h-3 w-3" />;
    case "tool":
      return <Wrench className="h-3 w-3" />;
    case "commit":
      return <GitCommitHorizontal className="h-3 w-3" />;
    case "stop":
      return <StopCircle className="h-3 w-3" />;
  }
}

function basenameOf(filePath: string | null): string | null {
  if (!filePath) return null;
  const parts = filePath.split(/[\\/]/).filter(Boolean);
  return parts.length > 0 ? parts[parts.length - 1] : null;
}

interface ProgressDrawerProps {
  open: boolean;
  worktree: RepoWorktreeStatus | null;
  activeSessions: ActiveAgentSession[];
  agentConnectors: AgentConnectionStatus[];
  preferredOpenTarget?: ExternalTarget | null;
  onFetchProgress: (worktreePath: string) => Promise<WorktreeProgressDetail>;
  onOpenExternal: (target: ExternalTarget, path: string) => void;
  onClose: () => void;
}

export function ProgressDrawer({
  open,
  worktree,
  activeSessions,
  agentConnectors,
  preferredOpenTarget = null,
  onFetchProgress,
  onOpenExternal,
  onClose,
}: ProgressDrawerProps) {
  const [detail, setDetail] = useState<WorktreeProgressDetail | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  const loadProgress = useCallback(async () => {
    if (!worktree) return;
    setLoading(true);
    setError(null);
    try {
      const res = await onFetchProgress(worktree.worktree_path);
      setDetail(res);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [worktree, onFetchProgress]);

  useEffect(() => {
    if (!open || !worktree) return;
    let cancelled = false;
    setDetail((prev) =>
      prev?.worktree_path === worktree.worktree_path ? prev : null,
    );
    setLoading(true);
    setError(null);
    onFetchProgress(worktree.worktree_path)
      .then((res) => {
        if (!cancelled) setDetail(res);
      })
      .catch((err) => {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : String(err));
        }
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open, worktree, onFetchProgress]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  // Merge snapshot live sessions with detail sessions so timeline updates in real time.
  const mergedSessions = useMemo(() => {
    if (!worktree) return [];
    const liveMatched = matchWorktreeSessions(worktree, activeSessions);
    const byId = new Map<string, ActiveAgentSession>();
    for (const s of detail?.active_sessions ?? []) {
      byId.set(s.session_id, s);
    }
    for (const s of liveMatched) {
      const prev = byId.get(s.session_id);
      if (!prev || s.last_active_at >= prev.last_active_at) {
        byId.set(s.session_id, s);
      }
    }
    return Array.from(byId.values()).sort((a, b) => {
      if (a.is_running !== b.is_running) return a.is_running ? -1 : 1;
      return b.last_active_at - a.last_active_at;
    });
  }, [worktree, activeSessions, detail?.active_sessions]);

  if (!open || !worktree) return null;

  const toolMeta = SOURCE_TOOL_META[worktree.source_tool];
  const smartOpen = resolveSmartOpenAction(
    worktree.source_tool,
    preferredOpenTarget,
    agentConnectors,
  );
  const openPath =
    worktree.orphan_reason === "missing_worktree_dir"
      ? worktree.main_repo_path
      : worktree.worktree_path;

  const friendlyBranch =
    worktree.branch === "(detached)"
      ? "临时分支"
      : worktree.branch === "(unborn)"
        ? "新仓库"
        : worktree.branch;

  const statusCmd = `git -C "${openPath}" status -sb`;
  const changedFiles = detail?.changed_files ?? [];
  const recentCommits = detail?.recent_commits ?? [];
  const hasRunningSession = mergedSessions.some((s) => s.is_running);

  const handleCopy = async (key: string, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedKey(key);
      window.setTimeout(() => {
        setCopiedKey((prev) => (prev === key ? null : prev));
      }, 1500);
    } catch {
      // Ignore clipboard failure
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex justify-end bg-black/35 backdrop-blur-[3px]"
      onClick={onClose}
    >
      <aside
        onClick={(e) => e.stopPropagation()}
        style={{
          backgroundColor: "var(--mac-canvas-bg)",
          borderLeft: "0.5px solid var(--mac-separator-strong)",
          boxShadow: "-16px 0 44px rgba(0, 0, 0, 0.28)",
          color: "var(--mac-label)",
        }}
        className="animate-drawer-slide-in flex h-full w-full max-w-[540px] flex-col"
      >
        {/* Block 1: Apple Liquid Glass Header */}
        <header
          className="apple-glass-toolbar px-5 pt-4 pb-3.5 shrink-0 space-y-2.5"
        >
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0 flex-1 space-y-1">
              <div className="flex items-center gap-2 min-w-0">
                <span
                  className="h-2.5 w-2.5 shrink-0 rounded-full"
                  style={{ backgroundColor: HEALTH_DOT[worktree.health_level] }}
                />
                <h2 className="text-[16px] font-bold tracking-[-0.02em] truncate">
                  {worktree.repo_name}
                </h2>
              </div>

              <div className="flex flex-wrap items-center gap-1.5 pl-[18px]">
                <span
                  style={{
                    backgroundColor: "var(--mac-recessed-bg)",
                    color: "var(--mac-label)",
                  }}
                  className="inline-flex items-center gap-1 rounded-full px-2 py-[1.5px] font-mono-code text-[11px]"
                  title={worktree.branch}
                >
                  <GitBranch className="h-3 w-3 opacity-65" />
                  <span className="max-w-[180px] truncate">{friendlyBranch}</span>
                </span>
                <span
                  style={{
                    backgroundColor: "var(--mac-recessed-bg)",
                    color: "var(--mac-secondary)",
                  }}
                  className="inline-flex items-center rounded-full px-2 py-[1.5px] text-[11px] font-medium"
                >
                  {toolMeta.label}
                </span>
                {worktree.ahead > 0 && (
                  <span
                    style={{
                      backgroundColor: "var(--mac-accent-soft)",
                      color: "var(--mac-accent)",
                    }}
                    className="rounded-full px-2 py-[1.5px] text-[10.5px] font-medium tabular-nums"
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
                    className="rounded-full px-2 py-[1.5px] text-[10.5px] font-medium tabular-nums"
                  >
                    落后 {worktree.behind}
                  </span>
                )}
              </div>
            </div>

            <div className="flex items-center gap-1.5 shrink-0">
              <button
                type="button"
                onClick={() => onOpenExternal(smartOpen.target, openPath)}
                className="mac-btn-primary !py-1.5 !px-3 !text-[12px]"
                title={`${smartOpen.drawerLabel}：${openPath}`}
              >
                <ExternalLink className="h-3.5 w-3.5" />
                <span>{smartOpen.drawerLabel}</span>
              </button>
              <button
                type="button"
                disabled={loading}
                onClick={() => void loadProgress()}
                title="刷新改动文件与提交记录"
                className="apple-glass-pill !p-1.5"
              >
                <RefreshCw
                  className={`h-3.5 w-3.5 opacity-75 ${loading ? "animate-spin" : ""}`}
                />
              </button>
              <button
                type="button"
                onClick={onClose}
                title="关闭 (Esc)"
                className="apple-glass-pill !p-1.5"
              >
                <X className="h-3.5 w-3.5 opacity-75" />
              </button>
            </div>
          </div>

          <div
            className="flex items-center justify-between gap-2 pl-[18px] text-[11px]"
            style={{ color: "var(--mac-tertiary)" }}
          >
            <span
              className="truncate font-mono-code select-text"
              title={worktree.worktree_path}
            >
              {worktree.worktree_path}
            </span>
            <div className="flex items-center gap-2 shrink-0">
              <button
                type="button"
                onClick={() => onOpenExternal("terminal", openPath)}
                className="inline-flex items-center gap-1 hover:text-[var(--mac-label)] cursor-pointer"
                title="在终端中打开"
              >
                <Terminal className="h-3 w-3" />
                <span>终端</span>
              </button>
              <button
                type="button"
                onClick={() => onOpenExternal("finder", openPath)}
                className="inline-flex items-center gap-1 hover:text-[var(--mac-label)] cursor-pointer"
                title={revealInFileManagerLabel}
              >
                <FolderOpen className="h-3 w-3" />
                <span>{fileManagerShortLabel}</span>
              </button>
            </div>
          </div>
        </header>

        {/* Scrollable Body: AI Activity + Changed Files + Recent Commits */}
        <div className="flex-1 min-h-0 overflow-y-auto sc-scroll px-5 py-4 space-y-5">
          {error && (
            <div
              style={{
                backgroundColor: "var(--mac-red-soft)",
                color: "var(--mac-red)",
              }}
              className="rounded-[11px] px-3.5 py-2.5 text-[12px]"
            >
              读取工作树详情失败：{error}
            </div>
          )}

          {/* Block 2: 实时 AI 活动轨迹 */}
          <section className="space-y-2.5">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-1.5">
                <Activity
                  className="h-3.5 w-3.5"
                  style={{
                    color: hasRunningSession
                      ? "var(--mac-accent)"
                      : "var(--mac-secondary)",
                  }}
                />
                <h3
                  className="text-[12.5px] font-semibold tracking-[-0.01em]"
                  style={{ color: "var(--mac-label)" }}
                >
                  实时 AI 活动轨迹
                </h3>
              </div>
              {hasRunningSession && (
                <span
                  style={{
                    backgroundColor: "var(--mac-accent-soft)",
                    color: "var(--mac-accent)",
                  }}
                  className="inline-flex items-center gap-1.5 rounded-full px-2 py-[1.5px] text-[10.5px] font-semibold"
                >
                  <span
                    className="h-1.5 w-1.5 rounded-full animate-doing-dot"
                    style={{ backgroundColor: "var(--mac-accent)" }}
                  />
                  实时同步中
                </span>
              )}
            </div>

            {mergedSessions.length === 0 ? (
              <div
                style={{
                  backgroundColor: "var(--mac-sidebar-bg)",
                  borderColor: "var(--mac-separator)",
                  color: "var(--mac-tertiary)",
                }}
                className="rounded-[12px] border px-3.5 py-3 text-[12px] leading-relaxed"
              >
                近 2 小时暂无关联的 AI 实时活动记录。接入 Claude Code / Codex / Cursor Hooks 后，每次指令、文件修改与回合状态都会自动呈现在这里。
              </div>
            ) : (
              <div className="space-y-2.5">
                {mergedSessions.slice(0, 3).map((session) => {
                  const reversedSteps = [...session.steps].reverse();
                  return (
                    <div
                      key={session.session_id}
                      style={{
                        backgroundColor: session.is_running
                          ? "var(--mac-accent-soft)"
                          : "var(--mac-sidebar-bg)",
                        boxShadow: session.is_running
                          ? "inset 0 0.5px 0 var(--mac-specular), 0 0 0 0.5px rgba(0, 122, 255, 0.22)"
                          : "0 0 0 0.5px var(--mac-separator)",
                      }}
                      className="rounded-[13px] p-3.5 space-y-2.5"
                    >
                      <div className="flex items-center justify-between gap-2">
                        <div className="flex items-center gap-2 min-w-0">
                          <span
                            className={`h-2 w-2 shrink-0 rounded-full ${
                              session.is_running ? "animate-doing-dot" : ""
                            }`}
                            style={{
                              backgroundColor: session.is_running
                                ? "var(--mac-accent)"
                                : "var(--mac-tertiary)",
                            }}
                          />
                          <span className="text-[12.5px] font-semibold truncate">
                            {session.agent_label}
                            {" · "}
                            {session.is_running
                              ? `运行中 ${formatRunningElapsed(session.started_at)}`
                              : `已收敛 · ${formatRelativeAge(session.last_active_at)}`}
                          </span>
                        </div>
                        <span
                          className="shrink-0 text-[10.5px] tabular-nums"
                          style={{ color: "var(--mac-tertiary)" }}
                        >
                          最近 {formatRelativeAge(session.last_active_at)}
                        </span>
                      </div>

                      {reversedSteps.length > 0 && (
                        <ol className="space-y-1.5 pl-0.5">
                          {reversedSteps.map((step, idx) => {
                            const fileBase = basenameOf(step.file_path);
                            const isLatest = idx === 0 && session.is_running;
                            return (
                              <li
                                key={`${step.timestamp}-${idx}`}
                                className="flex items-start gap-2 text-[11.5px]"
                              >
                                <span
                                  className="mt-[2px] flex h-4 w-4 shrink-0 items-center justify-center rounded-full"
                                  style={{
                                    backgroundColor: isLatest
                                      ? "var(--mac-accent)"
                                      : "var(--mac-recessed-bg)",
                                    color: isLatest
                                      ? "#ffffff"
                                      : "var(--mac-secondary)",
                                  }}
                                >
                                  <StepIcon kind={step.kind} />
                                </span>
                                <div className="min-w-0 flex-1 leading-snug">
                                  <span
                                    style={{
                                      color: isLatest
                                        ? "var(--mac-label)"
                                        : "var(--mac-secondary)",
                                    }}
                                    className={
                                      isLatest ? "font-medium" : "font-normal"
                                    }
                                  >
                                    {step.summary}
                                  </span>
                                  {fileBase &&
                                    !step.summary.includes(fileBase) && (
                                      <span
                                        style={{
                                          backgroundColor:
                                            "var(--mac-recessed-bg)",
                                          color: "var(--mac-tertiary)",
                                        }}
                                        className="ml-1.5 inline-block rounded px-1.5 py-[0.5px] font-mono-code text-[10px]"
                                        title={step.file_path ?? undefined}
                                      >
                                        {fileBase}
                                      </span>
                                    )}
                                </div>
                                <span
                                  className="shrink-0 font-mono-code text-[10px] tabular-nums pt-[1px]"
                                  style={{ color: "var(--mac-tertiary)" }}
                                >
                                  {formatShortClock(step.timestamp)}
                                </span>
                              </li>
                            );
                          })}
                        </ol>
                      )}
                    </div>
                  );
                })}
              </div>
            )}
          </section>

          {/* Block 3: 未提交改动清单 */}
          <section className="space-y-2.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5 min-w-0">
                <FileDiff
                  className="h-3.5 w-3.5 shrink-0"
                  style={{ color: "var(--mac-orange)" }}
                />
                <h3 className="text-[12.5px] font-semibold tracking-[-0.01em]">
                  未提交改动
                </h3>
                <span
                  style={{
                    backgroundColor: "var(--mac-recessed-bg)",
                    color: "var(--mac-secondary)",
                  }}
                  className="rounded-full px-2 py-[1px] text-[10.5px] font-medium tabular-nums"
                >
                  {changedFiles.length >= 50
                    ? "50+ 个文件"
                    : `${changedFiles.length} 个文件`}
                </span>
              </div>

              <button
                type="button"
                onClick={() => void handleCopy("status-cmd", statusCmd)}
                title={statusCmd}
                className="apple-glass-pill !py-[3px] !px-2.5 !text-[11px]"
              >
                {copiedKey === "status-cmd" ? (
                  <>
                    <Check
                      className="h-3 w-3"
                      style={{ color: "var(--mac-green)" }}
                    />
                    <span style={{ color: "var(--mac-green)" }}>已复制</span>
                  </>
                ) : (
                  <>
                    <Copy className="h-3 w-3 opacity-70" />
                    <span className="font-mono-code">git status -sb</span>
                  </>
                )}
              </button>
            </div>

            {loading && !detail ? (
              <div
                className="flex items-center justify-center gap-2 rounded-[12px] py-8 text-[12px]"
                style={{
                  backgroundColor: "var(--mac-sidebar-bg)",
                  color: "var(--mac-tertiary)",
                }}
              >
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
                <span>正在只读扫描未提交文件与提交历史…</span>
              </div>
            ) : changedFiles.length === 0 ? (
              <div
                style={{
                  backgroundColor: "var(--mac-green-soft)",
                  color: "var(--mac-green)",
                }}
                className="flex items-center gap-2 rounded-[12px] px-3.5 py-2.5 text-[12px] font-medium"
              >
                <CheckCircle2 className="h-4 w-4 shrink-0" />
                <span>工作区干净，暂无未提交改动</span>
              </div>
            ) : (
              <div
                style={{
                  backgroundColor: "var(--mac-sidebar-bg)",
                  borderColor: "var(--mac-separator)",
                }}
                className="rounded-[12px] border divide-y divide-[var(--mac-separator)] overflow-hidden"
              >
                {changedFiles.map((file, idx) => {
                  const st = getFileStatusStyle(file.status);
                  return (
                    <div
                      key={`${file.status}-${file.path}-${idx}`}
                      className="flex items-center gap-2.5 px-3 py-2 hover:bg-[var(--mac-control-bg)] transition-colors"
                    >
                      <span
                        style={{
                          backgroundColor: st.bg,
                          color: st.color,
                        }}
                        title={st.title}
                        className="inline-flex h-[18px] w-[20px] shrink-0 items-center justify-center rounded-[5px] font-mono-code text-[10.5px] font-bold"
                      >
                        {file.status}
                      </span>
                      <span
                        className="min-w-0 flex-1 font-mono-code text-[12px] break-all select-text"
                        style={{ color: "var(--mac-label)" }}
                        title={file.path}
                      >
                        {file.path}
                      </span>
                    </div>
                  );
                })}
              </div>
            )}

            {/* Optional safe suggested command (e.g., push / prune / remove) */}
            {detail?.suggested_command &&
              detail.suggested_command !== statusCmd && (
                <div
                  style={{
                    backgroundColor: "var(--mac-recessed-bg)",
                  }}
                  className="flex items-center justify-between gap-2 rounded-[10px] px-3 py-2 text-[11.5px]"
                >
                  <code
                    className="min-w-0 flex-1 truncate font-mono-code text-[11px]"
                    style={{ color: "var(--mac-secondary)" }}
                    title={detail.suggested_command}
                  >
                    {detail.suggested_command}
                  </code>
                  <button
                    type="button"
                    onClick={() =>
                      void handleCopy("suggested-cmd", detail.suggested_command!)
                    }
                    className="shrink-0 font-medium hover:underline cursor-pointer"
                    style={{
                      color:
                        copiedKey === "suggested-cmd"
                          ? "var(--mac-green)"
                          : "var(--mac-accent)",
                    }}
                  >
                    {copiedKey === "suggested-cmd"
                      ? "已复制"
                      : (detail.suggested_command_label ?? "复制命令")}
                  </button>
                </div>
              )}
          </section>

          {/* Block 4: 最近提交时间线（最新 8 条 Commit） */}
          <section className="space-y-2.5 pb-2">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-1.5">
                <GitCommitHorizontal
                  className="h-3.5 w-3.5"
                  style={{ color: "var(--mac-accent)" }}
                />
                <h3 className="text-[12.5px] font-semibold tracking-[-0.01em]">
                  最近提交
                </h3>
              </div>
              <span
                className="text-[11px] tabular-nums"
                style={{ color: "var(--mac-tertiary)" }}
              >
                最新 {recentCommits.length} 条
              </span>
            </div>

            {loading && !detail ? (
              <div
                className="rounded-[12px] py-6 text-center text-[12px]"
                style={{
                  backgroundColor: "var(--mac-sidebar-bg)",
                  color: "var(--mac-tertiary)",
                }}
              >
                正在加载提交时间线…
              </div>
            ) : recentCommits.length === 0 ? (
              <div
                style={{
                  backgroundColor: "var(--mac-sidebar-bg)",
                  borderColor: "var(--mac-separator)",
                  color: "var(--mac-tertiary)",
                }}
                className="rounded-[12px] border px-3.5 py-3 text-[12px]"
              >
                当前工作树暂无提交记录。
              </div>
            ) : (
              <div
                style={{
                  backgroundColor: "var(--mac-sidebar-bg)",
                  borderColor: "var(--mac-separator)",
                }}
                className="rounded-[12px] border px-3.5 py-3"
              >
                <ol className="space-y-3">
                  {recentCommits.map((commit, idx) => {
                    const isHead = idx === 0;
                    const hasStats =
                      commit.insertions !== null || commit.deletions !== null;
                    const shaCopyKey = `sha-${commit.sha}`;
                    return (
                      <li
                        key={commit.sha}
                        className="relative flex items-start gap-2.5"
                      >
                        {/* Vertical connector line */}
                        {idx < recentCommits.length - 1 && (
                          <span
                            className="absolute left-[4.5px] top-[14px] bottom-[-14px] w-[1px]"
                            style={{ backgroundColor: "var(--mac-separator-strong)" }}
                          />
                        )}
                        <span
                          className="relative mt-[5px] h-[10px] w-[10px] shrink-0 rounded-full border-2"
                          style={{
                            backgroundColor: isHead
                              ? "var(--mac-accent)"
                              : "var(--mac-sidebar-bg)",
                            borderColor: isHead
                              ? "var(--mac-accent)"
                              : "var(--mac-separator-strong)",
                          }}
                        />

                        <div className="min-w-0 flex-1 space-y-1">
                          <div className="flex flex-wrap items-center justify-between gap-1.5">
                            <div className="flex items-center gap-1.5">
                              <button
                                type="button"
                                onClick={() =>
                                  void handleCopy(shaCopyKey, commit.sha)
                                }
                                title={`点击复制完整 SHA：${commit.sha}`}
                                style={{
                                  backgroundColor:
                                    copiedKey === shaCopyKey
                                      ? "var(--mac-green-soft)"
                                      : "var(--mac-recessed-bg)",
                                  color:
                                    copiedKey === shaCopyKey
                                      ? "var(--mac-green)"
                                      : "var(--mac-accent)",
                                }}
                                className="rounded px-1.5 py-[0.5px] font-mono-code text-[10.5px] font-medium cursor-pointer hover:opacity-80"
                              >
                                {copiedKey === shaCopyKey
                                  ? "已复制"
                                  : commit.short_sha}
                              </button>
                              <span
                                className="text-[11px] tabular-nums"
                                style={{ color: "var(--mac-tertiary)" }}
                              >
                                {formatRelativeAge(commit.timestamp)}
                              </span>
                            </div>

                            {hasStats && (
                              <div className="inline-flex items-center gap-1 font-mono-code text-[10.5px] tabular-nums">
                                {commit.insertions !== null && (
                                  <span
                                    style={{
                                      backgroundColor: "var(--mac-green-soft)",
                                      color: "var(--mac-green)",
                                    }}
                                    className="rounded-full px-1.5 py-[0.5px] font-medium"
                                  >
                                    +{commit.insertions}
                                  </span>
                                )}
                                {commit.deletions !== null && (
                                  <span
                                    style={{
                                      backgroundColor: "var(--mac-red-soft)",
                                      color: "var(--mac-red)",
                                    }}
                                    className="rounded-full px-1.5 py-[0.5px] font-medium"
                                  >
                                    -{commit.deletions}
                                  </span>
                                )}
                              </div>
                            )}
                          </div>

                          <p
                            className="text-[12.5px] leading-snug break-words"
                            style={{ color: "var(--mac-label)" }}
                          >
                            {commit.subject || "(无提交说明)"}
                          </p>
                        </div>
                      </li>
                    );
                  })}
                </ol>
              </div>
            )}
          </section>
        </div>
      </aside>
    </div>
  );
}
