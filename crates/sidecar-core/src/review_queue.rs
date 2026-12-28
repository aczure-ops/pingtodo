//! Read-only "Waiting on You" delivery review queue scanner & merger.
//!
//! Strictly read-only against user agent artifact directories (`~/.gemini/antigravity/brain`,
//! `~/.codex/session_index.jsonl`) so completed AI deliverables surface in Sidecar's
//! "待你验收" inbox without polluting the owner's formal `todo-YYYY-MM-DD.md`.

use std::collections::HashSet;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;

use chrono::DateTime;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{ReviewItemSource, ReviewWaitingKind, WaitingReviewItem};

/// Default lookback window (hours) for filesystem-scanned deliverables (7 days so
/// conversations waiting on user decisions over a weekend never silently disappear).
pub const DEFAULT_REVIEW_MAX_AGE_HOURS: u64 = 168;

/// Default maximum number of review items returned to the UI (UI collapses beyond top 8 with "展开更多").
pub const DEFAULT_REVIEW_LIMIT: usize = 40;

/// Maximum number of dismissed review IDs persisted in `AppConfig`.
pub const MAX_DISMISSED_REVIEW_IDS: usize = 200;

/// Maximum Unicode scalar characters kept in a review item's title.
pub const MAX_REVIEW_TITLE_CHARS: usize = 48;

/// Maximum Unicode scalar characters kept in a review item's summary.
pub const MAX_REVIEW_SUMMARY_CHARS: usize = 150;

/// Maximum Unicode scalar characters kept in a detected pending blocker line.
pub const MAX_REVIEW_BLOCKER_CHARS: usize = 130;

/// Maximum real top-level Antigravity conversations inspected (counted AFTER skipping subagents/workers!).
const MAX_ANTIGRAVITY_TOP_LEVEL_CONVS: usize = 100;

/// Safety cap on total brain directories checked while skipping subagents.
const MAX_ANTIGRAVITY_RAW_DIRS_SCANNED: usize = 400;

/// Maximum tail bytes read from each `transcript.jsonl` to inspect the latest finished turn.
const MAX_TRANSCRIPT_TAIL_BYTES: u64 = 96 * 1024;

/// Maximum tail lines scanned from `~/.codex/session_index.jsonl`.
const CODEX_SESSION_TAIL_LINES: usize = 50;

/// Directory names excluded when scanning `~/.gemini/antigravity/brain/*`.
const SKIPPED_BRAIN_DIRS: &[&str] = &["tempmediaStorage", ".system_generated", "scratch"];

#[derive(Debug, Deserialize)]
struct AntigravityArtifactMetadata {
    #[serde(default)]
    summary: String,
    #[serde(rename = "updatedAt", default)]
    updated_at: String,
    #[serde(rename = "userFacing", default)]
    user_facing: bool,
}

#[derive(Debug, Deserialize)]
struct CodexSessionIndexEntry {
    #[serde(default)]
    id: String,
    #[serde(default)]
    thread_name: String,
    #[serde(default)]
    updated_at: String,
}

/// Strictly read-only scan of local agent deliverable sources under `home_dir`:
/// 1. `~/.gemini/antigravity/brain/*/*.md.metadata.json` (depth strictly 2)
/// 2. Last 20 lines of `~/.codex/session_index.jsonl`
pub fn scan_waiting_reviews(
    home_dir: &Path,
    now_ts: i64,
    max_age_hours: u64,
    dismissed_ids: &[String],
) -> Vec<WaitingReviewItem> {
    let dismissed: HashSet<&str> = dismissed_ids.iter().map(String::as_str).collect();
    let cutoff_ts = now_ts.saturating_sub(
        i64::try_from(max_age_hours)
            .unwrap_or(48)
            .saturating_mul(3600),
    );

    let mut items = Vec::new();
    scan_antigravity_brain(home_dir, cutoff_ts, &dismissed, &mut items);
    scan_antigravity_finished_replies(home_dir, cutoff_ts, &dismissed, &mut items);
    scan_codex_sessions(home_dir, cutoff_ts, &dismissed, &mut items);
    scan_dsh_sessions(home_dir, cutoff_ts, &dismissed, &mut items);
    scan_opencode_sessions(home_dir, cutoff_ts, &dismissed, &mut items);

    items.sort_by(|a, b| {
        b.finished_at
            .cmp(&a.finished_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    items
}

/// Merge filesystem-scanned deliverables with real-time hook deliverables,
/// filtering dismissed IDs, deduplicating, sorting newest-first, and capping at `limit`.
pub fn merge_waiting_reviews(
    scanned: Vec<WaitingReviewItem>,
    hook_items: &[WaitingReviewItem],
    dismissed_ids: &[String],
    limit: usize,
) -> Vec<WaitingReviewItem> {
    if limit == 0 {
        return Vec::new();
    }

    let dismissed: HashSet<&str> = dismissed_ids.iter().map(String::as_str).collect();
    let mut combined: Vec<WaitingReviewItem> = scanned
        .into_iter()
        .chain(hook_items.iter().cloned())
        .filter(|item| !dismissed.contains(item.id.as_str()))
        .collect();

    combined.sort_by(|a, b| {
        b.finished_at
            .cmp(&a.finished_at)
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut seen_ids = HashSet::new();
    let mut seen_paths: HashSet<(ReviewItemSource, String)> = HashSet::new();
    let mut seen_antigravity_sessions: HashSet<String> = HashSet::new();
    let mut deduped = Vec::with_capacity(combined.len().min(limit));

    for item in combined {
        if !seen_ids.insert(item.id.clone()) {
            continue;
        }
        if let Some(ref path) = item.target_path {
            if !path.is_empty() && !seen_paths.insert((item.source, path.clone())) {
                continue;
            }
        }
        if matches!(
            item.source,
            ReviewItemSource::AntigravityArtifact | ReviewItemSource::AntigravityConversation
        ) {
            if let Some(ref sid) = item.session_id {
                if !sid.is_empty() && !seen_antigravity_sessions.insert(sid.clone()) {
                    continue;
                }
            }
        }
        deduped.push(item);
        if deduped.len() >= limit {
            break;
        }
    }

    deduped
}

/// Append a dismissed review ID while deduplicating and capping history at [`MAX_DISMISSED_REVIEW_IDS`].
pub fn push_dismissed_review_id(dismissed_ids: &mut Vec<String>, review_id: String) {
    if dismissed_ids.iter().any(|existing| existing == &review_id) {
        return;
    }
    dismissed_ids.push(review_id);
    if dismissed_ids.len() > MAX_DISMISSED_REVIEW_IDS {
        let overflow = dismissed_ids.len() - MAX_DISMISSED_REVIEW_IDS;
        dismissed_ids.drain(0..overflow);
    }
}

/// Compute a lightweight directory/file mtime fingerprint for background polling
/// (zero file-content reads unless something changed).
pub fn review_sources_fingerprint(home_dir: &Path) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();

    let brain_dir = home_dir.join(".gemini").join("antigravity").join("brain");
    if let Ok(entries) = fs::read_dir(&brain_dir) {
        let mut dir_records: Vec<(String, u64, u64, u64)> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if should_skip_brain_dir(&name) {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                if !meta.is_dir() {
                    continue;
                }
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let transcript = entry
                    .path()
                    .join(".system_generated")
                    .join("logs")
                    .join("transcript.jsonl");
                let (t_mtime, t_len) = fs::metadata(&transcript)
                    .ok()
                    .map(|tm| {
                        let mt = tm
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        (mt, tm.len())
                    })
                    .unwrap_or((0, 0));
                dir_records.push((name, mtime, t_mtime, t_len));
            }
        }
        dir_records.sort_unstable();
        dir_records.hash(&mut hasher);
    }

    let codex_index = home_dir.join(".codex").join("session_index.jsonl");
    if let Ok(meta) = fs::metadata(&codex_index) {
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        mtime.hash(&mut hasher);
        meta.len().hash(&mut hasher);
    }

    let dsh_sessions_dir = home_dir
        .join(".dsh")
        .join("storages")
        .join("session_projcache")
        .join("sessions");
    if let Ok(entries) = fs::read_dir(&dsh_sessions_dir) {
        let mut dsh_records: Vec<(String, u64, u64)> = Vec::new();
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if !meta.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                dsh_records.push((name, mtime, meta.len()));
            }
        }
        dsh_records.sort_unstable();
        dsh_records.hash(&mut hasher);
    }

    for opencode_db_dir in crate::opencode_data_dirs(home_dir) {
        for fname in ["opencode.db", "opencode.db-wal"] {
            if let Ok(meta) = fs::metadata(opencode_db_dir.join(fname)) {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                opencode_db_dir.hash(&mut hasher);
                fname.hash(&mut hasher);
                mtime.hash(&mut hasher);
                meta.len().hash(&mut hasher);
            }
        }
    }

    hasher.finish()
}

/// Create a realistic waiting-review sample item for `--demo` sandbox mode.
pub fn create_demo_waiting_reviews(
    now_ts: i64,
    demo_md_path: Option<&Path>,
) -> Vec<WaitingReviewItem> {
    let finished_at = now_ts.saturating_sub(2 * 3600);
    let target = demo_md_path.map(|p| p.to_string_lossy().into_owned());
    vec![WaitingReviewItem {
        id: "ag:demo00000001:v1".to_string(),
        source: ReviewItemSource::AntigravityArtifact,
        agent_label: "Antigravity".to_string(),
        title: "支付回调幂等与签名容差方案预览".to_string(),
        summary: "已输出 Stripe 回调签名 300s 容差与 24h 幂等去重设计预览，等你拍板后再决定是否转入今日待办。".to_string(),
        waiting_kind: ReviewWaitingKind::NeedsDecision,
        pending_blocker: None,
        search_query: Some("支付回调幂等与签名容差".to_string()),
        target_path: target,
        repo_name: Some("payment-gateway".to_string()),
        branch: Some("fix-stripe-webhook".to_string()),
        finished_at,
        session_id: Some("demo-conv-0001".to_string()),
    }]
}

/// Compute the first 12 lowercase hex chars of SHA-256 of `input`.
pub fn sha256_prefix_12(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let hex_str = hex::encode(hasher.finalize());
    hex_str.chars().take(12).collect()
}

/// Safely truncate a string on Unicode scalar boundaries to at most `max_chars` chars.
pub fn truncate_chars(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim();
    if max_chars == 0 {
        return String::new();
    }
    let count = trimmed.chars().count();
    if count <= max_chars {
        trimmed.to_string()
    } else if max_chars == 1 {
        "…".to_string()
    } else {
        let mut out: String = trimmed.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    }
}

// ---------------------------------------------------------------------------
// Internal Scanners & Formatters
// ---------------------------------------------------------------------------

fn should_skip_brain_dir(name: &str) -> bool {
    name.starts_with('.') || SKIPPED_BRAIN_DIRS.contains(&name)
}

fn scan_antigravity_brain(
    home_dir: &Path,
    cutoff_ts: i64,
    dismissed: &HashSet<&str>,
    out: &mut Vec<WaitingReviewItem>,
) {
    let brain_dir = home_dir.join(".gemini").join("antigravity").join("brain");
    let Ok(level1) = fs::read_dir(&brain_dir) else {
        return;
    };

    for dir_entry in level1.flatten() {
        let dir_name = dir_entry.file_name().to_string_lossy().into_owned();
        if should_skip_brain_dir(&dir_name) {
            continue;
        }
        let Ok(file_type) = dir_entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }

        // Depth strictly 2: inspect only direct files inside each conversation directory.
        let Ok(level2) = fs::read_dir(dir_entry.path()) else {
            continue;
        };

        for entry in level2.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_file() {
                continue;
            }
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Some(md_name) = file_name.strip_suffix(".metadata.json") else {
                continue;
            };
            if !md_name.ends_with(".md") {
                continue;
            }

            let md_path = dir_entry.path().join(md_name);
            if !md_path.is_file() {
                continue;
            }

            let Ok(raw_bytes) = fs::read(entry.path()) else {
                continue;
            };
            let Ok(meta) = serde_json::from_slice::<AntigravityArtifactMetadata>(&raw_bytes) else {
                continue;
            };
            if !meta.user_facing {
                continue;
            }

            let Ok(dt) = DateTime::parse_from_rfc3339(meta.updated_at.trim()) else {
                continue;
            };
            let updated_at_ts = dt.timestamp();
            if updated_at_ts < cutoff_ts {
                continue;
            }

            let md_path_str = md_path.to_string_lossy().into_owned();
            let id = format!("ag:{}:{updated_at_ts}", sha256_prefix_12(&md_path_str));
            if dismissed.contains(id.as_str()) {
                continue;
            }

            let title = extract_markdown_h1_title(&md_path)
                .unwrap_or_else(|| beautify_md_filename(md_name));
            let summary = truncate_chars(&meta.summary, MAX_REVIEW_SUMMARY_CHARS);

            out.push(WaitingReviewItem {
                id,
                source: ReviewItemSource::AntigravityArtifact,
                agent_label: "Antigravity".to_string(),
                title,
                summary,
                waiting_kind: ReviewWaitingKind::Completed,
                pending_blocker: None,
                search_query: None,
                target_path: Some(md_path_str),
                repo_name: None,
                branch: None,
                finished_at: updated_at_ts,
                session_id: Some(dir_name.clone()),
            });
        }
    }
}

/// Read-only scanner for recently completed Antigravity top-level conversation replies
/// (`~/.gemini/antigravity/brain/<uuid>/.system_generated/logs/transcript.jsonl`).
///
/// Captures substantive completed turns (e.g. batch runs, code changes, or reports that end
/// with plain chat summaries or pending blockers like "余额耗尽暂停") without polluting `todo.md`.
fn scan_antigravity_finished_replies(
    home_dir: &Path,
    cutoff_ts: i64,
    dismissed: &HashSet<&str>,
    out: &mut Vec<WaitingReviewItem>,
) {
    let brain_dir = home_dir.join(".gemini").join("antigravity").join("brain");
    let Ok(entries) = fs::read_dir(&brain_dir) else {
        return;
    };

    let mut candidates: Vec<(i64, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let dir_name = entry.file_name().to_string_lossy().into_owned();
        if should_skip_brain_dir(&dir_name) || !is_uuid_like(&dir_name) {
            continue;
        }
        let transcript_path = entry
            .path()
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        let Ok(meta) = fs::metadata(&transcript_path) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if mtime < cutoff_ts {
            continue;
        }
        candidates.push((mtime, dir_name, transcript_path));
    }

    candidates.sort_by_key(|b| std::cmp::Reverse(b.0));
    candidates.truncate(MAX_ANTIGRAVITY_RAW_DIRS_SCANNED);

    // Filter out child subagents/swarm workers FIRST so they never steal scan quota from real top-level conversations!
    let mut top_level_inspected = 0usize;
    for (mtime, conv_id, transcript_path) in candidates {
        if top_level_inspected >= MAX_ANTIGRAVITY_TOP_LEVEL_CONVS {
            break;
        }
        match parse_finished_antigravity_reply(
            &conv_id,
            &transcript_path,
            mtime,
            cutoff_ts,
            dismissed,
        ) {
            TranscriptScanOutcome::SubagentSkipped => continue,
            TranscriptScanOutcome::TopLevelNoItem => {
                top_level_inspected += 1;
            }
            TranscriptScanOutcome::Matched(item) => {
                top_level_inspected += 1;
                out.push(*item);
            }
        }
    }
}

enum TranscriptScanOutcome {
    SubagentSkipped,
    TopLevelNoItem,
    Matched(Box<WaitingReviewItem>),
}

fn parse_finished_antigravity_reply(
    conv_id: &str,
    transcript_path: &Path,
    file_mtime: i64,
    cutoff_ts: i64,
    dismissed: &HashSet<&str>,
) -> TranscriptScanOutcome {
    let Ok(mut file) = File::open(transcript_path) else {
        return TranscriptScanOutcome::SubagentSkipped;
    };
    let Ok(meta) = file.metadata() else {
        return TranscriptScanOutcome::SubagentSkipped;
    };
    let file_len = meta.len();

    // 1. Inspect line 0 to filter out child subagents/workers and harvest the opening search phrase.
    let mut first_line = String::new();
    {
        let mut head_reader = BufReader::new(&file);
        let _ = head_reader.read_line(&mut first_line);
    }
    let Ok(first_val) = serde_json::from_str::<Value>(first_line.trim()) else {
        return TranscriptScanOutcome::SubagentSkipped;
    };
    let first_source = first_val
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("");
    let first_content = first_val
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("");
    if first_source.eq_ignore_ascii_case("SYSTEM")
        && (first_content.contains("sender=") || first_content.contains("Subagent"))
    {
        return TranscriptScanOutcome::SubagentSkipped;
    }
    let first_prompt = extract_user_request_text(first_content)
        .unwrap_or_else(|| first_content.trim().to_string());
    let search_query = build_review_search_query(&first_prompt);

    // 2. Read only the tail window (<= 96 KB) so multi-megabyte transcripts parse in sub-millisecond time.
    let tail_start = file_len.saturating_sub(MAX_TRANSCRIPT_TAIL_BYTES);
    if file.seek(SeekFrom::Start(tail_start)).is_err() {
        return TranscriptScanOutcome::TopLevelNoItem;
    }
    let mut tail_buf = Vec::new();
    if file.read_to_end(&mut tail_buf).is_err() {
        return TranscriptScanOutcome::TopLevelNoItem;
    }
    let tail_str = String::from_utf8_lossy(&tail_buf);

    let mut parsed_lines: Vec<Value> = Vec::new();
    for (idx, line) in tail_str.lines().enumerate() {
        // When seeking mid-file, line 0 is likely a partial JSON fragment; skip it safely.
        if tail_start > 0 && idx == 0 {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            parsed_lines.push(val);
        }
    }

    // 3. The conversation MUST have ended on a visible final assistant reply (not mid-tool-call).
    let Some(last) = parsed_lines.last() else {
        return TranscriptScanOutcome::TopLevelNoItem;
    };
    let last_source = last.get("source").and_then(Value::as_str).unwrap_or("");
    let last_type = last.get("type").and_then(Value::as_str).unwrap_or("");
    let has_pending_tools = last
        .get("tool_calls")
        .and_then(Value::as_array)
        .is_some_and(|arr| !arr.is_empty());
    if !last_source.eq_ignore_ascii_case("MODEL")
        || !last_type.eq_ignore_ascii_case("PLANNER_RESPONSE")
        || has_pending_tools
    {
        return TranscriptScanOutcome::TopLevelNoItem;
    }

    let Some(reply_raw) = last
        .get("content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return TranscriptScanOutcome::TopLevelNoItem;
    };
    if reply_raw.chars().count() < 24 {
        return TranscriptScanOutcome::TopLevelNoItem;
    }

    let finished_at = last
        .get("created_at")
        .and_then(Value::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.timestamp())
        .unwrap_or(file_mtime);
    if finished_at < cutoff_ts {
        return TranscriptScanOutcome::TopLevelNoItem;
    }

    // 4. Anti-noise gate: surface conversations that EITHER ran substantive work tools,
    //    OR hit a blocker, OR asked the user a concrete decision question ("等你拍板"),
    //    OR emitted explicit completion signals.
    let mut work_tool_calls = 0u32;
    let mut latest_substantive_prompt: Option<String> = None;
    let mut touched_paths: Vec<String> = Vec::new();

    for val in parsed_lines.iter().rev() {
        let src = val.get("source").and_then(Value::as_str).unwrap_or("");
        let kind = val.get("type").and_then(Value::as_str).unwrap_or("");
        if src.starts_with("USER") || kind == "USER_INPUT" {
            if latest_substantive_prompt.is_none() {
                if let Some(content) = val.get("content").and_then(Value::as_str) {
                    if let Some(req) = extract_user_request_text(content) {
                        if is_substantive_user_task_prompt(&req) {
                            latest_substantive_prompt = Some(req);
                        }
                    }
                }
            }
            if work_tool_calls > 0 {
                break;
            }
            continue;
        }
        if let Some(calls) = val.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                collect_tool_paths(call, &mut touched_paths);
                let name = call
                    .get("name")
                    .or_else(|| call.get("tool_name"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if matches!(
                    name,
                    "run_command"
                        | "write_file"
                        | "edit_file"
                        | "replace_file_content"
                        | "multi_replace_file_content"
                        | "write_to_file"
                        | "call_mcp_tool"
                        | "invoke_subagent"
                        | "swarm"
                        | "run_workflow"
                ) {
                    work_tool_calls += 1;
                }
            }
        }
    }

    // Harvest a couple more paths from earlier in the tail window if we didn't find a git repo yet.
    if touched_paths.is_empty() {
        for val in parsed_lines.iter().rev().take(40) {
            if let Some(calls) = val.get("tool_calls").and_then(Value::as_array) {
                for call in calls {
                    collect_tool_paths(call, &mut touched_paths);
                }
            }
        }
    }

    let pending_blocker = extract_pending_blocker(reply_raw);
    let decision_prompt = extract_decision_prompt(reply_raw);
    let has_completion_signal = contains_completion_signal(reply_raw);
    if work_tool_calls == 0
        && pending_blocker.is_none()
        && decision_prompt.is_none()
        && !has_completion_signal
    {
        return TranscriptScanOutcome::TopLevelNoItem;
    }

    // 5. Build stable per-turn ID so dismissing hides this turn, while a newer finished turn resurfaces.
    let id = format!("agmsg:{}:{finished_at}", sha256_prefix_12(conv_id));
    if dismissed.contains(id.as_str()) {
        return TranscriptScanOutcome::TopLevelNoItem;
    }

    let waiting_kind = if pending_blocker.is_some() {
        ReviewWaitingKind::HasBlocker
    } else if decision_prompt.is_some() {
        ReviewWaitingKind::NeedsDecision
    } else {
        ReviewWaitingKind::Completed
    };

    let repo_name = infer_git_repo_from_paths(&touched_paths);
    let title = extract_completion_title(
        reply_raw,
        &first_prompt,
        latest_substantive_prompt.as_deref(),
    );
    let summary = match (&waiting_kind, &decision_prompt) {
        (ReviewWaitingKind::NeedsDecision, Some(dp)) => dp.clone(),
        _ => extract_completion_summary(reply_raw, &title, pending_blocker.as_deref()),
    };

    TranscriptScanOutcome::Matched(Box::new(WaitingReviewItem {
        id,
        source: ReviewItemSource::AntigravityConversation,
        agent_label: "Antigravity".to_string(),
        title,
        summary,
        waiting_kind,
        pending_blocker,
        search_query: (!search_query.is_empty()).then_some(search_query),
        target_path: None,
        repo_name,
        branch: None,
        finished_at,
        session_id: Some(conv_id.to_string()),
    }))
}

fn is_uuid_like(s: &str) -> bool {
    if s.len() != 36 {
        return false;
    }
    for (i, b) in s.as_bytes().iter().enumerate() {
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

fn extract_user_request_text(content: &str) -> Option<String> {
    let start_tag = "<USER_REQUEST>";
    let end_tag = "</USER_REQUEST>";
    let start = content.find(start_tag)?;
    let rest = &content[start + start_tag.len()..];
    let body = match rest.find(end_tag) {
        Some(end) => &rest[..end],
        None => rest,
    };
    let trimmed = body.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn build_review_search_query(raw: &str) -> String {
    crate::session_matcher::build_verbatim_search_query(raw)
}

fn contains_completion_signal(reply: &str) -> bool {
    const SIGNALS: &[&str] = &[
        "已完成",
        "已全量上线",
        "已上线",
        "改完了",
        "编好了",
        "打包完成",
        "全部通过",
        "单测全过",
        "未完成项",
        "余额耗尽",
        "断点清单",
        "累计总账",
        "待人工",
    ];
    SIGNALS.iter().any(|s| reply.contains(s))
}

fn strip_markdown_inline(raw: &str) -> String {
    // Convert `[label](url)` -> `label`
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(open_br) = rest.find('[') {
        out.push_str(&rest[..open_br]);
        let after_open = &rest[open_br + 1..];
        if let Some(close_br) = after_open.find("](") {
            let label = &after_open[..close_br];
            let after_mid = &after_open[close_br + 2..];
            if let Some(close_paren) = after_mid.find(')') {
                out.push_str(label);
                rest = &after_mid[close_paren + 1..];
                continue;
            }
        }
        out.push('[');
        rest = after_open;
    }
    out.push_str(rest);

    let cleaned = out
        .replace("**", "")
        .replace("__", "")
        .replace('`', "")
        .trim_start_matches(['#', '-', '*', '•', '>', ' '])
        .trim()
        .to_string();
    cleaned
}

fn is_blocker_section_heading(line_clean: &str) -> bool {
    const HEADERS: &[&str] = &[
        "未完成项",
        "未完成",
        "待处理",
        "待你处理",
        "待您处理",
        "待人工",
        "阻塞项",
        "阻塞与风险",
        "卡点",
        "遗留项",
        "需要你",
        "需要您",
    ];
    line_clean.chars().count() <= 28 && HEADERS.iter().any(|h| line_clean.contains(h))
}

/// Detect when an assistant reply ends by asking the user to make a choice or confirm next steps
/// (e.g. "你现在想先从哪一步开始？我可以立刻帮你：1. ... 2. ..."), returning a concise preview
/// of the pending decision question + options.
fn extract_decision_prompt(reply: &str) -> Option<String> {
    const DECISION_KEYWORDS: &[&str] = &[
        "从哪一步开始",
        "先从哪",
        "你想先",
        "你要不要",
        "要不要我",
        "你觉得呢",
        "你觉得行不",
        "你怎么看",
        "你更倾向",
        "选哪个",
        "选 1 还是",
        "请确认",
        "确认一下",
        "确认后我",
        "拍板",
        "告诉我你的选择",
        "回复后我",
        "等你确认",
        "可以的话我就",
        "行的话我",
        "我可以立刻帮你",
        "下一步你想",
        "接下来你想",
        "你更喜欢",
        "你想用哪",
        "which option",
        "would you like me to",
        "should i proceed",
        "let me know which",
    ];

    // Collect non-code non-empty lines from the reply and inspect the tail (last 8 lines).
    let mut in_code_block = false;
    let mut clean_lines: Vec<String> = Vec::new();
    for raw_line in reply.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block || trimmed.is_empty() || trimmed == "---" {
            continue;
        }
        let clean = strip_markdown_inline(trimmed);
        if clean.chars().count() >= 4 {
            clean_lines.push(clean);
        }
    }
    if clean_lines.is_empty() {
        return None;
    }

    let tail_start = clean_lines.len().saturating_sub(8);
    let tail = &clean_lines[tail_start..];

    let mut trigger_idx: Option<usize> = None;
    for (idx, line) in tail.iter().enumerate() {
        let lower = line.to_ascii_lowercase();
        let has_kw = DECISION_KEYWORDS
            .iter()
            .any(|kw| line.contains(kw) || lower.contains(kw));
        // Ignore pure polite closing clichés like "还有哪里不顺眼的地方随时说"
        let is_polite_closer = line.contains("随时说") || line.contains("随时告诉我");
        if has_kw && !is_polite_closer {
            trigger_idx = Some(idx);
            break;
        }
    }

    // Fallback: if the very last 2 lines contain an explicit direct question (`？` / `?`) addressing the user
    if trigger_idx.is_none() {
        let last_two_start = tail.len().saturating_sub(2);
        for (offset, line) in tail[last_two_start..].iter().enumerate() {
            let is_question = (line.ends_with('？') || line.ends_with('?'))
                && (line.contains('你') || line.contains('您') || line.contains("还是"));
            let is_polite_closer = line.contains("随时说") || line.contains("随时告诉我");
            if is_question && !is_polite_closer {
                trigger_idx = Some(last_two_start + offset);
                break;
            }
        }
    }

    let start_idx = trigger_idx?;
    let snippet_parts: Vec<&str> = tail[start_idx..]
        .iter()
        .take(3)
        .map(String::as_str)
        .collect();
    Some(truncate_chars(
        &snippet_parts.join(" · "),
        MAX_REVIEW_SUMMARY_CHARS,
    ))
}

fn is_blocker_line(line_clean: &str) -> bool {
    // Ignore meta-descriptions discussing features/tests (e.g. "自动捕获...未完成项")
    const META_EXCLUSIONS: &[&str] = &["自动捕获", "自动识别", "单测", "支持识别", "例如", "比如"];
    if META_EXCLUSIONS.iter().any(|ex| line_clean.contains(ex)) {
        return false;
    }
    const KEYWORDS: &[&str] = &[
        "余额耗尽",
        "断点清单",
        "断点续跑",
        "充值后",
        "待人工",
        "人工补登",
        "等你拍板",
        "待你确认",
        "待您确认",
        "无法自动",
        "被阻塞",
        "尚未完成",
        "剩余 ",
    ];
    KEYWORDS.iter().any(|kw| line_clean.contains(kw))
}

fn extract_pending_blocker(reply: &str) -> Option<String> {
    let mut in_blocker_section = false;
    let mut in_code_block = false;

    // Pass 1: Look explicitly for a dedicated "未完成项 / 卡点 / 待人工" section and take its first content line.
    for raw_line in reply.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block || trimmed.is_empty() {
            continue;
        }
        let clean = strip_markdown_inline(trimmed);
        if clean.is_empty() {
            continue;
        }
        let looks_like_heading = trimmed.starts_with('#')
            || trimmed.starts_with("一、")
            || trimmed.starts_with("二、")
            || trimmed.starts_with("三、")
            || trimmed.starts_with("四、")
            || trimmed.starts_with("五、")
            || (trimmed.starts_with("**") && trimmed.ends_with("**"));

        if looks_like_heading && is_blocker_section_heading(&clean) {
            in_blocker_section = true;
            continue;
        }
        if in_blocker_section {
            if looks_like_heading {
                in_blocker_section = false;
                continue;
            }
            if clean.chars().count() >= 6 {
                return Some(truncate_chars(&clean, MAX_REVIEW_BLOCKER_CHARS));
            }
        }
    }

    // Pass 2: Fallback scan any non-code line containing high-signal blocker keywords.
    in_code_block = false;
    for raw_line in reply.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block || trimmed.is_empty() {
            continue;
        }
        let clean = strip_markdown_inline(trimmed);
        if clean.chars().count() >= 8 && is_blocker_line(&clean) {
            return Some(truncate_chars(&clean, MAX_REVIEW_BLOCKER_CHARS));
        }
    }

    None
}

fn is_generic_reply_opener(clean: &str) -> bool {
    let trimmed = clean.trim();
    if trimmed.ends_with('：') || trimmed.ends_with(':') {
        return true;
    }
    const OPENERS: &[&str] = &[
        "编好了",
        "全部编好了",
        "合好并",
        "改好了",
        "改完了",
        "做好并",
        "做好了",
        "修好了",
        "已完成",
        "已按 ",
        "已经按",
        "两项均",
        "三项均",
        "各项均",
        "我看完",
        "我读完",
        "说得对",
        "明白",
        "好的",
        "哈哈",
        "排查清楚",
        "真把",
        "可以省掉",
        "这两个都是",
        "按【",
        "高清修复已经完成了",
    ];
    OPENERS.iter().any(|p| trimmed.starts_with(p))
}

fn is_substantive_user_task_prompt(req: &str) -> bool {
    let t = req.trim();
    if t.chars().count() < 12 {
        return false;
    }
    const SHORT_FOLLOWUPS: &[&str] = &[
        "这啥问题",
        "这个是啥意思",
        "这俩又是啥",
        "能把这一步也省去了不",
        "回不去啊",
        "这一列，我能看出来是啥任务吗",
    ];
    !SHORT_FOLLOWUPS.iter().any(|f| t.starts_with(f))
}

fn summarize_prompt_as_task_title(raw_prompt: &str) -> String {
    let first_non_empty = raw_prompt
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('<'))
        .unwrap_or_else(|| raw_prompt.trim());

    let mut s = strip_markdown_inline(first_non_empty);

    // Strip leading `/slash-command`
    if s.starts_with('/') {
        if let Some(idx) = s.find(char::is_whitespace) {
            let rest = s[idx..].trim();
            if !rest.is_empty() {
                s = rest.to_string();
            }
        }
    }

    // Strip leading numbering (`1、`, `1. `)
    if let Some(first_ch) = s.chars().next() {
        if first_ch.is_ascii_digit() {
            let after_digits = s.trim_start_matches(|c: char| c.is_ascii_digit());
            if let Some(rest) = after_digits
                .strip_prefix('、')
                .or_else(|| after_digits.strip_prefix('.'))
                .or_else(|| after_digits.strip_prefix(')'))
            {
                let rest_t = rest.trim();
                if !rest_t.is_empty() {
                    s = rest_t.to_string();
                }
            }
        }
    }

    // Strip `在 /Users/.../<repo> 目录下` prefix since `@repo` badge already shows the project!
    if s.starts_with("在 /") {
        if let Some(idx) = s.find("目录下") {
            let rest = s[idx + "目录下".len()..].trim();
            if !rest.is_empty() {
                s = rest.to_string();
            }
        }
    }

    // Replace leading raw URL (`https://domain/path ...`) with `domain · ...`
    if s.starts_with("http://") || s.starts_with("https://") {
        if let Some(space_idx) = s.find(char::is_whitespace) {
            let url_part = &s[..space_idx];
            let rest = s[space_idx..].trim();
            let host = url_part
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .split('/')
                .next()
                .unwrap_or("");
            if !rest.is_empty() && !host.is_empty() {
                s = format!("{host} · {rest}");
            }
        }
    }

    // Strip conversational filler prefixes so the actual task subject stands right at the front
    for filler in [
        "现在，我们要准备把",
        "现在，我们要准备",
        "现在，我们要",
        "现在我们要",
        "你能帮我把",
        "你能帮我",
        "请帮我把",
        "请帮我",
        "麻烦帮我",
        "帮我把",
        "你看下这个网站，",
        "你看下，",
        "你看看，",
    ] {
        if let Some(rest) = s.strip_prefix(filler) {
            let trimmed = rest.trim();
            if trimmed.chars().count() >= 6 {
                s = trimmed.to_string();
                break;
            }
        }
    }

    // If it's a long pasted document with a clean title before `：` (e.g. `XXX：2026 深度市场调研...`), take the title!
    if s.chars().count() > 38 {
        if let Some(colon_idx) = s.find('：') {
            let prefix = s[..colon_idx].trim();
            let prefix_len = prefix.chars().count();
            if (8..=34).contains(&prefix_len) {
                return prefix.to_string();
            }
        }
    }

    // If the opening sentence is background setup, prefer a concise `《...》` title if present, or trim cleanly at 38 chars.
    if s.chars().count() > 38 {
        if let Some(open_idx) = raw_prompt.find('《') {
            if let Some(close_rel) = raw_prompt[open_idx..].find('》') {
                let end_idx = open_idx + close_rel + '》'.len_utf8();
                let book = &raw_prompt[open_idx..end_idx];
                let book_len = book.chars().count();
                if (4..=28).contains(&book_len) {
                    return format!("{book} 解读与分析");
                }
            }
        }
    }

    truncate_chars(s.trim(), 38)
}

fn looks_like_abs_path(s: &str) -> bool {
    if s.starts_with('/') {
        return true;
    }
    let bytes = s.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn collect_tool_paths(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                if matches!(
                    k.as_str(),
                    "Path" | "path" | "TargetFile" | "target_file" | "file_path" | "Cwd" | "cwd"
                ) {
                    if let Some(s) = v.as_str() {
                        if looks_like_abs_path(s) {
                            out.push(s.to_string());
                        }
                    }
                } else if k == "CommandLine" || k == "command" {
                    if let Some(cmd) = v.as_str() {
                        for token in cmd.split_whitespace() {
                            let clean = token.trim_matches(['"', '\'', ';', '&']);
                            if looks_like_abs_path(clean) && clean.len() > 4 {
                                out.push(clean.to_string());
                            }
                        }
                    }
                } else {
                    collect_tool_paths(v, out);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_tool_paths(item, out);
            }
        }
        Value::String(s) if s.starts_with('{') => {
            if let Ok(parsed) = serde_json::from_str::<Value>(s) {
                collect_tool_paths(&parsed, out);
            }
        }
        _ => {}
    }
}

fn infer_git_repo_from_paths(paths: &[String]) -> Option<String> {
    for raw in paths {
        let p = Path::new(raw);
        for ancestor in p.ancestors().take(8) {
            if ancestor.join(".git").exists() {
                if let Some(name) = ancestor.file_name().and_then(|n| n.to_str()) {
                    if !name.is_empty() && !name.starts_with('.') {
                        return Some(name.to_string());
                    }
                }
            }
        }
    }
    None
}

fn extract_completion_title(
    reply: &str,
    first_prompt: &str,
    latest_substantive_prompt: Option<&str>,
) -> String {
    // 1. Only use the reply's own first line when it is an explicit Markdown heading / bold deliverable
    //    headline (e.g. `**320 只新版 v14.0 研报已全量上线**`) AND not a conversational status opener!
    let mut in_code_block = false;
    for raw_line in reply.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block || trimmed.is_empty() {
            continue;
        }
        let is_explicit_headline = trimmed.starts_with('#')
            || trimmed.starts_with("一、")
            || trimmed.starts_with("二、")
            || trimmed.starts_with("三、")
            || (trimmed.starts_with("**") && (trimmed.ends_with("**") || trimmed.contains("** ")));
        let clean = strip_markdown_inline(trimmed);
        if is_explicit_headline
            && clean.chars().count() >= 6
            && !is_blocker_section_heading(&clean)
            && !is_generic_reply_opener(&clean)
        {
            return truncate_chars(&clean, 38);
        }
        break;
    }

    // 2. Otherwise, show what TASK this conversation is actually about (from the user's task prompt)!
    let base_prompt = if first_prompt.trim().chars().count() >= 8 {
        first_prompt
    } else {
        latest_substantive_prompt.unwrap_or(first_prompt)
    };
    let task_title = summarize_prompt_as_task_title(base_prompt);
    if !task_title.is_empty() {
        return task_title;
    }

    "Antigravity 任务已完成".to_string()
}

fn extract_completion_summary(reply: &str, title: &str, pending_blocker: Option<&str>) -> String {
    let mut in_code_block = false;
    let mut in_blocker_section = false;
    let mut parts: Vec<String> = Vec::new();
    let title_prefix: String = title.trim_end_matches('…').chars().take(16).collect();
    let blocker_prefix: Option<String> =
        pending_blocker.map(|b| b.trim_end_matches('…').chars().take(16).collect());

    for (line_idx, raw_line) in reply.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block || trimmed.is_empty() {
            continue;
        }
        let clean = strip_markdown_inline(trimmed);
        if clean.chars().count() < 4 {
            continue;
        }
        // Skip generic opener line ("编好了..." / "两项均已完成并验收确认：") so the 2-line preview shows concrete deliverables!
        if line_idx <= 1 && parts.is_empty() && is_generic_reply_opener(&clean) {
            continue;
        }
        let looks_like_heading = trimmed.starts_with('#')
            || trimmed.starts_with("一、")
            || trimmed.starts_with("二、")
            || trimmed.starts_with("三、")
            || trimmed.starts_with("四、");

        if looks_like_heading && is_blocker_section_heading(&clean) {
            in_blocker_section = true;
            continue;
        }
        if in_blocker_section {
            if looks_like_heading {
                in_blocker_section = false;
            } else {
                continue;
            }
        }
        if !title_prefix.is_empty() && clean.starts_with(&title_prefix) {
            continue;
        }
        if let Some(ref bp) = blocker_prefix {
            if !bp.is_empty() && clean.starts_with(bp) {
                continue;
            }
        }
        parts.push(clean);
        if parts.len() >= 3 {
            break;
        }
    }

    if parts.is_empty() {
        truncate_chars(&strip_markdown_inline(reply), MAX_REVIEW_SUMMARY_CHARS)
    } else {
        truncate_chars(&parts.join(" · "), MAX_REVIEW_SUMMARY_CHARS)
    }
}

fn scan_codex_sessions(
    home_dir: &Path,
    cutoff_ts: i64,
    dismissed: &HashSet<&str>,
    out: &mut Vec<WaitingReviewItem>,
) {
    let index_path = home_dir.join(".codex").join("session_index.jsonl");
    let Ok(file) = File::open(&index_path) else {
        return;
    };

    let reader = BufReader::new(file);
    let mut tail_lines: Vec<String> = Vec::new();
    for line in reader.lines().map_while(std::result::Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        tail_lines.push(trimmed.to_string());
    }

    let start_idx = tail_lines.len().saturating_sub(CODEX_SESSION_TAIL_LINES);
    for line in &tail_lines[start_idx..] {
        let Ok(entry) = serde_json::from_str::<CodexSessionIndexEntry>(line) else {
            continue;
        };
        let session_id = entry.id.trim();
        let thread_name = entry.thread_name.trim();
        if session_id.is_empty() || thread_name.chars().count() < 2 || is_pure_url(thread_name) {
            continue;
        }

        let Ok(dt) = DateTime::parse_from_rfc3339(entry.updated_at.trim()) else {
            continue;
        };
        let updated_at_ts = dt.timestamp();
        if updated_at_ts < cutoff_ts {
            continue;
        }

        let id = format!("codex:{}:{updated_at_ts}", sha256_prefix_12(session_id));
        if dismissed.contains(id.as_str()) {
            continue;
        }

        let title = truncate_chars(thread_name, MAX_REVIEW_TITLE_CHARS);
        let summary = if thread_name.chars().count() > MAX_REVIEW_TITLE_CHARS {
            truncate_chars(thread_name, MAX_REVIEW_SUMMARY_CHARS)
        } else {
            "Codex 会话已更新，待确认执行结果或合并改动。".to_string()
        };

        out.push(WaitingReviewItem {
            id,
            source: ReviewItemSource::CodexSession,
            agent_label: "Codex".to_string(),
            title,
            summary,
            waiting_kind: ReviewWaitingKind::Completed,
            pending_blocker: None,
            search_query: None,
            target_path: None,
            repo_name: None,
            branch: None,
            finished_at: updated_at_ts,
            session_id: Some(session_id.to_string()),
        });
    }
}

fn infer_repo_from_cwd(cwd: Option<&str>) -> Option<String> {
    let raw = cwd?.trim();
    if raw.is_empty() || raw == "/" {
        return None;
    }
    let path = Path::new(raw);
    let name = path.file_name()?.to_str()?.trim();
    if name.is_empty()
        || name.eq_ignore_ascii_case("default-workspace")
        || name.eq_ignore_ascii_case("desktop")
        || name.eq_ignore_ascii_case("documents")
        || name.eq_ignore_ascii_case("tmp")
    {
        return None;
    }
    Some(name.to_string())
}

/// Strictly read-only scanner for finished DSH (DeepSeek Harness) sessions under
/// `~/.dsh/storages/session_projcache/sessions/*.json`.
fn scan_dsh_sessions(
    home_dir: &Path,
    cutoff_ts: i64,
    dismissed: &HashSet<&str>,
    out: &mut Vec<WaitingReviewItem>,
) {
    let sessions_dir = home_dir
        .join(".dsh")
        .join("storages")
        .join("session_projcache")
        .join("sessions");
    let Ok(entries) = fs::read_dir(&sessions_dir) else {
        return;
    };

    let mut files: Vec<(i64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("json") {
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
    files.truncate(30);

    for (mtime, path) in files {
        let Ok(raw) = fs::read(&path) else {
            continue;
        };
        if raw.len() > 2 * 1024 * 1024 {
            continue;
        }
        let Ok(val) = serde_json::from_slice::<Value>(&raw) else {
            continue;
        };
        let Some(record) = val.get("record") else {
            continue;
        };
        let Some(rows) = record.get("rows") else {
            continue;
        };

        if rows
            .pointer("/sessionListMetadata/val/blank")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            continue;
        }
        // Skip sessions currently mid-turn.
        if rows
            .pointer("/turnBoundary/val/openTurnStartSeq")
            .is_some_and(|v| !v.is_null())
        {
            continue;
        }

        let updated_ms = rows
            .pointer("/timeContext/val/lastMessageTime")
            .and_then(Value::as_i64)
            .or_else(|| {
                rows.pointer("/sessionListMetadata/val/lastPromptAt")
                    .and_then(Value::as_i64)
            })
            .unwrap_or(0);
        let finished_at = if updated_ms > 1_000_000_000_000 {
            updated_ms / 1000
        } else if updated_ms > 0 {
            updated_ms
        } else {
            mtime
        };
        if finished_at < cutoff_ts {
            continue;
        }

        let Some(session_id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let id = format!("dsh:{}:{finished_at}", sha256_prefix_12(session_id));
        if dismissed.contains(id.as_str()) {
            continue;
        }

        let turns = rows
            .pointer("/turnOutline/val/turns")
            .and_then(Value::as_array);
        let last_turn = turns.and_then(|arr| {
            arr.iter()
                .rev()
                .find(|t| {
                    t.get("response")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .is_some_and(|r| !r.is_empty())
                })
                .or_else(|| arr.last())
        });

        let response = last_turn
            .and_then(|t| t.get("response"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if response.chars().count() < 12 {
            continue;
        }

        let last_prompt = last_turn
            .and_then(|t| t.get("prompt"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let raw_title = rows
            .pointer("/title/val")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| {
                !s.is_empty()
                    && s.chars().count() >= 2
                    && !s.eq_ignore_ascii_case("test")
                    && !s.eq_ignore_ascii_case("new session")
                    && !is_pure_url(s)
            });

        let title = if let Some(t) = raw_title {
            truncate_chars(t, MAX_REVIEW_TITLE_CHARS)
        } else {
            extract_completion_title(response, last_prompt.unwrap_or(""), last_prompt)
        };
        if title.is_empty() {
            continue;
        }

        let decision = extract_decision_prompt(response);
        let pending_blocker = if decision.is_some() {
            None
        } else {
            extract_pending_blocker(response)
        };
        let waiting_kind = if decision.is_some() {
            ReviewWaitingKind::NeedsDecision
        } else if pending_blocker.is_some() {
            ReviewWaitingKind::HasBlocker
        } else {
            ReviewWaitingKind::Completed
        };

        let summary = if let Some(ref d) = decision {
            d.clone()
        } else {
            extract_completion_summary(response, &title, pending_blocker.as_deref())
        };

        let cwd = rows
            .pointer("/workingDirectory/val")
            .and_then(Value::as_str)
            .or_else(|| record.pointer("/identity/cwd").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let repo_name = infer_repo_from_cwd(cwd);

        out.push(WaitingReviewItem {
            id,
            source: ReviewItemSource::DshSession,
            agent_label: "DSH".to_string(),
            title: title.clone(),
            summary,
            waiting_kind,
            pending_blocker,
            search_query: Some(build_review_search_query(&title)),
            target_path: cwd.map(String::from),
            repo_name,
            branch: None,
            finished_at,
            session_id: Some(session_id.to_string()),
        });
    }
}

/// Strictly read-only scanner for finished OpenCode sessions in `~/.local/share/opencode/opencode.db`
/// or `%LOCALAPPDATA%\opencode\opencode.db`.
fn scan_opencode_sessions(
    home_dir: &Path,
    cutoff_ts: i64,
    dismissed: &HashSet<&str>,
    out: &mut Vec<WaitingReviewItem>,
) {
    let Some(db_path) = crate::find_opencode_db_path(home_dir) else {
        return;
    };

    let cutoff_ms = cutoff_ts.saturating_mul(1000);
    let sql = format!(
        "SELECT s.id, s.directory, s.title, s.time_updated, s.time_idle, s.time_busy, \
         (SELECT m.data FROM session_message m WHERE m.session_id = s.id AND m.type = 'assistant' ORDER BY m.seq DESC LIMIT 1) AS last_assistant, \
         (SELECT m.data FROM session_message m WHERE m.session_id = s.id AND m.type = 'user' ORDER BY m.seq DESC LIMIT 1) AS last_user \
         FROM session_v2 s \
         WHERE s.parent_id IS NULL AND s.time_archived IS NULL AND s.time_updated >= {cutoff_ms} \
         ORDER BY s.time_updated DESC LIMIT 25;"
    );

    let mut cmd = Command::new(crate::sqlite3_binary_name());
    crate::apply_no_window(&mut cmd);
    let output = cmd
        .arg("-readonly")
        .arg("-json")
        .arg("-cmd")
        .arg(".timeout 800")
        .arg(&db_path)
        .arg(&sql)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();

    let Ok(output) = output else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return;
    }
    let Ok(rows) = serde_json::from_str::<Vec<Value>>(trimmed) else {
        return;
    };

    for row in rows {
        let Some(session_id) = row
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let time_busy = row.get("time_busy").and_then(Value::as_i64);
        let time_idle = row.get("time_idle").and_then(Value::as_i64);
        if let (Some(busy), Some(idle)) = (time_busy, time_idle) {
            if busy > idle {
                continue;
            }
        } else if time_busy.is_some() && time_idle.is_none() {
            continue;
        }

        let updated_raw = row.get("time_updated").and_then(Value::as_i64).unwrap_or(0);
        let finished_at = if updated_raw > 1_000_000_000_000 {
            updated_raw / 1000
        } else {
            updated_raw
        };
        if finished_at < cutoff_ts {
            continue;
        }

        let id = format!("opencode:{}:{finished_at}", sha256_prefix_12(session_id));
        if dismissed.contains(id.as_str()) {
            continue;
        }

        let assistant_text = row
            .get("last_assistant")
            .and_then(Value::as_str)
            .and_then(extract_opencode_assistant_text)
            .unwrap_or_default();
        if assistant_text.chars().count() < 10 {
            continue;
        }

        let last_user_text = row
            .get("last_user")
            .and_then(Value::as_str)
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|v| {
                v.get("text")
                    .or_else(|| v.pointer("/metadata/displayText"))
                    .and_then(Value::as_str)
                    .map(|t| t.trim().to_string())
            })
            .filter(|s| !s.is_empty());

        let raw_title = row
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| {
                !s.is_empty()
                    && !s.starts_with("New session -")
                    && !s.ends_with(" conversation")
                    && !is_pure_url(s)
            });

        let title = if let Some(t) = raw_title {
            truncate_chars(t, MAX_REVIEW_TITLE_CHARS)
        } else {
            extract_completion_title(
                &assistant_text,
                last_user_text.as_deref().unwrap_or(""),
                last_user_text.as_deref(),
            )
        };
        if title.is_empty() {
            continue;
        }

        let decision = extract_decision_prompt(&assistant_text);
        let pending_blocker = if decision.is_some() {
            None
        } else {
            extract_pending_blocker(&assistant_text)
        };
        let waiting_kind = if decision.is_some() {
            ReviewWaitingKind::NeedsDecision
        } else if pending_blocker.is_some() {
            ReviewWaitingKind::HasBlocker
        } else {
            ReviewWaitingKind::Completed
        };

        let summary = if let Some(ref d) = decision {
            d.clone()
        } else {
            extract_completion_summary(&assistant_text, &title, pending_blocker.as_deref())
        };

        let dir = row
            .get("directory")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "/");
        let repo_name = infer_repo_from_cwd(dir);

        out.push(WaitingReviewItem {
            id,
            source: ReviewItemSource::OpenCodeSession,
            agent_label: "OpenCode".to_string(),
            title: title.clone(),
            summary,
            waiting_kind,
            pending_blocker,
            search_query: Some(build_review_search_query(&title)),
            target_path: dir.map(String::from),
            repo_name,
            branch: None,
            finished_at,
            session_id: Some(session_id.to_string()),
        });
    }
}

fn extract_opencode_assistant_text(raw_json: &str) -> Option<String> {
    let val: Value = serde_json::from_str(raw_json).ok()?;
    let mut parts = Vec::new();
    if let Some(arr) = val.get("content").and_then(Value::as_array) {
        for item in arr {
            if item.get("type").and_then(Value::as_str) == Some("text") {
                if let Some(t) = item.get("text").and_then(Value::as_str) {
                    let clean = t.trim();
                    if !clean.is_empty() {
                        parts.push(clean);
                    }
                }
            }
        }
    }
    if !parts.is_empty() {
        return Some(parts.join("\n"));
    }
    val.get("text")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Extract the first Markdown `# ` H1 heading from the first 10 lines of `md_path`.
fn extract_markdown_h1_title(md_path: &Path) -> Option<String> {
    let file = File::open(md_path).ok()?;
    let reader = BufReader::new(file);
    for line in reader.lines().take(10).map_while(std::result::Result::ok) {
        let cleaned = line.trim_start_matches('\u{feff}').trim();
        if let Some(rest) = cleaned.strip_prefix("# ") {
            let heading = rest.trim().trim_end_matches('#').replace('`', "");
            let heading = heading.trim();
            if !heading.is_empty() {
                return Some(truncate_chars(heading, MAX_REVIEW_TITLE_CHARS));
            }
        }
    }
    None
}

/// Beautify a Markdown filename into a readable title, e.g. `transit_check_preview.md` -> `Transit Check Preview`.
pub fn beautify_md_filename(file_name: &str) -> String {
    let stem = file_name.strip_suffix(".md").unwrap_or(file_name);
    let spaced = stem.replace(['_', '-'], " ");
    let words: Vec<String> = spaced
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) if first.is_ascii_lowercase() => {
                    let mut s = String::with_capacity(word.len());
                    s.push(first.to_ascii_uppercase());
                    s.push_str(chars.as_str());
                    s
                }
                _ => word.to_string(),
            }
        })
        .collect();
    truncate_chars(&words.join(" "), MAX_REVIEW_TITLE_CHARS)
}

/// Returns `true` when `raw` is solely a URL (including truncated URLs ending in `…`).
fn is_pure_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return false;
    }
    if trimmed.contains(char::is_whitespace) {
        return false;
    }
    let without_ellipsis = trimmed.trim_end_matches('…').trim_end_matches("...");
    without_ellipsis.chars().all(|c| c.is_ascii_graphic())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn write_artifact(
        brain_dir: &Path,
        conv_dir: &str,
        md_name: &str,
        md_content: &str,
        meta_json: &str,
    ) -> std::path::PathBuf {
        let dir = brain_dir.join(conv_dir);
        fs::create_dir_all(&dir).expect("create conv dir");
        let md_path = dir.join(md_name);
        fs::write(&md_path, md_content).expect("write md");
        let meta_path = dir.join(format!("{md_name}.metadata.json"));
        fs::write(&meta_path, meta_json).expect("write meta");
        md_path
    }

    #[test]
    fn scans_antigravity_artifacts_extracts_title_and_skips_ignored_dirs() {
        let tmp = TempDir::new().expect("tempdir");
        let brain = tmp.path().join(".gemini").join("antigravity").join("brain");
        let now_ts = DateTime::parse_from_rfc3339("2026-12-26T06:00:00Z")
            .unwrap()
            .timestamp();

        // 1. Valid userFacing artifact with H1 title
        let md1 = write_artifact(
            &brain,
            "conv-1",
            "transit_check_preview.md",
            "# 重构后效果预览\n\n详细内容",
            r#"{"summary":"这是一段清晰的交付摘要，涵盖默认态与验真回填态。","updatedAt":"2026-12-26T04:12:03Z","userFacing":true}"#,
        );

        // 2. Valid userFacing artifact without H1 -> beautified filename
        let _md2 = write_artifact(
            &brain,
            "conv-2",
            "transit_check_preview.md",
            "## 二级标题\n\n正文内容没有一级标题",
            r#"{"summary":"无一级标题时应美化文件名。","updatedAt":"2026-12-26T03:00:00Z","userFacing":true}"#,
        );

        // 3. userFacing == false -> skipped
        let _md3 = write_artifact(
            &brain,
            "conv-3",
            "internal_notes.md",
            "# 内部草稿",
            r#"{"summary":"不面向用户","updatedAt":"2026-12-26T05:00:00Z","userFacing":false}"#,
        );

        // 4. Skipped directories (tempmediaStorage, .system_generated, scratch)
        for skipped in ["tempmediaStorage", ".system_generated", "scratch"] {
            let _ = write_artifact(
                &brain,
                skipped,
                "should_skip.md",
                "# Should Skip",
                r#"{"summary":"skipped","updatedAt":"2026-12-26T05:30:00Z","userFacing":true}"#,
            );
        }

        // 5. Missing sibling .md -> skipped
        let orphan_dir = brain.join("conv-orphan");
        fs::create_dir_all(&orphan_dir).unwrap();
        fs::write(
            orphan_dir.join("ghost.md.metadata.json"),
            r#"{"summary":"no md","updatedAt":"2026-12-26T05:00:00Z","userFacing":true}"#,
        )
        .unwrap();

        // 6. Depth 3 nested file -> skipped (strictly depth 2)
        let nested_dir = brain.join("conv-1").join("scratch");
        fs::create_dir_all(&nested_dir).unwrap();
        fs::write(nested_dir.join("deep.md"), "# Deep").unwrap();
        fs::write(
            nested_dir.join("deep.md.metadata.json"),
            r#"{"summary":"deep","updatedAt":"2026-12-26T05:50:00Z","userFacing":true}"#,
        )
        .unwrap();

        let results = scan_waiting_reviews(tmp.path(), now_ts, 48, &[]);
        assert_eq!(results.len(), 2);

        assert_eq!(results[0].source, ReviewItemSource::AntigravityArtifact);
        assert_eq!(results[0].agent_label, "Antigravity");
        assert_eq!(results[0].title, "重构后效果预览");
        assert_eq!(
            results[0].target_path.as_deref(),
            Some(md1.to_string_lossy().as_ref())
        );
        assert_eq!(results[0].session_id.as_deref(), Some("conv-1"));
        assert!(results[0].id.starts_with("ag:"));

        assert_eq!(results[1].title, "Transit Check Preview");
    }

    #[test]
    fn filters_expired_artifacts_beyond_48h() {
        let tmp = TempDir::new().expect("tempdir");
        let brain = tmp.path().join(".gemini").join("antigravity").join("brain");
        let now_ts = DateTime::parse_from_rfc3339("2026-12-26T06:00:00Z")
            .unwrap()
            .timestamp();

        // 47h old -> included
        write_artifact(
            &brain,
            "conv-recent",
            "recent.md",
            "# 47小时前交付物",
            r#"{"summary":"in window","updatedAt":"2026-12-24T07:00:00Z","userFacing":true}"#,
        );

        // 49h old -> excluded
        write_artifact(
            &brain,
            "conv-old",
            "old.md",
            "# 49小时前交付物",
            r#"{"summary":"expired","updatedAt":"2026-12-24T05:00:00Z","userFacing":true}"#,
        );

        let results = scan_waiting_reviews(tmp.path(), now_ts, 48, &[]);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "47小时前交付物");
    }

    #[test]
    fn dismiss_hides_item_and_updated_at_bump_resurfaces_it() {
        let tmp = TempDir::new().expect("tempdir");
        let brain = tmp.path().join(".gemini").join("antigravity").join("brain");
        let now_ts = DateTime::parse_from_rfc3339("2026-12-26T06:00:00Z")
            .unwrap()
            .timestamp();

        write_artifact(
            &brain,
            "conv-resurface",
            "prd_v1.md",
            "# 迭代 PRD",
            r#"{"summary":"v1 摘要","updatedAt":"2026-12-26T02:00:00Z","userFacing":true}"#,
        );

        let initial = scan_waiting_reviews(tmp.path(), now_ts, 48, &[]);
        assert_eq!(initial.len(), 1);
        let dismissed_id = initial[0].id.clone();

        // Dismissed version stays hidden
        let after_dismiss =
            scan_waiting_reviews(tmp.path(), now_ts, 48, std::slice::from_ref(&dismissed_id));
        assert!(after_dismiss.is_empty());

        // Agent updates the same file with a newer updatedAt -> automatically resurfaces!
        fs::write(
            brain.join("conv-resurface").join("prd_v1.md.metadata.json"),
            r#"{"summary":"v2 更新后的摘要","updatedAt":"2026-12-26T05:30:00Z","userFacing":true}"#,
        )
        .unwrap();

        let resurfaced = scan_waiting_reviews(tmp.path(), now_ts, 48, &[dismissed_id]);
        assert_eq!(resurfaced.len(), 1);
        assert_eq!(resurfaced[0].summary, "v2 更新后的摘要");
    }

    #[test]
    fn scans_codex_session_index_skips_pure_urls_and_old_entries() {
        let tmp = TempDir::new().expect("tempdir");
        let codex_dir = tmp.path().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();
        let now_ts = DateTime::parse_from_rfc3339("2026-12-26T06:00:00Z")
            .unwrap()
            .timestamp();

        let lines = [
            r#"{"id":"s-old","thread_name":"太老的会话","updated_at":"2026-12-20T06:00:00Z"}"#,
            r#"{"id":"s-url","thread_name":"https://us.posthog.com/project/742194/dashboard/2420568?que…","updated_at":"2026-12-26T04:00:00Z"}"#,
            r#"{"id":"s-valid","thread_name":"优化 Stripe 回调重试与幂等保护","updated_at":"2026-12-26T05:15:00Z"}"#,
        ]
        .join("\n");
        fs::write(codex_dir.join("session_index.jsonl"), lines).unwrap();

        let results = scan_waiting_reviews(tmp.path(), now_ts, 48, &[]);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].source, ReviewItemSource::CodexSession);
        assert_eq!(results[0].agent_label, "Codex");
        assert_eq!(results[0].title, "优化 Stripe 回调重试与幂等保护");
        assert_eq!(results[0].session_id.as_deref(), Some("s-valid"));
    }

    #[test]
    fn merge_dedupes_sorts_truncates_and_caps_dismissed_ids() {
        let mut scanned = Vec::new();
        for i in 0..6 {
            scanned.push(WaitingReviewItem {
                id: format!("ag:hash{i}:{}", 1000 + i),
                source: ReviewItemSource::AntigravityArtifact,
                agent_label: "Antigravity".to_string(),
                title: format!("Item {i}"),
                summary: "summary".to_string(),
                waiting_kind: ReviewWaitingKind::Completed,
                pending_blocker: None,
                search_query: None,
                target_path: Some(format!("/tmp/doc-{i}.md")),
                repo_name: None,
                branch: None,
                finished_at: 1000 + i,
                session_id: None,
            });
        }

        let hooks: Vec<WaitingReviewItem> = (0..5)
            .map(|i| WaitingReviewItem {
                id: format!("hook:claude:h{i}:{}", 2000 + i),
                source: ReviewItemSource::ClaudeCodeHook,
                agent_label: "Claude Code".to_string(),
                title: format!("Hook {i}"),
                summary: "hook summary".to_string(),
                waiting_kind: ReviewWaitingKind::Completed,
                pending_blocker: None,
                search_query: None,
                target_path: Some(format!("/tmp/repo-{i}")),
                repo_name: Some(format!("repo-{i}")),
                branch: Some("main".to_string()),
                finished_at: 2000 + i,
                session_id: Some(format!("sess-{i}")),
            })
            .collect();

        let dismissed = vec!["hook:claude:h4:2004".to_string()];
        let merged = merge_waiting_reviews(scanned, &hooks, &dismissed, 8);
        assert_eq!(merged.len(), 8);
        assert_eq!(merged[0].id, "hook:claude:h3:2003");
        assert!(!merged.iter().any(|it| it.id == "hook:claude:h4:2004"));

        // Verify dismissed IDs cap at 200
        let mut ids = Vec::new();
        for i in 0..250 {
            push_dismissed_review_id(&mut ids, format!("id-{i}"));
        }
        assert_eq!(ids.len(), MAX_DISMISSED_REVIEW_IDS);
        assert_eq!(ids.first().map(String::as_str), Some("id-50"));
        assert_eq!(ids.last().map(String::as_str), Some("id-249"));
    }

    #[test]
    fn truncates_long_cjk_title_and_summary_safely() {
        let long_summary = "这是一段非常长的交付物摘要内容，用来验证多字节中文字符在达到上限时会被安全截断且不会在字符中间切开造成非法 UTF-8 崩溃，同时保证展示给主理人的两行预览清爽克制。".repeat(3);
        let t = truncate_chars(&long_summary, MAX_REVIEW_SUMMARY_CHARS);
        assert_eq!(t.chars().count(), MAX_REVIEW_SUMMARY_CHARS);
        assert!(t.ends_with('…'));
        assert_eq!(
            beautify_md_filename("transit_check_preview.md"),
            "Transit Check Preview"
        );
    }

    #[test]
    fn scans_antigravity_finished_chat_reply_and_extracts_pending_blocker() {
        let tmp = TempDir::new().expect("tempdir");
        let logs_dir = tmp.path().join(
            ".gemini/antigravity/brain/12345678-1234-1234-1234-123456789abc/.system_generated/logs",
        );
        fs::create_dir_all(&logs_dir).unwrap();

        let now_ts = DateTime::parse_from_rfc3339("2026-12-27T15:00:00Z")
            .unwrap()
            .timestamp();

        let transcript = [
            r#"{"source":"USER_EXPLICIT","type":"USER_INPUT","created_at":"2026-12-27T14:00:00Z","content":"<USER_REQUEST>\n帮我续跑第三批行业数据 v14.0 研报\n</USER_REQUEST>"}"#,
            r#"{"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-12-27T14:10:00Z","tool_calls":[{"name":"run_command"}]}"#,
            r#"{"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-12-27T14:35:00Z","content":"二、三批累计总账（320 只新版 `v14.0` 研报已全量上线）\n\n- 总产量：320 只（45 + 200 + 75），全部实时在线可直接阅读；\n- 六章完整度：320 / 320（100%）；\n\n三、未完成项\n\n- 剩余 110 只（主要是 50 只港股 + 60 只观察池 A 股）因 DeepSeek 余额耗尽暂停，断点清单保留在生产机 `/tmp/report_batch_night2_20261227.json`。您给 DeepSeek 充值后随时说一声，我可直接从断点续跑这 110 只！"}"#,
        ]
        .join("\n");
        fs::write(logs_dir.join("transcript.jsonl"), transcript).unwrap();

        // Also create a mid-run conversation (last entry is tool_calls) -> must NOT surface
        let running_dir = tmp.path().join(
            ".gemini/antigravity/brain/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/.system_generated/logs",
        );
        fs::create_dir_all(&running_dir).unwrap();
        let running_transcript = [
            r#"{"source":"USER_EXPLICIT","type":"USER_INPUT","created_at":"2026-12-27T14:50:00Z","content":"<USER_REQUEST>\n跑一下全量单测\n</USER_REQUEST>"}"#,
            r#"{"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-12-27T14:51:00Z","tool_calls":[{"name":"run_command"}]}"#,
        ]
        .join("\n");
        fs::write(running_dir.join("transcript.jsonl"), running_transcript).unwrap();

        let results = scan_waiting_reviews(tmp.path(), now_ts, 48, &[]);
        assert_eq!(results.len(), 1);
        let item = &results[0];
        assert_eq!(item.source, ReviewItemSource::AntigravityConversation);
        assert!(item.title.contains("320 只新版 v14.0 研报已全量上线"));
        assert!(item.summary.contains("总产量：320 只"));
        let blocker = item
            .pending_blocker
            .as_deref()
            .expect("should detect DeepSeek balance blocker");
        assert!(blocker.contains("剩余 110 只"));
        assert!(blocker.contains("DeepSeek 余额耗尽暂停"));
        assert_eq!(
            item.search_query.as_deref(),
            Some("帮我续跑第三批行业数据 v14.0 研报")
        );
        assert_eq!(
            item.session_id.as_deref(),
            Some("12345678-1234-1234-1234-123456789abc")
        );
    }

    #[test]
    fn skips_generic_reply_openers_and_uses_real_task_title_plus_clean_summary() {
        let prompt =
            "/grill-me 现在，我们要准备把中转站的优先级，放到导航栏了。那你就要给我设计一个产品方案了。";
        let reply = "两项均已完成并验收确认：\n\n1. PostHog Project 742194 的 test_account_filters 已更新并通过 MCP 回读验证\n2. 已在 Internal and test users 中补充本地开发域名";
        let title = extract_completion_title(reply, prompt, None);
        assert!(
            title.starts_with("中转站的优先级"),
            "unexpected title: {title}"
        );
        assert!(!title.contains("两项均已"));

        let summary = extract_completion_summary(reply, &title, None);
        assert!(summary.contains("PostHog Project 742194"));
        assert!(!summary.starts_with("两项均已"));

        // Meta description about "未完成项" must not trigger false-positive blocker badge
        let meta_reply =
            "全部编好了（73 项单测全过）：\n- 自动捕获主会话总结并识别未完成项（如余额耗尽）";
        assert!(extract_pending_blocker(meta_reply).is_none());

        // Multi-byte UTF-8 `《...》` extraction on >38 char prompt must slice safely on char boundaries
        let long_book_prompt =
            "帮我深度拆解一下昨天刚发布的那份超过两万字的行业深度调研长文报告《中文 X 的一周高频反差观察》，看看有哪些能复用";
        let book_title = summarize_prompt_as_task_title(long_book_prompt);
        assert_eq!(book_title, "《中文 X 的一周高频反差观察》 解读与分析");
    }

    #[test]
    fn detects_decision_waiting_conversation_past_subagents_and_48h() {
        let tmp = TempDir::new().expect("tempdir");
        let now_ts = DateTime::parse_from_rfc3339("2026-12-28T03:00:00Z")
            .unwrap()
            .timestamp();

        // Create 35 newer subagent worker transcripts that must NOT starve real conversations!
        for i in 0..35 {
            let sub_dir = tmp.path().join(format!(
                ".gemini/antigravity/brain/00000000-0000-0000-0000-{i:012}/.system_generated/logs"
            ));
            fs::create_dir_all(&sub_dir).unwrap();
            fs::write(
                sub_dir.join("transcript.jsonl"),
                r#"{"source":"SYSTEM","type":"SYSTEM_MESSAGE","content":"<SYSTEM_MESSAGE> sender=parent-conv"}"#,
            )
            .unwrap();
        }

        // Create a real top-level conversation from ~60 hours ago (within 7d, > 48h) with zero write tools,
        // ending with a decision prompt ("你现在想先从哪一步开始？")
        let target_dir = tmp.path().join(
            ".gemini/antigravity/brain/2070169e-5409-4017-a538-f6ab30db4b17/.system_generated/logs",
        );
        fs::create_dir_all(&target_dir).unwrap();
        let transcript = [
            r#"{"source":"USER_EXPLICIT","type":"USER_INPUT","created_at":"2026-12-25T14:00:00Z","content":"<USER_REQUEST>\nhttps://github.com/example/sample-repo 读一下这个项目先\n</USER_REQUEST>"}"#,
            r#"{"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-12-25T15:00:00Z","content":"已看完仓库结构与核心亮点。\n\n你现在想先从哪一步开始？我可以立刻帮你：\n1. 直接起草新版 README.md（中英双语或中文主版）；\n2. 或者直接把 V2EX / LINUX DO / X / Show HN 这几个社区的宣发成稿写出来供你挑改。"}"#,
        ]
        .join("\n");
        fs::write(target_dir.join("transcript.jsonl"), transcript).unwrap();

        let items = scan_waiting_reviews(tmp.path(), now_ts, DEFAULT_REVIEW_MAX_AGE_HOURS, &[]);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].waiting_kind, ReviewWaitingKind::NeedsDecision);
        assert!(items[0].summary.contains("你现在想先从哪一步开始"));
        assert!(items[0].summary.contains("直接起草新版 README.md"));
    }

    #[test]
    #[ignore = "read-only local smoke check against real $HOME agent artifacts"]
    fn readonly_smoke_scan_real_home() {
        let home = dirs::home_dir().expect("home dir");
        let now_ts = chrono::Utc::now().timestamp();
        let items = scan_waiting_reviews(&home, now_ts, DEFAULT_REVIEW_MAX_AGE_HOURS, &[]);
        println!("=== REAL HOME WAITING REVIEWS ({}) ===", items.len());
        for (i, item) in items.iter().enumerate() {
            println!(
                "[{}] id={} | agent={} | source={:?} | title={} | finished_at={} | target={:?}\n    summary={}",
                i + 1,
                item.id,
                item.agent_label,
                item.source,
                item.title,
                item.finished_at,
                item.target_path,
                item.summary
            );
        }
        assert!(
            !items.is_empty(),
            "expected at least one real waiting review item in last 48h"
        );
    }
}
