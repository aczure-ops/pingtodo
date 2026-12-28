//! F4: 100% read-only daily ops report parser supporting both `<notes_dir>/<YYYY-MM-DD>.md`
//! (preferring today's dated report, falling back to the latest dated report or `ops-daily.md`)
//! and `<notes_dir>/ops-daily.md`.
//!
//! Extracts:
//! 1. Standard GFM Alert blockquote blocks (`[!CRITICAL]` / `[!WARNING]`).
//! 2. Real-world Chinese daily ops report status bullet lines matching `大盘健康度灯号`, `🟡`, or `🔴`.
//!
//! Includes a helper to promote an alert into today's `## P0` todo list without ever modifying any ops report file.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{Local, NaiveDate};
use regex::Regex;

use crate::markdown_patch::{sha256_hex, AddTodoRequest, SelfWriteHashGuard, TodoStore};
use crate::{
    OpsAlertItem, OpsAlertSeverity, RepoBinding, Result, TodoDocument, TodoItem, TodoPriority,
};

/// Hard read cap for ops daily markdown files (64 KB).
pub const MAX_OPS_DAILY_READ_BYTES: usize = 64 * 1024;

/// Maximum Unicode character length for extracted alert titles.
const MAX_ALERT_TITLE_CHARS: usize = 120;

/// Resolve `<notes_dir>/ops-daily.md`.
pub fn ops_daily_file_path(notes_dir: &Path) -> PathBuf {
    notes_dir.join("ops-daily.md")
}

/// Resolve the active daily ops report file in `notes_dir` without modifying anything.
///
/// Resolution order:
/// 1. `<notes_dir>/<preferred_date>.md` (e.g. `2026-12-26.md`) if present.
/// 2. Latest `<notes_dir>/<YYYY-MM-DD>.md` sorted by date descending.
/// 3. `<notes_dir>/ops-daily.md`.
pub fn resolve_ops_daily_path(
    notes_dir: &Path,
    preferred_date: Option<NaiveDate>,
) -> Option<PathBuf> {
    if let Some(date) = preferred_date {
        let dated = notes_dir.join(format!("{}.md", date.format("%Y-%m-%d")));
        if dated.is_file() {
            return Some(dated);
        }
    }

    if let Ok(entries) = fs::read_dir(notes_dir) {
        let mut dated_files: Vec<(NaiveDate, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if let Some(date) = parse_dated_ops_filename(&name) {
                dated_files.push((date, path));
            }
        }
        dated_files.sort_by_key(|b| std::cmp::Reverse(b.0));
        if let Some((_, latest)) = dated_files.into_iter().next() {
            return Some(latest);
        }
    }

    let fallback = ops_daily_file_path(notes_dir);
    if fallback.is_file() {
        return Some(fallback);
    }

    None
}

fn parse_dated_ops_filename(file_name: &str) -> Option<NaiveDate> {
    let stem = file_name.strip_suffix(".md")?;
    let bytes = stem.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes[0..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    NaiveDate::parse_from_str(stem, "%Y-%m-%d").ok()
}

/// Strictly read-only parser for daily ops reports (`<YYYY-MM-DD>.md` or `ops-daily.md`).
///
/// - Prefers today's `<YYYY-MM-DD>.md`, falls back to the latest dated `<YYYY-MM-DD>.md`,
///   and then `ops-daily.md`.
/// - Reads at most the first 64 KB.
/// - Extracts `[!CRITICAL]` / `[!WARNING]` GFM Alert blockquote blocks and real Chinese ops
///   report health status bullet items (`大盘健康度灯号`, `🟡`, `🔴`).
/// - Silently returns an empty list if missing, unreadable, or malformed.
pub fn read_ops_daily(notes_dir: &Path, acknowledged_ids: &[String]) -> Vec<OpsAlertItem> {
    read_ops_daily_for_date(notes_dir, Some(Local::now().date_naive()), acknowledged_ids)
}

/// Strictly read-only parser targeting a specific preferred date (with latest-date and `ops-daily.md` fallback).
pub fn read_ops_daily_for_date(
    notes_dir: &Path,
    preferred_date: Option<NaiveDate>,
    acknowledged_ids: &[String],
) -> Vec<OpsAlertItem> {
    let Some(path) = resolve_ops_daily_path(notes_dir, preferred_date) else {
        return Vec::new();
    };
    let file = match File::open(&path) {
        Ok(f) => f,
        Err(_) => return Vec::new(),
    };

    let mut buf = Vec::new();
    if file
        .take(MAX_OPS_DAILY_READ_BYTES as u64)
        .read_to_end(&mut buf)
        .is_err()
    {
        return Vec::new();
    }

    let text = String::from_utf8_lossy(&buf);
    parse_ops_daily_str(&text, acknowledged_ids)
}

/// Pure string parser for `ops-daily.md` / `YYYY-MM-DD.md` content (100% read-only, infallible).
pub fn parse_ops_daily_str(content: &str, acknowledged_ids: &[String]) -> Vec<OpsAlertItem> {
    let header_re = match Regex::new(r"(?i)^\s*\[!(CRITICAL|WARNING)\]\s*(.*)$") {
        Ok(re) => re,
        Err(_) => return Vec::new(),
    };
    let repo_at_re = Regex::new(r"(?:^|\s)@([A-Za-z0-9._\-]+)(?:/[A-Za-z0-9._\-/]+)?").ok();
    let repo_kv_re = Regex::new(r"(?i)(?:^|\s)repo:\s*([A-Za-z0-9._\-]+)").ok();

    let lines: Vec<&str> = content.lines().collect();
    let mut alerts = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut fence_marker: Option<(char, usize)> = None;
    let mut i = 0usize;

    while i < lines.len() {
        let trimmed = lines[i].trim_start();

        // Skip fenced code blocks
        if let Some((fch, flen)) = fence_marker {
            let count = trimmed.chars().take_while(|&c| c == fch).count();
            if count >= flen && trimmed[count..].trim().is_empty() {
                fence_marker = None;
            }
            i += 1;
            continue;
        } else if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fch = trimmed.chars().next().unwrap_or('`');
            let flen = trimmed.chars().take_while(|&c| c == fch).count();
            if flen >= 3 {
                fence_marker = Some((fch, flen));
                i += 1;
                continue;
            }
        }

        // 1. GFM Alert blockquote blocks (> [!CRITICAL] / > [!WARNING])
        if let Some(after_gt) = strip_blockquote_prefix(trimmed) {
            if let Some(caps) = header_re.captures(after_gt) {
                let sev_str = caps
                    .get(1)
                    .map(|m| m.as_str().to_ascii_uppercase())
                    .unwrap_or_default();
                let severity = match sev_str.as_str() {
                    "CRITICAL" => OpsAlertSeverity::Critical,
                    "WARNING" => OpsAlertSeverity::Warning,
                    _ => {
                        i += 1;
                        continue;
                    }
                };

                let inline_title = caps
                    .get(2)
                    .map(|m| m.as_str().trim().to_string())
                    .unwrap_or_default();

                let mut quoted_lines: Vec<String> = Vec::new();
                i += 1;
                while i < lines.len() {
                    let next_trimmed = lines[i].trim_start();
                    if let Some(next_after_gt) = strip_blockquote_prefix(next_trimmed) {
                        // A new alert header immediately starts another block
                        if header_re.is_match(next_after_gt) {
                            break;
                        }
                        quoted_lines.push(next_after_gt.trim().to_string());
                        i += 1;
                    } else {
                        break;
                    }
                }

                let (raw_title, body_lines) = if !inline_title.is_empty() {
                    (inline_title, quoted_lines)
                } else {
                    let mut iter = quoted_lines.into_iter();
                    let first_non_empty = iter
                        .by_ref()
                        .find(|l| !l.is_empty())
                        .unwrap_or_else(|| sev_str.clone());
                    (first_non_empty, iter.collect())
                };

                let body = body_lines
                    .into_iter()
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");

                push_ops_alert(
                    &mut alerts,
                    &mut seen_ids,
                    severity,
                    &raw_title,
                    &body,
                    &repo_at_re,
                    &repo_kv_re,
                    acknowledged_ids,
                );
                continue;
            }
        }

        // 2. Real-world Chinese daily ops report status list items (`- ...` / `* ...`)
        if let Some(item_body) = strip_list_item_prefix(trimmed) {
            if let Some((severity, raw_title, raw_body)) = parse_chinese_ops_bullet(item_body) {
                push_ops_alert(
                    &mut alerts,
                    &mut seen_ids,
                    severity,
                    &raw_title,
                    &raw_body,
                    &repo_at_re,
                    &repo_kv_re,
                    acknowledged_ids,
                );
            }
        }

        i += 1;
    }

    // Sort Critical before Warning while preserving relative order
    alerts.sort_by_key(|a| a.severity);
    alerts
}

#[allow(clippy::too_many_arguments)]
fn push_ops_alert(
    alerts: &mut Vec<OpsAlertItem>,
    seen_ids: &mut HashSet<String>,
    severity: OpsAlertSeverity,
    raw_title: &str,
    raw_body: &str,
    repo_at_re: &Option<Regex>,
    repo_kv_re: &Option<Regex>,
    acknowledged_ids: &[String],
) {
    let title = truncate_chars(raw_title.trim(), MAX_ALERT_TITLE_CHARS);
    if title.is_empty() {
        return;
    }
    let body = raw_body.trim().to_string();
    let combined = if body.is_empty() {
        title.clone()
    } else {
        format!("{title}\n{body}")
    };

    let matched_repo = repo_at_re
        .as_ref()
        .and_then(|re| re.captures(&combined))
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .or_else(|| {
            repo_kv_re
                .as_ref()
                .and_then(|re| re.captures(&combined))
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().to_string())
        });

    let sev_key = match severity {
        OpsAlertSeverity::Critical => "critical",
        OpsAlertSeverity::Warning => "warning",
    };
    let dedup_input = format!("{sev_key}|{}", normalize_for_hash(&title));
    let full_hash = sha256_hex(dedup_input.as_bytes());
    let alert_id = full_hash[..12.min(full_hash.len())].to_string();
    if !seen_ids.insert(alert_id.clone()) {
        return;
    }
    let acknowledged = acknowledged_ids.iter().any(|id| id == &alert_id);

    alerts.push(OpsAlertItem {
        alert_id,
        severity,
        title,
        body,
        matched_repo,
        acknowledged,
    });
}

fn strip_list_item_prefix(trimmed: &str) -> Option<&str> {
    let rest = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))?;
    // Ignore GFM todo checklist items (`- [ ] ...`)
    if rest.starts_with('[') && rest.len() >= 3 && rest.as_bytes().get(2) == Some(&b']') {
        return None;
    }
    Some(rest.trim())
}

fn parse_chinese_ops_bullet(item_raw: &str) -> Option<(OpsAlertSeverity, String, String)> {
    let has_red = item_raw.contains('🔴');
    let has_yellow = item_raw.contains('🟡');
    let has_health_label = item_raw.contains("大盘健康度灯号");

    let severity = if has_red {
        OpsAlertSeverity::Critical
    } else if has_yellow {
        OpsAlertSeverity::Warning
    } else if has_health_label {
        if item_raw.contains('🟢') {
            return None;
        }
        OpsAlertSeverity::Warning
    } else {
        return None;
    };

    let cleaned = clean_markdown_alert_text(item_raw);
    if cleaned.is_empty() {
        return None;
    }

    let (title, body) = split_alert_title_and_body(&cleaned);
    Some((severity, title, body))
}

fn clean_markdown_alert_text(raw: &str) -> String {
    let without_md = raw
        .replace("**", "")
        .replace('`', "")
        .replace(['🔴', '🟡', '🟢'], "");
    let collapsed = without_md.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .replace("： ", "：")
        .replace(" ：", "：")
        .trim()
        .to_string()
}

fn split_alert_title_and_body(cleaned: &str) -> (String, String) {
    // Pattern 1: "... — <detail>" (e.g. Ping4U 官网后台：连续第 4 天待人工补登 — 访问后台仍跳转...)
    if let Some((left, right)) = cleaned.split_once(" — ") {
        let l = left.trim();
        let r = right.trim();
        if !l.is_empty() && !r.is_empty() {
            return (l.to_string(), r.to_string());
        }
    }

    // Pattern 2: "大盘健康度灯号：需警惕（<summary detail>）"
    if cleaned.ends_with('）') {
        if let Some(colon_pos) = cleaned.find('：').or_else(|| cleaned.find(':')) {
            let after_colon = &cleaned[colon_pos..];
            if let Some(rel_open) = after_colon.find('（') {
                let open_pos = colon_pos + rel_open;
                let title_part = cleaned[..open_pos].trim();
                let detail_start = open_pos + '（'.len_utf8();
                let detail_end = cleaned.len() - '）'.len_utf8();
                if !title_part.is_empty() && detail_start < detail_end {
                    let body_part = cleaned[detail_start..detail_end].trim();
                    if !body_part.is_empty() {
                        return (title_part.to_string(), body_part.to_string());
                    }
                }
            }
        }
    }

    (cleaned.to_string(), String::new())
}

/// One-click helper to promote an [`OpsAlertItem`] into today's `## P0` section
/// via [`TodoStore`] without touching `ops-daily.md`.
pub fn promote_ops_alert_to_p0(
    notes_dir: &Path,
    date: NaiveDate,
    alert: &OpsAlertItem,
    target_repo: Option<&str>,
    hash_guard: Option<Arc<SelfWriteHashGuard>>,
) -> Result<(TodoItem, TodoDocument)> {
    let store = match hash_guard {
        Some(guard) => TodoStore::with_hash_guard(notes_dir.to_path_buf(), guard),
        None => TodoStore::new(notes_dir.to_path_buf()),
    };

    let repo_name = target_repo
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| alert.matched_repo.clone());

    let repo_binding = repo_name.map(|repo| RepoBinding { repo, branch: None });

    let resolved_ops_path = resolve_ops_daily_path(notes_dir, Some(date));
    let source_filename = resolved_ops_path
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{}.md", date.format("%Y-%m-%d")));

    let mut notes: Vec<String> = Vec::new();
    for line in alert.body.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            notes.push(trimmed.to_string());
        }
    }
    notes.push(format!("来源日报：{source_filename}"));

    store.add_todo(
        date,
        AddTodoRequest {
            title: format!("[告警] {}", alert.title.trim()),
            priority: TodoPriority::P0,
            tags: vec!["ops".to_string()],
            repo_binding,
            alert_id: Some(alert.alert_id.clone()),
            notes,
            origin_agent: None,
            origin_session_id: None,
            origin_path: resolved_ops_path.map(|p| p.to_string_lossy().into_owned()),
        },
    )
}

fn strip_blockquote_prefix(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

fn normalize_for_hash(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in s.chars().enumerate() {
        if idx >= max_chars {
            break;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown_patch::todo_file_path;
    use tempfile::TempDir;

    #[test]
    fn promote_ops_alert_to_p0_preserves_full_body_notes_source_filename_and_repo() {
        let tmp = TempDir::new().expect("tempdir");
        let date = NaiveDate::from_ymd_opt(2026, 12, 26).unwrap();
        let report_path = tmp.path().join("2026-12-26.md");
        let report_content = "\
# 每日运营巡检 2026-12-26

> [!CRITICAL] Stripe Webhook 502 错误率突增至 4.2% @payment-gateway
> 新加坡节点超时重试积压，建议优先排查签名校验中间件。
> 影响范围：近 15 分钟共 38 笔订阅续费回调延迟。
";
        fs::write(&report_path, report_content).expect("write dated ops report");

        let alerts = read_ops_daily_for_date(tmp.path(), Some(date), &[]);
        assert_eq!(alerts.len(), 1);
        let alert = &alerts[0];
        assert_eq!(alert.matched_repo.as_deref(), Some("payment-gateway"));

        let (item, doc) = promote_ops_alert_to_p0(tmp.path(), date, alert, None, None)
            .expect("promote alert to P0");

        assert_eq!(item.priority, TodoPriority::P0);
        assert_eq!(
            item.repo_binding,
            Some(RepoBinding {
                repo: "payment-gateway".to_string(),
                branch: None,
            })
        );
        assert_eq!(
            item.notes,
            vec![
                "新加坡节点超时重试积压，建议优先排查签名校验中间件。".to_string(),
                "影响范围：近 15 分钟共 38 笔订阅续费回调延迟。".to_string(),
                "来源日报：2026-12-26.md".to_string(),
            ]
        );
        assert_eq!(
            item.origin_path.as_deref(),
            Some(report_path.to_string_lossy().as_ref())
        );
        assert_eq!(doc.counts.p0_total, 1);

        // Source ops report must remain 100% untouched; todo file must have indented sub-notes.
        assert_eq!(fs::read_to_string(&report_path).unwrap(), report_content);
        let raw_todo = fs::read_to_string(todo_file_path(tmp.path(), date)).unwrap();
        assert!(raw_todo.contains("  - 新加坡节点超时重试积压，建议优先排查签名校验中间件。"));
        assert!(raw_todo.contains("  - 影响范围：近 15 分钟共 38 笔订阅续费回调延迟。"));
        assert!(raw_todo.contains("  - 来源日报：2026-12-26.md"));
        assert!(raw_todo.contains("@payment-gateway"));
    }
}
