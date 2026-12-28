//! Zero-friction Auto-Todo state machine.
//!
//! Implements the 2-phase anti-pollution pipeline:
//! 1. `UserPromptSubmit` -> denoise & cache `PendingIntent` in memory (never writes Todo).
//! 2. `PostToolUse` (write tools only) or `on_workspace_dirty` (within 10m of intent) ->
//!    promote into `CreateOrMergeDoing` (Auto mode) or `EmitSuggestion` (Suggest mode),
//!    collapsing repeated edits on the same `(repo, branch)` within `merge_window_minutes`.
//! 3. `Stop` (with file writes) or `on_new_commit` -> emit `MarkDone`.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    AgentHookEventKind, AgentHookPayload, AgentKind, AutoTodoConfig, AutoTodoMode,
    AutoTodoSuggestion,
};

/// Maximum age (seconds) for a `PendingIntent` to be promoted by a subsequent write or dirty event.
pub const PENDING_INTENT_TTL_SECS: i64 = 10 * 60;

/// Maximum Unicode scalar characters for an extracted auto-todo title.
pub const MAX_AUTO_TITLE_CHARS: usize = 56;

/// Maximum cached pending intents kept in memory.
const MAX_PENDING_INTENTS: usize = 64;

/// Maximum tracked active auto-created tasks kept in memory.
const MAX_ACTIVE_TASKS: usize = 64;

/// In-memory staged user intent from `UserPromptSubmit` (not yet persisted to Markdown).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingIntent {
    pub agent: AgentKind,
    pub session_id: String,
    pub raw_session_id: Option<String>,
    pub cwd: Option<String>,
    pub repo_name: Option<String>,
    pub branch: Option<String>,
    pub title: String,
    pub summary_note: Option<String>,
    pub created_at: i64,
}

/// Active auto-created `[~] Doing` task tracked for merge-window deduplication and auto-completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveAutoTask {
    pub task_id: Option<String>,
    pub title: String,
    pub agent: AgentKind,
    pub session_id: Option<String>,
    pub repo_name: Option<String>,
    pub branch: Option<String>,
    pub created_at: i64,
    pub last_activity_at: i64,
    pub has_file_writes: bool,
}

/// Action emitted by [`AutoTodoEngine`] for the host daemon to execute against `TodoStore`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum AutoTodoAction {
    /// No Todo mutation should happen.
    None,
    /// In `Auto` mode: create a new `[~] Doing` task or merge into an existing active one.
    CreateOrMergeDoing {
        title: String,
        repo_name: Option<String>,
        branch: Option<String>,
        agent: AgentKind,
        #[serde(default)]
        session_id: Option<String>,
        #[serde(default)]
        origin_path: Option<String>,
        #[serde(default)]
        summary_note: Option<String>,
        tag: String,
        /// `true` when an active task already exists within `merge_window_minutes` (reuse, do not create a duplicate card).
        is_merge: bool,
        /// Persisted task ID to reuse/update when known.
        merge_into_task_id: Option<String>,
    },
    /// In `Suggest` mode: emit a lightweight suggestion for user confirmation.
    EmitSuggestion(AutoTodoSuggestion),
    /// Automatically mark an active auto-created task as `[x] Done`.
    MarkDone {
        task_id: Option<String>,
        repo_name: Option<String>,
        branch: Option<String>,
        commit_sha: Option<String>,
        note: Option<String>,
    },
}

/// Stateful in-memory engine driving zero-friction Todo capture and completion.
#[derive(Debug, Clone)]
pub struct AutoTodoEngine {
    config: AutoTodoConfig,
    pending_intents: Vec<PendingIntent>,
    active_tasks: Vec<ActiveAutoTask>,
}

impl Default for AutoTodoEngine {
    fn default() -> Self {
        Self::new(AutoTodoConfig::default())
    }
}

impl AutoTodoEngine {
    pub fn new(config: AutoTodoConfig) -> Self {
        Self {
            config,
            pending_intents: Vec::new(),
            active_tasks: Vec::new(),
        }
    }

    pub fn config(&self) -> &AutoTodoConfig {
        &self.config
    }

    pub fn update_config(&mut self, config: AutoTodoConfig) {
        self.config = config;
    }

    /// Inspect currently staged intents (useful for diagnostics & tests).
    pub fn pending_intents(&self) -> &[PendingIntent] {
        &self.pending_intents
    }

    /// Inspect currently tracked active auto-tasks.
    pub fn active_tasks(&self) -> &[ActiveAutoTask] {
        &self.active_tasks
    }

    /// Bind the persisted `TodoItem::id` (e.g. `t-8f3a`) returned by `TodoStore::add_todo`
    /// back onto the matching active auto-task so subsequent merges/completions reference it.
    pub fn register_active_task_id(
        &mut self,
        repo_name: Option<&str>,
        branch: Option<&str>,
        session_id: Option<&str>,
        task_id: String,
    ) {
        if let Some(task) = self.active_tasks.iter_mut().rev().find(|t| {
            t.task_id.is_none()
                && ((session_id.is_some() && t.session_id.as_deref() == session_id)
                    || matches_repo_branch(
                        t.repo_name.as_deref(),
                        t.branch.as_deref(),
                        repo_name,
                        branch,
                    ))
        }) {
            task.task_id = Some(task_id);
        }
    }

    /// Process a lifecycle hook event delivered from `tb hook`.
    pub fn on_hook_event(
        &mut self,
        payload: &AgentHookPayload,
        repo_name: Option<&str>,
        branch: Option<&str>,
    ) -> AutoTodoAction {
        if self.config.mode == AutoTodoMode::Off {
            return AutoTodoAction::None;
        }

        let now_ts = payload.timestamp;
        self.prune_expired_intents(now_ts);

        match payload.event {
            AgentHookEventKind::UserPromptSubmit => {
                if let Some(raw_prompt) = payload.prompt.as_deref() {
                    if let Some(title) = extract_clean_title(raw_prompt) {
                        let session_key = effective_session_key(payload, repo_name, branch);
                        let raw_session_id = payload
                            .session_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned);
                        let collapsed = raw_prompt.split_whitespace().collect::<Vec<_>>().join(" ");
                        let summary_note = if collapsed.chars().count() > MAX_AUTO_TITLE_CHARS {
                            Some(collapsed)
                        } else {
                            None
                        };
                        self.pending_intents.retain(|p| p.session_id != session_key);
                        self.pending_intents.push(PendingIntent {
                            agent: payload.agent,
                            session_id: session_key,
                            raw_session_id,
                            cwd: payload.cwd.clone(),
                            repo_name: repo_name.map(ToOwned::to_owned),
                            branch: branch.map(ToOwned::to_owned),
                            title,
                            summary_note,
                            created_at: now_ts,
                        });
                        if self.pending_intents.len() > MAX_PENDING_INTENTS {
                            let overflow = self.pending_intents.len() - MAX_PENDING_INTENTS;
                            self.pending_intents.drain(0..overflow);
                        }
                    }
                }
                // Phase 1 never writes a Todo directly.
                AutoTodoAction::None
            }

            AgentHookEventKind::PostToolUse => {
                if !is_write_tool(payload.tool_name.as_deref()) {
                    return AutoTodoAction::None;
                }

                let session_key = effective_session_key(payload, repo_name, branch);
                let intent = self.take_matching_intent(
                    Some(&session_key),
                    repo_name,
                    branch,
                    payload.cwd.as_deref(),
                    now_ts,
                );

                let raw_session_id = payload
                    .session_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let payload_origin_path = payload
                    .file_path
                    .as_deref()
                    .or(payload.cwd.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);

                // If an active task is already open in the merge window, reuse it even if no new prompt was staged.
                if let Some(active) = self.find_active_in_merge_window_mut(
                    Some(&session_key),
                    repo_name,
                    branch,
                    now_ts,
                ) {
                    active.last_activity_at = now_ts;
                    active.has_file_writes = true;
                    let (title, intent_sid, intent_note) = match intent {
                        Some(i) => (i.title, i.raw_session_id, i.summary_note),
                        None => (active.title.clone(), None, None),
                    };
                    let merge_into_task_id = active.task_id.clone();
                    let active_repo = active.repo_name.clone();
                    let active_branch = active.branch.clone();
                    return match self.config.mode {
                        AutoTodoMode::Auto => AutoTodoAction::CreateOrMergeDoing {
                            title,
                            repo_name: active_repo,
                            branch: active_branch,
                            agent: payload.agent,
                            session_id: raw_session_id.or(intent_sid),
                            origin_path: payload_origin_path,
                            summary_note: intent_note,
                            tag: format!("auto/{}", payload.agent.cli_slug()),
                            is_merge: true,
                            merge_into_task_id,
                        },
                        AutoTodoMode::Suggest | AutoTodoMode::Off => AutoTodoAction::None,
                    };
                }

                // Promote staged intent, or fall back to readable repo/branch label if a real write happened.
                let (title, intent_sid, intent_cwd, intent_note) = match intent {
                    Some(i) => (i.title, i.raw_session_id, i.cwd, i.summary_note),
                    None => {
                        match fallback_write_title(repo_name, branch, payload.file_path.as_deref())
                        {
                            Some(t) => (t, None, None, None),
                            None => return AutoTodoAction::None,
                        }
                    }
                };

                self.emit_new_task_or_suggestion(
                    title,
                    payload.agent,
                    Some(session_key),
                    raw_session_id.or(intent_sid),
                    payload_origin_path.or(intent_cwd),
                    intent_note,
                    repo_name.map(ToOwned::to_owned),
                    branch.map(ToOwned::to_owned),
                    now_ts,
                )
            }

            AgentHookEventKind::Stop => {
                let session_key = effective_session_key(payload, repo_name, branch);
                // Always discard any unpromoted intent from this session (e.g. pure Q&A).
                self.pending_intents.retain(|p| p.session_id != session_key);

                let idx = self.active_tasks.iter().rposition(|t| {
                    t.has_file_writes
                        && (t.session_id.as_deref() == Some(session_key.as_str())
                            || matches_repo_branch(
                                t.repo_name.as_deref(),
                                t.branch.as_deref(),
                                repo_name,
                                branch,
                            ))
                });

                if let Some(i) = idx {
                    let task = self.active_tasks.remove(i);
                    AutoTodoAction::MarkDone {
                        task_id: task.task_id,
                        repo_name: task.repo_name,
                        branch: task.branch,
                        commit_sha: None,
                        note: Some(format!("Completed by {}", task.agent.display_name())),
                    }
                } else {
                    AutoTodoAction::None
                }
            }
        }
    }

    /// Called when `SidecarWatcher` detects a worktree becoming dirty.
    /// Promotes a matching `PendingIntent` created within the last 10 minutes even if
    /// `PostToolUse` was not fired (e.g. Antigravity or external edit).
    pub fn on_workspace_dirty(
        &mut self,
        repo_name: &str,
        branch: Option<&str>,
        now_ts: i64,
    ) -> AutoTodoAction {
        if self.config.mode == AutoTodoMode::Off {
            return AutoTodoAction::None;
        }
        self.prune_expired_intents(now_ts);

        let Some(intent) = self.take_matching_intent(None, Some(repo_name), branch, None, now_ts)
        else {
            // If an active task already exists in the merge window, just mark it as having writes.
            if let Some(active) =
                self.find_active_in_merge_window_mut(None, Some(repo_name), branch, now_ts)
            {
                active.has_file_writes = true;
                active.last_activity_at = now_ts;
            }
            return AutoTodoAction::None;
        };

        if let Some(active) = self.find_active_in_merge_window_mut(
            Some(&intent.session_id),
            Some(repo_name),
            branch,
            now_ts,
        ) {
            active.last_activity_at = now_ts;
            active.has_file_writes = true;
            let merge_into_task_id = active.task_id.clone();
            let active_repo = active.repo_name.clone();
            let active_branch = active.branch.clone();
            return match self.config.mode {
                AutoTodoMode::Auto => AutoTodoAction::CreateOrMergeDoing {
                    title: intent.title,
                    repo_name: active_repo,
                    branch: active_branch,
                    agent: intent.agent,
                    session_id: intent.raw_session_id,
                    origin_path: intent.cwd,
                    summary_note: intent.summary_note,
                    tag: format!("auto/{}", intent.agent.cli_slug()),
                    is_merge: true,
                    merge_into_task_id,
                },
                AutoTodoMode::Suggest | AutoTodoMode::Off => AutoTodoAction::None,
            };
        }

        self.emit_new_task_or_suggestion(
            intent.title,
            intent.agent,
            Some(intent.session_id),
            intent.raw_session_id,
            intent.cwd,
            intent.summary_note,
            Some(repo_name.to_string()),
            branch.map(ToOwned::to_owned).or(intent.branch),
            now_ts,
        )
    }

    /// Called when the Git watcher detects a new commit on `(repo_name, branch)`.
    /// Automatically completes any matching active auto-task.
    pub fn on_new_commit(
        &mut self,
        repo_name: &str,
        branch: Option<&str>,
        commit_sha: &str,
    ) -> AutoTodoAction {
        if self.config.mode == AutoTodoMode::Off {
            return AutoTodoAction::None;
        }

        let idx = self.active_tasks.iter().rposition(|t| {
            matches_repo_branch(
                t.repo_name.as_deref(),
                t.branch.as_deref(),
                Some(repo_name),
                branch,
            )
        });

        let Some(i) = idx else {
            return AutoTodoAction::None;
        };

        let task = self.active_tasks.remove(i);
        AutoTodoAction::MarkDone {
            task_id: task.task_id,
            repo_name: task.repo_name.or_else(|| Some(repo_name.to_string())),
            branch: task.branch.or_else(|| branch.map(ToOwned::to_owned)),
            commit_sha: Some(commit_sha.to_string()),
            note: None,
        }
    }

    // -----------------------------------------------------------------------
    // Internal helpers
    // -----------------------------------------------------------------------

    fn merge_window_secs(&self) -> i64 {
        i64::from(self.config.merge_window_minutes) * 60
    }

    fn prune_expired_intents(&mut self, now_ts: i64) {
        self.pending_intents
            .retain(|p| now_ts.saturating_sub(p.created_at) <= PENDING_INTENT_TTL_SECS);
    }

    fn take_matching_intent(
        &mut self,
        session_id: Option<&str>,
        repo_name: Option<&str>,
        branch: Option<&str>,
        cwd: Option<&str>,
        now_ts: i64,
    ) -> Option<PendingIntent> {
        let idx = self.pending_intents.iter().rposition(|p| {
            if now_ts.saturating_sub(p.created_at) > PENDING_INTENT_TTL_SECS {
                return false;
            }
            if let Some(sid) = session_id {
                if p.session_id == sid {
                    return true;
                }
            }
            if repo_name.is_some()
                && matches_repo_branch(
                    p.repo_name.as_deref(),
                    p.branch.as_deref(),
                    repo_name,
                    branch,
                )
            {
                return true;
            }
            if let (Some(p_cwd), Some(target_cwd)) = (p.cwd.as_deref(), cwd) {
                if p_cwd == target_cwd {
                    return true;
                }
            }
            false
        })?;
        Some(self.pending_intents.remove(idx))
    }

    fn find_active_in_merge_window_mut(
        &mut self,
        session_id: Option<&str>,
        repo_name: Option<&str>,
        branch: Option<&str>,
        now_ts: i64,
    ) -> Option<&mut ActiveAutoTask> {
        let window = self.merge_window_secs();
        self.active_tasks.iter_mut().rev().find(|t| {
            if now_ts.saturating_sub(t.last_activity_at) > window {
                return false;
            }
            if let Some(sid) = session_id {
                if t.session_id.as_deref() == Some(sid) {
                    return true;
                }
            }
            repo_name.is_some()
                && matches_repo_branch(
                    t.repo_name.as_deref(),
                    t.branch.as_deref(),
                    repo_name,
                    branch,
                )
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_new_task_or_suggestion(
        &mut self,
        title: String,
        agent: AgentKind,
        session_key: Option<String>,
        raw_session_id: Option<String>,
        origin_path: Option<String>,
        summary_note: Option<String>,
        repo_name: Option<String>,
        branch: Option<String>,
        now_ts: i64,
    ) -> AutoTodoAction {
        match self.config.mode {
            AutoTodoMode::Off => AutoTodoAction::None,
            AutoTodoMode::Suggest => AutoTodoAction::EmitSuggestion(AutoTodoSuggestion {
                id: format!("sug-{}", &Uuid::new_v4().simple().to_string()[..8]),
                title,
                repo_name,
                branch,
                agent,
                created_at: now_ts,
                session_id: raw_session_id,
                origin_path,
                summary_note,
            }),
            AutoTodoMode::Auto => {
                self.active_tasks.push(ActiveAutoTask {
                    task_id: None,
                    title: title.clone(),
                    agent,
                    session_id: session_key,
                    repo_name: repo_name.clone(),
                    branch: branch.clone(),
                    created_at: now_ts,
                    last_activity_at: now_ts,
                    has_file_writes: true,
                });
                if self.active_tasks.len() > MAX_ACTIVE_TASKS {
                    let overflow = self.active_tasks.len() - MAX_ACTIVE_TASKS;
                    self.active_tasks.drain(0..overflow);
                }
                AutoTodoAction::CreateOrMergeDoing {
                    title,
                    repo_name,
                    branch,
                    agent,
                    session_id: raw_session_id,
                    origin_path,
                    summary_note,
                    tag: format!("auto/{}", agent.cli_slug()),
                    is_merge: false,
                    merge_into_task_id: None,
                }
            }
        }
    }
}

fn effective_session_key(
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

fn matches_repo_branch(
    a_repo: Option<&str>,
    a_branch: Option<&str>,
    b_repo: Option<&str>,
    b_branch: Option<&str>,
) -> bool {
    let (Some(ar), Some(br)) = (a_repo, b_repo) else {
        return false;
    };
    if ar != br {
        return false;
    }
    match (a_branch, b_branch) {
        (Some(ab), Some(bb)) => ab == bb,
        _ => true,
    }
}

/// Returns `true` if `tool_name` represents a file-mutating or code-executing write tool.
pub fn is_write_tool(tool_name: Option<&str>) -> bool {
    let Some(raw) = tool_name else {
        return false;
    };
    let normalized = raw.trim().to_ascii_lowercase();
    matches!(
        normalized.as_str(),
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
            | "bash"
            | "run_command"
            | "shell"
    )
}

/// Clean a raw user prompt into a concise Todo title (`<= 56` Unicode scalar chars),
/// returning `None` for short chitchat / noise prompts.
pub fn extract_clean_title(raw_prompt: &str) -> Option<String> {
    let collapsed = raw_prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        return None;
    }

    let stripped_punct = trimmed
        .trim_matches(|c: char| c.is_ascii_punctuation() || "。！？，、；：…~".contains(c))
        .trim();

    if stripped_punct.chars().count() < 4 {
        return None;
    }

    let lower = stripped_punct.to_ascii_lowercase();
    const NOISE_PROMPTS: &[&str] = &[
        "ok",
        "okay",
        "yes",
        "yep",
        "yeah",
        "sure",
        "continue",
        "go on",
        "proceed",
        "fix it",
        "try again",
        "thanks",
        "thank you",
        "thx",
        "lgtm",
        "looks good",
        "sounds good",
        "do it",
        "继续",
        "好的",
        "谢谢",
        "感谢",
        "再试一次",
        "重试一下",
        "可以",
        "没问题",
        "收到",
    ];
    if NOISE_PROMPTS.contains(&lower.as_str()) {
        return None;
    }

    let char_count = trimmed.chars().count();
    if char_count <= MAX_AUTO_TITLE_CHARS {
        Some(trimmed.to_string())
    } else {
        let mut out: String = trimmed.chars().take(MAX_AUTO_TITLE_CHARS - 1).collect();
        out.push('…');
        Some(out)
    }
}

fn fallback_write_title(
    repo_name: Option<&str>,
    branch: Option<&str>,
    file_path: Option<&str>,
) -> Option<String> {
    let repo = repo_name?;
    if let Some(fp) = file_path
        .and_then(|p| std::path::Path::new(p).file_name())
        .and_then(|n| n.to_str())
    {
        return Some(format!("{repo}: update {fp}"));
    }
    if let Some(br) = branch.filter(|b| !b.is_empty()) {
        return Some(format!("{repo}: work on {br}"));
    }
    Some(format!("{repo}: workspace changes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hook(
        agent: AgentKind,
        event: AgentHookEventKind,
        session_id: &str,
        prompt: Option<&str>,
        tool_name: Option<&str>,
        timestamp: i64,
    ) -> AgentHookPayload {
        AgentHookPayload {
            agent,
            event,
            session_id: Some(session_id.to_string()),
            cwd: Some("/workspace/payment".to_string()),
            prompt: prompt.map(ToOwned::to_owned),
            tool_name: tool_name.map(ToOwned::to_owned),
            file_path: None,
            timestamp,
        }
    }

    #[test]
    fn pure_qa_creates_zero_todos_and_clears_on_stop() {
        let mut engine = AutoTodoEngine::default();

        // Phase 1: user asks a question -> staged, no Todo created
        let a1 = engine.on_hook_event(
            &hook(
                AgentKind::ClaudeCode,
                AgentHookEventKind::UserPromptSubmit,
                "sess-qa",
                Some("Explain how Stripe webhook signature verification works"),
                None,
                1000,
            ),
            Some("payment"),
            Some("main"),
        );
        assert_eq!(a1, AutoTodoAction::None);
        assert_eq!(engine.pending_intents().len(), 1);

        // Read-only tool calls never promote
        for ro_tool in ["Read", "Grep", "Glob", "read_file"] {
            let a = engine.on_hook_event(
                &hook(
                    AgentKind::ClaudeCode,
                    AgentHookEventKind::PostToolUse,
                    "sess-qa",
                    None,
                    Some(ro_tool),
                    1005,
                ),
                Some("payment"),
                Some("main"),
            );
            assert_eq!(a, AutoTodoAction::None);
        }

        // Stop clears staged intent and emits nothing
        let a_stop = engine.on_hook_event(
            &hook(
                AgentKind::ClaudeCode,
                AgentHookEventKind::Stop,
                "sess-qa",
                None,
                None,
                1020,
            ),
            Some("payment"),
            Some("main"),
        );
        assert_eq!(a_stop, AutoTodoAction::None);
        assert!(engine.pending_intents().is_empty());
        assert!(engine.active_tasks().is_empty());
    }

    #[test]
    fn noise_prompts_are_filtered_and_write_tool_promotes_intent() {
        let mut engine = AutoTodoEngine::default();

        // Noise prompts ignored
        for noise in ["ok", "继续", "谢谢", "yes", "好的", "hi"] {
            assert_eq!(extract_clean_title(noise), None);
        }

        // Valid prompt staged
        let _ = engine.on_hook_event(
            &hook(
                AgentKind::ClaudeCode,
                AgentHookEventKind::UserPromptSubmit,
                "sess-1",
                Some("Fix Stripe webhook retry timeout bug in billing handler"),
                None,
                2000,
            ),
            Some("payment"),
            Some("fix-stripe"),
        );

        // Subsequent noise prompt does not overwrite the valid staged intent
        let _ = engine.on_hook_event(
            &hook(
                AgentKind::ClaudeCode,
                AgentHookEventKind::UserPromptSubmit,
                "sess-1",
                Some("继续"),
                None,
                2010,
            ),
            Some("payment"),
            Some("fix-stripe"),
        );
        assert_eq!(engine.pending_intents().len(), 1);

        // Write tool promotes staged intent to CreateOrMergeDoing
        let act = engine.on_hook_event(
            &hook(
                AgentKind::ClaudeCode,
                AgentHookEventKind::PostToolUse,
                "sess-1",
                None,
                Some("Edit"),
                2020,
            ),
            Some("payment"),
            Some("fix-stripe"),
        );
        match act {
            AutoTodoAction::CreateOrMergeDoing {
                title,
                repo_name,
                branch,
                agent,
                session_id,
                tag,
                is_merge,
                merge_into_task_id,
                ..
            } => {
                assert_eq!(
                    title,
                    "Fix Stripe webhook retry timeout bug in billing handler"
                );
                assert_eq!(repo_name.as_deref(), Some("payment"));
                assert_eq!(branch.as_deref(), Some("fix-stripe"));
                assert_eq!(agent, AgentKind::ClaudeCode);
                assert_eq!(session_id.as_deref(), Some("sess-1"));
                assert_eq!(tag, "auto/claude");
                assert!(!is_merge);
                assert_eq!(merge_into_task_id, None);
            }
            other => panic!("expected CreateOrMergeDoing, got {other:?}"),
        }
    }

    #[test]
    fn merge_window_45_min_deduplicates_same_repo_branch() {
        let mut engine = AutoTodoEngine::default();

        let _ = engine.on_hook_event(
            &hook(
                AgentKind::Codex,
                AgentHookEventKind::UserPromptSubmit,
                "sess-a",
                Some("Implement OAuth token refresh"),
                None,
                10_000,
            ),
            Some("api"),
            Some("feat-oauth"),
        );
        let first = engine.on_hook_event(
            &hook(
                AgentKind::Codex,
                AgentHookEventKind::PostToolUse,
                "sess-a",
                None,
                Some("apply_patch"),
                10_005,
            ),
            Some("api"),
            Some("feat-oauth"),
        );
        assert!(matches!(
            first,
            AutoTodoAction::CreateOrMergeDoing {
                is_merge: false,
                ..
            }
        ));
        engine.register_active_task_id(
            Some("api"),
            Some("feat-oauth"),
            Some("sess-a"),
            "t-abc1".to_string(),
        );

        // 20 minutes later, another prompt + edit on the same repo/branch -> merges!
        let _ = engine.on_hook_event(
            &hook(
                AgentKind::Codex,
                AgentHookEventKind::UserPromptSubmit,
                "sess-b",
                Some("Add unit test for OAuth token refresh"),
                None,
                10_005 + 20 * 60,
            ),
            Some("api"),
            Some("feat-oauth"),
        );
        let second = engine.on_hook_event(
            &hook(
                AgentKind::Codex,
                AgentHookEventKind::PostToolUse,
                "sess-b",
                None,
                Some("write_file"),
                10_005 + 20 * 60 + 5,
            ),
            Some("api"),
            Some("feat-oauth"),
        );
        assert!(matches!(
            second,
            AutoTodoAction::CreateOrMergeDoing {
                is_merge: true,
                ref merge_into_task_id,
                ..
            } if merge_into_task_id.as_deref() == Some("t-abc1")
        ));
        assert_eq!(engine.active_tasks().len(), 1);
    }

    #[test]
    fn commit_and_stop_auto_complete_active_task() {
        let mut engine = AutoTodoEngine::default();

        // Commit completion path
        let _ = engine.on_hook_event(
            &hook(
                AgentKind::ClaudeCode,
                AgentHookEventKind::UserPromptSubmit,
                "sess-c",
                Some("Refactor cache eviction policy"),
                None,
                5000,
            ),
            Some("core"),
            Some("refactor-cache"),
        );
        let _ = engine.on_hook_event(
            &hook(
                AgentKind::ClaudeCode,
                AgentHookEventKind::PostToolUse,
                "sess-c",
                None,
                Some("Write"),
                5010,
            ),
            Some("core"),
            Some("refactor-cache"),
        );
        engine.register_active_task_id(
            Some("core"),
            Some("refactor-cache"),
            Some("sess-c"),
            "t-c111".to_string(),
        );

        let done_commit = engine.on_new_commit("core", Some("refactor-cache"), "a1b2c3d");
        assert_eq!(
            done_commit,
            AutoTodoAction::MarkDone {
                task_id: Some("t-c111".to_string()),
                repo_name: Some("core".to_string()),
                branch: Some("refactor-cache".to_string()),
                commit_sha: Some("a1b2c3d".to_string()),
                note: None,
            }
        );

        // Stop completion path
        let _ = engine.on_hook_event(
            &hook(
                AgentKind::Cursor,
                AgentHookEventKind::UserPromptSubmit,
                "sess-d",
                Some("Polish dashboard spacing"),
                None,
                6000,
            ),
            Some("web"),
            Some("ui-polish"),
        );
        let _ = engine.on_hook_event(
            &hook(
                AgentKind::Cursor,
                AgentHookEventKind::PostToolUse,
                "sess-d",
                None,
                Some("edit_file"),
                6010,
            ),
            Some("web"),
            Some("ui-polish"),
        );
        let done_stop = engine.on_hook_event(
            &hook(
                AgentKind::Cursor,
                AgentHookEventKind::Stop,
                "sess-d",
                None,
                None,
                6050,
            ),
            Some("web"),
            Some("ui-polish"),
        );
        assert!(matches!(
            done_stop,
            AutoTodoAction::MarkDone {
                commit_sha: None,
                ..
            }
        ));
    }

    #[test]
    fn suggest_mode_and_workspace_dirty_promotion() {
        let mut engine = AutoTodoEngine::new(AutoTodoConfig {
            mode: AutoTodoMode::Suggest,
            merge_window_minutes: 45,
        });

        let _ = engine.on_hook_event(
            &hook(
                AgentKind::Antigravity,
                AgentHookEventKind::UserPromptSubmit,
                "sess-s",
                Some("Add dark mode theme tokens to design system"),
                None,
                7000,
            ),
            Some("cockpit"),
            Some("feat-theme"),
        );

        // Workspace dirty within 10 minutes promotes to EmitSuggestion
        let act = engine.on_workspace_dirty("cockpit", Some("feat-theme"), 7120);
        match act {
            AutoTodoAction::EmitSuggestion(sug) => {
                assert_eq!(sug.title, "Add dark mode theme tokens to design system");
                assert_eq!(sug.repo_name.as_deref(), Some("cockpit"));
                assert_eq!(sug.branch.as_deref(), Some("feat-theme"));
                assert_eq!(sug.agent, AgentKind::Antigravity);
            }
            other => panic!("expected EmitSuggestion, got {other:?}"),
        }
    }

    #[test]
    fn long_cjk_title_truncates_safely_within_56_chars() {
        let long = "这是一段非常非常非常长的中文开发需求描述用来测试自动标题提取逻辑在超过五十六个字符时能否安全截断不产生乱码并且保留关键信息";
        assert!(long.chars().count() > MAX_AUTO_TITLE_CHARS);
        let cleaned = extract_clean_title(long).expect("should extract");
        assert_eq!(cleaned.chars().count(), MAX_AUTO_TITLE_CHARS);
        assert!(cleaned.ends_with('…'));
    }
}
