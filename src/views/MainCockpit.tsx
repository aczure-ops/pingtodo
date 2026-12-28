import { useMemo, useState } from "react";
import {
  ArrowRightCircle,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ExternalLink,
  FileText,
  Flame,
  GitCommitHorizontal,
  History,
  Loader2,
  Plug,
  Radio,
  RefreshCw,
  Settings,
  ShieldAlert,
  Sparkles,
  X,
} from "lucide-react";
import {
  TodoStream,
  type TodoPriorityFilter,
  type TodoStatusFilter,
} from "../components/TodoStream";
import {
  getCategoryTone,
  getPriorityTone,
  getProjectTone,
  resolveTodoCategory,
  type TodoGroupBy,
} from "../utils/autoClassify";
import { WorktreeCard } from "../components/WorktreeCard";
import {
  shiftLogicalDate,
  type SidecarStore,
} from "../hooks/useSidecarStore";
import type { RepoWorktreeStatus, TodoItem, TrayState } from "../types";
import {
  matchWorktreeSessions,
  partitionWorktreesByRecency,
} from "../utils/smartOpen";
import { isMac } from "../utils/platform";

const TRAY_DOT_COLOR: Record<TrayState, string> = {
  critical: "var(--mac-red)",
  warning: "var(--mac-orange)",
  doing: "var(--mac-accent)",
  healthy: "var(--mac-green)",
};

function formatClock(date: Date): string {
  return date.toTimeString().slice(0, 8);
}

function formatRelativeAge(tsSec: number): string {
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - tsSec);
  if (diff < 60) return "刚刚";
  if (diff < 3600) return `${Math.floor(diff / 60)} 分钟前`;
  if (diff < 86400) return `${Math.floor(diff / 3600)} 小时前`;
  return `${Math.floor(diff / 86400)} 天前`;
}

function formatFriendlyDateHeading(isoDate: string, isToday: boolean): {
  title: string;
  subtitle: string;
} {
  const parts = isoDate.split("-").map(Number);
  if (parts.length !== 3 || parts.some(Number.isNaN)) {
    return { title: isToday ? "今天" : isoDate, subtitle: "" };
  }
  const d = new Date(parts[0], parts[1] - 1, parts[2]);
  const weekdays = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
  const dateLabel = `${parts[1]} 月 ${parts[2]} 日 · ${weekdays[d.getDay()]}`;
  return isToday
    ? { title: "今天", subtitle: dateLabel }
    : { title: `${parts[1]} 月 ${parts[2]} 日`, subtitle: weekdays[d.getDay()] };
}

interface MainCockpitProps {
  store: SidecarStore;
  onOpenSettings: () => void;
  onOpenAgentConnect: () => void;
  onOpenShipLog: () => void;
  onOpenTriage: (items: TodoItem[]) => void;
  onOpenProgress: (worktree: RepoWorktreeStatus) => void;
}

export function MainCockpit({
  store,
  onOpenSettings,
  onOpenAgentConnect,
  onOpenShipLog,
  onOpenTriage,
  onOpenProgress,
}: MainCockpitProps) {
  const [statusFilter, setStatusFilter] =
    useState<TodoStatusFilter>("incomplete");
  const [priorityFilter, setPriorityFilter] =
    useState<TodoPriorityFilter>("all");
  const [projectOrTagFilter, setProjectOrTagFilter] = useState<string>("all");
  const [groupBy, setGroupBy] = useState<TodoGroupBy>("category");
  const [onlyAbnormal, setOnlyAbnormal] = useState(false);
  const [reposExpanded, setReposExpanded] = useState(false);
  const [staleExpanded, setStaleExpanded] = useState(false);
  const [reviewFilter, setReviewFilter] = useState<"all" | "decision">("all");
  const [reviewsExpanded, setReviewsExpanded] = useState(false);
  const [hoveredRepo, setHoveredRepo] = useState<string | null>(null);
  const [lastUpdatedClock, setLastUpdatedClock] = useState(() =>
    formatClock(new Date()),
  );

  const {
    snapshot,
    todayLogicalDate,
    carryoverCandidate,
    carryingOver,
    sortedWorktrees,
    verifySuggestions,
    autoTodoSuggestions,
    agentConnectors,
    config,
    runtimeMode,
    isReadOnly,
  } = store;

  const isViewingToday = snapshot.todo_doc.date === todayLogicalDate;
  const heading = formatFriendlyDateHeading(
    snapshot.todo_doc.date,
    isViewingToday,
  );

  const connectedAgentsCount = useMemo(
    () =>
      agentConnectors.filter((c) => c.mcp_connected || c.hooks_connected)
        .length,
    [agentConnectors],
  );

  const activeAlerts = useMemo(
    () => snapshot.ops_alerts.filter((a) => !a.acknowledged),
    [snapshot.ops_alerts],
  );

  const waitingReviews = snapshot.waiting_reviews ?? [];
  const activeSessions = snapshot.active_sessions ?? [];

  const handleOpenProjectProgress = (
    repoName: string,
    branch?: string | null,
  ) => {
    const repoLower = repoName.toLowerCase();
    const candidates = sortedWorktrees.filter(
      (wt) => wt.repo_name.toLowerCase() === repoLower,
    );
    if (candidates.length === 0) return;

    const exactBranch = branch
      ? candidates.find((wt) => wt.branch === branch)
      : undefined;
    const withRunning = candidates.find((wt) =>
      matchWorktreeSessions(wt, activeSessions).some((s) => s.is_running),
    );
    onOpenProgress(exactBranch ?? withRunning ?? candidates[0]);
  };

  const triageItems = useMemo(
    () => snapshot.todo_doc.items.filter((i) => i.triage_required),
    [snapshot.todo_doc.items],
  );

  // Aggregate unique Projects (from worktrees + todo @repo) & Tags (from todos)
  const { availableProjects, availableTags } = useMemo(() => {
    const projects = new Set<string>();
    const tags = new Set<string>();
    for (const wt of snapshot.worktrees) {
      if (wt.repo_name) projects.add(wt.repo_name);
    }
    for (const item of snapshot.todo_doc.items) {
      if (item.repo_binding?.repo) projects.add(item.repo_binding.repo);
      for (const t of item.tags) tags.add(t);
      const inferredCat = resolveTodoCategory(item);
      if (inferredCat !== "未分类") tags.add(inferredCat);
    }
    return {
      availableProjects: Array.from(projects).sort(),
      availableTags: Array.from(tags).sort(),
    };
  }, [snapshot.worktrees, snapshot.todo_doc.items]);

  const worktreeRepoNames = useMemo(() => {
    const names = new Set<string>();
    for (const wt of snapshot.worktrees) {
      if (wt.repo_name) names.add(wt.repo_name);
    }
    return Array.from(names);
  }, [snapshot.worktrees]);

  // Filter worktrees by "onlyAbnormal" + selected project pill
  const visibleWorktrees = useMemo(() => {
    return sortedWorktrees.filter((wt) => {
      if (
        onlyAbnormal &&
        wt.health_level === "green" &&
        wt.linked_todo_ids.length === 0
      ) {
        return false;
      }
      if (projectOrTagFilter.startsWith("repo:")) {
        const targetRepo = projectOrTagFilter.slice(5);
        if (wt.repo_name !== targetRepo) return false;
      }
      return true;
    });
  }, [sortedWorktrees, onlyAbnormal, projectOrTagFilter]);

  const { recentWorktrees, staleWorktrees } = useMemo(() => {
    const doingIds = new Set<string>();
    for (const it of snapshot.todo_doc.items) {
      if (it.status === "doing") doingIds.add(it.id);
    }
    return partitionWorktreesByRecency(visibleWorktrees, doingIds);
  }, [visibleWorktrees, snapshot.todo_doc.items]);

  const totalTodos = snapshot.todo_doc.items.filter(
    (i) => i.status !== "dropped",
  ).length;
  const doneTodos = snapshot.todo_doc.counts.done;
  const progressPct =
    totalTodos > 0 ? Math.round((doneTodos / totalTodos) * 100) : 0;

  const resetAllFilters = () => {
    setStatusFilter("all");
    setPriorityFilter("all");
    setProjectOrTagFilter("all");
  };

  const handleManualRescan = async () => {
    await store.rescanWorktrees(true);
    setLastUpdatedClock(formatClock(new Date()));
  };

  const padH = String(config.day_rollover_hour).padStart(2, "0");

  const filterPillClass = (active: boolean) =>
    `inline-flex items-center rounded-full px-2.5 py-[4px] text-[12px] font-medium transition-all cursor-pointer whitespace-nowrap active:scale-[0.97] ${
      active
        ? "bg-[var(--mac-accent)] text-white shadow-[inset_0_0.5px_0_rgba(255,255,255,0.28),0_1px_3px_rgba(0,122,255,0.26)]"
        : "bg-[var(--mac-recessed-bg)] text-[var(--mac-secondary)] hover:bg-[var(--mac-control-hover)] hover:text-[var(--mac-label)]"
    }`;

  return (
    <div
      className="flex h-screen w-full flex-col overflow-hidden"
      style={{
        backgroundColor: "var(--mac-canvas-bg)",
        color: "var(--mac-label)",
      }}
    >
      {/* Unified Overlay Titlebar (Liquid Glass vibrancy + macOS traffic light clearance) */}
      <header
        data-tauri-drag-region
        className={`apple-glass-toolbar flex h-[52px] items-center justify-between gap-4 pr-4 shrink-0 ${
          isMac ? "pl-[82px]" : "pl-4"
        }`}
      >
        <div
          data-tauri-drag-region
          className="flex items-center gap-3 min-w-0"
        >
          <div className="flex items-center gap-2 pointer-events-none">
            <span
              className={`h-2 w-2 rounded-full ${
                snapshot.tray_pill.state === "doing" ? "animate-doing-dot" : ""
              }`}
              style={{
                backgroundColor: TRAY_DOT_COLOR[snapshot.tray_pill.state],
              }}
            />
            <span className="text-[13.5px] font-semibold tracking-[-0.02em]">
              PingTodo
            </span>
          </div>

          {/* Native macOS Date Switcher Capsule */}
          <div
            className="inline-flex items-center rounded-full px-1 py-0.5"
            style={{
              backgroundColor: "var(--mac-recessed-bg)",
            }}
          >
            <button
              type="button"
              onClick={() =>
                void store.loadTodoDate(
                  shiftLogicalDate(snapshot.todo_doc.date, -1),
                )
              }
              title="查看前一天待办"
              className="rounded-full p-1 text-[var(--mac-secondary)] hover:bg-[var(--mac-control-hover)] hover:text-[var(--mac-label)] cursor-pointer transition-colors"
            >
              <ChevronLeft className="h-3.5 w-3.5" />
            </button>
            <span
              className="px-2 text-[12px] font-medium tabular-nums select-none"
              style={{ color: "var(--mac-label)" }}
              title={`本地真源: ${snapshot.todo_doc.file_path}（每日 ${padH}:00 切日）`}
            >
              {snapshot.todo_doc.date}
            </span>
            <button
              type="button"
              disabled={isViewingToday}
              onClick={() =>
                void store.loadTodoDate(
                  shiftLogicalDate(snapshot.todo_doc.date, 1),
                )
              }
              title="查看后一天待办"
              className="rounded-full p-1 text-[var(--mac-secondary)] hover:bg-[var(--mac-control-hover)] hover:text-[var(--mac-label)] disabled:opacity-25 disabled:cursor-default cursor-pointer transition-colors"
            >
              <ChevronRight className="h-3.5 w-3.5" />
            </button>
          </div>

          {!isViewingToday && (
            <button
              type="button"
              onClick={() => void store.loadTodoDate(todayLogicalDate)}
              style={{
                backgroundColor: "var(--mac-accent-soft)",
                color: "var(--mac-accent)",
              }}
              className="rounded-full px-2.5 py-1 text-[11.5px] font-medium hover:opacity-85 cursor-pointer"
            >
              回到今天
            </button>
          )}

          {(snapshot.demo_mode || runtimeMode === "lan") && (
            <span
              style={{
                backgroundColor: "var(--mac-recessed-bg)",
                color: "var(--mac-secondary)",
              }}
              className="inline-flex items-center gap-1 rounded-full px-2.5 py-0.5 text-[11px] font-medium"
            >
              <Radio className="h-3 w-3" />
              <span>{runtimeMode === "lan" ? "只读模式" : "演示模式"}</span>
            </span>
          )}
        </div>

        {/* Right Floating Liquid Glass Toolbar Pills */}
        <div className="flex items-center gap-2 shrink-0">
          {triageItems.length > 0 && !isReadOnly && (
            <button
              type="button"
              onClick={() => onOpenTriage(triageItems)}
              style={{
                backgroundColor: "var(--mac-orange-soft)",
                color: "var(--mac-orange)",
              }}
              className="inline-flex items-center gap-1.5 rounded-full px-3 py-1 text-[12px] font-medium hover:opacity-85 cursor-pointer tabular-nums"
            >
              <Flame className="h-3.5 w-3.5" />
              <span>待整理 ({triageItems.length})</span>
            </button>
          )}

          <button
            type="button"
            onClick={onOpenShipLog}
            className="apple-glass-pill"
          >
            <FileText className="h-3.5 w-3.5 opacity-70" />
            <span>今日小结</span>
          </button>

          {!isReadOnly && (
            <button
              type="button"
              onClick={onOpenAgentConnect}
              title="连接 AI Agent 与无感 Todo 设置"
              className="apple-glass-pill tabular-nums"
            >
              <span
                className="h-2 w-2 rounded-full"
                style={{
                  backgroundColor:
                    connectedAgentsCount > 0
                      ? "var(--mac-green)"
                      : "var(--mac-separator-strong)",
                }}
              />
              <Plug className="h-3.5 w-3.5 opacity-70" />
              <span>
                {connectedAgentsCount > 0
                  ? `Agent · ${connectedAgentsCount}`
                  : "连接 Agent"}
              </span>
            </button>
          )}

          <button
            type="button"
            onClick={onOpenSettings}
            title="偏好设置"
            className="apple-glass-pill !p-1.5"
          >
            <Settings className="h-3.5 w-3.5 opacity-75" />
          </button>
        </div>
      </header>

      {/* Full-Bleed Native macOS Two-Pane Split View (Main Canvas + Translucent Inspector Sidebar) */}
      <main className="flex flex-1 min-h-0 overflow-hidden">
        {/* LEFT MAIN CANVAS: Apple Reminders / Things 3 Grade Todo Workspace */}
        <section
          className="flex flex-1 min-w-0 flex-col px-7 pt-5 pb-4 overflow-hidden"
          style={{ backgroundColor: "var(--mac-canvas-bg)" }}
        >
          {/* Large SF Pro Display Hero Header + Smooth Progress Bar */}
          <div className="mb-4 space-y-3 shrink-0">
            <div className="flex items-end justify-between gap-4">
              <div className="flex items-baseline gap-2.5">
                <h2 className="text-[24px] font-bold tracking-[-0.028em] leading-none">
                  {heading.title}
                </h2>
                {heading.subtitle && (
                  <span
                    className="text-[13px] font-medium"
                    style={{ color: "var(--mac-secondary)" }}
                  >
                    {heading.subtitle}
                  </span>
                )}
              </div>

              <div className="flex items-center gap-3 text-[12px] tabular-nums">
                <div
                  className="mac-segmented"
                  role="tablist"
                  aria-label="待办分组方式"
                >
                  {(
                    [
                      { id: "category", label: "按分类" },
                      { id: "project", label: "按项目" },
                      { id: "priority", label: "按优先级" },
                    ] as const
                  ).map((g) => (
                    <button
                      key={g.id}
                      type="button"
                      role="tab"
                      aria-selected={groupBy === g.id}
                      data-active={groupBy === g.id}
                      onClick={() => setGroupBy(g.id)}
                      className="mac-segment-btn !px-2.5 !py-[2.5px] !text-[11px]"
                    >
                      {g.label}
                    </button>
                  ))}
                </div>

                <span style={{ color: "var(--mac-secondary)" }}>
                  已完成{" "}
                  <strong style={{ color: "var(--mac-label)" }}>
                    {doneTodos} / {totalTodos}
                  </strong>
                </span>
                <div
                  className="h-[5px] w-20 overflow-hidden rounded-full"
                  style={{ backgroundColor: "var(--mac-recessed-bg)" }}
                >
                  <div
                    className="h-full rounded-full transition-all duration-300"
                    style={{
                      width: `${progressPct}%`,
                      backgroundColor: "var(--mac-green)",
                    }}
                  />
                </div>
                <span
                  className="font-mono-code font-semibold text-[11.5px]"
                  style={{ color: "var(--mac-green)" }}
                >
                  {progressPct}%
                </span>
              </div>
            </div>

            {/* Clean Apple Capsule Filter Strip: Status | Priority | Dynamic Projects & Tags */}
            <div className="flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                onClick={() => setStatusFilter("all")}
                className={filterPillClass(
                  statusFilter === "all" &&
                    priorityFilter === "all" &&
                    projectOrTagFilter === "all",
                )}
              >
                全部
              </button>
              <button
                type="button"
                onClick={() => setStatusFilter("incomplete")}
                className={filterPillClass(statusFilter === "incomplete")}
              >
                未完成
              </button>
              <button
                type="button"
                onClick={() => setStatusFilter("doing")}
                className={filterPillClass(statusFilter === "doing")}
              >
                进行中
              </button>
              <button
                type="button"
                onClick={() => setStatusFilter("done")}
                className={filterPillClass(statusFilter === "done")}
              >
                已完成
              </button>

              <span
                className="mx-1 h-3.5 w-[0.5px]"
                style={{ backgroundColor: "var(--mac-separator-strong)" }}
              />

              {(
                [
                  { id: "P0" as const, label: "P0 止血" },
                  { id: "P1" as const, label: "P1 增长" },
                  { id: "P2" as const, label: "P2 收口" },
                ] as const
              ).map(({ id, label }) => {
                const active = priorityFilter === id;
                const tone = getPriorityTone(id);
                return (
                  <button
                    key={id}
                    type="button"
                    onClick={() =>
                      setPriorityFilter((p) => (p === id ? "all" : id))
                    }
                    style={
                      active
                        ? {
                            backgroundColor: "var(--mac-control-hover)",
                            color: "var(--mac-label)",
                            boxShadow: "0 0 0 1px var(--mac-separator-strong)",
                          }
                        : undefined
                    }
                    className={`inline-flex items-center gap-1.5 rounded-full px-2.5 py-[3.5px] text-[11.5px] font-medium transition-all cursor-pointer ${
                      active
                        ? ""
                        : "bg-[var(--mac-recessed-bg)] text-[var(--mac-secondary)] hover:bg-[var(--mac-control-hover)] hover:text-[var(--mac-label)]"
                    }`}
                  >
                    <span
                      className="h-[5.5px] w-[5.5px] rounded-full shrink-0"
                      style={{ backgroundColor: tone.dot }}
                    />
                    <span>{label}</span>
                  </button>
                );
              })}

              {(availableProjects.length > 0 || availableTags.length > 0) && (
                <>
                  <span
                    className="mx-1 h-3.5 w-[0.5px]"
                    style={{ backgroundColor: "var(--mac-separator-strong)" }}
                  />

                  {availableTags
                    .filter(
                      (t) =>
                        !(
                          t.trim().toLowerCase() === "ops" &&
                          availableTags.some((x) => x.trim() === "告警")
                        ),
                    )
                    .map((tag) => {
                      const key = `tag:${tag}`;
                      const active = projectOrTagFilter === key;
                      const tone = getCategoryTone(tag);
                      return (
                        <button
                          key={key}
                          type="button"
                          onClick={() =>
                            setProjectOrTagFilter((prev) =>
                              prev === key ? "all" : key,
                            )
                          }
                          style={
                            active
                              ? {
                                  backgroundColor: "var(--mac-control-hover)",
                                  color: "var(--mac-label)",
                                  boxShadow:
                                    "0 0 0 1px var(--mac-separator-strong)",
                                }
                              : undefined
                          }
                          className={`inline-flex items-center gap-1.5 rounded-full px-2.5 py-[3.5px] text-[11.5px] font-medium transition-all cursor-pointer ${
                            active
                              ? ""
                              : "bg-[var(--mac-recessed-bg)] text-[var(--mac-secondary)] hover:bg-[var(--mac-control-hover)] hover:text-[var(--mac-label)]"
                          }`}
                        >
                          <span
                            className="h-[5.5px] w-[5.5px] rounded-full shrink-0"
                            style={{ backgroundColor: tone.dot }}
                          />
                          <span>{tag}</span>
                        </button>
                      );
                    })}

                  {availableProjects.map((repo) => {
                    const key = `repo:${repo}`;
                    const active = projectOrTagFilter === key;
                    return (
                      <button
                        key={key}
                        type="button"
                        onClick={() =>
                          setProjectOrTagFilter((prev) =>
                            prev === key ? "all" : key,
                          )
                        }
                        style={
                          active
                            ? {
                                backgroundColor: "var(--mac-control-hover)",
                                color: "var(--mac-label)",
                                boxShadow:
                                  "0 0 0 1px var(--mac-separator-strong)",
                              }
                            : undefined
                        }
                        className={`inline-flex items-center rounded-full px-2.5 py-[3.5px] font-mono-code text-[11px] font-medium transition-all cursor-pointer ${
                          active
                            ? ""
                            : "bg-[var(--mac-recessed-bg)] text-[var(--mac-tertiary)] hover:bg-[var(--mac-control-hover)] hover:text-[var(--mac-label)]"
                        }`}
                      >
                        <span>@{repo}</span>
                      </button>
                    );
                  })}
                </>
              )}
            </div>
          </div>

          {/* Gentle Inline Commit Verify or Auto-Todo Suggest Banner */}
          {verifySuggestions.length > 0 && !isReadOnly && (
            <div
              className="mb-3 flex items-center justify-between gap-3 rounded-[12px] px-3.5 py-2 shrink-0"
              style={{
                backgroundColor: "var(--mac-green-soft)",
              }}
            >
              <div className="flex items-center gap-2 min-w-0 text-[12.5px]">
                <GitCommitHorizontal
                  className="h-4 w-4 shrink-0"
                  style={{ color: "var(--mac-green)" }}
                />
                <span className="truncate">
                  检测到 <strong>{verifySuggestions[0].repo_name}</strong>{" "}
                  刚有新提交，是否勾选完成「{verifySuggestions[0].todo_title}」？
                </span>
              </div>
              <div className="flex items-center gap-1.5 shrink-0">
                <button
                  type="button"
                  onClick={() =>
                    void store.acceptCommitSuggest(verifySuggestions[0], false)
                  }
                  className="mac-btn-primary !py-1 !px-3 !text-[11.5px]"
                >
                  <Check className="h-3 w-3 stroke-[2.5]" />
                  <span>标记完成</span>
                </button>
                <button
                  type="button"
                  onClick={() =>
                    void store.acceptCommitSuggest(verifySuggestions[0], true)
                  }
                  className="rounded-full p-1 hover:bg-[var(--mac-control-hover)] cursor-pointer"
                  style={{ color: "var(--mac-secondary)" }}
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
            </div>
          )}

          {config.auto_todo?.mode === "suggest" &&
            autoTodoSuggestions.length > 0 &&
            !isReadOnly && (
              <div
                className="mb-3 flex items-center justify-between gap-3 rounded-[12px] px-3.5 py-2 shrink-0"
                style={{
                  backgroundColor: "var(--mac-accent-soft)",
                }}
              >
                <div className="flex items-center gap-2 min-w-0 text-[12.5px]">
                  <Sparkles
                    className="h-3.5 w-3.5 shrink-0"
                    style={{ color: "var(--mac-accent)" }}
                  />
                  <span className="truncate">
                    检测到 Agent 正在处理「
                    <strong>{autoTodoSuggestions[0].title}</strong>」
                    {autoTodoSuggestions[0].repo_name
                      ? ` (${autoTodoSuggestions[0].repo_name})`
                      : ""}
                  </span>
                </div>
                <div className="flex items-center gap-1.5 shrink-0">
                  <button
                    type="button"
                    onClick={() =>
                      void store.resolveAutoTodoSuggest(
                        autoTodoSuggestions[0].id,
                        true,
                      )
                    }
                    className="mac-btn-primary !py-1 !px-3 !text-[11.5px]"
                  >
                    <Check className="h-3 w-3 stroke-[2.5]" />
                    <span>加入进行中</span>
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      void store.resolveAutoTodoSuggest(
                        autoTodoSuggestions[0].id,
                        false,
                      )
                    }
                    className="mac-btn !py-1 !px-2.5 !text-[11.5px]"
                  >
                    忽略
                  </button>
                </div>
              </div>
            )}

          {/* Main Todo Stream */}
          <div className="flex-1 min-h-0 flex flex-col">
            <TodoStream
              items={snapshot.todo_doc.items}
              flashingTodoId={store.flashingTodoId}
              isReadOnly={isReadOnly}
              groupBy={groupBy}
              statusFilter={statusFilter}
              priorityFilter={priorityFilter}
              projectOrTagFilter={projectOrTagFilter}
              availableProjects={availableProjects}
              progressableProjects={worktreeRepoNames}
              availableTags={availableTags}
              worktrees={snapshot.worktrees}
              activeSessions={activeSessions}
              matchedSessions={snapshot.matched_sessions}
              showQuickAdd
              quickAddAtTop
              emptyStateSlot={
                isViewingToday &&
                carryoverCandidate &&
                carryoverCandidate.count > 0 &&
                !isReadOnly ? (
                  <div
                    style={{
                      backgroundColor: "var(--mac-sidebar-bg)",
                    }}
                    className="flex flex-col items-center justify-center rounded-[14px] px-6 py-12 text-center space-y-3"
                  >
                    <div className="space-y-1">
                      <p
                        className="text-[14px] font-semibold"
                        style={{ color: "var(--mac-label)" }}
                      >
                        今日待办清单还是空的
                      </p>
                      <p
                        className="text-[12.5px]"
                        style={{ color: "var(--mac-secondary)" }}
                      >
                        昨日{" "}
                        <span className="font-mono-code">
                          {carryoverCandidate.sourceDate}
                        </span>{" "}
                        还有 <strong>{carryoverCandidate.count}</strong>{" "}
                        条未完成待办（含完整缩进备注）
                      </p>
                    </div>
                    <div className="flex flex-wrap items-center justify-center gap-2 pt-1">
                      <button
                        type="button"
                        disabled={carryingOver}
                        onClick={() => void store.carryoverFromYesterday()}
                        className="mac-btn-primary !py-2 !px-4 !text-[12.5px] disabled:opacity-50"
                      >
                        {carryingOver ? (
                          <Loader2 className="h-3.5 w-3.5 animate-spin" />
                        ) : (
                          <ArrowRightCircle className="h-3.5 w-3.5" />
                        )}
                        <span>一键从昨日结转未完成待办</span>
                      </button>
                      <button
                        type="button"
                        onClick={() =>
                          void store.loadTodoDate(carryoverCandidate.sourceDate)
                        }
                        className="mac-btn !py-2 !px-3.5 !text-[12.5px]"
                      >
                        先看看昨日清单
                      </button>
                    </div>
                  </div>
                ) : !isViewingToday ? (
                  <div className="flex flex-col items-center justify-center py-16 text-center space-y-2.5">
                    <p
                      className="text-[13px] font-medium"
                      style={{ color: "var(--mac-secondary)" }}
                    >
                      {snapshot.todo_doc.date} 暂无待办记录
                    </p>
                    <button
                      type="button"
                      onClick={() => void store.loadTodoDate(todayLogicalDate)}
                      className="mac-btn"
                    >
                      回到今天 ({todayLogicalDate})
                    </button>
                  </div>
                ) : undefined
              }
              onResetFilters={resetAllFilters}
              onToggle={(item) => void store.toggleTodo(item)}
              onMarkDoing={(item) => void store.markTodoDoing(item)}
              onHandoffTodo={(item, agent, mode) =>
                void store.handoffTodoToAgent(item.id, agent, mode)
              }
              onAdd={(raw, p) => void store.addTodo(raw, p)}
              onOpenTriage={(item) => onOpenTriage([item])}
              onOpenProjectProgress={handleOpenProjectProgress}
              onHoverRepoBinding={setHoveredRepo}
            />
          </div>
        </section>

        {/* RIGHT INSPECTOR SIDEBAR: Translucent macOS Sidebar separated by one 0.5px hairline */}
        <aside
          style={{
            backgroundColor: "var(--mac-sidebar-bg)",
            borderLeft: "0.5px solid var(--mac-separator)",
          }}
          className="flex w-[348px] xl:w-[388px] shrink-0 flex-col min-h-0 px-5 pt-5 pb-4"
        >
          {/* Apple Liquid Glass "待你验收 (Waiting on You)" Delivery Review Inbox */}
          {waitingReviews.length > 0 && (() => {
            const decisionReviews = waitingReviews.filter(
              (r) =>
                r.waiting_kind === "needs_decision" ||
                r.waiting_kind === "has_blocker" ||
                Boolean(r.pending_blocker),
            );
            const filteredReviews =
              reviewFilter === "decision" ? decisionReviews : waitingReviews;
            const visibleReviews = reviewsExpanded
              ? filteredReviews
              : filteredReviews.slice(0, 8);
            const hiddenReviewCount = Math.max(
              0,
              filteredReviews.length - visibleReviews.length,
            );
            return (
              <div
                style={{
                  backgroundColor: "var(--mac-accent-soft)",
                  boxShadow:
                    "inset 0 0.5px 0 var(--mac-specular), 0 0 0 0.5px rgba(0, 122, 255, 0.22)",
                }}
                className={`mb-3.5 rounded-[13px] p-3.5 flex flex-col gap-2.5 ${
                  reposExpanded ? "shrink-0" : "flex-1 min-h-0"
                }`}
              >
                <div className="flex items-center justify-between gap-2 text-[11.5px] shrink-0">
                  <div className="flex items-center gap-1.5 min-w-0">
                    <span
                      className="h-[7px] w-[7px] rounded-full shrink-0"
                      style={{ backgroundColor: "var(--mac-accent)" }}
                    />
                    <span
                      className="font-semibold tracking-[-0.01em] truncate"
                      style={{ color: "var(--mac-label)" }}
                    >
                      待你验收
                    </span>
                    <span
                      className="text-[10.5px] tabular-nums shrink-0"
                      style={{ color: "var(--mac-tertiary)" }}
                    >
                      近 7 天
                    </span>
                  </div>
                  <div className="mac-segmented shrink-0" role="tablist">
                    <button
                      type="button"
                      role="tab"
                      data-active={reviewFilter === "all"}
                      onClick={() => setReviewFilter("all")}
                      className="mac-segment-btn !px-2 !py-[1.5px] !text-[10.5px] tabular-nums"
                    >
                      全部 {waitingReviews.length}
                    </button>
                    <button
                      type="button"
                      role="tab"
                      data-active={reviewFilter === "decision"}
                      onClick={() => setReviewFilter("decision")}
                      className="mac-segment-btn !px-2 !py-[1.5px] !text-[10.5px] tabular-nums"
                    >
                      {decisionReviews.length > 0 && (
                        <span
                          className="h-1.5 w-1.5 rounded-full"
                          style={{ backgroundColor: "var(--mac-purple)" }}
                        />
                      )}
                      等你拍板 {decisionReviews.length}
                    </button>
                  </div>
                </div>

                <div
                  className={`overflow-y-auto sc-scroll space-y-2.5 pr-0.5 ${
                    reposExpanded ? "max-h-[240px]" : "flex-1 min-h-0"
                  }`}
                >
                  {visibleReviews.length === 0 ? (
                    <div
                      className="py-8 text-center text-[11.5px]"
                      style={{ color: "var(--mac-secondary)" }}
                    >
                      近 7 天暂无卡住等你拍板的会话。
                    </div>
                  ) : (
                    visibleReviews.map((item, idx) => (
                      <div
                        key={item.id}
                        style={
                          idx > 0
                            ? { borderTop: "0.5px solid var(--mac-separator)" }
                            : undefined
                        }
                        className={idx > 0 ? "pt-2.5 space-y-1.5" : "space-y-1.5"}
                      >
                        {/* Row 1: Agent capsule + colored @repo pill + decision/blocker pill + relative age */}
                        <div className="flex items-center justify-between gap-2 min-w-0">
                          <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                            {(() => {
                              const reviewTone =
                                item.source === "dsh_session"
                                  ? {
                                      fg: "var(--mac-teal)",
                                      bg: "var(--mac-teal-soft)",
                                    }
                                  : item.source === "opencode_session" ||
                                      item.source === "opencode_hook"
                                    ? {
                                        fg: "var(--mac-purple)",
                                        bg: "var(--mac-purple-soft)",
                                      }
                                    : item.source === "claude_code_hook"
                                      ? {
                                          fg: "var(--mac-orange)",
                                          bg: "var(--mac-orange-soft)",
                                        }
                                      : item.source === "codex_hook" ||
                                          item.source === "codex_session"
                                        ? {
                                            fg: "var(--mac-green)",
                                            bg: "var(--mac-green-soft)",
                                          }
                                        : item.source === "cursor_hook"
                                          ? {
                                              fg: "var(--mac-cyan)",
                                              bg: "var(--mac-cyan-soft)",
                                            }
                                          : {
                                              fg: "var(--mac-indigo)",
                                              bg: "var(--mac-glass-pill)",
                                            };
                              return (
                                <span
                                  style={{
                                    backgroundColor: reviewTone.bg,
                                    color: reviewTone.fg,
                                    boxShadow:
                                      "inset 0 0.5px 0 var(--mac-specular), 0 0 0 0.5px var(--mac-separator)",
                                  }}
                                  className="inline-flex shrink-0 items-center rounded-full px-2 py-[1px] text-[10px] font-semibold"
                                >
                                  {item.agent_label}
                                </span>
                              );
                            })()}
                            {item.repo_name && (() => {
                              const projTone = getProjectTone(item.repo_name);
                              return (
                                <span
                                  style={{
                                    backgroundColor: projTone.bg,
                                    color: projTone.fg,
                                  }}
                                  className="inline-flex shrink-0 items-center gap-1 rounded-full px-2 py-[1px] font-mono-code text-[10px] font-semibold"
                                >
                                  <span
                                    className="h-1.5 w-1.5 rounded-full shrink-0"
                                    style={{ backgroundColor: projTone.dot }}
                                  />
                                  @{item.repo_name}
                                </span>
                              );
                            })()}
                            {item.pending_blocker ? (
                              <span
                                style={{
                                  backgroundColor: "var(--mac-orange-soft)",
                                  color: "var(--mac-orange)",
                                }}
                                className="inline-flex shrink-0 items-center rounded-full px-1.5 py-[1px] text-[10px] font-semibold"
                              >
                                有未完成项
                              </span>
                            ) : item.waiting_kind === "needs_decision" ? (
                              <span
                                style={{
                                  backgroundColor: "var(--mac-purple-soft)",
                                  color: "var(--mac-purple)",
                                }}
                                className="inline-flex shrink-0 items-center rounded-full px-1.5 py-[1px] text-[10px] font-semibold"
                              >
                                等你拍板
                              </span>
                            ) : null}
                          </div>
                          <span
                            className="shrink-0 text-[10.5px] tabular-nums"
                            style={{ color: "var(--mac-tertiary)" }}
                          >
                            {formatRelativeAge(item.finished_at)}
                          </span>
                        </div>

                        {/* Row 2: Full-width clear Task Title (never squeezed by badges!) */}
                        <p
                          className="text-[13px] font-semibold leading-[1.4] line-clamp-2"
                          style={{ color: "var(--mac-label)" }}
                          title={item.title}
                        >
                          {item.title}
                        </p>

                    {/* Up to 2 lines concise summary */}
                    {item.summary && (
                      <p
                        className="text-[11.5px] leading-[1.45] line-clamp-2"
                        style={{ color: "var(--mac-secondary)" }}
                        title={item.summary}
                      >
                        {item.summary}
                      </p>
                    )}

                    {/* Highlighted pending blocker / human-action callout */}
                    {item.pending_blocker && (
                      <div
                        style={{
                          backgroundColor: "var(--mac-orange-soft)",
                          color: "var(--mac-orange)",
                        }}
                        className="rounded-[8px] px-2.5 py-1.5 text-[11px] leading-[1.45] line-clamp-2"
                        title={item.pending_blocker}
                      >
                        <strong className="font-semibold">待你跟进：</strong>
                        {item.pending_blocker}
                      </div>
                    )}

                    {/* 3 crisp minimal actions: 去看看/回原会话 · 已阅 · 转入待办 */}
                    <div className="flex items-center gap-1.5 pt-0.5">
                      {item.target_path ? (
                        <button
                          type="button"
                          onClick={() =>
                            void store.openExternal(
                              "open_file",
                              item.target_path!,
                            )
                          }
                          title={`打开 ${item.target_path}`}
                          className="apple-glass-pill !py-[2.5px] !px-2.5 !text-[11px]"
                          style={{ color: "var(--mac-accent)" }}
                        >
                          <ExternalLink className="h-3 w-3" />
                          <span>去看看</span>
                        </button>
                      ) : (
                        item.session_id &&
                        !isReadOnly && (
                          <button
                            type="button"
                            onClick={() =>
                              void store.focusWaitingReviewSession(item.id)
                            }
                            title="切回原会话查看完整回复（不新建对话）"
                            className="apple-glass-pill !py-[2.5px] !px-2.5 !text-[11px]"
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
                                item.id,
                                "promote",
                              )
                            }
                            className={
                              item.pending_blocker
                                ? "mac-btn-primary !py-[2.5px] !px-2.5 !text-[11px]"
                                : "rounded-full px-2.5 py-[2.5px] text-[11px] font-medium transition-colors cursor-pointer hover:bg-[var(--mac-control-hover)]"
                            }
                            style={
                              item.pending_blocker
                                ? undefined
                                : { color: "var(--mac-label)" }
                            }
                          >
                            转入待办
                          </button>
                          <button
                            type="button"
                            onClick={() =>
                              void store.resolveWaitingReview(
                                item.id,
                                "dismiss",
                              )
                            }
                            className="rounded-full px-2.5 py-[2.5px] text-[11px] font-medium transition-colors cursor-pointer hover:bg-[var(--mac-control-hover)]"
                            style={{ color: "var(--mac-secondary)" }}
                          >
                            已阅
                          </button>
                        </>
                      )}
                    </div>
                  </div>
                    ))
                  )}

                  {(hiddenReviewCount > 0 || (reviewsExpanded && filteredReviews.length > 8)) && (
                    <div
                      className="pt-2"
                      style={{ borderTop: "0.5px solid var(--mac-separator)" }}
                    >
                      <button
                        type="button"
                        onClick={() => setReviewsExpanded((v) => !v)}
                        style={{
                          backgroundColor: "var(--mac-glass-pill)",
                          color: "var(--mac-secondary)",
                        }}
                        className="w-full rounded-[8px] py-1.5 text-[11px] font-medium hover:bg-[var(--mac-control-hover)] hover:text-[var(--mac-label)] transition-colors cursor-pointer"
                      >
                        {reviewsExpanded
                          ? "收起多余条目"
                          : `展开更多（还有 ${hiddenReviewCount} 项 · 近 7 天）`}
                      </button>
                    </div>
                  )}
                </div>
              </div>
            );
          })()}

          {/* Warm Translucent Ops Digest Callout Card */}
          {activeAlerts.length > 0 && (
            <div
              style={{
                backgroundColor: "var(--mac-orange-soft)",
                boxShadow:
                  "inset 0 0.5px 0 var(--mac-specular), 0 0 0 0.5px rgba(255, 149, 0, 0.22)",
              }}
              className="mb-3.5 rounded-[13px] p-3.5 space-y-2 shrink-0"
            >
              <div className="flex items-center justify-between text-[11.5px]">
                <span
                  className="font-semibold"
                  style={{ color: "var(--mac-label)" }}
                >
                  运营日报 {todayLogicalDate}.md
                </span>
                <span
                  className="text-[10.5px] tabular-nums"
                  style={{ color: "var(--mac-secondary)" }}
                >
                  {activeAlerts.length} 条提醒
                </span>
              </div>

              {activeAlerts.map((alert) => (
                <div key={alert.alert_id} className="space-y-1">
                  <p
                    className="text-[12px] leading-[1.55]"
                    style={{ color: "var(--mac-label)" }}
                  >
                    <span
                      className="mr-1.5 inline-block h-[7px] w-[7px] rounded-full align-middle"
                      style={{
                        backgroundColor:
                          alert.severity === "critical"
                            ? "var(--mac-red)"
                            : "var(--mac-orange)",
                      }}
                    />
                    <strong className="font-semibold">{alert.title}</strong>
                    {alert.body ? `（${alert.body}）` : ""}
                  </p>
                  {!isReadOnly && (
                    <div className="flex items-center gap-3 pl-3.5 pt-0.5">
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
          )}

          {/* Collapsible "项目与仓库" Section (Collapsed by default so 待你验收 gets full breathing room!) */}
          {(() => {
            const recentAbnormalCount = recentWorktrees.filter(
              (w) => w.health_level !== "green",
            ).length;
            const recentRedCount = recentWorktrees.filter(
              (w) => w.health_level === "red",
            ).length;
            const recentCleanCount = Math.max(
              0,
              recentWorktrees.length - recentAbnormalCount,
            );
            return (
              <div
                className={
                  reposExpanded
                    ? "flex flex-1 min-h-0 flex-col"
                    : "mt-auto shrink-0"
                }
              >
                <div
                  role="button"
                  tabIndex={0}
                  aria-expanded={reposExpanded}
                  onClick={() => setReposExpanded((v) => !v)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      setReposExpanded((v) => !v);
                    }
                  }}
                  style={{
                    backgroundColor: reposExpanded
                      ? "transparent"
                      : "var(--mac-recessed-bg)",
                    borderColor: "var(--mac-separator)",
                  }}
                  className={`flex items-center justify-between gap-2 shrink-0 cursor-pointer select-none transition-colors ${
                    reposExpanded
                      ? "mb-2.5 pb-1"
                      : "rounded-[11px] px-3 py-2.5 hover:bg-[var(--mac-control-hover)]"
                  }`}
                >
                  <div className="flex items-center gap-2 min-w-0">
                    {reposExpanded ? (
                      <ChevronDown
                        className="h-3.5 w-3.5 shrink-0"
                        style={{ color: "var(--mac-secondary)" }}
                      />
                    ) : (
                      <ChevronRight
                        className="h-3.5 w-3.5 shrink-0"
                        style={{ color: "var(--mac-secondary)" }}
                      />
                    )}
                    <div className="min-w-0">
                      <div className="flex items-center gap-1.5">
                        <h2 className="text-[13px] font-semibold tracking-[-0.015em] truncate">
                          项目与仓库
                        </h2>
                        {!reposExpanded && (
                          <div className="flex items-center gap-1.5 shrink-0">
                            {recentAbnormalCount > 0 ? (
                              <span
                                style={{
                                  backgroundColor:
                                    recentRedCount > 0
                                      ? "var(--mac-red-soft)"
                                      : "var(--mac-orange-soft)",
                                  color:
                                    recentRedCount > 0
                                      ? "var(--mac-red)"
                                      : "var(--mac-orange)",
                                }}
                                className="rounded-full px-2 py-[1px] text-[10.5px] font-semibold tabular-nums"
                              >
                                {recentAbnormalCount} 项待留意
                              </span>
                            ) : (
                              <span
                                style={{
                                  backgroundColor: "var(--mac-green-soft)",
                                  color: "var(--mac-green)",
                                }}
                                className="rounded-full px-2 py-[1px] text-[10.5px] font-semibold"
                              >
                                全部干净
                              </span>
                            )}
                            {recentCleanCount > 0 && recentAbnormalCount > 0 && (
                              <span
                                className="text-[10.5px] tabular-nums"
                                style={{ color: "var(--mac-tertiary)" }}
                              >
                                · {recentCleanCount} 干净
                              </span>
                            )}
                          </div>
                        )}
                      </div>
                      {reposExpanded && (
                        <p
                          className="text-[11px] tabular-nums"
                          style={{ color: "var(--mac-tertiary)" }}
                        >
                          更新于 {lastUpdatedClock} · 活跃{" "}
                          {recentWorktrees.length} 项
                          {staleWorktrees.length > 0
                            ? ` · 历史折叠 ${staleWorktrees.length} 项`
                            : ""}
                        </p>
                      )}
                    </div>
                  </div>

                  <div
                    className="flex items-center gap-1.5 shrink-0"
                    onClick={(e) => e.stopPropagation()}
                  >
                    {reposExpanded && (
                      <button
                        type="button"
                        onClick={() => setOnlyAbnormal((v) => !v)}
                        className={`rounded-full px-2.5 py-1 text-[11px] font-medium transition-all cursor-pointer ${
                          onlyAbnormal
                            ? "bg-[var(--mac-accent)] text-white"
                            : "bg-[var(--mac-glass-pill)] text-[var(--mac-secondary)] shadow-[0_0_0_0.5px_var(--mac-separator-strong)] hover:text-[var(--mac-label)]"
                        }`}
                      >
                        只看异常
                      </button>
                    )}
                    <button
                      type="button"
                      disabled={store.rescanning}
                      onClick={() => void handleManualRescan()}
                      title="刷新项目状态"
                      className="apple-glass-pill !p-1.5"
                    >
                      <RefreshCw
                        className={`h-3.5 w-3.5 opacity-75 ${store.rescanning ? "animate-spin" : ""}`}
                      />
                    </button>
                  </div>
                </div>

                {/* Expandable Hairline-Divided Inspector Repo List */}
                {reposExpanded && (
                  <div className="flex-1 min-h-0 overflow-y-auto sc-scroll px-2.5 -mx-2.5">
                    {!snapshot.git_available ? (
                      <div className="py-10 text-center">
                        <ShieldAlert
                          className="mx-auto h-5 w-5 mb-2"
                          style={{ color: "var(--mac-orange)" }}
                        />
                        <p className="text-[12.5px] font-medium">未检测到 Git</p>
                        <p
                          className="mt-1 text-[11.5px]"
                          style={{ color: "var(--mac-secondary)" }}
                        >
                          左侧待办可正常独立使用。
                        </p>
                      </div>
                    ) : visibleWorktrees.length === 0 ? (
                      <div
                        className="py-12 text-center text-[12.5px]"
                        style={{ color: "var(--mac-secondary)" }}
                      >
                        {onlyAbnormal
                          ? "所有项目均为干净状态，无异常。"
                          : "当前项目筛选下暂无仓库。"}
                      </div>
                    ) : (
                      <div className="space-y-3">
                        {recentWorktrees.length > 0 ? (
                          <div className="divide-y divide-[var(--mac-separator)]">
                            {recentWorktrees.map((wt) => (
                              <WorktreeCard
                                key={wt.worktree_path}
                                worktree={wt}
                                activeSessions={matchWorktreeSessions(
                                  wt,
                                  activeSessions,
                                )}
                                agentConnectors={agentConnectors}
                                preferredOpenTarget={
                                  config.preferred_open_target ?? null
                                }
                                flat
                                highlighted={hoveredRepo === wt.repo_name}
                                onOpenExternal={(target, path) =>
                                  void store.openExternal(target, path)
                                }
                                onOpenProgress={onOpenProgress}
                                onSelectProject={(repo) =>
                                  setProjectOrTagFilter((prev) =>
                                    prev === `repo:${repo}`
                                      ? "all"
                                      : `repo:${repo}`,
                                  )
                                }
                              />
                            ))}
                          </div>
                        ) : (
                          <div
                            className="py-6 text-center text-[12px]"
                            style={{ color: "var(--mac-secondary)" }}
                          >
                            {onlyAbnormal
                              ? "近 7 天活跃项目均干净无异常。"
                              : "近 7 天暂无活跃项目。"}
                          </div>
                        )}

                        {staleWorktrees.length > 0 && (
                          <div
                            className="pt-2"
                            style={{
                              borderTop: "0.5px solid var(--mac-separator)",
                            }}
                          >
                            <button
                              type="button"
                              aria-expanded={staleExpanded}
                              onClick={() => setStaleExpanded((prev) => !prev)}
                              style={{
                                backgroundColor: "var(--mac-recessed-bg)",
                                color: "var(--mac-secondary)",
                              }}
                              className="flex w-full items-center justify-between rounded-[9px] px-3 py-2 text-[11.5px] font-medium hover:bg-[var(--mac-control-hover)] hover:text-[var(--mac-label)] transition-colors cursor-pointer"
                            >
                              <span className="inline-flex items-center gap-1.5">
                                <History className="h-3.5 w-3.5 opacity-75" />
                                <span>
                                  历史残留与旧分支 ({staleWorktrees.length})
                                </span>
                              </span>
                              {staleExpanded ? (
                                <ChevronDown className="h-3.5 w-3.5 opacity-75" />
                              ) : (
                                <ChevronRight className="h-3.5 w-3.5 opacity-75" />
                              )}
                            </button>

                            {staleExpanded && (
                              <div className="mt-1.5 divide-y divide-[var(--mac-separator)] opacity-90">
                                {staleWorktrees.map((wt) => (
                                  <WorktreeCard
                                    key={wt.worktree_path}
                                    worktree={wt}
                                    activeSessions={matchWorktreeSessions(
                                      wt,
                                      activeSessions,
                                    )}
                                    agentConnectors={agentConnectors}
                                    preferredOpenTarget={
                                      config.preferred_open_target ?? null
                                    }
                                    flat
                                    highlighted={hoveredRepo === wt.repo_name}
                                    onOpenExternal={(target, path) =>
                                      void store.openExternal(target, path)
                                    }
                                    onOpenProgress={onOpenProgress}
                                    onSelectProject={(repo) =>
                                      setProjectOrTagFilter((prev) =>
                                        prev === `repo:${repo}`
                                          ? "all"
                                          : `repo:${repo}`,
                                      )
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
            );
          })()}
        </aside>
      </main>
    </div>
  );
}
