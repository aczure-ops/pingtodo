//! Tauri v2 `#[tauri::command]` handlers aligned 1:1 with `src/types.ts` and
//! `src/hooks/useSidecarStore.ts`.
//!
//! Every command uses `rename_all = "snake_case"` so JS payloads using `snake_case`
//! field names (`only_abnormal`, `todo_id`, `expected_line_sha256`, `dismiss_only`,
//! `target_repo`, `force_full`, `polish_cli`, `target_dir`, `repo_binding`) bind cleanly.

use std::collections::HashSet;
use std::fs;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde::Serialize;
use sidecar_core::agent_connector;
use sidecar_core::carryover::{apply_carryover_decision, carryover_into_empty_today};
use sidecar_core::env_resolver::MacOsEnvResolver;
use sidecar_core::git_probe::{current_unix_ts, suggested_progress_command};
use sidecar_core::markdown_patch::{
    atomic_write_bytes, parse_logical_date_str, AddTodoRequest, PatchTodoRequest,
};
use sidecar_core::ops_reader::{promote_ops_alert_to_p0, read_ops_daily};
use sidecar_core::review_queue::push_dismissed_review_id;
use sidecar_core::scanner::discover_suggested_roots;
use sidecar_core::ship_log::{generate_ship_log, ShipLogOptions};
use sidecar_core::{
    ActiveAgentSession, AgentConnectionStatus, AgentKind, AppConfig, BrandConfig,
    CarryoverDecision, ChangedFileEntry, DashboardSnapshot, EnvResolver, EnvSelfCheckReport,
    ExternalTarget, HandoffMode, HandoffResult, LanStatus, LocalPathDiscovery, RecentCommitEntry,
    RepoBinding, RepoWorktreeStatus, ReviewItemSource, ShipLogReport, SourceTool, TodoDocument,
    TodoItem, TodoPriority, TodoStatus, TodoUpdateSource, WorktreeDiffEvent,
    WorktreeProgressDetail,
};
use tauri::Manager;
use tauri::{AppHandle, State};

use crate::{windows, AppState};

const PASTE_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "Cmd+V"
} else {
    "Ctrl+V"
};

const PALETTE_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "Cmd+K → Cmd+V"
} else {
    "Ctrl+K → Ctrl+V"
};

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(target_os = "windows")]
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

#[derive(Debug, Clone, Serialize)]
pub struct InstallTbCliResult {
    pub ok: bool,
    pub path: String,
}

#[tauri::command(rename_all = "snake_case")]
pub fn cmd_get_dashboard_snapshot(
    state: State<'_, Arc<AppState>>,
    date: Option<String>,
    only_abnormal: Option<bool>,
) -> Result<DashboardSnapshot, String> {
    let parsed_date = match date.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(parse_logical_date_str(raw).map_err(|e| e.to_string())?),
        None => None,
    };
    state
        .build_dashboard_snapshot(parsed_date, only_abnormal.unwrap_or(false))
        .map_err(|e| e.to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub fn cmd_get_config(state: State<'_, Arc<AppState>>) -> Result<AppConfig, String> {
    state
        .config
        .read()
        .map(|c| c.clone())
        .map_err(|e| format!("failed to read config: {e}"))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_save_config(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    mut config: AppConfig,
) -> Result<AppConfig, String> {
    config.validate().map_err(|e| e.to_string())?;

    let (old_shortcut, old_roots, old_notes_dir, old_dismissed_reviews) = {
        let guard = state
            .config
            .read()
            .map_err(|e| format!("failed to read config: {e}"))?;
        (
            guard.global_shortcut.clone(),
            guard.scan_roots.clone(),
            guard.notes_dir.clone(),
            guard.dismissed_review_ids.clone(),
        )
    };

    // Preserve backend-persisted dismissed review IDs so saving unrelated settings never resurfaces dismissed items.
    for id in old_dismissed_reviews {
        push_dismissed_review_id(&mut config.dismissed_review_ids, id);
    }

    // Persist to disk unless running in isolated --demo mode (write to sandbox config path).
    let config_path = state
        .config_path
        .read()
        .map(|p| p.clone())
        .map_err(|e| format!("failed to read config_path: {e}"))?;
    let json_bytes =
        serde_json::to_vec_pretty(&config).map_err(|e| format!("serialize config failed: {e}"))?;
    atomic_write_bytes(&config_path, &json_bytes).map_err(|e| e.to_string())?;

    {
        let mut guard = state
            .config
            .write()
            .map_err(|e| format!("failed to write config: {e}"))?;
        *guard = config.clone();
    }

    // Propagate Auto-Todo configuration changes to the in-memory engine.
    if let Ok(mut eng) = state.auto_todo_engine.lock() {
        eng.update_config(config.auto_todo.clone());
    }

    // Update effective notes_dir and watcher if changed.
    if old_notes_dir != config.notes_dir {
        let new_notes_dir = resolve_notes_dir_from_config(&config);
        let _ = fs::create_dir_all(&new_notes_dir);
        if let Ok(mut nd) = state.notes_dir.write() {
            *nd = new_notes_dir.clone();
        }
        if let Ok(mut w_guard) = state.watcher.lock() {
            if let Some(watcher) = w_guard.as_mut() {
                let _ = watcher.watch_notes_dir(&new_notes_dir);
            }
        }
        // Immediately refresh ops alerts and today's todos for the new notes_dir.
        let alerts = if config.ops_daily.enabled {
            read_ops_daily(&new_notes_dir, &config.acknowledged_ops_alerts)
        } else {
            Vec::new()
        };
        state.broadcast_ops_alerts(&app, alerts);
        let today = state.current_logical_date();
        if let Ok(doc) = state.todo_store().read_document(today) {
            state.broadcast_todo_updated(
                &app,
                today.format("%Y-%m-%d").to_string(),
                TodoUpdateSource::Rollover,
                None,
                doc,
            );
        }
    }

    // Hot-reload global shortcut if changed.
    if old_shortcut != config.global_shortcut {
        let _ = windows::reload_global_shortcut(&app, &old_shortcut, &config.global_shortcut);
    }

    // Refresh tray pill (reflecting tray_icon_only or rollover hour changes).
    state.refresh_tray_pill(&app);

    // Trigger rescan if scan_roots changed.
    if old_roots != config.scan_roots {
        let _ = state.full_rescan_worktrees(&app).await;
    }

    Ok(config)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(rename_all = "snake_case")]
pub fn cmd_mutate_todo(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    action: String,
    date: Option<String>,
    todo_id: Option<String>,
    title: Option<String>,
    priority: Option<TodoPriority>,
    tags: Option<Vec<String>>,
    repo_binding: Option<RepoBinding>,
    expected_line_sha256: Option<String>,
    decision: Option<CarryoverDecision>,
) -> Result<TodoDocument, String> {
    let target_date = match date.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => parse_logical_date_str(raw).map_err(|e| e.to_string())?,
        None => state.current_logical_date(),
    };
    let date_str = target_date.format("%Y-%m-%d").to_string();

    let _write_guard = state
        .todo_write_lock
        .lock()
        .map_err(|e| format!("todo write lock poisoned: {e}"))?;
    let store = state.todo_store();

    let (mutated_id, doc) = match action.as_str() {
        "add" => {
            let raw_title = title.unwrap_or_default();
            let (item, doc) = store
                .add_todo(
                    target_date,
                    AddTodoRequest {
                        title: raw_title,
                        priority: priority.unwrap_or(TodoPriority::P1),
                        tags: tags.unwrap_or_default(),
                        repo_binding,
                        alert_id: None,
                        ..AddTodoRequest::default()
                    },
                )
                .map_err(|e| e.to_string())?;
            (Some(item.id), doc)
        }
        "toggle" => {
            let id = todo_id.ok_or_else(|| "todo_id is required for toggle".to_string())?;
            let current_doc = store
                .read_document(target_date)
                .map_err(|e| e.to_string())?;
            let current_status = current_doc
                .items
                .iter()
                .find(|it| it.id == id || it.display_index.to_string() == id)
                .map(|it| it.status)
                .ok_or_else(|| format!("todo '{id}' not found"))?;
            let next_status = if current_status == TodoStatus::Done {
                TodoStatus::Pending
            } else {
                TodoStatus::Done
            };
            let (item, _prev, doc) = store
                .patch_todo(
                    target_date,
                    PatchTodoRequest {
                        id_or_index: id,
                        expected_line_sha256,
                        new_status: Some(next_status),
                        repo_binding: None,
                        commit_sha: None,
                        append_note: None,
                    },
                )
                .map_err(|e| e.to_string())?;
            (Some(item.id), doc)
        }
        "doing" => {
            let id = todo_id.ok_or_else(|| "todo_id is required for doing".to_string())?;
            let current_doc = store
                .read_document(target_date)
                .map_err(|e| e.to_string())?;
            let current_status = current_doc
                .items
                .iter()
                .find(|it| it.id == id || it.display_index.to_string() == id)
                .map(|it| it.status)
                .ok_or_else(|| format!("todo '{id}' not found"))?;
            let next_status = if current_status == TodoStatus::Doing {
                TodoStatus::Pending
            } else {
                TodoStatus::Doing
            };
            let (item, _prev, doc) = store
                .patch_todo(
                    target_date,
                    PatchTodoRequest {
                        id_or_index: id,
                        expected_line_sha256,
                        new_status: Some(next_status),
                        repo_binding,
                        commit_sha: None,
                        append_note: None,
                    },
                )
                .map_err(|e| e.to_string())?;
            (Some(item.id), doc)
        }
        "edit" => {
            let id = todo_id.ok_or_else(|| "todo_id is required for edit".to_string())?;
            let (item, _prev, doc) = store
                .patch_todo(
                    target_date,
                    PatchTodoRequest {
                        id_or_index: id,
                        expected_line_sha256,
                        new_status: None,
                        repo_binding,
                        commit_sha: None,
                        append_note: title,
                    },
                )
                .map_err(|e| e.to_string())?;
            (Some(item.id), doc)
        }
        "triage" => {
            let id = todo_id.ok_or_else(|| "todo_id is required for triage".to_string())?;
            let dec = decision.ok_or_else(|| "decision is required for triage".to_string())?;
            let notes_dir = state.effective_notes_dir();
            let doc = apply_carryover_decision(
                &notes_dir,
                target_date,
                &id,
                dec,
                Some(Arc::clone(&state.hash_guard)),
            )
            .map_err(|e| e.to_string())?;
            (Some(id), doc)
        }
        other => {
            return Err(format!("unsupported todo mutation action '{other}'"));
        }
    };

    state.broadcast_todo_updated(
        &app,
        date_str,
        TodoUpdateSource::Ui,
        mutated_id,
        doc.clone(),
    );
    Ok(doc)
}

#[tauri::command(rename_all = "snake_case")]
pub fn cmd_accept_commit_suggest(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    todo_id: String,
    commit_sha: String,
    dismiss_only: bool,
) -> Result<Option<TodoDocument>, String> {
    if dismiss_only {
        return Ok(None);
    }

    let target_date = state.current_logical_date();
    let date_str = target_date.format("%Y-%m-%d").to_string();

    let _write_guard = state
        .todo_write_lock
        .lock()
        .map_err(|e| format!("todo write lock poisoned: {e}"))?;
    let store = state.todo_store();

    let (item, _prev, doc) = store
        .patch_todo(
            target_date,
            PatchTodoRequest {
                id_or_index: todo_id,
                expected_line_sha256: None,
                new_status: Some(TodoStatus::Done),
                repo_binding: None,
                commit_sha: Some(commit_sha),
                append_note: None,
            },
        )
        .map_err(|e| e.to_string())?;

    state.broadcast_todo_updated(
        &app,
        date_str,
        TodoUpdateSource::Ui,
        Some(item.id),
        doc.clone(),
    );
    Ok(Some(doc))
}

#[tauri::command(rename_all = "snake_case")]
pub fn cmd_promote_ops_alert(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    alert_id: String,
    target_repo: Option<String>,
    dismiss_only: bool,
) -> Result<TodoDocument, String> {
    let notes_dir = state.effective_notes_dir();
    let target_date = state.current_logical_date();
    let date_str = target_date.format("%Y-%m-%d").to_string();

    // Find matching alert from active cache or fresh read-only parse.
    let ack_ids = {
        let mut cfg = state
            .config
            .write()
            .map_err(|e| format!("config write lock failed: {e}"))?;
        if !cfg.acknowledged_ops_alerts.iter().any(|id| id == &alert_id) {
            cfg.acknowledged_ops_alerts.push(alert_id.clone());
        }
        let cloned = cfg.acknowledged_ops_alerts.clone();
        if let Ok(path) = state.config_path.read() {
            if let Ok(bytes) = serde_json::to_vec_pretty(&*cfg) {
                let _ = atomic_write_bytes(&path, &bytes);
            }
        }
        cloned
    };

    let fresh_alerts = read_ops_daily(&notes_dir, &ack_ids);
    let matched_alert = fresh_alerts
        .iter()
        .find(|a| a.alert_id == alert_id)
        .cloned();

    state.broadcast_ops_alerts(&app, fresh_alerts);

    let _write_guard = state
        .todo_write_lock
        .lock()
        .map_err(|e| format!("todo write lock poisoned: {e}"))?;

    if dismiss_only {
        let doc = state
            .todo_store()
            .read_document(target_date)
            .map_err(|e| e.to_string())?;
        return Ok(doc);
    }

    let alert =
        matched_alert.ok_or_else(|| format!("ops alert '{alert_id}' not found in ops-daily.md"))?;
    let inferred_repo = target_repo
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| alert.matched_repo.clone())
        .or_else(|| {
            let combined = format!("{} {}", alert.title, alert.body);
            infer_repo_from_text(&combined, &state.worktree_cache.snapshot())
        });
    let (item, doc) = promote_ops_alert_to_p0(
        &notes_dir,
        target_date,
        &alert,
        inferred_repo.as_deref(),
        Some(Arc::clone(&state.hash_guard)),
    )
    .map_err(|e| e.to_string())?;

    state.broadcast_todo_updated(
        &app,
        date_str,
        TodoUpdateSource::Ui,
        Some(item.id),
        doc.clone(),
    );
    Ok(doc)
}

/// Strictly read-only external launcher (zero Git write commands, zero shell interpolation).
#[tauri::command(rename_all = "snake_case")]
pub fn cmd_open_external(
    state: State<'_, Arc<AppState>>,
    target: ExternalTarget,
    path: String,
) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("目标路径不能为空".to_string());
    }
    let resolved = expand_tilde(trimmed);
    if !resolved.exists() {
        return Err(format!("目标文件或目录不存在：{}", resolved.display()));
    }

    let detected_agents = state
        .env_report
        .read()
        .map(|r| r.detected_agents.clone())
        .unwrap_or_default();

    let find_cli = |name: &str| -> Option<PathBuf> {
        detected_agents
            .iter()
            .find(|t| t.name == name)
            .map(|t| PathBuf::from(&t.path))
    };

    #[cfg(target_os = "macos")]
    {
        match target {
            ExternalTarget::OpenFile => spawn_detached("open", &[resolved.as_os_str()]),
            ExternalTarget::Finder => {
                if resolved.is_file() {
                    spawn_detached("open", &["-R".as_ref(), resolved.as_os_str()])
                } else {
                    spawn_detached("open", &[resolved.as_os_str()])
                }
            }
            ExternalTarget::Terminal => open_in_macos_terminal(&resolved),
            ExternalTarget::Antigravity => {
                if let Some(cli) = find_cli("antigravity").or_else(|| find_cli("agy")) {
                    spawn_detached(&cli, &[resolved.as_os_str()])
                } else if macos_app_exists("Antigravity") {
                    spawn_detached(
                        "open",
                        &["-a".as_ref(), "Antigravity".as_ref(), resolved.as_os_str()],
                    )
                } else if macos_app_exists("Antigravity IDE") {
                    spawn_detached(
                        "open",
                        &[
                            "-a".as_ref(),
                            "Antigravity IDE".as_ref(),
                            resolved.as_os_str(),
                        ],
                    )
                } else {
                    open_in_macos_terminal(&resolved)
                }
            }
            ExternalTarget::Codex => {
                if macos_app_exists("Codex") {
                    spawn_detached(
                        "open",
                        &["-a".as_ref(), "Codex".as_ref(), resolved.as_os_str()],
                    )
                } else {
                    open_in_macos_terminal(&resolved)
                }
            }
            ExternalTarget::ClaudeCode => open_in_preferred_terminal(&resolved),
            ExternalTarget::Cursor => {
                if let Some(cli) = find_cli("cursor") {
                    spawn_detached(&cli, &[resolved.as_os_str()])
                } else {
                    spawn_detached(
                        "open",
                        &["-a".as_ref(), "Cursor".as_ref(), resolved.as_os_str()],
                    )
                }
            }
            ExternalTarget::Dsh => {
                if macos_app_exists("DeepSeek Harness") {
                    spawn_detached(
                        "open",
                        &[
                            "-a".as_ref(),
                            "DeepSeek Harness".as_ref(),
                            resolved.as_os_str(),
                        ],
                    )
                } else {
                    open_in_macos_terminal(&resolved)
                }
            }
            ExternalTarget::OpenCode => {
                if macos_app_exists("OpenCode") {
                    spawn_detached(
                        "open",
                        &["-a".as_ref(), "OpenCode".as_ref(), resolved.as_os_str()],
                    )
                } else {
                    open_in_preferred_terminal(&resolved)
                }
            }
            ExternalTarget::Vscode => {
                if let Some(cli) = find_cli("code") {
                    spawn_detached(&cli, &[resolved.as_os_str()])
                } else {
                    spawn_detached(
                        "open",
                        &[
                            "-a".as_ref(),
                            "Visual Studio Code".as_ref(),
                            resolved.as_os_str(),
                        ],
                    )
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        let clean_path = dunce::simplified(&resolved);
        match target {
            ExternalTarget::OpenFile => windows_shell_open(&clean_path.to_string_lossy()),
            ExternalTarget::Finder => {
                if clean_path.is_file() {
                    windows_explorer_select(clean_path)
                } else {
                    spawn_detached("explorer.exe", &[clean_path.as_os_str()])
                }
            }
            ExternalTarget::Terminal => open_in_windows_terminal(clean_path),
            ExternalTarget::Antigravity => {
                if let Some(cli) = find_cli("antigravity").or_else(|| find_cli("agy")) {
                    spawn_windows_cli_or_exe(&cli, &[clean_path.as_os_str()])
                } else if let Some(exe) = windows_app_exe_path("Antigravity")
                    .or_else(|| windows_app_exe_path("Antigravity IDE"))
                {
                    spawn_windows_cli_or_exe(&exe, &[clean_path.as_os_str()])
                } else {
                    open_in_windows_terminal(clean_path)
                }
            }
            ExternalTarget::Codex => {
                if let Some(exe) = windows_app_exe_path("Codex") {
                    spawn_windows_cli_or_exe(&exe, &[clean_path.as_os_str()])
                } else {
                    open_in_windows_terminal(clean_path)
                }
            }
            ExternalTarget::ClaudeCode => open_in_windows_terminal(clean_path),
            ExternalTarget::Cursor => {
                if let Some(cli) = find_cli("cursor") {
                    spawn_windows_cli_or_exe(&cli, &[clean_path.as_os_str()])
                } else if let Some(exe) = windows_app_exe_path("Cursor") {
                    spawn_windows_cli_or_exe(&exe, &[clean_path.as_os_str()])
                } else {
                    open_in_windows_terminal(clean_path)
                }
            }
            ExternalTarget::Dsh => {
                if let Some(cli) = find_cli("dsh") {
                    spawn_windows_cli_or_exe(&cli, &[clean_path.as_os_str()])
                } else if let Some(exe) = windows_app_exe_path("DeepSeek Harness") {
                    spawn_windows_cli_or_exe(&exe, &[clean_path.as_os_str()])
                } else {
                    open_in_windows_terminal(clean_path)
                }
            }
            ExternalTarget::OpenCode => {
                if let Some(exe) = windows_app_exe_path("OpenCode") {
                    spawn_windows_cli_or_exe(&exe, &[clean_path.as_os_str()])
                } else {
                    open_in_windows_terminal(clean_path)
                }
            }
            ExternalTarget::Vscode => {
                if let Some(cli) = find_cli("code") {
                    spawn_windows_cli_or_exe(&cli, &[clean_path.as_os_str()])
                } else if let Some(exe) = windows_app_exe_path("Visual Studio Code") {
                    spawn_windows_cli_or_exe(&exe, &[clean_path.as_os_str()])
                } else {
                    open_in_windows_terminal(clean_path)
                }
            }
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (find_cli, target);
        Err("external launcher is currently implemented for macOS and Windows".to_string())
    }
}

/// 100% read-only deep progress inspection for a single worktree:
/// exact changed files, recent 8 commits with shortstat, and correlated live AI sessions.
#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_get_worktree_progress(
    state: State<'_, Arc<AppState>>,
    worktree_path: String,
) -> Result<WorktreeProgressDetail, String> {
    let trimmed = worktree_path.trim();
    if trimmed.is_empty() {
        return Err("worktree_path 不能为空".to_string());
    }

    let requested_pb = expand_tilde(trimmed);
    let requested_canon = fs::canonicalize(&requested_pb).unwrap_or_else(|_| requested_pb.clone());

    let wt = state
        .worktree_cache
        .snapshot()
        .into_iter()
        .find(|w| {
            if w.worktree_path == trimmed {
                return true;
            }
            let cand = PathBuf::from(&w.worktree_path);
            let cand_canon = fs::canonicalize(&cand).unwrap_or(cand);
            cand_canon == requested_canon
        })
        .ok_or_else(|| format!("未找到对应工作树：{trimmed}"))?;

    let matching_sessions = filter_sessions_for_worktree(&state.collect_active_sessions(), &wt);

    if state.demo_mode.load(Ordering::Relaxed) {
        return Ok(build_demo_worktree_progress(&wt, matching_sessions));
    }

    let engine = state
        .probe_engine
        .read()
        .map(|g| g.clone())
        .map_err(|e| format!("failed to read probe_engine: {e}"))?;

    let mut detail = engine
        .inspect_worktree_detail(&wt, 8)
        .await
        .map_err(|e| e.to_string())?;
    detail.active_sessions = matching_sessions;
    Ok(detail)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_rescan_worktrees(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    force_full: Option<bool>,
) -> Result<WorktreeDiffEvent, String> {
    let _ = force_full;
    state
        .full_rescan_worktrees(&app)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_generate_ship_log(
    state: State<'_, Arc<AppState>>,
    date: String,
    polish_cli: Option<String>,
) -> Result<ShipLogReport, String> {
    let _ = polish_cli;
    let parsed_date = parse_logical_date_str(&date).map_err(|e| e.to_string())?;
    let cfg = state
        .config
        .read()
        .map(|c| c.clone())
        .map_err(|e| format!("failed to read config: {e}"))?;
    let notes_dir = state.effective_notes_dir();

    let repo_paths: Vec<PathBuf> = state
        .worktree_cache
        .snapshot()
        .into_iter()
        .map(|wt| PathBuf::from(wt.main_repo_path))
        .collect();

    let git_binary = state
        .env_report
        .read()
        .ok()
        .and_then(|r| r.resolved_git_path.as_ref().map(PathBuf::from));

    let opts = ShipLogOptions {
        date: parsed_date,
        day_rollover_hour: cfg.day_rollover_hour,
        notes_dir,
        repo_paths,
        author_emails: cfg.git_author_emails,
        git_binary,
        polish_cli: None,
    };

    tokio::task::spawn_blocking(move || generate_ship_log(&opts))
        .await
        .map_err(|e| format!("ship log task failed: {e}"))?
        .map_err(|e| e.to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_env_self_check(
    state: State<'_, Arc<AppState>>,
) -> Result<EnvSelfCheckReport, String> {
    let report = tokio::task::spawn_blocking(|| MacOsEnvResolver::new().self_check())
        .await
        .map_err(|e| format!("env self-check task failed: {e}"))?;

    if let Ok(mut guard) = state.env_report.write() {
        *guard = report.clone();
    }
    Ok(report)
}

/// Alias for `cmd_env_self_check` to match both PRD & UI naming conventions.
#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_get_env_self_check(
    state: State<'_, Arc<AppState>>,
) -> Result<EnvSelfCheckReport, String> {
    cmd_env_self_check(state).await
}

/// One-click installer for `pingtodo` CLI into `~/.local/bin/pingtodo` (symlink on Unix,
/// `%USERPROFILE%\.local\bin\pingtodo.exe` copy on Windows).
#[tauri::command(rename_all = "snake_case")]
pub fn cmd_install_tb_cli(
    state: State<'_, Arc<AppState>>,
    target_dir: Option<String>,
) -> Result<InstallTbCliResult, String> {
    let dir_str = target_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("~/.local/bin");
    let dest_dir = expand_tilde(dir_str);
    fs::create_dir_all(&dest_dir)
        .map_err(|e| format!("failed to create {}: {e}", dest_dir.display()))?;

    let bin_filename = cli_binary_filename();
    let tb_source = locate_tb_binary().ok_or_else(|| {
        format!(
            "could not locate '{}' binary alongside PingTodo executable; build with `cargo build --bin {}` first",
            bin_filename,
            BrandConfig::CLI_BIN_NAME
        )
    })?;

    let link_path = dest_dir.join(&bin_filename);
    let already_same = fs::canonicalize(&tb_source)
        .ok()
        .zip(fs::canonicalize(&link_path).ok())
        .is_some_and(|(a, b)| a == b);

    if !already_same {
        if link_path.exists() || link_path.symlink_metadata().is_ok() {
            fs::remove_file(&link_path)
                .map_err(|e| format!("failed to replace existing {}: {e}", link_path.display()))?;
        }

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&tb_source, &link_path).map_err(|e| {
                format!(
                    "failed to symlink {} -> {}: {e}",
                    tb_source.display(),
                    link_path.display()
                )
            })?;
        }

        #[cfg(not(unix))]
        {
            fs::copy(&tb_source, &link_path).map_err(|e| {
                format!(
                    "failed to copy {} -> {}: {e}",
                    tb_source.display(),
                    link_path.display()
                )
            })?;
        }
    }

    // Refresh cached env_report so UI immediately sees `tb_in_path`.
    let report = MacOsEnvResolver::new().self_check();
    if let Ok(mut guard) = state.env_report.write() {
        *guard = report;
    }

    Ok(InstallTbCliResult {
        ok: true,
        path: link_path.to_string_lossy().into_owned(),
    })
}

#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_toggle_lan_server(
    state: State<'_, Arc<AppState>>,
    enable: bool,
    port: Option<u16>,
    ttl_minutes: Option<u32>,
) -> Result<LanStatus, String> {
    let mut lan = state.lan_server.lock().await;
    if enable {
        lan.start(Arc::clone(state.inner()), port, ttl_minutes)
            .await
    } else {
        Ok(lan.stop())
    }
}

#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_get_lan_status(state: State<'_, Arc<AppState>>) -> Result<LanStatus, String> {
    let mut lan = state.lan_server.lock().await;
    Ok(lan.status())
}

#[tauri::command(rename_all = "snake_case")]
pub fn cmd_open_cockpit(app: AppHandle) -> Result<(), String> {
    windows::show_cockpit_window(&app);
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub fn cmd_set_popover_pinned(
    state: State<'_, Arc<AppState>>,
    pinned: bool,
) -> Result<bool, String> {
    state.popover_pinned.store(pinned, Ordering::Relaxed);
    Ok(pinned)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_toggle_demo_mode(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<bool, String> {
    state
        .toggle_demo_mode(&app)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_list_agent_connectors(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<AgentConnectionStatus>, String> {
    let env_report = state
        .env_report
        .read()
        .map(|r| r.clone())
        .map_err(|e| format!("failed to read env_report: {e}"))?;
    let home_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));

    tokio::task::spawn_blocking(move || agent_connector::detect_all_agents(&env_report, &home_dir))
        .await
        .map_err(|e| format!("detect agents task failed: {e}"))
}

#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_connect_agent(
    state: State<'_, Arc<AppState>>,
    agent: AgentKind,
) -> Result<AgentConnectionStatus, String> {
    let tb_binary = locate_tb_binary().ok_or_else(|| {
        format!(
            "无法定位内置 '{}' 二进制文件，请先编译 release/debug 版本后再授权接入",
            BrandConfig::CLI_BIN_NAME
        )
    })?;
    let env_report = state
        .env_report
        .read()
        .map(|r| r.clone())
        .map_err(|e| format!("failed to read env_report: {e}"))?;
    let home_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));

    let result = tokio::task::spawn_blocking(move || {
        agent_connector::connect_agent(agent, &tb_binary, &env_report, &home_dir)
    })
    .await
    .map_err(|e| format!("connect agent task failed: {e}"))?
    .map_err(|e| e.to_string())?;
    state.invalidate_local_sessions_cache();
    Ok(result)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_disconnect_agent(
    state: State<'_, Arc<AppState>>,
    agent: AgentKind,
) -> Result<AgentConnectionStatus, String> {
    let env_report = state
        .env_report
        .read()
        .map(|r| r.clone())
        .map_err(|e| format!("failed to read env_report: {e}"))?;
    let home_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));

    let result = tokio::task::spawn_blocking(move || {
        agent_connector::disconnect_agent(agent, &env_report, &home_dir)
    })
    .await
    .map_err(|e| format!("disconnect agent task failed: {e}"))?
    .map_err(|e| e.to_string())?;
    state.invalidate_local_sessions_cache();
    Ok(result)
}

#[tauri::command(rename_all = "snake_case")]
pub fn cmd_resolve_auto_todo_suggest(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    suggestion_id: String,
    accept: bool,
) -> Result<Option<TodoDocument>, String> {
    let removed = {
        let mut guard = state
            .auto_todo_suggestions
            .write()
            .map_err(|e| format!("auto_todo_suggestions lock failed: {e}"))?;
        guard
            .iter()
            .position(|s| s.id == suggestion_id)
            .map(|pos| guard.remove(pos))
    };

    if !accept {
        return Ok(None);
    }

    let suggestion =
        removed.ok_or_else(|| format!("auto-todo suggestion '{suggestion_id}' not found"))?;
    let target_date = state.current_logical_date();
    let date_str = target_date.format("%Y-%m-%d").to_string();
    let repo_binding = suggestion.repo_name.as_ref().map(|r| RepoBinding {
        repo: r.clone(),
        branch: suggestion.branch.clone(),
    });

    let (mutated_id, doc) = {
        let _write_guard = state
            .todo_write_lock
            .lock()
            .map_err(|e| format!("todo write lock poisoned: {e}"))?;
        let store = state.todo_store();
        let (added, added_doc) = store
            .add_todo(
                target_date,
                AddTodoRequest {
                    title: suggestion.title.clone(),
                    priority: TodoPriority::P1,
                    tags: vec![suggestion.agent.cli_slug().to_string()],
                    repo_binding,
                    alert_id: None,
                    notes: suggestion.summary_note.clone().into_iter().collect(),
                    origin_agent: Some(suggestion.agent),
                    origin_session_id: suggestion.session_id.clone(),
                    origin_path: suggestion.origin_path.clone(),
                },
            )
            .map_err(|e| e.to_string())?;
        let new_id = added.id.clone();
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
            Ok((patched, _prev, doc)) => (patched.id, doc),
            Err(_) => (new_id, added_doc),
        }
    };

    if let Ok(mut eng) = state.auto_todo_engine.lock() {
        eng.register_active_task_id(
            suggestion.repo_name.as_deref(),
            suggestion.branch.as_deref(),
            suggestion.session_id.as_deref(),
            mutated_id.clone(),
        );
    }

    state.broadcast_todo_updated(
        &app,
        date_str,
        TodoUpdateSource::Ui,
        Some(mutated_id),
        doc.clone(),
    );
    Ok(Some(doc))
}

#[tauri::command(rename_all = "snake_case")]
pub fn cmd_resolve_waiting_review(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    review_id: String,
    action: String,
    priority: Option<TodoPriority>,
) -> Result<Option<TodoDocument>, String> {
    let trimmed_id = review_id.trim().to_string();
    if trimmed_id.is_empty() {
        return Err("review_id 不能为空".to_string());
    }

    if action != "dismiss" && action != "promote" {
        return Err(format!("不支持的待验收操作：'{action}'"));
    }

    // Locate the target review item before marking it dismissed.
    let matched_item = state
        .collect_waiting_reviews()
        .into_iter()
        .find(|it| it.id == trimmed_id);

    if action == "promote" && matched_item.is_none() {
        return Err(format!("待验收条目 '{trimmed_id}' 未找到或已被处理"));
    }

    // Persist dismissed review ID atomically in config (capped at 200).
    {
        let mut cfg = state
            .config
            .write()
            .map_err(|e| format!("config write lock failed: {e}"))?;
        push_dismissed_review_id(&mut cfg.dismissed_review_ids, trimmed_id.clone());
        if let Ok(path) = state.config_path.read() {
            let bytes = serde_json::to_vec_pretty(&*cfg)
                .map_err(|e| format!("serialize config failed: {e}"))?;
            atomic_write_bytes(&path, &bytes).map_err(|e| e.to_string())?;
        }
    }

    // Remove from in-memory hook review buffer if present.
    if let Ok(mut list) = state.hook_reviews.write() {
        list.retain(|it| it.id != trimmed_id);
    }

    if action == "dismiss" {
        // Zero touch to `todo.md`.
        state.broadcast_waiting_reviews(&app);
        return Ok(None);
    }

    let item = matched_item.expect("checked above");
    let target_date = state.current_logical_date();
    let date_str = target_date.format("%Y-%m-%d").to_string();

    let has_blocker = item
        .pending_blocker
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());

    let title = if has_blocker {
        if item.title.starts_with("[跟进]") {
            item.title.clone()
        } else {
            format!("[跟进] {}", item.title)
        }
    } else if item.title.starts_with("[验收]") {
        item.title.clone()
    } else {
        format!("[验收] {}", item.title)
    };
    let origin_agent = match item.source {
        ReviewItemSource::AntigravityArtifact | ReviewItemSource::AntigravityConversation => {
            AgentKind::Antigravity
        }
        ReviewItemSource::ClaudeCodeHook => AgentKind::ClaudeCode,
        ReviewItemSource::CodexHook | ReviewItemSource::CodexSession => AgentKind::Codex,
        ReviewItemSource::CursorHook => AgentKind::Cursor,
        ReviewItemSource::DshSession => AgentKind::Dsh,
        ReviewItemSource::OpenCodeSession | ReviewItemSource::OpenCodeHook => AgentKind::OpenCode,
    };
    let agent_tag = origin_agent.cli_slug();
    let repo_binding = item.repo_name.map(|repo| RepoBinding {
        repo,
        branch: item.branch,
    });
    let mut notes = Vec::new();
    if let Some(ref blocker) = item.pending_blocker {
        let trimmed = blocker.trim();
        if !trimmed.is_empty() {
            notes.push(format!("未完成 / 卡点：{trimmed}"));
        }
    }
    if !item.summary.trim().is_empty() {
        let prefix = if has_blocker { "已完成：" } else { "" };
        notes.push(format!("{prefix}{}", item.summary.trim()));
    }

    let (added, doc) = {
        let _write_guard = state
            .todo_write_lock
            .lock()
            .map_err(|e| format!("todo write lock poisoned: {e}"))?;
        state
            .todo_store()
            .add_todo(
                target_date,
                AddTodoRequest {
                    title,
                    priority: priority.unwrap_or(TodoPriority::P1),
                    tags: vec![agent_tag.to_string()],
                    repo_binding,
                    alert_id: None,
                    notes,
                    origin_agent: Some(origin_agent),
                    origin_session_id: item.session_id,
                    origin_path: item.target_path,
                },
            )
            .map_err(|e| e.to_string())?
    };

    state.broadcast_todo_updated(
        &app,
        date_str,
        TodoUpdateSource::Ui,
        Some(added.id),
        doc.clone(),
    );
    state.broadcast_waiting_reviews(&app);
    Ok(Some(doc))
}

/// Jump back to the originating conversation of a Waiting-Review item (without creating a new chat).
#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_focus_review_session(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    review_id: String,
) -> Result<HandoffResult, String> {
    let trimmed_id = review_id.trim();
    if trimmed_id.is_empty() {
        return Err("review_id 不能为空".to_string());
    }

    let item = state
        .collect_waiting_reviews()
        .into_iter()
        .find(|it| it.id == trimmed_id)
        .ok_or_else(|| format!("待验收条目 '{trimmed_id}' 未找到"))?;

    if !state.popover_pinned.load(Ordering::Relaxed) {
        if let Some(popover) = app.get_webview_window(windows::POPOVER_LABEL) {
            let _ = popover.hide();
        }
        windows::sync_watcher_visibility(&app, &state);
    }

    let origin_agent = match item.source {
        ReviewItemSource::AntigravityArtifact | ReviewItemSource::AntigravityConversation => {
            AgentKind::Antigravity
        }
        ReviewItemSource::ClaudeCodeHook => AgentKind::ClaudeCode,
        ReviewItemSource::CodexHook | ReviewItemSource::CodexSession => AgentKind::Codex,
        ReviewItemSource::CursorHook => AgentKind::Cursor,
        ReviewItemSource::DshSession => AgentKind::Dsh,
        ReviewItemSource::OpenCodeSession | ReviewItemSource::OpenCodeHook => AgentKind::OpenCode,
    };

    match origin_agent {
        AgentKind::Antigravity => {
            // Prefer exact verbatim query from cached local session index if session_id matches
            let session_query = item.session_id.as_deref().and_then(|sid| {
                state
                    .cached_local_sessions()
                    .into_iter()
                    .find(|s| s.session_id == sid)
                    .map(|s| s.search_query)
            });
            let raw_query = item
                .search_query
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.contains('…'))
                .map(String::from)
                .or(session_query)
                .unwrap_or_else(|| {
                    sidecar_core::session_matcher::build_verbatim_search_query(&item.title)
                });
            let display_title = item.title.clone();
            let q_clone = raw_query.clone();
            let outcome =
                tokio::task::spawn_blocking(move || jump_antigravity_to_conversation(&q_clone))
                    .await
                    .map_err(|e| format!("Antigravity 跳转任务执行失败: {e}"))?;

            Ok(build_antigravity_jump_result(
                outcome,
                &display_title,
                raw_query,
                None,
            ))
        }
        AgentKind::Codex | AgentKind::ClaudeCode => {
            let home_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
            let working_dir = item
                .target_path
                .as_deref()
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| home_dir.clone());
            let script = build_handoff_command_script(
                origin_agent,
                &working_dir,
                item.session_id.as_deref(),
                &item.title,
                None,
            );
            let script_path = write_handoff_command_script(&home_dir, &item.id, &script)?;
            launch_handoff_command_script(&script_path)?;
            let label = origin_agent.display_name().to_string();
            Ok(HandoffResult {
                agent: origin_agent,
                agent_label: label.clone(),
                resumed_session: item.session_id.is_some(),
                copied_prompt: false,
                message: format!("已在终端续接 {label} 原会话"),
                matched_session: None,
                copied_search_query: None,
            })
        }
        AgentKind::Cursor => {
            focus_desktop_app("Cursor")?;
            Ok(HandoffResult {
                agent: AgentKind::Cursor,
                agent_label: "Cursor".to_string(),
                resumed_session: false,
                copied_prompt: false,
                message: "已切回 Cursor 桌面端".to_string(),
                matched_session: None,
                copied_search_query: None,
            })
        }
        AgentKind::Dsh => {
            let copied = copy_text_to_clipboard(&item.title).is_ok();
            focus_desktop_app("DeepSeek Harness")?;
            Ok(HandoffResult {
                agent: AgentKind::Dsh,
                agent_label: "DSH".to_string(),
                resumed_session: true,
                copied_prompt: copied,
                message: format!(
                    "已切回 DSH（DeepSeek Harness）桌面端，原会话「{}」",
                    item.title
                ),
                matched_session: None,
                copied_search_query: Some(item.title.clone()),
            })
        }
        AgentKind::OpenCode => {
            let home_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
            let opencode_cli_dir = resolve_opencode_cli_dir(&state, &home_dir);
            if opencode_cli_dir.is_some() && item.session_id.is_some() {
                let working_dir = item
                    .target_path
                    .as_deref()
                    .map(PathBuf::from)
                    .filter(|p| p.is_dir())
                    .unwrap_or_else(|| home_dir.clone());
                let script = build_handoff_command_script(
                    AgentKind::OpenCode,
                    &working_dir,
                    item.session_id.as_deref(),
                    &item.title,
                    opencode_cli_dir.as_deref(),
                );
                let script_path = write_handoff_command_script(&home_dir, &item.id, &script)?;
                launch_handoff_command_script(&script_path)?;
                Ok(HandoffResult {
                    agent: AgentKind::OpenCode,
                    agent_label: "OpenCode".to_string(),
                    resumed_session: true,
                    copied_prompt: false,
                    message: format!("已在终端用 OpenCode 精确续接原会话「{}」", item.title),
                    matched_session: None,
                    copied_search_query: None,
                })
            } else {
                let copied = copy_text_to_clipboard(&item.title).is_ok();
                focus_desktop_app("OpenCode")?;
                Ok(HandoffResult {
                    agent: AgentKind::OpenCode,
                    agent_label: "OpenCode".to_string(),
                    resumed_session: false,
                    copied_prompt: copied,
                    message: format!("已切回 OpenCode 桌面端，原会话「{}」", item.title),
                    matched_session: None,
                    copied_search_query: Some(item.title.clone()),
                })
            }
        }
    }
}

#[tauri::command(rename_all = "snake_case")]
pub fn cmd_load_todo_date(
    state: State<'_, Arc<AppState>>,
    date: String,
) -> Result<TodoDocument, String> {
    let parsed_date = parse_logical_date_str(&date).map_err(|e| e.to_string())?;
    state
        .todo_store()
        .read_document(parsed_date)
        .map_err(|e| e.to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub fn cmd_carryover_from_yesterday(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<TodoDocument, String> {
    let target_date = state.current_logical_date();
    let date_str = target_date.format("%Y-%m-%d").to_string();
    let notes_dir = state.effective_notes_dir();

    let mut active_bindings: HashSet<(String, Option<String>)> = HashSet::new();
    for wt in state.worktree_cache.snapshot() {
        active_bindings.insert((wt.repo_name.clone(), Some(wt.branch.clone())));
        active_bindings.insert((wt.repo_name, None));
    }

    let (report, doc) = {
        let _write_guard = state
            .todo_write_lock
            .lock()
            .map_err(|e| format!("todo write lock poisoned: {e}"))?;
        carryover_into_empty_today(
            &notes_dir,
            target_date,
            &active_bindings,
            Some(Arc::clone(&state.hash_guard)),
        )
        .map_err(|e| e.to_string())?
    };

    if report.carried_count > 0 || report.created_new_file {
        state.broadcast_todo_updated(
            &app,
            date_str,
            TodoUpdateSource::Rollover,
            None,
            doc.clone(),
        );
    }

    Ok(doc)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_discover_local_paths() -> Result<LocalPathDiscovery, String> {
    let home_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    tokio::task::spawn_blocking(move || discover_suggested_roots(&home_dir))
        .await
        .map_err(|e| format!("discover local paths task failed: {e}"))
}

/// Zero-TCC-popup "哪儿来的回哪儿去" Todo-to-Agent direct handoff & origin session locator.
#[tauri::command(rename_all = "snake_case")]
pub async fn cmd_handoff_todo_to_agent(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    todo_id: String,
    override_agent: Option<AgentKind>,
    mode: Option<HandoffMode>,
    date: Option<String>,
) -> Result<HandoffResult, String> {
    let trimmed_id = todo_id.trim();
    if trimmed_id.is_empty() {
        return Err("todo_id 不能为空".to_string());
    }

    let handoff_mode = mode.unwrap_or(HandoffMode::ResumeOrigin);
    let target_date = match date.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => parse_logical_date_str(raw).map_err(|e| e.to_string())?,
        None => state.current_logical_date(),
    };
    let date_str = target_date.format("%Y-%m-%d").to_string();

    // 1. Locate todo; if currently Pending, losslessly promote to Doing ([~]) and broadcast.
    let item = {
        let _write_guard = state
            .todo_write_lock
            .lock()
            .map_err(|e| format!("todo write lock poisoned: {e}"))?;
        let store = state.todo_store();
        let doc = store
            .read_document(target_date)
            .map_err(|e| e.to_string())?;
        let found = doc
            .items
            .iter()
            .find(|it| it.id == trimmed_id || it.display_index.to_string() == trimmed_id)
            .cloned()
            .ok_or_else(|| format!("未找到待办事项 '{trimmed_id}'"))?;

        if found.status == TodoStatus::Pending {
            let (patched, _prev, next_doc) = store
                .patch_todo(
                    target_date,
                    PatchTodoRequest {
                        id_or_index: found.id.clone(),
                        expected_line_sha256: None,
                        new_status: Some(TodoStatus::Doing),
                        repo_binding: None,
                        commit_sha: None,
                        append_note: None,
                    },
                )
                .map_err(|e| e.to_string())?;
            state.broadcast_todo_updated(
                &app,
                date_str.clone(),
                TodoUpdateSource::Ui,
                Some(patched.id.clone()),
                next_doc,
            );
            patched
        } else {
            found
        }
    };

    let worktrees = state.worktree_cache.snapshot();
    let active_sessions = state.collect_active_sessions();
    let env_report = state
        .env_report
        .read()
        .map(|r| r.clone())
        .unwrap_or_else(|_| MacOsEnvResolver::new().self_check());
    let home_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let connectors = agent_connector::detect_all_agents(&env_report, &home_dir);
    let cfg = state.config.read().map(|c| c.clone()).unwrap_or_default();

    let inferred_repo = item
        .repo_binding
        .as_ref()
        .map(|rb| rb.repo.clone())
        .or_else(|| {
            let combined = format!("{} {}", item.title, item.notes.join(" "));
            infer_repo_from_text(&combined, &worktrees)
        });
    let bound_branch = item.repo_binding.as_ref().and_then(|rb| rb.branch.clone());

    // 2. Trace back the real originating conversation across Antigravity / Codex / Claude Code!
    let matched_session = state.match_single_todo_origin(&item, &date_str);

    // 3. Resolve target Agent: explicit override > matched origin session > heuristic fallback.
    let target_agent = if let Some(explicit) = override_agent {
        explicit
    } else if let Some(ref origin) = matched_session {
        origin.agent
    } else {
        resolve_handoff_agent(
            &item,
            None,
            inferred_repo.as_deref(),
            bound_branch.as_deref(),
            &active_sessions,
            &worktrees,
            &connectors,
        )
    };
    let agent_label = match target_agent {
        AgentKind::ClaudeCode => "Claude Code".to_string(),
        AgentKind::Codex => "Codex".to_string(),
        AgentKind::Antigravity => "Antigravity".to_string(),
        AgentKind::Cursor => "Cursor".to_string(),
        AgentKind::Dsh => "DSH".to_string(),
        AgentKind::OpenCode => "OpenCode".to_string(),
    };

    // 4. Resolve working directory (and whether a repository matched).
    let (working_dir, matched_repo_dir) = resolve_handoff_working_dir(
        &item,
        target_agent,
        inferred_repo.as_deref(),
        bound_branch.as_deref(),
        &worktrees,
        &cfg.scan_roots,
        &home_dir,
    );

    // 5. Assemble full handoff prompt (used for new chat, CLI fallback, or clipboard backup).
    let handoff_prompt = build_handoff_prompt(
        &item,
        inferred_repo.as_deref(),
        bound_branch.as_deref(),
        &working_dir,
    );

    // Auto-hide unpinned tray popover so the target Agent window comes cleanly to front.
    if !state.popover_pinned.load(Ordering::Relaxed) {
        if let Some(popover) = app.get_webview_window(windows::POPOVER_LABEL) {
            let _ = popover.hide();
        }
        windows::sync_watcher_visibility(&app, &state);
    }

    // Detect GUI desktop apps & CLIs.
    let has_antigravity_gui = desktop_app_exists("Antigravity");
    let has_cursor_gui = desktop_app_exists("Cursor");
    let has_claude_gui = desktop_app_exists("Claude");

    let has_claude_cli = env_report
        .detected_agents
        .iter()
        .any(|t| t.name == "claude");

    let opencode_cli_path = env_report
        .detected_agents
        .iter()
        .find(|t| t.name == "opencode")
        .map(|t| PathBuf::from(&t.path))
        .or_else(|| find_cli_in_dir(&home_dir.join(".opencode").join("bin"), "opencode"));

    let has_opencode_gui = desktop_app_exists("OpenCode");

    let agy_cli_path = env_report
        .detected_agents
        .iter()
        .find(|t| t.name == "agy")
        .map(|t| PathBuf::from(&t.path))
        .or_else(|| find_cli_in_dir(&home_dir.join(".local").join("bin"), "agy"));

    let matched_for_target = matched_session
        .as_ref()
        .filter(|m| m.agent == target_agent)
        .cloned();
    let resume_session_id: Option<String> = matched_for_target
        .as_ref()
        .map(|m| m.session_id.clone())
        .or_else(|| {
            if item.origin_agent == Some(target_agent) {
                item.origin_session_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
            } else {
                None
            }
        });

    // Helper closure for launching terminal CLI session (`claude` / `codex` / `agy`).
    let launch_cli = |cli_session_id: Option<&str>| -> Result<HandoffResult, String> {
        let copied_prompt = copy_text_to_clipboard(&handoff_prompt).is_ok();
        let cli_lookup_name = if target_agent == AgentKind::Antigravity {
            "agy"
        } else {
            target_agent.cli_slug()
        };
        let detected_cli_dir = env_report
            .detected_agents
            .iter()
            .find(|t| t.name == cli_lookup_name)
            .and_then(|t| Path::new(&t.path).parent())
            .map(|p| p.to_string_lossy().into_owned())
            .or_else(|| {
                if target_agent == AgentKind::OpenCode {
                    opencode_cli_path
                        .as_ref()
                        .and_then(|p| p.parent())
                        .map(|p| p.to_string_lossy().into_owned())
                } else {
                    agy_cli_path
                        .as_ref()
                        .and_then(|p| p.parent())
                        .map(|p| p.to_string_lossy().into_owned())
                }
            });

        let script_content = build_handoff_command_script(
            target_agent,
            &working_dir,
            cli_session_id,
            &handoff_prompt,
            detected_cli_dir.as_deref(),
        );
        let script_path = write_handoff_command_script(&home_dir, &item.id, &script_content)?;
        launch_handoff_command_script(&script_path)?;

        let resumed_session = cli_session_id.is_some();
        let message = if resumed_session {
            if let Some(ref m) = matched_for_target {
                format!("已在终端续接 {agent_label} 原会话「{}」", m.title)
            } else {
                format!("已在终端通过 {agent_label} 续接原会话")
            }
        } else {
            format!("已在终端拉起 {agent_label} 新会话并自动发入完整上下文")
        };

        Ok(HandoffResult {
            agent: target_agent,
            agent_label: agent_label.clone(),
            resumed_session,
            copied_prompt,
            message,
            matched_session: matched_for_target
                .clone()
                .or_else(|| matched_session.clone()),
            copied_search_query: None,
        })
    };

    // 6. Dispatch cleanly by explicit mode & agent capability:
    //    - `ResumeOrigin` (default): NEVER blindly create a new Antigravity/Cursor GUI chat!
    //      * Codex / Claude Code -> native CLI `--resume <sid>` directly into the origin session.
    //      * Antigravity GUI -> focus `Antigravity.app` + copy origin session title for `Cmd+K -> Cmd+V`.
    //      * Cursor GUI -> focus `Cursor.app` on the project folder + copy context.
    //    - `CliResume`: explicitly resume via terminal CLI (`agy --resume` / `codex resume` / `claude --resume`).
    //    - `NewChat`: explicitly open a brand-new conversation pre-filled with full context.
    match handoff_mode {
        HandoffMode::NewChat => {
            let copied_prompt = copy_text_to_clipboard(&handoff_prompt).is_ok();
            let use_gui_deeplink = (target_agent == AgentKind::Antigravity && has_antigravity_gui)
                || (target_agent == AgentKind::Cursor && has_cursor_gui)
                || (target_agent == AgentKind::ClaudeCode && !has_claude_cli && has_claude_gui);

            if use_gui_deeplink {
                if let Some(url) = build_gui_deeplink_url(target_agent, &handoff_prompt) {
                    launch_gui_deeplink_url(&url)?;
                    return Ok(HandoffResult {
                        agent: target_agent,
                        agent_label: agent_label.clone(),
                        resumed_session: false,
                        copied_prompt,
                        message: format!("已在 {agent_label} 桌面端新开对话并自动填入上下文"),
                        matched_session,
                        copied_search_query: None,
                    });
                }
            }

            if matches!(target_agent, AgentKind::ClaudeCode | AgentKind::Codex)
                || (target_agent == AgentKind::OpenCode && opencode_cli_path.is_some())
                || (target_agent == AgentKind::Antigravity && agy_cli_path.is_some())
            {
                return launch_cli(None);
            }

            launch_ide_agent(target_agent, &working_dir, &env_report)?;
            Ok(HandoffResult {
                agent: target_agent,
                agent_label,
                resumed_session: false,
                copied_prompt,
                message: format!("已打开项目并复制完整上下文（{PASTE_SHORTCUT} 即可发送）"),
                matched_session,
                copied_search_query: None,
            })
        }
        HandoffMode::CliResume => {
            if matches!(
                target_agent,
                AgentKind::ClaudeCode
                    | AgentKind::Codex
                    | AgentKind::Antigravity
                    | AgentKind::OpenCode
            ) {
                return launch_cli(resume_session_id.as_deref());
            }
            let copied_prompt = copy_text_to_clipboard(&handoff_prompt).is_ok();
            launch_ide_agent(target_agent, &working_dir, &env_report)?;
            Ok(HandoffResult {
                agent: target_agent,
                agent_label: agent_label.clone(),
                resumed_session: false,
                copied_prompt,
                message: format!("已切回 {agent_label} 桌面端并复制上下文"),
                matched_session,
                copied_search_query: None,
            })
        }
        HandoffMode::ResumeOrigin => match target_agent {
            AgentKind::Codex => launch_cli(resume_session_id.as_deref()),
            AgentKind::ClaudeCode => {
                if has_claude_cli {
                    launch_cli(resume_session_id.as_deref())
                } else if has_claude_gui {
                    let copied_prompt = copy_text_to_clipboard(&handoff_prompt).is_ok();
                    focus_desktop_app("Claude")?;
                    Ok(HandoffResult {
                        agent: target_agent,
                        agent_label,
                        resumed_session: false,
                        copied_prompt,
                        message: "已切回 Claude 桌面端（未新建对话，上下文已复制；如需新开对话请点右侧 ▾）"
                            .to_string(),
                        matched_session,
                        copied_search_query: None,
                    })
                } else {
                    launch_cli(resume_session_id.as_deref())
                }
            }
            AgentKind::Antigravity => {
                if has_antigravity_gui {
                    if let Some(ref m) = matched_for_target {
                        let query = if !m.search_query.trim().is_empty()
                            && !m.search_query.contains('…')
                        {
                            m.search_query.clone()
                        } else {
                            sidecar_core::session_matcher::build_verbatim_search_query(&m.title)
                        };
                        let q_clone = query.clone();
                        let outcome = tokio::task::spawn_blocking(move || {
                            jump_antigravity_to_conversation(&q_clone)
                        })
                        .await
                        .map_err(|e| format!("Antigravity 跳转任务执行失败: {e}"))?;

                        return Ok(build_antigravity_jump_result(
                            outcome,
                            &m.title,
                            query,
                            Some(m.clone()),
                        ));
                    }

                    focus_desktop_app("Antigravity")?;
                    let copied_prompt = copy_text_to_clipboard(&handoff_prompt).is_ok();
                    return Ok(HandoffResult {
                        agent: target_agent,
                        agent_label,
                        resumed_session: false,
                        copied_prompt,
                        message: "已切回 Antigravity 桌面端（暂未匹配到历史原会话，已复制上下文；如需新开对话请点右侧 ▾）".to_string(),
                        matched_session,
                        copied_search_query: None,
                    });
                }

                if agy_cli_path.is_some() {
                    return launch_cli(resume_session_id.as_deref());
                }

                let copied_prompt = copy_text_to_clipboard(&handoff_prompt).is_ok();
                launch_ide_agent(target_agent, &working_dir, &env_report)?;
                Ok(HandoffResult {
                    agent: target_agent,
                    agent_label,
                    resumed_session: false,
                    copied_prompt,
                    message: "已打开 Antigravity 并复制完整上下文".to_string(),
                    matched_session,
                    copied_search_query: None,
                })
            }
            AgentKind::Cursor => {
                let copied_prompt = copy_text_to_clipboard(&handoff_prompt).is_ok();
                let open_target_path = if matched_repo_dir {
                    working_dir.clone()
                } else if let Some(origin_raw) = item.origin_path.as_deref() {
                    let expanded = expand_tilde(origin_raw.trim());
                    if expanded.exists() {
                        expanded
                    } else {
                        working_dir.clone()
                    }
                } else {
                    working_dir.clone()
                };
                launch_ide_agent(target_agent, &open_target_path, &env_report)?;
                Ok(HandoffResult {
                    agent: target_agent,
                    agent_label,
                    resumed_session: false,
                    copied_prompt,
                    message: "已切回 Cursor 打开原项目目录（未新建对话；如需新开对话请点右侧 ▾）"
                        .to_string(),
                    matched_session,
                    copied_search_query: None,
                })
            }
            AgentKind::Dsh => {
                let copied_prompt = copy_text_to_clipboard(&handoff_prompt).is_ok();
                focus_desktop_app("DeepSeek Harness")?;
                let message = if let Some(ref m) = matched_for_target {
                    format!(
                        "已切回 DSH（DeepSeek Harness）桌面端，原会话「{}」（上下文已复制）",
                        m.title
                    )
                } else {
                    format!("已切回 DSH（DeepSeek Harness）桌面端（上下文已复制，{PASTE_SHORTCUT} 即可发送）")
                };
                Ok(HandoffResult {
                    agent: target_agent,
                    agent_label,
                    resumed_session: matched_for_target.is_some(),
                    copied_prompt,
                    message,
                    matched_session,
                    copied_search_query: matched_for_target
                        .as_ref()
                        .map(|m| m.search_query.clone()),
                })
            }
            AgentKind::OpenCode => {
                if opencode_cli_path.is_some() && resume_session_id.is_some() {
                    return launch_cli(resume_session_id.as_deref());
                }
                if has_opencode_gui {
                    let copied_prompt = copy_text_to_clipboard(&handoff_prompt).is_ok();
                    focus_desktop_app("OpenCode")?;
                    let message = if let Some(ref m) = matched_for_target {
                        format!(
                            "已切回 OpenCode 桌面端，原会话「{}」（上下文已复制）",
                            m.title
                        )
                    } else {
                        format!("已切回 OpenCode 桌面端（上下文已复制，{PASTE_SHORTCUT} 即可发送）")
                    };
                    return Ok(HandoffResult {
                        agent: target_agent,
                        agent_label,
                        resumed_session: matched_for_target.is_some(),
                        copied_prompt,
                        message,
                        matched_session,
                        copied_search_query: matched_for_target
                            .as_ref()
                            .map(|m| m.search_query.clone()),
                    });
                }
                launch_cli(resume_session_id.as_deref())
            }
        },
    }
}

/// RFC 3986 percent-encoding for URL query parameter values (UTF-8 safe).
pub fn percent_encode_query_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() * 2);
    for byte in raw.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            b => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0F) as usize] as char);
            }
        }
    }
    out
}

/// Build an official desktop GUI deep link pre-filled with the task handoff prompt.
///
/// Long prompts are safely truncated on a UTF-8 char boundary while full context remains
/// in the system clipboard.
pub fn build_gui_deeplink_url(agent: AgentKind, handoff_prompt: &str) -> Option<String> {
    const MAX_PROMPT_CHARS: usize = 1600;
    let prompt_for_url: String = if handoff_prompt.chars().count() > MAX_PROMPT_CHARS {
        let truncated: String = handoff_prompt.chars().take(MAX_PROMPT_CHARS).collect();
        format!("{truncated}\n\n（完整上下文已复制剪贴板，可直接 {PASTE_SHORTCUT} 补充）")
    } else {
        handoff_prompt.to_string()
    };
    let encoded = percent_encode_query_value(&prompt_for_url);

    match agent {
        AgentKind::Antigravity => Some(format!("antigravity://open?prompt={encoded}")),
        AgentKind::Cursor => Some(format!(
            "cursor://anysphere.cursor-deeplink/prompt?text={encoded}"
        )),
        AgentKind::ClaudeCode => Some(format!("claude://claude.ai/new?q={encoded}")),
        AgentKind::Codex | AgentKind::Dsh | AgentKind::OpenCode => None,
    }
}

fn launch_gui_deeplink_url(url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        spawn_detached("open", &[url.as_ref()])
    }

    #[cfg(target_os = "windows")]
    {
        windows_shell_open(url)
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = url;
        Err("GUI deeplink launcher is currently implemented for macOS and Windows".to_string())
    }
}

#[derive(Debug, Clone)]
enum AntigravityJumpOutcome {
    /// AppleScript drove `Cmd+K` -> paste verbatim phrase -> `Enter` directly into the conversation.
    #[cfg(target_os = "macos")]
    AutoNavigated { copied: bool },
    /// macOS Accessibility (`辅助功能`) permission has not been granted yet; opened settings & activated app.
    #[cfg(target_os = "macos")]
    NeedsAccessibilityPermission { copied: bool },
    /// Fallback activated Antigravity window with verbatim search phrase in clipboard.
    ActivatedOnly { copied: bool },
}

/// Automatically navigate `Antigravity` straight into the target conversation on macOS via `osascript`
/// (`Cmd + K` -> paste verbatim phrase -> `Enter`), or activate the window with the query copied on Windows.
fn jump_antigravity_to_conversation(verbatim_query: &str) -> AntigravityJumpOutcome {
    let copied = copy_text_to_clipboard(verbatim_query).is_ok();

    #[cfg(target_os = "macos")]
    {
        let _ = focus_desktop_app("Antigravity");
        if !copied || verbatim_query.trim().is_empty() {
            return AntigravityJumpOutcome::ActivatedOnly { copied };
        }

        let applescript = r#"
tell application "Antigravity" to activate
delay 0.25
tell application "System Events"
    set frontmost of process "Antigravity" to true
    keystroke "k" using {command down}
    delay 0.22
    keystroke "a" using {command down}
    keystroke "v" using {command down}
    delay 0.85
    set frontmost of process "Antigravity" to true
    key code 36
end tell
"#;

        match Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(applescript)
            .output()
        {
            Ok(out) if out.status.success() => AntigravityJumpOutcome::AutoNavigated { copied },
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).to_ascii_lowercase();
                if stderr.contains("1002")
                    || stderr.contains("-1719")
                    || stderr.contains("-25211")
                    || stderr.contains("assistive")
                    || stderr.contains("not allowed")
                    || stderr.contains("不允许")
                {
                    let _ = spawn_detached(
                        "open",
                        &[
                            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
                                .as_ref(),
                        ],
                    );
                    AntigravityJumpOutcome::NeedsAccessibilityPermission { copied }
                } else {
                    AntigravityJumpOutcome::ActivatedOnly { copied }
                }
            }
            Err(_) => AntigravityJumpOutcome::ActivatedOnly { copied },
        }
    }

    #[cfg(target_os = "windows")]
    {
        let _ = focus_desktop_app("Antigravity");
        AntigravityJumpOutcome::ActivatedOnly { copied }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        AntigravityJumpOutcome::ActivatedOnly { copied }
    }
}

fn build_antigravity_jump_result(
    outcome: AntigravityJumpOutcome,
    display_title: &str,
    query: String,
    matched_session: Option<sidecar_core::MatchedOriginSession>,
) -> HandoffResult {
    let (copied_prompt, message) = match outcome {
        #[cfg(target_os = "macos")]
        AntigravityJumpOutcome::AutoNavigated { copied } => (
            copied,
            format!("已自动切回 Antigravity 原会话「{display_title}」"),
        ),
        #[cfg(target_os = "macos")]
        AntigravityJumpOutcome::NeedsAccessibilityPermission { copied } => (
            copied,
            format!(
                "首次自动跳回会话需在刚弹出的系统「辅助功能」中勾选允许当前终端/PingTodo（授权一次永久自动直达；本次按 {PALETTE_SHORTCUT} 回车即可进「{display_title}」）"
            ),
        ),
        AntigravityJumpOutcome::ActivatedOnly { copied } => (
            copied,
            format!(
                "已切回 Antigravity，原会话「{display_title}」（精准词「{query}」已复制，按 {PALETTE_SHORTCUT} 回车直达）"
            ),
        ),
    };

    HandoffResult {
        agent: AgentKind::Antigravity,
        agent_label: "Antigravity".to_string(),
        resumed_session: true,
        copied_prompt,
        message,
        matched_session,
        copied_search_query: Some(query),
    }
}

fn focus_desktop_app(app_name: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        spawn_detached("open", &["-a".as_ref(), app_name.as_ref()])
    }

    #[cfg(target_os = "windows")]
    {
        if windows_app_activate(app_name) {
            return Ok(());
        }
        if let Some(exe) = windows_app_exe_path(app_name) {
            return spawn_windows_cli_or_exe(&exe, &[]);
        }
        Err(format!(
            "未在本机检测到 {app_name} 桌面端，请手动切换窗口（上下文已复制，按 {PASTE_SHORTCUT} 即可发送）"
        ))
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = app_name;
        Err("GUI app focus is currently implemented for macOS and Windows".to_string())
    }
}

/// Escape an arbitrary UTF-8 string into a POSIX shell single-quoted literal `'...'`.
///
/// Inside single quotes in POSIX `sh` / `zsh`, newlines, backticks, `$(...)`, `$VAR`,
/// backslashes, double quotes, globs, and multi-byte UTF-8 are 100% literal; only `'`
/// requires closing and escaping as `'\''` (NUL bytes are stripped defensively).
pub fn posix_single_quote(raw: &str) -> String {
    let clean = raw.replace('\0', "");
    format!("'{}'", clean.replace('\'', "'\\''"))
}

/// Escape an arbitrary UTF-8 string into a PowerShell single-quoted literal `'...'`.
///
/// Inside PowerShell single quotes, `$VAR`, `$(...)`, backticks, double quotes, and
/// newlines are literal; only `'` must be doubled as `''` (NUL bytes stripped defensively).
pub fn powershell_single_quote(raw: &str) -> String {
    let clean = raw.replace('\0', "");
    format!("'{}'", clean.replace('\'', "''"))
}

/// Build the `#!/bin/zsh` `.command` script for zero-TCC-popup macOS CLI handoff.
pub fn build_handoff_posix_script(
    agent: AgentKind,
    working_dir: &Path,
    session_id: Option<&str>,
    handoff_prompt: &str,
    detected_cli_dir: Option<&str>,
) -> String {
    let mut script = String::with_capacity(handoff_prompt.len() + 384);
    script.push_str("#!/bin/zsh\n");
    script.push_str(
        "export PATH=\"$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$HOME/.cargo/bin:$HOME/.bun/bin:$PATH\"\n",
    );
    if let Some(dir) = detected_cli_dir.map(str::trim).filter(|s| !s.is_empty()) {
        script.push_str(&format!(
            "export PATH={}:\"$PATH\"\n",
            posix_single_quote(dir)
        ));
    }

    let dir_str = working_dir.to_string_lossy();
    script.push_str(&format!(
        "cd {} || cd \"$HOME\"\n",
        posix_single_quote(&dir_str)
    ));

    let quoted_prompt = posix_single_quote(handoff_prompt);
    let sid_opt = session_id.map(str::trim).filter(|s| !s.is_empty());

    match agent {
        AgentKind::ClaudeCode => {
            if let Some(sid) = sid_opt {
                let quoted_sid = posix_single_quote(sid);
                script.push_str(&format!(
                    "'claude' --resume {quoted_sid} || 'claude' {quoted_prompt}\n"
                ));
            } else {
                script.push_str(&format!("'claude' {quoted_prompt}\n"));
            }
        }
        AgentKind::Codex => {
            if let Some(sid) = sid_opt {
                let quoted_sid = posix_single_quote(sid);
                script.push_str(&format!(
                    "'codex' resume {quoted_sid} || 'codex' {quoted_prompt}\n"
                ));
            } else {
                script.push_str(&format!("'codex' {quoted_prompt}\n"));
            }
        }
        AgentKind::Antigravity => {
            if let Some(sid) = sid_opt {
                let quoted_sid = posix_single_quote(sid);
                script.push_str(&format!(
                    "'agy' --resume {quoted_sid} || 'agy' -i {quoted_prompt}\n"
                ));
            } else {
                script.push_str(&format!("'agy' -i {quoted_prompt}\n"));
            }
        }
        AgentKind::OpenCode => {
            if let Some(sid) = sid_opt {
                let quoted_sid = posix_single_quote(sid);
                script.push_str(&format!(
                    "'opencode' --session {quoted_sid} || 'opencode' --prompt {quoted_prompt}\n"
                ));
            } else {
                script.push_str(&format!("'opencode' --prompt {quoted_prompt}\n"));
            }
        }
        AgentKind::Cursor | AgentKind::Dsh => {}
    }

    script.push_str("export SHELL=\"${SHELL:-/bin/zsh}\"\n");
    script.push_str("exec \"$SHELL\" -l\n");
    script
}

/// Build a UTF-8 PowerShell `.ps1` handoff script for Windows Terminal / PowerShell launch.
pub fn build_handoff_powershell_script(
    agent: AgentKind,
    working_dir: &Path,
    session_id: Option<&str>,
    handoff_prompt: &str,
    detected_cli_dir: Option<&str>,
) -> String {
    let mut script = String::with_capacity(handoff_prompt.len() + 512);
    script.push_str("[Console]::InputEncoding = [System.Text.Encoding]::UTF8\r\n");
    script.push_str("[Console]::OutputEncoding = [System.Text.Encoding]::UTF8\r\n");
    script.push_str("$OutputEncoding = [System.Text.Encoding]::UTF8\r\n");
    script.push_str(
        "$env:PATH = \"$env:USERPROFILE\\.local\\bin;$env:USERPROFILE\\.opencode\\bin;$env:USERPROFILE\\.cargo\\bin;$env:APPDATA\\npm;$env:PATH\"\r\n",
    );
    if let Some(dir) = detected_cli_dir.map(str::trim).filter(|s| !s.is_empty()) {
        script.push_str(&format!(
            "$env:PATH = {} + ';' + $env:PATH\r\n",
            powershell_single_quote(dir)
        ));
    }

    let dir_str = working_dir.to_string_lossy();
    script.push_str(&format!(
        "try {{\r\n    Set-Location -LiteralPath {} -ErrorAction Stop\r\n}} catch {{\r\n    Set-Location -LiteralPath $env:USERPROFILE\r\n}}\r\n",
        powershell_single_quote(&dir_str)
    ));

    let quoted_prompt = powershell_single_quote(handoff_prompt);
    script.push_str(&format!("$pingtodoPrompt = {quoted_prompt}\r\n"));
    let sid_opt = session_id.map(str::trim).filter(|s| !s.is_empty());

    match agent {
        AgentKind::ClaudeCode => {
            if let Some(sid) = sid_opt {
                let quoted_sid = powershell_single_quote(sid);
                script.push_str(&format!(
                    "& 'claude' '--resume' {quoted_sid}\r\nif (-not $? -or $LASTEXITCODE -ne 0) {{\r\n    & 'claude' $pingtodoPrompt\r\n}}\r\n"
                ));
            } else {
                script.push_str("& 'claude' $pingtodoPrompt\r\n");
            }
        }
        AgentKind::Codex => {
            if let Some(sid) = sid_opt {
                let quoted_sid = powershell_single_quote(sid);
                script.push_str(&format!(
                    "& 'codex' 'resume' {quoted_sid}\r\nif (-not $? -or $LASTEXITCODE -ne 0) {{\r\n    & 'codex' $pingtodoPrompt\r\n}}\r\n"
                ));
            } else {
                script.push_str("& 'codex' $pingtodoPrompt\r\n");
            }
        }
        AgentKind::Antigravity => {
            if let Some(sid) = sid_opt {
                let quoted_sid = powershell_single_quote(sid);
                script.push_str(&format!(
                    "& 'agy' '--resume' {quoted_sid}\r\nif (-not $? -or $LASTEXITCODE -ne 0) {{\r\n    & 'agy' '-i' $pingtodoPrompt\r\n}}\r\n"
                ));
            } else {
                script.push_str("& 'agy' '-i' $pingtodoPrompt\r\n");
            }
        }
        AgentKind::OpenCode => {
            if let Some(sid) = sid_opt {
                let quoted_sid = powershell_single_quote(sid);
                script.push_str(&format!(
                    "& 'opencode' '--session' {quoted_sid}\r\nif (-not $? -or $LASTEXITCODE -ne 0) {{\r\n    & 'opencode' '--prompt' $pingtodoPrompt\r\n}}\r\n"
                ));
            } else {
                script.push_str("& 'opencode' '--prompt' $pingtodoPrompt\r\n");
            }
        }
        AgentKind::Cursor | AgentKind::Dsh => {}
    }

    script
}

/// Build the platform-native CLI handoff script (`#!/bin/zsh` `.command` on macOS/Unix,
/// PowerShell `.ps1` on Windows).
pub fn build_handoff_command_script(
    agent: AgentKind,
    working_dir: &Path,
    session_id: Option<&str>,
    handoff_prompt: &str,
    detected_cli_dir: Option<&str>,
) -> String {
    #[cfg(target_os = "windows")]
    {
        build_handoff_powershell_script(
            agent,
            working_dir,
            session_id,
            handoff_prompt,
            detected_cli_dir,
        )
    }

    #[cfg(not(target_os = "windows"))]
    {
        build_handoff_posix_script(
            agent,
            working_dir,
            session_id,
            handoff_prompt,
            detected_cli_dir,
        )
    }
}

fn write_handoff_command_script(
    home_dir: &Path,
    todo_id: &str,
    script_content: &str,
) -> Result<PathBuf, String> {
    let launch_dir = BrandConfig::config_dir(home_dir).join("launch");
    fs::create_dir_all(&launch_dir)
        .map_err(|e| format!("无法创建启动目录 {}: {e}", launch_dir.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&launch_dir, fs::Permissions::from_mode(0o700));
    }

    let safe_id: String = todo_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let short_id = if safe_id.trim_matches('-').is_empty() {
        "task".to_string()
    } else {
        safe_id
    };

    #[cfg(target_os = "windows")]
    {
        let script_path = launch_dir.join(format!("handoff-{short_id}.ps1"));
        let mut bytes = Vec::with_capacity(3 + script_content.len());
        // UTF-8 BOM guarantees Windows PowerShell 5.1 decodes Chinese prompts without mojibake.
        if !script_content.starts_with('\u{FEFF}') {
            bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        }
        bytes.extend_from_slice(script_content.as_bytes());
        atomic_write_bytes(&script_path, &bytes).map_err(|e| e.to_string())?;
        Ok(script_path)
    }

    #[cfg(not(target_os = "windows"))]
    {
        let script_path = launch_dir.join(format!("handoff-{short_id}.command"));
        atomic_write_bytes(&script_path, script_content.as_bytes()).map_err(|e| e.to_string())?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).map_err(|e| {
                format!("无法设置启动脚本可执行权限 {}: {e}", script_path.display())
            })?;
        }

        Ok(script_path)
    }
}

fn launch_handoff_command_script(script_path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        if macos_app_exists("iTerm")
            && spawn_detached(
                "open",
                &["-a".as_ref(), "iTerm".as_ref(), script_path.as_os_str()],
            )
            .is_ok()
        {
            return Ok(());
        }
        if macos_app_exists("Ghostty")
            && spawn_detached(
                "open",
                &[
                    "-na".as_ref(),
                    "Ghostty".as_ref(),
                    "--args".as_ref(),
                    "-e".as_ref(),
                    "/bin/zsh".as_ref(),
                    script_path.as_os_str(),
                ],
            )
            .is_ok()
        {
            return Ok(());
        }
        // Explicitly target macOS Terminal.app so `.command` never opens in a code editor!
        spawn_detached(
            "open",
            &["-a".as_ref(), "Terminal".as_ref(), script_path.as_os_str()],
        )
    }

    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        let clean_script = dunce::simplified(script_path);
        let wt_args = [
            OsStr::new("new-tab"),
            OsStr::new("powershell.exe"),
            OsStr::new("-NoExit"),
            OsStr::new("-ExecutionPolicy"),
            OsStr::new("Bypass"),
            OsStr::new("-File"),
            clean_script.as_os_str(),
        ];
        if spawn_detached("wt.exe", &wt_args).is_ok() {
            return Ok(());
        }

        let ps_args = [
            OsStr::new("-NoExit"),
            OsStr::new("-ExecutionPolicy"),
            OsStr::new("Bypass"),
            OsStr::new("-File"),
            clean_script.as_os_str(),
        ];
        spawn_interactive_console("powershell.exe", &ps_args)
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = script_path;
        Err("handoff script launcher is currently implemented for macOS and Windows".to_string())
    }
}

fn launch_ide_agent(
    agent: AgentKind,
    target_path: &Path,
    env_report: &EnvSelfCheckReport,
) -> Result<(), String> {
    let find_cli = |name: &str| -> Option<PathBuf> {
        env_report
            .detected_agents
            .iter()
            .find(|t| t.name == name)
            .map(|t| PathBuf::from(&t.path))
    };

    #[cfg(target_os = "macos")]
    {
        match agent {
            AgentKind::Antigravity => {
                if let Some(cli) = find_cli("antigravity").or_else(|| find_cli("agy")) {
                    spawn_detached(&cli, &[target_path.as_os_str()])
                } else if macos_app_exists("Antigravity") {
                    spawn_detached(
                        "open",
                        &[
                            "-a".as_ref(),
                            "Antigravity".as_ref(),
                            target_path.as_os_str(),
                        ],
                    )
                } else if macos_app_exists("Antigravity IDE") {
                    spawn_detached(
                        "open",
                        &[
                            "-a".as_ref(),
                            "Antigravity IDE".as_ref(),
                            target_path.as_os_str(),
                        ],
                    )
                } else {
                    spawn_detached("open", &[target_path.as_os_str()])
                }
            }
            AgentKind::Cursor => {
                if let Some(cli) = find_cli("cursor") {
                    spawn_detached(&cli, &[target_path.as_os_str()])
                } else if macos_app_exists("Cursor") {
                    spawn_detached(
                        "open",
                        &["-a".as_ref(), "Cursor".as_ref(), target_path.as_os_str()],
                    )
                } else {
                    spawn_detached("open", &[target_path.as_os_str()])
                }
            }
            AgentKind::Dsh => {
                if macos_app_exists("DeepSeek Harness") {
                    spawn_detached("open", &["-a".as_ref(), "DeepSeek Harness".as_ref()])
                } else {
                    spawn_detached("open", &[target_path.as_os_str()])
                }
            }
            AgentKind::OpenCode => {
                if macos_app_exists("OpenCode") {
                    spawn_detached(
                        "open",
                        &["-a".as_ref(), "OpenCode".as_ref(), target_path.as_os_str()],
                    )
                } else {
                    open_in_preferred_terminal(target_path)
                }
            }
            AgentKind::ClaudeCode | AgentKind::Codex => open_in_preferred_terminal(target_path),
        }
    }

    #[cfg(target_os = "windows")]
    {
        let clean_path = dunce::simplified(target_path);
        match agent {
            AgentKind::Antigravity => {
                if let Some(cli) = find_cli("antigravity").or_else(|| find_cli("agy")) {
                    spawn_windows_cli_or_exe(&cli, &[clean_path.as_os_str()])
                } else if let Some(exe) = windows_app_exe_path("Antigravity")
                    .or_else(|| windows_app_exe_path("Antigravity IDE"))
                {
                    spawn_windows_cli_or_exe(&exe, &[clean_path.as_os_str()])
                } else {
                    windows_shell_open(&clean_path.to_string_lossy())
                }
            }
            AgentKind::Cursor => {
                if let Some(cli) = find_cli("cursor") {
                    spawn_windows_cli_or_exe(&cli, &[clean_path.as_os_str()])
                } else if let Some(exe) = windows_app_exe_path("Cursor") {
                    spawn_windows_cli_or_exe(&exe, &[clean_path.as_os_str()])
                } else {
                    windows_shell_open(&clean_path.to_string_lossy())
                }
            }
            AgentKind::Dsh => {
                if let Some(cli) = find_cli("dsh") {
                    spawn_windows_cli_or_exe(&cli, &[clean_path.as_os_str()])
                } else if let Some(exe) = windows_app_exe_path("DeepSeek Harness") {
                    spawn_windows_cli_or_exe(&exe, &[clean_path.as_os_str()])
                } else {
                    windows_shell_open(&clean_path.to_string_lossy())
                }
            }
            AgentKind::OpenCode => {
                if let Some(exe) = windows_app_exe_path("OpenCode") {
                    spawn_windows_cli_or_exe(&exe, &[clean_path.as_os_str()])
                } else {
                    open_in_windows_terminal(clean_path)
                }
            }
            AgentKind::ClaudeCode | AgentKind::Codex => open_in_windows_terminal(clean_path),
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (agent, target_path, find_cli);
        Err("IDE launcher is currently implemented for macOS and Windows".to_string())
    }
}

pub(crate) fn resolve_handoff_agent(
    item: &TodoItem,
    override_agent: Option<AgentKind>,
    repo_name: Option<&str>,
    branch: Option<&str>,
    active_sessions: &[ActiveAgentSession],
    worktrees: &[RepoWorktreeStatus],
    connectors: &[AgentConnectionStatus],
) -> AgentKind {
    // 1. Explicit user override from Split-Button `▾` menu
    if let Some(explicit) = override_agent {
        return explicit;
    }

    // 2. Lossless `origin_agent` stored on the Todo
    if let Some(origin) = item.origin_agent {
        return origin;
    }

    // 2b. Explicit agent tag (`#claude`, `#codex`, `#antigravity`, `#cursor`, `#auto/claude`, etc.)
    for tag in &item.tags {
        let slug = tag.trim().strip_prefix("auto/").unwrap_or(tag.trim());
        if let Some(kind) = AgentKind::from_cli_str(slug) {
            return kind;
        }
    }

    // 3. Most recently active `ActiveAgentSession` or worktree `SourceTool` on the bound/inferred repo
    if let Some(repo) = repo_name {
        if let Some(branch_name) = branch.filter(|b| !b.is_empty()) {
            if let Some(sess) = active_sessions.iter().find(|s| {
                s.repo_name
                    .as_deref()
                    .is_some_and(|r| r.eq_ignore_ascii_case(repo))
                    && s.branch.as_deref() == Some(branch_name)
            }) {
                return sess.agent;
            }
        }
        if let Some(sess) = active_sessions.iter().find(|s| {
            s.repo_name
                .as_deref()
                .is_some_and(|r| r.eq_ignore_ascii_case(repo))
        }) {
            return sess.agent;
        }

        let mut matching_wts: Vec<&RepoWorktreeStatus> = worktrees
            .iter()
            .filter(|w| w.repo_name.eq_ignore_ascii_case(repo) && !w.is_orphan)
            .collect();
        matching_wts.sort_by_key(|b| std::cmp::Reverse(b.last_activity_at));

        if let Some(branch_name) = branch.filter(|b| !b.is_empty()) {
            if let Some(kind) = matching_wts
                .iter()
                .find(|w| w.branch == branch_name)
                .and_then(|w| source_tool_to_agent_kind(w.source_tool))
            {
                return kind;
            }
        }
        if let Some(kind) = matching_wts
            .iter()
            .find_map(|w| source_tool_to_agent_kind(w.source_tool))
        {
            return kind;
        }
    }

    // 4. Fallback: first connected (or installed) primary local Agent
    let priority_order = [
        AgentKind::ClaudeCode,
        AgentKind::Codex,
        AgentKind::Antigravity,
        AgentKind::Dsh,
        AgentKind::OpenCode,
        AgentKind::Cursor,
    ];
    for candidate in priority_order {
        if connectors
            .iter()
            .any(|c| c.agent == candidate && c.installed && (c.mcp_connected || c.hooks_connected))
        {
            return candidate;
        }
    }
    for candidate in priority_order {
        if connectors
            .iter()
            .any(|c| c.agent == candidate && c.installed)
        {
            return candidate;
        }
    }

    AgentKind::ClaudeCode
}

fn resolve_opencode_cli_dir(state: &Arc<AppState>, home_dir: &Path) -> Option<String> {
    if let Ok(report) = state.env_report.read() {
        if let Some(tool) = report.detected_agents.iter().find(|t| t.name == "opencode") {
            if let Some(parent) = Path::new(&tool.path).parent() {
                return Some(parent.to_string_lossy().into_owned());
            }
        }
    }
    if let Some(local_bin) = find_cli_in_dir(&home_dir.join(".opencode").join("bin"), "opencode") {
        return local_bin.parent().map(|p| p.to_string_lossy().into_owned());
    }
    None
}

fn source_tool_to_agent_kind(tool: SourceTool) -> Option<AgentKind> {
    match tool {
        SourceTool::ClaudeCode => Some(AgentKind::ClaudeCode),
        SourceTool::Codex => Some(AgentKind::Codex),
        SourceTool::Cursor => Some(AgentKind::Cursor),
        SourceTool::Dsh => Some(AgentKind::Dsh),
        SourceTool::OpenCode => Some(AgentKind::OpenCode),
        SourceTool::MainWorktree
        | SourceTool::VibeKanban
        | SourceTool::GrokBuild
        | SourceTool::GitCli => None,
    }
}

fn resolve_handoff_working_dir(
    item: &TodoItem,
    target_agent: AgentKind,
    repo_name: Option<&str>,
    branch: Option<&str>,
    worktrees: &[RepoWorktreeStatus],
    scan_roots: &[PathBuf],
    home_dir: &Path,
) -> (PathBuf, bool) {
    if let Some(repo) = repo_name {
        let mut repo_wts: Vec<&RepoWorktreeStatus> = worktrees
            .iter()
            .filter(|w| w.repo_name.eq_ignore_ascii_case(repo))
            .collect();
        repo_wts.sort_by_key(|b| std::cmp::Reverse(b.last_activity_at));

        // 1a. Exact branch match with existing directory
        if let Some(branch_name) = branch.filter(|b| !b.is_empty()) {
            for wt in &repo_wts {
                if wt.branch == branch_name {
                    let pb = PathBuf::from(&wt.worktree_path);
                    if pb.is_dir() {
                        return (pb, true);
                    }
                }
            }
        }

        // 1b. Worktree matching target agent tool (when non-orphan and existing)
        for wt in &repo_wts {
            if !wt.is_orphan && source_tool_to_agent_kind(wt.source_tool) == Some(target_agent) {
                let pb = PathBuf::from(&wt.worktree_path);
                if pb.is_dir() {
                    return (pb, true);
                }
            }
        }

        // 1c. Main worktree of the repository
        for wt in &repo_wts {
            if wt.source_tool == SourceTool::MainWorktree {
                let pb = PathBuf::from(&wt.worktree_path);
                if pb.is_dir() {
                    return (pb, true);
                }
            }
        }

        // 1d. Any existing worktree_path or main_repo_path for the repository
        for wt in &repo_wts {
            let wt_pb = PathBuf::from(&wt.worktree_path);
            if wt_pb.is_dir() {
                return (wt_pb, true);
            }
            let main_pb = PathBuf::from(&wt.main_repo_path);
            if main_pb.is_dir() {
                return (main_pb, true);
            }
        }
    }

    // 2. Origin path (or its parent directory if origin_path is a file)
    if let Some(raw_origin) = item
        .origin_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let expanded = expand_tilde(raw_origin);
        if expanded.is_dir() {
            return (expanded, false);
        }
        if let Some(parent) = expanded.parent() {
            if parent.is_dir() {
                return (parent.to_path_buf(), false);
            }
        }
    }

    // 3. First existing scan_root
    for root in scan_roots {
        let expanded = expand_tilde(&root.to_string_lossy());
        if expanded.is_dir() {
            return (expanded, false);
        }
    }

    // 4. Home directory fallback
    (home_dir.to_path_buf(), false)
}

pub(crate) fn build_handoff_prompt(
    item: &TodoItem,
    repo_name: Option<&str>,
    branch: Option<&str>,
    working_dir: &Path,
) -> String {
    let prio = match item.priority {
        TodoPriority::P0 => "P0",
        TodoPriority::P1 => "P1",
        TodoPriority::P2 => "P2",
    };
    let headline = item.title.trim();

    let mut lines = Vec::new();
    lines.push(format!("请继续处理以下 [{prio}] 待办任务："));
    lines.push(headline.to_string());

    if !item.notes.is_empty() {
        lines.push(String::new());
        lines.push("上下文与备注详情：".to_string());
        for note in &item.notes {
            let trimmed = note.trim();
            if !trimmed.is_empty() {
                lines.push(format!("- {trimmed}"));
            }
        }
    }

    lines.push(String::new());
    if let Some(repo) = repo_name {
        match branch.filter(|b| !b.is_empty()) {
            Some(br) => lines.push(format!("关联仓库：{repo} (分支：{br})")),
            None => lines.push(format!("关联仓库：{repo}")),
        }
    }
    lines.push(format!("工作目录：{}", working_dir.display()));
    if let Some(origin) = item
        .origin_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if Path::new(origin) != working_dir {
            lines.push(format!("来源路径：{origin}"));
        }
    }

    lines.join("\n")
}

fn infer_repo_from_text(text: &str, worktrees: &[RepoWorktreeStatus]) -> Option<String> {
    if text.trim().is_empty() || worktrees.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let mut unique_repos: Vec<String> = Vec::new();
    for wt in worktrees {
        if !wt.repo_name.is_empty()
            && !unique_repos
                .iter()
                .any(|r| r.eq_ignore_ascii_case(&wt.repo_name))
        {
            unique_repos.push(wt.repo_name.clone());
        }
    }
    // Longest repo names first so `ai-api-relay-benchmark` beats shorter substrings
    unique_repos.sort_by_key(|r| std::cmp::Reverse(r.len()));

    for repo in unique_repos {
        let slug = repo.to_ascii_lowercase();
        if contains_repo_token(&lower, &slug) {
            return Some(repo);
        }
    }
    None
}

fn contains_repo_token(haystack_lower: &str, slug_lower: &str) -> bool {
    if slug_lower.is_empty() {
        return false;
    }
    let is_word_char = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    let bytes = haystack_lower.as_bytes();
    let mut search_from = 0usize;
    while let Some(rel) = haystack_lower[search_from..].find(slug_lower) {
        let start = search_from + rel;
        let end = start + slug_lower.len();
        let left_ok = start == 0 || !is_word_char(bytes[start - 1]);
        let right_ok = end >= bytes.len() || !is_word_char(bytes[end]);
        if left_ok && right_ok {
            return true;
        }
        search_from = start + 1;
    }
    false
}

fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let mut child = Command::new("pbcopy")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("无法调用 pbcopy: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| format!("写入剪贴板失败: {e}"))?;
        }
        let status = child.wait().map_err(|e| format!("pbcopy 等待失败: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err("pbcopy 返回非零状态".to_string())
        }
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let mut child = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::InputEncoding = [System.Text.Encoding]::UTF8; Set-Clipboard -Value ([Console]::In.ReadToEnd())",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("无法调用 powershell.exe 写入剪贴板: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(text.as_bytes())
                .map_err(|e| format!("写入剪贴板失败: {e}"))?;
        }
        let status = child
            .wait()
            .map_err(|e| format!("Set-Clipboard 等待失败: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err("Set-Clipboard 返回非零状态".to_string())
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = text;
        Err("clipboard copy is currently implemented for macOS and Windows".to_string())
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn desktop_app_exists(app_name: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_app_exists(app_name)
    }

    #[cfg(target_os = "windows")]
    {
        windows_app_exe_path(app_name).is_some()
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = app_name;
        false
    }
}

fn find_cli_in_dir(dir: &Path, base_name: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        for ext in [".exe", ".cmd", ".bat", ""] {
            let candidate = dir.join(format!("{base_name}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }

    #[cfg(not(target_os = "windows"))]
    {
        let candidate = dir.join(base_name);
        candidate.is_file().then_some(candidate)
    }
}

#[cfg(target_os = "macos")]
fn macos_app_exists(app_name: &str) -> bool {
    let bundle = if app_name.ends_with(".app") {
        app_name.to_string()
    } else {
        format!("{app_name}.app")
    };
    if Path::new("/Applications").join(&bundle).exists() {
        return true;
    }
    if let Some(home) = dirs::home_dir() {
        if home.join("Applications").join(&bundle).exists() {
            return true;
        }
    }
    false
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn resolve_directory_for_terminal(path: &Path) -> &Path {
    if path.is_file() {
        path.parent().unwrap_or(path)
    } else {
        path
    }
}

#[cfg(target_os = "macos")]
fn open_in_macos_terminal(path: &Path) -> Result<(), String> {
    let dir = resolve_directory_for_terminal(path);
    spawn_detached(
        "open",
        &["-a".as_ref(), "Terminal".as_ref(), dir.as_os_str()],
    )
}

#[cfg(target_os = "macos")]
fn open_in_preferred_terminal(path: &Path) -> Result<(), String> {
    let dir = resolve_directory_for_terminal(path);
    for app in ["Ghostty", "Warp", "iTerm", "Terminal"] {
        if app == "Terminal" || macos_app_exists(app) {
            return spawn_detached("open", &["-a".as_ref(), app.as_ref(), dir.as_os_str()]);
        }
    }
    open_in_macos_terminal(path)
}

#[cfg(target_os = "windows")]
fn windows_shell_open(target: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let sanitized = target.replace('"', "");
    Command::new("cmd")
        .arg("/C")
        .arg("start")
        .raw_arg("\"\"")
        .raw_arg(format!("\"{sanitized}\""))
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("无法打开目标 {sanitized}: {e}"))
}

#[cfg(target_os = "windows")]
fn windows_explorer_select(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let win_path = dunce::simplified(path)
        .to_string_lossy()
        .replace('/', "\\")
        .replace('"', "");
    Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{win_path}\""))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("无法在资源管理器中定位文件: {e}"))
}

#[cfg(target_os = "windows")]
fn open_in_windows_terminal(path: &Path) -> Result<(), String> {
    use std::ffi::OsStr;
    let dir = dunce::simplified(resolve_directory_for_terminal(path));
    if spawn_detached("wt.exe", &[OsStr::new("-d"), dir.as_os_str()]).is_ok() {
        return Ok(());
    }
    let dir_lit = powershell_single_quote(&dir.to_string_lossy());
    let ps_cmd = format!("Set-Location -LiteralPath {dir_lit}");
    spawn_interactive_console(
        "powershell.exe",
        &[
            OsStr::new("-NoExit"),
            OsStr::new("-Command"),
            OsStr::new(&ps_cmd),
        ],
    )
}

#[cfg(target_os = "windows")]
fn spawn_windows_cli_or_exe(program: &Path, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let is_batch = program
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if is_batch {
        use std::os::windows::process::CommandExt;
        Command::new("cmd")
            .arg("/C")
            .arg(program)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("无法启动外部命令 {}: {e}", program.display()))
    } else {
        spawn_detached(program, args)
    }
}

#[cfg(target_os = "windows")]
fn spawn_interactive_console<P: AsRef<std::ffi::OsStr>>(
    program: P,
    args: &[&std::ffi::OsStr],
) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    Command::new(program)
        .args(args)
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("无法启动终端窗口: {e}"))
}

#[cfg(target_os = "windows")]
fn windows_app_activate(app_name: &str) -> bool {
    use std::os::windows::process::CommandExt;
    let escaped = powershell_single_quote(app_name);
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; if ($ws.AppActivate({escaped})) {{ exit 0 }} else {{ exit 1 }}"
    );
    Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(target_os = "windows")]
fn windows_app_exe_path(app_name: &str) -> Option<PathBuf> {
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let program_files_x86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);

    let relative_candidates: &[&str] = match app_name {
        "Antigravity" => &[
            r"Programs\Antigravity\Antigravity.exe",
            r"Programs\Antigravity\bin\antigravity.cmd",
            r"Programs\Antigravity\bin\agy.cmd",
            r"Antigravity\Antigravity.exe",
        ],
        "Antigravity IDE" => &[
            r"Programs\Antigravity IDE\Antigravity IDE.exe",
            r"Antigravity IDE\Antigravity IDE.exe",
        ],
        "Cursor" => &[
            r"Programs\cursor\Cursor.exe",
            r"Programs\cursor\resources\app\bin\cursor.cmd",
            r"cursor\Cursor.exe",
        ],
        "Claude" => &[
            r"AnthropicClaude\claude.exe",
            r"Programs\claude-desktop\Claude.exe",
            r"Programs\Claude\Claude.exe",
        ],
        "DeepSeek Harness" => &[
            r"Programs\DeepSeek Harness\DeepSeek Harness.exe",
            r"Programs\dsh\DeepSeek Harness.exe",
            r"Programs\dsh\dsh.exe",
        ],
        "OpenCode" => &[r"Programs\OpenCode\OpenCode.exe", r"OpenCode\OpenCode.exe"],
        "Codex" => &[r"Programs\Codex\Codex.exe", r"Codex\Codex.exe"],
        "Visual Studio Code" => &[
            r"Programs\Microsoft VS Code\Code.exe",
            r"Programs\Microsoft VS Code\bin\code.cmd",
            r"Microsoft VS Code\Code.exe",
        ],
        _ => &[],
    };

    for base in [local_app_data, program_files, program_files_x86]
        .into_iter()
        .flatten()
    {
        for rel in relative_candidates {
            let candidate = base.join(rel);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn filter_sessions_for_worktree(
    sessions: &[ActiveAgentSession],
    wt: &RepoWorktreeStatus,
) -> Vec<ActiveAgentSession> {
    let wt_pb = PathBuf::from(&wt.worktree_path);
    let wt_canon = fs::canonicalize(&wt_pb).unwrap_or(wt_pb);

    sessions
        .iter()
        .filter(|s| {
            if !s.cwd.trim().is_empty() {
                let s_pb = PathBuf::from(&s.cwd);
                let s_canon = fs::canonicalize(&s_pb).unwrap_or(s_pb);
                if s_canon.starts_with(&wt_canon) || wt_canon.starts_with(&s_canon) {
                    return true;
                }
            }
            let repo_match = s
                .repo_name
                .as_deref()
                .is_some_and(|r| r.eq_ignore_ascii_case(&wt.repo_name));
            if !repo_match {
                return false;
            }
            s.branch
                .as_deref()
                .is_none_or(|b| b.is_empty() || b == wt.branch)
        })
        .cloned()
        .collect()
}

fn build_demo_worktree_progress(
    wt: &RepoWorktreeStatus,
    active_sessions: Vec<ActiveAgentSession>,
) -> WorktreeProgressDetail {
    let now_ts = current_unix_ts();
    let (suggested_command, suggested_command_label) = match suggested_progress_command(wt) {
        Some((cmd, label)) => (Some(cmd), Some(label)),
        None => (None, None),
    };

    let changed_files = if wt.dirty_count + wt.untracked_count > 0 {
        vec![
            ChangedFileEntry {
                status: "M".to_string(),
                path: "src/handlers/webhook_verify.rs".to_string(),
            },
            ChangedFileEntry {
                status: "M".to_string(),
                path: "src/middleware/idempotency.rs".to_string(),
            },
            ChangedFileEntry {
                status: "A".to_string(),
                path: "tests/stripe_replay_guard.rs".to_string(),
            },
            ChangedFileEntry {
                status: "?".to_string(),
                path: "notes/验收记录.md".to_string(),
            },
        ]
    } else {
        Vec::new()
    };

    let head_short = if wt.head_sha.is_empty() {
        "a1b2c3d".to_string()
    } else {
        wt.head_sha.clone()
    };
    let head_subj = if wt.head_subject.is_empty() {
        format!("feat({}): 推进 {} 分支核心改动", wt.repo_name, wt.branch)
    } else {
        wt.head_subject.clone()
    };

    let recent_commits = vec![
        RecentCommitEntry {
            sha: format!("{head_short}0123456789abcdef0123456789abcdef01"),
            short_sha: head_short,
            timestamp: wt.last_activity_at.max(now_ts - 2400),
            subject: head_subj,
            insertions: Some(68),
            deletions: Some(14),
        },
        RecentCommitEntry {
            sha: "8f3a120987654321fedcba9876543210fedcba98".to_string(),
            short_sha: "8f3a120".to_string(),
            timestamp: now_ts - 5400,
            subject: "test: 补充边界条件与重放攻击单测".to_string(),
            insertions: Some(112),
            deletions: Some(6),
        },
        RecentCommitEntry {
            sha: "5e91c404567890abcdef1234567890abcdef1234".to_string(),
            short_sha: "5e91c40".to_string(),
            timestamp: now_ts - 14_400,
            subject: "refactor: 抽离错误码与只读状态映射".to_string(),
            insertions: Some(34),
            deletions: Some(41),
        },
        RecentCommitEntry {
            sha: "2c70b18abcdef0123456789abcdef0123456789a".to_string(),
            short_sha: "2c70b18".to_string(),
            timestamp: now_ts - 43_200,
            subject: "chore: 更新依赖配置与文档注释".to_string(),
            insertions: Some(19),
            deletions: Some(8),
        },
    ];

    WorktreeProgressDetail {
        worktree_path: wt.worktree_path.clone(),
        repo_name: wt.repo_name.clone(),
        branch: wt.branch.clone(),
        source_tool: wt.source_tool,
        changed_files,
        recent_commits,
        active_sessions,
        suggested_command,
        suggested_command_label,
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn spawn_detached<P: AsRef<std::ffi::OsStr>>(
    program: P,
    args: &[&std::ffi::OsStr],
) -> Result<(), String> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("failed to launch external app: {e}"))
}

fn expand_tilde(raw: &str) -> PathBuf {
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

fn resolve_notes_dir_from_config(cfg: &AppConfig) -> PathBuf {
    if let Some(dir) = &cfg.notes_dir {
        let s = dir.to_string_lossy();
        return expand_tilde(&s);
    }
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    BrandConfig::default_notes_dir(&home)
}

fn cli_binary_filename() -> String {
    #[cfg(target_os = "windows")]
    {
        format!("{}.exe", BrandConfig::CLI_BIN_NAME)
    }

    #[cfg(not(target_os = "windows"))]
    {
        BrandConfig::CLI_BIN_NAME.to_string()
    }
}

fn locate_tb_binary() -> Option<PathBuf> {
    let bin_name = cli_binary_filename();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(&bin_name);
            if sibling.is_file() {
                return Some(sibling);
            }
            // Windows NSIS / portable bundle `resources/pingtodo.exe`
            let win_res_bin = dir.join("resources").join(&bin_name);
            if win_res_bin.is_file() {
                return Some(win_res_bin);
            }
            // macOS `PingTodo.app/Contents/MacOS/pingtodo-app` -> check Contents/Resources
            if let Some(contents_dir) = dir.parent() {
                let res_bin = contents_dir.join("Resources").join(&bin_name);
                if res_bin.is_file() {
                    return Some(res_bin);
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for rel in ["target/release", "target/debug"] {
            let candidate = cwd.join(rel).join(&bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod handoff_tests {
    use super::*;

    #[test]
    fn posix_single_quote_neutralizes_newlines_backticks_single_quotes_and_cjk() {
        let dangerous = "修复 'Stripe' 回调 `rm -rf /` $(whoami) $HOME\n第二行：中文告警 \"双引号\" \\反斜杠\\ '末引号'";
        let quoted = posix_single_quote(dangerous);

        assert!(quoted.starts_with('\''));
        assert!(quoted.ends_with('\''));
        assert!(quoted.contains("'\\''"));

        // Verify real /bin/zsh evaluates the quoted literal back to the exact original bytes
        // with ZERO command substitution or variable expansion!
        #[cfg(target_os = "macos")]
        {
            let script = format!("printf '%s' {quoted}");
            let out = Command::new("/bin/zsh")
                .args(["-c", &script])
                .output()
                .expect("run /bin/zsh");
            assert!(out.status.success());
            let evaluated = String::from_utf8(out.stdout).expect("valid utf8");
            assert_eq!(evaluated, dangerous);
        }
    }

    #[test]
    fn build_handoff_command_script_generates_valid_zsh_for_resume_and_new_session() {
        let repo_dir = Path::new("/Users/developer/code/my 'quoted' repo");
        let prompt = "请排查 `502` 告警\n- 来源日报：2026-12-26.md\n- 单引号 'test'";

        let claude_resume = build_handoff_posix_script(
            AgentKind::ClaudeCode,
            repo_dir,
            Some("sess-claude-123"),
            prompt,
            Some("/Users/developer/.local/bin"),
        );
        assert!(claude_resume.starts_with("#!/bin/zsh\n"));
        assert!(claude_resume.contains("'claude' --resume 'sess-claude-123' || 'claude' "));
        assert!(claude_resume.contains("exec \"$SHELL\" -l"));

        let codex_resume = build_handoff_posix_script(
            AgentKind::Codex,
            repo_dir,
            Some("019b2e-codex"),
            prompt,
            None,
        );
        assert!(codex_resume.contains("'codex' resume '019b2e-codex' || 'codex' "));

        let codex_new = build_handoff_posix_script(AgentKind::Codex, repo_dir, None, prompt, None);
        assert!(!codex_new.contains("'codex' resume "));
        assert!(codex_new.contains("'codex' '请排查 `502` 告警"));

        // Syntax-check generated `.command` scripts with `/bin/zsh -n`
        #[cfg(target_os = "macos")]
        for script in [&claude_resume, &codex_resume, &codex_new] {
            let mut child = Command::new("/bin/zsh")
                .arg("-n")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn zsh -n");
            child
                .stdin
                .take()
                .unwrap()
                .write_all(script.as_bytes())
                .unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(
                out.status.success(),
                "zsh -n syntax check failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    #[test]
    fn powershell_single_quote_and_handoff_script_escape_quotes_and_utf8() {
        let dangerous = "修复 'Stripe' $env:PATH $(whoami)\n第二行：中文告警 \"双引号\" '尾'";
        let quoted = powershell_single_quote(dangerous);
        assert!(quoted.starts_with('\''));
        assert!(quoted.ends_with('\''));
        assert!(quoted.contains("''Stripe''"));
        assert!(quoted.contains("''尾''"));

        let repo_dir = Path::new(r"C:\Users\dev\my 'quoted' repo");
        let claude_ps = build_handoff_powershell_script(
            AgentKind::ClaudeCode,
            repo_dir,
            Some("sess-win-1"),
            dangerous,
            Some(r"C:\Users\dev\.local\bin"),
        );
        assert!(claude_ps.contains("[System.Text.Encoding]::UTF8"));
        assert!(
            claude_ps.contains("Set-Location -LiteralPath 'C:\\Users\\dev\\my ''quoted'' repo'")
        );
        assert!(claude_ps.contains("& 'claude' '--resume' 'sess-win-1'"));
        assert!(claude_ps.contains("& 'claude' $pingtodoPrompt"));

        let codex_ps = build_handoff_powershell_script(
            AgentKind::Codex,
            repo_dir,
            Some("codex-win-2"),
            dangerous,
            None,
        );
        assert!(codex_ps.contains("& 'codex' 'resume' 'codex-win-2'"));

        let opencode_ps = build_handoff_powershell_script(
            AgentKind::OpenCode,
            repo_dir,
            Some("oc-win-3"),
            dangerous,
            None,
        );
        assert!(opencode_ps.contains("& 'opencode' '--session' 'oc-win-3'"));

        let agy_ps = build_handoff_powershell_script(
            AgentKind::Antigravity,
            repo_dir,
            None,
            dangerous,
            None,
        );
        assert!(agy_ps.contains("& 'agy' '-i' $pingtodoPrompt"));

        // Verify platform dispatcher + write_handoff_command_script produce the right extension & encoding.
        let tmp_home = std::env::temp_dir().join(format!(
            "pingtodo-handoff-script-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let dispatched = build_handoff_command_script(
            AgentKind::ClaudeCode,
            repo_dir,
            Some("sess-dispatch"),
            "测试中文上下文",
            None,
        );
        let written =
            write_handoff_command_script(&tmp_home, "todo-42", &dispatched).expect("write script");
        let raw_bytes = fs::read(&written).expect("read script");
        #[cfg(target_os = "windows")]
        {
            assert_eq!(written.extension().and_then(|e| e.to_str()), Some("ps1"));
            assert!(raw_bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        }
        #[cfg(not(target_os = "windows"))]
        {
            assert_eq!(
                written.extension().and_then(|e| e.to_str()),
                Some("command")
            );
            assert!(raw_bytes.starts_with(b"#!/bin/zsh\n"));
        }
        let _ = fs::remove_dir_all(&tmp_home);
    }

    #[test]
    fn build_gui_deeplink_url_encodes_cjk_newlines_and_caps_length() {
        let prompt = "请处理 P0 任务\n工作目录：/Users/developer/workspace & website?a=1#top";
        let agy_url = build_gui_deeplink_url(AgentKind::Antigravity, prompt).unwrap();
        assert!(agy_url.starts_with("antigravity://open?prompt="));
        assert!(!agy_url.contains('\n'));
        assert!(!agy_url.contains(' '));
        assert!(agy_url.contains("%0A"));
        assert!(agy_url.contains("%26"));
        assert!(agy_url.contains("%23top"));

        let cursor_url = build_gui_deeplink_url(AgentKind::Cursor, "hello world").unwrap();
        assert_eq!(
            cursor_url,
            "cursor://anysphere.cursor-deeplink/prompt?text=hello%20world"
        );

        let claude_url = build_gui_deeplink_url(AgentKind::ClaudeCode, "fix bug").unwrap();
        assert_eq!(claude_url, "claude://claude.ai/new?q=fix%20bug");
        assert!(build_gui_deeplink_url(AgentKind::Codex, "fix bug").is_none());

        let huge = "测".repeat(2500);
        let capped = build_gui_deeplink_url(AgentKind::Antigravity, &huge).unwrap();
        assert!(capped.len() < 18000);
    }

    #[test]
    fn resolve_handoff_agent_respects_origin_override_session_and_fallback() {
        let base_item = TodoItem {
            id: "t-1".into(),
            display_index: 1,
            priority: TodoPriority::P0,
            status: TodoStatus::Pending,
            title: "[告警] website 首页收录下降".into(),
            clean_text: "website 首页收录下降".into(),
            tags: vec!["ops".into()],
            notes: vec!["来源日报：2026-12-26.md".into()],
            repo_binding: Some(RepoBinding {
                repo: "website".into(),
                branch: None,
            }),
            commit_sha: None,
            carry_count: 0,
            triage_required: false,
            line_index: 0,
            block_end_line: 1,
            byte_start: 0,
            byte_end: 10,
            line_sha256: "sha".into(),
            origin_agent: Some(AgentKind::Codex),
            origin_session_id: Some("codex-sess-99".into()),
            origin_path: None,
        };

        let connectors = vec![AgentConnectionStatus {
            agent: AgentKind::ClaudeCode,
            installed: true,
            cli_path: Some("/usr/local/bin/claude".into()),
            mcp_connected: true,
            hooks_connected: true,
            status_detail: "ok".into(),
        }];

        // 1. Origin agent wins when no override
        assert_eq!(
            resolve_handoff_agent(
                &base_item,
                None,
                Some("website"),
                None,
                &[],
                &[],
                &connectors
            ),
            AgentKind::Codex
        );

        // 2. Explicit override wins over origin_agent
        assert_eq!(
            resolve_handoff_agent(
                &base_item,
                Some(AgentKind::Antigravity),
                Some("website"),
                None,
                &[],
                &[],
                &connectors
            ),
            AgentKind::Antigravity
        );

        // 3. No origin_agent -> falls back to installed/connected primary agent
        let mut no_origin = base_item.clone();
        no_origin.origin_agent = None;
        assert_eq!(
            resolve_handoff_agent(
                &no_origin,
                None,
                Some("website"),
                None,
                &[],
                &[],
                &connectors
            ),
            AgentKind::ClaudeCode
        );
    }
}
