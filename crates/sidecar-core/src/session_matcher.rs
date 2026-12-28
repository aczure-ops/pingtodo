//! Read-only local historical session discovery & Todo-to-Session provenance matching.
//!
//! Scans local session stores for Antigravity (`~/.gemini/antigravity/brain/*`),
//! Codex (`~/.codex/session_index.jsonl`), and Claude Code (`~/.claude/projects/*/*.jsonl`)
//! with strict read caps and zero writes, allowing Sidecar to trace where each Todo
//! originated so "去处理" returns to the original conversation instead of blindly
//! opening a new chat.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;

use chrono::DateTime;
use serde_json::Value;

use crate::models::{AgentKind, MatchedOriginSession, TodoItem};

/// Maximum Antigravity conversation directories inspected per refresh.
const MAX_ANTIGRAVITY_DIRS: usize = 80;
/// Maximum bytes read from each Antigravity `transcript.jsonl`.
const MAX_TRANSCRIPT_READ_BYTES: usize = 240 * 1024;
/// Maximum lines scanned per Antigravity `transcript.jsonl`.
const MAX_TRANSCRIPT_LINES: usize = 220;
/// Maximum chars retained per individual user prompt so huge pasted reports don't pollute matching.
const MAX_PROMPT_CHARS_PER_TURN: usize = 1600;
/// Maximum Codex entries retained from `session_index.jsonl`.
const MAX_CODEX_SESSIONS: usize = 60;
/// Maximum Claude Code session `.jsonl` files inspected.
const MAX_CLAUDE_FILES: usize = 30;
/// Maximum bytes read from each Claude Code `.jsonl`.
const MAX_CLAUDE_READ_BYTES: usize = 32 * 1024;
/// Maximum DSH `session_projcache/sessions/*.json` files inspected.
const MAX_DSH_SESSIONS: usize = 40;
/// Maximum OpenCode top-level sessions inspected from `opencode.db`.
const MAX_OPENCODE_SESSIONS: usize = 50;
/// Minimum topic relevance score required to claim a matched origin session.
const MIN_MATCH_SCORE: u32 = 28;

/// Normalized local historical session record from Antigravity / Codex / Claude Code.
#[derive(Debug, Clone)]
pub struct LocalSessionRecord {
    pub agent: AgentKind,
    pub session_id: String,
    pub title: String,
    pub search_query: String,
    pub updated_at: i64,
    pub title_lower: String,
    pub user_prompts_lower: String,
    pub written_files_lower: Vec<String>,
    pub cwd_lower: Option<String>,
}

/// Scan local session indexes across Antigravity, Codex, Claude Code, DSH, and OpenCode (100% read-only).
pub fn scan_local_sessions(home_dir: &Path) -> Vec<LocalSessionRecord> {
    scan_local_sessions_for_agents(
        home_dir,
        &[
            AgentKind::Antigravity,
            AgentKind::Codex,
            AgentKind::ClaudeCode,
            AgentKind::Dsh,
            AgentKind::OpenCode,
        ],
    )
}

/// Scan local session indexes ONLY for the specified Agents (e.g. user's connected Agents).
pub fn scan_local_sessions_for_agents(
    home_dir: &Path,
    allowed_agents: &[AgentKind],
) -> Vec<LocalSessionRecord> {
    let mut all = Vec::new();
    if allowed_agents.contains(&AgentKind::Antigravity) {
        all.extend(scan_antigravity_sessions(home_dir, MAX_ANTIGRAVITY_DIRS));
    }
    if allowed_agents.contains(&AgentKind::Codex) {
        all.extend(scan_codex_sessions(home_dir, MAX_CODEX_SESSIONS));
    }
    if allowed_agents.contains(&AgentKind::ClaudeCode) {
        all.extend(scan_claude_sessions(home_dir, MAX_CLAUDE_FILES));
    }
    if allowed_agents.contains(&AgentKind::Dsh) {
        all.extend(scan_dsh_sessions(home_dir, MAX_DSH_SESSIONS));
    }
    if allowed_agents.contains(&AgentKind::OpenCode) {
        all.extend(scan_opencode_sessions(home_dir, MAX_OPENCODE_SESSIONS));
    }

    all.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    all
}

/// Match every Todo item in a document against scanned local sessions.
pub fn match_todos_to_sessions(
    items: &[TodoItem],
    todo_filename: Option<&str>,
    ops_filename: Option<&str>,
    sessions: &[LocalSessionRecord],
    now_ts: i64,
) -> HashMap<String, MatchedOriginSession> {
    let mut out = HashMap::new();
    for item in items {
        if let Some(matched) =
            match_single_todo_to_session(item, todo_filename, ops_filename, sessions, now_ts)
        {
            out.insert(item.id.clone(), matched);
        }
    }
    out
}

/// Match a single Todo item to the highest-confidence existing local session.
pub fn match_single_todo_to_session(
    item: &TodoItem,
    todo_filename: Option<&str>,
    ops_filename: Option<&str>,
    sessions: &[LocalSessionRecord],
    now_ts: i64,
) -> Option<MatchedOriginSession> {
    // 0. Explicit provenance already recorded on the Todo (`<!-- agent:... session:... -->`)
    if let Some(explicit_sid) = item
        .origin_session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(found) = sessions.iter().find(|s| s.session_id == explicit_sid) {
            return Some(MatchedOriginSession {
                agent: item.origin_agent.unwrap_or(found.agent),
                session_id: found.session_id.clone(),
                title: found.title.clone(),
                search_query: found.search_query.clone(),
                updated_at: found.updated_at,
                match_reason: "原任务来源会话".to_string(),
                score: 1000,
            });
        }
        if let Some(explicit_agent) = item.origin_agent {
            let fallback_title = truncate_clean(&item.clean_text, 28);
            return Some(MatchedOriginSession {
                agent: explicit_agent,
                session_id: explicit_sid.to_string(),
                title: fallback_title.clone(),
                search_query: build_search_query(&fallback_title),
                updated_at: now_ts,
                match_reason: "原任务来源会话".to_string(),
                score: 950,
            });
        }
    }

    if sessions.is_empty() {
        return None;
    }

    let combined_text = build_todo_searchable_text(item);
    let ascii_tokens = extract_distinctive_ascii_tokens(&combined_text);
    let (cjk3_tokens, cjk2_tokens) = extract_distinctive_cjk_ngrams(&combined_text);

    let is_ops_alert = item.tags.iter().any(|t| t.eq_ignore_ascii_case("ops"))
        || item.title.contains("[告警]")
        || item
            .origin_path
            .as_deref()
            .is_some_and(|p| p.contains("ops-reports") || p.ends_with("ops-daily.md"));

    let ops_base_lower = ops_filename
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let todo_base_lower = todo_filename
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let repo_lower = item
        .repo_binding
        .as_ref()
        .map(|rb| rb.repo.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let mut best: Option<(u32, MatchedOriginSession)> = None;

    for sess in sessions {
        let mut topic_score: u32 = 0;
        let mut matched_ascii = 0u32;
        let mut matched_cjk = 0u32;

        // 1. Score distinctive ASCII tokens (domains, repo slugs, tool/service names)
        for tok in &ascii_tokens {
            if sess.title_lower.contains(tok.as_str()) {
                topic_score = topic_score.saturating_add(36);
                matched_ascii += 1;
            } else if sess.user_prompts_lower.contains(tok.as_str()) {
                topic_score = topic_score.saturating_add(24);
                matched_ascii += 1;
            }
        }

        // 2. Score distinctive 3-char CJK phrases (capped so long prompts don't dominate)
        let mut cjk3_pts = 0u32;
        for gram in &cjk3_tokens {
            if cjk3_pts >= 90 {
                break;
            }
            if sess.title_lower.contains(gram.as_str()) {
                cjk3_pts = cjk3_pts.saturating_add(22);
                matched_cjk += 1;
            } else if sess.user_prompts_lower.contains(gram.as_str()) {
                cjk3_pts = cjk3_pts.saturating_add(14);
                matched_cjk += 1;
            }
        }
        topic_score = topic_score.saturating_add(cjk3_pts);

        // 3. Score distinctive 2-char CJK terms (capped)
        let mut cjk2_pts = 0u32;
        for gram in &cjk2_tokens {
            if cjk2_pts >= 48 {
                break;
            }
            if sess.title_lower.contains(gram.as_str()) {
                cjk2_pts = cjk2_pts.saturating_add(10);
                matched_cjk += 1;
            } else if sess.user_prompts_lower.contains(gram.as_str()) {
                cjk2_pts = cjk2_pts.saturating_add(6);
                matched_cjk += 1;
            }
        }
        topic_score = topic_score.saturating_add(cjk2_pts);

        // 4. Repo cwd / repo name bonus (only boosts when there is already some topic overlap or direct binding)
        if let Some(ref repo) = repo_lower {
            if sess.cwd_lower.as_deref().is_some_and(|c| c.contains(repo))
                || sess.title_lower.contains(repo)
            {
                topic_score = topic_score.saturating_add(20);
            }
        }

        // 5. Direct file write authorship (NOT noisy `ls` output)
        let mut authorship_bonus: u32 = 0;
        let mut reason = if matched_ascii > 0 || matched_cjk > 0 {
            "匹配历史会话主题"
        } else {
            "关联历史会话"
        };

        if is_ops_alert {
            if let Some(ref ops_name) = ops_base_lower {
                if sess.written_files_lower.iter().any(|f| f == ops_name) {
                    authorship_bonus = authorship_bonus.saturating_add(55);
                    reason = "生成当日运营日报";
                }
            }
        }

        if let Some(ref todo_name) = todo_base_lower {
            if topic_score >= 16 && sess.written_files_lower.iter().any(|f| f == todo_name) {
                authorship_bonus = authorship_bonus.saturating_add(30);
                if reason == "匹配历史会话主题" {
                    reason = "编辑过当日待办";
                }
            }
        }

        let effective_score = topic_score.saturating_add(authorship_bonus);
        if effective_score < MIN_MATCH_SCORE {
            continue;
        }

        // Small recency tie-breaker (max +6 so topic accuracy always wins)
        let age_sec = now_ts.saturating_sub(sess.updated_at).max(0);
        let recency_bonus: u32 = if age_sec <= 86_400 {
            6
        } else if age_sec <= 7 * 86_400 {
            4
        } else if age_sec <= 30 * 86_400 {
            2
        } else {
            0
        };
        let total = effective_score.saturating_add(recency_bonus);

        let is_better = match &best {
            None => true,
            Some((best_score, best_match)) => {
                total > *best_score
                    || (total == *best_score && sess.updated_at > best_match.updated_at)
            }
        };
        if is_better {
            best = Some((
                total,
                MatchedOriginSession {
                    agent: sess.agent,
                    session_id: sess.session_id.clone(),
                    title: sess.title.clone(),
                    search_query: sess.search_query.clone(),
                    updated_at: sess.updated_at,
                    match_reason: reason.to_string(),
                    score: total,
                },
            ));
        }
    }

    best.map(|(_, m)| m)
}

// ---------------------------------------------------------------------------
// Antigravity scanner (`~/.gemini/antigravity/brain/<uuid>/`)
// ---------------------------------------------------------------------------

fn scan_antigravity_sessions(home_dir: &Path, limit: usize) -> Vec<LocalSessionRecord> {
    let brain_dir = home_dir.join(".gemini/antigravity/brain");
    let Ok(entries) = fs::read_dir(&brain_dir) else {
        return Vec::new();
    };

    let mut dirs: Vec<(i64, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_uuid_like(&name) {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        dirs.push((mtime, name, path));
    }

    dirs.sort_by_key(|b| std::cmp::Reverse(b.0));
    dirs.truncate(limit);

    let mut records = Vec::new();
    for (dir_mtime, conv_id, dir_path) in dirs {
        if let Some(rec) = parse_antigravity_conversation(&conv_id, &dir_path, dir_mtime) {
            records.push(rec);
        }
    }
    records
}

fn parse_antigravity_conversation(
    conv_id: &str,
    dir_path: &Path,
    dir_mtime: i64,
) -> Option<LocalSessionRecord> {
    let transcript_path = dir_path.join(".system_generated/logs/transcript.jsonl");
    let mut user_prompts: Vec<String> = Vec::new();
    let mut written_files_lower: Vec<String> = Vec::new();
    let mut updated_at = dir_mtime;

    if transcript_path.is_file() {
        if let Ok(meta) = fs::metadata(&transcript_path) {
            if let Ok(mod_t) = meta.modified() {
                if let Ok(dur) = mod_t.duration_since(UNIX_EPOCH) {
                    updated_at = updated_at.max(dur.as_secs() as i64);
                }
            }
        }

        if let Ok(file) = File::open(&transcript_path) {
            let reader = BufReader::new(file.take(MAX_TRANSCRIPT_READ_BYTES as u64));
            for (line_idx, line_res) in reader.lines().take(MAX_TRANSCRIPT_LINES).enumerate() {
                let Ok(line) = line_res else { break };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };

                let source = val.get("source").and_then(Value::as_str).unwrap_or("");
                let content = val.get("content").and_then(Value::as_str).unwrap_or("");

                // Skip child subagent / swarm worker conversations completely so we never
                // point the user to a hidden internal worker thread.
                if line_idx == 0
                    && source.eq_ignore_ascii_case("SYSTEM")
                    && (content.contains("sender=") || content.contains("Subagent"))
                {
                    return None;
                }

                // Extract genuine user prompts (`<USER_REQUEST>...</USER_REQUEST>`).
                if let Some(req) = extract_user_request_block(content) {
                    if !req.is_empty() {
                        user_prompts.push(cap_chars(&req, MAX_PROMPT_CHARS_PER_TURN));
                    }
                } else if line_idx == 0
                    && !content.trim().is_empty()
                    && !source.eq_ignore_ascii_case("SYSTEM")
                {
                    user_prompts.push(cap_chars(content.trim(), MAX_PROMPT_CHARS_PER_TURN));
                }

                // Extract explicitly written/edited filenames ONLY from tool_calls
                // (never from `ls` shell command output!).
                if let Some(calls) = val.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        let name = call
                            .get("name")
                            .or_else(|| call.get("tool_name"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if matches!(
                            name,
                            "write_file"
                                | "edit_file"
                                | "replace_file_content"
                                | "multi_replace_file_content"
                                | "write_to_file"
                        ) {
                            extract_paths_from_json(call, &mut written_files_lower);
                        }
                    }
                }
            }
        }
    }

    // Also harvest any top-level user-facing artifact metadata summaries in the brain dir.
    let mut artifact_titles: Vec<String> = Vec::new();
    if let Ok(entries) = fs::read_dir(dir_path) {
        for entry in entries.flatten() {
            let fname = entry.file_name().to_string_lossy().into_owned();
            if fname.ends_with(".md.metadata.json") {
                if let Ok(raw) = fs::read_to_string(entry.path()) {
                    if let Ok(meta) = serde_json::from_str::<Value>(&raw) {
                        if let Some(summary) = meta.get("summary").and_then(Value::as_str) {
                            let s = summary.trim();
                            if !s.is_empty() {
                                artifact_titles.push(s.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    let raw_title = user_prompts
        .first()
        .map(String::as_str)
        .or_else(|| artifact_titles.first().map(String::as_str))?;

    if is_ignored_automated_prompt(raw_title) {
        return None;
    }

    let clean_title = clean_session_title(raw_title);
    if clean_title.is_empty() {
        return None;
    }

    let search_query = build_search_query(raw_title);
    let mut combined_prompts = user_prompts.join("\n");
    if !artifact_titles.is_empty() {
        combined_prompts.push('\n');
        combined_prompts.push_str(&artifact_titles.join("\n"));
    }

    written_files_lower.sort();
    written_files_lower.dedup();

    Some(LocalSessionRecord {
        agent: AgentKind::Antigravity,
        session_id: conv_id.to_string(),
        title_lower: clean_title.to_ascii_lowercase(),
        title: clean_title,
        search_query,
        updated_at,
        user_prompts_lower: combined_prompts.to_ascii_lowercase(),
        written_files_lower,
        cwd_lower: None,
    })
}

fn extract_paths_from_json(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                if matches!(
                    k.as_str(),
                    "Path" | "path" | "TargetFile" | "target_file" | "file_path"
                ) {
                    if let Some(s) = v.as_str() {
                        if let Some(base) = Path::new(s).file_name().and_then(|n| n.to_str()) {
                            out.push(base.to_ascii_lowercase());
                        }
                    }
                } else {
                    extract_paths_from_json(v, out);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                extract_paths_from_json(item, out);
            }
        }
        Value::String(s) if s.starts_with('{') && s.contains("Path") => {
            if let Ok(parsed) = serde_json::from_str::<Value>(s) {
                extract_paths_from_json(&parsed, out);
            }
        }
        _ => {}
    }
}

fn extract_user_request_block(content: &str) -> Option<String> {
    let start_tag = "<USER_REQUEST>";
    let end_tag = "</USER_REQUEST>";
    let start = content.find(start_tag)?;
    let rest = &content[start + start_tag.len()..];
    let body = match rest.find(end_tag) {
        Some(end) => &rest[..end],
        None => rest,
    };
    let trimmed = body.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

// ---------------------------------------------------------------------------
// Codex scanner (`~/.codex/session_index.jsonl`)
// ---------------------------------------------------------------------------

fn scan_codex_sessions(home_dir: &Path, limit: usize) -> Vec<LocalSessionRecord> {
    let index_path = home_dir.join(".codex/session_index.jsonl");
    let Ok(raw) = fs::read_to_string(&index_path) else {
        return Vec::new();
    };

    let mut records = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(id) = val
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(thread_name) = val
            .get("thread_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let updated_at = val
            .get("updated_at")
            .and_then(Value::as_str)
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.timestamp())
            .unwrap_or(0);

        let clean_title = clean_session_title(thread_name);
        if clean_title.is_empty() {
            continue;
        }
        records.push(LocalSessionRecord {
            agent: AgentKind::Codex,
            session_id: id.to_string(),
            title_lower: clean_title.to_ascii_lowercase(),
            search_query: build_search_query(thread_name),
            title: clean_title,
            updated_at,
            user_prompts_lower: thread_name.to_ascii_lowercase(),
            written_files_lower: Vec::new(),
            cwd_lower: None,
        });
    }

    records.sort_by_key(|b| std::cmp::Reverse(b.updated_at));
    records.truncate(limit);
    records
}

// ---------------------------------------------------------------------------
// Claude Code scanner (`~/.claude/projects/*/*.jsonl`)
// ---------------------------------------------------------------------------

fn scan_claude_sessions(home_dir: &Path, limit: usize) -> Vec<LocalSessionRecord> {
    let projects_dir = home_dir.join(".claude/projects");
    let Ok(proj_entries) = fs::read_dir(&projects_dir) else {
        return Vec::new();
    };

    let mut files: Vec<(i64, PathBuf)> = Vec::new();
    for proj in proj_entries.flatten() {
        let proj_path = proj.path();
        if !proj_path.is_dir() {
            continue;
        }
        // Skip OS temp folders (e.g. `-private-var-folders-...-T` or Windows `AppData-Local-Temp`)
        // created by ephemeral one-shot CLI calls.
        let proj_name = proj.file_name().to_string_lossy().to_ascii_lowercase();
        if proj_name.contains("var-folders")
            || proj_name.contains("appdata-local-temp")
            || proj_name.starts_with("-tmp")
            || proj_name.starts_with("-private-tmp")
        {
            continue;
        }
        let Ok(sess_entries) = fs::read_dir(&proj_path) else {
            continue;
        };
        for entry in sess_entries.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let fname = entry.file_name().to_string_lossy().into_owned();
            if !fname.ends_with(".jsonl") || fname.starts_with("agent-") {
                continue;
            }
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            files.push((mtime, p));
        }
    }

    files.sort_by_key(|b| std::cmp::Reverse(b.0));
    files.truncate(limit);

    let mut records = Vec::new();
    for (mtime, path) in files {
        if let Some(rec) = parse_claude_session_file(&path, mtime) {
            records.push(rec);
        }
    }
    records
}

// ---------------------------------------------------------------------------
// DSH (DeepSeek Harness) scanner (`~/.dsh/storages/session_projcache/sessions/*.json`)
// ---------------------------------------------------------------------------

fn scan_dsh_sessions(home_dir: &Path, limit: usize) -> Vec<LocalSessionRecord> {
    let sessions_dir = home_dir
        .join(".dsh")
        .join("storages")
        .join("session_projcache")
        .join("sessions");
    let Ok(entries) = fs::read_dir(&sessions_dir) else {
        return Vec::new();
    };

    let mut files: Vec<(i64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        files.push((mtime, path));
    }

    files.sort_by_key(|b| std::cmp::Reverse(b.0));
    files.truncate(limit);

    let mut records = Vec::new();
    for (mtime, path) in files {
        if let Some(rec) = parse_dsh_session_file(&path, mtime) {
            records.push(rec);
        }
    }
    records
}

fn parse_dsh_session_file(path: &Path, mtime: i64) -> Option<LocalSessionRecord> {
    let raw = fs::read(path).ok()?;
    if raw.len() > 2 * 1024 * 1024 {
        return None;
    }
    let val: Value = serde_json::from_slice(&raw).ok()?;
    let record = val.get("record")?;
    let rows = record.get("rows")?;

    if rows
        .pointer("/sessionListMetadata/val/blank")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return None;
    }

    let session_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();

    let cwd_lower = rows
        .pointer("/workingDirectory/val")
        .and_then(Value::as_str)
        .or_else(|| record.pointer("/identity/cwd").and_then(Value::as_str))
        .map(|s| s.to_ascii_lowercase());

    let mut prompts: Vec<String> = Vec::new();
    if let Some(turns) = rows
        .pointer("/turnOutline/val/turns")
        .and_then(Value::as_array)
    {
        for turn in turns.iter().take(20) {
            if let Some(p) = turn.get("prompt").and_then(Value::as_str) {
                let t = p.trim();
                if !t.is_empty() {
                    let capped: String = t.chars().take(MAX_PROMPT_CHARS_PER_TURN).collect();
                    prompts.push(capped);
                }
            }
        }
    }
    if prompts.is_empty() {
        if let Some(first) = rows
            .pointer("/titleInput/val/first/text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            prompts.push(first.chars().take(MAX_PROMPT_CHARS_PER_TURN).collect());
        }
    }

    let raw_title = rows
        .pointer("/title/val")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("new session"));

    let fallback_prompt = prompts.first().map(String::as_str);
    let title_source = raw_title.or(fallback_prompt)?;
    if is_ignored_automated_prompt(title_source) {
        return None;
    }
    let clean_title = clean_session_title(title_source);
    if clean_title.is_empty() {
        return None;
    }

    let updated_ms = rows
        .pointer("/timeContext/val/lastMessageTime")
        .and_then(Value::as_i64)
        .or_else(|| {
            rows.pointer("/sessionListMetadata/val/lastPromptAt")
                .and_then(Value::as_i64)
        })
        .or_else(|| {
            record
                .pointer("/identity/createdAt")
                .and_then(Value::as_i64)
        })
        .unwrap_or(0);
    let updated_at = if updated_ms > 1_000_000_000_000 {
        updated_ms / 1000
    } else if updated_ms > 0 {
        updated_ms
    } else {
        mtime
    };

    let joined_prompts = prompts.join("\n").to_ascii_lowercase();
    let search_query = build_verbatim_search_query(raw_title.unwrap_or(title_source));

    Some(LocalSessionRecord {
        agent: AgentKind::Dsh,
        session_id,
        title_lower: clean_title.to_ascii_lowercase(),
        search_query,
        title: clean_title,
        updated_at,
        user_prompts_lower: joined_prompts,
        written_files_lower: Vec::new(),
        cwd_lower,
    })
}

// ---------------------------------------------------------------------------
// OpenCode scanner (`~/.local/share/opencode/opencode.db` or `%LOCALAPPDATA%\opencode\opencode.db`)
// ---------------------------------------------------------------------------

fn query_opencode_sqlite_json(db_path: &Path, sql: &str) -> Option<Vec<Value>> {
    let mut cmd = Command::new(crate::sqlite3_binary_name());
    crate::apply_no_window(&mut cmd);
    let out = cmd
        .arg("-readonly")
        .arg("-json")
        .arg("-cmd")
        .arg(".timeout 800")
        .arg(db_path)
        .arg(sql)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(Vec::new());
    }
    serde_json::from_str::<Vec<Value>>(trimmed).ok()
}

fn scan_opencode_sessions(home_dir: &Path, limit: usize) -> Vec<LocalSessionRecord> {
    let Some(db_path) = crate::find_opencode_db_path(home_dir) else {
        return Vec::new();
    };

    let sql_v2 = format!(
        "SELECT s.id, s.directory, s.title, s.time_updated, \
         (SELECT group_concat(substr(coalesce(json_extract(m.data, '$.text'), json_extract(m.data, '$.metadata.displayText'), ''), 1, 500), char(10)) \
          FROM (SELECT data FROM session_message WHERE session_id = s.id AND type = 'user' ORDER BY seq ASC LIMIT 6) m) AS prompts \
         FROM session_v2 s \
         WHERE s.parent_id IS NULL AND s.time_archived IS NULL \
         ORDER BY s.time_updated DESC LIMIT {limit};"
    );

    let rows = query_opencode_sqlite_json(&db_path, &sql_v2).or_else(|| {
        let sql_v1 = format!(
            "SELECT id, directory, title, time_updated, '' AS prompts \
             FROM session \
             WHERE parent_id IS NULL AND time_archived IS NULL \
             ORDER BY time_updated DESC LIMIT {limit};"
        );
        query_opencode_sqlite_json(&db_path, &sql_v1)
    });

    let Some(rows) = rows else {
        return Vec::new();
    };

    let mut records = Vec::new();
    for row in rows {
        let Some(id) = row
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let raw_title = row
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let prompts_raw = row
            .get("prompts")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");

        let first_prompt = prompts_raw
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("");

        let title_source = if !raw_title.is_empty()
            && !raw_title.starts_with("New session -")
            && !raw_title.ends_with(" conversation")
        {
            raw_title
        } else if !first_prompt.is_empty() {
            first_prompt
        } else {
            raw_title
        };
        if title_source.is_empty() || is_ignored_automated_prompt(title_source) {
            continue;
        }

        let clean_title = clean_session_title(title_source);
        if clean_title.is_empty() {
            continue;
        }

        let updated_raw = row.get("time_updated").and_then(Value::as_i64).unwrap_or(0);
        let updated_at = if updated_raw > 1_000_000_000_000 {
            updated_raw / 1000
        } else {
            updated_raw
        };

        let cwd_lower = row
            .get("directory")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "/")
            .map(|s| s.to_ascii_lowercase());

        let prompts_lower = if prompts_raw.is_empty() {
            title_source.to_ascii_lowercase()
        } else {
            format!("{raw_title}\n{prompts_raw}").to_ascii_lowercase()
        };

        records.push(LocalSessionRecord {
            agent: AgentKind::OpenCode,
            session_id: id.to_string(),
            title_lower: clean_title.to_ascii_lowercase(),
            search_query: build_verbatim_search_query(title_source),
            title: clean_title,
            updated_at,
            user_prompts_lower: prompts_lower,
            written_files_lower: Vec::new(),
            cwd_lower,
        });
    }

    records
}

fn parse_claude_session_file(path: &Path, mtime: i64) -> Option<LocalSessionRecord> {
    let file = File::open(path).ok()?;
    let reader = BufReader::new(file.take(MAX_CLAUDE_READ_BYTES as u64));

    let mut session_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(String::from)
        .unwrap_or_default();
    let mut cwd_lower: Option<String> = None;
    let mut prompts: Vec<String> = Vec::new();

    for line_res in reader.lines().take(80) {
        let Ok(line) = line_res else { break };
        let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if let Some(sid) = val
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            session_id = sid.to_string();
        }
        if cwd_lower.is_none() {
            if let Some(cwd) = val.get("cwd").and_then(Value::as_str) {
                cwd_lower = Some(cwd.to_ascii_lowercase());
            }
        }
        let is_user = val
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| t == "user")
            || val
                .get("message")
                .and_then(|m| m.get("role"))
                .and_then(Value::as_str)
                .is_some_and(|r| r == "user");
        if is_user {
            if let Some(text) = extract_claude_message_text(&val) {
                let t = text.trim();
                if !t.is_empty() && !t.starts_with("<command-") {
                    prompts.push(t.to_string());
                }
            }
        }
    }

    let first = prompts.first()?;
    if is_ignored_automated_prompt(first) {
        return None;
    }
    let clean_title = clean_session_title(first);
    if clean_title.is_empty() || session_id.is_empty() {
        return None;
    }

    Some(LocalSessionRecord {
        agent: AgentKind::ClaudeCode,
        session_id,
        title_lower: clean_title.to_ascii_lowercase(),
        search_query: build_search_query(first),
        title: clean_title,
        updated_at: mtime,
        user_prompts_lower: prompts.join("\n").to_ascii_lowercase(),
        written_files_lower: Vec::new(),
        cwd_lower,
    })
}

fn extract_claude_message_text(val: &Value) -> Option<String> {
    let content = val
        .get("message")
        .and_then(|m| m.get("content"))
        .or_else(|| val.get("content"))?;
    match content {
        Value::String(s) => Some(s.clone()),
        Value::Array(arr) => {
            let mut parts = Vec::new();
            for item in arr {
                if let Some(t) = item.get("text").and_then(Value::as_str) {
                    parts.push(t);
                }
            }
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(" "))
            }
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Text Normalization & Distinctive Token Extraction
// ---------------------------------------------------------------------------

fn build_todo_searchable_text(item: &TodoItem) -> String {
    let mut parts = Vec::new();
    if !item.clean_text.trim().is_empty() {
        parts.push(item.clean_text.trim().to_string());
    } else if !item.title.trim().is_empty() {
        parts.push(item.title.trim().to_string());
    }
    for note in &item.notes {
        let t = note.trim();
        if !t.is_empty() {
            parts.push(t.to_string());
        }
    }
    if let Some(ref rb) = item.repo_binding {
        parts.push(rb.repo.clone());
        if let Some(ref br) = rb.branch {
            parts.push(br.clone());
        }
    }
    parts.join(" ")
}

fn extract_distinctive_ascii_tokens(text: &str) -> Vec<String> {
    const STOP_WORDS: &[&str] = &[
        "http",
        "https",
        "www",
        "com",
        "org",
        "net",
        "todo",
        "ops",
        "p0",
        "p1",
        "p2",
        "ai",
        "pr",
        "git",
        "seo",
        "geo",
        "api",
        "url",
        "uv",
        "pv",
        "id",
        "md",
        "readme",
        "issues",
        "main",
        "master",
        "feat",
        "fix",
        "docs",
        "test",
        "code",
        "json",
        "html",
        "css",
        "app",
        "cli",
        "gui",
        "mac",
        "macos",
        "file",
        "path",
        "true",
        "false",
        "null",
        "none",
        "star",
        "desc",
        "description",
        "t0",
        "t1",
        "t2",
    ];
    let stop_set: HashSet<&str> = STOP_WORDS.iter().copied().collect();

    let mut tokens: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // Split keeping domain/repo tokens like `ai-bot.cn`, `l0vest0rm/ping4u`, `/admin/feedback`
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '/') {
            current.push(ch.to_ascii_lowercase());
        } else if !current.is_empty() {
            push_ascii_token(&current, &stop_set, &mut seen, &mut tokens);
            current.clear();
        }
    }
    if !current.is_empty() {
        push_ascii_token(&current, &stop_set, &mut seen, &mut tokens);
    }

    tokens
}

fn push_ascii_token(
    raw: &str,
    stop_set: &HashSet<&str>,
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    let trimmed = raw.trim_matches(|c| matches!(c, '.' | '/' | '-' | '_'));
    if trimmed.len() < 4 || trimmed.chars().all(|c| c.is_ascii_digit()) {
        return;
    }
    if !stop_set.contains(trimmed) && seen.insert(trimmed.to_string()) {
        out.push(trimmed.to_string());
    }
    // Also add meaningful slash/dot sub-segments (e.g. `l0vest0rm/ping4u` -> `ping4u`, `ruanyf/weekly` -> `ruanyf`)
    if trimmed.contains('/') {
        for seg in trimmed.split('/') {
            let s = seg.trim_matches(|c| matches!(c, '.' | '-' | '_'));
            if s.len() >= 4
                && !s.chars().all(|c| c.is_ascii_digit())
                && !stop_set.contains(s)
                && seen.insert(s.to_string())
            {
                out.push(s.to_string());
            }
        }
    }
}

fn extract_distinctive_cjk_ngrams(text: &str) -> (Vec<String>, Vec<String>) {
    const CJK_STOP_2: &[&str] = &[
        "这个",
        "我们",
        "一个",
        "以及",
        "进行",
        "处理",
        "问题",
        "工作",
        "今日",
        "任务",
        "可以",
        "需要",
        "继续",
        "修改",
        "方案",
        "已经",
        "没有",
        "怎么",
        "什么",
        "如果",
        "然后",
        "因为",
        "所以",
        "但是",
        "一下",
        "这里",
        "现在",
        "准备",
        "看看",
        "帮我",
        "以及",
        "目前",
        "所有",
        "全部",
        "进行",
        "相关",
        "功能",
        "支持",
        "实现",
        "检查",
        "确认",
        "优化",
        "更新",
        "添加",
        "删除",
        "同步",
        "使用",
        "通过",
        "默认",
        "自动",
        "手动",
        "来源",
        "日报",
        "告警",
        "待办",
        "核心",
        "增长",
        "优先",
        "并在",
        "或者",
        "并且",
        "严格",
        "定位",
        "切入",
        "带动",
        "追踪",
        "真实",
        "产品",
        "网站",
        "官网",
        "工具",
        "免费",
        "批量",
        "全榜",
        "第一",
        "第三方",
    ];
    let stop2: HashSet<&str> = CJK_STOP_2.iter().copied().collect();

    let mut runs: Vec<Vec<char>> = Vec::new();
    let mut cur: Vec<char> = Vec::new();
    for ch in text.chars() {
        if is_cjk(ch) {
            cur.push(ch);
        } else if !cur.is_empty() {
            runs.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        runs.push(cur);
    }

    let mut grams3 = Vec::new();
    let mut seen3 = HashSet::new();
    let mut grams2 = Vec::new();
    let mut seen2 = HashSet::new();

    for run in runs {
        if run.len() >= 3 {
            for win in run.windows(3) {
                let s: String = win.iter().collect();
                if seen3.insert(s.clone()) {
                    grams3.push(s);
                }
            }
        }
        if run.len() >= 2 {
            for win in run.windows(2) {
                let s: String = win.iter().collect();
                if !stop2.contains(s.as_str()) && seen2.insert(s.clone()) {
                    grams2.push(s);
                }
            }
        }
    }

    (grams3, grams2)
}

fn is_cjk(ch: char) -> bool {
    matches!(ch as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF)
}

fn is_uuid_like(s: &str) -> bool {
    if s.len() != 36 {
        return false;
    }
    let bytes = s.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if *b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn clean_session_title(raw: &str) -> String {
    let mut s = raw.replace(['\r', '\n', '\t'], " ");
    // Collapse repeated whitespace
    while s.contains("  ") {
        s = s.replace("  ", " ");
    }
    let trimmed = s.trim();
    // Strip leading slash command prefix (e.g., `/grill-me `) if followed by actual prompt
    let without_cmd = if trimmed.starts_with('/') {
        match trimmed.find(' ') {
            Some(idx) if !trimmed[idx + 1..].trim().is_empty() => trimmed[idx + 1..].trim(),
            _ => trimmed,
        }
    } else {
        trimmed
    };
    truncate_clean(without_cmd, 42)
}

/// Build a high-specificity, multi-clause verbatim word query (up to ~48 chars, zero `…`)
/// from the conversation's opening prompt so Antigravity's `Cmd + K` full-text search
/// narrows 350+ conversations down to the single unique #1 target conversation!
///
/// Per Antigravity's `search.md`:
/// - All space-separated words must appear in the same conversation's prompts (any order).
/// - Punctuation/brackets/quotes are replaced by spaces so every token is a clean whole word.
/// - Long filesystem paths and raw URLs are skipped so real topic words always fit.
/// - NEVER appends `…` (`U+2026`).
pub fn build_verbatim_search_query(raw: &str) -> String {
    let valid_lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('/') && !l.starts_with('<'))
        .take(5)
        .collect();
    let joined = if valid_lines.is_empty() {
        raw.trim().to_string()
    } else {
        valid_lines.join(" ")
    };

    let mut s = joined.trim();

    // Strip leading slash command on the same line (e.g. `/grill-me 现在我们要...`)
    if s.starts_with('/') {
        if let Some(idx) = s.find(char::is_whitespace) {
            let rest = s[idx..].trim();
            if !rest.is_empty() {
                s = rest;
            }
        }
    }

    // Strip leading short bracket tags like `【P0】`, `[P0]`, `[告警]`
    for (open, close) in [('【', '】'), ('[', ']')] {
        if s.starts_with(open) {
            if let Some(end_byte) = s.find(close) {
                let inner = &s[open.len_utf8()..end_byte];
                if inner.chars().count() <= 8 {
                    let after = s[end_byte + close.len_utf8()..].trim();
                    if !after.is_empty() {
                        s = after;
                    }
                }
            }
        }
    }

    // Strip leading list markers like `1、`, `1. `, `- `, `* `, `# `
    s = s.trim_start_matches(['#', '*', '-', '>', ' ']).trim();
    if let Some(first_ch) = s.chars().next() {
        if first_ch.is_ascii_digit() {
            let after_digits = s.trim_start_matches(|c: char| c.is_ascii_digit());
            if let Some(rest) = after_digits
                .strip_prefix('、')
                .or_else(|| after_digits.strip_prefix('.'))
                .or_else(|| after_digits.strip_prefix(')'))
            {
                let trimmed_rest = rest.trim();
                if !trimmed_rest.is_empty() {
                    s = trimmed_rest;
                }
            }
        }
    }

    let is_sep = |ch: char| {
        ch.is_whitespace()
            || matches!(
                ch,
                '，' | '。'
                    | '；'
                    | '！'
                    | '？'
                    | '（'
                    | '）'
                    | '('
                    | ')'
                    | '「'
                    | '」'
                    | '『'
                    | '』'
                    | '“'
                    | '”'
                    | '"'
                    | '【'
                    | '】'
                    | '['
                    | ']'
                    | '：'
                    | ':'
                    | '、'
                    | '+'
                    | '·'
                    | '—'
                    | '~'
                    | '`'
                    | '<'
                    | '>'
                    | '%'
            )
    };

    let mut tokens: Vec<String> = Vec::new();
    let mut total_chars = 0usize;
    for raw_tok in s.split(is_sep) {
        let tok = raw_tok.trim_matches(['.', '-', '/', '_', '*', '#', '>', '=', '&', '?', ',']);
        if tok.is_empty() {
            continue;
        }
        let tok_chars = tok.chars().count();
        // Skip long filesystem paths or full URLs so real human topic phrases aren't crowded out
        if (tok.contains('/') && tok_chars > 22)
            || tok.starts_with("http://")
            || tok.starts_with("https://")
            || tok_chars > 36
        {
            continue;
        }
        if total_chars + tok_chars > 48 && total_chars >= 22 {
            break;
        }
        total_chars += tok_chars + 1;
        tokens.push(tok.to_string());
    }

    if tokens.is_empty() {
        s.chars().filter(|c| !is_sep(*c)).take(24).collect()
    } else {
        tokens.join(" ")
    }
}

fn build_search_query(raw: &str) -> String {
    build_verbatim_search_query(raw)
}

fn is_ignored_automated_prompt(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower.starts_with("polish the following daily engineering")
        || lower.starts_with("polish the following ship log")
        || lower.starts_with("you are an automated")
        || lower.starts_with("[pingtodo]")
        || lower.starts_with("[sidecar]")
}

fn cap_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        s.chars().take(max_chars).collect()
    }
}

fn truncate_clean(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{TodoPriority, TodoStatus};

    fn make_todo(id: &str, title: &str, notes: Vec<&str>, tags: Vec<&str>) -> TodoItem {
        TodoItem {
            id: id.to_string(),
            display_index: 1,
            priority: TodoPriority::P1,
            status: TodoStatus::Pending,
            title: title.to_string(),
            clean_text: title.to_string(),
            tags: tags.into_iter().map(String::from).collect(),
            notes: notes.into_iter().map(String::from).collect(),
            repo_binding: None,
            commit_sha: None,
            carry_count: 0,
            triage_required: false,
            line_index: 0,
            block_end_line: 0,
            byte_start: 0,
            byte_end: 0,
            line_sha256: "sha".to_string(),
            origin_agent: None,
            origin_session_id: None,
            origin_path: None,
        }
    }

    #[test]
    fn matches_exact_antigravity_and_codex_origin_sessions_without_false_positives() {
        let sessions = vec![
            LocalSessionRecord {
                agent: AgentKind::Antigravity,
                session_id: "4f8008b7-1ba8-483a-a68b-6cf5a26e6578".into(),
                title: "把中转站的优先级放到导航栏设计产品方案".into(),
                search_query: "把中转站的优先级放到导航栏".into(),
                updated_at: 1_798_304_000,
                title_lower: "把中转站的优先级放到导航栏设计产品方案".into(),
                user_prompts_lower: "把中转站的优先级放到导航栏设计产品方案".into(),
                written_files_lower: vec![],
                cwd_lower: None,
            },
            LocalSessionRecord {
                agent: AgentKind::Antigravity,
                session_id: "2de77e5a-1111-2222-3333-444444444444".into(),
                title: "优先提交免费收录的高权重导航：ai-bot.cn、小众软件投稿".into(),
                search_query: "优先提交免费收录的高权重导航".into(),
                updated_at: 1_798_200_000,
                title_lower: "优先提交免费收录的高权重导航：ai-bot.cn、小众软件投稿".into(),
                user_prompts_lower:
                    "优先提交免费收录的高权重导航，只铺不买广告：中文：ai工具集（ai-bot.cn）、小众软件投稿、alternativeto"
                        .into(),
                written_files_lower: vec![],
                cwd_lower: None,
            },
            LocalSessionRecord {
                agent: AgentKind::Codex,
                session_id: "01a21887-b2f0-7c41-aaf9-e4bc5374bf70".into(),
                title: "分析 Ping4U 官网数据".into(),
                search_query: "分析 Ping4U 官网数据".into(),
                updated_at: 1_798_250_000,
                title_lower: "分析 ping4u 官网数据".into(),
                user_prompts_lower: "分析 ping4u 官网数据".into(),
                written_files_lower: vec![],
                cwd_lower: None,
            },
        ];

        // Todo 1: Directory submission -> must match `2de77e5a` (NOT newer unrelated `4f8008b7`)
        let nav_todo = make_todo(
            "t-nav",
            "批量提交免费 AI 工具导航站并在 PostHog 建外链 referrer 归因看板",
            vec![
                "优先提交免费收录渠道（国内：ai-bot.cn、小众软件、效率导航；海外：AlternativeTo）",
            ],
            vec!["SEO/GEO"],
        );
        let m1 = match_single_todo_to_session(
            &nav_todo,
            Some("todo-2026-12-26.md"),
            Some("2026-12-26.md"),
            &sessions,
            1_798_305_000,
        )
        .expect("should match directory submission conversation");
        assert_eq!(m1.session_id, "2de77e5a-1111-2222-3333-444444444444");
        assert_eq!(m1.agent, AgentKind::Antigravity);

        // Todo 2: Completely unrelated todo -> must return None (no hallucinated session)
        let unrelated = make_todo("t-none", "买一箱矿泉水放到客厅", vec![], vec![]);
        assert!(match_single_todo_to_session(
            &unrelated,
            Some("todo-2026-12-26.md"),
            Some("2026-12-26.md"),
            &sessions,
            1_798_305_000,
        )
        .is_none());
    }

    #[test]
    fn skips_subagent_system_transcripts_and_parses_user_request_sessions() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path();

        // 1. Child worker session (must be ignored)
        let child_dir = home.join(
            ".gemini/antigravity/brain/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/.system_generated/logs",
        );
        fs::create_dir_all(&child_dir).unwrap();
        fs::write(
            child_dir.join("transcript.jsonl"),
            r#"{"source":"SYSTEM","type":"SYSTEM_MESSAGE","content":"<SYSTEM_MESSAGE>\n[Message] sender=parent-id content=do work"}"#,
        )
        .unwrap();

        // 2. Real user conversation (must be parsed)
        let user_dir = home.join(
            ".gemini/antigravity/brain/11111111-2222-3333-4444-555555555555/.system_generated/logs",
        );
        fs::create_dir_all(&user_dir).unwrap();
        fs::write(
            user_dir.join("transcript.jsonl"),
            r#"{"source":"USER","type":"USER_INPUT","content":"<USER_REQUEST>\n【P0】立即补登 sso.ping4u.cc 清空反馈\n</USER_REQUEST>"}
{"source":"MODEL","tool_calls":[{"name":"write_file","arguments":{"Path":"/tmp/ops-reports/2026-12-26.md"}}]}"#,
        )
        .unwrap();

        let scanned = scan_antigravity_sessions(home, 10);
        assert_eq!(scanned.len(), 1);
        assert_eq!(
            scanned[0].session_id,
            "11111111-2222-3333-4444-555555555555"
        );
        assert!(scanned[0].title.contains("立即补登 sso.ping4u.cc"));
        assert!(scanned[0]
            .written_files_lower
            .contains(&"2026-12-26.md".to_string()));
    }

    #[test]
    fn filters_temp_claude_dirs_and_respects_connected_agent_scope() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path();

        // 1. Ephemeral Claude temp-dir polish session (must be skipped even when scanning Claude)
        let temp_claude = home.join(".claude/projects/-private-var-folders-2--97bb-T");
        fs::create_dir_all(&temp_claude).unwrap();
        fs::write(
            temp_claude.join("s1.jsonl"),
            r#"{"type":"user","sessionId":"s1","content":"Polish the following daily engineering ship log..."}"#,
        )
        .unwrap();

        // 2. Real Claude session in a normal workspace
        let real_claude = home.join(".claude/projects/-Users-alice-code-ping4u");
        fs::create_dir_all(&real_claude).unwrap();
        fs::write(
            real_claude.join("s2.jsonl"),
            r#"{"type":"user","sessionId":"s2","cwd":"/Users/alice/code/ping4u","content":"分析 ping4u 官网数据"}"#,
        )
        .unwrap();

        // Scanning Claude skips temp dir and keeps only s2
        let claude_only = scan_local_sessions_for_agents(home, &[AgentKind::ClaudeCode]);
        assert_eq!(claude_only.len(), 1);
        assert_eq!(claude_only[0].session_id, "s2");

        // Scanning ONLY Antigravity (when user only connected Antigravity) returns zero Claude sessions
        let agy_only = scan_local_sessions_for_agents(home, &[AgentKind::Antigravity]);
        assert!(agy_only.is_empty());
    }

    #[test]
    fn verbatim_search_query_never_appends_ellipsis_or_broken_brackets() {
        let q1 = build_verbatim_search_query(
            "【P0】立即补登 sso.ping4u.cc，查清「连掉 113 个在售品 + GSC 产品摘要跌至 120」的根因",
        );
        assert!(q1.starts_with("立即补登 sso.ping4u.cc 查清 连掉 113 个在售品"));
        assert!(!q1.contains('…'));
        assert!(!q1.contains('【'));

        let q2 = build_verbatim_search_query(
            "优先提交免费收录的高权重导航，只铺不买广告：\n中文：AI 工具集（ai-bot.cn）",
        );
        assert!(q2.contains("优先提交免费收录的高权重导航"));
        assert!(q2.contains("ai-bot.cn"));
        assert!(!q2.contains('…'));

        let q3 = build_verbatim_search_query(
            "在 /Users/alice/Documents/workspace/website 目录下执行 Ping4U「每日低价汇总」",
        );
        assert!(q3.contains("Ping4U"));
        assert!(q3.contains("每日低价汇总"));
        assert!(!q3.contains('…'));

        let q4 = build_verbatim_search_query("帮我续跑第三批行业数据 v14.0 研报");
        assert_eq!(q4, "帮我续跑第三批行业数据 v14.0 研报");
    }
}
