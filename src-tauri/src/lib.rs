//! PingTodo cross-platform (macOS & Windows) desktop host & local daemon runtime.
//!
//! Manages global [`AppState`], macOS `ActivationPolicy::Accessory` menu bar residency,
//! Windows system tray residency, background Worktree cold scan + two-tier [`SidecarWatcher`]
//! event consumption, local [`UnixIpcServer`] (`0600` Unix Domain Socket on Unix; authenticated
//! loopback TCP + `ipc-endpoint.json` on Windows) for `pingtodo` CLI real-time sync,
//! `todo-YYYY-MM-DD.md` / `ops-daily.md` live broadcasting, and graceful exit cleanup.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use chrono::{Local, NaiveDate};
use serde_json::json;
use sidecar_core::agent_connector;
use sidecar_core::auto_todo::{extract_clean_title, is_write_tool, AutoTodoAction, AutoTodoEngine};
use sidecar_core::carryover::rollover_if_needed;
use sidecar_core::demo_sandbox::DemoSandbox;
use sidecar_core::env_resolver::MacOsEnvResolver;
use sidecar_core::git_probe::{
    current_unix_ts, filter_worktrees, sort_worktrees, suggest_todo_verification, GitProbeEngine,
    ProbeConfig, WorktreeStateCache, ERR_CODE_GIT_PROBE_TIMEOUT,
};
#[cfg(any(unix, windows))]
use sidecar_core::ipc_protocol::UnixIpcServer;
use sidecar_core::markdown_patch::{
    logical_date_now, parse_logical_date_str, parse_todo_markdown, sha256_hex, AddTodoRequest,
    PatchTodoRequest, SelfWriteHashGuard, TodoStore,
};
use sidecar_core::ops_reader::read_ops_daily;
use sidecar_core::review_queue::{
    create_demo_waiting_reviews, merge_waiting_reviews, review_sources_fingerprint,
    scan_waiting_reviews, sha256_prefix_12, truncate_chars, DEFAULT_REVIEW_LIMIT,
    DEFAULT_REVIEW_MAX_AGE_HOURS, MAX_REVIEW_SUMMARY_CHARS, MAX_REVIEW_TITLE_CHARS,
};
use sidecar_core::scanner::{scan_roots, DiscoveredWorktree};
use sidecar_core::session_matcher::{
    match_single_todo_to_session, match_todos_to_sessions, scan_local_sessions_for_agents,
    LocalSessionRecord,
};
use sidecar_core::ship_log::{generate_ship_log, ShipLogOptions};
use sidecar_core::snapshot_webhook::WebhookPublisher;
use sidecar_core::watcher::{SidecarWatcher, WatchEvent};
use sidecar_core::{
    ActiveAgentSession, AgentActivityStep, AgentActivityStepKind, AgentActivityUpdatedEvent,
    AgentHookEventKind, AgentHookPayload, AgentKind, AppConfig, AutoTodoSuggestion, BrandConfig,
    DashboardSnapshot, EnvResolver, EnvSelfCheckReport, HealthSummary, IpcMode, IpcRequest,
    IpcResponse, MatchedOriginSession, OpsAlertItem, OpsAlertSeverity, OpsAlertUpdatedEvent,
    RepoBinding, Result, ReviewItemSource, SidecarError, TodoDocument, TodoPriority, TodoStatus,
    TodoUpdateSource, TodoUpdatedEvent, TrayPillState, TrayState, WaitingReviewItem,
    WaitingReviewsUpdatedEvent, WorktreeDiffEvent,
};
use tauri::{AppHandle, Emitter, Manager, RunEvent};
use tokio::sync::{broadcast, watch};

use crate::lan_server::{LanServerHandle, LanSseEvent};

pub mod commands;
pub mod lan_server;
pub mod tray;
pub mod windows;

/// Event names emitted to Tauri WebViews (strictly matching `src/types.ts` `SIDECAR_EVENTS`).
pub const EVT_WORKTREE_DIFF: &str = "pingtodo://worktree-diff";
pub const EVT_TODO_UPDATED: &str = "pingtodo://todo-updated";
pub const EVT_TODO_VERIFY_SUGGEST: &str = "pingtodo://todo-verify-suggest";
pub const EVT_OPS_ALERT_UPDATED: &str = "pingtodo://ops-alert-updated";
pub const EVT_TRAY_PILL_STATE: &str = "pingtodo://tray-pill-state";
pub const EVT_AUTO_TODO_SUGGEST: &str = "pingtodo://auto-todo-suggest";
pub const EVT_WAITING_REVIEWS_UPDATED: &str = "pingtodo://waiting-reviews-updated";
pub const EVT_AGENT_ACTIVITY_UPDATED: &str = "pingtodo://agent-activity-updated";

/// Sessions with no hook activity for >= 15 minutes are automatically treated as not running.
const ACTIVE_SESSION_RUNNING_TIMEOUT_SECS: i64 = 15 * 60;
/// Retain recent agent activity sessions for the last 2 hours.
const ACTIVE_SESSION_RETENTION_SECS: i64 = 2 * 3600;
/// Maximum timeline steps retained per active agent session.
const ACTIVE_SESSION_MAX_STEPS: usize = 8;
/// Maximum recent sessions returned in `DashboardSnapshot`.
const ACTIVE_SESSION_MAX_SNAPSHOT_COUNT: usize = 10;

/// In-memory tracker for active agent hook sessions so `Stop` can synthesize a
/// clean [`WaitingReviewItem`] when real edits occurred.
#[derive(Debug, Clone)]
struct HookSessionTracker {
    raw_session_id: Option<String>,
    title: Option<String>,
    cwd: Option<String>,
    last_file_path: Option<String>,
    repo_name: Option<String>,
    branch: Option<String>,
    edited_files: Vec<String>,
    has_file_writes: bool,
    updated_at: i64,
}

/// Shared application state managed by Tauri.
pub struct AppState {
    pub config: Arc<RwLock<AppConfig>>,
    pub config_path: RwLock<PathBuf>,
    pub notes_dir: RwLock<PathBuf>,
    pub worktree_cache: WorktreeStateCache,
    pub discovered_worktrees: RwLock<HashMap<PathBuf, DiscoveredWorktree>>,
    pub probe_engine: RwLock<GitProbeEngine>,
    pub todo_write_lock: Mutex<()>,
    pub hash_guard: Arc<SelfWriteHashGuard>,
    pub watcher: Mutex<Option<SidecarWatcher>>,
    pub webhook_publisher: tokio::sync::Mutex<Option<WebhookPublisher>>,
    pub lan_server: tokio::sync::Mutex<LanServerHandle>,
    pub lan_events_tx: broadcast::Sender<LanSseEvent>,
    pub env_report: RwLock<EnvSelfCheckReport>,
    pub demo_mode: AtomicBool,
    pub demo_sandbox: Mutex<Option<DemoSandbox>>,
    pub popover_pinned: AtomicBool,
    pub ipc_shutdown_tx: Mutex<Option<watch::Sender<bool>>>,
    pub socket_path: RwLock<PathBuf>,
    pub last_head_shas: RwLock<HashMap<PathBuf, String>>,
    pub active_ops_alerts: RwLock<Vec<OpsAlertItem>>,
    pub hook_reviews: RwLock<Vec<WaitingReviewItem>>,
    pub active_sessions: RwLock<HashMap<String, ActiveAgentSession>>,
    hook_sessions: Mutex<HashMap<String, HookSessionTracker>>,
    pub last_review_fingerprint: RwLock<u64>,
    pub auto_todo_engine: Mutex<AutoTodoEngine>,
    pub auto_todo_suggestions: RwLock<Vec<AutoTodoSuggestion>>,
    local_sessions_cache: RwLock<(i64, Vec<LocalSessionRecord>)>,
}

impl AppState {
    /// Initialize [`AppState`] from `~/.pingtodo/config.json` (auto-migrating from legacy
    /// `~/.sidecar/config.json` when present) or an isolated `--demo` sandbox.
    pub fn initialize(demo_mode: bool) -> Result<Arc<Self>> {
        let env_report = MacOsEnvResolver::new().self_check();
        let home_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));

        let (config, config_path, notes_dir, socket_path, demo_sandbox) = if demo_mode {
            let sandbox = DemoSandbox::create(None)?;
            let cfg = sandbox.config.clone();
            let cfg_path = sandbox.config_path.clone();
            let nd = sandbox.notes_dir.clone();
            let sock = sandbox.socket_path.clone();
            (cfg, cfg_path, nd, sock, Some(sandbox))
        } else {
            migrate_legacy_sidecar_config_if_needed(&home_dir);
            let cfg_path = BrandConfig::config_path(&home_dir);
            let cfg = load_or_default_config(&cfg_path);
            let nd = resolve_notes_dir(&cfg, &home_dir);
            let sock = BrandConfig::unix_socket_path(&home_dir);
            (cfg, cfg_path, nd, sock, None)
        };

        let _ = fs::create_dir_all(&notes_dir);

        let git_bin = env_report
            .resolved_git_path
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("git"));

        let probe_engine = GitProbeEngine::new(ProbeConfig {
            git_binary: git_bin,
            timeout: Duration::from_millis(3000),
            stale_dirty_hours: config.stale_dirty_hours,
            stale_orphan_hours: config.stale_orphan_hours,
        });

        let hash_guard = Arc::new(SelfWriteHashGuard::default());

        // Perform idempotent morning logical-day rollover on startup.
        let _ = rollover_if_needed(
            &notes_dir,
            Local::now(),
            config.day_rollover_hour,
            &HashSet::new(),
            Some(Arc::clone(&hash_guard)),
        );

        let initial_alerts = if config.ops_daily.enabled {
            read_ops_daily(&notes_dir, &config.acknowledged_ops_alerts)
        } else {
            Vec::new()
        };

        let webhook_publisher = WebhookPublisher::new().ok();
        let (lan_events_tx, _) = broadcast::channel(128);

        let auto_todo_engine = AutoTodoEngine::new(config.auto_todo.clone());
        let initial_review_fp = if demo_mode {
            0
        } else {
            review_sources_fingerprint(&home_dir)
        };

        Ok(Arc::new(Self {
            config: Arc::new(RwLock::new(config)),
            config_path: RwLock::new(config_path),
            notes_dir: RwLock::new(notes_dir),
            worktree_cache: WorktreeStateCache::new(),
            discovered_worktrees: RwLock::new(HashMap::new()),
            probe_engine: RwLock::new(probe_engine),
            todo_write_lock: Mutex::new(()),
            hash_guard,
            watcher: Mutex::new(None),
            webhook_publisher: tokio::sync::Mutex::new(webhook_publisher),
            lan_server: tokio::sync::Mutex::new(LanServerHandle::new()),
            lan_events_tx,
            env_report: RwLock::new(env_report),
            demo_mode: AtomicBool::new(demo_mode),
            demo_sandbox: Mutex::new(demo_sandbox),
            popover_pinned: AtomicBool::new(false),
            ipc_shutdown_tx: Mutex::new(None),
            socket_path: RwLock::new(socket_path),
            last_head_shas: RwLock::new(HashMap::new()),
            active_ops_alerts: RwLock::new(initial_alerts),
            hook_reviews: RwLock::new(Vec::new()),
            active_sessions: RwLock::new(HashMap::new()),
            hook_sessions: Mutex::new(HashMap::new()),
            last_review_fingerprint: RwLock::new(initial_review_fp),
            auto_todo_engine: Mutex::new(auto_todo_engine),
            auto_todo_suggestions: RwLock::new(Vec::new()),
            local_sessions_cache: RwLock::new((0, Vec::new())),
        }))
    }

    pub fn effective_notes_dir(&self) -> PathBuf {
        self.notes_dir
            .read()
            .map(|p| p.clone())
            .unwrap_or_else(|_| PathBuf::from("."))
    }

    pub fn todo_store(&self) -> TodoStore {
        TodoStore::with_hash_guard(self.effective_notes_dir(), Arc::clone(&self.hash_guard))
    }

    pub fn current_logical_date(&self) -> NaiveDate {
        let rollover_hour = self
            .config
            .read()
            .map(|c| c.day_rollover_hour)
            .unwrap_or(sidecar_core::DEFAULT_DAY_ROLLOVER_HOUR);
        logical_date_now(rollover_hour)
    }

    /// Build a complete [`DashboardSnapshot`] for the UI or LAN read-only endpoint.
    pub fn build_dashboard_snapshot(
        &self,
        date: Option<NaiveDate>,
        only_abnormal: bool,
    ) -> Result<DashboardSnapshot> {
        let cfg = self
            .config
            .read()
            .map(|c| c.clone())
            .map_err(|e| SidecarError::Internal(format!("config read lock: {e}")))?;

        let target_date = date.unwrap_or_else(|| logical_date_now(cfg.day_rollover_hour));
        let todo_doc = self.todo_store().read_document(target_date)?;

        self.worktree_cache.refresh_todo_links(&todo_doc.items);
        let raw_worktrees = self.worktree_cache.snapshot();
        let health_summary = self.worktree_cache.summary();

        let doing_ids: HashSet<String> = todo_doc
            .items
            .iter()
            .filter(|t| t.status == TodoStatus::Doing)
            .map(|t| t.id.clone())
            .collect();

        let mut worktrees = filter_worktrees(&raw_worktrees, only_abnormal, &cfg.ignored_worktrees);
        sort_worktrees(&mut worktrees, &doing_ids);

        let ops_alerts = self
            .active_ops_alerts
            .read()
            .map(|a| a.clone())
            .unwrap_or_default();

        let waiting_reviews = self.collect_waiting_reviews();
        let active_sessions = self.collect_active_sessions();
        let matched_sessions = self.match_todo_origins(&todo_doc.items, &todo_doc.date);
        let tray_pill = compute_tray_pill(health_summary, &todo_doc, &ops_alerts);
        let git_available = self
            .env_report
            .read()
            .map(|r| r.resolved_git_path.is_some())
            .unwrap_or(true);

        Ok(DashboardSnapshot {
            worktrees,
            health_summary,
            todo_doc,
            ops_alerts,
            waiting_reviews,
            active_sessions,
            matched_sessions,
            tray_pill,
            demo_mode: self.demo_mode.load(Ordering::Relaxed),
            git_available,
        })
    }

    /// Cached (30s TTL) read-only scan of local historical sessions strictly scoped to
    /// the user's connected Agents (falls back to all agents only if none are connected).
    pub fn cached_local_sessions(&self) -> Vec<LocalSessionRecord> {
        if self.demo_mode.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let now = current_unix_ts();
        if let Ok(guard) = self.local_sessions_cache.read() {
            if now.saturating_sub(guard.0) < 30 && !guard.1.is_empty() {
                return guard.1.clone();
            }
        }
        let home_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let env_report = self
            .env_report
            .read()
            .map(|r| r.clone())
            .unwrap_or_else(|_| MacOsEnvResolver::new().self_check());
        let connectors = agent_connector::detect_all_agents(&env_report, &home_dir);
        let connected_agents: Vec<AgentKind> = connectors
            .iter()
            .filter(|c| c.mcp_connected || c.hooks_connected)
            .map(|c| c.agent)
            .collect();
        let target_agents: Vec<AgentKind> = if connected_agents.is_empty() {
            vec![
                AgentKind::Antigravity,
                AgentKind::Codex,
                AgentKind::ClaudeCode,
                AgentKind::Dsh,
                AgentKind::OpenCode,
            ]
        } else {
            connected_agents
        };
        let scanned = scan_local_sessions_for_agents(&home_dir, &target_agents);
        if let Ok(mut guard) = self.local_sessions_cache.write() {
            *guard = (now, scanned.clone());
        }
        scanned
    }

    /// Force refresh of the cached local historical sessions on next lookup.
    pub fn invalidate_local_sessions_cache(&self) {
        if let Ok(mut guard) = self.local_sessions_cache.write() {
            *guard = (0, Vec::new());
        }
    }

    /// Automatically trace each Todo item back to its originating local Agent conversation.
    pub fn match_todo_origins(
        &self,
        items: &[sidecar_core::TodoItem],
        date_str: &str,
    ) -> HashMap<String, MatchedOriginSession> {
        let sessions = self.cached_local_sessions();
        let todo_fname = format!("todo-{date_str}.md");
        let ops_fname = format!("{date_str}.md");
        match_todos_to_sessions(
            items,
            Some(&todo_fname),
            Some(&ops_fname),
            &sessions,
            current_unix_ts(),
        )
    }

    /// Automatically trace a single Todo item back to its originating local Agent conversation.
    pub fn match_single_todo_origin(
        &self,
        item: &sidecar_core::TodoItem,
        date_str: &str,
    ) -> Option<MatchedOriginSession> {
        let sessions = self.cached_local_sessions();
        let todo_fname = format!("todo-{date_str}.md");
        let ops_fname = format!("{date_str}.md");
        match_single_todo_to_session(
            item,
            Some(&todo_fname),
            Some(&ops_fname),
            &sessions,
            current_unix_ts(),
        )
    }

    /// Collect recent agent activity sessions within the last 2 hours, sorted by
    /// `last_active_at` descending (up to 10 items), automatically marking sessions
    /// idle for > 15 minutes as not running.
    pub fn collect_active_sessions(&self) -> Vec<ActiveAgentSession> {
        let now_ts = current_unix_ts();
        let mut sessions: Vec<ActiveAgentSession> = self
            .active_sessions
            .read()
            .map(|map| {
                map.values()
                    .filter(|s| {
                        now_ts.saturating_sub(s.last_active_at) <= ACTIVE_SESSION_RETENTION_SECS
                    })
                    .cloned()
                    .map(|mut s| {
                        if s.is_running
                            && now_ts.saturating_sub(s.last_active_at)
                                > ACTIVE_SESSION_RUNNING_TIMEOUT_SECS
                        {
                            s.is_running = false;
                        }
                        s
                    })
                    .collect()
            })
            .unwrap_or_default();

        if sessions.is_empty() && self.demo_mode.load(Ordering::Relaxed) {
            sessions = create_demo_active_sessions(now_ts, &self.worktree_cache.snapshot());
        }

        sessions.sort_by(|a, b| {
            b.last_active_at
                .cmp(&a.last_active_at)
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        sessions.truncate(ACTIVE_SESSION_MAX_SNAPSHOT_COUNT);
        sessions
    }

    /// Broadcast the latest `active_sessions` list to UI & LAN SSE subscribers.
    pub fn broadcast_agent_activity(&self, app: &AppHandle) -> Vec<ActiveAgentSession> {
        let sessions = self.collect_active_sessions();
        let evt = AgentActivityUpdatedEvent {
            sessions: sessions.clone(),
        };
        let _ = app.emit(EVT_AGENT_ACTIVITY_UPDATED, &evt);
        let _ = self
            .lan_events_tx
            .send(LanSseEvent::AgentActivityUpdated(evt));
        sessions
    }

    /// Record a commit event onto any recently active session matching `(repo_name, branch)`.
    fn record_commit_activity(
        &self,
        app: &AppHandle,
        repo_name: &str,
        branch: &str,
        short_sha: &str,
        subject: &str,
        now_ts: i64,
    ) {
        let summary = if subject.trim().is_empty() {
            format!("已提交 {short_sha}")
        } else {
            format!("提交 {short_sha}：{}", truncate_chars(subject.trim(), 40))
        };
        let mut updated = false;
        if let Ok(mut map) = self.active_sessions.write() {
            for session in map.values_mut() {
                let repo_match = session
                    .repo_name
                    .as_deref()
                    .is_some_and(|r| r.eq_ignore_ascii_case(repo_name));
                let branch_match = session.branch.as_deref().is_none_or(|b| b == branch);
                let recent = now_ts.saturating_sub(session.last_active_at)
                    <= ACTIVE_SESSION_RUNNING_TIMEOUT_SECS;
                if repo_match && branch_match && recent {
                    session.last_active_at = now_ts;
                    session.current_action = summary.clone();
                    session.steps.push(AgentActivityStep {
                        timestamp: now_ts,
                        kind: AgentActivityStepKind::Commit,
                        summary: summary.clone(),
                        tool_name: None,
                        file_path: None,
                    });
                    if session.steps.len() > ACTIVE_SESSION_MAX_STEPS {
                        let excess = session.steps.len() - ACTIVE_SESSION_MAX_STEPS;
                        session.steps.drain(0..excess);
                    }
                    updated = true;
                }
            }
        }
        if updated {
            self.broadcast_agent_activity(app);
        }
    }

    /// Scan and merge filesystem-based + real-time hook deliverables waiting for user review.
    pub fn collect_waiting_reviews(&self) -> Vec<WaitingReviewItem> {
        let dismissed_ids = self
            .config
            .read()
            .map(|c| c.dismissed_review_ids.clone())
            .unwrap_or_default();
        let hook_items = self
            .hook_reviews
            .read()
            .map(|h| h.clone())
            .unwrap_or_default();

        let now_ts = current_unix_ts();
        let scanned = if self.demo_mode.load(Ordering::Relaxed) {
            let demo_md = self.effective_notes_dir().join("transit_check_preview.md");
            let demo_path = if demo_md.is_file() {
                Some(demo_md.as_path())
            } else {
                None
            };
            create_demo_waiting_reviews(now_ts, demo_path)
        } else {
            let home_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
            scan_waiting_reviews(
                &home_dir,
                now_ts,
                DEFAULT_REVIEW_MAX_AGE_HOURS,
                &dismissed_ids,
            )
        };

        merge_waiting_reviews(scanned, &hook_items, &dismissed_ids, DEFAULT_REVIEW_LIMIT)
    }

    /// Recompute and broadcast the latest `waiting_reviews` list to UI & LAN SSE subscribers.
    pub fn broadcast_waiting_reviews(&self, app: &AppHandle) -> Vec<WaitingReviewItem> {
        let items = self.collect_waiting_reviews();
        self.emit_waiting_reviews_event(app, items.clone());
        items
    }

    pub fn emit_waiting_reviews_event(&self, app: &AppHandle, items: Vec<WaitingReviewItem>) {
        let evt = WaitingReviewsUpdatedEvent { items };
        let _ = app.emit(EVT_WAITING_REVIEWS_UPDATED, &evt);
        let _ = self
            .lan_events_tx
            .send(LanSseEvent::WaitingReviewsUpdated(evt));
    }

    /// Perform a full cold scan of all configured `scan_roots`, probe every discovered worktree,
    /// reconcile [`WorktreeStateCache`], register [`SidecarWatcher`] watches, and emit diffs.
    pub async fn full_rescan_worktrees(&self, app: &AppHandle) -> Result<WorktreeDiffEvent> {
        let (roots, max_depth, stale_dirty, stale_orphan) = {
            let cfg = self
                .config
                .read()
                .map_err(|e| SidecarError::Internal(format!("config read lock: {e}")))?;
            let expanded_roots: Vec<PathBuf> = cfg
                .scan_roots
                .iter()
                .map(|p| expand_tilde_path(&p.to_string_lossy()))
                .collect();
            (
                expanded_roots,
                cfg.max_scan_depth,
                cfg.stale_dirty_hours,
                cfg.stale_orphan_hours,
            )
        };

        let git_bin = self
            .env_report
            .read()
            .ok()
            .and_then(|r| r.resolved_git_path.as_ref().map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("git"));

        let engine = GitProbeEngine::new(ProbeConfig {
            git_binary: git_bin,
            timeout: Duration::from_millis(3000),
            stale_dirty_hours: stale_dirty,
            stale_orphan_hours: stale_orphan,
        });
        if let Ok(mut guard) = self.probe_engine.write() {
            *guard = engine.clone();
        }

        let discovered = tokio::task::spawn_blocking(move || scan_roots(&roots, max_depth))
            .await
            .map_err(|e| SidecarError::Internal(format!("scan_roots join error: {e}")))?;

        // Update discovered map and register watcher handles.
        {
            if let Ok(mut map) = self.discovered_worktrees.write() {
                map.clear();
                for wt in &discovered {
                    map.insert(wt.worktree_path.clone(), wt.clone());
                }
            }
            if let Ok(mut w_guard) = self.watcher.lock() {
                if let Some(watcher) = w_guard.as_mut() {
                    for wt in &discovered {
                        let _ = watcher.register_worktree(wt);
                    }
                }
            }
        }

        // Probe all discovered worktrees concurrently (bounded internally by Semaphore(4)).
        let now_ts = current_unix_ts();
        let mut join_set = tokio::task::JoinSet::new();
        for wt in discovered {
            let eng = engine.clone();
            join_set.spawn(async move { eng.probe_worktree(&wt, now_ts).await });
        }

        let mut fresh_statuses = Vec::new();
        while let Some(res) = join_set.join_next().await {
            if let Ok(status) = res {
                if let Ok(mut shas) = self.last_head_shas.write() {
                    if !status.head_sha.is_empty() {
                        shas.insert(
                            PathBuf::from(&status.worktree_path),
                            status.head_sha.clone(),
                        );
                    }
                }
                fresh_statuses.push(status);
            }
        }

        let diff = self
            .worktree_cache
            .reconcile(fresh_statuses)
            .unwrap_or_else(|| WorktreeDiffEvent {
                upserted: Vec::new(),
                removed_paths: Vec::new(),
                summary: self.worktree_cache.summary(),
            });

        // Refresh linked_todo_ids against today's todo doc.
        if let Ok(doc) = self.todo_store().read_document(self.current_logical_date()) {
            self.worktree_cache.refresh_todo_links(&doc.items);
        }

        self.emit_worktree_diff(app, &diff);
        self.refresh_tray_pill(app);

        // Also refresh Waiting-on-You deliverables alongside rescan.
        if !self.demo_mode.load(Ordering::Relaxed) {
            let home_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
            if let Ok(fp) =
                tokio::task::spawn_blocking(move || review_sources_fingerprint(&home_dir)).await
            {
                if let Ok(mut guard) = self.last_review_fingerprint.write() {
                    *guard = fp;
                }
            }
        }
        let reviews = self.collect_waiting_reviews();
        self.emit_waiting_reviews_event(app, reviews);

        Ok(diff)
    }

    /// Re-probe a single worktree after a [`WatchEvent::WorktreeChanged`], emit diff +
    /// commit-to-todo heuristic verification suggestions if HEAD advanced.
    pub async fn probe_single_worktree(&self, app: &AppHandle, worktree_path: PathBuf) {
        let discovered = self
            .discovered_worktrees
            .read()
            .ok()
            .and_then(|m| m.get(&worktree_path).cloned());

        let Some(wt) = discovered else {
            return;
        };

        let engine = match self.probe_engine.read() {
            Ok(g) => g.clone(),
            Err(_) => return,
        };

        let now_ts = current_unix_ts();
        let prev_was_dirty = self
            .worktree_cache
            .snapshot()
            .into_iter()
            .find(|w| std::path::Path::new(&w.worktree_path) == worktree_path)
            .map(|w| w.dirty_count + w.untracked_count > 0)
            .unwrap_or(false);

        let status = engine.probe_worktree(&wt, now_ts).await;

        // If probe timed out, degrade Tier-2 watches on this worktree to Tier-1 only.
        if status.probe_error.as_deref() == Some(ERR_CODE_GIT_PROBE_TIMEOUT) {
            if let Ok(mut w_guard) = self.watcher.lock() {
                if let Some(watcher) = w_guard.as_mut() {
                    watcher.degrade_worktree_tier2(&worktree_path, ERR_CODE_GIT_PROBE_TIMEOUT);
                }
            }
        }

        // Detect newly dirty workspace -> promote pending Auto-Todo intent if present.
        let now_is_dirty = status.dirty_count + status.untracked_count > 0;
        if !prev_was_dirty && now_is_dirty {
            let dirty_action = self
                .auto_todo_engine
                .lock()
                .ok()
                .map(|mut eng| {
                    eng.on_workspace_dirty(&status.repo_name, Some(&status.branch), now_ts)
                })
                .unwrap_or(AutoTodoAction::None);
            self.apply_auto_todo_action(app, dirty_action, None);
        }

        // Detect new commit -> run Auto-Todo completion and hookless Todo verification heuristic.
        let prev_sha = self
            .last_head_shas
            .read()
            .ok()
            .and_then(|m| m.get(&worktree_path).cloned());
        if !status.head_sha.is_empty() && prev_sha.as_deref() != Some(status.head_sha.as_str()) {
            if let Ok(mut shas) = self.last_head_shas.write() {
                shas.insert(worktree_path.clone(), status.head_sha.clone());
            }
            if prev_sha.is_some() {
                self.record_commit_activity(
                    app,
                    &status.repo_name,
                    &status.branch,
                    &status.head_sha,
                    &status.head_subject,
                    now_ts,
                );
                let commit_action = self
                    .auto_todo_engine
                    .lock()
                    .ok()
                    .map(|mut eng| {
                        eng.on_new_commit(&status.repo_name, Some(&status.branch), &status.head_sha)
                    })
                    .unwrap_or(AutoTodoAction::None);
                self.apply_auto_todo_action(app, commit_action, None);

                if let Ok(doc) = self.todo_store().read_document(self.current_logical_date()) {
                    if let Some(suggestion) = suggest_todo_verification(
                        &status.repo_name,
                        &status.branch,
                        &status.head_sha,
                        &status.head_subject,
                        &doc.items,
                    ) {
                        let _ = app.emit(EVT_TODO_VERIFY_SUGGEST, &suggestion);
                    }
                }
            }
        }

        if let Some(diff) = self.worktree_cache.upsert(status) {
            if let Ok(doc) = self.todo_store().read_document(self.current_logical_date()) {
                self.worktree_cache.refresh_todo_links(&doc.items);
            }
            self.emit_worktree_diff(app, &diff);
            self.refresh_tray_pill(app);
        }
    }

    /// Dispatch a single JSON-Line [`IpcRequest`] received from `tb` CLI over `~/.sidecar/sidecar.sock`.
    pub async fn handle_ipc_request(
        self: &Arc<Self>,
        app: &AppHandle,
        req: IpcRequest,
    ) -> IpcResponse {
        match req {
            IpcRequest::Ping => IpcResponse::success(
                IpcMode::Ipc,
                json!({
                    "app": BrandConfig::APP_DISPLAY_NAME,
                    "demo_mode": self.demo_mode.load(Ordering::Relaxed),
                }),
            ),
            IpcRequest::ListTodos {
                date,
                status,
                priority,
            } => {
                let target_date = match resolve_optional_date(date.as_deref(), self) {
                    Ok(d) => d,
                    Err(e) => return IpcResponse::from_error(&e),
                };
                match self.todo_store().read_document(target_date) {
                    Ok(mut doc) => {
                        if let Some(st) = status {
                            doc.items.retain(|it| it.status == st);
                        }
                        if let Some(pr) = priority {
                            doc.items.retain(|it| it.priority == pr);
                        }
                        match serde_json::to_value(&doc) {
                            Ok(val) => IpcResponse::success(IpcMode::Ipc, val),
                            Err(e) => IpcResponse::from_error(&SidecarError::Serialization(e)),
                        }
                    }
                    Err(e) => IpcResponse::from_error(&e),
                }
            }
            IpcRequest::AddTodo {
                title,
                priority,
                repo_binding,
                tags,
                date,
            } => {
                let target_date = match resolve_optional_date(date.as_deref(), self) {
                    Ok(d) => d,
                    Err(e) => return IpcResponse::from_error(&e),
                };
                let date_str = target_date.format("%Y-%m-%d").to_string();
                let res = {
                    let _guard = self.todo_write_lock.lock();
                    self.todo_store().add_todo(
                        target_date,
                        AddTodoRequest {
                            title,
                            priority,
                            tags,
                            repo_binding,
                            alert_id: None,
                            ..AddTodoRequest::default()
                        },
                    )
                };
                match res {
                    Ok((item, doc)) => {
                        self.broadcast_todo_updated(
                            app,
                            date_str,
                            TodoUpdateSource::Cli,
                            Some(item.id.clone()),
                            doc.clone(),
                        );
                        IpcResponse::success(IpcMode::Ipc, json!({ "item": item, "doc": doc }))
                    }
                    Err(e) => IpcResponse::from_error(&e),
                }
            }
            IpcRequest::MarkDoing {
                id_or_index,
                repo_binding,
                date,
            } => {
                let target_date = match resolve_optional_date(date.as_deref(), self) {
                    Ok(d) => d,
                    Err(e) => return IpcResponse::from_error(&e),
                };
                let date_str = target_date.format("%Y-%m-%d").to_string();
                let res = {
                    let _guard = self.todo_write_lock.lock();
                    self.todo_store().patch_todo(
                        target_date,
                        PatchTodoRequest {
                            id_or_index,
                            expected_line_sha256: None,
                            new_status: Some(TodoStatus::Doing),
                            repo_binding,
                            commit_sha: None,
                            append_note: None,
                        },
                    )
                };
                match res {
                    Ok((item, prev, doc)) => {
                        self.broadcast_todo_updated(
                            app,
                            date_str,
                            TodoUpdateSource::Cli,
                            Some(item.id.clone()),
                            doc.clone(),
                        );
                        IpcResponse::success(
                            IpcMode::Ipc,
                            json!({ "item": item, "previous_status": prev, "doc": doc }),
                        )
                    }
                    Err(e) => IpcResponse::from_error(&e),
                }
            }
            IpcRequest::MarkDone {
                id_or_index,
                commit_sha,
                note,
                date,
            } => {
                let target_date = match resolve_optional_date(date.as_deref(), self) {
                    Ok(d) => d,
                    Err(e) => return IpcResponse::from_error(&e),
                };
                let date_str = target_date.format("%Y-%m-%d").to_string();
                let res = {
                    let _guard = self.todo_write_lock.lock();
                    self.todo_store().patch_todo(
                        target_date,
                        PatchTodoRequest {
                            id_or_index,
                            expected_line_sha256: None,
                            new_status: Some(TodoStatus::Done),
                            repo_binding: None,
                            commit_sha,
                            append_note: note,
                        },
                    )
                };
                match res {
                    Ok((item, prev, doc)) => {
                        self.broadcast_todo_updated(
                            app,
                            date_str,
                            TodoUpdateSource::Cli,
                            Some(item.id.clone()),
                            doc.clone(),
                        );
                        IpcResponse::success(
                            IpcMode::Ipc,
                            json!({ "item": item, "previous_status": prev, "doc": doc }),
                        )
                    }
                    Err(e) => IpcResponse::from_error(&e),
                }
            }
            IpcRequest::ShipLog { date, author } => {
                let target_date = match resolve_optional_date(date.as_deref(), self) {
                    Ok(d) => d,
                    Err(e) => return IpcResponse::from_error(&e),
                };
                let cfg = match self.config.read() {
                    Ok(c) => c.clone(),
                    Err(e) => {
                        return IpcResponse::from_error(&SidecarError::Internal(e.to_string()));
                    }
                };
                let mut author_emails = cfg.git_author_emails;
                if let Some(a) = author {
                    if !a.trim().is_empty() {
                        author_emails = vec![a];
                    }
                }
                let repo_paths: Vec<PathBuf> = self
                    .worktree_cache
                    .snapshot()
                    .into_iter()
                    .map(|wt| PathBuf::from(wt.main_repo_path))
                    .collect();
                let git_binary = self
                    .env_report
                    .read()
                    .ok()
                    .and_then(|r| r.resolved_git_path.as_ref().map(PathBuf::from));
                let opts = ShipLogOptions {
                    date: target_date,
                    day_rollover_hour: cfg.day_rollover_hour,
                    notes_dir: self.effective_notes_dir(),
                    repo_paths,
                    author_emails,
                    git_binary,
                    polish_cli: None,
                };
                match tokio::task::spawn_blocking(move || generate_ship_log(&opts)).await {
                    Ok(Ok(report)) => match serde_json::to_value(&report) {
                        Ok(val) => IpcResponse::success(IpcMode::Ipc, val),
                        Err(e) => IpcResponse::from_error(&SidecarError::Serialization(e)),
                    },
                    Ok(Err(e)) => IpcResponse::from_error(&e),
                    Err(e) => IpcResponse::from_error(&SidecarError::Internal(e.to_string())),
                }
            }
            IpcRequest::LanControl {
                enable,
                port,
                ttl_minutes,
            } => {
                let mut lan = self.lan_server.lock().await;
                let status_res = match enable {
                    Some(true) => lan.start(Arc::clone(self), port, ttl_minutes).await,
                    Some(false) => Ok(lan.stop()),
                    None => Ok(lan.status()),
                };
                match status_res {
                    Ok(status) => match serde_json::to_value(&status) {
                        Ok(val) => IpcResponse::success(IpcMode::Ipc, val),
                        Err(e) => IpcResponse::from_error(&SidecarError::Serialization(e)),
                    },
                    Err(msg) => IpcResponse::from_error(&SidecarError::Internal(msg)),
                }
            }
            IpcRequest::GetSnapshot { only_abnormal } => {
                match self.build_dashboard_snapshot(None, only_abnormal) {
                    Ok(snap) => match serde_json::to_value(&snap) {
                        Ok(val) => IpcResponse::success(IpcMode::Ipc, val),
                        Err(e) => IpcResponse::from_error(&SidecarError::Serialization(e)),
                    },
                    Err(e) => IpcResponse::from_error(&e),
                }
            }
            IpcRequest::AgentHook(payload) => {
                self.handle_agent_hook(app, payload);
                IpcResponse::success(IpcMode::Ipc, json!({ "accepted": true }))
            }
        }
    }

    /// Process a real-time coding agent hook (`UserPromptSubmit` / `PostToolUse` / `Stop`).
    ///
    /// Routes finished sessions with real edits into the "待你验收" (`hook_reviews`) inbox
    /// instead of blindly mutating `todo.md` on `Stop`.
    fn handle_agent_hook(&self, app: &AppHandle, payload: AgentHookPayload) {
        let (repo_name, branch, worktree_path, is_worktree_dirty) =
            self.resolve_worktree_info_for_hook(&payload);
        let session_key = hook_session_key(&payload, repo_name.as_deref(), branch.as_deref());
        let now_ts = if payload.timestamp > 0 {
            payload.timestamp
        } else {
            current_unix_ts()
        };

        // Synchronously record live Agent activity timeline & broadcast `sidecar://agent-activity-updated`.
        self.record_agent_activity(
            app,
            &payload,
            &session_key,
            repo_name.clone(),
            branch.clone(),
            worktree_path.clone(),
            now_ts,
        );

        let action = self
            .auto_todo_engine
            .lock()
            .ok()
            .map(|mut eng| eng.on_hook_event(&payload, repo_name.as_deref(), branch.as_deref()))
            .unwrap_or(AutoTodoAction::None);

        let raw_payload_sid = payload
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        match payload.event {
            AgentHookEventKind::UserPromptSubmit => {
                if let Ok(mut sessions) = self.hook_sessions.lock() {
                    let entry = sessions
                        .entry(session_key)
                        .or_insert_with(|| HookSessionTracker {
                            raw_session_id: raw_payload_sid.clone(),
                            title: None,
                            cwd: payload.cwd.clone(),
                            last_file_path: None,
                            repo_name: repo_name.clone(),
                            branch: branch.clone(),
                            edited_files: Vec::new(),
                            has_file_writes: false,
                            updated_at: now_ts,
                        });
                    if entry.raw_session_id.is_none() {
                        entry.raw_session_id = raw_payload_sid;
                    }
                    if let Some(clean) = payload.prompt.as_deref().and_then(extract_clean_title) {
                        entry.title = Some(clean);
                    }
                    if payload.cwd.is_some() {
                        entry.cwd = payload.cwd.clone();
                    }
                    if repo_name.is_some() {
                        entry.repo_name = repo_name.clone();
                    }
                    if branch.is_some() {
                        entry.branch = branch.clone();
                    }
                    entry.updated_at = now_ts;
                    prune_stale_hook_sessions(&mut sessions);
                }
            }
            AgentHookEventKind::PostToolUse => {
                if is_write_tool(payload.tool_name.as_deref()) {
                    if let Ok(mut sessions) = self.hook_sessions.lock() {
                        let entry =
                            sessions
                                .entry(session_key)
                                .or_insert_with(|| HookSessionTracker {
                                    raw_session_id: raw_payload_sid.clone(),
                                    title: None,
                                    cwd: payload.cwd.clone(),
                                    last_file_path: None,
                                    repo_name: repo_name.clone(),
                                    branch: branch.clone(),
                                    edited_files: Vec::new(),
                                    has_file_writes: false,
                                    updated_at: now_ts,
                                });
                        if entry.raw_session_id.is_none() {
                            entry.raw_session_id = raw_payload_sid;
                        }
                        entry.has_file_writes = true;
                        entry.updated_at = now_ts;
                        if payload.cwd.is_some() {
                            entry.cwd = payload.cwd.clone();
                        }
                        if repo_name.is_some() {
                            entry.repo_name = repo_name.clone();
                        }
                        if branch.is_some() {
                            entry.branch = branch.clone();
                        }
                        if let Some(ref fp) = payload.file_path {
                            let trimmed = fp.trim();
                            if !trimmed.is_empty() {
                                entry.last_file_path = Some(trimmed.to_string());
                                if let Some(fname) = std::path::Path::new(trimmed)
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                {
                                    if entry.edited_files.len() < 5
                                        && !entry.edited_files.iter().any(|f| f == fname)
                                    {
                                        entry.edited_files.push(fname.to_string());
                                    }
                                }
                            }
                        }
                        prune_stale_hook_sessions(&mut sessions);
                    }
                }
                self.apply_auto_todo_action(app, action, payload.session_id.as_deref());
            }
            AgentHookEventKind::Stop => {
                let session = self
                    .hook_sessions
                    .lock()
                    .ok()
                    .and_then(|mut sessions| sessions.remove(&session_key));

                let had_tracked_writes = session.as_ref().is_some_and(|s| s.has_file_writes);
                let had_auto_task = matches!(action, AutoTodoAction::MarkDone { .. });

                // Prioritize "待你验收" inbox instead of blindly mutating `todo.md` on Stop.
                if had_tracked_writes || is_worktree_dirty || had_auto_task {
                    let effective_repo =
                        repo_name.or_else(|| session.as_ref().and_then(|s| s.repo_name.clone()));
                    let effective_branch =
                        branch.or_else(|| session.as_ref().and_then(|s| s.branch.clone()));
                    let target_path = session
                        .as_ref()
                        .and_then(|s| s.last_file_path.clone())
                        .or_else(|| {
                            payload
                                .file_path
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToOwned::to_owned)
                        })
                        .or(worktree_path)
                        .or_else(|| {
                            payload
                                .cwd
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToOwned::to_owned)
                        })
                        .or_else(|| session.as_ref().and_then(|s| s.cwd.clone()));

                    let (source, agent_label) = match payload.agent {
                        AgentKind::ClaudeCode => (ReviewItemSource::ClaudeCodeHook, "Claude Code"),
                        AgentKind::Codex => (ReviewItemSource::CodexHook, "Codex"),
                        AgentKind::Cursor => (ReviewItemSource::CursorHook, "Cursor"),
                        AgentKind::Antigravity => {
                            (ReviewItemSource::AntigravityArtifact, "Antigravity")
                        }
                        AgentKind::Dsh => (ReviewItemSource::DshSession, "DSH"),
                        AgentKind::OpenCode => (ReviewItemSource::OpenCodeHook, "OpenCode"),
                    };

                    let raw_title = session
                        .as_ref()
                        .and_then(|s| s.title.clone())
                        .unwrap_or_else(|| match (&effective_repo, &effective_branch) {
                            (Some(r), Some(b)) if !b.is_empty() => format!("{r} ({b}) 改动待验收"),
                            (Some(r), _) => format!("{r} 改动待验收"),
                            _ => format!("{agent_label} 会话改动待验收"),
                        });
                    let title = truncate_chars(&raw_title, MAX_REVIEW_TITLE_CHARS);

                    let raw_summary = if let Some(files) = session
                        .as_ref()
                        .map(|s| &s.edited_files)
                        .filter(|f| !f.is_empty())
                    {
                        format!(
                            "已修改 {}，{agent_label} 已暂停等待你验收确认。",
                            files.join("、")
                        )
                    } else if let Some(ref repo) = effective_repo {
                        match effective_branch.as_deref().filter(|b| !b.is_empty()) {
                            Some(br) => format!(
                                "{repo} ({br}) 存在未提交改动，{agent_label} 已结束本轮执行等待验收。"
                            ),
                            None => format!(
                                "{repo} 存在未提交改动，{agent_label} 已结束本轮执行等待验收。"
                            ),
                        }
                    } else {
                        format!("{agent_label} 已完成编辑并停下来等待你验收拍板。")
                    };
                    let summary = truncate_chars(&raw_summary, MAX_REVIEW_SUMMARY_CHARS);

                    let id_seed =
                        format!("{}:{}", session_key, target_path.as_deref().unwrap_or(""));
                    let id = format!(
                        "hook:{}:{}:{now_ts}",
                        payload.agent.cli_slug(),
                        sha256_prefix_12(&id_seed)
                    );

                    let resolved_session_id = raw_payload_sid
                        .or_else(|| session.as_ref().and_then(|s| s.raw_session_id.clone()));

                    let item = WaitingReviewItem {
                        id,
                        source,
                        agent_label: agent_label.to_string(),
                        title,
                        summary,
                        waiting_kind: sidecar_core::ReviewWaitingKind::Completed,
                        pending_blocker: None,
                        search_query: None,
                        target_path: target_path.clone(),
                        repo_name: effective_repo,
                        branch: effective_branch,
                        finished_at: now_ts,
                        session_id: resolved_session_id,
                    };

                    if let Ok(mut list) = self.hook_reviews.write() {
                        // Replace any older hook item pointing to the same source + target_path.
                        if let Some(ref tp) = target_path {
                            list.retain(|existing| {
                                !(existing.source == source
                                    && existing.target_path.as_deref() == Some(tp.as_str()))
                            });
                        }
                        list.insert(0, item);
                        if list.len() > 32 {
                            list.truncate(32);
                        }
                    }

                    self.broadcast_waiting_reviews(app);
                }
            }
        }
    }

    /// Synchronously update `active_sessions` from an incoming [`AgentHookPayload`]
    /// and broadcast `sidecar://agent-activity-updated`.
    #[allow(clippy::too_many_arguments)]
    fn record_agent_activity(
        &self,
        app: &AppHandle,
        payload: &AgentHookPayload,
        session_key: &str,
        repo_name: Option<String>,
        branch: Option<String>,
        worktree_path: Option<String>,
        now_ts: i64,
    ) {
        let agent_label = match payload.agent {
            AgentKind::ClaudeCode => "Claude Code",
            AgentKind::Codex => "Codex",
            AgentKind::Cursor => "Cursor",
            AgentKind::Antigravity => "Antigravity",
            AgentKind::Dsh => "DSH",
            AgentKind::OpenCode => "OpenCode",
        };

        let resolved_cwd = payload
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or(worktree_path)
            .unwrap_or_default();

        let (step_kind, summary, is_running) = build_agent_activity_step(payload);
        let step = AgentActivityStep {
            timestamp: now_ts,
            kind: step_kind,
            summary: summary.clone(),
            tool_name: payload
                .tool_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            file_path: payload
                .file_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
        };

        if let Ok(mut map) = self.active_sessions.write() {
            let entry = map
                .entry(session_key.to_string())
                .or_insert_with(|| ActiveAgentSession {
                    session_id: session_key.to_string(),
                    agent: payload.agent,
                    agent_label: agent_label.to_string(),
                    repo_name: repo_name.clone(),
                    branch: branch.clone(),
                    cwd: resolved_cwd.clone(),
                    is_running,
                    started_at: now_ts,
                    last_active_at: now_ts,
                    current_action: summary.clone(),
                    steps: Vec::new(),
                });

            entry.agent = payload.agent;
            entry.agent_label = agent_label.to_string();
            if repo_name.is_some() {
                entry.repo_name = repo_name;
            }
            if branch.is_some() {
                entry.branch = branch;
            }
            if !resolved_cwd.is_empty() {
                entry.cwd = resolved_cwd;
            }
            entry.is_running = is_running;
            entry.last_active_at = now_ts;
            entry.current_action = summary;
            entry.steps.push(step);
            if entry.steps.len() > ACTIVE_SESSION_MAX_STEPS {
                let excess = entry.steps.len() - ACTIVE_SESSION_MAX_STEPS;
                entry.steps.drain(0..excess);
            }

            // Prune sessions older than 2 hours and cap map size at 64.
            map.retain(|_, s| {
                now_ts.saturating_sub(s.last_active_at) <= ACTIVE_SESSION_RETENTION_SECS
            });
            if map.len() > 64 {
                let mut oldest: Vec<(String, i64)> = map
                    .iter()
                    .map(|(k, v)| (k.clone(), v.last_active_at))
                    .collect();
                oldest.sort_by_key(|(_, ts)| *ts);
                let remove_n = map.len().saturating_sub(64);
                for (k, _) in oldest.into_iter().take(remove_n) {
                    map.remove(&k);
                }
            }
        }

        self.broadcast_agent_activity(app);
    }

    /// Resolve `(repo_name, branch, worktree_path, is_dirty)` from a hook payload's `cwd` or `file_path`.
    fn resolve_worktree_info_for_hook(
        &self,
        payload: &AgentHookPayload,
    ) -> (Option<String>, Option<String>, Option<String>, bool) {
        let candidate_raw = payload
            .cwd
            .as_deref()
            .or(payload.file_path.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(raw) = candidate_raw else {
            return (None, None, None, false);
        };
        let target = PathBuf::from(raw);
        let canonical_target = fs::canonicalize(&target).unwrap_or(target);

        let mut best_match: Option<(usize, String, String, String, bool)> = None;
        for wt in self.worktree_cache.snapshot() {
            let wt_path = PathBuf::from(&wt.worktree_path);
            let wt_canon = fs::canonicalize(&wt_path).unwrap_or(wt_path);
            if canonical_target.starts_with(&wt_canon) {
                let len = wt_canon.as_os_str().len();
                let is_dirty = wt.dirty_count + wt.untracked_count > 0;
                if best_match
                    .as_ref()
                    .map(|(best_len, _, _, _, _)| len > *best_len)
                    .unwrap_or(true)
                {
                    best_match = Some((len, wt.repo_name, wt.branch, wt.worktree_path, is_dirty));
                }
            }
        }

        match best_match {
            Some((_, repo, branch, path, dirty)) => (Some(repo), Some(branch), Some(path), dirty),
            None => (None, None, None, false),
        }
    }

    /// Execute an [`AutoTodoAction`] produced by [`AutoTodoEngine`] against `TodoStore` and broadcast events.
    pub fn apply_auto_todo_action(
        &self,
        app: &AppHandle,
        action: AutoTodoAction,
        session_id: Option<&str>,
    ) {
        match action {
            AutoTodoAction::None => {}
            AutoTodoAction::CreateOrMergeDoing {
                title,
                repo_name,
                branch,
                agent,
                session_id: action_session_id,
                origin_path,
                summary_note,
                tag,
                is_merge,
                merge_into_task_id,
            } => {
                let target_date = self.current_logical_date();
                let date_str = target_date.format("%Y-%m-%d").to_string();
                let repo_binding = repo_name.as_ref().map(|r| RepoBinding {
                    repo: r.clone(),
                    branch: branch.clone(),
                });

                let mut mutated: Option<(String, TodoDocument)> = None;
                let mut created_new_id: Option<String> = None;

                {
                    let _write_guard = match self.todo_write_lock.lock() {
                        Ok(g) => g,
                        Err(_) => return,
                    };
                    let store = self.todo_store();

                    if is_merge {
                        if let Some(existing_id) = merge_into_task_id {
                            if let Ok((item, _prev, doc)) = store.patch_todo(
                                target_date,
                                PatchTodoRequest {
                                    id_or_index: existing_id,
                                    expected_line_sha256: None,
                                    new_status: Some(TodoStatus::Doing),
                                    repo_binding: repo_binding.clone(),
                                    commit_sha: None,
                                    append_note: None,
                                },
                            ) {
                                mutated = Some((item.id, doc));
                            }
                        }
                    }

                    if mutated.is_none() && !is_merge {
                        let notes: Vec<String> = summary_note.into_iter().collect();
                        if let Ok((added, added_doc)) = store.add_todo(
                            target_date,
                            AddTodoRequest {
                                title,
                                priority: TodoPriority::P1,
                                tags: vec![tag],
                                repo_binding: repo_binding.clone(),
                                alert_id: None,
                                notes,
                                origin_agent: Some(agent),
                                origin_session_id: action_session_id
                                    .or_else(|| session_id.map(ToOwned::to_owned)),
                                origin_path,
                            },
                        ) {
                            let new_id = added.id.clone();
                            created_new_id = Some(new_id.clone());
                            match store.patch_todo(
                                target_date,
                                PatchTodoRequest {
                                    id_or_index: new_id.clone(),
                                    expected_line_sha256: None,
                                    new_status: Some(TodoStatus::Doing),
                                    repo_binding: None,
                                    commit_sha: None,
                                    append_note: None,
                                },
                            ) {
                                Ok((patched, _prev, doc)) => {
                                    mutated = Some((patched.id, doc));
                                }
                                Err(_) => {
                                    mutated = Some((new_id, added_doc));
                                }
                            }
                        }
                    }
                }

                if let Some(task_id) = created_new_id {
                    if let Ok(mut eng) = self.auto_todo_engine.lock() {
                        eng.register_active_task_id(
                            repo_name.as_deref(),
                            branch.as_deref(),
                            session_id,
                            task_id,
                        );
                    }
                }

                if let Some((mutated_id, doc)) = mutated {
                    self.broadcast_todo_updated(
                        app,
                        date_str,
                        TodoUpdateSource::Cli,
                        Some(mutated_id),
                        doc,
                    );
                }
            }
            AutoTodoAction::EmitSuggestion(suggestion) => {
                if let Ok(mut list) = self.auto_todo_suggestions.write() {
                    if !list.iter().any(|s| s.id == suggestion.id) {
                        list.insert(0, suggestion.clone());
                        if list.len() > 10 {
                            list.truncate(10);
                        }
                    }
                }
                let _ = app.emit(EVT_AUTO_TODO_SUGGEST, &suggestion);
            }
            AutoTodoAction::MarkDone {
                task_id,
                commit_sha,
                note,
                ..
            } => {
                let Some(id) = task_id else {
                    return;
                };
                let target_date = self.current_logical_date();
                let date_str = target_date.format("%Y-%m-%d").to_string();
                let res = {
                    let _write_guard = match self.todo_write_lock.lock() {
                        Ok(g) => g,
                        Err(_) => return,
                    };
                    self.todo_store().patch_todo(
                        target_date,
                        PatchTodoRequest {
                            id_or_index: id,
                            expected_line_sha256: None,
                            new_status: Some(TodoStatus::Done),
                            repo_binding: None,
                            commit_sha,
                            append_note: note,
                        },
                    )
                };
                if let Ok((item, _prev, doc)) = res {
                    self.broadcast_todo_updated(
                        app,
                        date_str,
                        TodoUpdateSource::Cli,
                        Some(item.id),
                        doc,
                    );
                }
            }
        }
    }

    pub fn emit_worktree_diff(&self, app: &AppHandle, diff: &WorktreeDiffEvent) {
        let _ = app.emit(EVT_WORKTREE_DIFF, diff);
        let _ = self
            .lan_events_tx
            .send(LanSseEvent::WorktreeDiff(diff.clone()));
    }

    pub fn broadcast_todo_updated(
        &self,
        app: &AppHandle,
        date: String,
        source: TodoUpdateSource,
        mutated_id: Option<String>,
        doc: TodoDocument,
    ) {
        self.worktree_cache.refresh_todo_links(&doc.items);
        let evt = TodoUpdatedEvent {
            date,
            source,
            mutated_id,
            doc,
        };
        let _ = app.emit(EVT_TODO_UPDATED, &evt);
        let _ = self.lan_events_tx.send(LanSseEvent::TodoUpdated(evt));
        self.refresh_tray_pill(app);
    }

    pub fn broadcast_ops_alerts(&self, app: &AppHandle, alerts: Vec<OpsAlertItem>) {
        if let Ok(mut guard) = self.active_ops_alerts.write() {
            *guard = alerts.clone();
        }
        let evt = OpsAlertUpdatedEvent { alerts };
        let _ = app.emit(EVT_OPS_ALERT_UPDATED, &evt);
        let _ = self.lan_events_tx.send(LanSseEvent::OpsAlertUpdated(evt));
        self.refresh_tray_pill(app);
    }

    pub fn refresh_tray_pill(&self, app: &AppHandle) {
        let summary = self.worktree_cache.summary();
        let todo_doc = self
            .todo_store()
            .read_document(self.current_logical_date())
            .unwrap_or_else(|_| TodoDocument {
                date: self.current_logical_date().format("%Y-%m-%d").to_string(),
                file_path: String::new(),
                file_sha256: String::new(),
                counts: sidecar_core::TodoCounts::default(),
                items: Vec::new(),
            });
        let alerts = self
            .active_ops_alerts
            .read()
            .map(|a| a.clone())
            .unwrap_or_default();
        let pill = compute_tray_pill(summary, &todo_doc, &alerts);
        let icon_only = self
            .config
            .read()
            .map(|c| c.tray_icon_only)
            .unwrap_or(false);

        tray::update_tray_pill(app, &pill, icon_only);
        let _ = app.emit(EVT_TRAY_PILL_STATE, &pill);
        let _ = self.lan_events_tx.send(LanSseEvent::TrayPillState(pill));
    }

    /// Toggle `--demo` isolated virtual sandbox mode at runtime from tray menu or UI.
    pub async fn toggle_demo_mode(&self, app: &AppHandle) -> Result<bool> {
        let currently_demo = self.demo_mode.load(Ordering::Relaxed);
        let home_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));

        if currently_demo {
            // Leave demo mode: clean up sandbox and restore user's real ~/.sidecar/config.json.
            if let Ok(mut sb) = self.demo_sandbox.lock() {
                if let Some(sandbox) = sb.take() {
                    let _ = sandbox.cleanup();
                }
            }
            let cfg_path = BrandConfig::config_path(&home_dir);
            let cfg = load_or_default_config(&cfg_path);
            let nd = resolve_notes_dir(&cfg, &home_dir);
            let _ = fs::create_dir_all(&nd);
            if let Ok(mut g) = self.config.write() {
                *g = cfg.clone();
            }
            if let Ok(mut eng) = self.auto_todo_engine.lock() {
                eng.update_config(cfg.auto_todo.clone());
            }
            if let Ok(mut g) = self.config_path.write() {
                *g = cfg_path;
            }
            if let Ok(mut g) = self.notes_dir.write() {
                *g = nd.clone();
            }
            if let Ok(mut w) = self.watcher.lock() {
                if let Some(watcher) = w.as_mut() {
                    let _ = watcher.watch_notes_dir(&nd);
                }
            }
            self.demo_mode.store(false, Ordering::Relaxed);
        } else {
            // Enter isolated demo sandbox.
            let sandbox = DemoSandbox::create(None)?;
            let cfg = sandbox.config.clone();
            let cfg_path = sandbox.config_path.clone();
            let nd = sandbox.notes_dir.clone();
            if let Ok(mut g) = self.config.write() {
                *g = cfg.clone();
            }
            if let Ok(mut eng) = self.auto_todo_engine.lock() {
                eng.update_config(cfg.auto_todo.clone());
            }
            if let Ok(mut g) = self.config_path.write() {
                *g = cfg_path;
            }
            if let Ok(mut g) = self.notes_dir.write() {
                *g = nd.clone();
            }
            if let Ok(mut w) = self.watcher.lock() {
                if let Some(watcher) = w.as_mut() {
                    let _ = watcher.watch_notes_dir(&nd);
                }
            }
            if let Ok(mut sb) = self.demo_sandbox.lock() {
                *sb = Some(sandbox);
            }
            self.demo_mode.store(true, Ordering::Relaxed);
        }

        // Reload ops alerts, todos, and worktrees for the new environment.
        let notes_dir = self.effective_notes_dir();
        let ack = self
            .config
            .read()
            .map(|c| c.acknowledged_ops_alerts.clone())
            .unwrap_or_default();
        let alerts = read_ops_daily(&notes_dir, &ack);
        self.broadcast_ops_alerts(app, alerts);

        let date = self.current_logical_date();
        if let Ok(doc) = self.todo_store().read_document(date) {
            self.broadcast_todo_updated(
                app,
                date.format("%Y-%m-%d").to_string(),
                TodoUpdateSource::Rollover,
                None,
                doc,
            );
        }

        let _ = self.full_rescan_worktrees(app).await;
        if let Ok(mut map) = self.active_sessions.write() {
            map.clear();
        }
        self.broadcast_agent_activity(app);
        Ok(self.demo_mode.load(Ordering::Relaxed))
    }

    /// Gracefully stop IPC listener, remove socket/endpoint file, stop LAN server, and clean demo sandbox.
    pub fn shutdown_cleanup(&self) {
        if let Ok(mut tx_guard) = self.ipc_shutdown_tx.lock() {
            if let Some(tx) = tx_guard.take() {
                let _ = tx.send(true);
            }
        }
        if let Ok(sock_path) = self.socket_path.read() {
            if sock_path.exists() {
                let _ = fs::remove_file(&*sock_path);
            }
            #[cfg(windows)]
            {
                let endpoint =
                    sidecar_core::ipc_protocol::resolve_windows_endpoint_path(sock_path.as_path());
                if endpoint.exists() {
                    let _ = fs::remove_file(endpoint);
                }
            }
        }
        if let Ok(mut lan) = self.lan_server.try_lock() {
            let _ = lan.stop();
        }
        if let Ok(mut sb) = self.demo_sandbox.lock() {
            if let Some(sandbox) = sb.take() {
                let _ = sandbox.cleanup();
            }
        }
    }
}

/// Compute the 4-state macOS menu bar tray pill matching `src/hooks/useSidecarStore.ts`.
pub fn compute_tray_pill(
    summary: HealthSummary,
    todo_doc: &TodoDocument,
    alerts: &[OpsAlertItem],
) -> TrayPillState {
    let active_critical = alerts
        .iter()
        .filter(|a| !a.acknowledged && a.severity == OpsAlertSeverity::Critical)
        .count() as u32;
    let active_warning = alerts
        .iter()
        .filter(|a| !a.acknowledged && a.severity == OpsAlertSeverity::Warning)
        .count() as u32;

    let counts = &todo_doc.counts;
    let p0_suffix = if counts.p0_total > 0 {
        format!(" | P0 {}/{}", counts.p0_done, counts.p0_total)
    } else {
        String::new()
    };
    let cap = |n: u32| -> String {
        if n > 99 {
            "99+".to_string()
        } else {
            n.to_string()
        }
    };

    let (state, label) = if summary.red > 0 || active_critical > 0 {
        let red_part = format!("{}红", cap(summary.red + active_critical));
        let yellow_part = if summary.yellow > 0 {
            format!("·{}脏", cap(summary.yellow))
        } else {
            String::new()
        };
        (
            TrayState::Critical,
            format!("{red_part}{yellow_part}{p0_suffix}"),
        )
    } else if summary.yellow > 0 || active_warning > 0 || counts.triage_required > 0 {
        let warn_count = summary.yellow + active_warning + counts.triage_required;
        (
            TrayState::Warning,
            format!("{}待处理{p0_suffix}", cap(warn_count)),
        )
    } else if counts.doing > 0 {
        (
            TrayState::Doing,
            format!("进行中 {}{p0_suffix}", cap(counts.doing)),
        )
    } else {
        (TrayState::Healthy, format!("就绪{p0_suffix}"))
    };

    let tooltip = format!(
        "{} — 红:{} 黄:{} 绿:{} | P0 {}/{}",
        BrandConfig::APP_DISPLAY_NAME,
        summary.red,
        summary.yellow,
        summary.green,
        counts.p0_done,
        counts.p0_total
    );

    TrayPillState {
        state,
        label,
        tooltip,
    }
}

/// Zero-data-loss migration from legacy `~/.sidecar/config.json` to `~/.pingtodo/config.json`.
///
/// Copies bytes atomically only when `~/.pingtodo/config.json` does not exist yet while
/// `~/.sidecar/config.json` exists. Creates `~/.pingtodo/` with `0700` permissions on Unix
/// and never modifies or deletes `~/.sidecar/`.
pub fn migrate_legacy_sidecar_config_if_needed(home_dir: &std::path::Path) -> bool {
    let new_cfg_path = BrandConfig::config_path(home_dir);
    if new_cfg_path.exists() {
        return false;
    }
    let legacy_cfg_path = home_dir
        .join(".sidecar")
        .join(BrandConfig::CONFIG_FILE_NAME);
    if !legacy_cfg_path.is_file() {
        return false;
    }
    let Ok(bytes) = fs::read(&legacy_cfg_path) else {
        return false;
    };
    let new_cfg_dir = BrandConfig::config_dir(home_dir);
    if fs::create_dir_all(&new_cfg_dir).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&new_cfg_dir, fs::Permissions::from_mode(0o700));
    }
    sidecar_core::markdown_patch::atomic_write_bytes(&new_cfg_path, &bytes).is_ok()
}

fn load_or_default_config(path: &PathBuf) -> AppConfig {
    if let Ok(bytes) = fs::read(path) {
        if let Ok(cfg) = serde_json::from_slice::<AppConfig>(&bytes) {
            return cfg;
        }
    }
    #[allow(unused_mut)]
    let mut cfg = AppConfig::default();
    #[cfg(target_os = "windows")]
    {
        if cfg.global_shortcut == "Alt+Shift+T" {
            cfg.global_shortcut = "Ctrl+Shift+T".to_string();
        }
    }
    cfg
}

fn resolve_notes_dir(cfg: &AppConfig, home_dir: &std::path::Path) -> PathBuf {
    if let Some(dir) = &cfg.notes_dir {
        return expand_tilde_path(&dir.to_string_lossy());
    }
    BrandConfig::default_notes_dir(home_dir)
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    if raw == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from(raw));
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(raw)
}

fn resolve_optional_date(raw: Option<&str>, state: &AppState) -> Result<NaiveDate> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => parse_logical_date_str(s),
        None => Ok(state.current_logical_date()),
    }
}

fn hook_session_key(
    payload: &AgentHookPayload,
    repo_name: Option<&str>,
    branch: Option<&str>,
) -> String {
    if let Some(sid) = payload
        .session_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        return sid.trim().to_string();
    }
    if let Some(cwd) = payload.cwd.as_deref().filter(|s| !s.trim().is_empty()) {
        return format!("{}:{cwd}", payload.agent.cli_slug());
    }
    format!(
        "{}:{}:{}",
        payload.agent.cli_slug(),
        repo_name.unwrap_or(""),
        branch.unwrap_or("")
    )
}

fn prune_stale_hook_sessions(sessions: &mut HashMap<String, HookSessionTracker>) {
    if sessions.len() <= 64 {
        return;
    }
    let mut entries: Vec<(String, i64)> = sessions
        .iter()
        .map(|(k, v)| (k.clone(), v.updated_at))
        .collect();
    entries.sort_by_key(|(_, ts)| *ts);
    let remove_count = sessions.len().saturating_sub(64);
    for (key, _) in entries.into_iter().take(remove_count) {
        sessions.remove(&key);
    }
}

/// Build a concise Chinese activity step description and running state from an [`AgentHookPayload`].
fn build_agent_activity_step(payload: &AgentHookPayload) -> (AgentActivityStepKind, String, bool) {
    match payload.event {
        AgentHookEventKind::UserPromptSubmit => {
            let prompt_snippet = payload.prompt.as_deref().and_then(|raw| {
                extract_clean_title(raw).or_else(|| {
                    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
                    let trimmed = collapsed.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(truncate_chars(trimmed, 42))
                    }
                })
            });
            let summary = match prompt_snippet {
                Some(text) => format!("收到指令：{}", truncate_chars(&text, 44)),
                None => "收到新指令".to_string(),
            };
            (AgentActivityStepKind::Prompt, summary, true)
        }
        AgentHookEventKind::PostToolUse => {
            let tool = payload
                .tool_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let file_name = payload
                .file_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|fp| std::path::Path::new(fp).file_name())
                .and_then(|n| n.to_str());

            let summary = match (tool, file_name) {
                (Some(t), Some(fname)) if is_file_edit_tool(t) => format!("编辑 {fname}"),
                (Some(t), Some(fname)) if is_file_read_tool(t) => format!("阅读 {fname}"),
                (Some(t), Some(fname)) => format!("执行工具 {t} · {fname}"),
                (Some(t), None) => format!("执行工具 {t}"),
                (None, Some(fname)) => format!("处理 {fname}"),
                (None, None) => "执行工具调用".to_string(),
            };
            (AgentActivityStepKind::Tool, summary, true)
        }
        AgentHookEventKind::Stop => (AgentActivityStepKind::Stop, "回合已收敛".to_string(), false),
    }
}

fn is_file_edit_tool(tool_name: &str) -> bool {
    matches!(
        tool_name.to_ascii_lowercase().as_str(),
        "edit"
            | "multiedit"
            | "multi_edit"
            | "write"
            | "write_file"
            | "write_to_file"
            | "edit_file"
            | "apply_patch"
            | "notebookedit"
            | "notebook_edit"
            | "create_file"
            | "replace_file_content"
            | "multi_replace_file_content"
            | "str_replace_editor"
            | "afterfileedit"
    )
}

fn is_file_read_tool(tool_name: &str) -> bool {
    matches!(
        tool_name.to_ascii_lowercase().as_str(),
        "read" | "read_file" | "view_file" | "grep" | "glob" | "find_by_name" | "grep_search"
    )
}

fn create_demo_active_sessions(
    now_ts: i64,
    worktrees: &[sidecar_core::RepoWorktreeStatus],
) -> Vec<ActiveAgentSession> {
    let claude_wt = worktrees
        .iter()
        .find(|w| w.source_tool == sidecar_core::SourceTool::ClaudeCode);
    let codex_wt = worktrees
        .iter()
        .find(|w| w.source_tool == sidecar_core::SourceTool::Codex);

    let mut list = Vec::new();
    if let Some(wt) = claude_wt {
        list.push(ActiveAgentSession {
            session_id: "demo-claude-live".to_string(),
            agent: AgentKind::ClaudeCode,
            agent_label: "Claude Code".to_string(),
            repo_name: Some(wt.repo_name.clone()),
            branch: Some(wt.branch.clone()),
            cwd: wt.worktree_path.clone(),
            is_running: true,
            started_at: now_ts - 180,
            last_active_at: now_ts - 18,
            current_action: "编辑 webhook_verify.rs".to_string(),
            steps: vec![
                AgentActivityStep {
                    timestamp: now_ts - 180,
                    kind: AgentActivityStepKind::Prompt,
                    summary: "收到指令：补齐 Stripe 回调签名时间戳容差校验并补充单测".to_string(),
                    tool_name: None,
                    file_path: None,
                },
                AgentActivityStep {
                    timestamp: now_ts - 115,
                    kind: AgentActivityStepKind::Tool,
                    summary: "阅读 middleware.rs".to_string(),
                    tool_name: Some("Read".to_string()),
                    file_path: Some(format!("{}/src/middleware.rs", wt.worktree_path)),
                },
                AgentActivityStep {
                    timestamp: now_ts - 52,
                    kind: AgentActivityStepKind::Tool,
                    summary: "编辑 webhook_verify.rs".to_string(),
                    tool_name: Some("Edit".to_string()),
                    file_path: Some(format!("{}/src/webhook_verify.rs", wt.worktree_path)),
                },
                AgentActivityStep {
                    timestamp: now_ts - 18,
                    kind: AgentActivityStepKind::Tool,
                    summary: "执行工具 Bash".to_string(),
                    tool_name: Some("Bash".to_string()),
                    file_path: None,
                },
            ],
        });
    }
    if let Some(wt) = codex_wt {
        list.push(ActiveAgentSession {
            session_id: "demo-codex-recent".to_string(),
            agent: AgentKind::Codex,
            agent_label: "Codex".to_string(),
            repo_name: Some(wt.repo_name.clone()),
            branch: Some(wt.branch.clone()),
            cwd: wt.worktree_path.clone(),
            is_running: false,
            started_at: now_ts - 1800,
            last_active_at: now_ts - 1400,
            current_action: "回合已收敛".to_string(),
            steps: vec![
                AgentActivityStep {
                    timestamp: now_ts - 1800,
                    kind: AgentActivityStepKind::Prompt,
                    summary: "收到指令：完善开源落地页价格与竞品对比矩阵".to_string(),
                    tool_name: None,
                    file_path: None,
                },
                AgentActivityStep {
                    timestamp: now_ts - 1550,
                    kind: AgentActivityStepKind::Tool,
                    summary: "编辑 PricingMatrix.tsx".to_string(),
                    tool_name: Some("apply_patch".to_string()),
                    file_path: Some(format!("{}/src/PricingMatrix.tsx", wt.worktree_path)),
                },
                AgentActivityStep {
                    timestamp: now_ts - 1400,
                    kind: AgentActivityStepKind::Stop,
                    summary: "回合已收敛".to_string(),
                    tool_name: None,
                    file_path: None,
                },
            ],
        });
    }
    list
}

/// Start background loops: two-tier file watcher, initial cold scan, UDS IPC server, and optional `--lan`.
fn start_background_services(app: &AppHandle, state: &Arc<AppState>, auto_start_lan: bool) {
    let app_for_watcher = app.clone();
    let state_for_watcher = Arc::clone(state);

    // 1. Watcher + initial cold scan + WatchEvent consumer
    tauri::async_runtime::spawn(async move {
        let watcher_cfg = state_for_watcher
            .config
            .read()
            .map(|c| c.watcher.clone())
            .unwrap_or_default();

        if let Ok((mut watcher, mut event_rx)) = SidecarWatcher::start(watcher_cfg) {
            let notes_dir = state_for_watcher.effective_notes_dir();
            let _ = watcher.watch_notes_dir(&notes_dir);
            if let Ok(mut guard) = state_for_watcher.watcher.lock() {
                *guard = Some(watcher);
            }
            windows::sync_watcher_visibility(&app_for_watcher, &state_for_watcher);

            // Initial cold scan of all configured scan_roots
            let _ = state_for_watcher
                .full_rescan_worktrees(&app_for_watcher)
                .await;

            // Consume real-time debounced WatchEvents
            while let Some(evt) = event_rx.recv().await {
                match evt {
                    WatchEvent::WorktreeChanged { worktree_path, .. } => {
                        state_for_watcher
                            .probe_single_worktree(&app_for_watcher, worktree_path)
                            .await;
                    }
                    WatchEvent::TodoFileChanged { path } => {
                        if let Ok(bytes) = fs::read(&path) {
                            let file_sha = sha256_hex(&bytes);
                            if state_for_watcher.hash_guard.is_self_write(&path, &file_sha) {
                                continue;
                            }
                            let date_str = path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .and_then(|s| s.strip_prefix("todo-"))
                                .map(str::to_string)
                                .unwrap_or_else(|| {
                                    state_for_watcher
                                        .current_logical_date()
                                        .format("%Y-%m-%d")
                                        .to_string()
                                });
                            if let Ok(doc) = parse_todo_markdown(&date_str, &path, &bytes) {
                                state_for_watcher.broadcast_todo_updated(
                                    &app_for_watcher,
                                    date_str,
                                    TodoUpdateSource::ExternalEditor,
                                    None,
                                    doc,
                                );
                            }
                        }
                    }
                    WatchEvent::OpsDailyChanged { .. } => {
                        let (enabled, ack) = state_for_watcher
                            .config
                            .read()
                            .map(|c| (c.ops_daily.enabled, c.acknowledged_ops_alerts.clone()))
                            .unwrap_or((true, Vec::new()));
                        if enabled {
                            let alerts =
                                read_ops_daily(&state_for_watcher.effective_notes_dir(), &ack);
                            state_for_watcher.broadcast_ops_alerts(&app_for_watcher, alerts);
                        }
                    }
                    WatchEvent::Tier2Degraded { .. } => {}
                }
            }
        } else {
            let _ = state_for_watcher
                .full_rescan_worktrees(&app_for_watcher)
                .await;
        }
    });

    // 2. Local IPC server (Unix Domain Socket mode 0600 on Unix; authenticated loopback TCP on Windows)
    #[cfg(any(unix, windows))]
    {
        let app_for_ipc = app.clone();
        let state_for_ipc = Arc::clone(state);
        tauri::async_runtime::spawn(async move {
            let socket_path = match state_for_ipc.socket_path.read() {
                Ok(p) => p.clone(),
                Err(_) => return,
            };
            let (shutdown_tx, shutdown_rx) = watch::channel(false);
            if let Ok(mut guard) = state_for_ipc.ipc_shutdown_tx.lock() {
                *guard = Some(shutdown_tx);
            }
            if let Ok(server) = UnixIpcServer::bind(socket_path) {
                let st = Arc::clone(&state_for_ipc);
                let ah = app_for_ipc.clone();
                let handler = Arc::new(move |req: IpcRequest| {
                    let st_inner = Arc::clone(&st);
                    let ah_inner = ah.clone();
                    async move { st_inner.handle_ipc_request(&ah_inner, req).await }
                });
                let _ = server.serve_until(handler, shutdown_rx).await;
            }
        });
    }

    // 3. Optional `--lan` startup flag
    if auto_start_lan {
        let state_for_lan = Arc::clone(state);
        tauri::async_runtime::spawn(async move {
            let mut lan = state_for_lan.lan_server.lock().await;
            let _ = lan.start(Arc::clone(&state_for_lan), None, None).await;
        });
    }

    // 4. Lightweight 60-second background poll for Antigravity brain & Codex session mtime changes
    {
        let app_for_reviews = app.clone();
        let state_for_reviews = Arc::clone(state);
        tauri::async_runtime::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(60));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            interval.tick().await; // skip immediate tick; initial snapshot & cold scan already ran
            loop {
                interval.tick().await;
                if state_for_reviews.demo_mode.load(Ordering::Relaxed) {
                    continue;
                }
                let home_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
                let fp = tokio::task::spawn_blocking(move || review_sources_fingerprint(&home_dir))
                    .await
                    .unwrap_or(0);
                let changed = state_for_reviews
                    .last_review_fingerprint
                    .read()
                    .map(|prev| *prev != fp)
                    .unwrap_or(true);
                if changed {
                    if let Ok(mut guard) = state_for_reviews.last_review_fingerprint.write() {
                        *guard = fp;
                    }
                    let st = Arc::clone(&state_for_reviews);
                    if let Ok(items) =
                        tokio::task::spawn_blocking(move || st.collect_waiting_reviews()).await
                    {
                        state_for_reviews.emit_waiting_reviews_event(&app_for_reviews, items);
                    }
                }
            }
        });
    }
}

/// Main entry point for the PingTodo Tauri v2 desktop host.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let args: Vec<String> = std::env::args().collect();

    // Headless `--self-check-env` mode prints JSON diagnostics and exits immediately.
    if args.iter().any(|a| a == "--self-check-env") {
        let report = MacOsEnvResolver::new().self_check();
        if let Ok(json_out) = serde_json::to_string_pretty(&report) {
            println!("{json_out}");
        }
        return;
    }

    let demo_mode = args.iter().any(|a| a == "--demo");
    let auto_start_lan = args.iter().any(|a| a == "--lan");

    let mut builder = tauri::Builder::default().plugin(tauri_plugin_opener::init());

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        builder = builder
            .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
                windows::show_cockpit_window(app);
            }))
            .plugin(tauri_plugin_global_shortcut::Builder::new().build());
    }

    let app = builder
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            {
                app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            }

            let state = AppState::initialize(demo_mode)
                .map_err(|e| std::io::Error::other(e.to_string()))?;

            app.manage(Arc::clone(&state));
            tray::setup_tray(app.handle(), &state)?;
            windows::setup_windows_and_shortcuts(app.handle(), &state);
            state.refresh_tray_pill(app.handle());
            start_background_services(app.handle(), &state, auto_start_lan);
            // Open the full resizable main cockpit window on launch so onboarding & daily workspace are immediately usable.
            windows::show_cockpit_window(app.handle());

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::cmd_get_dashboard_snapshot,
            commands::cmd_get_config,
            commands::cmd_save_config,
            commands::cmd_mutate_todo,
            commands::cmd_accept_commit_suggest,
            commands::cmd_promote_ops_alert,
            commands::cmd_open_external,
            commands::cmd_get_worktree_progress,
            commands::cmd_rescan_worktrees,
            commands::cmd_generate_ship_log,
            commands::cmd_env_self_check,
            commands::cmd_get_env_self_check,
            commands::cmd_install_tb_cli,
            commands::cmd_toggle_lan_server,
            commands::cmd_get_lan_status,
            commands::cmd_open_cockpit,
            commands::cmd_set_popover_pinned,
            commands::cmd_toggle_demo_mode,
            commands::cmd_list_agent_connectors,
            commands::cmd_connect_agent,
            commands::cmd_disconnect_agent,
            commands::cmd_resolve_auto_todo_suggest,
            commands::cmd_resolve_waiting_review,
            commands::cmd_focus_review_session,
            commands::cmd_handoff_todo_to_agent,
            commands::cmd_load_todo_date,
            commands::cmd_carryover_from_yesterday,
            commands::cmd_discover_local_paths,
        ])
        .build(tauri::generate_context!())
        .expect("error while building PingTodo desktop host");

    app.run(|app_handle, event| {
        if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit) {
            if let Some(state) = app_handle.try_state::<Arc<AppState>>() {
                state.shutdown_cleanup();
            }
        }
    });
}

#[cfg(test)]
mod activity_tests {
    use super::*;

    #[test]
    fn build_agent_activity_step_formats_prompt_tool_and_stop_in_chinese() {
        let prompt_payload = AgentHookPayload {
            agent: AgentKind::ClaudeCode,
            event: AgentHookEventKind::UserPromptSubmit,
            session_id: Some("s1".into()),
            cwd: Some("/tmp/repo".into()),
            prompt: Some("实现项目进展抽屉与实时活动轨迹".into()),
            tool_name: None,
            file_path: None,
            timestamp: 1_700_000_000,
        };
        let (kind, summary, running) = build_agent_activity_step(&prompt_payload);
        assert_eq!(kind, AgentActivityStepKind::Prompt);
        assert!(summary.starts_with("收到指令："));
        assert!(running);

        let edit_payload = AgentHookPayload {
            agent: AgentKind::ClaudeCode,
            event: AgentHookEventKind::PostToolUse,
            session_id: Some("s1".into()),
            cwd: Some("/tmp/repo".into()),
            prompt: None,
            tool_name: Some("Edit".into()),
            file_path: Some("/tmp/repo/src/foo.ts".into()),
            timestamp: 1_700_000_010,
        };
        let (kind, summary, running) = build_agent_activity_step(&edit_payload);
        assert_eq!(kind, AgentActivityStepKind::Tool);
        assert_eq!(summary, "编辑 foo.ts");
        assert!(running);

        let bash_payload = AgentHookPayload {
            agent: AgentKind::Codex,
            event: AgentHookEventKind::PostToolUse,
            session_id: Some("s2".into()),
            cwd: Some("/tmp/repo".into()),
            prompt: None,
            tool_name: Some("Bash".into()),
            file_path: None,
            timestamp: 1_700_000_020,
        };
        let (kind, summary, running) = build_agent_activity_step(&bash_payload);
        assert_eq!(kind, AgentActivityStepKind::Tool);
        assert_eq!(summary, "执行工具 Bash");
        assert!(running);

        let stop_payload = AgentHookPayload {
            agent: AgentKind::ClaudeCode,
            event: AgentHookEventKind::Stop,
            session_id: Some("s1".into()),
            cwd: Some("/tmp/repo".into()),
            prompt: None,
            tool_name: None,
            file_path: None,
            timestamp: 1_700_000_030,
        };
        let (kind, summary, running) = build_agent_activity_step(&stop_payload);
        assert_eq!(kind, AgentActivityStepKind::Stop);
        assert_eq!(summary, "回合已收敛");
        assert!(!running);
    }

    #[test]
    fn migrates_legacy_sidecar_config_atomically_without_deleting_source() {
        let tmp = std::env::temp_dir().join(format!(
            "pingtodo-migrate-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let legacy_dir = tmp.join(".sidecar");
        fs::create_dir_all(&legacy_dir).expect("mkdir .sidecar");
        let legacy_cfg = legacy_dir.join("config.json");
        let payload = br#"{"scan_roots":["~/code"],"notes_dir":"~/Documents/MyNotes","dismissed_review_ids":["r1"],"acknowledged_ops_alerts":["a1"]}"#;
        fs::write(&legacy_cfg, payload).expect("write legacy config");

        assert!(migrate_legacy_sidecar_config_if_needed(&tmp));

        let new_cfg = BrandConfig::config_path(&tmp);
        assert!(new_cfg.is_file());
        assert_eq!(fs::read(&new_cfg).expect("read new"), payload);
        // Legacy directory and file must remain untouched
        assert!(legacy_cfg.is_file());
        assert_eq!(fs::read(&legacy_cfg).expect("read legacy"), payload);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let new_dir = BrandConfig::config_dir(&tmp);
            let mode = fs::metadata(&new_dir).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o700);
        }

        // Idempotent: second call must not overwrite existing ~/.pingtodo/config.json
        fs::write(&new_cfg, b"{\"notes_dir\":\"~/Custom\"}").expect("update new");
        assert!(!migrate_legacy_sidecar_config_if_needed(&tmp));
        assert_eq!(
            fs::read(&new_cfg).expect("read preserved"),
            b"{\"notes_dir\":\"~/Custom\"}"
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
