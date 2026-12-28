//! F4: Evening Ship Log deterministic template synthesizer.
//!
//! Aggregates local read-only Git commits within the logical day window
//! `[date at day_rollover_hour, next_date at day_rollover_hour)` and completed `[x]` todos
//! from `todo-YYYY-MM-DD.md`, grouped by repository. Pure local zero-latency generation.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use chrono::NaiveDate;

use crate::markdown_patch::{logical_day_window, TodoStore};
use crate::{
    Result, ShipLogCommit, ShipLogRepoGroup, ShipLogReport, TodoPriority, TodoStatus,
    DEFAULT_DAY_ROLLOVER_HOUR,
};

/// Maximum commits collected per repository for a single Ship Log.
const MAX_COMMITS_PER_REPO: usize = 100;

/// Input options for generating a Ship Log report.
#[derive(Debug, Clone)]
pub struct ShipLogOptions {
    pub date: NaiveDate,
    pub day_rollover_hour: u8,
    pub notes_dir: PathBuf,
    pub repo_paths: Vec<PathBuf>,
    pub author_emails: Vec<String>,
    pub git_binary: Option<PathBuf>,
    /// Optional local CLI name (`"claude"` or `"codex"`) to polish the deterministic Markdown.
    pub polish_cli: Option<String>,
}

impl ShipLogOptions {
    pub fn new(date: NaiveDate, notes_dir: PathBuf, repo_paths: Vec<PathBuf>) -> Self {
        Self {
            date,
            day_rollover_hour: DEFAULT_DAY_ROLLOVER_HOUR,
            notes_dir,
            repo_paths,
            author_emails: Vec::new(),
            git_binary: None,
            polish_cli: None,
        }
    }
}

/// Generate a deterministic Ship Log for the given logical date and repositories.
pub fn generate_ship_log(opts: &ShipLogOptions) -> Result<ShipLogReport> {
    let (window_start, window_end) = logical_day_window(opts.date, opts.day_rollover_hour)?;
    let window_start_ts = window_start.timestamp();
    let window_end_ts = window_end.timestamp();

    let git_bin = opts
        .git_binary
        .clone()
        .unwrap_or_else(|| PathBuf::from("git"));

    // Deduplicate repositories by canonical path
    let mut seen_repos: HashSet<PathBuf> = HashSet::new();
    let mut unique_repos: Vec<PathBuf> = Vec::new();
    for path in &opts.repo_paths {
        let canonical = dunce::canonicalize(path).unwrap_or_else(|_| path.clone());
        if seen_repos.insert(canonical.clone()) {
            unique_repos.push(canonical);
        }
    }

    // Collect commits across repos within [window_start_ts, window_end_ts), globally deduped by full_sha
    let mut global_seen_shas: HashSet<String> = HashSet::new();
    let mut commits_by_repo: BTreeMap<String, Vec<ShipLogCommit>> = BTreeMap::new();
    let mut all_commits: Vec<ShipLogCommit> = Vec::new();

    let since_arg = window_start.to_rfc3339();
    let until_arg = window_end.to_rfc3339();

    for repo_path in &unique_repos {
        let repo_name = repo_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("repo")
            .to_string();

        let mut allowed_emails: Vec<String> = opts
            .author_emails
            .iter()
            .map(|e| e.trim().to_ascii_lowercase())
            .filter(|e| !e.is_empty())
            .collect();

        if allowed_emails.is_empty() {
            if let Some(repo_email) = read_repo_user_email(&git_bin, repo_path) {
                allowed_emails.push(repo_email.to_ascii_lowercase());
            }
        }

        let repo_commits = collect_repo_commits(
            &git_bin,
            repo_path,
            &repo_name,
            &since_arg,
            &until_arg,
            window_start_ts,
            window_end_ts,
            &allowed_emails,
        );

        for commit in repo_commits {
            if global_seen_shas.insert(commit.full_sha.clone()) {
                commits_by_repo
                    .entry(commit.repo_name.clone())
                    .or_default()
                    .push(commit.clone());
                all_commits.push(commit);
            }
        }
    }

    // Read today's todo document
    let store = TodoStore::new(opts.notes_dir.clone());
    let todo_doc = store.read_document(opts.date)?;

    let mut completed_todos: Vec<_> = todo_doc
        .items
        .iter()
        .filter(|it| it.status == TodoStatus::Done)
        .collect();
    completed_todos.sort_by_key(|it| it.priority);

    let carryover_preview: Vec<_> = todo_doc
        .items
        .iter()
        .filter(|it| matches!(it.status, TodoStatus::Pending | TodoStatus::Doing))
        .collect();

    // Track commits claimed by completed todos
    let mut claimed_full_shas: HashSet<String> = HashSet::new();
    let date_str = opts.date.format("%Y-%m-%d").to_string();

    let mut md = String::new();
    md.push_str(&format!("## Ship Log {date_str}\n\n"));

    md.push_str("### 今日完成待办 (Completed Tasks)\n");
    if completed_todos.is_empty() {
        md.push_str("- (无)\n");
    } else {
        for item in &completed_todos {
            let prio_label = match item.priority {
                TodoPriority::P0 => "P0",
                TodoPriority::P1 => "P1",
                TodoPriority::P2 => "P2",
            };
            if let Some(sha) = &item.commit_sha {
                md.push_str(&format!(
                    "- [x] [{prio_label}] {} (`commit:{sha}`)\n",
                    item.title
                ));
                if let Some(matched) = all_commits.iter().find(|c| {
                    c.short_sha.eq_ignore_ascii_case(sha)
                        || c.full_sha
                            .to_ascii_lowercase()
                            .starts_with(&sha.to_ascii_lowercase())
                }) {
                    claimed_full_shas.insert(matched.full_sha.clone());
                    md.push_str(&format!(
                        "  - `{}` ({}) {}\n",
                        matched.short_sha, matched.repo_name, matched.subject
                    ));
                }
            } else {
                md.push_str(&format!("- [x] [{prio_label}] {}\n", item.title));
            }
        }
    }

    md.push_str("\n### 跨仓代码提交明细 (Commits by Repo)\n");
    let mut repo_groups: Vec<ShipLogRepoGroup> = Vec::new();
    let mut any_unclaimed = false;

    for (repo_name, commits) in commits_by_repo {
        let unclaimed: Vec<ShipLogCommit> = commits
            .iter()
            .filter(|c| !claimed_full_shas.contains(&c.full_sha))
            .cloned()
            .collect();
        if !unclaimed.is_empty() {
            any_unclaimed = true;
            md.push_str(&format!("#### {repo_name}\n"));
            for c in &unclaimed {
                md.push_str(&format!("- `{}` {}\n", c.short_sha, c.subject));
            }
        }
        repo_groups.push(ShipLogRepoGroup { repo_name, commits });
    }
    if !any_unclaimed {
        md.push_str("- (无额外未关联提交)\n");
    }

    md.push_str("\n### 明日待续 (Carry-over Preview)\n");
    if carryover_preview.is_empty() {
        md.push_str("- (今日待办已全部清零)\n");
    } else {
        for item in &carryover_preview {
            let box_ch = if item.status == TodoStatus::Doing {
                "~"
            } else {
                " "
            };
            md.push_str(&format!("- [{box_ch}] {}\n", item.title));
        }
    }

    // Pure 0-latency local synthesis: external LLM CLI polishing is permanently disabled.
    let _ = &opts.polish_cli;

    Ok(ShipLogReport {
        date: date_str,
        window_start_ts,
        window_end_ts,
        repo_count: repo_groups.len() as u32,
        commit_count: all_commits.len() as u32,
        completed_todos: completed_todos.len() as u32,
        repo_groups,
        markdown: md,
        available_polish_clis: Vec::new(),
        polished_markdown: None,
    })
}

fn read_repo_user_email(git_bin: &Path, repo_path: &Path) -> Option<String> {
    let mut cmd = Command::new(git_bin);
    crate::apply_no_window(&mut cmd);
    let output = cmd
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            crate::HARDENED_HOOKS_PATH_ARG,
            "-c",
            "protocol.file.allow=never",
            "-C",
        ])
        .arg(repo_path)
        .args(["config", "user.email"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let email = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if email.is_empty() {
        None
    } else {
        Some(email)
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_repo_commits(
    git_bin: &Path,
    repo_path: &Path,
    repo_name: &str,
    since_arg: &str,
    until_arg: &str,
    window_start_ts: i64,
    window_end_ts: i64,
    allowed_emails: &[String],
) -> Vec<ShipLogCommit> {
    let mut cmd = Command::new(git_bin);
    crate::apply_no_window(&mut cmd);
    let output = match cmd
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            crate::HARDENED_HOOKS_PATH_ARG,
            "-c",
            "protocol.file.allow=never",
            "-C",
        ])
        .arg(repo_path)
        .args([
            "log",
            "--all",
            "--no-merges",
            &format!("--since={since_arg}"),
            &format!("--until={until_arg}"),
            "--format=%H%x00%h%x00%ct%x00%s%x00%ae",
        ])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    {
        Ok(out) if out.status.success() => out,
        _ => return Vec::new(),
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut commits = Vec::new();
    for line in stdout.lines() {
        if commits.len() >= MAX_COMMITS_PER_REPO {
            break;
        }
        let mut fields = line.split('\0');
        let full_sha = match fields.next() {
            Some(s) if !s.is_empty() => s.to_string(),
            _ => continue,
        };
        let short_sha = fields.next().unwrap_or_default().to_string();
        let timestamp = match fields.next().and_then(|s| s.parse::<i64>().ok()) {
            Some(ts) => ts,
            None => continue,
        };
        let subject = fields.next().unwrap_or_default().trim().to_string();
        let email = fields
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();

        // Strict half-open window check [window_start_ts, window_end_ts)
        if timestamp < window_start_ts || timestamp >= window_end_ts {
            continue;
        }
        if !allowed_emails.is_empty() && !allowed_emails.iter().any(|e| e == &email) {
            continue;
        }

        commits.push(ShipLogCommit {
            full_sha,
            short_sha,
            timestamp,
            subject,
            repo_name: repo_name.to_string(),
        });
    }
    commits
}

/// Deprecated stub kept for API compatibility; returns an empty list (LLM polish disabled).
pub fn detect_polish_clis() -> Vec<String> {
    Vec::new()
}
