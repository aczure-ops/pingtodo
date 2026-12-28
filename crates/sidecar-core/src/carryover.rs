//! F2: Logical day rollover (default 04:00), idempotent morning carryover engine,
//! and 3-day stale task triage (`carry >= 3`: Split / ArchiveIcebox / Drop).

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Local, NaiveDate};

use crate::markdown_patch::{
    atomic_write_bytes, detect_default_eol, generate_short_id, is_tag_char, logical_date_for,
    parse_priority_heading, parse_task_line_parts, parse_todo_markdown, resolve_target_item,
    sha256_hex, split_raw_lines, status_checkbox_char, todo_file_path, ParsedCommentMeta,
    SelfWriteHashGuard, TodoStore,
};
use crate::{
    CarryoverDecision, CarryoverReport, Result, SidecarError, TodoDocument, TodoPriority,
    TodoStatus,
};

/// Maximum number of calendar days to look back for a previous `todo-YYYY-MM-DD.md`.
pub const MAX_CARRYOVER_LOOKBACK_DAYS: i64 = 14;

/// Resolve `<notes_dir>/icebox.md`.
pub fn icebox_file_path(notes_dir: &Path) -> PathBuf {
    notes_dir.join("icebox.md")
}

/// Perform idempotent morning logical-day file creation and unfinished task carryover.
///
/// - Computes `target_date = logical_date_for(now, day_rollover_hour)`.
/// - If `todo-<target_date>.md` already exists, does not recreate or duplicate carryover.
/// - Historical source files are strictly read-only (never modified).
/// - Carries over `Pending` and `Doing` items (with indented sub-notes), incrementing `carry` by 1.
/// - Resets `Doing` to `Pending` unless its `(repo, branch)` is present in `active_worktree_bindings`.
pub fn rollover_if_needed(
    notes_dir: &Path,
    now: DateTime<Local>,
    day_rollover_hour: u8,
    active_worktree_bindings: &HashSet<(String, Option<String>)>,
    hash_guard: Option<Arc<SelfWriteHashGuard>>,
) -> Result<CarryoverReport> {
    let target_date = logical_date_for(now, day_rollover_hour);
    rollover_for_date(notes_dir, target_date, active_worktree_bindings, hash_guard)
}

struct ExtractedCarryover {
    source_date: Option<String>,
    p0_blocks: Vec<Vec<String>>,
    p1_blocks: Vec<Vec<String>>,
    p2_blocks: Vec<Vec<String>>,
    carried_count: u32,
    triage_required_ids: Vec<String>,
}

fn extract_carryover_blocks(
    notes_dir: &Path,
    target_date: NaiveDate,
    active_worktree_bindings: &HashSet<(String, Option<String>)>,
) -> Result<ExtractedCarryover> {
    // Look back up to 14 days for the most recent historical todo file (strictly read-only).
    let mut source_info: Option<(NaiveDate, PathBuf)> = None;
    for offset in 1..=MAX_CARRYOVER_LOOKBACK_DAYS {
        if let Some(prev_date) = target_date.checked_sub_days(chrono::Days::new(offset as u64)) {
            let candidate = todo_file_path(notes_dir, prev_date);
            if candidate.exists() {
                source_info = Some((prev_date, candidate));
                break;
            }
        }
    }

    let mut p0_blocks: Vec<Vec<String>> = Vec::new();
    let mut p1_blocks: Vec<Vec<String>> = Vec::new();
    let mut p2_blocks: Vec<Vec<String>> = Vec::new();
    let mut carried_count: u32 = 0;
    let mut triage_required_ids: Vec<String> = Vec::new();
    let mut source_date_str: Option<String> = None;

    if let Some((src_date, src_path)) = source_info {
        let src_str = src_date.format("%Y-%m-%d").to_string();
        source_date_str = Some(src_str.clone());
        let src_raw = fs::read(&src_path)?;
        let src_content = std::str::from_utf8(&src_raw).map_err(|e| {
            SidecarError::IoWriteFailed(format!("invalid UTF-8 in {}: {e}", src_path.display()))
        })?;
        let src_lines = split_raw_lines(src_content);
        let src_doc = parse_todo_markdown(&src_str, &src_path, &src_raw)?;

        let mut used_ids: HashSet<String> = src_doc.items.iter().map(|it| it.id.clone()).collect();

        for item in &src_doc.items {
            if !matches!(item.status, TodoStatus::Pending | TodoStatus::Doing) {
                continue;
            }

            let raw_parent = match src_lines.get(item.line_index) {
                Some(l) => l.text,
                None => continue,
            };
            let mut parts = match parse_task_line_parts(raw_parent) {
                Some(p) => p,
                None => continue,
            };

            let new_carry = item.carry_count.saturating_add(1);
            let new_status = if item.status == TodoStatus::Doing {
                let keep_doing = item.repo_binding.as_ref().is_some_and(|rb| {
                    active_worktree_bindings.contains(&(rb.repo.clone(), rb.branch.clone()))
                });
                if keep_doing {
                    TodoStatus::Doing
                } else {
                    TodoStatus::Pending
                }
            } else {
                TodoStatus::Pending
            };

            let persistent_id = match parts.meta.id.clone() {
                Some(id) => id,
                None => {
                    let generated = generate_short_id(&used_ids);
                    used_ids.insert(generated.clone());
                    parts.meta.id = Some(generated.clone());
                    generated
                }
            };
            parts.meta.carry = Some(new_carry);
            parts.box_char = status_checkbox_char(new_status);

            // Strip any legacy [carry:N] text since we write canonical <!-- carry:N -->
            let cleaned_body = strip_legacy_carry_marker(&parts.body_without_comment);

            let mut parent_line = String::new();
            parent_line.push_str(&parts.prefix_before_box);
            parent_line.push(parts.box_char);
            parent_line.push_str(&parts.after_box_ws);
            parent_line.push_str(cleaned_body.trim_end());
            if let Some(comment) = parts.meta.render() {
                parent_line.push(' ');
                parent_line.push_str(&comment);
            }

            let mut block = Vec::with_capacity(item.block_end_line - item.line_index + 1);
            block.push(parent_line);
            for sub_idx in (item.line_index + 1)..=item.block_end_line {
                if let Some(sub_line) = src_lines.get(sub_idx) {
                    block.push(sub_line.text.to_string());
                }
            }

            if new_carry >= 3 {
                triage_required_ids.push(persistent_id);
            }
            carried_count += 1;

            match item.priority {
                TodoPriority::P0 => p0_blocks.push(block),
                TodoPriority::P1 => p1_blocks.push(block),
                TodoPriority::P2 => p2_blocks.push(block),
            }
        }
    }

    Ok(ExtractedCarryover {
        source_date: source_date_str,
        p0_blocks,
        p1_blocks,
        p2_blocks,
        carried_count,
        triage_required_ids,
    })
}

/// Idempotent carryover targeting an explicit logical date.
pub fn rollover_for_date(
    notes_dir: &Path,
    target_date: NaiveDate,
    active_worktree_bindings: &HashSet<(String, Option<String>)>,
    hash_guard: Option<Arc<SelfWriteHashGuard>>,
) -> Result<CarryoverReport> {
    let store = match hash_guard {
        Some(guard) => TodoStore::with_hash_guard(notes_dir.to_path_buf(), guard),
        None => TodoStore::new(notes_dir.to_path_buf()),
    };

    let _lock = store.acquire_write_lock()?;
    let target_path = todo_file_path(notes_dir, target_date);
    let target_date_str = target_date.format("%Y-%m-%d").to_string();

    if target_path.exists() {
        let raw = fs::read(&target_path)?;
        let doc = parse_todo_markdown(&target_date_str, &target_path, &raw)?;
        let triage_ids = doc
            .items
            .iter()
            .filter(|it| it.triage_required)
            .map(|it| it.id.clone())
            .collect();
        return Ok(CarryoverReport {
            target_date: target_date_str,
            source_date: None,
            created_new_file: false,
            carried_count: 0,
            triage_required_ids: triage_ids,
        });
    }

    let extracted = extract_carryover_blocks(notes_dir, target_date, active_worktree_bindings)?;

    let mut rendered = String::new();
    rendered.push_str(&format!("# Todo {target_date_str}\n\n"));
    render_section(&mut rendered, "## P0", &extracted.p0_blocks);
    rendered.push('\n');
    render_section(&mut rendered, "## P1", &extracted.p1_blocks);
    rendered.push('\n');
    render_section(&mut rendered, "## P2", &extracted.p2_blocks);

    let bytes = rendered.as_bytes();
    store.hash_guard().record(&target_path, sha256_hex(bytes));
    atomic_write_bytes(&target_path, bytes)?;

    Ok(CarryoverReport {
        target_date: target_date_str,
        source_date: extracted.source_date,
        created_new_file: true,
        carried_count: extracted.carried_count,
        triage_required_ids: extracted.triage_required_ids,
    })
}

/// Lossless one-click carryover from yesterday's (or most recent historical) todo file into an
/// empty `todo-<target_date>.md` (whether missing or pre-created as an empty `## P0`/`## P1`/`## P2`
/// skeleton), preserving all existing headings, callouts, and indented sub-notes.
///
/// Historical source files are strictly read-only. If today's file already contains >= 1 task,
/// returns the existing document unchanged without duplicating items.
pub fn carryover_into_empty_today(
    notes_dir: &Path,
    target_date: NaiveDate,
    active_worktree_bindings: &HashSet<(String, Option<String>)>,
    hash_guard: Option<Arc<SelfWriteHashGuard>>,
) -> Result<(CarryoverReport, TodoDocument)> {
    let store = match hash_guard {
        Some(guard) => TodoStore::with_hash_guard(notes_dir.to_path_buf(), guard),
        None => TodoStore::new(notes_dir.to_path_buf()),
    };

    let _lock = store.acquire_write_lock()?;
    let target_path = todo_file_path(notes_dir, target_date);
    let target_date_str = target_date.format("%Y-%m-%d").to_string();

    if !target_path.exists() {
        let extracted = extract_carryover_blocks(notes_dir, target_date, active_worktree_bindings)?;
        let mut rendered = String::new();
        rendered.push_str(&format!("# Todo {target_date_str}\n\n"));
        render_section(&mut rendered, "## P0", &extracted.p0_blocks);
        rendered.push('\n');
        render_section(&mut rendered, "## P1", &extracted.p1_blocks);
        rendered.push('\n');
        render_section(&mut rendered, "## P2", &extracted.p2_blocks);

        let bytes = rendered.as_bytes();
        store.hash_guard().record(&target_path, sha256_hex(bytes));
        atomic_write_bytes(&target_path, bytes)?;

        let doc = parse_todo_markdown(&target_date_str, &target_path, bytes)?;
        let report = CarryoverReport {
            target_date: target_date_str,
            source_date: extracted.source_date,
            created_new_file: true,
            carried_count: extracted.carried_count,
            triage_required_ids: extracted.triage_required_ids,
        };
        return Ok((report, doc));
    }

    let raw_bytes = fs::read(&target_path)?;
    let existing_doc = parse_todo_markdown(&target_date_str, &target_path, &raw_bytes)?;
    if !existing_doc.items.is_empty() {
        let triage_ids = existing_doc
            .items
            .iter()
            .filter(|it| it.triage_required)
            .map(|it| it.id.clone())
            .collect();
        return Ok((
            CarryoverReport {
                target_date: target_date_str,
                source_date: None,
                created_new_file: false,
                carried_count: 0,
                triage_required_ids: triage_ids,
            },
            existing_doc,
        ));
    }

    let extracted = extract_carryover_blocks(notes_dir, target_date, active_worktree_bindings)?;
    if extracted.carried_count == 0 {
        return Ok((
            CarryoverReport {
                target_date: target_date_str,
                source_date: extracted.source_date,
                created_new_file: false,
                carried_count: 0,
                triage_required_ids: Vec::new(),
            },
            existing_doc,
        ));
    }

    let content = std::str::from_utf8(&raw_bytes)
        .map_err(|e| SidecarError::IoWriteFailed(format!("invalid UTF-8: {e}")))?;
    let eol = detect_default_eol(content);

    let mut updated = content.to_string();
    for (priority, blocks) in [
        (TodoPriority::P0, &extracted.p0_blocks),
        (TodoPriority::P1, &extracted.p1_blocks),
        (TodoPriority::P2, &extracted.p2_blocks),
    ] {
        if !blocks.is_empty() {
            updated = splice_blocks_into_section(&updated, eol, priority, blocks);
        }
    }

    let new_bytes = updated.into_bytes();
    store
        .hash_guard()
        .record(&target_path, sha256_hex(&new_bytes));
    atomic_write_bytes(&target_path, &new_bytes)?;

    let doc_after = parse_todo_markdown(&target_date_str, &target_path, &new_bytes)?;
    let report = CarryoverReport {
        target_date: target_date_str,
        source_date: extracted.source_date,
        created_new_file: false,
        carried_count: extracted.carried_count,
        triage_required_ids: extracted.triage_required_ids,
    };
    Ok((report, doc_after))
}

fn splice_blocks_into_section(
    content: &str,
    eol: &str,
    priority: TodoPriority,
    blocks: &[Vec<String>],
) -> String {
    let lines = split_raw_lines(content);
    let mut section_heading_idx: HashMap<TodoPriority, usize> = HashMap::new();
    let mut in_frontmatter = false;
    let mut fence_marker: Option<(char, usize)> = None;

    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.text.trim_start_matches('\u{feff}').trim();
        if i == 0 && trimmed == "---" {
            in_frontmatter = true;
            continue;
        }
        if in_frontmatter {
            if trimmed == "---" || trimmed == "..." {
                in_frontmatter = false;
            }
            continue;
        }
        if let Some((fch, flen)) = fence_marker {
            let count = trimmed.chars().take_while(|&c| c == fch).count();
            if count >= flen && trimmed[count..].trim().is_empty() {
                fence_marker = None;
            }
            continue;
        } else if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fch = trimmed.chars().next().unwrap_or('`');
            let flen = trimmed.chars().take_while(|&c| c == fch).count();
            if flen >= 3 {
                fence_marker = Some((fch, flen));
                continue;
            }
        }
        if let Some(p) = parse_priority_heading(line.text) {
            section_heading_idx.entry(p).or_insert(i);
        }
    }

    let mut rendered_blocks = String::new();
    for block in blocks {
        for line in block {
            rendered_blocks.push_str(line);
            rendered_blocks.push_str(eol);
        }
    }

    if let Some(&heading_idx) = section_heading_idx.get(&priority) {
        let heading_line = &lines[heading_idx];
        // If the line right after the heading is a blank line, insert after that blank line so
        // `## P1 ...\n\n- [ ] ...` keeps clean breathing room before the next section.
        let insert_pos = if let Some(next_line) = lines.get(heading_idx + 1) {
            if next_line.text.trim().is_empty() {
                next_line.byte_end_with_eol
            } else {
                heading_line.byte_end_with_eol
            }
        } else {
            heading_line.byte_end_with_eol
        };

        let mut out = String::with_capacity(content.len() + rendered_blocks.len() + 8);
        out.push_str(&content[..insert_pos]);
        if !out.ends_with('\n') && !out.ends_with('\r') {
            out.push_str(eol);
        }
        out.push_str(&rendered_blocks);
        // Ensure a blank line separates inserted items from an immediately following heading
        let rest = &content[insert_pos..];
        if !rest.is_empty() && !rest.starts_with('\n') && !rest.starts_with('\r') {
            out.push_str(eol);
        }
        out.push_str(rest);
        return out;
    }

    let heading_label = match priority {
        TodoPriority::P0 => "## P0",
        TodoPriority::P1 => "## P1",
        TodoPriority::P2 => "## P2",
    };
    let mut out = String::with_capacity(content.len() + rendered_blocks.len() + 16);
    out.push_str(content);
    if !out.is_empty() && !out.ends_with('\n') && !out.ends_with('\r') {
        out.push_str(eol);
    }
    if !out.is_empty() {
        out.push_str(eol);
    }
    out.push_str(heading_label);
    out.push_str(eol);
    out.push_str(eol);
    out.push_str(&rendered_blocks);
    out
}

/// Apply a 3-day stale task triage decision (`Split`, `ArchiveIcebox`, or `Drop`) to a task.
pub fn apply_carryover_decision(
    notes_dir: &Path,
    date: NaiveDate,
    task_id_or_index: &str,
    decision: CarryoverDecision,
    hash_guard: Option<Arc<SelfWriteHashGuard>>,
) -> Result<TodoDocument> {
    let store = match hash_guard {
        Some(guard) => TodoStore::with_hash_guard(notes_dir.to_path_buf(), guard),
        None => TodoStore::new(notes_dir.to_path_buf()),
    };

    let _lock = store.acquire_write_lock()?;
    let target_path = todo_file_path(notes_dir, date);
    let date_str = date.format("%Y-%m-%d").to_string();

    if !target_path.exists() {
        return Err(SidecarError::TaskNotFound(format!(
            "todo file for {date_str} does not exist"
        )));
    }

    let raw_bytes = fs::read(&target_path)?;
    let content = std::str::from_utf8(&raw_bytes)
        .map_err(|e| SidecarError::IoWriteFailed(format!("invalid UTF-8: {e}")))?;
    let lines = split_raw_lines(content);
    let doc = parse_todo_markdown(&date_str, &target_path, &raw_bytes)?;
    let target = resolve_target_item(&doc.items, task_id_or_index)?.clone();

    if target.carry_count < 3 {
        return Err(SidecarError::InvalidArgs(format!(
            "task {} has carry_count={} (< 3); triage is only for stale tasks",
            target.id, target.carry_count
        )));
    }

    let raw_parent = lines
        .get(target.line_index)
        .ok_or_else(|| SidecarError::ConcurrentModification("target line missing".to_string()))?
        .text;
    let parts = parse_task_line_parts(raw_parent).ok_or_else(|| {
        SidecarError::ConcurrentModification("target line is no longer a valid task".to_string())
    })?;

    let mut existing_ids: HashSet<String> = doc.items.iter().map(|it| it.id.clone()).collect();
    let old_id = parts.meta.id.clone().unwrap_or_else(|| target.id.clone());

    match decision {
        CarryoverDecision::Split { subtasks } => {
            let cleaned_subtasks: Vec<String> = subtasks
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !(2..=5).contains(&cleaned_subtasks.len()) {
                return Err(SidecarError::InvalidArgs(format!(
                    "split requires 2..=5 non-empty subtasks, got {}",
                    cleaned_subtasks.len()
                )));
            }

            let mut parent_meta = parts.meta.clone();
            parent_meta.id = Some(old_id);
            parent_meta.carry = Some(target.carry_count);
            parent_meta.triage = Some("split".to_string());

            let parent_comment = parent_meta.render().unwrap_or_default();
            let dropped_parent = format!(
                "{}-{}{}~~{}~~ (已拆解) {}",
                parts.prefix_before_box, parts.after_box_ws, "", target.title, parent_comment
            );

            // Preserve original indented sub-notes under the parent, then append new subtasks.
            let mut replacement = Vec::new();
            replacement.push(dropped_parent);
            for sub_idx in (target.line_index + 1)..=target.block_end_line {
                if let Some(sub_line) = lines.get(sub_idx) {
                    replacement.push(sub_line.text.to_string());
                }
            }

            let (inherited_prefix, inherited_suffix) =
                build_inherited_affixes(&target.tags, target.repo_binding.as_ref());
            for sub_title in cleaned_subtasks {
                let new_id = generate_short_id(&existing_ids);
                existing_ids.insert(new_id.clone());
                let sub_meta = ParsedCommentMeta {
                    id: Some(new_id),
                    carry: Some(0),
                    alert: None,
                    triage: None,
                    agent: parts.meta.agent,
                    session: parts.meta.session.clone(),
                    src: parts.meta.src.clone(),
                    extra_tokens: Vec::new(),
                };
                let sub_comment = sub_meta.render().unwrap_or_default();
                let mut body = String::new();
                if !inherited_prefix.is_empty() {
                    body.push_str(&inherited_prefix);
                    body.push(' ');
                }
                body.push_str(&sub_title);
                if !inherited_suffix.is_empty() {
                    body.push(' ');
                    body.push_str(&inherited_suffix);
                }
                replacement.push(format!("- [ ] {body} {sub_comment}"));
            }

            store.replace_line_range_locked(
                date,
                target.line_index,
                target.block_end_line,
                &replacement,
            )
        }
        CarryoverDecision::ArchiveIcebox => {
            // 1. Atomically append block to <notes_dir>/icebox.md without overwriting existing archive
            let mut archived_block: Vec<String> = Vec::new();
            let mut archive_meta = parts.meta.clone();
            archive_meta.id = Some(old_id);
            archive_meta.carry = Some(target.carry_count);
            archive_meta
                .extra_tokens
                .push(format!("archived_from:{date_str}"));
            let archive_comment = archive_meta.render().unwrap_or_default();
            archived_block.push(format!(
                "{}{}{}{} {}",
                parts.prefix_before_box,
                parts.box_char,
                parts.after_box_ws,
                parts.body_without_comment.trim_end(),
                archive_comment
            ));
            for sub_idx in (target.line_index + 1)..=target.block_end_line {
                if let Some(sub_line) = lines.get(sub_idx) {
                    archived_block.push(sub_line.text.to_string());
                }
            }

            append_to_icebox_locked(notes_dir, &date_str, &archived_block, store.hash_guard())?;

            // 2. Remove [line_index..=block_end_line] from today's todo file
            store.replace_line_range_locked(date, target.line_index, target.block_end_line, &[])
        }
        CarryoverDecision::Drop => {
            let mut drop_meta = parts.meta.clone();
            drop_meta.id = Some(old_id);
            drop_meta.carry = Some(target.carry_count);
            drop_meta.triage = Some("dropped".to_string());
            let drop_comment = drop_meta.render().unwrap_or_default();

            let dropped_line = format!(
                "{}-{}~~{}~~ {}",
                parts.prefix_before_box, parts.after_box_ws, target.title, drop_comment
            );
            // Replace ONLY the parent task line; keep any indented sub-notes intact
            store.replace_line_range_locked(
                date,
                target.line_index,
                target.line_index,
                &[dropped_line],
            )
        }
    }
}

/// Apply a batch of 3-day triage decisions sequentially.
pub fn apply_carryover_batch(
    notes_dir: &Path,
    date: NaiveDate,
    decisions: Vec<(String, CarryoverDecision)>,
    hash_guard: Option<Arc<SelfWriteHashGuard>>,
) -> Result<TodoDocument> {
    let mut queue: VecDeque<(String, CarryoverDecision)> = decisions.into();
    let store = match hash_guard.clone() {
        Some(guard) => TodoStore::with_hash_guard(notes_dir.to_path_buf(), guard),
        None => TodoStore::new(notes_dir.to_path_buf()),
    };
    let mut last_doc = store.read_document(date)?;
    while let Some((task_id, decision)) = queue.pop_front() {
        last_doc =
            apply_carryover_decision(notes_dir, date, &task_id, decision, hash_guard.clone())?;
    }
    Ok(last_doc)
}

fn append_to_icebox_locked(
    notes_dir: &Path,
    date_str: &str,
    block_lines: &[String],
    hash_guard: Arc<SelfWriteHashGuard>,
) -> Result<()> {
    let icebox_path = icebox_file_path(notes_dir);
    let existing = if icebox_path.exists() {
        fs::read_to_string(&icebox_path)?
    } else {
        "# Icebox\n".to_string()
    };
    let eol = detect_default_eol(&existing);
    let section_header = format!("## {date_str} 归档");

    let mut out = existing;
    if !out.ends_with('\n') && !out.ends_with('\r') {
        out.push_str(eol);
    }

    if !out.lines().any(|l| l.trim() == section_header) {
        out.push_str(eol);
        out.push_str(&section_header);
        out.push_str(eol);
    }

    for line in block_lines {
        out.push_str(line);
        out.push_str(eol);
    }

    let bytes = out.as_bytes();
    hash_guard.record(&icebox_path, sha256_hex(bytes));
    atomic_write_bytes(&icebox_path, bytes)
}

fn render_section(out: &mut String, heading: &str, blocks: &[Vec<String>]) {
    out.push_str(heading);
    out.push('\n');
    for block in blocks {
        for line in block {
            out.push_str(line);
            out.push('\n');
        }
    }
}

fn strip_legacy_carry_marker(body: &str) -> String {
    if let Ok(re) = regex::Regex::new(r"\s*\[carry:\d+\]") {
        re.replace_all(body, "").trim().to_string()
    } else {
        body.to_string()
    }
}

fn build_inherited_affixes(
    tags: &[String],
    repo_binding: Option<&crate::RepoBinding>,
) -> (String, String) {
    let mut prefix_parts = Vec::new();
    let mut suffix_parts = Vec::new();
    for tag in tags {
        if tag.chars().all(is_tag_char) {
            suffix_parts.push(format!("#{tag}"));
        } else {
            prefix_parts.push(format!("[{tag}]"));
        }
    }
    if let Some(rb) = repo_binding {
        match &rb.branch {
            Some(b) if !b.is_empty() => suffix_parts.push(format!("@{}/{b}", rb.repo)),
            _ => suffix_parts.push(format!("@{}", rb.repo)),
        }
    }
    (prefix_parts.join(" "), suffix_parts.join(" "))
}
