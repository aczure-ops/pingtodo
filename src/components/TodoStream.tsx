import {
  type FormEvent,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  Check,
  ChevronDown,
  Code2,
  Flame,
  GitCommitHorizontal,
  History,
  Pause,
  Play,
  Plus,
  RotateCcw,
  Sparkles,
  Terminal,
} from "lucide-react";
import type {
  ActiveAgentSession,
  AgentKind,
  HandoffMode,
  MatchedOriginSession,
  RepoWorktreeStatus,
  TodoItem,
  TodoPriority,
} from "../types";
import {
  CATEGORY_DISPLAY_ORDER,
  getAgentTone,
  getCategoryTone,
  getPriorityTone,
  getProjectTone,
  hasExplicitTagSyntax,
  inferCategoryFromText,
  resolveTodoCategory,
  resolveTodoProject,
  type TodoGroupBy,
} from "../utils/autoClassify";
import { resolveTodoHandoffLabel } from "../utils/smartOpen";

export type TodoStatusFilter = "all" | "incomplete" | "doing" | "done";
export type TodoPriorityFilter = "all" | TodoPriority;

const PRIORITIES: TodoPriority[] = ["P0", "P1", "P2"];

const PRIORITY_META: Record<
  TodoPriority,
  { badge: string; heading: string; dotColor: string }
> = {
  P0: {
    badge: "P0",
    heading: "核心止血 · 今日必达",
    dotColor: "var(--mac-red)",
  },
  P1: {
    badge: "P1",
    heading: "核心增长 · 主线推进",
    dotColor: "var(--mac-orange)",
  },
  P2: {
    badge: "P2",
    heading: "顺手收口 · 低优优化",
    dotColor: "var(--mac-tertiary)",
  },
};

/** Renders inline `code` segments as whisper-soft borderless Apple code chips */
function renderRichText(text: string, small = false) {
  const parts = text.split(/(`[^`]+`)/g);
  return parts.map((part, idx) => {
    if (part.startsWith("`") && part.endsWith("`") && part.length > 2) {
      return (
        <code
          key={idx}
          style={{
            backgroundColor: "var(--mac-recessed-bg)",
            color: "var(--mac-label)",
          }}
          className={`mx-0.5 rounded-[5px] font-mono-code font-normal ${
            small
              ? "px-1.5 py-[0.5px] text-[11px]"
              : "px-1.5 py-[1px] text-[12px]"
          }`}
        >
          {part.slice(1, -1)}
        </code>
      );
    }
    return <span key={idx}>{part}</span>;
  });
}

interface TodoStreamProps {
  items: TodoItem[];
  flashingTodoId: string | null;
  selectedTodoId?: string | null;
  isReadOnly?: boolean;
  compact?: boolean;
  groupBy?: TodoGroupBy;
  statusFilter?: TodoStatusFilter;
  priorityFilter?: TodoPriorityFilter;
  projectOrTagFilter?: string;
  availableProjects?: string[];
  progressableProjects?: string[];
  availableTags?: string[];
  worktrees?: RepoWorktreeStatus[];
  activeSessions?: ActiveAgentSession[];
  matchedSessions?: Record<string, MatchedOriginSession>;
  showSearch?: boolean;
  showFilters?: boolean;
  showQuickAdd?: boolean;
  quickAddAtTop?: boolean;
  emptyStateSlot?: ReactNode;
  onResetFilters?: () => void;
  onToggle: (item: TodoItem) => void;
  onMarkDoing: (item: TodoItem) => void;
  onHandoffTodo?: (
    item: TodoItem,
    overrideAgent?: AgentKind | null,
    mode?: HandoffMode,
  ) => void;
  onAdd: (rawInput: string, defaultPriority?: TodoPriority) => void;
  onOpenTriage: (item: TodoItem) => void;
  onOpenProjectProgress?: (repoName: string, branch?: string | null) => void;
  onSelectTodo?: (item: TodoItem) => void;
  onHoverRepoBinding?: (repoName: string | null) => void;
}

export function TodoStream({
  items,
  flashingTodoId,
  selectedTodoId = null,
  isReadOnly = false,
  compact = false,
  groupBy = "priority",
  statusFilter: controlledStatus,
  priorityFilter: controlledPriority,
  projectOrTagFilter = "all",
  availableProjects = [],
  progressableProjects,
  availableTags = [],
  worktrees = [],
  activeSessions = [],
  matchedSessions = {},
  showFilters = false,
  showQuickAdd = true,
  quickAddAtTop = false,
  emptyStateSlot,
  onResetFilters,
  onToggle,
  onMarkDoing,
  onHandoffTodo,
  onAdd,
  onOpenTriage,
  onOpenProjectProgress,
  onSelectTodo,
  onHoverRepoBinding,
}: TodoStreamProps) {
  const [localStatus, setLocalStatus] = useState<TodoStatusFilter>("all");
  const [localPriority, setLocalPriority] =
    useState<TodoPriorityFilter>("all");
  const [quickTitle, setQuickTitle] = useState("");
  const [quickNote, setQuickNote] = useState("");
  const [noteExpanded, setNoteExpanded] = useState(false);
  const [defaultPriority, setDefaultPriority] = useState<TodoPriority>("P1");
  const [selectedContext, setSelectedContext] = useState<string>("");
  const [copiedSha, setCopiedSha] = useState<string | null>(null);
  const [openMenuTodoId, setOpenMenuTodoId] = useState<string | null>(null);
  const [menuOpenUpward, setMenuOpenUpward] = useState(false);
  const activeMenuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!openMenuTodoId) return;
    const onMouseDown = (e: MouseEvent) => {
      if (
        activeMenuRef.current &&
        !activeMenuRef.current.contains(e.target as Node)
      ) {
        setOpenMenuTodoId(null);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        setOpenMenuTodoId(null);
      }
    };
    window.addEventListener("mousedown", onMouseDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onMouseDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [openMenuTodoId]);

  const handleToggleSplitMenu = (
    e: ReactMouseEvent<HTMLButtonElement>,
    todoId: string,
  ) => {
    e.stopPropagation();
    if (openMenuTodoId === todoId) {
      setOpenMenuTodoId(null);
      return;
    }
    const rect = e.currentTarget.getBoundingClientRect();
    const spaceBelow = window.innerHeight - rect.bottom;
    setMenuOpenUpward(spaceBelow < 220);
    setOpenMenuTodoId(todoId);
  };

  const activeStatus = controlledStatus ?? localStatus;
  const activePriority = controlledPriority ?? localPriority;

  // Live auto-category preview for quick-add when user hasn't picked/typed an explicit tag
  const inferredQuickCategory = useMemo(() => {
    if (selectedContext.startsWith("tag:")) return null;
    if (hasExplicitTagSyntax(quickTitle)) return null;
    return inferCategoryFromText(`${quickTitle} ${quickNote}`);
  }, [quickTitle, quickNote, selectedContext]);

  const filteredItems = useMemo(() => {
    return items.filter((item) => {
      if (activeStatus === "incomplete") {
        if (item.status !== "pending" && item.status !== "doing") return false;
      } else if (activeStatus === "doing") {
        if (item.status !== "doing") return false;
      } else if (activeStatus === "done") {
        if (item.status !== "done") return false;
      }

      if (activePriority !== "all" && item.priority !== activePriority) {
        return false;
      }

      if (projectOrTagFilter !== "all") {
        if (projectOrTagFilter.startsWith("repo:")) {
          const repo = projectOrTagFilter.slice(5);
          const resolvedRepo = resolveTodoProject(item, availableProjects);
          if (resolvedRepo !== repo) return false;
        } else if (projectOrTagFilter.startsWith("tag:")) {
          const tag = projectOrTagFilter.slice(4);
          const resolvedCat = resolveTodoCategory(item);
          if (!item.tags.includes(tag) && resolvedCat !== tag) return false;
        }
      }

      return true;
    });
  }, [
    items,
    activeStatus,
    activePriority,
    projectOrTagFilter,
    availableProjects,
  ]);

  // 1) Grouped by Priority (with smart intra-priority category clustering!)
  const groupedByPriority = useMemo(() => {
    const map: Record<TodoPriority, TodoItem[]> = { P0: [], P1: [], P2: [] };
    for (const item of filteredItems) {
      map[item.priority].push(item);
    }
    // Keep same-category items neatly adjacent inside each priority bucket
    for (const prio of PRIORITIES) {
      const catFirstIdx = new Map<string, number>();
      map[prio].forEach((item, idx) => {
        const cat = resolveTodoCategory(item);
        if (!catFirstIdx.has(cat)) catFirstIdx.set(cat, idx);
      });
      map[prio].sort((a, b) => {
        const ca = catFirstIdx.get(resolveTodoCategory(a)) ?? 0;
        const cb = catFirstIdx.get(resolveTodoCategory(b)) ?? 0;
        if (ca !== cb) return ca - cb;
        return a.line_index - b.line_index;
      });
    }
    return map;
  }, [filteredItems]);

  // 2) Grouped by Category (auto-classified)
  const groupedByCategory = useMemo(() => {
    const map = new Map<string, TodoItem[]>();
    for (const item of filteredItems) {
      const cat = resolveTodoCategory(item);
      const list = map.get(cat) ?? [];
      list.push(item);
      map.set(cat, list);
    }
    return Array.from(map.entries()).sort(([a], [b]) => {
      if (a === "未分类") return 1;
      if (b === "未分类") return -1;
      const ia = CATEGORY_DISPLAY_ORDER.indexOf(a);
      const ib = CATEGORY_DISPLAY_ORDER.indexOf(b);
      if (ia !== -1 && ib !== -1) return ia - ib;
      if (ia !== -1) return -1;
      if (ib !== -1) return 1;
      return a.localeCompare(b, "zh-CN");
    });
  }, [filteredItems]);

  // 3) Grouped by Project (explicit @repo or auto-inferred from title/notes)
  const groupedByProject = useMemo(() => {
    const map = new Map<string, TodoItem[]>();
    for (const item of filteredItems) {
      const proj = resolveTodoProject(item, availableProjects) ?? "通用 / 未归属项目";
      const list = map.get(proj) ?? [];
      list.push(item);
      map.set(proj, list);
    }
    return Array.from(map.entries()).sort(([a, listA], [b, listB]) => {
      if (a === "通用 / 未归属项目") return 1;
      if (b === "通用 / 未归属项目") return -1;
      if (listB.length !== listA.length) return listB.length - listA.length;
      return a.localeCompare(b);
    });
  }, [filteredItems, availableProjects]);

  const hasActiveFilters =
    activeStatus !== "all" ||
    activePriority !== "all" ||
    projectOrTagFilter !== "all";

  const handleQuickSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!quickTitle.trim() || isReadOnly) return;

    const pieces: string[] = [];
    if (selectedContext.startsWith("tag:")) {
      const tag = selectedContext.slice(4);
      pieces.push(`[${tag}]`, quickTitle.trim());
    } else if (inferredQuickCategory) {
      // Auto-classify with clean bracket tag matching user's native style
      pieces.push(`[${inferredQuickCategory}]`, quickTitle.trim());
      if (selectedContext.startsWith("repo:")) {
        pieces.push(`@${selectedContext.slice(5)}`);
      }
    } else {
      pieces.push(quickTitle.trim());
      if (selectedContext.startsWith("repo:")) {
        pieces.push(`@${selectedContext.slice(5)}`);
      }
    }
    if (quickNote.trim()) {
      pieces.push(`— ${quickNote.trim()}`);
    }

    const effectivePriority =
      activePriority !== "all" ? activePriority : defaultPriority;
    onAdd(pieces.join(" "), effectivePriority);
    setQuickTitle("");
    setQuickNote("");
    setNoteExpanded(false);
  };

  const handleCopySha = async (sha: string) => {
    try {
      await navigator.clipboard.writeText(sha);
      setCopiedSha(sha);
      window.setTimeout(() => setCopiedSha(null), 1200);
    } catch {
      // Ignore clipboard failure
    }
  };

  const renderRow = (item: TodoItem, options?: { showPriorityBadge?: boolean; hideCategoryPill?: boolean }) => {
    const isFlashing = flashingTodoId === item.id;
    const isSelected = selectedTodoId === item.id;
    const isDone = item.status === "done";
    const isDoing = item.status === "doing";
    const isDropped = item.status === "dropped";
    const isMenuOpen = openMenuTodoId === item.id;
    const matchedSession = matchedSessions[item.id] ?? null;
    const handoffLabel = resolveTodoHandoffLabel(
      item,
      worktrees,
      activeSessions,
      matchedSession,
    );
    const matchedAgentLabel = matchedSession
      ? matchedSession.agent === "antigravity"
        ? "Antigravity"
        : matchedSession.agent === "codex"
          ? "Codex"
          : matchedSession.agent === "claude_code"
            ? "Claude Code"
            : matchedSession.agent === "dsh"
              ? "DSH"
              : matchedSession.agent === "opencode"
                ? "OpenCode"
                : "Cursor"
      : null;

    const inferredProject = resolveTodoProject(item, availableProjects);
    const resolvedCategory = resolveTodoCategory(item);
    const prioTone = getPriorityTone(item.priority);
    // Deduplicate synonymous `告警` + `ops` tags so we never render two red badges side by side
    const hasChineseAlertTag = item.tags.some((t) => t.trim() === "告警");
    const displayTags = item.tags.filter(
      (t) => !(hasChineseAlertTag && t.trim().toLowerCase() === "ops"),
    );
    const showInferredCategoryPill =
      !compact &&
      !options?.hideCategoryPill &&
      displayTags.length === 0 &&
      resolvedCategory !== "未分类";

    return (
      <div
        key={item.id}
        onClick={() => onSelectTodo?.(item)}
        onMouseEnter={() => onHoverRepoBinding?.(inferredProject)}
        onMouseLeave={() => onHoverRepoBinding?.(null)}
        style={{
          backgroundColor: isSelected ? "var(--mac-recessed-bg)" : undefined,
        }}
        className={`group flex items-start gap-3 py-3 transition-colors hover:bg-[var(--mac-recessed-bg)]/70 rounded-[10px] ${
          compact ? "px-2.5 !py-2 !gap-2" : "px-2.5"
        } ${isFlashing ? "animate-shimmer-row" : ""}`}
      >
        {/* Native Apple Reminders circular checkbox */}
        <button
          type="button"
          disabled={isReadOnly || isDropped}
          onClick={(e) => {
            e.stopPropagation();
            onToggle(item);
          }}
          title={
            isDone
              ? "取消完成"
              : isDropped
                ? "已放弃/拆解"
                : "标记完成 (Space)"
          }
          style={{
            backgroundColor: isDone
              ? "var(--mac-green)"
              : isDoing
                ? "var(--mac-accent-soft)"
                : "transparent",
            borderColor: isDone
              ? "var(--mac-green)"
              : isDoing
                ? "var(--mac-accent)"
                : "var(--mac-separator-strong)",
          }}
          className={`mt-[2px] flex h-[18px] w-[18px] shrink-0 items-center justify-center rounded-full border-[1.5px] transition-all ${
            isReadOnly || isDropped
              ? "cursor-default opacity-55"
              : "cursor-pointer hover:border-[var(--mac-accent)]"
          } ${isFlashing ? "animate-check-pop" : ""}`}
        >
          {isDone && <Check className="h-3 w-3 stroke-[3] text-white" />}
          {isDoing && (
            <span
              className="h-2 w-2 rounded-full animate-doing-dot"
              style={{ backgroundColor: "var(--mac-accent)" }}
            />
          )}
          {isDropped && (
            <span
              className="h-[1.5px] w-2 rounded-full"
              style={{ backgroundColor: "var(--mac-tertiary)" }}
            />
          )}
        </button>

        {/* Content Column */}
        <div className="min-w-0 flex-1">
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0 flex-1">
              <p
                style={{
                  color:
                    isDone || isDropped
                      ? "var(--mac-tertiary)"
                      : "var(--mac-label)",
                }}
                className={`${
                  compact
                    ? "text-[12.5px]"
                    : "text-[14px] font-medium tracking-[-0.01em]"
                } leading-[1.45] break-words`}
              >
                {(options?.showPriorityBadge ||
                  (compact && item.priority === "P0")) && (
                  <span
                    style={{
                      color:
                        isDone || isDropped ? "var(--mac-tertiary)" : prioTone.fg,
                    }}
                    className="mr-1.5 font-mono-code text-[11px] font-semibold align-baseline"
                  >
                    {item.priority}
                  </span>
                )}
                {!compact &&
                  !options?.hideCategoryPill &&
                  displayTags.length > 0 && (
                    <span className="mr-1.5 inline-flex flex-wrap items-center gap-1 align-baseline">
                      {displayTags.map((tag) => {
                        const tagTone = getCategoryTone(tag);
                        return (
                          <span
                            key={tag}
                            style={{
                              backgroundColor: "var(--mac-recessed-bg)",
                              color:
                                isDone || isDropped
                                  ? "var(--mac-tertiary)"
                                  : "var(--mac-secondary)",
                            }}
                            className="inline-flex items-center gap-1.5 rounded-full px-2 py-[1px] text-[11px] font-medium"
                          >
                            <span
                              className="h-[5.5px] w-[5.5px] rounded-full shrink-0"
                              style={{
                                backgroundColor:
                                  isDone || isDropped
                                    ? "var(--mac-tertiary)"
                                    : tagTone.dot,
                              }}
                            />
                            {tag}
                          </span>
                        );
                      })}
                    </span>
                  )}
                {showInferredCategoryPill && (() => {
                  const catTone = getCategoryTone(resolvedCategory);
                  return (
                    <span
                      style={{
                        backgroundColor: "var(--mac-recessed-bg)",
                        color:
                          isDone || isDropped
                            ? "var(--mac-tertiary)"
                            : "var(--mac-secondary)",
                      }}
                      className="mr-1.5 inline-flex items-center gap-1.5 rounded-full px-2 py-[1px] text-[11px] font-medium align-baseline"
                      title="由 PingTodo 本地规则自动识别归类（未修改原文件）"
                    >
                      <span
                        className="h-[5.5px] w-[5.5px] rounded-full shrink-0"
                        style={{
                          backgroundColor:
                            isDone || isDropped
                              ? "var(--mac-tertiary)"
                              : catTone.dot,
                        }}
                      />
                      {resolvedCategory}
                    </span>
                  );
                })()}
                <span className={isDone || isDropped ? "line-through" : ""}>
                  {renderRichText(item.clean_text || item.title)}
                </span>
              </p>

              {/* Soft indented sub-notes */}
              {!compact && item.notes && item.notes.length > 0 && (
                <ul
                  className="mt-1.5 space-y-1"
                  style={{
                    color:
                      isDone || isDropped
                        ? "var(--mac-tertiary)"
                        : "var(--mac-secondary)",
                  }}
                >
                  {item.notes.map((note, idx) => (
                    <li
                      key={idx}
                      className="flex items-start gap-2 text-[12.5px] leading-[1.58] break-words"
                    >
                      <span
                        className="mt-[8.5px] h-[3.5px] w-[3.5px] shrink-0 rounded-full"
                        style={{ backgroundColor: "var(--mac-tertiary)" }}
                      />
                      <span className="min-w-0 flex-1">
                        {renderRichText(note, true)}
                      </span>
                    </li>
                  ))}
                </ul>
              )}

              {/* Restrained dot-only metadata row (zero heavy colored background bars) */}
              {(item.repo_binding ||
                matchedSession ||
                (compact && displayTags.length > 0) ||
                item.commit_sha) && (
                <div className="mt-1.5 flex flex-wrap items-center gap-x-2.5 gap-y-1 text-[11px]">
                  {compact &&
                    displayTags.map((tag) => {
                      const tagTone = getCategoryTone(tag);
                      return (
                        <span
                          key={tag}
                          style={{
                            color:
                              isDone || isDropped
                                ? "var(--mac-tertiary)"
                                : "var(--mac-secondary)",
                          }}
                          className="inline-flex items-center gap-1 text-[10.5px]"
                        >
                          <span
                            className="h-[5px] w-[5px] rounded-full shrink-0"
                            style={{
                              backgroundColor:
                                isDone || isDropped
                                  ? "var(--mac-tertiary)"
                                  : tagTone.dot,
                            }}
                          />
                          <span>{tag}</span>
                        </span>
                      );
                    })}
                  {item.repo_binding && (() => {
                    const projTone = getProjectTone(item.repo_binding.repo);
                    return (
                      <span
                        style={{ color: "var(--mac-secondary)" }}
                        className="inline-flex items-center gap-1 font-mono-code text-[10.5px]"
                      >
                        <span
                          className="h-[5px] w-[5px] rounded-full shrink-0"
                          style={{ backgroundColor: projTone.dot }}
                        />
                        @{item.repo_binding.repo}
                        {item.repo_binding.branch
                          ? `/${item.repo_binding.branch}`
                          : ""}
                      </span>
                    );
                  })()}
                  {matchedSession && !isDone && !isDropped && (() => {
                    const agentTone = getAgentTone(matchedSession.agent);
                    return (
                      <span
                        style={{ color: "var(--mac-tertiary)" }}
                        className="inline-flex max-w-[290px] items-center gap-1 text-[10.5px]"
                        title={`${matchedSession.match_reason} · ${matchedAgentLabel}：${matchedSession.title}`}
                      >
                        <History
                          className="h-2.5 w-2.5 shrink-0"
                          style={{ color: agentTone.dot }}
                        />
                        <span className="truncate">
                          {matchedAgentLabel} · {matchedSession.title}
                        </span>
                      </span>
                    );
                  })()}
                  {item.commit_sha && (
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        void handleCopySha(item.commit_sha!);
                      }}
                      title="点击复制 Commit SHA"
                      style={{
                        backgroundColor: "var(--mac-green-soft)",
                        color: "var(--mac-green)",
                      }}
                      className="inline-flex items-center gap-1 rounded-full px-2 py-[1px] font-mono-code text-[10.5px] hover:opacity-80 cursor-pointer"
                    >
                      <GitCommitHorizontal className="h-2.5 w-2.5" />
                      <span>
                        {copiedSha === item.commit_sha
                          ? "已复制"
                          : item.commit_sha.slice(0, 7)}
                      </span>
                    </button>
                  )}
                </div>
              )}
            </div>

            {/* Right-side clear text action pills */}
            <div className="flex items-center gap-1.5 shrink-0 pt-[1px]">
              {item.triage_required && !isReadOnly && (
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    onOpenTriage(item);
                  }}
                  style={{
                    backgroundColor: "var(--mac-orange-soft)",
                    color: "var(--mac-orange)",
                  }}
                  className="inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium hover:opacity-85 cursor-pointer"
                >
                  <Flame className="h-3 w-3" />
                  <span>滞留 {item.carry_count}d</span>
                </button>
              )}

              {!item.triage_required && item.carry_count > 0 && !isDone && (
                <span
                  className="text-[11px] tabular-nums"
                  style={{ color: "var(--mac-tertiary)" }}
                  title={`已连续结转 ${item.carry_count} 天`}
                >
                  +{item.carry_count}d
                </span>
              )}

              {inferredProject &&
                onOpenProjectProgress &&
                !compact &&
                (!progressableProjects ||
                  progressableProjects.some(
                    (p) => p.toLowerCase() === inferredProject.toLowerCase(),
                  )) && (
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    onOpenProjectProgress(
                      inferredProject,
                      item.repo_binding?.branch ?? null,
                    );
                  }}
                  title={`查看项目「${inferredProject}」的进展、改动文件与 AI 实时轨迹`}
                  style={{
                    backgroundColor: "var(--mac-recessed-bg)",
                    color: "var(--mac-secondary)",
                  }}
                  className="rounded-full px-2.5 py-[2px] text-[11px] font-medium transition-all cursor-pointer opacity-0 group-hover:opacity-100 focus-visible:opacity-100 hover:bg-[var(--mac-accent-soft)] hover:text-[var(--mac-accent)]"
                >
                  进展
                </button>
              )}

              {!isReadOnly && !isDone && !isDropped && (
                <div
                  ref={isMenuOpen ? activeMenuRef : undefined}
                  className={`relative inline-flex items-center shrink-0 transition-opacity ${
                    isDoing || isMenuOpen || compact
                      ? "opacity-100"
                      : "opacity-0 group-hover:opacity-100 focus-within:opacity-100"
                  }`}
                >
                  <div
                    style={{
                      backgroundColor: "var(--mac-recessed-bg)",
                      color: "var(--mac-label)",
                      boxShadow:
                        "inset 0 0.5px 0 var(--mac-specular), 0 0 0 0.5px var(--mac-separator-strong)",
                    }}
                    className="inline-flex items-center rounded-full overflow-hidden"
                  >
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        setOpenMenuTodoId(null);
                        if (onHandoffTodo) {
                          onHandoffTodo(item, null, "resume_origin");
                        } else {
                          onMarkDoing(item);
                        }
                      }}
                      title={
                        matchedSession
                          ? matchedSession.agent === "antigravity"
                            ? `一键自动跳回 Antigravity 原会话「${matchedSession.title}」（不新建对话）`
                            : `直接续接 ${matchedAgentLabel} 原会话「${matchedSession.title}」`
                          : "切回对应 Agent（不主动新建对话；点右侧 ▾ 可显式新开对话）"
                      }
                      className={`${
                        compact
                          ? "pl-2 pr-1.5 py-[2px] text-[10.5px]"
                          : "pl-2.5 pr-1.5 py-[2.5px] text-[11px]"
                      } font-medium whitespace-nowrap hover:bg-[var(--mac-control-hover)] transition-colors cursor-pointer`}
                    >
                      {handoffLabel}
                    </button>
                    <span
                      className="h-3.5 w-[0.5px] shrink-0"
                      style={{
                        backgroundColor: "var(--mac-separator-strong)",
                      }}
                    />
                    <button
                      type="button"
                      aria-haspopup="menu"
                      aria-expanded={isMenuOpen}
                      title="回原会话、在指定 Agent 新开对话或仅切换状态"
                      onClick={(e) => handleToggleSplitMenu(e, item.id)}
                      className={`${
                        compact ? "px-1 py-[2px]" : "px-1.5 py-[2.5px]"
                      } inline-flex items-center justify-center hover:bg-[var(--mac-control-hover)] transition-colors cursor-pointer`}
                    >
                      <ChevronDown className="h-3 w-3 opacity-80" />
                    </button>
                  </div>

                  {isMenuOpen && (
                    <div
                      role="menu"
                      onClick={(e) => e.stopPropagation()}
                      style={{ color: "var(--mac-label)" }}
                      className={`apple-glass-menu absolute right-0 z-50 w-[244px] rounded-[11px] p-1 text-[12px] ${
                        menuOpenUpward ? "bottom-full mb-1.5" : "top-full mt-1.5"
                      }`}
                    >
                      {matchedSession && (
                        <>
                          <div
                            className="px-2.5 pt-1 pb-0.5 text-[10.5px] font-medium"
                            style={{ color: "var(--mac-tertiary)" }}
                          >
                            回到原会话（不新建）
                          </div>
                          <button
                            type="button"
                            role="menuitem"
                            onClick={() => {
                              setOpenMenuTodoId(null);
                              onHandoffTodo?.(
                                item,
                                matchedSession.agent,
                                "resume_origin",
                              );
                            }}
                            className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                          >
                            <History className="h-3.5 w-3.5 shrink-0 opacity-85" />
                            <span className="truncate">
                              {matchedAgentLabel} · {matchedSession.title}
                            </span>
                          </button>
                          {matchedSession.agent === "antigravity" && (
                            <button
                              type="button"
                              role="menuitem"
                              onClick={() => {
                                setOpenMenuTodoId(null);
                                onHandoffTodo?.(
                                  item,
                                  "antigravity",
                                  "cli_resume",
                                );
                              }}
                              className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                            >
                              <Terminal className="h-3.5 w-3.5 shrink-0 opacity-80" />
                              <span>用 agy CLI 按 ID 续接原会话</span>
                            </button>
                          )}
                          <div
                            className="my-1 h-[0.5px]"
                            style={{ backgroundColor: "var(--mac-separator)" }}
                          />
                        </>
                      )}

                      <div
                        className="px-2.5 pt-1 pb-0.5 text-[10.5px] font-medium"
                        style={{ color: "var(--mac-tertiary)" }}
                      >
                        新开对话处理
                      </div>

                      <button
                        type="button"
                        role="menuitem"
                        onClick={() => {
                          setOpenMenuTodoId(null);
                          onHandoffTodo?.(item, "antigravity", "new_chat");
                        }}
                        className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                      >
                        <Sparkles className="h-3.5 w-3.5 shrink-0 opacity-80" />
                        <span>在 Antigravity 新开对话</span>
                      </button>

                      <button
                        type="button"
                        role="menuitem"
                        onClick={() => {
                          setOpenMenuTodoId(null);
                          onHandoffTodo?.(item, "claude_code", "new_chat");
                        }}
                        className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                      >
                        <Terminal className="h-3.5 w-3.5 shrink-0 opacity-80" />
                        <span>在 Claude Code 新开会话</span>
                      </button>

                      <button
                        type="button"
                        role="menuitem"
                        onClick={() => {
                          setOpenMenuTodoId(null);
                          onHandoffTodo?.(item, "codex", "new_chat");
                        }}
                        className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                      >
                        <Terminal className="h-3.5 w-3.5 shrink-0 opacity-80" />
                        <span>在 Codex 新开会话</span>
                      </button>

                      <button
                        type="button"
                        role="menuitem"
                        onClick={() => {
                          setOpenMenuTodoId(null);
                          onHandoffTodo?.(item, "cursor", "new_chat");
                        }}
                        className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                      >
                        <Code2 className="h-3.5 w-3.5 shrink-0 opacity-80" />
                        <span>在 Cursor 新开对话</span>
                      </button>

                      <button
                        type="button"
                        role="menuitem"
                        onClick={() => {
                          setOpenMenuTodoId(null);
                          onHandoffTodo?.(item, "dsh", "new_chat");
                        }}
                        className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                      >
                        <Sparkles className="h-3.5 w-3.5 shrink-0 opacity-80" />
                        <span>在 DSH 新开对话</span>
                      </button>

                      <button
                        type="button"
                        role="menuitem"
                        onClick={() => {
                          setOpenMenuTodoId(null);
                          onHandoffTodo?.(item, "opencode", "new_chat");
                        }}
                        className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                      >
                        <Terminal className="h-3.5 w-3.5 shrink-0 opacity-80" />
                        <span>在 OpenCode 新开会话</span>
                      </button>

                      <div
                        className="my-1 h-[0.5px]"
                        style={{ backgroundColor: "var(--mac-separator)" }}
                      />

                      <button
                        type="button"
                        role="menuitem"
                        onClick={() => {
                          setOpenMenuTodoId(null);
                          onMarkDoing(item);
                        }}
                        className="flex w-full items-center gap-2 rounded-[7px] px-2.5 py-1.5 text-left hover:bg-[var(--mac-accent)] hover:text-white cursor-pointer transition-colors"
                      >
                        {isDoing ? (
                          <Pause className="h-3.5 w-3.5 shrink-0 opacity-80" />
                        ) : (
                          <Play className="h-3.5 w-3.5 shrink-0 opacity-80" />
                        )}
                        <span>
                          {isDoing
                            ? "仅标记暂停（不拉起窗口）"
                            : "仅标记进行中（不拉起窗口）"}
                        </span>
                      </button>
                    </div>
                  )}
                </div>
              )}
            </div>
          </div>
        </div>
      </div>
    );
  };

  /* Sleek Apple-native recessed quick-add composer with live auto-category badge */
  const quickAddForm = showQuickAdd && !isReadOnly && (
    <form
      onSubmit={handleQuickSubmit}
      style={{
        backgroundColor: "var(--mac-recessed-bg)",
      }}
      className={`${
        quickAddAtTop ? "mb-5" : "mt-3"
      } rounded-[12px] p-2 transition-colors focus-within:ring-[1.5px] focus-within:ring-[var(--mac-accent)]/40 shrink-0`}
    >
      <div className="flex items-center gap-1.5">
        <input
          type="text"
          value={quickTitle}
          onFocus={() => setNoteExpanded(true)}
          onChange={(e) => setQuickTitle(e.target.value)}
          placeholder="新增待办，回车直接写入 Markdown（自动识别分类）…"
          className="min-w-0 flex-1 bg-transparent px-2.5 py-1 text-[13px] text-[var(--mac-label)] placeholder:text-[var(--mac-tertiary)] focus:outline-none"
        />

        {inferredQuickCategory && (() => {
          const tone = getCategoryTone(inferredQuickCategory);
          return (
            <span
              style={{
                backgroundColor: tone.bg,
                color: tone.fg,
              }}
              className="hidden sm:inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium shrink-0"
              title="提交时将自动归入该分类"
            >
              <Sparkles className="h-2.5 w-2.5" />
              <span>{inferredQuickCategory}</span>
            </span>
          );
        })()}

        <select
          value={defaultPriority}
          onChange={(e) => setDefaultPriority(e.target.value as TodoPriority)}
          style={{
            backgroundColor: "var(--mac-glass-pill)",
            color: "var(--mac-label)",
          }}
          className="rounded-full px-2.5 py-1 text-[11.5px] font-medium shadow-[0_0_0_0.5px_var(--mac-separator-strong)] focus:outline-none cursor-pointer"
        >
          <option value="P0">P0</option>
          <option value="P1">P1</option>
          <option value="P2">P2</option>
        </select>

        {(availableProjects.length > 0 || availableTags.length > 0) && (
          <select
            value={selectedContext}
            onChange={(e) => setSelectedContext(e.target.value)}
            style={{
              backgroundColor: "var(--mac-glass-pill)",
              color: "var(--mac-secondary)",
            }}
            className="max-w-[126px] rounded-full px-2.5 py-1 text-[11.5px] font-medium shadow-[0_0_0_0.5px_var(--mac-separator-strong)] focus:outline-none cursor-pointer"
          >
            <option value="">自动归类</option>
            {availableTags.length > 0 && (
              <optgroup label="分类标签">
                {availableTags.map((t) => (
                  <option key={`tag:${t}`} value={`tag:${t}`}>
                    {t}
                  </option>
                ))}
              </optgroup>
            )}
            {availableProjects.length > 0 && (
              <optgroup label="项目">
                {availableProjects.map((r) => (
                  <option key={`repo:${r}`} value={`repo:${r}`}>
                    @{r}
                  </option>
                ))}
              </optgroup>
            )}
          </select>
        )}

        <button
          type="submit"
          disabled={!quickTitle.trim()}
          className="mac-btn-primary !py-1 !px-3 !text-[12px] disabled:opacity-35"
        >
          <Plus className="h-3.5 w-3.5 stroke-[2.5]" />
          <span>添加</span>
        </button>
      </div>

      {quickAddAtTop && (noteExpanded || quickNote) && (
        <div
          className="mt-1.5 border-t pt-1.5"
          style={{ borderColor: "var(--mac-separator)" }}
        >
          <input
            type="text"
            value={quickNote}
            onChange={(e) => setQuickNote(e.target.value)}
            placeholder="可选备注（如涉及的分支、验收标准或链接）…"
            className="w-full bg-transparent px-2.5 py-0.5 text-[12px] text-[var(--mac-secondary)] placeholder:text-[var(--mac-tertiary)] focus:outline-none"
          />
        </div>
      )}
    </form>
  );

  return (
    <div className="flex flex-col h-full min-h-0">
      {/* Compact Popover Filters */}
      {showFilters && controlledStatus === undefined && (
        <div className="mb-2.5 flex flex-wrap items-center justify-between gap-1.5 shrink-0">
          <div className="mac-segmented">
            {(
              [
                { id: "all", label: "全部" },
                { id: "incomplete", label: "未完成" },
                { id: "doing", label: "进行中" },
                { id: "done", label: "已完成" },
              ] as const
            ).map((f) => (
              <button
                key={f.id}
                type="button"
                data-active={localStatus === f.id}
                onClick={() => setLocalStatus(f.id)}
                className="mac-segment-btn !px-2 !py-[2px] !text-[10.5px]"
              >
                {f.label}
              </button>
            ))}
          </div>

          <div className="mac-segmented">
            {(["all", "P0", "P1", "P2"] as const).map((p) => (
              <button
                key={p}
                type="button"
                data-active={localPriority === p}
                onClick={() => setLocalPriority(p)}
                className="mac-segment-btn !px-2 !py-[2px] !text-[10.5px]"
              >
                {p === "all" ? "全部" : p}
              </button>
            ))}
          </div>
        </div>
      )}

      {quickAddAtTop && quickAddForm}

      {/* Clean Native Apple Reminders Sectioned List (Priority / Category / Project) */}
      <div
        className={`flex-1 min-h-0 overflow-y-auto sc-scroll ${
          compact ? "space-y-2" : "space-y-6 pr-1"
        }`}
      >
        {filteredItems.length === 0 ? (
          items.length === 0 && emptyStateSlot ? (
            emptyStateSlot
          ) : (
            <div className="flex flex-col items-center justify-center py-16 text-center">
              <p
                className="text-[13.5px] font-medium"
                style={{ color: "var(--mac-secondary)" }}
              >
                {items.length > 0 && hasActiveFilters
                  ? "当前筛选条件下暂无待办"
                  : "今日暂无待办事项"}
              </p>
              {items.length > 0 && hasActiveFilters && onResetFilters && (
                <button
                  type="button"
                  onClick={onResetFilters}
                  className="mac-btn mt-3"
                >
                  <RotateCcw className="h-3 w-3" />
                  <span>重置筛选</span>
                </button>
              )}
            </div>
          )
        ) : compact ? (
          <div className="divide-y divide-[var(--mac-separator)]">
            {filteredItems.map((item) => renderRow(item))}
          </div>
        ) : groupBy === "category" ? (
          groupedByCategory.map(([category, list]) => {
            const doneCount = list.filter((i) => i.status === "done").length;
            const catTone = getCategoryTone(category);
            return (
              <section key={category}>
                <div
                  className="mb-1 flex items-center justify-between border-b pb-2"
                  style={{ borderColor: "var(--mac-separator)" }}
                >
                  <div className="flex items-center gap-2">
                    <span
                      className="h-[7px] w-[7px] rounded-full shrink-0"
                      style={{ backgroundColor: catTone.dot }}
                    />
                    <span
                      className="text-[12.5px] font-semibold tracking-[-0.01em]"
                      style={{ color: "var(--mac-label)" }}
                    >
                      {category}
                    </span>
                  </div>
                  <span
                    className="text-[11.5px] font-mono-code tabular-nums"
                    style={{ color: "var(--mac-tertiary)" }}
                  >
                    {doneCount}/{list.length}
                  </span>
                </div>
                <div className="divide-y divide-[var(--mac-separator)]">
                  {list.map((item) =>
                    renderRow(item, {
                      showPriorityBadge: true,
                      hideCategoryPill: true,
                    }),
                  )}
                </div>
              </section>
            );
          })
        ) : groupBy === "project" ? (
          groupedByProject.map(([project, list]) => {
            const doneCount = list.filter((i) => i.status === "done").length;
            const isFallback = project === "通用 / 未归属项目";
            const projTone = getProjectTone(project);
            return (
              <section key={project}>
                <div
                  className="mb-1 flex items-center justify-between border-b pb-2"
                  style={{ borderColor: "var(--mac-separator)" }}
                >
                  <div className="flex items-center gap-2">
                    <span
                      className="h-[7px] w-[7px] rounded-full shrink-0"
                      style={{
                        backgroundColor: isFallback
                          ? "var(--mac-tertiary)"
                          : projTone.dot,
                      }}
                    />
                    <span
                      className={`text-[12.5px] font-semibold tracking-[-0.01em] ${
                        isFallback ? "" : "font-mono-code"
                      }`}
                      style={{ color: "var(--mac-label)" }}
                    >
                      {isFallback ? project : `@${project}`}
                    </span>
                  </div>
                  <span
                    className="text-[11.5px] font-mono-code tabular-nums"
                    style={{ color: "var(--mac-tertiary)" }}
                  >
                    {doneCount}/{list.length}
                  </span>
                </div>
                <div className="divide-y divide-[var(--mac-separator)]">
                  {list.map((item) =>
                    renderRow(item, { showPriorityBadge: true }),
                  )}
                </div>
              </section>
            );
          })
        ) : (
          PRIORITIES.map((prio) => {
            const list = groupedByPriority[prio];
            if (list.length === 0) return null;
            const meta = PRIORITY_META[prio];
            const prioTone = getPriorityTone(prio);
            const doneCount = list.filter((i) => i.status === "done").length;
            return (
              <section key={prio}>
                <div
                  className="mb-1 flex items-center justify-between border-b pb-2"
                  style={{ borderColor: "var(--mac-separator)" }}
                >
                  <div className="flex items-center gap-2">
                    <span
                      className="h-[7px] w-[7px] rounded-full shrink-0"
                      style={{ backgroundColor: prioTone.dot }}
                    />
                    <span
                      className="text-[12.5px] font-semibold tracking-[-0.01em]"
                      style={{ color: "var(--mac-label)" }}
                    >
                      {meta.badge} · {meta.heading.split(" · ")[0]}
                    </span>
                  </div>
                  <span
                    className="text-[11.5px] font-mono-code tabular-nums"
                    style={{ color: "var(--mac-tertiary)" }}
                  >
                    {doneCount}/{list.length}
                  </span>
                </div>
                <div className="divide-y divide-[var(--mac-separator)]">
                  {list.map((item) => renderRow(item))}
                </div>
              </section>
            );
          })
        )}
      </div>

      {!quickAddAtTop && quickAddForm}
    </div>
  );
}
