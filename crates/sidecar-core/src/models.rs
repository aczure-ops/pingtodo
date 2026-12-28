//! Domain models and serialized JSON schemas shared across `sidecar-core`, `tb-cli`,
//! `src-tauri`, and the React frontend (PRD 3.2).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Current configuration schema version.
pub const CONFIG_SCHEMA_VERSION: u32 = 1;

/// Default logical day rollover hour (04:00 local time; valid range `0..=6`).
pub const DEFAULT_DAY_ROLLOVER_HOUR: u8 = 4;

/// Maximum valid logical day rollover hour (inclusive).
pub const MAX_DAY_ROLLOVER_HOUR: u8 = 6;

/// Default maximum directory scan depth for Git worktree discovery.
pub const DEFAULT_MAX_SCAN_DEPTH: u8 = 5;

/// Default idle threshold (hours) before a dirty worktree turns Red (R5).
pub const DEFAULT_STALE_DIRTY_HOURS: u32 = 24;

/// Default idle threshold (hours) before a hidden agent worktree is flagged stale (Y5).
pub const DEFAULT_STALE_ORPHAN_HOURS: u32 = 72;

// ---------------------------------------------------------------------------
// F1: Multi-Worktree Radar Models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum SourceTool {
    MainWorktree,
    ClaudeCode,
    Codex,
    VibeKanban,
    GrokBuild,
    Cursor,
    Dsh,
    #[serde(rename = "opencode")]
    OpenCode,
    GitCli,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum HealthLevel {
    /// Highest urgency (sort rank = 0).
    Red,
    /// Actionable warning (sort rank = 1).
    Yellow,
    /// Clean & synced (sort rank = 2).
    Green,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum OrphanReason {
    /// Main repo `.git/worktrees/<id>/gitdir` points to a deleted directory.
    MissingWorktreeDir,
    /// Worktree `.git` file points to missing main repo metadata.
    BrokenGitdirLink,
    /// Hidden agent worktree idle >= `stale_orphan_hours` (default 72h).
    StaleAgentWorktree,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepoWorktreeStatus {
    /// First 16 hex chars of SHA-256 of canonical common `.git` path.
    pub repo_id: String,
    /// Directory name of main repository.
    pub repo_name: String,
    /// Canonical absolute path of main repository root.
    pub main_repo_path: String,
    /// Canonical absolute path of this worktree (global unique key).
    pub worktree_path: String,
    /// Originating agent / tool classification.
    pub source_tool: SourceTool,
    /// Current branch name, `"(detached)"`, or `"(unborn)"`.
    pub branch: String,
    /// True if HEAD is detached.
    pub is_detached: bool,
    /// Staged + unstaged tracked modifications/deletions (capped at 9999).
    pub dirty_count: u32,
    /// Untracked file count (capped at 9999).
    pub untracked_count: u32,
    /// Unmerged conflict file count.
    pub conflict_count: u32,
    /// Commits ahead of upstream (0 if no upstream).
    pub ahead: u32,
    /// Commits behind upstream (0 if no upstream).
    pub behind: u32,
    /// Whether an upstream tracking branch is configured.
    pub has_upstream: bool,
    /// Whether this worktree is flagged as an orphan.
    pub is_orphan: bool,
    /// Specific orphan classification when `is_orphan` is true.
    pub orphan_reason: Option<OrphanReason>,
    /// 7..=12 char short HEAD SHA, or `""` for unborn repos.
    pub head_sha: String,
    /// Latest commit subject truncated safely to <= 140 Unicode scalar chars.
    pub head_subject: String,
    /// Latest activity Unix timestamp in seconds (UTC).
    pub last_activity_at: i64,
    /// Computed Red / Yellow / Green health level.
    pub health_level: HealthLevel,
    /// Active incomplete Todo IDs linked via `@repo/branch`.
    #[serde(default)]
    pub linked_todo_ids: Vec<String>,
    /// Diagnostic error code when probe failed or timed out.
    pub probe_error: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HealthSummary {
    pub red: u32,
    pub yellow: u32,
    pub green: u32,
}

impl HealthSummary {
    pub fn total(&self) -> u32 {
        self.red + self.yellow + self.green
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeDiffEvent {
    pub upserted: Vec<RepoWorktreeStatus>,
    pub removed_paths: Vec<String>,
    pub summary: HealthSummary,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SuggestedRoot {
    /// Display path using `~/` shorthand when under `$HOME`.
    pub path: String,
    /// Number of Git repositories discovered directly under this parent directory.
    pub repo_count: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalPathDiscovery {
    /// Real local parent directories containing Git repositories (sorted by repo count desc).
    pub suggested_roots: Vec<SuggestedRoot>,
    /// Real local directories already containing `todo-YYYY-MM-DD.md` files.
    pub suggested_notes_dirs: Vec<String>,
}

// ---------------------------------------------------------------------------
// F2: Lossless GFM Todo & Carryover Models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    /// `- [ ]`
    Pending,
    /// `- [~]` or `- [/]`
    Doing,
    /// `- [x]` or `- [X]`
    Done,
    /// `- [-]`
    Dropped,
}

#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
pub enum TodoPriority {
    P0,
    #[default]
    P1,
    P2,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepoBinding {
    pub repo: String,
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TodoItem {
    /// Persistent short ID (`t-8f3a`) or deterministic line fallback (`L12`) until written.
    pub id: String,
    /// 1-based display index for quick CLI reference (`tb doing 1`).
    pub display_index: u32,
    pub priority: TodoPriority,
    pub status: TodoStatus,
    /// Display title with trailing HTML metadata comment and commit pill stripped.
    pub title: String,
    /// Further cleaned semantic text without `#tag` or `@repo/branch` (for heuristic matching).
    pub clean_text: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Indented sub-note lines directly below the task line (leading list marker stripped).
    #[serde(default)]
    pub notes: Vec<String>,
    pub repo_binding: Option<RepoBinding>,
    pub commit_sha: Option<String>,
    pub carry_count: u8,
    /// True when `carry_count >= 3` and `status` is `Pending` or `Doing`.
    pub triage_required: bool,
    /// 0-based line index of the task line in the Markdown file.
    pub line_index: usize,
    /// 0-based inclusive end line index including indented sub-notes.
    pub block_end_line: usize,
    /// Start byte offset of the task line (excluding line ending).
    pub byte_start: usize,
    /// End byte offset of the task line (excluding line ending).
    pub byte_end: usize,
    /// SHA-256 hex digest of the raw task line bytes for optimistic concurrency checks.
    pub line_sha256: String,
    /// Optional originating coding agent (`agent:<slug>` in trailing HTML comment).
    #[serde(default)]
    pub origin_agent: Option<AgentKind>,
    /// Optional originating agent session ID (`session:<id>` in trailing HTML comment).
    #[serde(default)]
    pub origin_session_id: Option<String>,
    /// Optional originating file or directory path (`src:<path>` in trailing HTML comment).
    #[serde(default)]
    pub origin_path: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TodoCounts {
    pub p0_done: u32,
    pub p0_total: u32,
    pub doing: u32,
    pub pending: u32,
    pub done: u32,
    pub dropped: u32,
    pub triage_required: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TodoDocument {
    /// Logical date string (`YYYY-MM-DD`).
    pub date: String,
    /// Canonical path to `<notes_dir>/todo-YYYY-MM-DD.md`.
    pub file_path: String,
    /// Full file SHA-256 hex digest at parse time.
    pub file_sha256: String,
    pub counts: TodoCounts,
    pub items: Vec<TodoItem>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TodoUpdateSource {
    Cli,
    Ui,
    ExternalEditor,
    Rollover,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TodoUpdatedEvent {
    pub date: String,
    pub source: TodoUpdateSource,
    pub mutated_id: Option<String>,
    pub doc: TodoDocument,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TodoVerifySuggestEvent {
    pub todo_id: String,
    pub todo_title: String,
    pub repo_name: String,
    pub branch: String,
    pub commit_sha: String,
    pub commit_subject: String,
    pub score: u8,
}

/// Decision for a stale task (`carry_count >= 3`) in the 3-day triage state machine.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum CarryoverDecision {
    /// Split into 2..=5 smaller subtasks (`carry:0`), marking original `[-] ~~...~~ (已拆解)`.
    Split { subtasks: Vec<String> },
    /// Archive task + indented sub-notes to `<notes_dir>/icebox.md` and remove from today's file.
    ArchiveIcebox,
    /// Mark original task `[-] ~~...~~` with `triage:dropped`.
    Drop,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CarryoverReport {
    pub target_date: String,
    pub source_date: Option<String>,
    pub created_new_file: bool,
    pub carried_count: u32,
    pub triage_required_ids: Vec<String>,
}

// ---------------------------------------------------------------------------
// F4: Ops Daily Alerts, Tray Pill, Ship Log & Environment Models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum OpsAlertSeverity {
    Critical,
    Warning,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpsAlertItem {
    /// 12-char SHA-256 deduplication fingerprint.
    pub alert_id: String,
    pub severity: OpsAlertSeverity,
    /// Extracted alert title (<= 120 chars).
    pub title: String,
    /// Optional body lines from the GFM alert block.
    #[serde(default)]
    pub body: String,
    /// Optional matched repository name (`@repo` or `repo: <name>`).
    pub matched_repo: Option<String>,
    pub acknowledged: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpsAlertUpdatedEvent {
    pub alerts: Vec<OpsAlertItem>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum TrayState {
    Critical,
    Warning,
    Doing,
    #[default]
    Healthy,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrayPillState {
    pub state: TrayState,
    /// Compact menu bar label (<= 18 half-width equivalent columns on macOS).
    pub label: String,
    pub tooltip: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExternalTarget {
    Antigravity,
    Codex,
    ClaudeCode,
    Cursor,
    Dsh,
    #[serde(rename = "opencode")]
    OpenCode,
    Vscode,
    Terminal,
    Finder,
    OpenFile,
}

// ---------------------------------------------------------------------------
// Live Agent Activity & Worktree Progress Detail Models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum AgentActivityStepKind {
    Prompt,
    Tool,
    Stop,
    Commit,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentActivityStep {
    pub timestamp: i64,
    pub kind: AgentActivityStepKind,
    pub summary: String,
    pub tool_name: Option<String>,
    pub file_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActiveAgentSession {
    pub session_id: String,
    pub agent: AgentKind,
    pub agent_label: String,
    pub repo_name: Option<String>,
    pub branch: Option<String>,
    pub cwd: String,
    pub is_running: bool,
    pub started_at: i64,
    pub last_active_at: i64,
    pub current_action: String,
    #[serde(default)]
    pub steps: Vec<AgentActivityStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentActivityUpdatedEvent {
    pub sessions: Vec<ActiveAgentSession>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChangedFileEntry {
    pub status: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecentCommitEntry {
    pub sha: String,
    pub short_sha: String,
    pub timestamp: i64,
    pub subject: String,
    pub insertions: Option<u32>,
    pub deletions: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeProgressDetail {
    pub worktree_path: String,
    pub repo_name: String,
    pub branch: String,
    pub source_tool: SourceTool,
    #[serde(default)]
    pub changed_files: Vec<ChangedFileEntry>,
    #[serde(default)]
    pub recent_commits: Vec<RecentCommitEntry>,
    #[serde(default)]
    pub active_sessions: Vec<ActiveAgentSession>,
    pub suggested_command: Option<String>,
    pub suggested_command_label: Option<String>,
}

// ---------------------------------------------------------------------------
// Waiting-on-You Delivery Review Queue Models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ReviewItemSource {
    AntigravityArtifact,
    AntigravityConversation,
    ClaudeCodeHook,
    CodexHook,
    CodexSession,
    CursorHook,
    DshSession,
    #[serde(rename = "opencode_session")]
    OpenCodeSession,
    #[serde(rename = "opencode_hook")]
    OpenCodeHook,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ReviewWaitingKind {
    /// AI asked a question / offered options and is waiting for the user's decision ("等你拍板").
    NeedsDecision,
    /// AI hit a blocker / unfinished batch item needing human action ("有未完成项").
    HasBlocker,
    /// AI finished a deliverable / report / code task ("已完工").
    #[default]
    Completed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WaitingReviewItem {
    pub id: String,
    pub source: ReviewItemSource,
    pub agent_label: String,
    pub title: String,
    pub summary: String,
    #[serde(default)]
    pub waiting_kind: ReviewWaitingKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_blocker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_query: Option<String>,
    pub target_path: Option<String>,
    pub repo_name: Option<String>,
    pub branch: Option<String>,
    pub finished_at: i64,
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WaitingReviewsUpdatedEvent {
    pub items: Vec<WaitingReviewItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DetectedTool {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvSelfCheckReport {
    pub resolved_git_path: Option<String>,
    pub detected_agents: Vec<DetectedTool>,
    pub tb_in_path: bool,
    pub shell_path_entries: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LanStatus {
    pub enabled: bool,
    pub url: Option<String>,
    pub expires_at: Option<i64>,
    pub qr_svg: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShipLogCommit {
    pub full_sha: String,
    pub short_sha: String,
    pub timestamp: i64,
    pub subject: String,
    pub repo_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShipLogRepoGroup {
    pub repo_name: String,
    pub commits: Vec<ShipLogCommit>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShipLogReport {
    pub date: String,
    pub window_start_ts: i64,
    pub window_end_ts: i64,
    pub repo_count: u32,
    pub commit_count: u32,
    pub completed_todos: u32,
    pub repo_groups: Vec<ShipLogRepoGroup>,
    pub markdown: String,
    pub available_polish_clis: Vec<String>,
    pub polished_markdown: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DashboardSnapshot {
    pub worktrees: Vec<RepoWorktreeStatus>,
    pub health_summary: HealthSummary,
    pub todo_doc: TodoDocument,
    pub ops_alerts: Vec<OpsAlertItem>,
    #[serde(default)]
    pub waiting_reviews: Vec<WaitingReviewItem>,
    #[serde(default)]
    pub active_sessions: Vec<ActiveAgentSession>,
    #[serde(default)]
    pub matched_sessions: std::collections::HashMap<String, MatchedOriginSession>,
    pub tray_pill: TrayPillState,
    pub demo_mode: bool,
    pub git_available: bool,
}

// ---------------------------------------------------------------------------
// Application Configuration (~/.sidecar/config.json)
// ---------------------------------------------------------------------------

fn default_schema_version() -> u32 {
    CONFIG_SCHEMA_VERSION
}

fn default_day_rollover_hour() -> u8 {
    DEFAULT_DAY_ROLLOVER_HOUR
}

fn default_max_scan_depth() -> u8 {
    DEFAULT_MAX_SCAN_DEPTH
}

fn default_stale_dirty_hours() -> u32 {
    DEFAULT_STALE_DIRTY_HOURS
}

fn default_stale_orphan_hours() -> u32 {
    DEFAULT_STALE_ORPHAN_HOURS
}

fn default_global_shortcut() -> String {
    "Alt+Shift+T".to_string()
}

fn default_true() -> bool {
    true
}

fn default_min_push_interval_sec() -> u64 {
    15
}

fn default_max_watched_dirs() -> usize {
    4096
}

fn default_max_dirs_per_repo() -> usize {
    512
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatcherConfig {
    #[serde(default = "default_true")]
    pub enable_workspace_tier2: bool,
    #[serde(default = "default_max_watched_dirs")]
    pub max_watched_dirs: usize,
    #[serde(default = "default_max_dirs_per_repo")]
    pub max_dirs_per_repo: usize,
}

impl Default for WatcherConfig {
    fn default() -> Self {
        Self {
            enable_workspace_tier2: true,
            max_watched_dirs: default_max_watched_dirs(),
            max_dirs_per_repo: default_max_dirs_per_repo(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpsDailyConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for OpsDailyConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebhookConfig {
    /// Disabled by default (zero outbound network traffic).
    #[serde(default)]
    pub enabled: bool,
    /// Target HTTPS endpoint (or `http://127.0.0.1` / `http://localhost` for local testing).
    #[serde(default)]
    pub endpoint_url: String,
    /// Stable UUID identifying this device for HKDF salt & idempotency keys.
    #[serde(default)]
    pub device_id: String,
    /// Optional Bearer auth token for relay routing (physically separated from E2EE key).
    #[serde(default)]
    pub auth_token: Option<String>,
    /// Minimum seconds between outbound pushes (default 15, floor 5).
    #[serde(default = "default_min_push_interval_sec")]
    pub min_push_interval_sec: u64,
    /// Allow blind critical transition flag in outer envelope (default false).
    #[serde(default)]
    pub allow_blind_critical_ping: bool,
}

impl Default for WebhookConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint_url: String::new(),
            device_id: String::new(),
            auth_token: None,
            min_push_interval_sec: default_min_push_interval_sec(),
            allow_blind_critical_ping: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppConfig {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub scan_roots: Vec<PathBuf>,
    #[serde(default)]
    pub notes_dir: Option<PathBuf>,
    /// Logical day rollover hour (factory default `4`, valid range `0..=6`).
    /// Activity during `00:00..day_rollover_hour:00` belongs to the previous logical day.
    #[serde(default = "default_day_rollover_hour")]
    pub day_rollover_hour: u8,
    #[serde(default = "default_max_scan_depth")]
    pub max_scan_depth: u8,
    #[serde(default = "default_stale_dirty_hours")]
    pub stale_dirty_hours: u32,
    #[serde(default = "default_stale_orphan_hours")]
    pub stale_orphan_hours: u32,
    #[serde(default = "default_global_shortcut")]
    pub global_shortcut: String,
    #[serde(default)]
    pub tray_icon_only: bool,
    #[serde(default)]
    pub ignored_worktrees: Vec<String>,
    #[serde(default)]
    pub git_author_emails: Vec<String>,
    #[serde(default)]
    pub acknowledged_ops_alerts: Vec<String>,
    #[serde(default)]
    pub dismissed_review_ids: Vec<String>,
    #[serde(default)]
    pub preferred_open_target: Option<ExternalTarget>,
    #[serde(default)]
    pub watcher: WatcherConfig,
    #[serde(default)]
    pub ops_daily: OpsDailyConfig,
    #[serde(default)]
    pub webhook: WebhookConfig,
    #[serde(default)]
    pub auto_todo: AutoTodoConfig,
    /// Forward-compatible preservation of unknown keys from newer versions.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            scan_roots: Vec::new(),
            notes_dir: None,
            day_rollover_hour: DEFAULT_DAY_ROLLOVER_HOUR,
            max_scan_depth: DEFAULT_MAX_SCAN_DEPTH,
            stale_dirty_hours: DEFAULT_STALE_DIRTY_HOURS,
            stale_orphan_hours: DEFAULT_STALE_ORPHAN_HOURS,
            global_shortcut: default_global_shortcut(),
            tray_icon_only: false,
            ignored_worktrees: Vec::new(),
            git_author_emails: Vec::new(),
            acknowledged_ops_alerts: Vec::new(),
            dismissed_review_ids: Vec::new(),
            preferred_open_target: None,
            watcher: WatcherConfig::default(),
            ops_daily: OpsDailyConfig::default(),
            webhook: WebhookConfig::default(),
            auto_todo: AutoTodoConfig::default(),
            extra: BTreeMap::new(),
        }
    }
}

impl AppConfig {
    /// Validate and clamp/check `day_rollover_hour` against the PRD invariant `0..=6`.
    pub fn validate(&self) -> crate::Result<()> {
        if self.day_rollover_hour > MAX_DAY_ROLLOVER_HOUR {
            return Err(crate::SidecarError::InvalidArgs(format!(
                "day_rollover_hour must be within 0..={MAX_DAY_ROLLOVER_HOUR}, got {}",
                self.day_rollover_hour
            )));
        }
        if !(1..=8).contains(&self.max_scan_depth) {
            return Err(crate::SidecarError::InvalidArgs(format!(
                "max_scan_depth must be within 1..=8, got {}",
                self.max_scan_depth
            )));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// F5: E2EE Remote Snapshot Webhook Models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotWorktreeItem {
    pub repo_name: String,
    /// Relative worktree label with host home/root prefix stripped.
    pub worktree_label: String,
    pub source_tool: SourceTool,
    pub branch: String,
    pub is_detached: bool,
    pub dirty_count: u32,
    pub untracked_count: u32,
    pub conflict_count: u32,
    pub ahead: u32,
    pub behind: u32,
    pub is_orphan: bool,
    pub head_sha: String,
    pub head_subject: String,
    pub last_activity_at: i64,
    pub health_level: HealthLevel,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotTodoItem {
    pub id: String,
    pub priority: TodoPriority,
    pub status: TodoStatus,
    pub title: String,
    pub commit_sha: Option<String>,
    pub carry_count: u8,
    pub triage_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SidecarSnapshotPlaintext {
    pub schema_version: u32,
    pub generated_at: i64,
    pub date: String,
    pub tray_state: TrayState,
    pub health_summary: HealthSummary,
    pub worktrees: Vec<SnapshotWorktreeItem>,
    pub todos: Vec<SnapshotTodoItem>,
    pub active_ops_alerts_count: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WebhookCompression {
    None,
    Gzip,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EncryptedWebhookEnvelope {
    pub schema_version: u32,
    pub device_id: String,
    pub snapshot_seq: u64,
    pub generated_at: i64,
    /// Always `"aes-256-gcm"`.
    pub cipher: String,
    /// Always `"hkdf-sha256-v1"`.
    pub kdf: String,
    pub compression: WebhookCompression,
    pub has_critical_transition: bool,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

// ---------------------------------------------------------------------------
// Zero-Friction Agent Connector & Auto-Todo Models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    ClaudeCode,
    Codex,
    Cursor,
    Antigravity,
    Dsh,
    #[serde(rename = "opencode")]
    OpenCode,
}

impl AgentKind {
    /// Short CLI slug used by `tb hook --agent <slug>` and auto-todo tags.
    pub fn cli_slug(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::Antigravity => "antigravity",
            Self::Dsh => "dsh",
            Self::OpenCode => "opencode",
        }
    }

    /// Human-readable display name.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex CLI",
            Self::Cursor => "Cursor",
            Self::Antigravity => "Antigravity",
            Self::Dsh => "DSH",
            Self::OpenCode => "OpenCode",
        }
    }

    /// Parse from CLI flag or case-insensitive agent identifier.
    pub fn from_cli_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "claude" | "claude_code" | "claude-code" => Some(Self::ClaudeCode),
            "codex" | "codex_cli" | "codex-cli" => Some(Self::Codex),
            "cursor" => Some(Self::Cursor),
            "antigravity" | "agy" => Some(Self::Antigravity),
            "dsh" | "deepseek" | "deepseek-harness" | "deepseek_harness" => Some(Self::Dsh),
            "opencode" | "open_code" | "open-code" => Some(Self::OpenCode),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentConnectionStatus {
    pub agent: AgentKind,
    pub installed: bool,
    pub cli_path: Option<String>,
    pub mcp_connected: bool,
    pub hooks_connected: bool,
    pub status_detail: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum AutoTodoMode {
    #[default]
    Auto,
    Suggest,
    Off,
}

fn default_merge_window_minutes() -> u32 {
    45
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AutoTodoConfig {
    #[serde(default)]
    pub mode: AutoTodoMode,
    #[serde(default = "default_merge_window_minutes")]
    pub merge_window_minutes: u32,
}

impl Default for AutoTodoConfig {
    fn default() -> Self {
        Self {
            mode: AutoTodoMode::Auto,
            merge_window_minutes: default_merge_window_minutes(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum AgentHookEventKind {
    UserPromptSubmit,
    PostToolUse,
    Stop,
}

impl AgentHookEventKind {
    pub fn from_cli_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "prompt" | "user_prompt_submit" | "userpromptsubmit" | "beforesubmitprompt" => {
                Some(Self::UserPromptSubmit)
            }
            "tool" | "post_tool_use" | "posttooluse" | "afterfileedit" => Some(Self::PostToolUse),
            "stop" => Some(Self::Stop),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentHookPayload {
    pub agent: AgentKind,
    pub event: AgentHookEventKind,
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    pub prompt: Option<String>,
    pub tool_name: Option<String>,
    pub file_path: Option<String>,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AutoTodoSuggestion {
    pub id: String,
    pub title: String,
    pub repo_name: Option<String>,
    pub branch: Option<String>,
    pub agent: AgentKind,
    pub created_at: i64,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub origin_path: Option<String>,
    #[serde(default)]
    pub summary_note: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum HandoffMode {
    /// Default ("哪儿来的回哪儿去"): return to the matched origin session without blindly creating a new chat.
    #[default]
    ResumeOrigin,
    /// Explicitly start a brand-new conversation pre-filled with full Todo context.
    NewChat,
    /// Explicitly resume the origin session via terminal CLI (e.g. `agy --resume <id>`).
    CliResume,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MatchedOriginSession {
    pub agent: AgentKind,
    pub session_id: String,
    pub title: String,
    pub search_query: String,
    pub updated_at: i64,
    pub match_reason: String,
    pub score: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HandoffResult {
    pub agent: AgentKind,
    pub agent_label: String,
    pub resumed_session: bool,
    pub copied_prompt: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_session: Option<MatchedOriginSession>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copied_search_query: Option<String>,
}

// ---------------------------------------------------------------------------
// F3: Local IPC & CLI JSON-Line Protocol Models
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum IpcRequest {
    Ping,
    ListTodos {
        date: Option<String>,
        status: Option<TodoStatus>,
        priority: Option<TodoPriority>,
    },
    AddTodo {
        title: String,
        priority: TodoPriority,
        repo_binding: Option<RepoBinding>,
        tags: Vec<String>,
        date: Option<String>,
    },
    MarkDoing {
        id_or_index: String,
        repo_binding: Option<RepoBinding>,
        date: Option<String>,
    },
    MarkDone {
        id_or_index: String,
        commit_sha: Option<String>,
        note: Option<String>,
        date: Option<String>,
    },
    ShipLog {
        date: Option<String>,
        author: Option<String>,
    },
    LanControl {
        enable: Option<bool>,
        port: Option<u16>,
        ttl_minutes: Option<u32>,
    },
    GetSnapshot {
        only_abnormal: bool,
    },
    AgentHook(AgentHookPayload),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IpcMode {
    Ipc,
    DirectLock,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IpcErrorPayload {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IpcResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<IpcMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<IpcErrorPayload>,
}

impl IpcResponse {
    pub fn success(mode: IpcMode, data: Value) -> Self {
        Self {
            ok: true,
            mode: Some(mode),
            data: Some(data),
            error: None,
        }
    }

    pub fn from_error(err: &crate::SidecarError) -> Self {
        Self {
            ok: false,
            mode: None,
            data: None,
            error: Some(IpcErrorPayload {
                code: err.error_code().to_string(),
                message: err.to_string(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_config_defaults_match_prd() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.schema_version, 1);
        assert_eq!(cfg.day_rollover_hour, 4);
        assert!(cfg.validate().is_ok());
        assert!(!cfg.webhook.enabled);
        assert!(cfg.watcher.enable_workspace_tier2);
        assert_eq!(cfg.watcher.max_watched_dirs, 4096);
    }

    #[test]
    fn app_config_rejects_invalid_rollover_hour() {
        let cfg = AppConfig {
            day_rollover_hour: 7,
            ..AppConfig::default()
        };
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn app_config_is_backward_compatible_without_auto_todo_field() {
        let legacy_json = r#"{"schema_version":1,"day_rollover_hour":4}"#;
        let cfg: AppConfig = serde_json::from_str(legacy_json).expect("legacy config deserializes");
        assert_eq!(cfg.auto_todo.mode, AutoTodoMode::Auto);
        assert_eq!(cfg.auto_todo.merge_window_minutes, 45);
        assert!(cfg.dismissed_review_ids.is_empty());
        assert_eq!(cfg.preferred_open_target, None);
    }

    #[test]
    fn external_target_and_activity_models_roundtrip_json() {
        for target in [
            ExternalTarget::Antigravity,
            ExternalTarget::Codex,
            ExternalTarget::ClaudeCode,
            ExternalTarget::Cursor,
            ExternalTarget::Vscode,
            ExternalTarget::Terminal,
            ExternalTarget::Finder,
            ExternalTarget::OpenFile,
        ] {
            let encoded = serde_json::to_string(&target).expect("serialize target");
            let decoded: ExternalTarget = serde_json::from_str(&encoded).expect("deserialize");
            assert_eq!(decoded, target);
        }

        let session = ActiveAgentSession {
            session_id: "sess-1".to_string(),
            agent: AgentKind::ClaudeCode,
            agent_label: "Claude Code".to_string(),
            repo_name: Some("sidecar-cockpit".to_string()),
            branch: Some("main".to_string()),
            cwd: "/tmp/sidecar-cockpit".to_string(),
            is_running: true,
            started_at: 1_700_000_000,
            last_active_at: 1_700_000_060,
            current_action: "编辑 ProgressDrawer.tsx".to_string(),
            steps: vec![AgentActivityStep {
                timestamp: 1_700_000_060,
                kind: AgentActivityStepKind::Tool,
                summary: "编辑 ProgressDrawer.tsx".to_string(),
                tool_name: Some("Edit".to_string()),
                file_path: Some("/tmp/sidecar-cockpit/src/components/ProgressDrawer.tsx".into()),
            }],
        };
        let encoded = serde_json::to_string(&session).expect("serialize session");
        let decoded: ActiveAgentSession = serde_json::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded, session);
    }

    #[test]
    fn ipc_request_agent_hook_roundtrips_json() {
        let req = IpcRequest::AgentHook(AgentHookPayload {
            agent: AgentKind::ClaudeCode,
            event: AgentHookEventKind::PostToolUse,
            session_id: Some("s1".to_string()),
            cwd: Some("/tmp/repo".to_string()),
            prompt: None,
            tool_name: Some("Edit".to_string()),
            file_path: Some("/tmp/repo/a.rs".to_string()),
            timestamp: 1_700_000_000,
        });
        let encoded = serde_json::to_string(&req).expect("serialize");
        assert!(encoded.contains(r#""op":"agent_hook""#));
        let decoded: IpcRequest = serde_json::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded, req);
    }
}
