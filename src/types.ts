/**
 * PingTodo TypeScript Domain Models & IPC Contracts.
 *
 * Strictly aligned 1:1 with `crates/sidecar-core/src/models.rs`
 * and PRD 3.1.3 / 3.2.1–3.2.5.
 */

// ---------------------------------------------------------------------------
// F1: Multi-Worktree Radar Models
// ---------------------------------------------------------------------------

export type SourceTool =
  | "main_worktree"
  | "claude_code"
  | "codex"
  | "vibe_kanban"
  | "grok_build"
  | "cursor"
  | "dsh"
  | "opencode"
  | "git_cli";

export type HealthLevel = "red" | "yellow" | "green";

export type OrphanReason =
  | "missing_worktree_dir"
  | "broken_gitdir_link"
  | "stale_agent_worktree";

export interface RepoWorktreeStatus {
  repo_id: string;
  repo_name: string;
  main_repo_path: string;
  worktree_path: string;
  source_tool: SourceTool;
  branch: string;
  is_detached: boolean;
  dirty_count: number;
  untracked_count: number;
  conflict_count: number;
  ahead: number;
  behind: number;
  has_upstream: boolean;
  is_orphan: boolean;
  orphan_reason: OrphanReason | null;
  head_sha: string;
  head_subject: string;
  last_activity_at: number;
  health_level: HealthLevel;
  linked_todo_ids: string[];
  probe_error: string | null;
}

export interface HealthSummary {
  red: number;
  yellow: number;
  green: number;
}

export interface WorktreeDiffEvent {
  upserted: RepoWorktreeStatus[];
  removed_paths: string[];
  summary: HealthSummary;
}

export interface SuggestedRoot {
  path: string;
  repo_count: number;
}

export interface LocalPathDiscovery {
  suggested_roots: SuggestedRoot[];
  suggested_notes_dirs: string[];
}

// ---------------------------------------------------------------------------
// F2: Lossless GFM Todo & Carryover Models
// ---------------------------------------------------------------------------

export type TodoStatus = "pending" | "doing" | "done" | "dropped";

export type TodoPriority = "P0" | "P1" | "P2";

export interface RepoBinding {
  repo: string;
  branch: string | null;
}

export interface TodoItem {
  id: string;
  display_index: number;
  priority: TodoPriority;
  status: TodoStatus;
  title: string;
  clean_text: string;
  tags: string[];
  notes: string[];
  repo_binding: RepoBinding | null;
  commit_sha: string | null;
  carry_count: number;
  triage_required: boolean;
  line_index: number;
  block_end_line: number;
  byte_start: number;
  byte_end: number;
  line_sha256: string;
  origin_agent?: AgentKind | null;
  origin_session_id?: string | null;
  origin_path?: string | null;
}

export interface TodoCounts {
  p0_done: number;
  p0_total: number;
  doing: number;
  pending: number;
  done: number;
  dropped: number;
  triage_required: number;
}

export interface TodoDocument {
  date: string;
  file_path: string;
  file_sha256: string;
  counts: TodoCounts;
  items: TodoItem[];
}

export type TodoUpdateSource = "cli" | "ui" | "external_editor" | "rollover";

export interface TodoUpdatedEvent {
  date: string;
  source: TodoUpdateSource;
  mutated_id: string | null;
  doc: TodoDocument;
}

export interface TodoVerifySuggestEvent {
  todo_id: string;
  todo_title: string;
  repo_name: string;
  branch: string;
  commit_sha: string;
  commit_subject: string;
  score: number;
}

export type CarryoverDecision =
  | { action: "split"; subtasks: string[] }
  | { action: "archive_icebox" }
  | { action: "drop" };

export interface CarryoverReport {
  target_date: string;
  source_date: string | null;
  created_new_file: boolean;
  carried_count: number;
  triage_required_ids: string[];
}

// ---------------------------------------------------------------------------
// F4: Ops Daily Alerts, Tray Pill, Ship Log & Environment Models
// ---------------------------------------------------------------------------

export type OpsAlertSeverity = "critical" | "warning";

export interface OpsAlertItem {
  alert_id: string;
  severity: OpsAlertSeverity;
  title: string;
  body: string;
  matched_repo: string | null;
  acknowledged: boolean;
}

export interface OpsAlertUpdatedEvent {
  alerts: OpsAlertItem[];
}

export type TrayState = "critical" | "warning" | "doing" | "healthy";

export interface TrayPillState {
  state: TrayState;
  label: string;
  tooltip: string;
}

export type ExternalTarget =
  | "antigravity"
  | "codex"
  | "claude_code"
  | "cursor"
  | "dsh"
  | "opencode"
  | "vscode"
  | "terminal"
  | "finder"
  | "open_file";

// ---------------------------------------------------------------------------
// Live Agent Activity & Worktree Progress Detail Models
// ---------------------------------------------------------------------------

export type AgentActivityStepKind = "prompt" | "tool" | "stop" | "commit";

export interface AgentActivityStep {
  timestamp: number;
  kind: AgentActivityStepKind;
  summary: string;
  tool_name: string | null;
  file_path: string | null;
}

export interface ActiveAgentSession {
  session_id: string;
  agent: AgentKind;
  agent_label: string;
  repo_name: string | null;
  branch: string | null;
  cwd: string;
  is_running: boolean;
  started_at: number;
  last_active_at: number;
  current_action: string;
  steps: AgentActivityStep[];
}

export interface AgentActivityUpdatedEvent {
  sessions: ActiveAgentSession[];
}

export interface ChangedFileEntry {
  status: string;
  path: string;
}

export interface RecentCommitEntry {
  sha: string;
  short_sha: string;
  timestamp: number;
  subject: string;
  insertions: number | null;
  deletions: number | null;
}

export interface WorktreeProgressDetail {
  worktree_path: string;
  repo_name: string;
  branch: string;
  source_tool: SourceTool;
  changed_files: ChangedFileEntry[];
  recent_commits: RecentCommitEntry[];
  active_sessions: ActiveAgentSession[];
  suggested_command: string | null;
  suggested_command_label: string | null;
}

// ---------------------------------------------------------------------------
// Waiting-on-You Delivery Review Queue Models
// ---------------------------------------------------------------------------

export type ReviewItemSource =
  | "antigravity_artifact"
  | "antigravity_conversation"
  | "claude_code_hook"
  | "codex_hook"
  | "codex_session"
  | "cursor_hook"
  | "dsh_session"
  | "opencode_session"
  | "opencode_hook";

export type ReviewWaitingKind = "needs_decision" | "has_blocker" | "completed";

export interface WaitingReviewItem {
  id: string;
  source: ReviewItemSource;
  agent_label: string;
  title: string;
  summary: string;
  waiting_kind?: ReviewWaitingKind;
  pending_blocker?: string | null;
  search_query?: string | null;
  target_path: string | null;
  repo_name: string | null;
  branch: string | null;
  finished_at: number;
  session_id?: string | null;
}

export interface WaitingReviewsUpdatedEvent {
  items: WaitingReviewItem[];
}

export interface DetectedTool {
  name: string;
  path: string;
}

export interface EnvSelfCheckReport {
  resolved_git_path: string | null;
  detected_agents: DetectedTool[];
  tb_in_path: boolean;
  shell_path_entries: string[];
}

export interface LanStatus {
  enabled: boolean;
  url: string | null;
  expires_at: number | null;
  qr_svg: string | null;
}

export interface ShipLogCommit {
  full_sha: string;
  short_sha: string;
  timestamp: number;
  subject: string;
  repo_name: string;
}

export interface ShipLogRepoGroup {
  repo_name: string;
  commits: ShipLogCommit[];
}

export interface ShipLogReport {
  date: string;
  window_start_ts: number;
  window_end_ts: number;
  repo_count: number;
  commit_count: number;
  completed_todos: number;
  repo_groups: ShipLogRepoGroup[];
  markdown: string;
  available_polish_clis: string[];
  polished_markdown: string | null;
}

export interface DashboardSnapshot {
  worktrees: RepoWorktreeStatus[];
  health_summary: HealthSummary;
  todo_doc: TodoDocument;
  ops_alerts: OpsAlertItem[];
  waiting_reviews: WaitingReviewItem[];
  active_sessions: ActiveAgentSession[];
  matched_sessions?: Record<string, MatchedOriginSession>;
  tray_pill: TrayPillState;
  demo_mode: boolean;
  git_available: boolean;
}

// ---------------------------------------------------------------------------
// Application Configuration (~/.pingtodo/config.json)
// ---------------------------------------------------------------------------

export interface WatcherConfig {
  enable_workspace_tier2: boolean;
  max_watched_dirs: number;
  max_dirs_per_repo: number;
}

export interface OpsDailyConfig {
  enabled: boolean;
}

export interface WebhookConfig {
  enabled: boolean;
  endpoint_url: string;
  device_id: string;
  auth_token: string | null;
  min_push_interval_sec: number;
  allow_blind_critical_ping: boolean;
}

// ---------------------------------------------------------------------------
// Zero-Friction Agent Connector & Auto-Todo Models
// ---------------------------------------------------------------------------

export type AgentKind =
  | "claude_code"
  | "codex"
  | "cursor"
  | "antigravity"
  | "dsh"
  | "opencode";

export interface AgentConnectionStatus {
  agent: AgentKind;
  installed: boolean;
  cli_path: string | null;
  mcp_connected: boolean;
  hooks_connected: boolean;
  status_detail: string;
}

export type AutoTodoMode = "auto" | "suggest" | "off";

export interface AutoTodoConfig {
  mode: AutoTodoMode;
  merge_window_minutes: number;
}

export interface AutoTodoSuggestion {
  id: string;
  title: string;
  repo_name: string | null;
  branch: string | null;
  agent: AgentKind;
  created_at: number;
  session_id?: string | null;
  origin_path?: string | null;
  summary_note?: string | null;
}

export type HandoffMode = "resume_origin" | "new_chat" | "cli_resume";

export interface MatchedOriginSession {
  agent: AgentKind;
  session_id: string;
  title: string;
  search_query: string;
  updated_at: number;
  match_reason: string;
  score: number;
}

export interface HandoffResult {
  agent: AgentKind;
  agent_label: string;
  resumed_session: boolean;
  copied_prompt: boolean;
  message: string;
  matched_session?: MatchedOriginSession | null;
  copied_search_query?: string | null;
}

export interface AppConfig {
  schema_version: number;
  scan_roots: string[];
  notes_dir: string | null;
  day_rollover_hour: number;
  max_scan_depth: number;
  stale_dirty_hours: number;
  stale_orphan_hours: number;
  global_shortcut: string;
  tray_icon_only: boolean;
  ignored_worktrees: string[];
  git_author_emails: string[];
  acknowledged_ops_alerts: string[];
  dismissed_review_ids: string[];
  preferred_open_target?: ExternalTarget | null;
  watcher: WatcherConfig;
  ops_daily: OpsDailyConfig;
  webhook: WebhookConfig;
  auto_todo: AutoTodoConfig;
  [extraKey: string]: unknown;
}

// ---------------------------------------------------------------------------
// Tauri IPC Command Argument Contracts (PRD 3.1.3)
// ---------------------------------------------------------------------------

export interface GetDashboardSnapshotArgs {
  date?: string | null;
  only_abnormal: boolean;
}

export type TodoMutationAction = "add" | "toggle" | "doing" | "edit" | "triage";

export interface MutateTodoArgs {
  action: TodoMutationAction;
  date?: string | null;
  todo_id?: string | null;
  title?: string | null;
  priority?: TodoPriority | null;
  tags?: string[] | null;
  repo_binding?: RepoBinding | null;
  expected_line_sha256?: string | null;
  decision?: CarryoverDecision | null;
}

export interface AcceptCommitSuggestArgs {
  todo_id: string;
  commit_sha: string;
  dismiss_only: boolean;
}

export interface PromoteOpsAlertArgs {
  alert_id: string;
  target_repo?: string | null;
  dismiss_only: boolean;
}

export interface ResolveWaitingReviewArgs {
  review_id: string;
  action: "dismiss" | "promote";
  priority?: TodoPriority | null;
}

export interface OpenExternalArgs {
  target: ExternalTarget;
  path: string;
}

export interface GenerateShipLogArgs {
  date: string;
  polish_cli?: "claude" | "codex" | null;
}

export interface RescanWorktreesArgs {
  force_full: boolean;
}

// ---------------------------------------------------------------------------
// Tauri Event Names
// ---------------------------------------------------------------------------

export const SIDECAR_EVENTS = {
  WORKTREE_DIFF: "pingtodo://worktree-diff",
  TODO_UPDATED: "pingtodo://todo-updated",
  TODO_VERIFY_SUGGEST: "pingtodo://todo-verify-suggest",
  OPS_ALERT_UPDATED: "pingtodo://ops-alert-updated",
  TRAY_PILL_STATE: "pingtodo://tray-pill-state",
  AUTO_TODO_SUGGEST: "pingtodo://auto-todo-suggest",
  WAITING_REVIEWS_UPDATED: "pingtodo://waiting-reviews-updated",
  AGENT_ACTIVITY_UPDATED: "pingtodo://agent-activity-updated",
} as const;

export type RuntimeMode = "tauri" | "lan" | "demo";
