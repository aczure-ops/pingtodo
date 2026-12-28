import { type FormEvent, useEffect, useMemo, useState } from "react";
import {
  AlertCircle,
  Check,
  ChevronDown,
  ChevronRight,
  ExternalLink,
  Flame,
  GitCommitHorizontal,
  History,
  Maximize2,
  Pin,
  Plus,
  RefreshCw,
  Settings,
  X,
} from "lucide-react";
import { TodoStream } from "../components/TodoStream";
import { WorktreeCard } from "../components/WorktreeCard";
import type { SidecarStore } from "../hooks/useSidecarStore";
import type {
  RepoWorktreeStatus,
  TodoItem,
  TodoPriority,
  TrayState,
} from "../types";
import {
  matchWorktreeSessions,
  partitionWorktreesByRecency,
} from "../utils/smartOpen";
import { getProjectTone } from "../utils/autoClassify";
import { formatShortcutLabel } from "../utils/platform";

type PopoverTab = "todos" | "projects" | "inbox";

const TRAY_DOT_COLOR: Record<TrayState, string> = {
  critical: "var(--mac-red)",
  warning: "var(--mac-orange)",
  doing: "var(--mac-accent)",
  healthy: "var(--mac-green)",
};

function formatWaitAge(tsSec: number): string {
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - tsSec);
  if (diff < 60) return "刚刚";
  if (diff < 3600) return `${Math.floor(diff / 60)}m 前`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h 前`;
  return `${Math.floor(diff / 86400)}d 前`;
}

interface TrayPopoverProps {
  store: SidecarStore;
  onOpenSettings: () => void;
  onOpenTriage: (items: TodoItem[]) => void;
  onOpenProgress?: (worktree: RepoWorktreeStatus) => void;
}

export function TrayPopover({
  store,
  onOpenSettings,
  onOpenTriage,
  onOpenProgress,
}: TrayPopoverProps) {
  const [activeTab, setActiveTab] = useState<PopoverTab>("todos");
  const [onlyAbnormal, setOnlyAbnormal] = useState(false);
  const [staleExpanded, setStaleExpanded] = useState(false);
  const [pinned, setPinned] = useState(false);
  const [selectedIndex, setSelectedIndex] = useState<number | null>(null);
  const [quickInput, setQuickInput] = useState("");
  const [quickPriority, setQuickPriority] = useState<TodoPriority>("P1");

  const { snapshot, sortedWorktrees, verifySuggestions, config, isReadOnly } =
    store;

  // Make root background transparent so macOS renders authentic 14px rounded popover corners
  useEffect(() => {
    document.documentElement.classList.add("is-popover");
    return () => {
      document.documentElement.classList.remove("is-popover");
    };
  }, []);

  const attentionWorktrees = useMemo(
    () =>
      sortedWorktrees.filter(
        (wt) => wt.health_level !== "green" || wt.linked_todo_ids.length > 0,
      ),
    [sortedWorktrees],
  );

  const visibleWorktrees = onlyAbnormal ? attentionWorktrees : sortedWorktrees;

  const { recentWorktrees, staleWorktrees } = useMemo(() => {
    const doingIds = new Set<string>();
    for (const it of snapshot.todo_doc.items) {
      if (it.status === "doing") doingIds.add(it.id);
    }
    return partitionWorktreesByRecency(visibleWorktrees, doingIds);
  }, [visibleWorktrees, snapshot.todo_doc.items]);

  const recentAbnormalCount = useMemo(
    () =>
      recentWorktrees.filter(
        (wt) => wt.health_level !== "green" || wt.linked_todo_ids.length > 0,
      ).length,
    [recentWorktrees],
  );

  const popoverTodos = useMemo(() => {
    return [...snapshot.todo_doc.items].sort((a, b) => {
      if (a.status === "doing" && b.status !== "doing") return -1;
      if (b.status === "doing" && a.status !== "doing") return 1;
      if (a.status === "done" && b.status !== "done") return 1;
      if (b.status === "done" && a.status !== "done") return -1;
      return a.priority.localeCompare(b.priority);
    });
  }, [snapshot.todo_doc.items]);

  const triageItems = useMemo(
    () => snapshot.todo_doc.items.filter((i) => i.triage_required),
    [snapshot.todo_doc.items],
  );

  const activeAlerts = useMemo(
    () => snapshot.ops_alerts.filter((a) => !a.acknowledged),
    [snapshot.ops_alerts],
  );

  const waitingReviews = snapshot.waiting_reviews ?? [];
  const inboxCount = waitingReviews.length + activeAlerts.length;
  const incompleteTodoCount = popoverTodos.filter(
    (t) => t.status === "pending" || t.status === "doing",
  ).length;

  const selectedTodo =
    selectedIndex !== null ? (popoverTodos[selectedIndex] ?? null) : null;

  const handleTogglePin = () => {
    const next = !pinned;
    setPinned(next);
    void store.setPopoverPinned(next);
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const isInput =
        target?.tagName === "INPUT" ||
        target?.tagName === "TEXTAREA" ||
        target?.isContentEditable;

      if (e.key === "Escape") {
        e.preventDefault();
        if (!pinned) void store.hidePopoverWindow();
        return;
      }

      if (isInput || activeTab !== "todos") return;

      if (e.key === "ArrowDown") {
        e.preventDefault();
        setSelectedIndex((idx) => {
          if (popoverTodos.length === 0) return null;
          if (idx === null) return 0;
          return (idx + 1) % popoverTodos.length;
        });
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        setSelectedIndex((idx) => {
          if (popoverTodos.length === 0) return null;
          if (idx === null) return popoverTodos.length - 1;
          return (idx - 1 + popoverTodos.length) % popoverTodos.length;
        });
      } else if (e.key === " " && selectedTodo && !isReadOnly) {
        e.preventDefault();
        void store.toggleTodo(selectedTodo);
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [popoverTodos.length, selectedTodo, pinned, isReadOnly, store, activeTab]);

  const handleQuickAdd = (e: FormEvent) => {
    e.preventDefault();
    if (!quickInput.trim() || isReadOnly) return;
    void store.addTodo(quickInput, quickPriority);
    setQuickInput("");
    setActiveTab("todos");
  };

  return (
    <div className="flex h-screen w-full items-stretch justify-center p-1.5 bg-transparent">
      {/* Authentic macOS Menu Bar Floating Rounded Popover (Tailscale / Control Center style) */}
      <div
        className="flex h-full w-full flex-col rounded-[14px] overflow-hidden"
        style={{
          backgroundColor: "var(--mac-canvas-bg)",
          boxShadow:
            "inset 0 0.5px 0 var(--mac-specular), 0 0 0 0.5px var(--mac-separator-strong), 0 18px 40px rgba(0,0,0,0.36)",
          color: "var(--mac-label)",
        }}
      >
        {/* Top Compact Utility Bar */}
        <header
          className="flex items-center justify-between gap-2 px-3.5 pt-3 pb-2 shrink-0"
          style={{
            backgroundColor: "var(--mac-toolbar-bg)",
            borderBottom: "0.5px solid var(--mac-separator)",
          }}
        >
          <div className="flex items-center gap-2 min-w-0">
            <span
              className={`h-2 w-2 rounded-full shrink-0 ${
                snapshot.tray_pill.state === "doing" ? "animate-doing-dot" : ""
              }`}
              style={{
                backgroundColor: TRAY_DOT_COLOR[snapshot.tray_pill.state],
              }}
            />
            <span className="text-[13px] font-semibold tracking-[-0.015em]">
              PingTodo
            </span>
            <span
              className="text-[11px] tabular-nums"
              style={{ color: "var(--mac-tertiary)" }}
            >
              {snapshot.todo_doc.date.slice(5)}
            </span>
          </div>

          <div className="flex items-center gap-0.5 shrink-0">
            <button
              type="button"
              onClick={handleTogglePin}
              title={pinned ? "取消固定" : "固定悬浮窗（点击外部不自动收起）"}
              style={
                pinned
                  ? {
                      backgroundColor: "var(--mac-accent-soft)",
                      color: "var(--mac-accent)",
                    }
                  : undefined
              }
              className="rounded-full p-1.5 text-[var(--mac-secondary)] hover:bg-[var(--mac-control-hover)] hover:text-[var(--mac-label)] transition-colors cursor-pointer"
            >
              <Pin className="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              onClick={() => void store.openCockpitWindow()}
              title="打开完整主窗口"
              className="rounded-full p-1.5 text-[var(--mac-secondary)] hover:bg-[var(--mac-control-hover)] hover:text-[var(--mac-label)] transition-colors cursor-pointer"
            >
              <Maximize2 className="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              onClick={onOpenSettings}
              title="偏好设置"
              className="rounded-full p-1.5 text-[var(--mac-secondary)] hover:bg-[var(--mac-control-hover)] hover:text-[var(--mac-label)] transition-colors cursor-pointer"
            >
              <Settings className="h-3.5 w-3.5" />
            </button>
          </div>
        </header>

        {/* Native macOS Segmented Navigation Bar: 待办 | 验收/提醒 | 项目 (Zero Stacked Banners!) */}
        <div
          className="px-3.5 py-2 shrink-0"
          style={{
            backgroundColor: "var(--mac-toolbar-bg)",
            borderBottom: "0.5px solid var(--mac-separator)",
          }}
        >
          <div className="mac-segmented w-full grid grid-cols-3" role="tablist">
            <button
              type="button"
              role="tab"
              data-active={activeTab === "todos"}
              onClick={() => setActiveTab("todos")}
              className="mac-segment-btn !py-[4px] !text-[11.5px] tabular-nums"
            >
              <span>今日待办</span>
              <span
                className="text-[10.5px]"
                style={{ color: "var(--mac-tertiary)" }}
              >
                {incompleteTodoCount}
              </span>
            </button>

            <button
              type="button"
              role="tab"
              data-active={activeTab === "inbox"}
              onClick={() => setActiveTab("inbox")}
              className="mac-segment-btn !py-[4px] !text-[11.5px] tabular-nums"
            >
              {inboxCount > 0 && (
                <span
                  className="h-1.5 w-1.5 rounded-full"
                  style={{
                    backgroundColor:
                      activeAlerts.length > 0
                        ? "var(--mac-red)"
                        : "var(--mac-accent)",
                  }}
                />
              )}
              <span>待验收</span>
              <span
                className="text-[10.5px]"
                style={{ color: "var(--mac-tertiary)" }}
              >
                {inboxCount}
              </span>
            </button>

            <button
              type="button"
              role="tab"
              data-active={activeTab === "projects"}
              onClick={() => setActiveTab("projects")}
              className="mac-segment-btn !py-[4px] !text-[11.5px] tabular-nums"
            >
              {recentAbnormalCount > 0 && (
                <span
                  className="h-1.5 w-1.5 rounded-full"
                  style={{ backgroundColor: "var(--mac-orange)" }}
                />
              )}
              <span>项目</span>
              <span
                className="text-[10.5px]"
                style={{ color: "var(--mac-tertiary)" }}
              >
                {recentWorktrees.length}
              </span>
            </button>
          </div>
        </div>

        {/* Commit Auto-Verify One-Line Toast (only when triggered) */}
        {verifySuggestions.length > 0 && !isReadOnly && (
          <div
            className="flex items-center justify-between gap-2 px-3.5 py-1.5 shrink-0"
            style={{
              backgroundColor: "var(--mac-green-soft)",
              borderBottom: "0.5px solid var(--mac-separator)",
            }}
          >
            <div
              className="flex items-center gap-1.5 min-w-0 text-[11px]"
              style={{ color: "var(--mac-green)" }}
            >
              <GitCommitHorizontal className="h-3.5 w-3.5 shrink-0" />
              <span className="truncate">
                已完成「{verifySuggestions[0].todo_title}」？
              </span>
            </div>
            <div className="flex items-center gap-1 shrink-0">
              <button
                type="button"
                onClick={() =>
                  void store.acceptCommitSuggest(verifySuggestions[0], false)
                }
                className="mac-btn-primary !p-1"
              >
                <Check className="h-3 w-3" />
              </button>
              <button
                type="button"
                onClick={() =>
                  void store.acceptCommitSuggest(verifySuggestions[0], true)
                }
                className="rounded-full p-0.5 hover:opacity-75 cursor-pointer"
                style={{ color: "var(--mac-secondary)" }}
              >
                <X className="h-3 w-3" />
              </button>
            </div>
          </div>
        )}

        {/* Clean Scrollable Content Pane (No chunky scrollbar!) */}
        <div className="flex-1 min-h-0 overflow-y-auto sc-scroll-clean px-3.5 py-3">
          {/* TAB 1: Today's Todos */}
          {activeTab === "todos" && (
            <div className="space-y-2.5">
              {triageItems.length > 0 && !isReadOnly && (
                <div className="flex justify-end">
                  <button
                    type="button"
                    onClick={() => onOpenTriage(triageItems)}
                    style={{
                      backgroundColor: "var(--mac-orange-soft)",
                      color: "var(--mac-orange)",
                    }}
                    className="inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[10.5px] font-medium hover:opacity-85 cursor-pointer tabular-nums"
                  >
                    <Flame className="h-2.5 w-2.5" />
                    待整理 ({triageItems.length})
                  </button>
                </div>
              )}

              <TodoStream
                items={popoverTodos}
                flashingTodoId={store.flashingTodoId}
                selectedTodoId={selectedTodo?.id ?? null}
                isReadOnly={isReadOnly}
                compact
                worktrees={snapshot.worktrees}
                activeSessions={snapshot.active_sessions ?? []}
                matchedSessions={snapshot.matched_sessions}
                showSearch={false}
                showFilters
                showQuickAdd={false}
                onToggle={(item) => void store.toggleTodo(item)}
                onMarkDoing={(item) => void store.markTodoDoing(item)}
                onHandoffTodo={(item, agent, mode) =>
                  void store.handoffTodoToAgent(item.id, agent, mode)
                }
                onAdd={(raw, p) => void store.addTodo(raw, p)}
                onOpenTriage={(item) => onOpenTriage([item])}
                onSelectTodo={(item) => {
                  const idx = popoverTodos.findIndex((t) => t.id === item.id);
                  if (idx >= 0) setSelectedIndex(idx);
                }}
              />
            </div>
          )}

          {/* TAB 2: Waiting on You + Daily Ops Alerts */}
          {activeTab === "inbox" && (
            <div className="space-y-3">
              {inboxCount === 0 ? (
                <div
                  className="py-16 text-center text-[12.5px]"
                  style={{ color: "var(--mac-tertiary)" }}
                >
                  全部已处理，暂无待验收或告警。
                </div>
              ) : (
                <>
                  {waitingReviews.length > 0 && (
                    <section className="space-y-2">
                      <h3
                        className="text-[11px] font-semibold px-1"
                        style={{ color: "var(--mac-secondary)" }}
                      >
                        AI 已完工 · 待你验收 ({waitingReviews.length})
                      </h3>
                      <div className="space-y-2">
                        {waitingReviews.map((review) => (
                          <div
                            key={review.id}
                            style={{
                              backgroundColor: "var(--mac-recessed-bg)",
                            }}
                            className="rounded-[11px] p-3 space-y-1.5"
                          >
                            <div className="flex items-center justify-between gap-2">
                              <div className="flex items-center gap-1.5">
                                <span
                                  style={{
                                    backgroundColor: "var(--mac-accent-soft)",
                                    color: "var(--mac-accent)",
                                  }}
                                  className="rounded-full px-2 py-[1px] text-[10px] font-semibold"
                                >
                                  {review.agent_label}
                                </span>
                                {review.repo_name && (() => {
                                  const projTone = getProjectTone(review.repo_name);
                                  return (
                                    <span
                                      style={{
                                        backgroundColor: projTone.bg,
                                        color: projTone.fg,
                                      }}
                                      className="inline-flex items-center gap-1 rounded-full px-2 py-[1px] font-mono-code text-[10px] font-semibold"
                                    >
                                      <span
                                        className="h-1.5 w-1.5 rounded-full shrink-0"
                                        style={{ backgroundColor: projTone.dot }}
                                      />
                                      @{review.repo_name}
                                    </span>
                                  );
                                })()}
                                {review.pending_blocker ? (
                                  <span
                                    style={{
                                      backgroundColor: "var(--mac-orange-soft)",
                                      color: "var(--mac-orange)",
                                    }}
                                    className="rounded-full px-1.5 py-[1px] text-[10px] font-semibold"
                                  >
                                    有未完成项
                                  </span>
                                ) : review.waiting_kind === "needs_decision" ? (
                                  <span
                                    style={{
                                      backgroundColor: "var(--mac-purple-soft)",
                                      color: "var(--mac-purple)",
                                    }}
                                    className="rounded-full px-1.5 py-[1px] text-[10px] font-semibold"
                                  >
                                    等你拍板
                                  </span>
                                ) : null}
                              </div>
                              <span
                                className="text-[10.5px] tabular-nums"
                                style={{ color: "var(--mac-tertiary)" }}
                              >
                                {formatWaitAge(review.finished_at)}
                              </span>
                            </div>
                            <p className="text-[12.5px] font-semibold leading-snug">
                              {review.title}
                            </p>
                            {review.summary && (
                              <p
                                className="text-[11.5px] leading-relaxed line-clamp-2"
                                style={{ color: "var(--mac-secondary)" }}
                              >
                                {review.summary}
                              </p>
                            )}
                            {review.pending_blocker && (
                              <div
                                style={{
                                  backgroundColor: "var(--mac-orange-soft)",
                                  color: "var(--mac-orange)",
                                }}
                                className="rounded-[8px] px-2.5 py-1.5 text-[11px] leading-[1.4] line-clamp-2"
                              >
                                <strong className="font-semibold">
                                  待你跟进：
                                </strong>
                                {review.pending_blocker}
                              </div>
                            )}
                            <div className="flex items-center gap-2 pt-1">
                              {review.target_path ? (
                                <button
                                  type="button"
                                  onClick={() =>
                                    void store.openExternal(
                                      "open_file",
                                      review.target_path!,
                                    )
                                  }
                                  className="mac-btn-primary !py-0.5 !px-2.5 !text-[11px]"
                                >
                                  <ExternalLink className="h-3 w-3" />
                                  <span>去看看</span>
                                </button>
                              ) : (
                                review.session_id &&
                                !isReadOnly && (
                                  <button
                                    type="button"
                                    onClick={() =>
                                      void store.focusWaitingReviewSession(
                                        review.id,
                                      )
                                    }
                                    className="mac-btn !py-0.5 !px-2.5 !text-[11px]"
                                    style={{ color: "var(--mac-accent)" }}
                                  >
                                    <ExternalLink className="h-3 w-3" />
                                    <span>回原会话</span>
                                  </button>
                                )
                              )}
                              {!isReadOnly && (
                                <>
                                  <button
                                    type="button"
                                    onClick={() =>
                                      void store.resolveWaitingReview(
                                        review.id,
                                        "promote",
                                        "P1",
                                      )
                                    }
                                    className={
                                      review.pending_blocker
                                        ? "mac-btn-primary !py-0.5 !px-2.5 !text-[11px]"
                                        : "text-[11px] font-medium hover:underline cursor-pointer"
                                    }
                                    style={
                                      review.pending_blocker
                                        ? undefined
                                        : { color: "var(--mac-accent)" }
                                    }
                                  >
                                    转入待办
                                  </button>
                                  <button
                                    type="button"
                                    onClick={() =>
                                      void store.resolveWaitingReview(
                                        review.id,
                                        "dismiss",
                                      )
                                    }
                                    className="mac-btn !py-0.5 !px-2.5 !text-[11px]"
                                  >
                                    已阅
                                  </button>
                                </>
                              )}
                            </div>
                          </div>
                        ))}
                      </div>
                    </section>
                  )}

                  {activeAlerts.length > 0 && (
                    <section className="space-y-2">
                      <h3
                        className="text-[11px] font-semibold px-1"
                        style={{ color: "var(--mac-secondary)" }}
                      >
                        今日运营日报提醒 ({activeAlerts.length})
                      </h3>
                      <div className="space-y-2">
                        {activeAlerts.map((alert) => (
                          <div
                            key={alert.alert_id}
                            style={{
                              backgroundColor: "var(--mac-orange-soft)",
                            }}
                            className="rounded-[11px] p-3 space-y-1.5"
                          >
                            <div className="flex items-start gap-2">
                              <AlertCircle
                                className="mt-0.5 h-3.5 w-3.5 shrink-0"
                                style={{
                                  color:
                                    alert.severity === "critical"
                                      ? "var(--mac-red)"
                                      : "var(--mac-orange)",
                                }}
                              />
                              <p className="text-[12px] leading-snug">
                                <strong>{alert.title}</strong>
                                {alert.body ? `（${alert.body}）` : ""}
                              </p>
                            </div>
                            {!isReadOnly && (
                              <div className="flex items-center gap-2.5 pl-5">
                                <button
                                  type="button"
                                  onClick={() =>
                                    void store.promoteOpsAlert(alert, false)
                                  }
                                  className="text-[11px] font-medium hover:underline cursor-pointer"
                                  style={{ color: "var(--mac-accent)" }}
                                >
                                  + 转为今日 P0
                                </button>
                                <button
                                  type="button"
                                  onClick={() =>
                                    void store.promoteOpsAlert(alert, true)
                                  }
                                  className="text-[11px] hover:underline cursor-pointer"
                                  style={{ color: "var(--mac-tertiary)" }}
                                >
                                  忽略
                                </button>
                              </div>
                            )}
                          </div>
                        ))}
                      </div>
                    </section>
                  )}
                </>
              )}
            </div>
          )}

          {/* TAB 3: Projects & Worktree Status */}
          {activeTab === "projects" && (
            <div className="space-y-2.5">
              <div className="flex items-center justify-between px-0.5">
                <span
                  className="text-[11.5px] font-medium tabular-nums"
                  style={{ color: "var(--mac-secondary)" }}
                >
                  近期活跃 {recentWorktrees.length} 项
                  {staleWorktrees.length > 0
                    ? ` · 折叠 ${staleWorktrees.length} 项`
                    : ""}
                </span>
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => setOnlyAbnormal((v) => !v)}
                    className={`rounded-full px-2 py-0.5 text-[10.5px] font-medium cursor-pointer transition-colors ${
                      onlyAbnormal
                        ? "bg-[var(--mac-accent)] text-white"
                        : "bg-[var(--mac-recessed-bg)] text-[var(--mac-secondary)]"
                    }`}
                  >
                    只看异常
                  </button>
                  <button
                    type="button"
                    onClick={() => void store.rescanWorktrees(true)}
                    title="刷新"
                    className="rounded-full p-1 text-[var(--mac-secondary)] hover:bg-[var(--mac-control-hover)] cursor-pointer"
                  >
                    <RefreshCw
                      className={`h-3 w-3 ${store.rescanning ? "animate-spin" : ""}`}
                    />
                  </button>
                </div>
              </div>

              {visibleWorktrees.length === 0 ? (
                <div
                  className="py-14 text-center text-[12px]"
                  style={{ color: "var(--mac-green)" }}
                >
                  全部 {snapshot.worktrees.length} 个项目干净同步。
                </div>
              ) : (
                <div className="space-y-2.5">
                  {recentWorktrees.length > 0 ? (
                    <div className="divide-y divide-[var(--mac-separator)]">
                      {recentWorktrees.map((wt) => (
                        <WorktreeCard
                          key={wt.worktree_path}
                          worktree={wt}
                          activeSessions={matchWorktreeSessions(
                            wt,
                            snapshot.active_sessions ?? [],
                          )}
                          agentConnectors={store.agentConnectors}
                          preferredOpenTarget={
                            config.preferred_open_target ?? null
                          }
                          compact
                          flat
                          onOpenExternal={(target, path) =>
                            void store.openExternal(target, path)
                          }
                          onOpenProgress={
                            onOpenProgress ??
                            (() => void store.openCockpitWindow())
                          }
                        />
                      ))}
                    </div>
                  ) : (
                    <div
                      className="py-6 text-center text-[12px]"
                      style={{ color: "var(--mac-green)" }}
                    >
                      近 7 天活跃项目全部干净无异常。
                    </div>
                  )}

                  {staleWorktrees.length > 0 && (
                    <div
                      className="pt-2"
                      style={{ borderTop: "0.5px solid var(--mac-separator)" }}
                    >
                      <button
                        type="button"
                        aria-expanded={staleExpanded}
                        onClick={() => setStaleExpanded((prev) => !prev)}
                        style={{
                          backgroundColor: "var(--mac-recessed-bg)",
                          color: "var(--mac-secondary)",
                        }}
                        className="flex w-full items-center justify-between rounded-[9px] px-2.5 py-1.5 text-[11px] font-medium hover:bg-[var(--mac-control-hover)] hover:text-[var(--mac-label)] transition-colors cursor-pointer"
                      >
                        <span className="inline-flex items-center gap-1.5">
                          <History className="h-3 w-3 opacity-75" />
                          <span>
                            历史残留与旧分支 ({staleWorktrees.length})
                          </span>
                        </span>
                        {staleExpanded ? (
                          <ChevronDown className="h-3 w-3 opacity-75" />
                        ) : (
                          <ChevronRight className="h-3 w-3 opacity-75" />
                        )}
                      </button>

                      {staleExpanded && (
                        <div className="mt-1 divide-y divide-[var(--mac-separator)] opacity-90">
                          {staleWorktrees.map((wt) => (
                            <WorktreeCard
                              key={wt.worktree_path}
                              worktree={wt}
                              activeSessions={matchWorktreeSessions(
                                wt,
                                snapshot.active_sessions ?? [],
                              )}
                              agentConnectors={store.agentConnectors}
                              preferredOpenTarget={
                                config.preferred_open_target ?? null
                              }
                              compact
                              flat
                              onOpenExternal={(target, path) =>
                                void store.openExternal(target, path)
                              }
                              onOpenProgress={
                                onOpenProgress ??
                                (() => void store.openCockpitWindow())
                              }
                            />
                          ))}
                        </div>
                      )}
                    </div>
                  )}
                </div>
              )}
            </div>
          )}
        </div>

        {/* Sticky Bottom Recessed Quick-Add */}
        {!isReadOnly && (
          <form
            onSubmit={handleQuickAdd}
            className="px-3 py-2 shrink-0"
            style={{
              backgroundColor: "var(--mac-toolbar-bg)",
              borderTop: "0.5px solid var(--mac-separator)",
            }}
          >
            <div
              className="flex items-center gap-1.5 rounded-full px-2.5 py-1"
              style={{ backgroundColor: "var(--mac-recessed-bg)" }}
            >
              <button
                type="button"
                onClick={() =>
                  setQuickPriority((p) =>
                    p === "P0" ? "P1" : p === "P1" ? "P2" : "P0",
                  )
                }
                style={{ color: "var(--mac-secondary)" }}
                className="text-[11px] font-semibold hover:text-[var(--mac-label)] cursor-pointer px-1"
              >
                {quickPriority}
              </button>
              <input
                type="text"
                value={quickInput}
                onChange={(e) => setQuickInput(e.target.value)}
                placeholder="新增今日待办…"
                className="min-w-0 flex-1 bg-transparent text-[12px] text-[var(--mac-label)] placeholder:text-[var(--mac-tertiary)] focus:outline-none"
              />
              <button
                type="submit"
                disabled={!quickInput.trim()}
                style={{ backgroundColor: "var(--mac-accent)" }}
                className="inline-flex h-5 w-5 items-center justify-center rounded-full text-white disabled:opacity-30 cursor-pointer"
                title="添加"
              >
                <Plus className="h-3 w-3 stroke-[2.5]" />
              </button>
            </div>
          </form>
        )}

        {/* Ultra-Quiet macOS Legend */}
        <footer
          className="flex items-center justify-between px-3.5 py-1.5 text-[10px] shrink-0"
          style={{
            backgroundColor: "var(--mac-sidebar-bg)",
            borderTop: "0.5px solid var(--mac-separator)",
            color: "var(--mac-tertiary)",
          }}
        >
          <span>↑↓ 选择 · Space 完成 · Esc 收起</span>
          <span className="font-mono-code">
            {formatShortcutLabel(config.global_shortcut)}
          </span>
        </footer>
      </div>
    </div>
  );
}
