import type {
  ActiveAgentSession,
  AgentConnectionStatus,
  AgentKind,
  ExternalTarget,
  HealthLevel,
  MatchedOriginSession,
  RepoWorktreeStatus,
  SourceTool,
  TodoItem,
} from "../types";
import {
  fileManagerShortLabel,
  isWindows,
  revealInFileManagerLabel,
} from "./platform";

export const SEVEN_DAYS_SEC = 7 * 86400;

export interface SmartOpenAction {
  target: ExternalTarget;
  /** Compact label used on WorktreeCard hover pill. */
  cardLabel: string;
  /** Full descriptive label used on ProgressDrawer primary action button & tooltips. */
  drawerLabel: string;
}

function describeTarget(target: ExternalTarget): SmartOpenAction {
  switch (target) {
    case "antigravity":
      return {
        target: "antigravity",
        cardLabel: "Antigravity",
        drawerLabel: "打开 Antigravity",
      };
    case "codex":
      return {
        target: "codex",
        cardLabel: "打开 Codex",
        drawerLabel: "打开 Codex",
      };
    case "claude_code":
      return {
        target: "claude_code",
        cardLabel: "打开终端",
        drawerLabel: "打开终端 (Claude)",
      };
    case "cursor":
      return {
        target: "cursor",
        cardLabel: "打开 Cursor",
        drawerLabel: "打开 Cursor",
      };
    case "dsh":
      return {
        target: "dsh",
        cardLabel: "打开 DSH",
        drawerLabel: "打开 DSH",
      };
    case "opencode":
      return {
        target: "opencode",
        cardLabel: "打开 OpenCode",
        drawerLabel: "打开 OpenCode",
      };
    case "vscode":
      return {
        target: "vscode",
        cardLabel: "VS Code",
        drawerLabel: "打开 VS Code",
      };
    case "finder":
      return {
        target: "finder",
        cardLabel: fileManagerShortLabel,
        drawerLabel: revealInFileManagerLabel,
      };
    case "terminal":
    case "open_file":
    default:
      return {
        target: "terminal",
        cardLabel: "打开终端",
        drawerLabel: "打开终端",
      };
  }
}

/**
 * Resolve the smart primary "Open" target based on worktree origin (`source_tool`),
 * user preference (`preferred_open_target`), and installed local tools.
 */
export function resolveSmartOpenAction(
  sourceTool: SourceTool,
  preferredOpenTarget?: ExternalTarget | null,
  agentConnectors: AgentConnectionStatus[] = [],
): SmartOpenAction {
  if (sourceTool === "codex") {
    return describeTarget("codex");
  }
  if (sourceTool === "claude_code") {
    return describeTarget("claude_code");
  }
  if (sourceTool === "cursor") {
    return describeTarget("cursor");
  }
  if (sourceTool === "dsh") {
    return describeTarget("dsh");
  }
  if (sourceTool === "opencode") {
    return describeTarget("opencode");
  }

  // `main_worktree`, `git_cli`, `vibe_kanban`, `grok_build`:
  // 1. Respect explicit user preference when set.
  if (preferredOpenTarget && preferredOpenTarget !== "open_file") {
    return describeTarget(preferredOpenTarget);
  }

  // 2. Otherwise prefer locally installed Antigravity -> Terminal -> Cursor.
  const hasAntigravity = agentConnectors.some(
    (c) => c.agent === "antigravity" && c.installed,
  );
  if (hasAntigravity) {
    return describeTarget("antigravity");
  }

  return describeTarget("terminal");
}

function normalizePath(p: string): string {
  const normalized = p.trim().replace(/\\/g, "/").replace(/\/+$/, "");
  return isWindows ? normalized.toLowerCase() : normalized;
}

/**
 * Filter and sort active/recent AI sessions associated with a given worktree.
 */
export function matchWorktreeSessions(
  worktree: RepoWorktreeStatus,
  sessions: ActiveAgentSession[],
): ActiveAgentSession[] {
  if (!sessions || sessions.length === 0) return [];
  const wtPath = normalizePath(worktree.worktree_path);
  const repoLower = worktree.repo_name.toLowerCase();

  const matched = sessions.filter((s) => {
    const cwd = normalizePath(s.cwd);
    if (
      cwd &&
      wtPath &&
      (cwd === wtPath ||
        cwd.startsWith(`${wtPath}/`) ||
        wtPath.startsWith(`${cwd}/`))
    ) {
      return true;
    }
    if (s.repo_name && s.repo_name.toLowerCase() === repoLower) {
      if (!s.branch || s.branch === worktree.branch) {
        return true;
      }
    }
    return false;
  });

  return matched.sort((a, b) => {
    if (a.is_running !== b.is_running) return a.is_running ? -1 : 1;
    return b.last_active_at - a.last_active_at;
  });
}

export function formatRelativeAge(tsSec: number): string {
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - tsSec);
  if (diff < 60) return "刚刚";
  if (diff < 3600) return `${Math.floor(diff / 60)} 分钟前`;
  if (diff < 86400) return `${Math.floor(diff / 3600)} 小时前`;
  return `${Math.floor(diff / 86400)} 天前`;
}

export function formatRunningElapsed(startedAtSec: number): string {
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - startedAtSec);
  if (diff < 60) return "<1m";
  if (diff < 3600) return `${Math.floor(diff / 60)}m`;
  const h = Math.floor(diff / 3600);
  const m = Math.floor((diff % 3600) / 60);
  return m > 0 ? `${h}h ${m}m` : `${h}h`;
}

export function formatShortClock(tsSec: number): string {
  if (!tsSec) return "--:--";
  const d = new Date(tsSec * 1000);
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  const ss = String(d.getSeconds()).padStart(2, "0");
  return `${hh}:${mm}:${ss}`;
}

export function getSafeSuggestedGitCommand(wt: RepoWorktreeStatus): {
  label: string;
  command: string;
} {
  if (wt.is_orphan && wt.orphan_reason === "missing_worktree_dir") {
    return {
      label: "复制清理孤儿工作树命令",
      command: `git -C "${wt.main_repo_path}" worktree prune -v`,
    };
  }
  if (wt.is_orphan && wt.orphan_reason === "stale_agent_worktree") {
    return {
      label: "复制移除陈旧工作树命令",
      command: `git -C "${wt.main_repo_path}" worktree remove "${wt.worktree_path}"`,
    };
  }
  if (
    !wt.is_detached &&
    wt.branch !== "(unborn)" &&
    (wt.ahead > 0 || !wt.has_upstream)
  ) {
    return {
      label: "复制推送分支命令",
      command: `git -C "${wt.worktree_path}" push -u origin "${wt.branch}"`,
    };
  }
  return {
    label: "复制 git status -sb 命令",
    command: `git -C "${wt.worktree_path}" status -sb`,
  };
}

const HEALTH_RANK: Record<HealthLevel, number> = {
  red: 0,
  yellow: 1,
  green: 2,
};

/**
 * Split visible worktrees into two layers:
 * 1. `recentWorktrees` (shown directly): active within the last 7 days (`now - last_activity_at < 7 * 86400`)
 *    OR healthy clean `main_worktree`s — sorted by `last_activity_at` descending FIRST so active main repos
 *    (e.g. `website` 3 hours ago) always appear at the very top first glance.
 * 2. `staleWorktrees` (collapsed by default): inactive `>= 7 days` hidden/temp worktrees, stale dirty copies,
 *    or orphan remnants (`(orphan)`).
 */
export function partitionWorktreesByRecency(
  worktrees: RepoWorktreeStatus[],
  doingTodoIds: Set<string> = new Set(),
  nowSec: number = Math.floor(Date.now() / 1000),
): {
  recentWorktrees: RepoWorktreeStatus[];
  staleWorktrees: RepoWorktreeStatus[];
} {
  const recentWorktrees: RepoWorktreeStatus[] = [];
  const staleWorktrees: RepoWorktreeStatus[] = [];

  for (const wt of worktrees) {
    const isWithin7Days =
      wt.last_activity_at > 0 && nowSec - wt.last_activity_at < SEVEN_DAYS_SEC;
    const isHealthyMainRepo =
      wt.source_tool === "main_worktree" &&
      wt.health_level === "green" &&
      !wt.is_orphan &&
      !wt.probe_error;

    if (isWithin7Days || isHealthyMainRepo) {
      recentWorktrees.push(wt);
    } else {
      staleWorktrees.push(wt);
    }
  }

  recentWorktrees.sort((a, b) => {
    if (b.last_activity_at !== a.last_activity_at) {
      return b.last_activity_at - a.last_activity_at;
    }
    const aDoing = a.linked_todo_ids.some((id) => doingTodoIds.has(id)) ? 1 : 0;
    const bDoing = b.linked_todo_ids.some((id) => doingTodoIds.has(id)) ? 1 : 0;
    if (bDoing !== aDoing) return bDoing - aDoing;

    const rankDiff = HEALTH_RANK[a.health_level] - HEALTH_RANK[b.health_level];
    if (rankDiff !== 0) return rankDiff;

    const repoCmp = a.repo_name.localeCompare(b.repo_name);
    if (repoCmp !== 0) return repoCmp;
    return a.worktree_path.localeCompare(b.worktree_path);
  });

  staleWorktrees.sort((a, b) => {
    if (b.last_activity_at !== a.last_activity_at) {
      return b.last_activity_at - a.last_activity_at;
    }
    const rankDiff = HEALTH_RANK[a.health_level] - HEALTH_RANK[b.health_level];
    if (rankDiff !== 0) return rankDiff;
    const repoCmp = a.repo_name.localeCompare(b.repo_name);
    if (repoCmp !== 0) return repoCmp;
    return a.worktree_path.localeCompare(b.worktree_path);
  });

  return { recentWorktrees, staleWorktrees };
}

function formatAgentActionLabel(
  agent: AgentKind,
  hasSessionId: boolean,
): string {
  switch (agent) {
    case "codex":
      return hasSessionId ? "回 Codex" : "去 Codex";
    case "claude_code":
      return hasSessionId ? "回 Claude" : "去 Claude";
    case "antigravity":
      return hasSessionId ? "回原会话" : "去 Antigravity";
    case "cursor":
      return "去 Cursor";
    case "dsh":
      return hasSessionId ? "回 DSH" : "去 DSH";
    case "opencode":
      return hasSessionId ? "回 OpenCode" : "去 OpenCode";
  }
}

function parseAgentFromTags(tags: string[]): AgentKind | null {
  for (const raw of tags) {
    const clean = raw.trim().toLowerCase().replace(/^auto\//, "");
    if (clean === "claude" || clean === "claude_code" || clean === "claude-code") {
      return "claude_code";
    }
    if (clean === "codex" || clean === "codex_cli" || clean === "codex-cli") {
      return "codex";
    }
    if (clean === "antigravity" || clean === "agy") {
      return "antigravity";
    }
    if (clean === "cursor") {
      return "cursor";
    }
    if (clean === "dsh" || clean === "deepseek" || clean === "deepseek-harness") {
      return "dsh";
    }
    if (clean === "opencode" || clean === "open_code" || clean === "open-code") {
      return "opencode";
    }
  }
  return null;
}

/**
 * Determine the primary Split-Button label for an incomplete Todo item ("哪儿来的回哪儿去").
 */
export function resolveTodoHandoffLabel(
  item: TodoItem,
  worktrees: RepoWorktreeStatus[] = [],
  activeSessions: ActiveAgentSession[] = [],
  matchedSession?: MatchedOriginSession | null,
): string {
  if (matchedSession) {
    return formatAgentActionLabel(matchedSession.agent, true);
  }

  if (item.origin_agent) {
    return formatAgentActionLabel(
      item.origin_agent,
      Boolean(item.origin_session_id && item.origin_session_id.trim()),
    );
  }

  const tagAgent = parseAgentFromTags(item.tags);
  if (tagAgent) {
    return formatAgentActionLabel(tagAgent, false);
  }

  if (item.repo_binding?.repo) {
    const repoLower = item.repo_binding.repo.toLowerCase();
    const branch = item.repo_binding.branch;

    const matchedSession = activeSessions.find(
      (s) =>
        s.repo_name?.toLowerCase() === repoLower &&
        (!branch || !s.branch || s.branch === branch),
    );
    if (matchedSession) {
      return formatAgentActionLabel(matchedSession.agent, false);
    }

    const matchedWt = worktrees.find(
      (w) =>
        !w.is_orphan &&
        w.repo_name.toLowerCase() === repoLower &&
        (branch ? w.branch === branch : true) &&
        (w.source_tool === "claude_code" ||
          w.source_tool === "codex" ||
          w.source_tool === "cursor" ||
          w.source_tool === "dsh" ||
          w.source_tool === "opencode"),
    );
    if (matchedWt) {
      if (matchedWt.source_tool === "codex") return "去 Codex";
      if (matchedWt.source_tool === "claude_code") return "去 Claude";
      if (matchedWt.source_tool === "cursor") return "去 Cursor";
      if (matchedWt.source_tool === "dsh") return "去 DSH";
      if (matchedWt.source_tool === "opencode") return "去 OpenCode";
    }
  }

  return "去处理";
}
