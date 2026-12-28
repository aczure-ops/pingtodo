//! Hardened 100% read-only Git probe, health state machine, cache & commit-todo matcher
//! (PRD 3.2.1 F1, 3.5.2).
//!
//! Security & lock-isolation invariants enforced here:
//! 1. Every `git` invocation prepends [`HARDENED_GIT_ARGS`]:
//!    `--no-optional-locks`, `-c core.fsmonitor=false`, `-c core.hooksPath=/dev/null`,
//!    `-c protocol.file.allow=never`.
//! 2. Environment variables `GIT_OPTIONAL_LOCKS=0` and `GIT_TERMINAL_PROMPT=0` are always set.
//! 3. Zero shell interpolation; commands are restricted at compile time to [`ReadOnlyGitOp`].
//! 4. Global `Semaphore(4)` concurrency cap and `3000ms` hard timeout with `SIGKILL` termination.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dashmap::DashMap;
use tokio::process::Command;
use tokio::sync::Semaphore;

use crate::scanner::DiscoveredWorktree;
use crate::{
    ChangedFileEntry, HealthLevel, HealthSummary, OrphanReason, ProcessOutput, ProcessSpawner,
    RecentCommitEntry, RepoWorktreeStatus, Result, SidecarError, SourceTool, TodoItem, TodoStatus,
    TodoVerifySuggestEvent, WorktreeDiffEvent, WorktreeProgressDetail, DEFAULT_STALE_DIRTY_HOURS,
    DEFAULT_STALE_ORPHAN_HOURS,
};

/// Hardcoded read-only & security-hardening prefix arguments for every `git` invocation.
pub const HARDENED_GIT_ARGS: &[&str] = &[
    "--no-optional-locks",
    "-c",
    "core.fsmonitor=false",
    "-c",
    crate::HARDENED_HOOKS_PATH_ARG,
    "-c",
    "protocol.file.allow=never",
];

/// Hardcoded environment variables for every `git` invocation.
pub const HARDENED_GIT_ENVS: &[(&str, &str)] =
    &[("GIT_OPTIONAL_LOCKS", "0"), ("GIT_TERMINAL_PROMPT", "0")];

/// Global concurrency cap for parallel Git probe subprocesses (PRD 3.2.1 & 3.5.1).
pub const MAX_CONCURRENT_GIT_PROBES: usize = 4;

/// Hard timeout for a single Git probe subprocess (PRD 3.2.1 & 3.5.2).
pub const DEFAULT_GIT_PROBE_TIMEOUT_MS: u64 = 3000;

/// Probe error code recorded when a Git subprocess exceeds the 3s hard timeout.
pub const ERR_CODE_GIT_PROBE_TIMEOUT: &str = "GIT_PROBE_TIMEOUT_3S";

/// Maximum tracked dirty / untracked file count reported per worktree.
pub const MAX_REPORTED_FILE_COUNT: u32 = 9999;

/// Maximum Unicode scalar characters kept for `head_subject`.
pub const MAX_HEAD_SUBJECT_CHARS: usize = 140;

/// Maximum changed files returned by [`GitProbeEngine::inspect_worktree_detail`] to protect memory on huge dirty repos.
pub const MAX_CHANGED_FILES_DETAIL: usize = 50;

/// Delimiter marker emitted before each commit header in `git log --shortstat`.
pub const COMMIT_SHORTSTAT_MARKER: &str = "__SIDECAR_COMMIT__";

/// Compile-time allowlist of 100% read-only Git subcommands.
///
/// Write operations (`commit`, `checkout`, `reset`, `clean`, `merge`, `rebase`, `push`,
/// `pull`, `worktree remove`, `worktree prune`) physically cannot be represented here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadOnlyGitOp {
    /// `status --porcelain=v2 --branch -z`
    StatusPorcelainV2BranchZ,
    /// `status --porcelain=v2 -z`
    StatusPorcelainV2Z,
    /// `log -1 --format=%H%x00%h%x00%ct%x00%s`
    LogHeadOne,
    /// `log -n <max_commits> --shortstat --format=__SIDECAR_COMMIT__%H%x00%h%x00%ct%x00%s`
    LogRecentShortstat { max_commits: usize },
    /// `worktree list --porcelain`
    WorktreeListPorcelain,
    /// `rev-list --left-right --count <left>...<right>`
    RevListLeftRightCount { left: String, right: String },
    /// `log --all --since=<since> --until=<until> [--author=<author>] --no-merges --format=...`
    LogWindow {
        since: String,
        until: String,
        author: Option<String>,
        max_count: usize,
    },
}

impl ReadOnlyGitOp {
    /// Build the complete OS argument vector (prefix + subcommand) without any shell string.
    pub fn build_full_args(&self) -> Vec<String> {
        let mut args: Vec<String> = HARDENED_GIT_ARGS.iter().map(|s| (*s).to_string()).collect();
        match self {
            Self::StatusPorcelainV2BranchZ => {
                args.extend([
                    "status".to_string(),
                    "--porcelain=v2".to_string(),
                    "--branch".to_string(),
                    "-z".to_string(),
                ]);
            }
            Self::StatusPorcelainV2Z => {
                args.extend([
                    "status".to_string(),
                    "--porcelain=v2".to_string(),
                    "-z".to_string(),
                ]);
            }
            Self::LogHeadOne => {
                args.extend([
                    "log".to_string(),
                    "-1".to_string(),
                    "--format=%H%x00%h%x00%ct%x00%s".to_string(),
                ]);
            }
            Self::LogRecentShortstat { max_commits } => {
                let count = (*max_commits).max(1);
                args.extend([
                    "log".to_string(),
                    "-n".to_string(),
                    count.to_string(),
                    "--shortstat".to_string(),
                    format!("--format={COMMIT_SHORTSTAT_MARKER}%H%x00%h%x00%ct%x00%s"),
                ]);
            }
            Self::WorktreeListPorcelain => {
                args.extend([
                    "worktree".to_string(),
                    "list".to_string(),
                    "--porcelain".to_string(),
                ]);
            }
            Self::RevListLeftRightCount { left, right } => {
                args.extend([
                    "rev-list".to_string(),
                    "--left-right".to_string(),
                    "--count".to_string(),
                    format!("{left}...{right}"),
                ]);
            }
            Self::LogWindow {
                since,
                until,
                author,
                max_count,
            } => {
                args.extend([
                    "log".to_string(),
                    "--all".to_string(),
                    format!("--since={since}"),
                    format!("--until={until}"),
                    "--no-merges".to_string(),
                    format!("--max-count={max_count}"),
                    "--format=%H%x00%h%x00%ct%x00%s".to_string(),
                ]);
                if let Some(email) = author {
                    args.push(format!("--author={email}"));
                }
            }
        }
        args
    }
}

/// Synchronous [`ProcessSpawner`] implementation backed by `std::process::Command` with hard kill.
#[derive(Debug, Clone, Default)]
pub struct StdProcessSpawner;

impl ProcessSpawner for StdProcessSpawner {
    fn run_readonly_command(
        &self,
        program: &Path,
        args: &[&str],
        cwd: &Path,
        env_overrides: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<ProcessOutput> {
        use std::io::Read;
        use std::time::Instant;

        let mut cmd = std::process::Command::new(program);
        crate::apply_no_window(&mut cmd);
        cmd.args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env_overrides {
            cmd.env(k, v);
        }

        let mut child = cmd.spawn()?;
        let mut stdout_pipe = child
            .stdout
            .take()
            .ok_or_else(|| SidecarError::Internal("failed to capture stdout".into()))?;
        let mut stderr_pipe = child
            .stderr
            .take()
            .ok_or_else(|| SidecarError::Internal("failed to capture stderr".into()))?;

        let out_handle = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout_pipe.read_to_end(&mut buf);
            buf
        });
        let err_handle = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr_pipe.read_to_end(&mut buf);
            buf
        });

        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait()? {
                Some(status) => break status,
                None => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(SidecarError::GitProbeTimeout {
                            path: cwd.to_string_lossy().into_owned(),
                            timeout_ms: timeout.as_millis() as u64,
                        });
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        };

        let stdout = out_handle.join().unwrap_or_default();
        let stderr = err_handle.join().unwrap_or_default();

        Ok(ProcessOutput {
            status_code: status.code(),
            stdout,
            stderr,
        })
    }
}

/// Configuration knobs for [`GitProbeEngine`].
#[derive(Debug, Clone)]
pub struct ProbeConfig {
    pub git_binary: PathBuf,
    pub timeout: Duration,
    pub stale_dirty_hours: u32,
    pub stale_orphan_hours: u32,
}

impl Default for ProbeConfig {
    fn default() -> Self {
        Self {
            git_binary: PathBuf::from("git"),
            timeout: Duration::from_millis(DEFAULT_GIT_PROBE_TIMEOUT_MS),
            stale_dirty_hours: DEFAULT_STALE_DIRTY_HOURS,
            stale_orphan_hours: DEFAULT_STALE_ORPHAN_HOURS,
        }
    }
}

/// Concurrency-limited, hardened async Git probe engine.
#[derive(Debug, Clone)]
pub struct GitProbeEngine {
    config: ProbeConfig,
    semaphore: Arc<Semaphore>,
}

impl GitProbeEngine {
    /// Create a new probe engine with the global `Semaphore(4)` concurrency cap.
    pub fn new(config: ProbeConfig) -> Self {
        Self {
            config,
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_GIT_PROBES)),
        }
    }

    /// Return the configured Git binary path.
    pub fn git_binary(&self) -> &Path {
        &self.config.git_binary
    }

    /// Execute a single compile-time-verified [`ReadOnlyGitOp`] under the global semaphore and
    /// hard timeout, killing the child process if timeout elapses.
    pub async fn run_op(&self, cwd: &Path, op: &ReadOnlyGitOp) -> Result<ProcessOutput> {
        let _permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|e| SidecarError::Internal(format!("semaphore closed: {e}")))?;

        let args = op.build_full_args();
        let mut cmd = Command::new(&self.config.git_binary);
        crate::apply_no_window_tokio(&mut cmd);
        cmd.args(&args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (k, v) in HARDENED_GIT_ENVS {
            cmd.env(k, v);
        }

        let mut child = cmd.spawn()?;
        let stdout_pipe = child
            .stdout
            .take()
            .ok_or_else(|| SidecarError::Internal("failed to capture stdout".into()))?;
        let stderr_pipe = child
            .stderr
            .take()
            .ok_or_else(|| SidecarError::Internal("failed to capture stderr".into()))?;

        let out_task = tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut reader = stdout_pipe;
            let mut buf = Vec::new();
            let _ = reader.read_to_end(&mut buf).await;
            buf
        });
        let err_task = tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut reader = stderr_pipe;
            let mut buf = Vec::new();
            let _ = reader.read_to_end(&mut buf).await;
            buf
        });

        let wait_res = tokio::time::timeout(self.config.timeout, child.wait()).await;
        match wait_res {
            Ok(Ok(status)) => {
                let stdout = out_task.await.unwrap_or_default();
                let stderr = err_task.await.unwrap_or_default();
                Ok(ProcessOutput {
                    status_code: status.code(),
                    stdout,
                    stderr,
                })
            }
            Ok(Err(io_err)) => Err(SidecarError::Io(io_err)),
            Err(_elapsed) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                Err(SidecarError::GitProbeTimeout {
                    path: cwd.to_string_lossy().into_owned(),
                    timeout_ms: self.config.timeout.as_millis() as u64,
                })
            }
        }
    }

    /// Probe a single [`DiscoveredWorktree`] and return its complete [`RepoWorktreeStatus`].
    pub async fn probe_worktree(&self, wt: &DiscoveredWorktree, now_ts: i64) -> RepoWorktreeStatus {
        // Short-circuit broken / missing orphan worktrees without invoking git on a missing dir.
        if let Some(reason @ (OrphanReason::MissingWorktreeDir | OrphanReason::BrokenGitdirLink)) =
            wt.orphan_reason
        {
            let mut status = RepoWorktreeStatus {
                repo_id: wt.repo_id.clone(),
                repo_name: wt.repo_name.clone(),
                main_repo_path: wt.main_repo_path.to_string_lossy().into_owned(),
                worktree_path: wt.worktree_path.to_string_lossy().into_owned(),
                source_tool: wt.source_tool,
                branch: "(orphan)".to_string(),
                is_detached: false,
                dirty_count: 0,
                untracked_count: 0,
                conflict_count: 0,
                ahead: 0,
                behind: 0,
                has_upstream: false,
                is_orphan: true,
                orphan_reason: Some(reason),
                head_sha: String::new(),
                head_subject: String::new(),
                last_activity_at: file_mtime_secs(&wt.git_dir).unwrap_or(now_ts),
                health_level: HealthLevel::Red,
                linked_todo_ids: Vec::new(),
                probe_error: None,
            };
            status.health_level =
                evaluate_health_level(&status, now_ts, self.config.stale_dirty_hours);
            return status;
        }

        // 1. Run `status --porcelain=v2 --branch -z`.
        let status_out = match self
            .run_op(&wt.worktree_path, &ReadOnlyGitOp::StatusPorcelainV2BranchZ)
            .await
        {
            Ok(out) if out.status_code == Some(0) => out,
            Ok(out) => {
                let stderr_snippet = String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .next()
                    .unwrap_or("GIT_STATUS_FAILED")
                    .trim()
                    .to_string();
                let code = if stderr_snippet.is_empty() {
                    "GIT_STATUS_FAILED".to_string()
                } else {
                    truncate_chars(&stderr_snippet, 120)
                };
                return self.build_error_status(wt, now_ts, code);
            }
            Err(SidecarError::GitProbeTimeout { .. }) => {
                return self.build_error_status(wt, now_ts, ERR_CODE_GIT_PROBE_TIMEOUT.to_string());
            }
            Err(err) => {
                return self.build_error_status(wt, now_ts, err.error_code().to_string());
            }
        };

        let parsed_status = parse_porcelain_v2_z(&status_out.stdout);

        // 2. If not unborn, run `log -1` to fetch short SHA, commit timestamp, and subject.
        let (head_sha, head_subject, commit_ts) = if parsed_status.is_unborn {
            (String::new(), String::new(), 0i64)
        } else {
            match self
                .run_op(&wt.worktree_path, &ReadOnlyGitOp::LogHeadOne)
                .await
            {
                Ok(out) if out.status_code == Some(0) => {
                    if let Some(log_info) = parse_log_head_one(&out.stdout) {
                        (
                            log_info.short_sha,
                            log_info.subject,
                            log_info.commit_timestamp,
                        )
                    } else {
                        (parsed_status.head_sha.clone(), String::new(), 0)
                    }
                }
                _ => (parsed_status.head_sha.clone(), String::new(), 0),
            }
        };

        // 3. Compute last_activity_at = max(commit_ts, .git/index mtime, top-20 dirty file mtimes).
        let mut last_activity_at = commit_ts;
        if let Some(idx_mtime) = file_mtime_secs(&wt.git_dir.join("index")) {
            last_activity_at = last_activity_at.max(idx_mtime);
        }
        for rel_path in parsed_status.dirty_sample_paths.iter().take(20) {
            if let Some(mtime) = file_mtime_secs(&wt.worktree_path.join(rel_path)) {
                last_activity_at = last_activity_at.max(mtime);
            }
        }
        if last_activity_at == 0 {
            last_activity_at = file_mtime_secs(&wt.worktree_path).unwrap_or(now_ts);
        }

        // 4. Detect stale hidden agent worktree (Y5: clean + idle >= stale_orphan_hours).
        let total_dirty = parsed_status
            .dirty_count
            .saturating_add(parsed_status.untracked_count);
        let idle_sec = now_ts.saturating_sub(last_activity_at);
        let stale_orphan_secs = i64::from(self.config.stale_orphan_hours) * 3600;
        let is_hidden_agent = matches!(
            wt.source_tool,
            SourceTool::ClaudeCode
                | SourceTool::Codex
                | SourceTool::VibeKanban
                | SourceTool::GrokBuild
                | SourceTool::Cursor
        );
        let (is_orphan, orphan_reason) = if is_hidden_agent
            && total_dirty == 0
            && parsed_status.conflict_count == 0
            && idle_sec >= stale_orphan_secs
        {
            (true, Some(OrphanReason::StaleAgentWorktree))
        } else {
            (false, None)
        };

        let mut status = RepoWorktreeStatus {
            repo_id: wt.repo_id.clone(),
            repo_name: wt.repo_name.clone(),
            main_repo_path: wt.main_repo_path.to_string_lossy().into_owned(),
            worktree_path: wt.worktree_path.to_string_lossy().into_owned(),
            source_tool: wt.source_tool,
            branch: parsed_status.branch,
            is_detached: parsed_status.is_detached,
            dirty_count: parsed_status.dirty_count,
            untracked_count: parsed_status.untracked_count,
            conflict_count: parsed_status.conflict_count,
            ahead: parsed_status.ahead,
            behind: parsed_status.behind,
            has_upstream: parsed_status.has_upstream,
            is_orphan,
            orphan_reason,
            head_sha,
            head_subject,
            last_activity_at,
            health_level: HealthLevel::Green,
            linked_todo_ids: Vec::new(),
            probe_error: None,
        };
        status.health_level = evaluate_health_level(&status, now_ts, self.config.stale_dirty_hours);
        status
    }

    /// Concurrently probe all discovered worktrees (bounded by the internal `Semaphore(4)`).
    pub async fn probe_all(
        &self,
        worktrees: &[DiscoveredWorktree],
        now_ts: i64,
    ) -> Vec<RepoWorktreeStatus> {
        let mut handles = Vec::with_capacity(worktrees.len());
        for wt in worktrees {
            let engine = self.clone();
            let wt_clone = wt.clone();
            handles.push(tokio::spawn(async move {
                engine.probe_worktree(&wt_clone, now_ts).await
            }));
        }
        let mut results = Vec::with_capacity(handles.len());
        for handle in handles {
            if let Ok(status) = handle.await {
                results.push(status);
            }
        }
        results
    }

    /// Perform a 100% read-only hardened deep inspection of a single worktree for the
    /// Progress Drawer: exact changed file list (`status --porcelain=v2 -z`, capped at 50)
    /// and recent commits with shortstat (`log -n <max_commits> --shortstat`).
    pub async fn inspect_worktree_detail(
        &self,
        wt: &RepoWorktreeStatus,
        max_commits: usize,
    ) -> Result<WorktreeProgressDetail> {
        let (suggested_command, suggested_command_label) = match suggested_progress_command(wt) {
            Some((cmd, label)) => (Some(cmd), Some(label)),
            None => (None, None),
        };

        let wt_path = Path::new(&wt.worktree_path);
        if matches!(
            wt.orphan_reason,
            Some(OrphanReason::MissingWorktreeDir | OrphanReason::BrokenGitdirLink)
        ) || !wt_path.is_dir()
        {
            return Ok(WorktreeProgressDetail {
                worktree_path: wt.worktree_path.clone(),
                repo_name: wt.repo_name.clone(),
                branch: wt.branch.clone(),
                source_tool: wt.source_tool,
                changed_files: Vec::new(),
                recent_commits: Vec::new(),
                active_sessions: Vec::new(),
                suggested_command,
                suggested_command_label,
            });
        }

        // 1. Hardened `git status --porcelain=v2 -z` (with 3s timeout & Semaphore(4)).
        let status_out = self
            .run_op(wt_path, &ReadOnlyGitOp::StatusPorcelainV2Z)
            .await?;
        let changed_files = if status_out.status_code == Some(0) {
            parse_changed_files_porcelain_v2(&status_out.stdout, MAX_CHANGED_FILES_DETAIL)
        } else {
            let stderr_msg = String::from_utf8_lossy(&status_out.stderr)
                .trim()
                .to_string();
            return Err(SidecarError::GitContext(if stderr_msg.is_empty() {
                "git status failed".to_string()
            } else {
                truncate_chars(&stderr_msg, 160)
            }));
        };

        // 2. Hardened `git log -n <max_commits> --shortstat` (unborn / empty repo returns empty list).
        let effective_commits = max_commits.clamp(1, 20);
        let recent_commits = if wt.branch == "(unborn)" {
            Vec::new()
        } else {
            match self
                .run_op(
                    wt_path,
                    &ReadOnlyGitOp::LogRecentShortstat {
                        max_commits: effective_commits,
                    },
                )
                .await
            {
                Ok(out) if out.status_code == Some(0) => {
                    parse_recent_commits_shortstat(&out.stdout)
                }
                Ok(_) => Vec::new(),
                Err(SidecarError::GitProbeTimeout { .. }) => Vec::new(),
                Err(_) => Vec::new(),
            }
        };

        Ok(WorktreeProgressDetail {
            worktree_path: wt.worktree_path.clone(),
            repo_name: wt.repo_name.clone(),
            branch: wt.branch.clone(),
            source_tool: wt.source_tool,
            changed_files,
            recent_commits,
            active_sessions: Vec::new(),
            suggested_command,
            suggested_command_label,
        })
    }

    fn build_error_status(
        &self,
        wt: &DiscoveredWorktree,
        now_ts: i64,
        error_code: String,
    ) -> RepoWorktreeStatus {
        RepoWorktreeStatus {
            repo_id: wt.repo_id.clone(),
            repo_name: wt.repo_name.clone(),
            main_repo_path: wt.main_repo_path.to_string_lossy().into_owned(),
            worktree_path: wt.worktree_path.to_string_lossy().into_owned(),
            source_tool: wt.source_tool,
            branch: "(unknown)".to_string(),
            is_detached: false,
            dirty_count: 0,
            untracked_count: 0,
            conflict_count: 0,
            ahead: 0,
            behind: 0,
            has_upstream: false,
            is_orphan: wt.orphan_reason.is_some(),
            orphan_reason: wt.orphan_reason,
            head_sha: String::new(),
            head_subject: String::new(),
            last_activity_at: now_ts,
            health_level: HealthLevel::Red,
            linked_todo_ids: Vec::new(),
            probe_error: Some(error_code),
        }
    }
}

/// Parsed output of `git status --porcelain=v2 --branch -z`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPorcelainStatus {
    pub branch: String,
    pub head_sha: String,
    pub is_detached: bool,
    pub is_unborn: bool,
    pub has_upstream: bool,
    pub ahead: u32,
    pub behind: u32,
    pub dirty_count: u32,
    pub untracked_count: u32,
    pub conflict_count: u32,
    pub dirty_sample_paths: Vec<String>,
}

/// Parse NUL-delimited `git status --porcelain=v2 --branch -z` output.
pub fn parse_porcelain_v2_z(bytes: &[u8]) -> ParsedPorcelainStatus {
    let mut branch = String::new();
    let mut head_sha = String::new();
    let mut is_detached = false;
    let mut is_unborn = false;
    let mut has_upstream = false;
    let mut ahead = 0u32;
    let mut behind = 0u32;
    let mut dirty_count = 0u32;
    let mut untracked_count = 0u32;
    let mut conflict_count = 0u32;
    let mut dirty_sample_paths: Vec<String> = Vec::new();

    let mut iter = bytes.split(|&b| b == 0);
    while let Some(record_bytes) = iter.next() {
        if record_bytes.is_empty() {
            continue;
        }
        let record = String::from_utf8_lossy(record_bytes);

        if let Some(rest) = record.strip_prefix("# ") {
            if let Some(oid) = rest.strip_prefix("branch.oid ") {
                if oid == "(initial)" {
                    is_unborn = true;
                    head_sha.clear();
                } else {
                    head_sha = oid.chars().take(7).collect();
                }
            } else if let Some(head) = rest.strip_prefix("branch.head ") {
                if head == "(detached)" {
                    is_detached = true;
                    branch = "(detached)".to_string();
                } else {
                    branch = head.to_string();
                }
            } else if rest.starts_with("branch.upstream ") {
                has_upstream = true;
            } else if let Some(ab) = rest.strip_prefix("branch.ab ") {
                let mut parts = ab.split_whitespace();
                if let Some(a_str) = parts.next().and_then(|s| s.strip_prefix('+')) {
                    ahead = a_str.parse::<u32>().unwrap_or(0);
                }
                if let Some(b_str) = parts.next().and_then(|s| s.strip_prefix('-')) {
                    behind = b_str.parse::<u32>().unwrap_or(0);
                }
            }
        } else if let Some(rest) = record.strip_prefix("1 ") {
            if dirty_count < MAX_REPORTED_FILE_COUNT {
                dirty_count += 1;
            }
            if dirty_sample_paths.len() < 20 {
                if let Some(path) = extract_nth_field_remainder(rest, 7) {
                    dirty_sample_paths.push(path.to_string());
                }
            }
        } else if let Some(rest) = record.strip_prefix("2 ") {
            if dirty_count < MAX_REPORTED_FILE_COUNT {
                dirty_count += 1;
            }
            if dirty_sample_paths.len() < 20 {
                if let Some(path) = extract_nth_field_remainder(rest, 8) {
                    dirty_sample_paths.push(path.to_string());
                }
            }
            // Porcelain v2 type '2' (rename/copy) is followed by an extra NUL-terminated origPath.
            let _ = iter.next();
        } else if let Some(rest) = record.strip_prefix("u ") {
            if conflict_count < MAX_REPORTED_FILE_COUNT {
                conflict_count += 1;
            }
            if dirty_sample_paths.len() < 20 {
                if let Some(path) = extract_nth_field_remainder(rest, 9) {
                    dirty_sample_paths.push(path.to_string());
                }
            }
        } else if let Some(path) = record.strip_prefix("? ") {
            if untracked_count < MAX_REPORTED_FILE_COUNT {
                untracked_count += 1;
            }
            if dirty_sample_paths.len() < 20 && !path.is_empty() {
                dirty_sample_paths.push(path.to_string());
            }
        }
        // '! ' ignored entries are intentionally skipped.
    }

    if is_unborn {
        branch = "(unborn)".to_string();
        head_sha.clear();
    } else if branch.is_empty() {
        branch = "(detached)".to_string();
        is_detached = true;
    }

    ParsedPorcelainStatus {
        branch,
        head_sha,
        is_detached,
        is_unborn,
        has_upstream,
        ahead,
        behind,
        dirty_count,
        untracked_count,
        conflict_count,
        dirty_sample_paths,
    }
}

/// Parse NUL-delimited `git status --porcelain=v2 -z` into exact changed file entries,
/// normalizing status codes to `M` / `A` / `D` / `R` / `?` / `U` and capping at `max_files`.
pub fn parse_changed_files_porcelain_v2(bytes: &[u8], max_files: usize) -> Vec<ChangedFileEntry> {
    if max_files == 0 || bytes.is_empty() {
        return Vec::new();
    }

    let mut entries = Vec::new();
    let mut iter = bytes.split(|&b| b == 0);

    while let Some(record_bytes) = iter.next() {
        if entries.len() >= max_files {
            break;
        }
        if record_bytes.is_empty() {
            continue;
        }
        let record = String::from_utf8_lossy(record_bytes);

        if let Some(rest) = record.strip_prefix("1 ") {
            let xy = rest.split_whitespace().next().unwrap_or("");
            if let Some(path) = extract_nth_field_remainder(rest, 7) {
                entries.push(ChangedFileEntry {
                    status: classify_porcelain_v2_xy(xy).to_string(),
                    path: path.to_string(),
                });
            }
        } else if let Some(rest) = record.strip_prefix("2 ") {
            // Rename/copy entry is always followed by a NUL-terminated origPath record.
            let orig_bytes = iter.next();
            let xy = rest.split_whitespace().next().unwrap_or("");
            if let Some(new_path) = extract_nth_field_remainder(rest, 8) {
                let status = if xy.starts_with('C') { "A" } else { "R" };
                let display_path = match orig_bytes {
                    Some(ob) if !ob.is_empty() => {
                        let orig = String::from_utf8_lossy(ob);
                        format!("{orig} -> {new_path}")
                    }
                    _ => new_path.to_string(),
                };
                entries.push(ChangedFileEntry {
                    status: status.to_string(),
                    path: display_path,
                });
            }
        } else if let Some(rest) = record.strip_prefix("u ") {
            if let Some(path) = extract_nth_field_remainder(rest, 9) {
                entries.push(ChangedFileEntry {
                    status: "U".to_string(),
                    path: path.to_string(),
                });
            }
        } else if let Some(path) = record.strip_prefix("? ") {
            if !path.is_empty() {
                entries.push(ChangedFileEntry {
                    status: "?".to_string(),
                    path: path.to_string(),
                });
            }
        }
        // `# ` header lines and `! ` ignored entries are skipped.
    }

    entries
}

fn classify_porcelain_v2_xy(xy: &str) -> &'static str {
    let mut chars = xy.chars();
    let x = chars.next().unwrap_or('.');
    let y = chars.next().unwrap_or('.');
    if x == 'D' || y == 'D' {
        "D"
    } else if x == 'A' || y == 'A' || x == 'C' || y == 'C' {
        "A"
    } else if x == 'R' || y == 'R' {
        "R"
    } else {
        "M"
    }
}

/// Parse `git log -n <N> --shortstat --format=__SIDECAR_COMMIT__%H%x00%h%x00%ct%x00%s`
/// output into [`RecentCommitEntry`] entries including optional `+insertions / -deletions`.
pub fn parse_recent_commits_shortstat(bytes: &[u8]) -> Vec<RecentCommitEntry> {
    if bytes.is_empty() {
        return Vec::new();
    }

    let raw = String::from_utf8_lossy(bytes);
    let mut commits = Vec::new();

    for chunk in raw.split(COMMIT_SHORTSTAT_MARKER).skip(1) {
        if chunk.is_empty() {
            continue;
        }
        let mut lines = chunk.lines();
        let Some(header_line) = lines.next() else {
            continue;
        };
        let mut parts = header_line.split('\0');
        let Some(sha_raw) = parts.next() else {
            continue;
        };
        let sha = sha_raw.trim().to_string();
        if sha.is_empty() {
            continue;
        }
        let short_sha = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| sha.chars().take(7).collect());
        let timestamp = parts
            .next()
            .map(str::trim)
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let subject = sanitize_and_truncate_subject(parts.next().unwrap_or(""));

        let mut insertions: Option<u32> = None;
        let mut deletions: Option<u32> = None;
        for stat_line in lines {
            let trimmed = stat_line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.contains("(+)") || trimmed.contains("(-)") {
                for segment in trimmed.split(',') {
                    let seg = segment.trim();
                    if seg.contains("(+)") {
                        if let Some(n) = extract_first_u32(seg) {
                            insertions = Some(n);
                        }
                    } else if seg.contains("(-)") {
                        if let Some(n) = extract_first_u32(seg) {
                            deletions = Some(n);
                        }
                    }
                }
                break;
            }
        }

        commits.push(RecentCommitEntry {
            sha,
            short_sha,
            timestamp,
            subject,
            insertions,
            deletions,
        });
    }

    commits
}

fn extract_first_u32(s: &str) -> Option<u32> {
    s.split(|c: char| !c.is_ascii_digit())
        .find(|tok| !tok.is_empty())
        .and_then(|tok| tok.parse::<u32>().ok())
}

/// Extract the remainder of `s` after skipping `skip_fields` space-separated tokens.
fn extract_nth_field_remainder(s: &str, skip_fields: usize) -> Option<&str> {
    let mut rem = s;
    for _ in 0..skip_fields {
        let idx = rem.find(' ')?;
        rem = &rem[idx + 1..];
    }
    if rem.is_empty() {
        None
    } else {
        Some(rem)
    }
}

/// Parsed output of `git log -1 --format=%H%x00%h%x00%ct%x00%s`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedHeadLog {
    pub full_sha: String,
    pub short_sha: String,
    pub commit_timestamp: i64,
    pub subject: String,
}

/// Parse `log -1 --format=%H%x00%h%x00%ct%x00%s`.
pub fn parse_log_head_one(bytes: &[u8]) -> Option<ParsedHeadLog> {
    let raw = String::from_utf8_lossy(bytes);
    let mut parts = raw.split('\0');
    let full_sha = parts.next()?.trim().to_string();
    let short_sha = parts.next()?.trim().to_string();
    let ts_str = parts.next()?.trim();
    let subject_raw = parts.next().unwrap_or("");
    if full_sha.is_empty() {
        return None;
    }
    let commit_timestamp = ts_str.parse::<i64>().unwrap_or(0);
    let subject = sanitize_and_truncate_subject(subject_raw);
    Some(ParsedHeadLog {
        full_sha,
        short_sha,
        commit_timestamp,
        subject,
    })
}

/// Strip control characters (`\r`, `\n`, `\0`) and safely truncate to [`MAX_HEAD_SUBJECT_CHARS`]
/// Unicode scalar characters.
pub fn sanitize_and_truncate_subject(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&c| c != '\r' && c != '\n' && c != '\0')
        .collect();
    truncate_chars(cleaned.trim(), MAX_HEAD_SUBJECT_CHARS)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn file_mtime_secs(path: &Path) -> Option<i64> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    let dur = modified.duration_since(UNIX_EPOCH).ok()?;
    Some(dur.as_secs() as i64)
}

/// Return current Unix timestamp in seconds (UTC).
pub fn current_unix_ts() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// 11-Rule Short-Circuit Health State Machine (PRD 3.2.1: R1-R5 > Y1-Y5 > G1)
// ---------------------------------------------------------------------------

/// Evaluate [`HealthLevel`] using the PRD 3.2.1 11-rule short-circuit priority table.
pub fn evaluate_health_level(
    status: &RepoWorktreeStatus,
    now_ts: i64,
    stale_dirty_hours: u32,
) -> HealthLevel {
    let total_dirty = status.dirty_count.saturating_add(status.untracked_count);
    let idle_sec = now_ts.saturating_sub(status.last_activity_at);
    let stale_dirty_secs = i64::from(stale_dirty_hours) * 3600;

    // R1: probe error / timeout
    if status.probe_error.is_some() {
        return HealthLevel::Red;
    }
    // R2: merge/rebase conflicts
    if status.conflict_count > 0 {
        return HealthLevel::Red;
    }
    // R3: broken or missing orphan worktree
    if status.is_orphan
        && matches!(
            status.orphan_reason,
            Some(OrphanReason::MissingWorktreeDir | OrphanReason::BrokenGitdirLink)
        )
    {
        return HealthLevel::Red;
    }
    // R4: detached HEAD with uncommitted changes or no upstream
    if status.is_detached && (total_dirty > 0 || !status.has_upstream) {
        return HealthLevel::Red;
    }
    // R5: dirty worktree idle >= stale_dirty_hours (default 24h)
    if total_dirty > 0 && idle_sec >= stale_dirty_secs {
        return HealthLevel::Red;
    }

    // Y1: active dirty worktree (< stale_dirty_hours)
    if total_dirty > 0 && idle_sec < stale_dirty_secs {
        return HealthLevel::Yellow;
    }
    // Y2: ahead of upstream (unpushed commits)
    if status.has_upstream && status.ahead > 0 {
        return HealthLevel::Yellow;
    }
    // Y3: local branch without upstream (not detached, not unborn)
    if !status.has_upstream && !status.is_detached && status.branch != "(unborn)" {
        return HealthLevel::Yellow;
    }
    // Y4: behind upstream
    if status.has_upstream && status.behind > 0 {
        return HealthLevel::Yellow;
    }
    // Y5: clean hidden agent worktree idle >= stale_orphan_hours
    if status.is_orphan && matches!(status.orphan_reason, Some(OrphanReason::StaleAgentWorktree)) {
        return HealthLevel::Yellow;
    }

    // G1: clean & synced
    HealthLevel::Green
}

// ---------------------------------------------------------------------------
// Filtering, Stable 5-Tuple Sorting, HealthSummary & Safe Copy Commands
// ---------------------------------------------------------------------------

/// Filter worktrees according to "only abnormal" mode and user-ignored paths (PRD 3.2.1).
pub fn filter_worktrees(
    items: &[RepoWorktreeStatus],
    only_abnormal: bool,
    ignored_worktrees: &[String],
) -> Vec<RepoWorktreeStatus> {
    items
        .iter()
        .filter(|item| {
            if ignored_worktrees.contains(&item.worktree_path) {
                return false;
            }
            if only_abnormal {
                item.health_level != HealthLevel::Green || !item.linked_todo_ids.is_empty()
            } else {
                true
            }
        })
        .cloned()
        .collect()
}

/// Stable 5-tuple sort:
/// `(health_level_rank, has_linked_doing_todo_desc, last_activity_at_desc, repo_name_asc, worktree_path_asc)`.
pub fn sort_worktrees(items: &mut [RepoWorktreeStatus], doing_todo_ids: &HashSet<String>) {
    items.sort_by(|a, b| {
        let a_has_doing = a
            .linked_todo_ids
            .iter()
            .any(|id| doing_todo_ids.contains(id));
        let b_has_doing = b
            .linked_todo_ids
            .iter()
            .any(|id| doing_todo_ids.contains(id));

        (
            a.health_level,
            !a_has_doing,
            Reverse(a.last_activity_at),
            a.repo_name.as_str(),
            a.worktree_path.as_str(),
        )
            .cmp(&(
                b.health_level,
                !b_has_doing,
                Reverse(b.last_activity_at),
                b.repo_name.as_str(),
                b.worktree_path.as_str(),
            ))
    });
}

/// Aggregate [`HealthSummary`] counts across worktrees.
pub fn summarize_health(items: &[RepoWorktreeStatus]) -> HealthSummary {
    let mut summary = HealthSummary::default();
    for item in items {
        match item.health_level {
            HealthLevel::Red => summary.red += 1,
            HealthLevel::Yellow => summary.yellow += 1,
            HealthLevel::Green => summary.green += 1,
        }
    }
    summary
}

/// Generate a safe, read-only copyable shell command for abnormal worktrees (PRD 3.2.1 §7).
///
/// Never generates destructive flags such as `--force` or `reset --hard`.
pub fn suggested_safe_command(status: &RepoWorktreeStatus) -> Option<String> {
    match status.orphan_reason {
        Some(OrphanReason::MissingWorktreeDir) => {
            return Some(format!(
                "git -C \"{}\" worktree prune -v",
                status.main_repo_path
            ));
        }
        Some(OrphanReason::StaleAgentWorktree) => {
            return Some(format!(
                "git -C \"{}\" worktree remove \"{}\"",
                status.main_repo_path, status.worktree_path
            ));
        }
        _ => {}
    }

    if status.ahead > 0
        || (!status.has_upstream && !status.is_detached && status.branch != "(unborn)")
    {
        return Some(format!(
            "git -C \"{}\" push -u origin \"{}\"",
            status.worktree_path, status.branch
        ));
    }

    None
}

/// Generate a safe, read-only copyable command together with a concise Chinese label
/// for the Progress Drawer.
pub fn suggested_progress_command(status: &RepoWorktreeStatus) -> Option<(String, String)> {
    match status.orphan_reason {
        Some(OrphanReason::MissingWorktreeDir) => {
            return Some((
                format!("git -C \"{}\" worktree prune -v", status.main_repo_path),
                "复制清理孤儿工作树命令".to_string(),
            ));
        }
        Some(OrphanReason::StaleAgentWorktree) => {
            return Some((
                format!(
                    "git -C \"{}\" worktree remove \"{}\"",
                    status.main_repo_path, status.worktree_path
                ),
                "复制移除陈旧工作树命令".to_string(),
            ));
        }
        _ => {}
    }

    if status.ahead > 0
        || (!status.has_upstream && !status.is_detached && status.branch != "(unborn)")
    {
        return Some((
            format!(
                "git -C \"{}\" push -u origin \"{}\"",
                status.worktree_path, status.branch
            ),
            "复制推送分支命令".to_string(),
        ));
    }

    if status.dirty_count + status.untracked_count > 0 || status.conflict_count > 0 {
        return Some((
            format!("git -C \"{}\" status -sb", status.worktree_path),
            "复制查看改动命令".to_string(),
        ));
    }

    None
}

// ---------------------------------------------------------------------------
// In-Memory WorktreeStateCache (DashMap-backed)
// ---------------------------------------------------------------------------

/// Thread-safe, zero-disk-persistence in-memory cache of worktree statuses (PRD 3.4.2).
#[derive(Debug, Clone, Default)]
pub struct WorktreeStateCache {
    inner: Arc<DashMap<PathBuf, RepoWorktreeStatus>>,
}

impl WorktreeStateCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Upsert a single worktree status, returning `Some(WorktreeDiffEvent)` only if changed.
    pub fn upsert(&self, status: RepoWorktreeStatus) -> Option<WorktreeDiffEvent> {
        let key = PathBuf::from(&status.worktree_path);
        if let Some(existing) = self.inner.get(&key) {
            if *existing == status {
                return None;
            }
        }
        self.inner.insert(key, status.clone());
        Some(WorktreeDiffEvent {
            upserted: vec![status],
            removed_paths: Vec::new(),
            summary: self.summary(),
        })
    }

    /// Replace the entire set of active worktrees and emit an incremental [`WorktreeDiffEvent`].
    pub fn reconcile(&self, fresh: Vec<RepoWorktreeStatus>) -> Option<WorktreeDiffEvent> {
        let mut upserted = Vec::new();
        let mut live_keys: HashSet<PathBuf> = HashSet::with_capacity(fresh.len());

        for status in fresh {
            let key = PathBuf::from(&status.worktree_path);
            live_keys.insert(key.clone());
            let changed = match self.inner.get(&key) {
                Some(existing) => *existing != status,
                None => true,
            };
            if changed {
                self.inner.insert(key, status.clone());
                upserted.push(status);
            }
        }

        let stale_keys: Vec<PathBuf> = self
            .inner
            .iter()
            .map(|entry| entry.key().clone())
            .filter(|k| !live_keys.contains(k))
            .collect();

        let mut removed_paths = Vec::with_capacity(stale_keys.len());
        for k in stale_keys {
            self.inner.remove(&k);
            removed_paths.push(k.to_string_lossy().into_owned());
        }

        if upserted.is_empty() && removed_paths.is_empty() {
            return None;
        }

        Some(WorktreeDiffEvent {
            upserted,
            removed_paths,
            summary: self.summary(),
        })
    }

    /// Update `linked_todo_ids` across all cached worktrees based on active incomplete todos.
    pub fn refresh_todo_links(&self, todos: &[TodoItem]) {
        let mut repo_branch_map: HashMap<(String, Option<String>), Vec<String>> = HashMap::new();
        for todo in todos {
            if !matches!(todo.status, TodoStatus::Pending | TodoStatus::Doing) {
                continue;
            }
            if let Some(binding) = &todo.repo_binding {
                repo_branch_map
                    .entry((binding.repo.to_lowercase(), binding.branch.clone()))
                    .or_default()
                    .push(todo.id.clone());
            }
        }

        for mut entry in self.inner.iter_mut() {
            let status = entry.value_mut();
            let repo_lower = status.repo_name.to_lowercase();
            let mut matched = Vec::new();
            if let Some(ids) =
                repo_branch_map.get(&(repo_lower.clone(), Some(status.branch.clone())))
            {
                matched.extend(ids.iter().cloned());
            }
            if let Some(ids) = repo_branch_map.get(&(repo_lower, None)) {
                for id in ids {
                    if !matched.contains(id) {
                        matched.push(id.clone());
                    }
                }
            }
            status.linked_todo_ids = matched;
        }
    }

    /// Return a snapshot of all cached worktrees.
    pub fn snapshot(&self) -> Vec<RepoWorktreeStatus> {
        self.inner.iter().map(|e| e.value().clone()).collect()
    }

    /// Return the aggregated [`HealthSummary`].
    pub fn summary(&self) -> HealthSummary {
        let mut summary = HealthSummary::default();
        for entry in self.inner.iter() {
            match entry.value().health_level {
                HealthLevel::Red => summary.red += 1,
                HealthLevel::Yellow => summary.yellow += 1,
                HealthLevel::Green => summary.green += 1,
            }
        }
        summary
    }

    pub fn get(&self, worktree_path: &Path) -> Option<RepoWorktreeStatus> {
        self.inner.get(worktree_path).map(|e| e.value().clone())
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Commit Keyword -> Incomplete Todo Verification Suggestion Scoring
// ---------------------------------------------------------------------------

/// Minimum heuristic score required to emit a [`TodoVerifySuggestEvent`].
pub const TODO_VERIFY_SCORE_THRESHOLD: u8 = 60;

/// Score incomplete todos against a newly observed commit for hookless verification suggestions.
///
/// Returns the highest-scoring candidate if its score reaches [`TODO_VERIFY_SCORE_THRESHOLD`].
/// Never mutates any Todo on disk — callers present a non-intrusive suggestion banner to the user.
pub fn suggest_todo_verification(
    repo_name: &str,
    branch: &str,
    commit_sha: &str,
    commit_subject: &str,
    todos: &[TodoItem],
) -> Option<TodoVerifySuggestEvent> {
    let subject_tokens = tokenize_semantic(commit_subject);
    let branch_tokens = tokenize_semantic(branch);
    let repo_lower = repo_name.to_lowercase();
    let branch_lower = branch.to_lowercase();

    let mut best: Option<TodoVerifySuggestEvent> = None;

    for todo in todos {
        if !matches!(todo.status, TodoStatus::Pending | TodoStatus::Doing) {
            continue;
        }

        let mut score: u32 = 0;

        // 1. Explicit @repo/branch binding match.
        if let Some(binding) = &todo.repo_binding {
            if binding.repo.to_lowercase() == repo_lower {
                score += 35;
                if let Some(bound_branch) = &binding.branch {
                    let bound_lower = bound_branch.to_lowercase();
                    if bound_lower == branch_lower
                        || branch_lower.ends_with(&format!("/{bound_lower}"))
                        || bound_lower.ends_with(&format!("/{branch_lower}"))
                    {
                        score += 45;
                    }
                }
            }
        }

        // 2. Semantic token overlap between todo.clean_text and commit_subject.
        let todo_tokens = tokenize_semantic(&todo.clean_text);
        if !todo_tokens.is_empty() && !subject_tokens.is_empty() {
            let overlap = todo_tokens.intersection(&subject_tokens).count();
            if overlap > 0 {
                let ratio = (overlap as f64) / (todo_tokens.len().min(6) as f64);
                score += (ratio * 55.0).round() as u32;
            }
        }

        // 3. Branch name token overlap with todo text.
        if !todo_tokens.is_empty() && !branch_tokens.is_empty() {
            let branch_overlap = todo_tokens.intersection(&branch_tokens).count();
            if branch_overlap > 0 {
                score += 15;
            }
        }

        // Slight tie-breaker for Doing items.
        if todo.status == TodoStatus::Doing && score >= 40 {
            score += 5;
        }

        let capped = score.min(100) as u8;
        if capped >= TODO_VERIFY_SCORE_THRESHOLD {
            let replace = match &best {
                Some(prev) => capped > prev.score,
                None => true,
            };
            if replace {
                best = Some(TodoVerifySuggestEvent {
                    todo_id: todo.id.clone(),
                    todo_title: todo.title.clone(),
                    repo_name: repo_name.to_string(),
                    branch: branch.to_string(),
                    commit_sha: commit_sha.to_string(),
                    commit_subject: sanitize_and_truncate_subject(commit_subject),
                    score: capped,
                });
            }
        }
    }

    best
}

/// Tokenize ASCII words (len >= 3) and CJK bigrams for cross-lingual commit/todo matching.
fn tokenize_semantic(text: &str) -> HashSet<String> {
    let mut tokens = HashSet::new();
    let mut ascii_buf = String::new();
    let mut cjk_chars: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut HashSet<String>| {
        if buf.len() >= 3 {
            out.insert(buf.to_lowercase());
        }
        buf.clear();
    };

    let flush_cjk = |chars: &mut Vec<char>, out: &mut HashSet<String>| {
        if chars.len() == 1 {
            out.insert(chars[0].to_string());
        } else {
            for w in chars.windows(2) {
                let mut s = String::with_capacity(8);
                s.push(w[0]);
                s.push(w[1]);
                out.insert(s);
            }
        }
        chars.clear();
    };

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            if !cjk_chars.is_empty() {
                flush_cjk(&mut cjk_chars, &mut tokens);
            }
            ascii_buf.push(ch);
        } else if is_cjk(ch) {
            if !ascii_buf.is_empty() {
                flush_ascii(&mut ascii_buf, &mut tokens);
            }
            cjk_chars.push(ch);
        } else {
            if !ascii_buf.is_empty() {
                flush_ascii(&mut ascii_buf, &mut tokens);
            }
            if !cjk_chars.is_empty() {
                flush_cjk(&mut cjk_chars, &mut tokens);
            }
        }
    }
    if !ascii_buf.is_empty() {
        flush_ascii(&mut ascii_buf, &mut tokens);
    }
    if !cjk_chars.is_empty() {
        flush_cjk(&mut cjk_chars, &mut tokens);
    }

    tokens
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RepoBinding, TodoPriority};

    #[test]
    fn porcelain_v2_parses_unborn_repo() {
        let raw = b"# branch.oid (initial)\0# branch.head main\0? README.md\0";
        let parsed = parse_porcelain_v2_z(raw);
        assert!(parsed.is_unborn);
        assert_eq!(parsed.branch, "(unborn)");
        assert_eq!(parsed.head_sha, "");
        assert_eq!(parsed.untracked_count, 1);
    }

    #[test]
    fn porcelain_v2_parses_rename_without_double_counting() {
        let raw = concat!(
            "# branch.oid 0123456789abcdef0123456789abcdef01234567\0",
            "# branch.head feat/pay\0",
            "# branch.upstream origin/feat/pay\0",
            "# branch.ab +2 -1\0",
            "2 R. N... 100644 100644 100644 abc abc R100 new_name.rs\0old_name.rs\0",
            "1 .M N... 100644 100644 100644 abc abc src/lib.rs\0",
            "? untracked.txt\0"
        )
        .as_bytes();
        let parsed = parse_porcelain_v2_z(raw);
        assert_eq!(parsed.branch, "feat/pay");
        assert!(parsed.has_upstream);
        assert_eq!(parsed.ahead, 2);
        assert_eq!(parsed.behind, 1);
        assert_eq!(parsed.dirty_count, 2);
        assert_eq!(parsed.untracked_count, 1);
    }

    #[test]
    fn sanitize_subject_truncates_unicode_safely() {
        let long_cjk = "修".repeat(200);
        let res = sanitize_and_truncate_subject(&format!("{long_cjk}\r\n"));
        assert_eq!(res.chars().count(), 140);
    }

    #[test]
    fn commit_keyword_matching_scores_repo_branch_and_cjk() {
        let todo = TodoItem {
            id: "t-1234".into(),
            display_index: 1,
            priority: TodoPriority::P0,
            status: TodoStatus::Pending,
            title: "修复登录 Token 刷新逻辑 @auth-service/fix-refresh".into(),
            clean_text: "修复登录 Token 刷新逻辑".into(),
            tags: vec![],
            notes: vec![],
            repo_binding: Some(RepoBinding {
                repo: "auth-service".into(),
                branch: Some("fix-refresh".into()),
            }),
            commit_sha: None,
            carry_count: 0,
            triage_required: false,
            line_index: 0,
            block_end_line: 0,
            byte_start: 0,
            byte_end: 10,
            line_sha256: "abc".into(),
            origin_agent: None,
            origin_session_id: None,
            origin_path: None,
        };

        let suggestion = suggest_todo_verification(
            "auth-service",
            "fix-refresh",
            "a1b2c3d",
            "fix: 修复登录 Token 刷新边界",
            &[todo],
        )
        .expect("should suggest");
        assert_eq!(suggestion.todo_id, "t-1234");
        assert_eq!(suggestion.score, 100);
    }

    #[test]
    fn parse_changed_files_porcelain_v2_handles_cjk_renames_conflicts_and_cap() {
        let raw = concat!(
            "# branch.oid 0123456789abcdef0123456789abcdef01234567\0",
            "# branch.head main\0",
            "1 .M N... 100644 100644 100644 aaa bbb src/组件/进展抽屉.tsx\0",
            "1 A. N... 000000 100644 100644 000 ccc docs/需求 文档.md\0",
            "1 .D N... 100644 100644 000000 ddd 000 legacy/old.rs\0",
            "2 R. N... 100644 100644 100644 eee fff R100 src/新名称.ts\0src/旧名称.ts\0",
            "u UU N... 100644 100644 100644 100644 a1 b2 c3 Cargo.toml\0",
            "? notes/临时草稿.md\0",
            "! ignored/build.log\0"
        )
        .as_bytes();

        let entries = parse_changed_files_porcelain_v2(raw, 50);
        assert_eq!(entries.len(), 6);
        assert_eq!(entries[0].status, "M");
        assert_eq!(entries[0].path, "src/组件/进展抽屉.tsx");
        assert_eq!(entries[1].status, "A");
        assert_eq!(entries[1].path, "docs/需求 文档.md");
        assert_eq!(entries[2].status, "D");
        assert_eq!(entries[2].path, "legacy/old.rs");
        assert_eq!(entries[3].status, "R");
        assert_eq!(entries[3].path, "src/旧名称.ts -> src/新名称.ts");
        assert_eq!(entries[4].status, "U");
        assert_eq!(entries[4].path, "Cargo.toml");
        assert_eq!(entries[5].status, "?");
        assert_eq!(entries[5].path, "notes/临时草稿.md");

        // Cap enforcement on large dirty repos
        let capped = parse_changed_files_porcelain_v2(raw, 3);
        assert_eq!(capped.len(), 3);

        // Empty repo / clean output
        assert!(parse_changed_files_porcelain_v2(b"", 50).is_empty());
    }

    #[test]
    fn parse_recent_commits_shortstat_handles_mixed_stats_and_empty() {
        let raw = concat!(
            "__SIDECAR_COMMIT__aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\0aaaaaaa\01700000300\0feat: 新增进展抽屉与中文路径解析\n",
            "\n",
            " 4 files changed, 128 insertions(+), 19 deletions(-)\n",
            "__SIDECAR_COMMIT__bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\0bbbbbbb\01700000200\0docs: 添加设计文档\n",
            "\n",
            " 1 file changed, 1 insertion(+)\n",
            "__SIDECAR_COMMIT__cccccccccccccccccccccccccccccccccccccccc\0ccccccc\01700000100\0chore: empty milestone commit\n",
            "__SIDECAR_COMMIT__dddddddddddddddddddddddddddddddddddddddd\0ddddddd\01700000000\0refactor: remove dead code\n",
            "\n",
            " 2 files changed, 37 deletions(-)\n"
        )
        .as_bytes();

        let commits = parse_recent_commits_shortstat(raw);
        assert_eq!(commits.len(), 4);

        assert_eq!(commits[0].short_sha, "aaaaaaa");
        assert_eq!(commits[0].timestamp, 1_700_000_300);
        assert_eq!(commits[0].subject, "feat: 新增进展抽屉与中文路径解析");
        assert_eq!(commits[0].insertions, Some(128));
        assert_eq!(commits[0].deletions, Some(19));

        assert_eq!(commits[1].short_sha, "bbbbbbb");
        assert_eq!(commits[1].insertions, Some(1));
        assert_eq!(commits[1].deletions, None);

        assert_eq!(commits[2].short_sha, "ccccccc");
        assert_eq!(commits[2].insertions, None);
        assert_eq!(commits[2].deletions, None);

        assert_eq!(commits[3].short_sha, "ddddddd");
        assert_eq!(commits[3].insertions, None);
        assert_eq!(commits[3].deletions, Some(37));

        // Empty / unborn repo boundary
        assert!(parse_recent_commits_shortstat(b"").is_empty());
    }

    #[tokio::test]
    async fn inspect_worktree_detail_reads_real_git_repo_and_handles_unborn() {
        use std::process::Command;

        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("detail-repo");
        std::fs::create_dir_all(&repo).expect("mkdir");

        let run_git = |args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(&repo)
                .env("GIT_AUTHOR_NAME", "Tester")
                .env("GIT_AUTHOR_EMAIL", "tester@sidecar.local")
                .env("GIT_COMMITTER_NAME", "Tester")
                .env("GIT_COMMITTER_EMAIL", "tester@sidecar.local")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", crate::NULL_DEVICE_PATH)
                .output()
                .expect("spawn git");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };

        run_git(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("初始.txt"), "hello\n").expect("write");

        let engine = GitProbeEngine::new(ProbeConfig::default());
        let unborn_wt = RepoWorktreeStatus {
            repo_id: "0123456789abcdef".into(),
            repo_name: "detail-repo".into(),
            main_repo_path: repo.to_string_lossy().into_owned(),
            worktree_path: repo.to_string_lossy().into_owned(),
            source_tool: SourceTool::MainWorktree,
            branch: "(unborn)".into(),
            is_detached: false,
            dirty_count: 0,
            untracked_count: 1,
            conflict_count: 0,
            ahead: 0,
            behind: 0,
            has_upstream: false,
            is_orphan: false,
            orphan_reason: None,
            head_sha: String::new(),
            head_subject: String::new(),
            last_activity_at: current_unix_ts(),
            health_level: HealthLevel::Yellow,
            linked_todo_ids: vec![],
            probe_error: None,
        };

        // Unborn repo boundary: changed files parsed, recent commits empty (no error).
        let unborn_detail = engine
            .inspect_worktree_detail(&unborn_wt, 8)
            .await
            .expect("inspect unborn");
        assert_eq!(unborn_detail.changed_files.len(), 1);
        assert_eq!(unborn_detail.changed_files[0].status, "?");
        assert_eq!(unborn_detail.changed_files[0].path, "初始.txt");
        assert!(unborn_detail.recent_commits.is_empty());

        // Commit, modify, add Chinese path, verify full inspection.
        run_git(&["add", "初始.txt"]);
        run_git(&["commit", "-q", "-m", "feat: 初始化仓库"]);
        std::fs::write(repo.join("初始.txt"), "hello\nworld\n").expect("modify");
        std::fs::write(repo.join("新增文件.md"), "# 进展\n").expect("write new");

        let mut active_wt = unborn_wt;
        active_wt.branch = "main".into();
        active_wt.dirty_count = 1;
        active_wt.untracked_count = 1;

        let detail = engine
            .inspect_worktree_detail(&active_wt, 8)
            .await
            .expect("inspect active");
        assert_eq!(detail.changed_files.len(), 2);
        assert!(detail
            .changed_files
            .iter()
            .any(|f| f.status == "M" && f.path == "初始.txt"));
        assert!(detail
            .changed_files
            .iter()
            .any(|f| f.status == "?" && f.path == "新增文件.md"));
        assert_eq!(detail.recent_commits.len(), 1);
        assert_eq!(detail.recent_commits[0].subject, "feat: 初始化仓库");
        assert_eq!(detail.recent_commits[0].insertions, Some(1));
        assert!(detail.suggested_command.is_some());
    }
}
