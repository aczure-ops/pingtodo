import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  type ActiveAgentSession,
  type AgentActivityUpdatedEvent,
  type AgentConnectionStatus,
  type AgentKind,
  type AppConfig,
  type AutoTodoSuggestion,
  type CarryoverDecision,
  type ChangedFileEntry,
  type DashboardSnapshot,
  type EnvSelfCheckReport,
  type ExternalTarget,
  type HandoffMode,
  type HandoffResult,
  type HealthLevel,
  type HealthSummary,
  type LanStatus,
  type LocalPathDiscovery,
  type OpsAlertItem,
  type OpsAlertUpdatedEvent,
  type RecentCommitEntry,
  type RepoBinding,
  type RepoWorktreeStatus,
  type RuntimeMode,
  type ShipLogReport,
  SIDECAR_EVENTS,
  type TodoCounts,
  type TodoDocument,
  type TodoItem,
  type TodoPriority,
  type TodoStatus,
  type TodoUpdatedEvent,
  type TodoVerifySuggestEvent,
  type TrayPillState,
  type TrayState,
  type WaitingReviewItem,
  type WaitingReviewsUpdatedEvent,
  type WorktreeDiffEvent,
  type WorktreeProgressDetail,
} from "../types";
import {
  getSafeSuggestedGitCommand,
  matchWorktreeSessions,
} from "../utils/smartOpen";
import { defaultGlobalShortcut, pasteShortcutLabel } from "../utils/platform";

// ---------------------------------------------------------------------------
// Runtime Detection
// ---------------------------------------------------------------------------

function detectRuntimeMode(): RuntimeMode {
  if (typeof window === "undefined") return "demo";
  if ("__TAURI_INTERNALS__" in window) return "tauri";
  const params = new URLSearchParams(window.location.search);
  if (params.has("token") || window.location.pathname.startsWith("/lan")) {
    return "lan";
  }
  return "demo";
}

async function tauriInvoke<T>(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<T> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<T>(cmd, args);
}

// ---------------------------------------------------------------------------
// Helpers: Logical Date, Sorting, Summary, Quick-Add Parser
// ---------------------------------------------------------------------------

export function computeLogicalDate(rolloverHour: number): string {
  const now = new Date();
  const shifted = new Date(now.getTime() - rolloverHour * 3600 * 1000);
  const y = shifted.getFullYear();
  const m = String(shifted.getMonth() + 1).padStart(2, "0");
  const d = String(shifted.getDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

export function shiftLogicalDate(dateStr: string, deltaDays: number): string {
  const parts = dateStr.split("-").map(Number);
  if (parts.length !== 3 || parts.some((n) => Number.isNaN(n))) {
    return dateStr;
  }
  const dt = new Date(parts[0], parts[1] - 1, parts[2] + deltaDays);
  const y = dt.getFullYear();
  const m = String(dt.getMonth() + 1).padStart(2, "0");
  const d = String(dt.getDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

const HEALTH_RANK: Record<HealthLevel, number> = {
  red: 0,
  yellow: 1,
  green: 2,
};

export function sortWorktreesDeterministically(
  worktrees: RepoWorktreeStatus[],
  doingTodoIds: Set<string>,
): RepoWorktreeStatus[] {
  return [...worktrees].sort((a, b) => {
    const rankDiff = HEALTH_RANK[a.health_level] - HEALTH_RANK[b.health_level];
    if (rankDiff !== 0) return rankDiff;

    const aDoing = a.linked_todo_ids.some((id) => doingTodoIds.has(id)) ? 1 : 0;
    const bDoing = b.linked_todo_ids.some((id) => doingTodoIds.has(id)) ? 1 : 0;
    if (bDoing !== aDoing) return bDoing - aDoing;

    if (b.last_activity_at !== a.last_activity_at) {
      return b.last_activity_at - a.last_activity_at;
    }

    const repoCmp = a.repo_name.localeCompare(b.repo_name);
    if (repoCmp !== 0) return repoCmp;

    return a.worktree_path.localeCompare(b.worktree_path);
  });
}

function recomputeTodoCounts(items: TodoItem[]): TodoCounts {
  let p0_done = 0;
  let p0_total = 0;
  let doing = 0;
  let pending = 0;
  let done = 0;
  let dropped = 0;
  let triage_required = 0;

  for (const item of items) {
    if (item.priority === "P0") {
      p0_total += 1;
      if (item.status === "done") p0_done += 1;
    }
    if (item.status === "doing") doing += 1;
    else if (item.status === "pending") pending += 1;
    else if (item.status === "done") done += 1;
    else if (item.status === "dropped") dropped += 1;

    if (item.triage_required) triage_required += 1;
  }

  return { p0_done, p0_total, doing, pending, done, dropped, triage_required };
}

function computeTrayPill(
  summary: HealthSummary,
  counts: TodoCounts,
  alerts: OpsAlertItem[],
): TrayPillState {
  const activeCriticalAlerts = alerts.filter(
    (a) => !a.acknowledged && a.severity === "critical",
  ).length;
  const activeWarningAlerts = alerts.filter(
    (a) => !a.acknowledged && a.severity === "warning",
  ).length;

  const p0Suffix =
    counts.p0_total > 0 ? ` | P0 ${counts.p0_done}/${counts.p0_total}` : "";
  const cap = (n: number) => (n > 99 ? "99+" : String(n));

  let state: TrayState = "healthy";
  let label = `就绪${p0Suffix}`;

  if (summary.red > 0 || activeCriticalAlerts > 0) {
    state = "critical";
    const redPart = `${cap(summary.red + activeCriticalAlerts)}红`;
    const yellowPart = summary.yellow > 0 ? `·${cap(summary.yellow)}脏` : "";
    label = `${redPart}${yellowPart}${p0Suffix}`;
  } else if (
    summary.yellow > 0 ||
    activeWarningAlerts > 0 ||
    counts.triage_required > 0
  ) {
    state = "warning";
    const warnCount =
      summary.yellow + activeWarningAlerts + counts.triage_required;
    label = `${cap(warnCount)}待处理${p0Suffix}`;
  } else if (counts.doing > 0) {
    state = "doing";
    label = `进行中 ${cap(counts.doing)}${p0Suffix}`;
  }

  return {
    state,
    label,
    tooltip: `PingTodo — 红:${summary.red} 黄:${summary.yellow} 绿:${summary.green} | P0 ${counts.p0_done}/${counts.p0_total}`,
  };
}

export interface ParsedQuickAdd {
  title: string;
  cleanText: string;
  priority: TodoPriority;
  tags: string[];
  repoBinding: RepoBinding | null;
}

export function parseQuickAddInput(
  raw: string,
  defaultPriority: TodoPriority = "P1",
): ParsedQuickAdd {
  let priority: TodoPriority = defaultPriority;
  const priorityMatch = raw.match(/(?:^|\s)!?(P0|P1|P2)(?=\s|$)/i);
  if (priorityMatch) {
    const p = priorityMatch[1].toUpperCase();
    if (p === "P0" || p === "P1" || p === "P2") {
      priority = p;
    }
  }

  const withoutPriority = raw
    .replace(/(?:^|\s)!?(P0|P1|P2)(?=\s|$)/gi, " ")
    .replace(/\s+/g, " ")
    .trim();

  const tags: string[] = [];
  let restForClean = withoutPriority;
  while (restForClean.startsWith("[")) {
    const closeIdx = restForClean.indexOf("]");
    if (closeIdx <= 1) break;
    const after = restForClean.slice(closeIdx + 1);
    if (after.startsWith("(")) break;
    const inner = restForClean.slice(1, closeIdx).trim();
    if (!inner || inner.includes("[") || inner.length > 32) break;
    if (!tags.includes(inner)) tags.push(inner);
    restForClean = after.trimStart();
  }

  const tagRegex = /(?:^|\s)#([A-Za-z0-9_\-\u4e00-\u9fa5]{1,32})/g;
  let tagMatch: RegExpExecArray | null = tagRegex.exec(restForClean);
  while (tagMatch) {
    if (!tags.includes(tagMatch[1])) tags.push(tagMatch[1]);
    tagMatch = tagRegex.exec(restForClean);
  }

  let repoBinding: RepoBinding | null = null;
  const repoMatch = restForClean.match(
    /(?:^|\s)@([A-Za-z0-9._-]+)(?:\/([A-Za-z0-9._/-]+))?/,
  );
  if (repoMatch) {
    repoBinding = {
      repo: repoMatch[1],
      branch: repoMatch[2] ?? null,
    };
  }

  const cleanText = restForClean
    .replace(/(?:^|\s)#[A-Za-z0-9_\-\u4e00-\u9fa5]{1,32}/g, "")
    .replace(/(?:^|\s)@[A-Za-z0-9._-]+(?:\/[A-Za-z0-9._/-]+)?/g, "")
    .replace(/\s+/g, " ")
    .trim();

  return {
    title: withoutPriority || raw.trim(),
    cleanText: cleanText || withoutPriority || raw.trim(),
    priority,
    tags,
    repoBinding,
  };
}

// ---------------------------------------------------------------------------
// Realistic Built-in Demo Mock State (Offline / Browser Preview)
// ---------------------------------------------------------------------------

function createDemoConfig(): AppConfig {
  return {
    schema_version: 1,
    scan_roots: ["~/code", "~/projects"],
    notes_dir: "~/Documents/PingTodoNotes",
    day_rollover_hour: 4,
    max_scan_depth: 5,
    stale_dirty_hours: 24,
    stale_orphan_hours: 72,
    global_shortcut: defaultGlobalShortcut,
    tray_icon_only: false,
    ignored_worktrees: [],
    git_author_emails: ["founder@opc.dev"],
    acknowledged_ops_alerts: [],
    dismissed_review_ids: [],
    preferred_open_target: null,
    watcher: {
      enable_workspace_tier2: true,
      max_watched_dirs: 4096,
      max_dirs_per_repo: 512,
    },
    ops_daily: { enabled: true },
    webhook: {
      enabled: false,
      endpoint_url: "",
      device_id: "d4e5f6a7-8901-4b2c-9d3e-1f2a3b4c5d6e",
      auth_token: null,
      min_push_interval_sec: 15,
      allow_blind_critical_ping: false,
    },
    auto_todo: {
      mode: "auto",
      merge_window_minutes: 45,
    },
  };
}

function createDemoAgentConnectors(): AgentConnectionStatus[] {
  return [
    {
      agent: "claude_code",
      installed: true,
      cli_path: "/Users/opc/.local/bin/claude",
      mcp_connected: true,
      hooks_connected: true,
      status_detail: "MCP 与 Hooks 已就绪",
    },
    {
      agent: "codex",
      installed: true,
      cli_path: "/opt/homebrew/bin/codex",
      mcp_connected: false,
      hooks_connected: false,
      status_detail: "已检测到，待授权接入",
    },
    {
      agent: "cursor",
      installed: true,
      cli_path: "/usr/local/bin/cursor",
      mcp_connected: false,
      hooks_connected: false,
      status_detail: "已检测到，待授权接入",
    },
    {
      agent: "antigravity",
      installed: true,
      cli_path: null,
      mcp_connected: false,
      hooks_connected: false,
      status_detail: "已检测到，待授权接入",
    },
    {
      agent: "dsh",
      installed: true,
      cli_path: null,
      mcp_connected: false,
      hooks_connected: false,
      status_detail: "已检测到，待授权接入",
    },
    {
      agent: "opencode",
      installed: true,
      cli_path: "~/.opencode/bin/opencode",
      mcp_connected: false,
      hooks_connected: false,
      status_detail: "已检测到，待授权接入",
    },
  ];
}

function createDemoSnapshot(logicalDate: string): DashboardSnapshot {
  const nowSec = Math.floor(Date.now() / 1000);
  const worktrees: RepoWorktreeStatus[] = [
    {
      repo_id: "9f86d081884c7d65",
      repo_name: "payment-gateway",
      main_repo_path: "/Users/opc/code/payment-gateway",
      worktree_path:
        "/Users/opc/code/payment-gateway/.claude/worktrees/fix-stripe-webhook",
      source_tool: "claude_code",
      branch: "fix-stripe-webhook",
      is_detached: false,
      dirty_count: 4,
      untracked_count: 1,
      conflict_count: 0,
      ahead: 1,
      behind: 0,
      has_upstream: true,
      is_orphan: false,
      orphan_reason: null,
      head_sha: "a1b2c3d",
      head_subject: "wip: verify stripe signature timestamp tolerance <= 300s",
      last_activity_at: nowSec - 27 * 3600,
      health_level: "red",
      linked_todo_ids: ["t-8f3a"],
      probe_error: null,
    },
    {
      repo_id: "3e23e8160039594a",
      repo_name: "billing-api",
      main_repo_path: "/Users/opc/code/billing-api",
      worktree_path:
        "/Users/opc/code/billing-api/.vibe-kanban-workspaces/orphan-tax-v2",
      source_tool: "vibe_kanban",
      branch: "feat/eu-vat-rules",
      is_detached: false,
      dirty_count: 0,
      untracked_count: 0,
      conflict_count: 0,
      ahead: 0,
      behind: 0,
      has_upstream: false,
      is_orphan: true,
      orphan_reason: "missing_worktree_dir",
      head_sha: "77c901e",
      head_subject: "chore: draft VAT rate table",
      last_activity_at: nowSec - 48 * 86400,
      health_level: "red",
      linked_todo_ids: [],
      probe_error: null,
    },
    {
      repo_id: "2e7d2c03a9507ae2",
      repo_name: "pingtodo-web",
      main_repo_path: "/Users/opc/code/pingtodo-web",
      worktree_path:
        "/Users/opc/code/pingtodo-web/.codex/worktrees/legacy-seo-exp",
      source_tool: "codex",
      branch: "exp/old-seo-abtest",
      is_detached: false,
      dirty_count: 3,
      untracked_count: 2,
      conflict_count: 0,
      ahead: 0,
      behind: 0,
      has_upstream: false,
      is_orphan: false,
      orphan_reason: null,
      head_sha: "3b19c04",
      head_subject: "wip: legacy hero headline experiment",
      last_activity_at: nowSec - 28 * 86400,
      health_level: "red",
      linked_todo_ids: [],
      probe_error: null,
    },
    {
      repo_id: "2e7d2c03a9507ae2",
      repo_name: "pingtodo-web",
      main_repo_path: "/Users/opc/code/pingtodo-web",
      worktree_path:
        "/Users/opc/code/pingtodo-web/.codex/worktrees/landing-pricing",
      source_tool: "codex",
      branch: "feat/landing-pricing",
      is_detached: false,
      dirty_count: 0,
      untracked_count: 0,
      conflict_count: 0,
      ahead: 3,
      behind: 0,
      has_upstream: true,
      is_orphan: false,
      orphan_reason: null,
      head_sha: "9d4e21a",
      head_subject: "feat: add MIT open-source comparison table",
      last_activity_at: nowSec - 25 * 60,
      health_level: "yellow",
      linked_todo_ids: ["t-5b11"],
      probe_error: null,
    },
    {
      repo_id: "18ac3e7343f01689",
      repo_name: "edge-relay",
      main_repo_path: "/Users/opc/code/edge-relay",
      worktree_path:
        "/Users/opc/code/edge-relay/.grok-build/worktrees/e2ee-worker",
      source_tool: "grok_build",
      branch: "feat/e2ee-worker",
      is_detached: false,
      dirty_count: 2,
      untracked_count: 0,
      conflict_count: 0,
      ahead: 0,
      behind: 1,
      has_upstream: true,
      is_orphan: false,
      orphan_reason: null,
      head_sha: "4f118c2",
      head_subject: "refactor: validate AAD envelope header",
      last_activity_at: nowSec - 12 * 60,
      health_level: "yellow",
      linked_todo_ids: [],
      probe_error: null,
    },
    {
      repo_id: "3e23e8160039594a",
      repo_name: "billing-api",
      main_repo_path: "/Users/opc/code/billing-api",
      worktree_path: "/Users/opc/code/billing-api/.cursor/worktrees/csv-stream",
      source_tool: "cursor",
      branch: "feat/csv-export",
      is_detached: false,
      dirty_count: 0,
      untracked_count: 0,
      conflict_count: 0,
      ahead: 0,
      behind: 0,
      has_upstream: true,
      is_orphan: false,
      orphan_reason: null,
      head_sha: "c0ffee1",
      head_subject: "feat: stream multi-tenant billing CSV export",
      last_activity_at: nowSec - 90 * 60,
      health_level: "green",
      linked_todo_ids: [],
      probe_error: null,
    },
    {
      repo_id: "9f86d081884c7d65",
      repo_name: "payment-gateway",
      main_repo_path: "/Users/opc/code/payment-gateway",
      worktree_path: "/Users/opc/code/payment-gateway",
      source_tool: "main_worktree",
      branch: "main",
      is_detached: false,
      dirty_count: 0,
      untracked_count: 0,
      conflict_count: 0,
      ahead: 0,
      behind: 0,
      has_upstream: true,
      is_orphan: false,
      orphan_reason: null,
      head_sha: "e41f89b",
      head_subject: "release: v2.4.1 webhook idempotency guard",
      last_activity_at: nowSec - 4 * 3600,
      health_level: "green",
      linked_todo_ids: [],
      probe_error: null,
    },
  ];

  const items: TodoItem[] = [
    {
      id: "t-8f3a",
      display_index: 1,
      priority: "P0",
      status: "doing",
      title:
        "修复 Stripe 回调签名重放校验 #security @payment-gateway/fix-stripe-webhook",
      clean_text: "修复 Stripe 回调签名重放校验",
      tags: ["security"],
      notes: [
        "校验 `Stripe-Signature` 时间戳容差 `<= 300s`，防止重放攻击。",
      ],
      repo_binding: {
        repo: "payment-gateway",
        branch: "fix-stripe-webhook",
      },
      commit_sha: null,
      carry_count: 1,
      triage_required: false,
      line_index: 6,
      block_end_line: 7,
      byte_start: 120,
      byte_end: 210,
      line_sha256: "demo-sha-1",
      origin_agent: "claude_code",
      origin_session_id: "demo-claude-stripe",
      origin_path:
        "/Users/opc/code/payment-gateway/.claude/worktrees/fix-stripe-webhook",
    },
    {
      id: "t-4c19",
      display_index: 2,
      priority: "P0",
      status: "done",
      title: "补齐多租户账单导出 CSV 流式接口 #billing @billing-api/feat/csv-export",
      clean_text: "补齐多租户账单导出 CSV 流式接口",
      tags: ["billing"],
      notes: [],
      repo_binding: { repo: "billing-api", branch: "feat/csv-export" },
      commit_sha: "c0ffee1",
      carry_count: 0,
      triage_required: false,
      line_index: 8,
      block_end_line: 8,
      byte_start: 211,
      byte_end: 300,
      line_sha256: "demo-sha-2",
    },
    {
      id: "t-90e2",
      display_index: 3,
      priority: "P0",
      status: "pending",
      title: "重构全站权限 RBAC 模型与租户隔离策略 #arch",
      clean_text: "重构全站权限 RBAC 模型与租户隔离策略",
      tags: ["arch"],
      notes: [],
      repo_binding: null,
      commit_sha: null,
      carry_count: 3,
      triage_required: true,
      line_index: 9,
      block_end_line: 9,
      byte_start: 301,
      byte_end: 370,
      line_sha256: "demo-sha-3",
    },
    {
      id: "t-5b11",
      display_index: 4,
      priority: "P1",
      status: "pending",
      title: "发布 PingTodo v0.1 开源落地页与对比矩阵 #launch @pingtodo-web/feat/landing-pricing",
      clean_text: "发布 PingTodo v0.1 开源落地页与对比矩阵",
      tags: ["launch"],
      notes: [],
      repo_binding: { repo: "pingtodo-web", branch: "feat/landing-pricing" },
      commit_sha: null,
      carry_count: 0,
      triage_required: false,
      line_index: 12,
      block_end_line: 12,
      byte_start: 390,
      byte_end: 470,
      line_sha256: "demo-sha-4",
      origin_agent: "codex",
      origin_session_id: "demo-codex-pricing",
      origin_path:
        "/Users/opc/code/pingtodo-web/.codex/worktrees/landing-pricing",
    },
    {
      id: "t-7e20",
      display_index: 5,
      priority: "P1",
      status: "pending",
      title: "核对 12 月 CDN 流量账单异常峰值 #ops",
      clean_text: "核对 12 月 CDN 流量账单异常峰值",
      tags: ["ops"],
      notes: [],
      repo_binding: null,
      commit_sha: null,
      carry_count: 2,
      triage_required: false,
      line_index: 13,
      block_end_line: 13,
      byte_start: 471,
      byte_end: 530,
      line_sha256: "demo-sha-5",
    },
    {
      id: "t-11ab",
      display_index: 6,
      priority: "P2",
      status: "pending",
      title: "录制 30 秒 Build in Public 演示动图发 X #marketing",
      clean_text: "录制 30 秒 Build in Public 演示动图发 X",
      tags: ["marketing"],
      notes: [],
      repo_binding: null,
      commit_sha: null,
      carry_count: 0,
      triage_required: false,
      line_index: 16,
      block_end_line: 16,
      byte_start: 550,
      byte_end: 620,
      line_sha256: "demo-sha-6",
    },
  ];

  const ops_alerts: OpsAlertItem[] = [
    {
      alert_id: "ops-9c12af01",
      severity: "critical",
      title: "Stripe Webhook 502 错误率突增至 4.2%（近 15 分钟）",
      body: "来源 ops-daily.md：新加坡节点超时重试积压，建议优先排查签名校验中间件。",
      matched_repo: "payment-gateway",
      acknowledged: false,
    },
  ];

  const waiting_reviews: WaitingReviewItem[] = [
    {
      id: "ag:demo00000001:v1",
      source: "antigravity_artifact",
      agent_label: "Antigravity",
      title: "支付回调幂等与签名容差方案预览",
      summary:
        "已输出 Stripe 回调签名 300s 容差与 24h 幂等去重设计预览，等你拍板后再决定是否转入今日待办。",
      target_path: "~/Documents/PingTodoNotes/transit_check_preview.md",
      repo_name: "payment-gateway",
      branch: "fix-stripe-webhook",
      finished_at: nowSec - 2 * 3600,
      session_id: "demo-conv-0001",
    },
  ];

  const active_sessions: ActiveAgentSession[] = [
    {
      session_id: "demo-claude-stripe",
      agent: "claude_code",
      agent_label: "Claude Code",
      repo_name: "payment-gateway",
      branch: "fix-stripe-webhook",
      cwd: "/Users/opc/code/payment-gateway/.claude/worktrees/fix-stripe-webhook",
      is_running: true,
      started_at: nowSec - 185,
      last_active_at: nowSec - 14,
      current_action: "编辑 webhook_verify.rs",
      steps: [
        {
          timestamp: nowSec - 185,
          kind: "prompt",
          summary: "收到指令：修复 Stripe 回调签名时间戳容差校验并补充单测",
          tool_name: null,
          file_path: null,
        },
        {
          timestamp: nowSec - 120,
          kind: "tool",
          summary: "阅读 idempotency.rs",
          tool_name: "Read",
          file_path:
            "/Users/opc/code/payment-gateway/.claude/worktrees/fix-stripe-webhook/src/middleware/idempotency.rs",
        },
        {
          timestamp: nowSec - 48,
          kind: "tool",
          summary: "编辑 webhook_verify.rs",
          tool_name: "Edit",
          file_path:
            "/Users/opc/code/payment-gateway/.claude/worktrees/fix-stripe-webhook/src/handlers/webhook_verify.rs",
        },
        {
          timestamp: nowSec - 14,
          kind: "tool",
          summary: "执行工具 Bash",
          tool_name: "Bash",
          file_path: null,
        },
      ],
    },
    {
      session_id: "demo-codex-pricing",
      agent: "codex",
      agent_label: "Codex",
      repo_name: "pingtodo-web",
      branch: "feat/landing-pricing",
      cwd: "/Users/opc/code/pingtodo-web/.codex/worktrees/landing-pricing",
      is_running: false,
      started_at: nowSec - 1800,
      last_active_at: nowSec - 1500,
      current_action: "回合已收敛",
      steps: [
        {
          timestamp: nowSec - 1800,
          kind: "prompt",
          summary: "收到指令：补齐 MIT 开源对比矩阵并优化移动端排版",
          tool_name: null,
          file_path: null,
        },
        {
          timestamp: nowSec - 1620,
          kind: "tool",
          summary: "编辑 PricingMatrix.tsx",
          tool_name: "apply_patch",
          file_path:
            "/Users/opc/code/pingtodo-web/.codex/worktrees/landing-pricing/src/components/PricingMatrix.tsx",
        },
        {
          timestamp: nowSec - 1500,
          kind: "stop",
          summary: "回合已收敛",
          tool_name: null,
          file_path: null,
        },
      ],
    },
  ];

  const health_summary: HealthSummary = { red: 3, yellow: 2, green: 2 };
  const counts = recomputeTodoCounts(items);
  const tray_pill = computeTrayPill(health_summary, counts, ops_alerts);

  return {
    worktrees,
    health_summary,
    todo_doc: {
      date: logicalDate,
      file_path: `~/Documents/PingTodoNotes/todo-${logicalDate}.md`,
      file_sha256: "demo-doc-sha",
      counts,
      items,
    },
    ops_alerts,
    waiting_reviews,
    active_sessions,
    matched_sessions: {},
    tray_pill,
    demo_mode: true,
    git_available: true,
  };
}

function buildDemoWorktreeProgress(
  wt: RepoWorktreeStatus,
  sessions: ActiveAgentSession[],
): WorktreeProgressDetail {
  const nowSec = Math.floor(Date.now() / 1000);
  const safeCmd = getSafeSuggestedGitCommand(wt);
  const totalDirty = wt.dirty_count + wt.untracked_count;

  const changed_files: ChangedFileEntry[] =
    totalDirty > 0
      ? [
          { status: "M", path: "src/handlers/webhook_verify.rs" },
          { status: "M", path: "src/middleware/idempotency.rs" },
          { status: "A", path: "tests/stripe_replay_guard.rs" },
          ...(wt.untracked_count > 0
            ? [{ status: "?", path: "docs/签名容差验收清单.md" }]
            : []),
        ].slice(0, Math.max(totalDirty, 2))
      : [];

  const recent_commits: RecentCommitEntry[] = [
    {
      sha: `${wt.head_sha || "a1b2c3d"}0123456789abcdef0123456789abcdef01`,
      short_sha: wt.head_sha || "a1b2c3d",
      timestamp: wt.last_activity_at || nowSec - 900,
      subject: wt.head_subject || `feat(${wt.repo_name}): 推进当前分支改动`,
      insertions: 74,
      deletions: 16,
    },
    {
      sha: "8f3a120987654321fedcba9876543210fedcba98",
      short_sha: "8f3a120",
      timestamp: nowSec - 4800,
      subject: "test: 补齐核心边界与并发幂等单测",
      insertions: 118,
      deletions: 9,
    },
    {
      sha: "5e91c404567890abcdef1234567890abcdef1234",
      short_sha: "5e91c40",
      timestamp: nowSec - 14400,
      subject: "refactor: 抽离只读状态解析与错误提示",
      insertions: 39,
      deletions: 52,
    },
    {
      sha: "2c70b18abcdef0123456789abcdef0123456789a",
      short_sha: "2c70b18",
      timestamp: nowSec - 43200,
      subject: "chore: 更新配置结构并保持旧版完全兼容",
      insertions: 21,
      deletions: 4,
    },
  ];

  return {
    worktree_path: wt.worktree_path,
    repo_name: wt.repo_name,
    branch: wt.branch,
    source_tool: wt.source_tool,
    changed_files,
    recent_commits,
    active_sessions: matchWorktreeSessions(wt, sessions),
    suggested_command: safeCmd.command,
    suggested_command_label: safeCmd.label,
  };
}

function createDemoVerifySuggestions(): TodoVerifySuggestEvent[] {
  return [
    {
      todo_id: "t-5b11",
      todo_title: "发布 PingTodo v0.1 开源落地页与对比矩阵",
      repo_name: "pingtodo-web",
      branch: "feat/landing-pricing",
      commit_sha: "9d4e21a",
      commit_subject: "feat: add MIT open-source comparison table",
      score: 92,
    },
  ];
}

function buildDemoShipLog(
  doc: TodoDocument,
  rolloverHour: number,
): ShipLogReport {
  const nowSec = Math.floor(Date.now() / 1000);
  const doneItems = doc.items.filter((i) => i.status === "done");
  const pendingItems = doc.items.filter(
    (i) => i.status === "pending" || i.status === "doing",
  );
  const padH = String(rolloverHour).padStart(2, "0");

  const doneLines =
    doneItems.length > 0
      ? doneItems
          .map(
            (i) =>
              `- [x] [${i.priority}] ${i.title}${i.commit_sha ? ` (\`commit:${i.commit_sha}\`)` : ""}`,
          )
          .join("\n")
      : "- (无)";

  const carryLines =
    pendingItems.length > 0
      ? pendingItems
          .map(
            (i) => `- [${i.status === "doing" ? "~" : " "}] ${i.title}`,
          )
          .join("\n")
      : `- (今日待办已全部清零 · 窗口 ${padH}:00)`;

  const markdown = [
    `## Ship Log ${doc.date}`,
    "",
    "### 今日完成待办 (Completed Tasks)",
    doneLines,
    "",
    "### 跨仓代码提交明细 (Commits by Repo)",
    "#### billing-api",
    "- `c0ffee1` feat: stream multi-tenant billing CSV export",
    "#### pingtodo-web",
    "- `9d4e21a` feat: add MIT open-source comparison table",
    "#### payment-gateway",
    "- `a1b2c3d` wip: verify stripe signature timestamp tolerance <= 300s",
    "",
    "### 明日待续 (Carry-over Preview)",
    carryLines,
  ].join("\n");

  return {
    date: doc.date,
    window_start_ts: nowSec - 14 * 3600,
    window_end_ts: nowSec + 10 * 3600,
    repo_count: 3,
    commit_count: 3,
    completed_todos: doneItems.length,
    repo_groups: [
      {
        repo_name: "billing-api",
        commits: [
          {
            full_sha: "c0ffee1234567890abcdef1234567890abcdef12",
            short_sha: "c0ffee1",
            timestamp: nowSec - 5400,
            subject: "feat: stream multi-tenant billing CSV export",
            repo_name: "billing-api",
          },
        ],
      },
      {
        repo_name: "pingtodo-web",
        commits: [
          {
            full_sha: "9d4e21a987654321fedcba987654321fedcba987",
            short_sha: "9d4e21a",
            timestamp: nowSec - 1500,
            subject: "feat: add MIT open-source comparison table",
            repo_name: "pingtodo-web",
          },
        ],
      },
      {
        repo_name: "payment-gateway",
        commits: [
          {
            full_sha: "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678",
            short_sha: "a1b2c3d",
            timestamp: nowSec - 900,
            subject: "wip: verify stripe signature timestamp tolerance <= 300s",
            repo_name: "payment-gateway",
          },
        ],
      },
    ],
    markdown,
    available_polish_clis: [],
    polished_markdown: null,
  };
}

// ---------------------------------------------------------------------------
// Main Store Hook
// ---------------------------------------------------------------------------

export interface CarryoverCandidate {
  sourceDate: string;
  count: number;
}

export interface SidecarStore {
  runtimeMode: RuntimeMode;
  isReadOnly: boolean;
  loading: boolean;
  rescanning: boolean;
  carryingOver: boolean;
  error: string | null;
  snapshot: DashboardSnapshot;
  todayLogicalDate: string;
  carryoverCandidate: CarryoverCandidate | null;
  sortedWorktrees: RepoWorktreeStatus[];
  verifySuggestions: TodoVerifySuggestEvent[];
  autoTodoSuggestions: AutoTodoSuggestion[];
  agentConnectors: AgentConnectionStatus[];
  flashingTodoId: string | null;
  handoffToast: HandoffResult | null;
  dismissHandoffToast: () => void;
  config: AppConfig;
  lanStatus: LanStatus;
  envReport: EnvSelfCheckReport | null;
  showOnboarding: boolean;
  setShowOnboarding: (open: boolean) => void;
  loadTodoDate: (date: string) => Promise<TodoDocument | null>;
  carryoverFromYesterday: () => Promise<TodoDocument | null>;
  discoverLocalPaths: () => Promise<LocalPathDiscovery>;
  addTodo: (rawInput: string, defaultPriority?: TodoPriority) => Promise<void>;
  toggleTodo: (item: TodoItem) => Promise<void>;
  markTodoDoing: (item: TodoItem) => Promise<void>;
  handoffTodoToAgent: (
    todoId: string,
    overrideAgent?: AgentKind | null,
    mode?: HandoffMode,
  ) => Promise<HandoffResult | null>;
  resolveCarryover: (
    item: TodoItem,
    decision: CarryoverDecision,
  ) => Promise<void>;
  acceptCommitSuggest: (
    suggest: TodoVerifySuggestEvent,
    dismissOnly: boolean,
  ) => Promise<void>;
  resolveAutoTodoSuggest: (
    suggestionId: string,
    accept: boolean,
  ) => Promise<void>;
  refreshAgentConnectors: () => Promise<AgentConnectionStatus[]>;
  connectAgent: (agent: AgentKind) => Promise<AgentConnectionStatus>;
  disconnectAgent: (agent: AgentKind) => Promise<AgentConnectionStatus>;
  promoteOpsAlert: (alert: OpsAlertItem, dismissOnly: boolean) => Promise<void>;
  resolveWaitingReview: (
    reviewId: string,
    action: "dismiss" | "promote",
    priority?: TodoPriority,
  ) => Promise<void>;
  focusWaitingReviewSession: (reviewId: string) => Promise<HandoffResult | null>;
  openExternal: (target: ExternalTarget, path: string) => Promise<void>;
  getWorktreeProgress: (worktreePath: string) => Promise<WorktreeProgressDetail>;
  rescanWorktrees: (forceFull?: boolean) => Promise<void>;
  generateShipLog: (date: string) => Promise<ShipLogReport>;
  openCockpitWindow: () => Promise<void>;
  hidePopoverWindow: () => Promise<void>;
  setPopoverPinned: (pinned: boolean) => Promise<void>;
  updateConfig: (next: AppConfig) => Promise<void>;
  runEnvSelfCheck: () => Promise<EnvSelfCheckReport>;
  installTbCli: (targetDir?: string) => Promise<{ ok: boolean; path: string }>;
  toggleLanServer: (enable: boolean) => Promise<LanStatus>;
  dismissError: () => void;
}

export function useSidecarStore(): SidecarStore {
  const runtimeMode = useMemo(() => detectRuntimeMode(), []);
  const isReadOnly = runtimeMode === "lan";

  const [config, setConfig] = useState<AppConfig>(() => createDemoConfig());
  const [snapshot, setSnapshot] = useState<DashboardSnapshot>(() =>
    createDemoSnapshot(computeLogicalDate(4)),
  );
  const [verifySuggestions, setVerifySuggestions] = useState<
    TodoVerifySuggestEvent[]
  >(() => (runtimeMode === "demo" ? createDemoVerifySuggestions() : []));
  const [autoTodoSuggestions, setAutoTodoSuggestions] = useState<
    AutoTodoSuggestion[]
  >([]);
  const [agentConnectors, setAgentConnectors] = useState<
    AgentConnectionStatus[]
  >(() => (runtimeMode === "demo" ? createDemoAgentConnectors() : []));
  const [flashingTodoId, setFlashingTodoId] = useState<string | null>(null);
  const [handoffToast, setHandoffToast] = useState<HandoffResult | null>(null);
  const [loading, setLoading] = useState<boolean>(runtimeMode !== "demo");
  const [rescanning, setRescanning] = useState<boolean>(false);
  const [carryingOver, setCarryingOver] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const [showOnboarding, setShowOnboarding] = useState<boolean>(false);
  const [envReport, setEnvReport] = useState<EnvSelfCheckReport | null>(null);
  const [carryoverCandidate, setCarryoverCandidate] =
    useState<CarryoverCandidate | null>(null);
  const [todayLogicalDate, setTodayLogicalDate] = useState<string>(() =>
    computeLogicalDate(4),
  );
  const [lanStatus, setLanStatus] = useState<LanStatus>({
    enabled: false,
    url: null,
    expires_at: null,
    qr_svg: null,
  });

  // O(1) worktree lookup map keyed by canonical `worktree_path`
  const worktreeMapRef = useRef<Map<string, RepoWorktreeStatus>>(new Map());
  const flashTimerRef = useRef<number | null>(null);
  const toastTimerRef = useRef<number | null>(null);
  const viewedDateRef = useRef<string>(snapshot.todo_doc.date);
  const demoDateDocsRef = useRef<Map<string, TodoDocument>>(new Map());

  useEffect(() => {
    viewedDateRef.current = snapshot.todo_doc.date;
  }, [snapshot.todo_doc.date]);

  const triggerShimmer = useCallback((todoId: string) => {
    if (flashTimerRef.current !== null) {
      window.clearTimeout(flashTimerRef.current);
    }
    setFlashingTodoId(todoId);
    flashTimerRef.current = window.setTimeout(() => {
      setFlashingTodoId(null);
      flashTimerRef.current = null;
    }, 320);
  }, []);

  const syncWorktreeMap = useCallback((list: RepoWorktreeStatus[]) => {
    const nextMap = new Map<string, RepoWorktreeStatus>();
    for (const wt of list) {
      nextMap.set(wt.worktree_path, wt);
    }
    worktreeMapRef.current = nextMap;
  }, []);

  const applyWorktreeDiff = useCallback((diff: WorktreeDiffEvent) => {
    const map = worktreeMapRef.current;
    for (const removed of diff.removed_paths) {
      map.delete(removed);
    }
    for (const item of diff.upserted) {
      map.set(item.worktree_path, item);
    }
    const merged = Array.from(map.values());
    setSnapshot((prev) => ({
      ...prev,
      worktrees: merged,
      health_summary: diff.summary,
    }));
  }, []);

  // Initialize Demo map on first render
  useEffect(() => {
    if (runtimeMode === "demo") {
      syncWorktreeMap(snapshot.worktrees);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Tauri Runtime: initial fetch + pingtodo://* real-time event listeners
  useEffect(() => {
    if (runtimeMode !== "tauri") return;

    let cancelled = false;
    const unlisteners: Array<() => void> = [];

    async function bootstrapTauri() {
      try {
        setLoading(true);
        const snap = await tauriInvoke<DashboardSnapshot>(
          "cmd_get_dashboard_snapshot",
          { only_abnormal: false },
        );
        if (cancelled) return;
        syncWorktreeMap(snap.worktrees);
        setTodayLogicalDate(snap.todo_doc.date);
        viewedDateRef.current = snap.todo_doc.date;
        setSnapshot({
          ...snap,
          waiting_reviews: snap.waiting_reviews ?? [],
          active_sessions: snap.active_sessions ?? [],
        });

        try {
          const cfg = await tauriInvoke<AppConfig>("cmd_get_config");
          if (!cancelled && cfg) {
            setConfig({
              ...cfg,
              dismissed_review_ids: cfg.dismissed_review_ids ?? [],
              auto_todo: cfg.auto_todo ?? {
                mode: "auto",
                merge_window_minutes: 45,
              },
            });
            if (!snap.demo_mode && cfg.scan_roots.length === 0) {
              setShowOnboarding(true);
            }
          }
        } catch {
          // Optional config command during early integration
        }

        try {
          const connectors = await tauriInvoke<AgentConnectionStatus[]>(
            "cmd_list_agent_connectors",
          );
          if (!cancelled && Array.isArray(connectors)) {
            setAgentConnectors(connectors);
          }
        } catch {
          // Optional connector query
        }

        const { listen } = await import("@tauri-apps/api/event");

        const u1 = await listen<WorktreeDiffEvent>(
          SIDECAR_EVENTS.WORKTREE_DIFF,
          (e) => {
            if (!cancelled) applyWorktreeDiff(e.payload);
          },
        );
        unlisteners.push(u1);

        const u2 = await listen<TodoUpdatedEvent>(
          SIDECAR_EVENTS.TODO_UPDATED,
          (e) => {
            if (cancelled) return;
            if (
              viewedDateRef.current &&
              e.payload.date !== viewedDateRef.current
            ) {
              return;
            }
            setSnapshot((prev) => ({
              ...prev,
              todo_doc: e.payload.doc,
            }));
            if (e.payload.source === "cli" && e.payload.mutated_id) {
              triggerShimmer(e.payload.mutated_id);
            }
          },
        );
        unlisteners.push(u2);

        const u3 = await listen<TodoVerifySuggestEvent>(
          SIDECAR_EVENTS.TODO_VERIFY_SUGGEST,
          (e) => {
            if (cancelled) return;
            setVerifySuggestions((prev) => {
              const exists = prev.some(
                (s) =>
                  s.todo_id === e.payload.todo_id &&
                  s.commit_sha === e.payload.commit_sha,
              );
              return exists ? prev : [e.payload, ...prev].slice(0, 5);
            });
          },
        );
        unlisteners.push(u3);

        const u4 = await listen<OpsAlertUpdatedEvent>(
          SIDECAR_EVENTS.OPS_ALERT_UPDATED,
          (e) => {
            if (cancelled) return;
            setSnapshot((prev) => ({
              ...prev,
              ops_alerts: e.payload.alerts,
            }));
          },
        );
        unlisteners.push(u4);

        const u5 = await listen<TrayPillState>(
          SIDECAR_EVENTS.TRAY_PILL_STATE,
          (e) => {
            if (cancelled) return;
            setSnapshot((prev) => ({
              ...prev,
              tray_pill: e.payload,
            }));
          },
        );
        unlisteners.push(u5);

        const u6 = await listen<AutoTodoSuggestion>(
          SIDECAR_EVENTS.AUTO_TODO_SUGGEST,
          (e) => {
            if (cancelled) return;
            setAutoTodoSuggestions((prev) => {
              const exists = prev.some((s) => s.id === e.payload.id);
              return exists ? prev : [e.payload, ...prev].slice(0, 10);
            });
          },
        );
        unlisteners.push(u6);

        const u7 = await listen<WaitingReviewsUpdatedEvent>(
          SIDECAR_EVENTS.WAITING_REVIEWS_UPDATED,
          (e) => {
            if (cancelled) return;
            setSnapshot((prev) => ({
              ...prev,
              waiting_reviews: e.payload.items ?? [],
            }));
          },
        );
        unlisteners.push(u7);

        const u8 = await listen<AgentActivityUpdatedEvent>(
          SIDECAR_EVENTS.AGENT_ACTIVITY_UPDATED,
          (e) => {
            if (cancelled) return;
            setSnapshot((prev) => ({
              ...prev,
              active_sessions: e.payload.sessions ?? [],
            }));
          },
        );
        unlisteners.push(u8);
      } catch (err) {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : String(err));
        }
      } finally {
        if (!cancelled) setLoading(false);
      }
    }

    void bootstrapTauri();

    return () => {
      cancelled = true;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, [runtimeMode, syncWorktreeMap, applyWorktreeDiff, triggerShimmer]);

  // Browser LAN Read-Only Mode: fetch /api/snapshot + subscribe /api/events SSE
  useEffect(() => {
    if (runtimeMode !== "lan") return;

    let cancelled = false;
    let sse: EventSource | null = null;
    const params = new URLSearchParams(window.location.search);
    const token = params.get("token");
    const tokenSuffix = token ? `?token=${encodeURIComponent(token)}` : "";

    async function bootstrapLan() {
      try {
        setLoading(true);
        let res = await fetch(`/api/snapshot${tokenSuffix}`, {
          credentials: "same-origin",
        });
        if (!res.ok) {
          res = await fetch(`/api/v1/snapshot${tokenSuffix}`, {
            credentials: "same-origin",
          });
        }
        if (!res.ok) {
          throw new Error(`LAN snapshot failed (${res.status})`);
        }
        const snap = (await res.json()) as DashboardSnapshot;
        if (cancelled) return;
        syncWorktreeMap(snap.worktrees);
        setTodayLogicalDate(snap.todo_doc.date);
        viewedDateRef.current = snap.todo_doc.date;
        setSnapshot({
          ...snap,
          waiting_reviews: snap.waiting_reviews ?? [],
          active_sessions: snap.active_sessions ?? [],
        });

        const eventsUrl = `/api/events${tokenSuffix}`;
        sse = new EventSource(eventsUrl, { withCredentials: true });

        sse.addEventListener("worktree-diff", (ev) => {
          try {
            const diff = JSON.parse(
              (ev as MessageEvent<string>).data,
            ) as WorktreeDiffEvent;
            applyWorktreeDiff(diff);
          } catch {
            // Ignore malformed frame
          }
        });

        sse.addEventListener("todo-updated", (ev) => {
          try {
            const payload = JSON.parse(
              (ev as MessageEvent<string>).data,
            ) as TodoUpdatedEvent;
            setSnapshot((prev) => ({ ...prev, todo_doc: payload.doc }));
            if (payload.source === "cli" && payload.mutated_id) {
              triggerShimmer(payload.mutated_id);
            }
          } catch {
            // Ignore malformed frame
          }
        });

        sse.addEventListener("ops-alert-updated", (ev) => {
          try {
            const payload = JSON.parse(
              (ev as MessageEvent<string>).data,
            ) as OpsAlertUpdatedEvent;
            setSnapshot((prev) => ({ ...prev, ops_alerts: payload.alerts }));
          } catch {
            // Ignore malformed frame
          }
        });

        sse.addEventListener("tray-pill-state", (ev) => {
          try {
            const payload = JSON.parse(
              (ev as MessageEvent<string>).data,
            ) as TrayPillState;
            setSnapshot((prev) => ({ ...prev, tray_pill: payload }));
          } catch {
            // Ignore malformed frame
          }
        });

        sse.addEventListener("waiting-reviews-updated", (ev) => {
          try {
            const payload = JSON.parse(
              (ev as MessageEvent<string>).data,
            ) as WaitingReviewsUpdatedEvent;
            setSnapshot((prev) => ({
              ...prev,
              waiting_reviews: payload.items ?? [],
            }));
          } catch {
            // Ignore malformed frame
          }
        });

        sse.addEventListener("agent-activity-updated", (ev) => {
          try {
            const payload = JSON.parse(
              (ev as MessageEvent<string>).data,
            ) as AgentActivityUpdatedEvent;
            setSnapshot((prev) => ({
              ...prev,
              active_sessions: payload.sessions ?? [],
            }));
          } catch {
            // Ignore malformed frame
          }
        });
      } catch (err) {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : String(err));
        }
      } finally {
        if (!cancelled) setLoading(false);
      }
    }

    void bootstrapLan();

    return () => {
      cancelled = true;
      sse?.close();
    };
  }, [runtimeMode, syncWorktreeMap, applyWorktreeDiff, triggerShimmer]);

  // Probe yesterday's unfinished todos whenever today is empty so we can offer 1-click carryover.
  useEffect(() => {
    const isToday = snapshot.todo_doc.date === todayLogicalDate;
    if (
      !isToday ||
      snapshot.todo_doc.items.length > 0 ||
      isReadOnly ||
      runtimeMode !== "tauri"
    ) {
      setCarryoverCandidate(null);
      return;
    }

    let cancelled = false;
    async function probeYesterday() {
      const yesterday = shiftLogicalDate(todayLogicalDate, -1);
      try {
        const yDoc = await tauriInvoke<TodoDocument>("cmd_load_todo_date", {
          date: yesterday,
        });
        if (cancelled) return;
        const unfinished = yDoc.items.filter(
          (i) => i.status === "pending" || i.status === "doing",
        ).length;
        if (unfinished > 0) {
          setCarryoverCandidate({ sourceDate: yesterday, count: unfinished });
        } else {
          setCarryoverCandidate(null);
        }
      } catch {
        if (!cancelled) setCarryoverCandidate(null);
      }
    }

    void probeYesterday();
    return () => {
      cancelled = true;
    };
  }, [
    snapshot.todo_doc.date,
    snapshot.todo_doc.items.length,
    todayLogicalDate,
    isReadOnly,
    runtimeMode,
  ]);

  const triggerHandoffToast = useCallback((result: HandoffResult) => {
    if (toastTimerRef.current !== null) {
      window.clearTimeout(toastTimerRef.current);
    }
    setHandoffToast(result);
    toastTimerRef.current = window.setTimeout(() => {
      setHandoffToast(null);
      toastTimerRef.current = null;
    }, 2500);
  }, []);

  const dismissHandoffToast = useCallback(() => {
    if (toastTimerRef.current !== null) {
      window.clearTimeout(toastTimerRef.current);
      toastTimerRef.current = null;
    }
    setHandoffToast(null);
  }, []);

  // Cleanup shimmer & toast timers
  useEffect(() => {
    return () => {
      if (flashTimerRef.current !== null) {
        window.clearTimeout(flashTimerRef.current);
      }
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
      }
    };
  }, []);

  // Deterministic sorted worktrees
  const sortedWorktrees = useMemo(() => {
    const doingIds = new Set<string>();
    for (const item of snapshot.todo_doc.items) {
      if (item.status === "doing") doingIds.add(item.id);
    }
    return sortWorktreesDeterministically(snapshot.worktrees, doingIds);
  }, [snapshot.worktrees, snapshot.todo_doc.items]);

  // Helper to update local mock todos
  const mutateDemoTodos = useCallback(
    (updater: (items: TodoItem[]) => TodoItem[], shimmerId?: string) => {
      setSnapshot((prev) => {
        const nextItems = updater(prev.todo_doc.items).map((item, idx) => ({
          ...item,
          display_index: idx + 1,
        }));
        const counts = recomputeTodoCounts(nextItems);
        const tray_pill = computeTrayPill(
          prev.health_summary,
          counts,
          prev.ops_alerts,
        );
        return {
          ...prev,
          todo_doc: {
            ...prev.todo_doc,
            counts,
            items: nextItems,
          },
          tray_pill,
        };
      });
      if (shimmerId) triggerShimmer(shimmerId);
    },
    [triggerShimmer],
  );

  // -------------------------------------------------------------------------
  // Actions
  // -------------------------------------------------------------------------

  const addTodo = useCallback(
    async (rawInput: string, defaultPriority: TodoPriority = "P1") => {
      const trimmed = rawInput.trim();
      if (!trimmed || isReadOnly) return;

      const parsed = parseQuickAddInput(trimmed, defaultPriority);

      if (runtimeMode === "tauri") {
        try {
          await tauriInvoke("cmd_mutate_todo", {
            action: "add",
            date: snapshot.todo_doc.date,
            title: parsed.title,
            priority: parsed.priority,
            tags: parsed.tags,
            repo_binding: parsed.repoBinding,
          });
        } catch (err) {
          setError(err instanceof Error ? err.message : String(err));
        }
        return;
      }

      const newId = `t-${Math.random().toString(16).slice(2, 6)}`;
      mutateDemoTodos((items) => [
        ...items,
        {
          id: newId,
          display_index: items.length + 1,
          priority: parsed.priority,
          status: "pending",
          title: parsed.title,
          clean_text: parsed.cleanText,
          tags: parsed.tags,
          notes: [],
          repo_binding: parsed.repoBinding,
          commit_sha: null,
          carry_count: 0,
          triage_required: false,
          line_index: items.length + 10,
          block_end_line: items.length + 10,
          byte_start: 0,
          byte_end: 0,
          line_sha256: `demo-${newId}`,
        },
      ]);
    },
    [isReadOnly, runtimeMode, snapshot.todo_doc.date, mutateDemoTodos],
  );

  const toggleTodo = useCallback(
    async (item: TodoItem) => {
      if (isReadOnly) return;
      const willBeDone = item.status !== "done";

      if (runtimeMode === "tauri") {
        try {
          await tauriInvoke("cmd_mutate_todo", {
            action: "toggle",
            date: snapshot.todo_doc.date,
            todo_id: item.id,
            expected_line_sha256: item.line_sha256,
          });
          if (willBeDone) triggerShimmer(item.id);
        } catch (err) {
          setError(err instanceof Error ? err.message : String(err));
        }
        return;
      }

      const nextStatus: TodoStatus = willBeDone ? "done" : "pending";
      mutateDemoTodos(
        (items) =>
          items.map((t) =>
            t.id === item.id
              ? {
                  ...t,
                  status: nextStatus,
                  triage_required: t.carry_count >= 3 && nextStatus === "pending",
                }
              : t,
          ),
        willBeDone ? item.id : undefined,
      );
    },
    [
      isReadOnly,
      runtimeMode,
      snapshot.todo_doc.date,
      triggerShimmer,
      mutateDemoTodos,
    ],
  );

  const handoffTodoToAgent = useCallback(
    async (
      todoId: string,
      overrideAgent?: AgentKind | null,
      mode: HandoffMode = "resume_origin",
    ): Promise<HandoffResult | null> => {
      if (isReadOnly) return null;

      if (runtimeMode === "tauri") {
        try {
          const res = await tauriInvoke<HandoffResult>(
            "cmd_handoff_todo_to_agent",
            {
              todo_id: todoId,
              override_agent: overrideAgent ?? null,
              mode,
              date: snapshot.todo_doc.date,
            },
          );
          triggerHandoffToast(res);
          return res;
        } catch (err) {
          setError(err instanceof Error ? err.message : String(err));
          return null;
        }
      }

      // Demo mode fallback
      const item = snapshot.todo_doc.items.find((t) => t.id === todoId);
      if (!item) return null;

      if (item.status === "pending") {
        mutateDemoTodos((items) =>
          items.map((t) => (t.id === todoId ? { ...t, status: "doing" } : t)),
        );
      }

      const targetAgent: AgentKind =
        overrideAgent ?? item.origin_agent ?? "claude_code";
      const agentLabel =
        targetAgent === "claude_code"
          ? "Claude Code"
          : targetAgent === "codex"
            ? "Codex"
            : targetAgent === "antigravity"
              ? "Antigravity"
              : targetAgent === "dsh"
                ? "DSH"
                : targetAgent === "opencode"
                  ? "OpenCode"
                  : "Cursor";
      const resumed =
        (targetAgent === "claude_code" ||
          targetAgent === "codex" ||
          targetAgent === "opencode") &&
        item.origin_agent === targetAgent &&
        Boolean(item.origin_session_id);

      const promptLines = [
        `请继续处理以下 [${item.priority}] 待办任务：`,
        item.title,
        ...(item.notes.length > 0
          ? ["", "上下文与备注详情：", ...item.notes.map((n) => `- ${n}`)]
          : []),
      ];
      let copied = false;
      try {
        await navigator.clipboard.writeText(promptLines.join("\n"));
        copied = true;
      } catch {
        // Ignore clipboard unavailability in headless preview
      }

      const message =
        targetAgent === "antigravity" ||
        targetAgent === "cursor" ||
        targetAgent === "dsh"
          ? `已在 ${agentLabel} 打开项目并复制完整上下文（${pasteShortcutLabel} 即可发送）`
          : resumed
            ? `已在 ${agentLabel} 续接原会话（完整上下文已同步复制）`
            : `已在 ${agentLabel} 带完整上下文启动会话`;

      const demoRes: HandoffResult = {
        agent: targetAgent,
        agent_label: agentLabel,
        resumed_session: resumed,
        copied_prompt: copied,
        message,
      };
      triggerHandoffToast(demoRes);
      return demoRes;
    },
    [
      isReadOnly,
      runtimeMode,
      snapshot.todo_doc.date,
      snapshot.todo_doc.items,
      mutateDemoTodos,
      triggerHandoffToast,
    ],
  );
  const markTodoDoing = useCallback(
    async (item: TodoItem) => {
      if (isReadOnly) return;

      if (runtimeMode === "tauri") {
        try {
          await tauriInvoke("cmd_mutate_todo", {
            action: "doing",
            date: snapshot.todo_doc.date,
            todo_id: item.id,
            expected_line_sha256: item.line_sha256,
          });
        } catch (err) {
          setError(err instanceof Error ? err.message : String(err));
        }
        return;
      }

      const nextStatus: TodoStatus =
        item.status === "doing" ? "pending" : "doing";
      mutateDemoTodos((items) =>
        items.map((t) => (t.id === item.id ? { ...t, status: nextStatus } : t)),
      );
    },
    [isReadOnly, runtimeMode, snapshot.todo_doc.date, mutateDemoTodos],
  );

  const resolveCarryover = useCallback(
    async (item: TodoItem, decision: CarryoverDecision) => {
      if (isReadOnly) return;

      if (runtimeMode === "tauri") {
        try {
          await tauriInvoke("cmd_mutate_todo", {
            action: "triage",
            date: snapshot.todo_doc.date,
            todo_id: item.id,
            expected_line_sha256: item.line_sha256,
            decision,
          });
        } catch (err) {
          setError(err instanceof Error ? err.message : String(err));
        }
        return;
      }

      mutateDemoTodos((items) => {
        if (decision.action === "archive_icebox") {
          return items.filter((t) => t.id !== item.id);
        }
        if (decision.action === "drop") {
          return items.map((t) =>
            t.id === item.id
              ? { ...t, status: "dropped", triage_required: false }
              : t,
          );
        }
        // Split into 2..=5 subtasks
        const result: TodoItem[] = [];
        for (const t of items) {
          if (t.id === item.id) {
            result.push({
              ...t,
              status: "dropped",
              title: `${t.title} (已拆解)`,
              triage_required: false,
            });
            for (const sub of decision.subtasks) {
              const subId = `t-${Math.random().toString(16).slice(2, 6)}`;
              result.push({
                id: subId,
                display_index: 0,
                priority: t.priority,
                status: "pending",
                title: sub.trim(),
                clean_text: sub.trim(),
                tags: [...t.tags],
                notes: [],
                repo_binding: t.repo_binding ? { ...t.repo_binding } : null,
                commit_sha: null,
                carry_count: 0,
                triage_required: false,
                line_index: t.line_index,
                block_end_line: t.line_index,
                byte_start: 0,
                byte_end: 0,
                line_sha256: `demo-${subId}`,
              });
            }
          } else {
            result.push(t);
          }
        }
        return result;
      });
    },
    [isReadOnly, runtimeMode, snapshot.todo_doc.date, mutateDemoTodos],
  );

  const acceptCommitSuggest = useCallback(
    async (suggest: TodoVerifySuggestEvent, dismissOnly: boolean) => {
      if (isReadOnly) return;

      setVerifySuggestions((prev) =>
        prev.filter(
          (s) =>
            !(
              s.todo_id === suggest.todo_id &&
              s.commit_sha === suggest.commit_sha
            ),
        ),
      );

      if (runtimeMode === "tauri") {
        try {
          await tauriInvoke("cmd_accept_commit_suggest", {
            todo_id: suggest.todo_id,
            commit_sha: suggest.commit_sha,
            dismiss_only: dismissOnly,
          });
          if (!dismissOnly) triggerShimmer(suggest.todo_id);
        } catch (err) {
          setError(err instanceof Error ? err.message : String(err));
        }
        return;
      }

      if (!dismissOnly) {
        mutateDemoTodos(
          (items) =>
            items.map((t) =>
              t.id === suggest.todo_id
                ? {
                    ...t,
                    status: "done",
                    commit_sha: suggest.commit_sha,
                    triage_required: false,
                  }
                : t,
            ),
          suggest.todo_id,
        );
      }
    },
    [isReadOnly, runtimeMode, triggerShimmer, mutateDemoTodos],
  );

  const promoteOpsAlert = useCallback(
    async (alert: OpsAlertItem, dismissOnly: boolean) => {
      if (isReadOnly) return;

      if (runtimeMode === "tauri") {
        try {
          await tauriInvoke("cmd_promote_ops_alert", {
            alert_id: alert.alert_id,
            target_repo: alert.matched_repo,
            dismiss_only: dismissOnly,
          });
        } catch (err) {
          setError(err instanceof Error ? err.message : String(err));
        }
        return;
      }

      setSnapshot((prev) => {
        const nextAlerts = prev.ops_alerts.map((a) =>
          a.alert_id === alert.alert_id ? { ...a, acknowledged: true } : a,
        );
        let nextItems = prev.todo_doc.items;
        if (!dismissOnly) {
          const newId = `t-${Math.random().toString(16).slice(2, 6)}`;
          const repoTag = alert.matched_repo ? ` @${alert.matched_repo}` : "";
          const alertNotes = [
            ...alert.body
              .split(/\r?\n/)
              .map((l) => l.trim())
              .filter(Boolean),
            `来源日报：${prev.todo_doc.date}.md`,
          ];
          const newItem: TodoItem = {
            id: newId,
            display_index: 1,
            priority: "P0",
            status: "pending",
            title: `[告警] ${alert.title} #ops${repoTag}`,
            clean_text: alert.title,
            tags: ["ops"],
            notes: alertNotes,
            repo_binding: alert.matched_repo
              ? { repo: alert.matched_repo, branch: null }
              : null,
            commit_sha: null,
            carry_count: 0,
            triage_required: false,
            line_index: 5,
            block_end_line: 5 + alertNotes.length,
            byte_start: 0,
            byte_end: 0,
            line_sha256: `demo-${newId}`,
          };
          nextItems = [newItem, ...prev.todo_doc.items].map((t, idx) => ({
            ...t,
            display_index: idx + 1,
          }));
        }
        const counts = recomputeTodoCounts(nextItems);
        const tray_pill = computeTrayPill(
          prev.health_summary,
          counts,
          nextAlerts,
        );
        return {
          ...prev,
          ops_alerts: nextAlerts,
          todo_doc: { ...prev.todo_doc, counts, items: nextItems },
          tray_pill,
        };
      });
    },
    [isReadOnly, runtimeMode],
  );

  const focusWaitingReviewSession = useCallback(
    async (reviewId: string): Promise<HandoffResult | null> => {
      if (isReadOnly) return null;
      if (runtimeMode === "tauri") {
        try {
          const res = await tauriInvoke<HandoffResult>(
            "cmd_focus_review_session",
            { review_id: reviewId },
          );
          triggerHandoffToast(res);
          return res;
        } catch (err) {
          setError(err instanceof Error ? err.message : String(err));
          return null;
        }
      }
      return null;
    },
    [isReadOnly, runtimeMode, triggerHandoffToast],
  );

  const resolveWaitingReview = useCallback(
    async (
      reviewId: string,
      action: "dismiss" | "promote",
      priority: TodoPriority = "P1",
    ) => {
      if (isReadOnly) return;

      const target = snapshot.waiting_reviews.find((it) => it.id === reviewId);

      if (runtimeMode === "tauri") {
        // Optimistic removal for crisp native responsiveness
        setSnapshot((prev) => ({
          ...prev,
          waiting_reviews: prev.waiting_reviews.filter(
            (it) => it.id !== reviewId,
          ),
        }));
        try {
          await tauriInvoke<TodoDocument | null>("cmd_resolve_waiting_review", {
            review_id: reviewId,
            action,
            priority: action === "promote" ? priority : null,
          });
          setConfig((prev) =>
            prev.dismissed_review_ids.includes(reviewId)
              ? prev
              : {
                  ...prev,
                  dismissed_review_ids: [
                    ...prev.dismissed_review_ids,
                    reviewId,
                  ].slice(-200),
                },
          );
        } catch (err) {
          if (target) {
            setSnapshot((prev) => ({
              ...prev,
              waiting_reviews: prev.waiting_reviews.some(
                (it) => it.id === target.id,
              )
                ? prev.waiting_reviews
                : [target, ...prev.waiting_reviews],
            }));
          }
          setError(err instanceof Error ? err.message : String(err));
        }
        return;
      }

      // Demo mode fallback
      setSnapshot((prev) => ({
        ...prev,
        waiting_reviews: prev.waiting_reviews.filter(
          (it) => it.id !== reviewId,
        ),
      }));
      if (action === "promote" && target) {
        const newId = `t-${Math.random().toString(16).slice(2, 6)}`;
        const originAgent: AgentKind =
          target.source === "antigravity_artifact" ||
          target.source === "antigravity_conversation"
            ? "antigravity"
            : target.source === "claude_code_hook"
              ? "claude_code"
              : target.source === "cursor_hook"
                ? "cursor"
                : target.source === "dsh_session"
                  ? "dsh"
                  : target.source === "opencode_session" ||
                      target.source === "opencode_hook"
                    ? "opencode"
                    : "codex";
        const tag =
          originAgent === "claude_code" ? "claude" : originAgent;
        const displayTitle = target.title.startsWith("[验收]")
          ? target.title
          : `[验收] ${target.title}`;
        const notes = target.summary.trim() ? [target.summary.trim()] : [];
        mutateDemoTodos(
          (items) => [
            ...items,
            {
              id: newId,
              display_index: items.length + 1,
              priority,
              status: "pending",
              title: displayTitle,
              clean_text: target.title,
              tags: [tag],
              notes,
              repo_binding: target.repo_name
                ? { repo: target.repo_name, branch: target.branch }
                : null,
              commit_sha: null,
              carry_count: 0,
              triage_required: false,
              line_index: items.length + 10,
              block_end_line: items.length + 10 + notes.length,
              byte_start: 0,
              byte_end: 0,
              line_sha256: `demo-${newId}`,
              origin_agent: originAgent,
              origin_session_id: target.session_id ?? null,
              origin_path: target.target_path,
            },
          ],
          newId,
        );
      }
    },
    [isReadOnly, runtimeMode, snapshot.waiting_reviews, mutateDemoTodos],
  );

  const openExternal = useCallback(
    async (target: ExternalTarget, path: string) => {
      if (runtimeMode === "tauri") {
        try {
          await tauriInvoke("cmd_open_external", { target, path });
        } catch (err) {
          setError(err instanceof Error ? err.message : String(err));
        }
        return;
      }
      // Browser demo fallback: copy path cleanly
      try {
        await navigator.clipboard.writeText(path);
      } catch {
        // Ignore clipboard unavailability
      }
    },
    [runtimeMode],
  );

  const getWorktreeProgress = useCallback(
    async (worktreePath: string): Promise<WorktreeProgressDetail> => {
      if (runtimeMode === "tauri") {
        return tauriInvoke<WorktreeProgressDetail>(
          "cmd_get_worktree_progress",
          { worktree_path: worktreePath },
        );
      }
      await new Promise((r) => setTimeout(r, 120));
      const wt =
        worktreeMapRef.current.get(worktreePath) ??
        snapshot.worktrees.find((w) => w.worktree_path === worktreePath);
      if (!wt) {
        throw new Error(`未找到对应工作树：${worktreePath}`);
      }
      return buildDemoWorktreeProgress(wt, snapshot.active_sessions ?? []);
    },
    [runtimeMode, snapshot.worktrees, snapshot.active_sessions],
  );

  const rescanWorktrees = useCallback(
    async (forceFull = true) => {
      setRescanning(true);
      try {
        if (runtimeMode === "tauri") {
          await tauriInvoke("cmd_rescan_worktrees", { force_full: forceFull });
        } else {
          await new Promise((r) => setTimeout(r, 320));
        }
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        setRescanning(false);
      }
    },
    [runtimeMode],
  );

  const generateShipLog = useCallback(
    async (date: string): Promise<ShipLogReport> => {
      if (runtimeMode === "tauri") {
        return tauriInvoke<ShipLogReport>("cmd_generate_ship_log", {
          date,
          polish_cli: null,
        });
      }
      return buildDemoShipLog(snapshot.todo_doc, config.day_rollover_hour);
    },
    [runtimeMode, snapshot.todo_doc, config.day_rollover_hour],
  );

  const openCockpitWindow = useCallback(async () => {
    if (runtimeMode === "tauri") {
      try {
        await tauriInvoke("cmd_open_cockpit");
      } catch {
        window.location.hash = "#cockpit";
      }
      return;
    }
    window.location.hash = "#cockpit";
  }, [runtimeMode]);

  const hidePopoverWindow = useCallback(async () => {
    if (runtimeMode === "tauri") {
      try {
        const { getCurrentWindow } = await import("@tauri-apps/api/window");
        await getCurrentWindow().hide();
      } catch {
        // Ignore
      }
    }
  }, [runtimeMode]);

  const setPopoverPinned = useCallback(
    async (pinned: boolean) => {
      if (runtimeMode === "tauri") {
        try {
          await tauriInvoke<boolean>("cmd_set_popover_pinned", { pinned });
        } catch {
          // Ignore
        }
      }
    },
    [runtimeMode],
  );

  const updateConfig = useCallback(
    async (next: AppConfig) => {
      setConfig(next);
      if (runtimeMode === "tauri") {
        try {
          await tauriInvoke("cmd_save_config", { config: next });
        } catch (err) {
          setError(err instanceof Error ? err.message : String(err));
        }
      }
    },
    [runtimeMode],
  );

  const runEnvSelfCheck = useCallback(async (): Promise<EnvSelfCheckReport> => {
    if (runtimeMode === "tauri") {
      const report = await tauriInvoke<EnvSelfCheckReport>(
        "cmd_env_self_check",
      );
      setEnvReport(report);
      return report;
    }
    await new Promise((r) => setTimeout(r, 260));
    const demoReport: EnvSelfCheckReport = {
      resolved_git_path: "/opt/homebrew/bin/git",
      detected_agents: [
        { name: "claude", path: "/Users/opc/.local/bin/claude" },
        { name: "codex", path: "/opt/homebrew/bin/codex" },
        { name: "cursor", path: "/usr/local/bin/cursor" },
      ],
      tb_in_path: true,
      shell_path_entries: [
        "/opt/homebrew/bin",
        "/Users/opc/.local/bin",
        "/Users/opc/.cargo/bin",
        "/usr/local/bin",
        "/usr/bin",
      ],
    };
    setEnvReport(demoReport);
    return demoReport;
  }, [runtimeMode]);

  const installTbCli = useCallback(
    async (
      targetDir = "~/.local/bin",
    ): Promise<{ ok: boolean; path: string }> => {
      if (runtimeMode === "tauri") {
        return tauriInvoke<{ ok: boolean; path: string }>(
          "cmd_install_tb_cli",
          { target_dir: targetDir },
        );
      }
      await new Promise((r) => setTimeout(r, 280));
      setEnvReport((prev) =>
        prev ? { ...prev, tb_in_path: true } : prev,
      );
      return { ok: true, path: `${targetDir}/tb` };
    },
    [runtimeMode],
  );

  const toggleLanServer = useCallback(
    async (enable: boolean): Promise<LanStatus> => {
      if (runtimeMode === "tauri") {
        const res = await tauriInvoke<LanStatus>("cmd_toggle_lan_server", {
          enable,
        });
        setLanStatus(res);
        return res;
      }
      await new Promise((r) => setTimeout(r, 200));
      const next: LanStatus = enable
        ? {
            enabled: true,
            url: "http://192.168.1.23:54120/auth?token=sc_demo_256bit_readonly_token_9f8a7b6c5d4e",
            expires_at: Math.floor(Date.now() / 1000) + 120 * 60,
            qr_svg: null,
          }
        : { enabled: false, url: null, expires_at: null, qr_svg: null };
      setLanStatus(next);
      return next;
    },
    [runtimeMode],
  );

  const resolveAutoTodoSuggest = useCallback(
    async (suggestionId: string, accept: boolean) => {
      if (isReadOnly) return;

      const target = autoTodoSuggestions.find((s) => s.id === suggestionId);
      setAutoTodoSuggestions((prev) =>
        prev.filter((s) => s.id !== suggestionId),
      );

      if (runtimeMode === "tauri") {
        try {
          await tauriInvoke<TodoDocument | null>(
            "cmd_resolve_auto_todo_suggest",
            {
              suggestion_id: suggestionId,
              accept,
            },
          );
        } catch (err) {
          setError(err instanceof Error ? err.message : String(err));
        }
        return;
      }

      if (accept && target) {
        const newId = `t-${Math.random().toString(16).slice(2, 6)}`;
        mutateDemoTodos(
          (items) => [
            ...items,
            {
              id: newId,
              display_index: items.length + 1,
              priority: "P1",
              status: "doing",
              title: target.title,
              clean_text: target.title,
              tags: [target.agent === "claude_code" ? "claude" : target.agent],
              notes: [],
              repo_binding: target.repo_name
                ? { repo: target.repo_name, branch: target.branch }
                : null,
              commit_sha: null,
              carry_count: 0,
              triage_required: false,
              line_index: items.length + 10,
              block_end_line: items.length + 10,
              byte_start: 0,
              byte_end: 0,
              line_sha256: `demo-${newId}`,
            },
          ],
          newId,
        );
      }
    },
    [autoTodoSuggestions, isReadOnly, runtimeMode, mutateDemoTodos],
  );

  const agentConnectorsRef = useRef<AgentConnectionStatus[]>(agentConnectors);
  agentConnectorsRef.current = agentConnectors;

  const refreshAgentConnectors = useCallback(async (): Promise<
    AgentConnectionStatus[]
  > => {
    if (runtimeMode === "tauri") {
      const list = await tauriInvoke<AgentConnectionStatus[]>(
        "cmd_list_agent_connectors",
      );
      setAgentConnectors(list);
      return list;
    }
    return agentConnectorsRef.current;
  }, [runtimeMode]);

  const connectAgent = useCallback(
    async (agent: AgentKind): Promise<AgentConnectionStatus> => {
      if (runtimeMode === "tauri") {
        const updated = await tauriInvoke<AgentConnectionStatus>(
          "cmd_connect_agent",
          { agent },
        );
        setAgentConnectors((prev) =>
          prev.some((c) => c.agent === agent)
            ? prev.map((c) => (c.agent === agent ? updated : c))
            : [...prev, updated],
        );
        return updated;
      }
      await new Promise((r) => setTimeout(r, 260));
      const supportsHooks =
        agent !== "antigravity" && agent !== "dsh" && agent !== "opencode";
      const updated: AgentConnectionStatus = {
        agent,
        installed: true,
        cli_path:
          agent === "antigravity" || agent === "dsh"
            ? null
            : `/usr/local/bin/${agent}`,
        mcp_connected: true,
        hooks_connected: supportsHooks,
        status_detail: supportsHooks ? "MCP 与 Hooks 已就绪" : "MCP 已就绪",
      };
      setAgentConnectors((prev) =>
        prev.map((c) => (c.agent === agent ? updated : c)),
      );
      return updated;
    },
    [runtimeMode],
  );

  const disconnectAgent = useCallback(
    async (agent: AgentKind): Promise<AgentConnectionStatus> => {
      if (runtimeMode === "tauri") {
        const updated = await tauriInvoke<AgentConnectionStatus>(
          "cmd_disconnect_agent",
          { agent },
        );
        setAgentConnectors((prev) =>
          prev.some((c) => c.agent === agent)
            ? prev.map((c) => (c.agent === agent ? updated : c))
            : [...prev, updated],
        );
        return updated;
      }
      await new Promise((r) => setTimeout(r, 200));
      const updated: AgentConnectionStatus = {
        agent,
        installed: true,
        cli_path:
          agent === "antigravity" || agent === "dsh"
            ? null
            : `/usr/local/bin/${agent}`,
        mcp_connected: false,
        hooks_connected: false,
        status_detail: "已断开连接",
      };
      setAgentConnectors((prev) =>
        prev.map((c) => (c.agent === agent ? updated : c)),
      );
      return updated;
    },
    [runtimeMode],
  );

  const loadTodoDate = useCallback(
    async (date: string): Promise<TodoDocument | null> => {
      if (runtimeMode === "tauri") {
        try {
          const doc = await tauriInvoke<TodoDocument>("cmd_load_todo_date", {
            date,
          });
          viewedDateRef.current = doc.date;
          setSnapshot((prev) => ({
            ...prev,
            todo_doc: doc,
          }));
          return doc;
        } catch (err) {
          setError(err instanceof Error ? err.message : String(err));
          return null;
        }
      }

      // Demo fallback: cache current date doc and switch to requested date
      demoDateDocsRef.current.set(snapshot.todo_doc.date, snapshot.todo_doc);
      const cached = demoDateDocsRef.current.get(date);
      const nextDoc: TodoDocument = cached ?? {
        date,
        file_path: `~/Documents/PingTodoNotes/todo-${date}.md`,
        file_sha256: `demo-${date}`,
        counts: {
          p0_done: 0,
          p0_total: 0,
          doing: 0,
          pending: 0,
          done: 0,
          dropped: 0,
          triage_required: 0,
        },
        items: [],
      };
      viewedDateRef.current = nextDoc.date;
      setSnapshot((prev) => ({
        ...prev,
        todo_doc: nextDoc,
      }));
      return nextDoc;
    },
    [runtimeMode, snapshot.todo_doc],
  );

  const carryoverFromYesterday = useCallback(async (): Promise<TodoDocument | null> => {
    if (isReadOnly) return null;
    setCarryingOver(true);
    try {
      if (runtimeMode === "tauri") {
        const doc = await tauriInvoke<TodoDocument>(
          "cmd_carryover_from_yesterday",
        );
        viewedDateRef.current = doc.date;
        setSnapshot((prev) => ({
          ...prev,
          todo_doc: doc,
        }));
        setCarryoverCandidate(null);
        return doc;
      }
      return snapshot.todo_doc;
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      return null;
    } finally {
      setCarryingOver(false);
    }
  }, [isReadOnly, runtimeMode, snapshot.todo_doc]);

  const discoverLocalPaths = useCallback(async (): Promise<LocalPathDiscovery> => {
    if (runtimeMode === "tauri") {
      try {
        return await tauriInvoke<LocalPathDiscovery>("cmd_discover_local_paths");
      } catch {
        return { suggested_roots: [], suggested_notes_dirs: [] };
      }
    }
    return {
      suggested_roots: [
        { path: "~/code", repo_count: 4 },
        { path: "~/projects", repo_count: 2 },
      ],
      suggested_notes_dirs: ["~/Documents/PingTodoNotes"],
    };
  }, [runtimeMode]);

  const dismissError = useCallback(() => setError(null), []);

  return {
    runtimeMode,
    isReadOnly,
    loading,
    rescanning,
    carryingOver,
    error,
    snapshot,
    todayLogicalDate,
    carryoverCandidate,
    sortedWorktrees,
    verifySuggestions,
    autoTodoSuggestions,
    agentConnectors,
    flashingTodoId,
    handoffToast,
    dismissHandoffToast,
    config,
    lanStatus,
    envReport,
    showOnboarding,
    setShowOnboarding,
    loadTodoDate,
    carryoverFromYesterday,
    discoverLocalPaths,
    addTodo,
    toggleTodo,
    markTodoDoing,
    handoffTodoToAgent,
    resolveCarryover,
    acceptCommitSuggest,
    resolveAutoTodoSuggest,
    refreshAgentConnectors,
    connectAgent,
    disconnectAgent,
    promoteOpsAlert,
    resolveWaitingReview,
    focusWaitingReviewSession,
    openExternal,
    getWorktreeProgress,
    rescanWorktrees,
    generateShipLog,
    openCockpitWindow,
    hidePopoverWindow,
    setPopoverPinned,
    updateConfig,
    runEnvSelfCheck,
    installTbCli,
    toggleLanServer,
    dismissError,
  };
}
