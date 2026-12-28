//! Dual-mode execution router for `pingtodo` CLI:
//! 1. Attempts local Unix Domain Socket IPC (`150ms` hard timeout) to the running desktop daemon.
//! 2. Seamlessly falls back to offline `direct_lock` mode holding `<notes_dir>/.pingtodo.write.lock`
//!    via `sidecar_core::markdown_patch::TodoStore` when the daemon is offline or unreachable.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

use sidecar_core::ipc_protocol::{UnixIpcClient, DEFAULT_IPC_TIMEOUT};
use sidecar_core::markdown_patch::{
    logical_date_now, parse_logical_date_str, resolve_home_dir, AddTodoRequest, NaiveDate,
    PatchTodoRequest, TodoStore,
};
use sidecar_core::ship_log::{generate_ship_log, ShipLogOptions};
use sidecar_core::{
    AppConfig, BrandConfig, IpcMode, IpcRequest, IpcResponse, LocalIpcTransport, RepoBinding,
    Result, SidecarError, TodoPriority, TodoStatus, DEFAULT_DAY_ROLLOVER_HOUR,
};

/// Resolved runtime context for a single `tb` CLI invocation.
#[derive(Debug, Clone)]
pub struct CliContext {
    pub home_dir: PathBuf,
    pub config: Option<AppConfig>,
    pub notes_dir_override: Option<PathBuf>,
    pub socket_path: PathBuf,
}

impl CliContext {
    pub fn discover(notes_dir_override: Option<PathBuf>) -> Result<Self> {
        let home_dir = resolve_home_dir()?;
        let config_path = BrandConfig::config_path(&home_dir);
        let legacy_config_path = home_dir
            .join(".sidecar")
            .join(BrandConfig::CONFIG_FILE_NAME);
        let config = if config_path.exists() {
            let raw = fs::read_to_string(&config_path)?;
            serde_json::from_str::<AppConfig>(&raw).ok()
        } else if legacy_config_path.exists() {
            let raw = fs::read_to_string(&legacy_config_path)?;
            serde_json::from_str::<AppConfig>(&raw).ok()
        } else {
            None
        };
        let socket_path = BrandConfig::unix_socket_path(&home_dir);
        Ok(Self {
            home_dir,
            config,
            notes_dir_override,
            socket_path,
        })
    }

    pub fn day_rollover_hour(&self) -> u8 {
        self.config
            .as_ref()
            .map(|c| c.day_rollover_hour)
            .unwrap_or(DEFAULT_DAY_ROLLOVER_HOUR)
    }

    pub fn resolve_notes_dir(&self) -> Result<PathBuf> {
        if let Some(dir) = &self.notes_dir_override {
            return Ok(expand_tilde_with_home(dir, &self.home_dir));
        }
        if let Some(cfg) = &self.config {
            if let Some(dir) = &cfg.notes_dir {
                return Ok(expand_tilde_with_home(dir, &self.home_dir));
            }
            return Ok(BrandConfig::default_notes_dir(&self.home_dir));
        }
        Err(SidecarError::NotInitialized(format!(
            "config {} not found and --notes-dir was not provided",
            BrandConfig::config_path(&self.home_dir).display()
        )))
    }

    pub fn resolve_date(&self, date_opt: Option<&str>) -> Result<NaiveDate> {
        match date_opt {
            Some(s) => parse_logical_date_str(s),
            None => Ok(logical_date_now(self.day_rollover_hour())),
        }
    }

    /// Execute an [`IpcRequest`]: try UDS IPC (`150ms` timeout) first, then automatically
    /// fall back to offline `direct_lock` execution if IPC is unavailable.
    pub fn execute(&self, req: IpcRequest) -> Result<IpcResponse> {
        // When --notes-dir is explicitly overridden, operate directly on that directory
        // so isolated tests and custom vault overrides never accidentally hit the user's daemon.
        if self.notes_dir_override.is_none() {
            let ipc = UnixIpcClient::new(self.socket_path.clone());
            match ipc.send_request(&req, DEFAULT_IPC_TIMEOUT) {
                Ok(resp) => return Ok(resp),
                Err(SidecarError::Ipc(_)) => {
                    // Daemon offline or timed out -> fall through to offline direct_lock
                }
                Err(other) => return Err(other),
            }
        }

        self.execute_offline(req)
    }

    /// Offline fallback execution holding `.sidecar.write.lock`.
    pub fn execute_offline(&self, req: IpcRequest) -> Result<IpcResponse> {
        match req {
            IpcRequest::Ping => Ok(IpcResponse::success(
                IpcMode::DirectLock,
                json!({ "status": "offline_direct" }),
            )),
            IpcRequest::ListTodos {
                date,
                status,
                priority,
            } => {
                let notes_dir = self.resolve_notes_dir()?;
                let logical_date = self.resolve_date(date.as_deref())?;
                let store = TodoStore::new(notes_dir);
                let mut doc = store.read_document(logical_date)?;
                if let Some(st) = status {
                    doc.items.retain(|it| it.status == st);
                }
                if let Some(pr) = priority {
                    doc.items.retain(|it| it.priority == pr);
                }
                Ok(IpcResponse::success(
                    IpcMode::DirectLock,
                    serde_json::to_value(&doc)?,
                ))
            }
            IpcRequest::AddTodo {
                title,
                priority,
                repo_binding,
                tags,
                date,
            } => {
                let notes_dir = self.resolve_notes_dir()?;
                let logical_date = self.resolve_date(date.as_deref())?;
                let store = TodoStore::new(notes_dir);
                let (item, _doc) = store.add_todo(
                    logical_date,
                    AddTodoRequest {
                        title,
                        priority,
                        tags,
                        repo_binding,
                        alert_id: None,
                        ..AddTodoRequest::default()
                    },
                )?;
                Ok(IpcResponse::success(
                    IpcMode::DirectLock,
                    json!({ "item": item }),
                ))
            }
            IpcRequest::MarkDoing {
                id_or_index,
                repo_binding,
                date,
            } => {
                let notes_dir = self.resolve_notes_dir()?;
                let logical_date = self.resolve_date(date.as_deref())?;
                let store = TodoStore::new(notes_dir);
                let (item, prev_status, _doc) = store.patch_todo(
                    logical_date,
                    PatchTodoRequest {
                        id_or_index,
                        expected_line_sha256: None,
                        new_status: Some(TodoStatus::Doing),
                        repo_binding,
                        commit_sha: None,
                        append_note: None,
                    },
                )?;
                Ok(IpcResponse::success(
                    IpcMode::DirectLock,
                    json!({
                        "item": item,
                        "previous_status": prev_status,
                    }),
                ))
            }
            IpcRequest::MarkDone {
                id_or_index,
                commit_sha,
                note,
                date,
            } => {
                let notes_dir = self.resolve_notes_dir()?;
                let logical_date = self.resolve_date(date.as_deref())?;
                let store = TodoStore::new(notes_dir);
                let (item, prev_status, _doc) = store.patch_todo(
                    logical_date,
                    PatchTodoRequest {
                        id_or_index,
                        expected_line_sha256: None,
                        new_status: Some(TodoStatus::Done),
                        repo_binding: None,
                        commit_sha,
                        append_note: note,
                    },
                )?;
                Ok(IpcResponse::success(
                    IpcMode::DirectLock,
                    json!({
                        "item": item,
                        "previous_status": prev_status,
                    }),
                ))
            }
            IpcRequest::ShipLog { date, author } => {
                let notes_dir = self.resolve_notes_dir()?;
                let logical_date = self.resolve_date(date.as_deref())?;
                let mut repo_paths = Vec::new();
                if let Some(cfg) = &self.config {
                    let expanded: Vec<PathBuf> = cfg
                        .scan_roots
                        .iter()
                        .map(|p| expand_tilde_with_home(p, &self.home_dir))
                        .collect();
                    let discovered =
                        sidecar_core::scanner::scan_roots(&expanded, cfg.max_scan_depth);
                    if discovered.is_empty() {
                        repo_paths.extend(expanded);
                    } else {
                        for wt in discovered {
                            if !repo_paths.contains(&wt.main_repo_path) {
                                repo_paths.push(wt.main_repo_path);
                            }
                        }
                    }
                }
                if repo_paths.is_empty() {
                    if let Ok(cwd) = std::env::current_dir() {
                        if let Some(root) = detect_git_toplevel(&cwd) {
                            repo_paths.push(root);
                        }
                    }
                }
                let mut author_emails = self
                    .config
                    .as_ref()
                    .map(|c| c.git_author_emails.clone())
                    .unwrap_or_default();
                if let Some(a) = author {
                    if !a.trim().is_empty() {
                        author_emails = vec![a.trim().to_string()];
                    }
                }
                let mut opts = ShipLogOptions::new(logical_date, notes_dir, repo_paths);
                opts.day_rollover_hour = self.day_rollover_hour();
                opts.author_emails = author_emails;
                let report = generate_ship_log(&opts)?;
                Ok(IpcResponse::success(
                    IpcMode::DirectLock,
                    serde_json::to_value(&report)?,
                ))
            }
            IpcRequest::LanControl { .. } | IpcRequest::GetSnapshot { .. } => {
                let endpoint = UnixIpcClient::new(self.socket_path.clone()).endpoint_display();
                Err(SidecarError::DaemonRequired(format!(
                    "{} desktop daemon is not running (endpoint: {endpoint})",
                    BrandConfig::APP_DISPLAY_NAME,
                )))
            }
            IpcRequest::AgentHook(_) => Ok(IpcResponse::success(
                IpcMode::DirectLock,
                json!({ "accepted": false, "reason": "daemon_offline" }),
            )),
        }
    }
}

fn expand_tilde_with_home(path: &Path, home_dir: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw == "~" {
        return home_dir.to_path_buf();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return home_dir.join(rest);
    }
    path.to_path_buf()
}

/// Parse a `repo` or `repo/branch` string into a [`RepoBinding`].
pub fn parse_repo_binding(raw: &str) -> Result<RepoBinding> {
    let trimmed = raw.trim().trim_start_matches('@');
    if trimmed.is_empty() {
        return Err(SidecarError::InvalidArgs(
            "repo binding must not be empty".to_string(),
        ));
    }
    if let Some((repo, branch)) = trimmed.split_once('/') {
        if repo.is_empty() {
            return Err(SidecarError::InvalidArgs(format!(
                "invalid repo binding '{raw}'"
            )));
        }
        Ok(RepoBinding {
            repo: repo.to_string(),
            branch: if branch.is_empty() {
                None
            } else {
                Some(branch.to_string())
            },
        })
    } else {
        Ok(RepoBinding {
            repo: trimmed.to_string(),
            branch: None,
        })
    }
}

/// Parse a priority string (`P0`, `P1`, `P2`, case-insensitive).
pub fn parse_priority(raw: &str) -> Result<TodoPriority> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "P0" => Ok(TodoPriority::P0),
        "P1" => Ok(TodoPriority::P1),
        "P2" => Ok(TodoPriority::P2),
        other => Err(SidecarError::InvalidArgs(format!(
            "invalid priority '{other}', expected P0, P1, or P2"
        ))),
    }
}

/// Parse a status filter (`pending`, `doing`, `done`, `dropped`, `all`).
pub fn parse_status_filter(raw: &str) -> Result<Option<TodoStatus>> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "all" => Ok(None),
        "pending" => Ok(Some(TodoStatus::Pending)),
        "doing" => Ok(Some(TodoStatus::Doing)),
        "done" => Ok(Some(TodoStatus::Done)),
        "dropped" => Ok(Some(TodoStatus::Dropped)),
        other => Err(SidecarError::InvalidArgs(format!(
            "invalid status '{other}', expected pending|doing|done|dropped|all"
        ))),
    }
}

/// Hardened read-only Git helper to detect the current worktree top-level directory.
pub fn detect_git_toplevel(cwd: &Path) -> Option<PathBuf> {
    let mut cmd = Command::new("git");
    sidecar_core::apply_no_window(&mut cmd);
    let out = cmd
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            sidecar_core::HARDENED_HOOKS_PATH_ARG,
            "-c",
            "protocol.file.allow=never",
            "-C",
        ])
        .arg(cwd)
        .args(["rev-parse", "--show-toplevel"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

/// Hardened read-only Git helper to detect `(repo_name, branch)` from `cwd`.
pub fn detect_cwd_repo_binding(cwd: &Path) -> Option<RepoBinding> {
    let toplevel = detect_git_toplevel(cwd)?;
    let repo_name = toplevel.file_name().and_then(|s| s.to_str())?.to_string();

    let mut cmd = Command::new("git");
    sidecar_core::apply_no_window(&mut cmd);
    let branch_out = cmd
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            sidecar_core::HARDENED_HOOKS_PATH_ARG,
            "-c",
            "protocol.file.allow=never",
            "-C",
        ])
        .arg(cwd)
        .args(["symbolic-ref", "--short", "HEAD"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok();

    let branch = branch_out.and_then(|o| {
        if o.status.success() {
            let b = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if b.is_empty() {
                None
            } else {
                Some(b)
            }
        } else {
            None
        }
    });

    Some(RepoBinding {
        repo: repo_name,
        branch,
    })
}

/// Hardened read-only Git helper to resolve `HEAD` to a 7-char short SHA for `--commit HEAD`.
pub fn resolve_commit_sha(cwd: &Path, commit_arg: &str) -> Result<String> {
    let trimmed = commit_arg.trim();
    if !trimmed.eq_ignore_ascii_case("HEAD") {
        return Ok(trimmed.to_string());
    }
    let mut cmd = Command::new("git");
    sidecar_core::apply_no_window(&mut cmd);
    let out = cmd
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            sidecar_core::HARDENED_HOOKS_PATH_ARG,
            "-c",
            "protocol.file.allow=never",
            "-C",
        ])
        .arg(cwd)
        .args(["rev-parse", "--short=7", "HEAD"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| SidecarError::GitContext(format!("failed to invoke git: {e}")))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(SidecarError::GitContext(format!(
            "cannot resolve HEAD in {}: {}",
            cwd.display(),
            if stderr.is_empty() {
                "not a valid git repository or unborn branch"
            } else {
                &stderr
            }
        )));
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if sha.is_empty() {
        return Err(SidecarError::GitContext("empty HEAD SHA".to_string()));
    }
    Ok(sha)
}

/// Format an [`IpcResponse`] as JSON or concise human-readable text.
pub fn format_response(resp: &IpcResponse, as_json: bool) -> String {
    if as_json {
        return serde_json::to_string(resp).unwrap_or_else(|_| "{\"ok\":false}".to_string());
    }
    if !resp.ok {
        if let Some(err) = &resp.error {
            return format!("Error [{}]: {}", err.code, err.message);
        }
        return "Error: unknown failure".to_string();
    }
    match &resp.data {
        Some(Value::Object(map)) => {
            if let Some(md) = map.get("markdown").and_then(|v| v.as_str()) {
                return md.to_string();
            }
            serde_json::to_string_pretty(&Value::Object(map.clone())).unwrap_or_default()
        }
        Some(other) => serde_json::to_string_pretty(other).unwrap_or_default(),
        None => "OK".to_string(),
    }
}
