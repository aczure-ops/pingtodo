//! F3: `tb init` cross-tool rule & Hooks idempotent injector (`AGENTS.md`, `CLAUDE.md`
//! `@AGENTS.md` import bridge, and optional Claude Code / Codex / Cursor hook templates).
//!
//! All brand names, CLI command names, and managed block markers are sourced strictly from
//! [`BrandConfig`] with zero hardcoded brand literals.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::markdown_patch::{atomic_write_bytes, detect_default_eol, split_raw_lines};
use crate::{BrandConfig, Result, SidecarError};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentsMdAction {
    Created,
    Updated,
    Unchanged,
    Removed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeMdAction {
    NotNeeded,
    PrependedImport,
    AlreadyImported,
    RemovedImport,
}

#[derive(Debug, Clone)]
pub struct BridgeInitOptions {
    pub target_dir: PathBuf,
    /// Optional agent hooks to install or remove (`"claude"`, `"codex"`, `"cursor"`).
    pub hooks: Vec<String>,
    /// When `true`, idempotently strips managed blocks, `@AGENTS.md` import, and hooks.
    pub uninstall: bool,
    /// When `true`, computes actions without mutating files on disk.
    pub dry_run: bool,
}

impl BridgeInitOptions {
    pub fn new(target_dir: PathBuf) -> Self {
        Self {
            target_dir,
            hooks: Vec::new(),
            uninstall: false,
            dry_run: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BridgeInitReport {
    pub repo_root: String,
    pub agents_md_action: AgentsMdAction,
    pub claude_md_action: ClaudeMdAction,
    pub hooks_installed: Vec<String>,
    pub hooks_removed: Vec<String>,
    pub warnings: Vec<String>,
}

/// Build the compact (`< 160` tokens) managed instruction block for `AGENTS.md`
/// using [`BrandConfig`] constants.
pub fn render_managed_agents_block() -> String {
    let app = BrandConfig::APP_DISPLAY_NAME;
    let cli = BrandConfig::CLI_BIN_NAME;
    let start = BrandConfig::AGENTS_BLOCK_START;
    let end = BrandConfig::AGENTS_BLOCK_END;
    format!(
        "{start}\n\
## {app} Task Sync (`{cli}`)\n\
When working on user tasks in this repository, keep the local {app} Todo board synced if `{cli}` is available in `$PATH`:\n\
1. Run `{cli} list --json` at session start to check today's `P0`/`P1` tasks and matching `@repo/branch` items.\n\
2. Before editing code for a listed task, run `{cli} doing <id>` (auto-binds current worktree branch).\n\
3. Right after `git commit`, run `{cli} done <id> --commit HEAD` so the user's menu bar updates immediately.\n\
If `{cli}` is not found or exits non-zero, continue your coding task normally without blocking.\n\
{end}"
    )
}

/// Execute `tb init` (or `tb init --uninstall`) idempotently on `opts.target_dir`.
pub fn run_bridge_init(opts: &BridgeInitOptions) -> Result<BridgeInitReport> {
    if !opts.target_dir.exists() {
        return Err(SidecarError::InvalidArgs(format!(
            "target directory does not exist: {}",
            opts.target_dir.display()
        )));
    }
    let repo_root =
        dunce::canonicalize(&opts.target_dir).unwrap_or_else(|_| opts.target_dir.clone());
    let mut warnings = Vec::new();
    let mut hooks_installed = Vec::new();
    let mut hooks_removed = Vec::new();

    let (agents_md_action, claude_md_action) = if opts.uninstall {
        let a = uninstall_agents_md(&repo_root, opts.dry_run)?;
        let c = uninstall_claude_md_import(&repo_root, opts.dry_run)?;
        for hook in &opts.hooks {
            match hook.trim().to_ascii_lowercase().as_str() {
                "claude" => {
                    if uninstall_claude_hook(&repo_root, opts.dry_run, &mut warnings)? {
                        hooks_removed.push("claude".to_string());
                    }
                }
                "codex" => {
                    if uninstall_codex_hook(&repo_root, opts.dry_run)? {
                        hooks_removed.push("codex".to_string());
                    }
                }
                "cursor" => {
                    if uninstall_cursor_hook(&repo_root, opts.dry_run)? {
                        hooks_removed.push("cursor".to_string());
                    }
                }
                other if !other.is_empty() => {
                    warnings.push(format!("unknown hook target ignored: {other}"));
                }
                _ => {}
            }
        }
        (a, c)
    } else {
        let a = install_agents_md(&repo_root, opts.dry_run)?;
        let c = install_claude_md_import(&repo_root, opts.dry_run)?;
        for hook in &opts.hooks {
            match hook.trim().to_ascii_lowercase().as_str() {
                "claude" => {
                    if install_claude_hook(&repo_root, opts.dry_run, &mut warnings)? {
                        hooks_installed.push("claude".to_string());
                    }
                }
                "codex" => {
                    if install_codex_hook(&repo_root, opts.dry_run, &mut warnings)? {
                        hooks_installed.push("codex".to_string());
                    }
                }
                "cursor" => {
                    if install_cursor_hook(&repo_root, opts.dry_run)? {
                        hooks_installed.push("cursor".to_string());
                    }
                }
                other if !other.is_empty() => {
                    warnings.push(format!("unknown hook target ignored: {other}"));
                }
                _ => {}
            }
        }
        (a, c)
    };

    Ok(BridgeInitReport {
        repo_root: repo_root.to_string_lossy().to_string(),
        agents_md_action,
        claude_md_action,
        hooks_installed,
        hooks_removed,
        warnings,
    })
}

fn backup_file_if_needed(path: &Path, dry_run: bool) -> Result<()> {
    if dry_run || !path.exists() {
        return Ok(());
    }
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("config");
    let backup_path = path.with_file_name(format!("{file_name}{}", BrandConfig::BACKUP_SUFFIX));
    let raw = fs::read(path)?;
    atomic_write_bytes(&backup_path, &raw)
}

fn install_agents_md(repo_root: &Path, dry_run: bool) -> Result<AgentsMdAction> {
    let path = repo_root.join("AGENTS.md");
    let block = render_managed_agents_block();

    if !path.exists() {
        if !dry_run {
            let content = format!("{block}\n");
            atomic_write_bytes(&path, content.as_bytes())?;
        }
        return Ok(AgentsMdAction::Created);
    }

    let existing = fs::read_to_string(&path)?;
    let eol = detect_default_eol(&existing);
    let block_eol = if eol == "\r\n" {
        block.replace('\n', "\r\n")
    } else {
        block
    };

    if let (Some(start_pos), Some(end_rel)) = (
        existing.find(BrandConfig::AGENTS_BLOCK_START),
        existing.find(BrandConfig::AGENTS_BLOCK_END),
    ) {
        if end_rel >= start_pos {
            let end_pos = end_rel + BrandConfig::AGENTS_BLOCK_END.len();
            if existing[start_pos..end_pos] == block_eol {
                return Ok(AgentsMdAction::Unchanged);
            }
            let mut updated = String::with_capacity(existing.len() + block_eol.len());
            updated.push_str(&existing[..start_pos]);
            updated.push_str(&block_eol);
            updated.push_str(&existing[end_pos..]);
            if !dry_run {
                atomic_write_bytes(&path, updated.as_bytes())?;
            }
            return Ok(AgentsMdAction::Updated);
        }
    }

    // Append managed block after two newlines, preserving 100% of original bytes
    let mut updated = existing;
    if !updated.ends_with('\n') && !updated.ends_with('\r') {
        updated.push_str(eol);
    }
    if !updated.ends_with(&format!("{eol}{eol}")) {
        updated.push_str(eol);
    }
    updated.push_str(&block_eol);
    updated.push_str(eol);

    if !dry_run {
        atomic_write_bytes(&path, updated.as_bytes())?;
    }
    Ok(AgentsMdAction::Updated)
}

fn uninstall_agents_md(repo_root: &Path, dry_run: bool) -> Result<AgentsMdAction> {
    let path = repo_root.join("AGENTS.md");
    if !path.exists() {
        return Ok(AgentsMdAction::Unchanged);
    }
    let existing = fs::read_to_string(&path)?;
    let (Some(start_pos), Some(end_rel)) = (
        existing.find(BrandConfig::AGENTS_BLOCK_START),
        existing.find(BrandConfig::AGENTS_BLOCK_END),
    ) else {
        return Ok(AgentsMdAction::Unchanged);
    };
    if end_rel < start_pos {
        return Ok(AgentsMdAction::Unchanged);
    }

    let mut end_pos = end_rel + BrandConfig::AGENTS_BLOCK_END.len();
    // Consume trailing single newline after end marker
    if existing[end_pos..].starts_with("\r\n") {
        end_pos += 2;
    } else if existing[end_pos..].starts_with('\n') {
        end_pos += 1;
    }

    let before = existing[..start_pos].trim_end_matches(['\r', '\n']);
    let after = existing[end_pos..].trim_start_matches(['\r', '\n']);
    let eol = detect_default_eol(&existing);

    let remaining = match (before.is_empty(), after.is_empty()) {
        (true, true) => String::new(),
        (false, true) => format!("{before}{eol}"),
        (true, false) => after.to_string(),
        (false, false) => format!("{before}{eol}{eol}{after}"),
    };

    if !dry_run {
        if remaining.trim().is_empty() {
            fs::remove_file(&path)?;
        } else {
            atomic_write_bytes(&path, remaining.as_bytes())?;
        }
    }
    Ok(AgentsMdAction::Removed)
}

fn has_agents_import_outside_fences(content: &str) -> bool {
    find_agents_import_line_index(content).is_some()
}

fn find_agents_import_line_index(content: &str) -> Option<usize> {
    let lines = split_raw_lines(content);
    let mut fence: Option<(char, usize)> = None;
    let mut in_frontmatter = false;

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.text.trim_start_matches('\u{feff}').trim();
        if idx == 0 && trimmed == "---" {
            in_frontmatter = true;
            continue;
        }
        if in_frontmatter {
            if trimmed == "---" || trimmed == "..." {
                in_frontmatter = false;
            }
            continue;
        }
        if let Some((fch, flen)) = fence {
            let count = trimmed.chars().take_while(|&c| c == fch).count();
            if count >= flen && trimmed[count..].trim().is_empty() {
                fence = None;
            }
            continue;
        } else if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fch = trimmed.chars().next().unwrap_or('`');
            let flen = trimmed.chars().take_while(|&c| c == fch).count();
            if flen >= 3 {
                fence = Some((fch, flen));
                continue;
            }
        }
        if trimmed == "@AGENTS.md" || trimmed == "@./AGENTS.md" {
            return Some(idx);
        }
    }
    None
}

fn install_claude_md_import(repo_root: &Path, dry_run: bool) -> Result<ClaudeMdAction> {
    let path = repo_root.join("CLAUDE.md");
    if !path.exists() {
        // Branch A: Do NOT create CLAUDE.md when absent (Claude Code natively reads AGENTS.md)
        return Ok(ClaudeMdAction::NotNeeded);
    }

    let existing = fs::read_to_string(&path)?;
    if has_agents_import_outside_fences(&existing) {
        return Ok(ClaudeMdAction::AlreadyImported);
    }

    // Backup original CLAUDE.md before any mutation
    backup_file_if_needed(&path, dry_run)?;

    let eol = detect_default_eol(&existing);
    let lines = split_raw_lines(&existing);

    // Check for YAML Frontmatter on line 0
    let insert_offset = if let Some(first) = lines.first() {
        if first.text.trim_start_matches('\u{feff}').trim() == "---" {
            lines
                .iter()
                .skip(1)
                .find(|l| {
                    let t = l.text.trim();
                    t == "---" || t == "..."
                })
                .map(|closing| closing.byte_end_with_eol)
                .unwrap_or(0)
        } else {
            0
        }
    } else {
        0
    };

    let mut updated = String::with_capacity(existing.len() + 16);
    updated.push_str(&existing[..insert_offset]);
    updated.push_str("@AGENTS.md");
    updated.push_str(eol);
    updated.push_str(eol);
    updated.push_str(&existing[insert_offset..]);

    if !dry_run {
        atomic_write_bytes(&path, updated.as_bytes())?;
    }
    Ok(ClaudeMdAction::PrependedImport)
}

fn uninstall_claude_md_import(repo_root: &Path, dry_run: bool) -> Result<ClaudeMdAction> {
    let path = repo_root.join("CLAUDE.md");
    if !path.exists() {
        return Ok(ClaudeMdAction::NotNeeded);
    }

    let existing = fs::read_to_string(&path)?;
    let Some(import_idx) = find_agents_import_line_index(&existing) else {
        return Ok(ClaudeMdAction::NotNeeded);
    };

    backup_file_if_needed(&path, dry_run)?;

    let lines = split_raw_lines(&existing);
    let start_byte = lines[import_idx].byte_start;
    let mut end_byte = lines[import_idx].byte_end_with_eol;
    // Also remove one blank separator line directly following @AGENTS.md if present
    if let Some(next_line) = lines.get(import_idx + 1) {
        if next_line.text.trim().is_empty() {
            end_byte = next_line.byte_end_with_eol;
        }
    }

    let mut updated = String::with_capacity(existing.len());
    updated.push_str(&existing[..start_byte]);
    updated.push_str(&existing[end_byte..]);

    if !dry_run {
        atomic_write_bytes(&path, updated.as_bytes())?;
    }
    Ok(ClaudeMdAction::RemovedImport)
}

fn claude_stop_hook_command() -> String {
    let cli = BrandConfig::CLI_BIN_NAME;
    format!(
        "command -v {cli} >/dev/null 2>&1 && {cli} list --status doing --json >/dev/null 2>&1 || true"
    )
}

fn install_claude_hook(
    repo_root: &Path,
    dry_run: bool,
    warnings: &mut Vec<String>,
) -> Result<bool> {
    let path = repo_root.join(".claude").join("settings.local.json");
    let cmd_str = claude_stop_hook_command();

    let mut root: Value = if path.exists() {
        let raw = fs::read_to_string(&path)?;
        match serde_json::from_str::<Value>(&raw) {
            Ok(v) if v.is_object() => v,
            Ok(_) | Err(_) => {
                warnings.push(format!(
                    "skipped {}: existing JSON is invalid or not an object",
                    path.display()
                ));
                return Ok(false);
            }
        }
    } else {
        json!({})
    };

    let already_present = root
        .get("hooks")
        .and_then(|h| h.get("Stop"))
        .and_then(|s| s.as_array())
        .is_some_and(|arr| {
            arr.iter().any(|entry| {
                entry
                    .get("hooks")
                    .and_then(|inner| inner.as_array())
                    .is_some_and(|inner| {
                        inner.iter().any(|h| {
                            h.get("command")
                                .and_then(|c| c.as_str())
                                .is_some_and(|c| c == cmd_str)
                        })
                    })
            })
        });

    if already_present {
        return Ok(false);
    }

    backup_file_if_needed(&path, dry_run)?;

    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| SidecarError::Internal("expected JSON object".to_string()))?;
    let hooks_val = root_obj.entry("hooks").or_insert_with(|| json!({}));
    if !hooks_val.is_object() {
        warnings.push(format!(
            "skipped {}: 'hooks' field is not a JSON object",
            path.display()
        ));
        return Ok(false);
    }
    let hooks_obj = hooks_val
        .as_object_mut()
        .ok_or_else(|| SidecarError::Internal("expected hooks object".to_string()))?;
    let stop_val = hooks_obj.entry("Stop").or_insert_with(|| json!([]));
    if !stop_val.is_array() {
        warnings.push(format!(
            "skipped {}: 'hooks.Stop' field is not a JSON array",
            path.display()
        ));
        return Ok(false);
    }
    if let Some(stop_arr) = stop_val.as_array_mut() {
        stop_arr.push(json!({
            "hooks": [
                {
                    "type": "command",
                    "command": cmd_str,
                    "timeout": 3
                }
            ]
        }));
    }

    if !dry_run {
        let pretty = serde_json::to_string_pretty(&root)?;
        atomic_write_bytes(&path, format!("{pretty}\n").as_bytes())?;
    }
    Ok(true)
}

fn uninstall_claude_hook(
    repo_root: &Path,
    dry_run: bool,
    warnings: &mut Vec<String>,
) -> Result<bool> {
    let path = repo_root.join(".claude").join("settings.local.json");
    if !path.exists() {
        return Ok(false);
    }
    let raw = fs::read_to_string(&path)?;
    let mut root = match serde_json::from_str::<Value>(&raw) {
        Ok(v) if v.is_object() => v,
        _ => {
            warnings.push(format!("skipped {}: invalid JSON", path.display()));
            return Ok(false);
        }
    };
    let cmd_str = claude_stop_hook_command();
    let mut removed = false;

    if let Some(stop_arr) = root
        .get_mut("hooks")
        .and_then(|h| h.get_mut("Stop"))
        .and_then(|s| s.as_array_mut())
    {
        let before = stop_arr.len();
        stop_arr.retain(|entry| {
            !entry
                .get("hooks")
                .and_then(|inner| inner.as_array())
                .is_some_and(|inner| {
                    inner.iter().any(|h| {
                        h.get("command")
                            .and_then(|c| c.as_str())
                            .is_some_and(|c| c == cmd_str)
                    })
                })
        });
        removed = stop_arr.len() != before;
    }

    if removed && !dry_run {
        backup_file_if_needed(&path, false)?;
        let pretty = serde_json::to_string_pretty(&root)?;
        atomic_write_bytes(&path, format!("{pretty}\n").as_bytes())?;
    }
    Ok(removed)
}

fn codex_marker() -> String {
    format!("# managed-by:{}", BrandConfig::APP_IDENTIFIER)
}

fn install_codex_hook(repo_root: &Path, dry_run: bool, warnings: &mut Vec<String>) -> Result<bool> {
    let path = repo_root.join(".codex").join("config.toml");
    let marker = codex_marker();
    let cli = BrandConfig::CLI_BIN_NAME;
    let snippet =
        format!("{marker}\nnotify = [\"{cli}\", \"list\", \"--status\", \"doing\", \"--json\"]\n");

    if path.exists() {
        let existing = fs::read_to_string(&path)?;
        if existing.contains(&marker) {
            return Ok(false);
        }
        let has_existing_notify = existing.lines().any(|l| {
            let t = l.trim_start();
            !t.starts_with('#') && t.starts_with("notify") && t.contains('=')
        });
        if has_existing_notify {
            warnings.push(format!(
                "skipped {}: existing 'notify' key detected; please merge manually",
                path.display()
            ));
            return Ok(false);
        }
        backup_file_if_needed(&path, dry_run)?;
        let mut updated = existing;
        if !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push('\n');
        updated.push_str(&snippet);
        if !dry_run {
            atomic_write_bytes(&path, updated.as_bytes())?;
        }
        return Ok(true);
    }

    if !dry_run {
        atomic_write_bytes(&path, snippet.as_bytes())?;
    }
    Ok(true)
}

fn uninstall_codex_hook(repo_root: &Path, dry_run: bool) -> Result<bool> {
    let path = repo_root.join(".codex").join("config.toml");
    if !path.exists() {
        return Ok(false);
    }
    let existing = fs::read_to_string(&path)?;
    let marker = codex_marker();
    if !existing.contains(&marker) {
        return Ok(false);
    }
    let mut out_lines: Vec<&str> = Vec::new();
    let lines: Vec<&str> = existing.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim() == marker {
            i += 2; // skip marker and notify line
            continue;
        }
        out_lines.push(lines[i]);
        i += 1;
    }
    if !dry_run {
        backup_file_if_needed(&path, false)?;
        let rebuilt = format!("{}\n", out_lines.join("\n").trim());
        atomic_write_bytes(&path, rebuilt.as_bytes())?;
    }
    Ok(true)
}

fn cursor_rule_path(repo_root: &Path) -> PathBuf {
    let name = format!(
        "{}-{}.mdc",
        BrandConfig::APP_DISPLAY_NAME.to_ascii_lowercase(),
        BrandConfig::CLI_BIN_NAME
    );
    repo_root.join(".cursor").join("rules").join(name)
}

fn install_cursor_hook(repo_root: &Path, dry_run: bool) -> Result<bool> {
    let path = cursor_rule_path(repo_root);
    let app = BrandConfig::APP_DISPLAY_NAME;
    let cli = BrandConfig::CLI_BIN_NAME;
    let content = format!(
        "---\ndescription: {app} local Todo board sync via {cli} CLI\nalwaysApply: true\n---\n\n{}\n",
        render_managed_agents_block()
    );
    if path.exists() && fs::read_to_string(&path).ok().as_deref() == Some(content.as_str()) {
        return Ok(false);
    }
    if !dry_run {
        atomic_write_bytes(&path, content.as_bytes())?;
    }
    Ok(true)
}

fn uninstall_cursor_hook(repo_root: &Path, dry_run: bool) -> Result<bool> {
    let path = cursor_rule_path(repo_root);
    if !path.exists() {
        return Ok(false);
    }
    if !dry_run {
        fs::remove_file(&path)?;
    }
    Ok(true)
}
