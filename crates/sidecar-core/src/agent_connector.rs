//! Zero-friction official protocol connector for local coding agents
//! (Claude Code, Codex CLI, Cursor, Antigravity, DSH, OpenCode).
//!
//! All existing JSON files are backed up to `<file>.sidecar.bak` before modification and
//! written atomically via temp-file + rename so user configurations are never corrupted.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::markdown_patch::atomic_write_bytes;
use crate::{
    AgentConnectionStatus, AgentKind, BrandConfig, EnvSelfCheckReport, Result, SidecarError,
};

/// Hard timeout when invoking official agent CLIs (`claude mcp ...` / `codex mcp ...`).
const CLI_MCP_TIMEOUT: Duration = Duration::from_secs(10);

/// MCP server key registered in every agent's global config.
fn mcp_server_key() -> String {
    BrandConfig::APP_DISPLAY_NAME.to_ascii_lowercase()
}

/// Detect installation and MCP/Hooks connection status for all supported agents.
pub fn detect_all_agents(
    env_report: &EnvSelfCheckReport,
    home_dir: &Path,
) -> Vec<AgentConnectionStatus> {
    [
        AgentKind::ClaudeCode,
        AgentKind::Codex,
        AgentKind::Cursor,
        AgentKind::Antigravity,
        AgentKind::Dsh,
        AgentKind::OpenCode,
    ]
    .into_iter()
    .map(|agent| detect_agent(agent, env_report, home_dir))
    .collect()
}

/// Detect installation and connection status for a single agent.
pub fn detect_agent(
    agent: AgentKind,
    env_report: &EnvSelfCheckReport,
    home_dir: &Path,
) -> AgentConnectionStatus {
    match agent {
        AgentKind::ClaudeCode => detect_claude(env_report, home_dir),
        AgentKind::Codex => detect_codex(env_report, home_dir),
        AgentKind::Cursor => detect_cursor(env_report, home_dir),
        AgentKind::Antigravity => detect_antigravity(env_report, home_dir),
        AgentKind::Dsh => detect_dsh(env_report, home_dir),
        AgentKind::OpenCode => detect_opencode(env_report, home_dir),
    }
}

/// Authorize and connect an agent via official MCP + global Hooks protocols.
pub fn connect_agent(
    agent: AgentKind,
    tb_binary_path: &Path,
    env_report: &EnvSelfCheckReport,
    home_dir: &Path,
) -> Result<AgentConnectionStatus> {
    let tb_abs =
        dunce::canonicalize(tb_binary_path).unwrap_or_else(|_| tb_binary_path.to_path_buf());
    let tb_str = tb_abs.to_string_lossy().into_owned();

    match agent {
        AgentKind::ClaudeCode => connect_claude(&tb_str, env_report, home_dir)?,
        AgentKind::Codex => connect_codex(&tb_str, env_report, home_dir)?,
        AgentKind::Cursor => connect_cursor(&tb_str, home_dir)?,
        AgentKind::Antigravity => connect_antigravity(&tb_str, home_dir)?,
        AgentKind::Dsh => connect_dsh(&tb_str, home_dir)?,
        AgentKind::OpenCode => connect_opencode(&tb_str, home_dir)?,
    }

    Ok(detect_agent(agent, env_report, home_dir))
}

/// Cleanly disconnect an agent, removing only Sidecar-managed MCP & Hook entries.
pub fn disconnect_agent(
    agent: AgentKind,
    env_report: &EnvSelfCheckReport,
    home_dir: &Path,
) -> Result<AgentConnectionStatus> {
    match agent {
        AgentKind::ClaudeCode => disconnect_claude(env_report, home_dir)?,
        AgentKind::Codex => disconnect_codex(env_report, home_dir)?,
        AgentKind::Cursor => disconnect_cursor(home_dir)?,
        AgentKind::Antigravity => disconnect_antigravity(home_dir)?,
        AgentKind::Dsh => disconnect_dsh(home_dir)?,
        AgentKind::OpenCode => disconnect_opencode(home_dir)?,
    }

    Ok(detect_agent(agent, env_report, home_dir))
}

// ---------------------------------------------------------------------------
// Per-Agent Detection
// ---------------------------------------------------------------------------

fn find_cli_in_report(env_report: &EnvSelfCheckReport, names: &[&str]) -> Option<String> {
    env_report
        .detected_agents
        .iter()
        .find(|t| names.iter().any(|n| t.name.eq_ignore_ascii_case(n)))
        .map(|t| t.path.clone())
}

fn detect_claude(env_report: &EnvSelfCheckReport, home_dir: &Path) -> AgentConnectionStatus {
    let cli_path = find_cli_in_report(env_report, &["claude"]);
    let installed = cli_path.is_some() || home_dir.join(".claude").exists();
    let mcp_connected = json_has_mcp_server(&home_dir.join(".claude.json"));
    let hooks_connected = claude_like_hooks_connected(
        &home_dir.join(".claude").join("settings.json"),
        AgentKind::ClaudeCode,
    );
    let status_detail = build_status_detail(installed, mcp_connected, hooks_connected, true);

    AgentConnectionStatus {
        agent: AgentKind::ClaudeCode,
        installed,
        cli_path,
        mcp_connected,
        hooks_connected,
        status_detail,
    }
}

fn detect_codex(env_report: &EnvSelfCheckReport, home_dir: &Path) -> AgentConnectionStatus {
    let cli_path = find_cli_in_report(env_report, &["codex"]);
    let installed = cli_path.is_some() || home_dir.join(".codex").exists();
    let mcp_connected = codex_toml_has_mcp_server(&home_dir.join(".codex").join("config.toml"));
    let hooks_connected = claude_like_hooks_connected(
        &home_dir.join(".codex").join("hooks.json"),
        AgentKind::Codex,
    );
    let status_detail = build_status_detail(installed, mcp_connected, hooks_connected, true);

    AgentConnectionStatus {
        agent: AgentKind::Codex,
        installed,
        cli_path,
        mcp_connected,
        hooks_connected,
        status_detail,
    }
}

fn detect_cursor(env_report: &EnvSelfCheckReport, home_dir: &Path) -> AgentConnectionStatus {
    let cli_path = find_cli_in_report(env_report, &["cursor"]);
    let installed = cli_path.is_some()
        || home_dir.join(".cursor").exists()
        || desktop_app_installed("Cursor", home_dir);
    let mcp_connected = json_has_mcp_server(&home_dir.join(".cursor").join("mcp.json"));
    let hooks_connected = cursor_hooks_connected(&home_dir.join(".cursor").join("hooks.json"));
    let status_detail = build_status_detail(installed, mcp_connected, hooks_connected, true);

    AgentConnectionStatus {
        agent: AgentKind::Cursor,
        installed,
        cli_path,
        mcp_connected,
        hooks_connected,
        status_detail,
    }
}

fn detect_antigravity(env_report: &EnvSelfCheckReport, home_dir: &Path) -> AgentConnectionStatus {
    let cli_path = find_cli_in_report(env_report, &["antigravity", "agy"]);
    let agy_dir = home_dir.join(".gemini").join("antigravity");
    let installed =
        cli_path.is_some() || agy_dir.exists() || desktop_app_installed("Antigravity", home_dir);
    let mcp_connected = json_has_mcp_server(&agy_dir.join("mcp_config.json"));
    let hooks_connected = false;
    let status_detail = build_status_detail(installed, mcp_connected, hooks_connected, false);

    AgentConnectionStatus {
        agent: AgentKind::Antigravity,
        installed,
        cli_path,
        mcp_connected,
        hooks_connected,
        status_detail,
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn is_real_user_home(home_dir: &Path) -> bool {
    dirs::home_dir().is_some_and(|real| real == home_dir)
}

#[cfg(target_os = "macos")]
fn desktop_app_installed(app_name: &str, home_dir: &Path) -> bool {
    if !is_real_user_home(home_dir) {
        return false;
    }
    Path::new("/Applications")
        .join(format!("{app_name}.app"))
        .exists()
        || home_dir
            .join("Applications")
            .join(format!("{app_name}.app"))
            .exists()
}

#[cfg(target_os = "windows")]
fn desktop_app_installed(app_name: &str, home_dir: &Path) -> bool {
    if !is_real_user_home(home_dir) {
        return false;
    }
    let local_appdata = std::env::var_os("LOCALAPPDATA")
        .map_or_else(|| home_dir.join("AppData").join("Local"), PathBuf::from);
    let programs = local_appdata.join("Programs");
    let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
    windows_desktop_app_installed_in_roots(app_name, &programs, program_files.as_deref())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn desktop_app_installed(_app_name: &str, _home_dir: &Path) -> bool {
    false
}

/// Pure testable Windows desktop app detector checking `%LOCALAPPDATA%\Programs` and `%ProgramFiles%`.
pub fn windows_desktop_app_installed_in_roots(
    app_name: &str,
    local_programs_dir: &Path,
    program_files_dir: Option<&Path>,
) -> bool {
    let candidates: &[&str] = match app_name {
        "Cursor" => &[r"cursor\Cursor.exe", r"cursor\resources\app\bin\cursor.cmd"],
        "Antigravity" => &[
            r"Antigravity\Antigravity.exe",
            r"Antigravity\bin\antigravity.cmd",
        ],
        "DeepSeek Harness" => &[
            r"DeepSeek Harness\DeepSeek Harness.exe",
            r"DeepSeek Harness",
            r"dsh\dsh.exe",
        ],
        "OpenCode" => &[
            r"OpenCode\OpenCode.exe",
            r"OpenCode",
            r"opencode\opencode.exe",
        ],
        _ => &[],
    };

    for rel in candidates {
        let rel_path: PathBuf = rel.split('\\').collect();
        if local_programs_dir.join(&rel_path).exists() {
            return true;
        }
        if let Some(pf) = program_files_dir {
            if pf.join(&rel_path).exists() {
                return true;
            }
        }
    }
    false
}

fn resolve_dsh_patch_path(home_dir: &Path) -> PathBuf {
    let desktop = home_dir
        .join(".dsh")
        .join("profiles")
        .join("desktop")
        .join("cordis.patch.yml");
    if desktop.exists() || desktop.parent().is_some_and(|p| p.exists()) {
        return desktop;
    }
    let web = home_dir
        .join(".dsh")
        .join("profiles")
        .join("web")
        .join("cordis.patch.yml");
    if web.exists() || web.parent().is_some_and(|p| p.exists()) {
        return web;
    }
    desktop
}

fn detect_dsh(env_report: &EnvSelfCheckReport, home_dir: &Path) -> AgentConnectionStatus {
    let cli_path = find_cli_in_report(env_report, &["dsh"]);
    let dsh_dir = home_dir.join(".dsh");
    let installed = cli_path.is_some()
        || dsh_dir.exists()
        || desktop_app_installed("DeepSeek Harness", home_dir);
    let patch_path = resolve_dsh_patch_path(home_dir);
    let mcp_connected = dsh_patch_has_mcp_server(&patch_path);
    let hooks_connected = false;
    let status_detail = build_status_detail(installed, mcp_connected, hooks_connected, false);

    AgentConnectionStatus {
        agent: AgentKind::Dsh,
        installed,
        cli_path,
        mcp_connected,
        hooks_connected,
        status_detail,
    }
}

fn detect_opencode(env_report: &EnvSelfCheckReport, home_dir: &Path) -> AgentConnectionStatus {
    let cli_path = find_cli_in_report(env_report, &["opencode"]).or_else(|| {
        let bin_dir = home_dir.join(".opencode").join("bin");
        crate::env_resolver::find_executable_in_paths("opencode", &[bin_dir])
            .map(|p| p.to_string_lossy().into_owned())
    });
    let config_dir = home_dir.join(".config").join("opencode");
    let data_dir_exists = crate::opencode_data_dirs(home_dir)
        .into_iter()
        .any(|d| d.exists());
    let installed = cli_path.is_some()
        || config_dir.exists()
        || data_dir_exists
        || desktop_app_installed("OpenCode", home_dir);
    let mcp_connected = opencode_json_has_mcp_server(&config_dir.join("opencode.json"));
    let hooks_connected = false;
    let status_detail = build_status_detail(installed, mcp_connected, hooks_connected, false);

    AgentConnectionStatus {
        agent: AgentKind::OpenCode,
        installed,
        cli_path,
        mcp_connected,
        hooks_connected,
        status_detail,
    }
}

fn build_status_detail(
    installed: bool,
    mcp_connected: bool,
    hooks_connected: bool,
    supports_hooks: bool,
) -> String {
    if !installed {
        return "Not detected on this machine".to_string();
    }
    match (mcp_connected, hooks_connected, supports_hooks) {
        (true, true, true) => "Connected via official MCP + global Hooks".to_string(),
        (true, false, false) => "Connected via official MCP".to_string(),
        (true, false, true) => "MCP connected (Hooks not yet enabled)".to_string(),
        (false, true, true) => "Hooks connected (MCP not yet registered)".to_string(),
        (false, false, _) => "Installed, ready to connect".to_string(),
        (false, true, false) => "Connected".to_string(),
        (true, true, false) => "Connected via official MCP".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Per-Agent Connect & Disconnect
// ---------------------------------------------------------------------------

fn connect_claude(
    tb_abs_path: &str,
    env_report: &EnvSelfCheckReport,
    home_dir: &Path,
) -> Result<()> {
    let key = mcp_server_key();
    if let Some(cli) = find_cli_in_report(env_report, &["claude"]) {
        // Idempotent: remove stale entry if present, then add via official CLI.
        let _ = run_cli_with_timeout(
            Path::new(&cli),
            &["mcp", "remove", "-s", "user", &key],
            home_dir,
            CLI_MCP_TIMEOUT,
        );
        let status = run_cli_with_timeout(
            Path::new(&cli),
            &["mcp", "add", "-s", "user", &key, "--", tb_abs_path, "mcp"],
            home_dir,
            CLI_MCP_TIMEOUT,
        )?;
        if !status.success {
            return Err(SidecarError::Internal(format!(
                "claude mcp add failed: {}",
                status.stderr.trim()
            )));
        }
    } else {
        // Fallback when ~/.claude exists without CLI in PATH (or in isolated tests).
        merge_mcp_server_json(&home_dir.join(".claude.json"), tb_abs_path)?;
    }

    let settings_path = home_dir.join(".claude").join("settings.json");
    merge_claude_like_hooks(&settings_path, tb_abs_path, AgentKind::ClaudeCode)
}

fn disconnect_claude(env_report: &EnvSelfCheckReport, home_dir: &Path) -> Result<()> {
    let key = mcp_server_key();
    if let Some(cli) = find_cli_in_report(env_report, &["claude"]) {
        let _ = run_cli_with_timeout(
            Path::new(&cli),
            &["mcp", "remove", "-s", "user", &key],
            home_dir,
            CLI_MCP_TIMEOUT,
        );
    }
    // Ensure ~/.claude.json is clean even if CLI was unavailable or skipped removal.
    let claude_json = home_dir.join(".claude.json");
    if json_has_mcp_server(&claude_json) {
        remove_mcp_server_json(&claude_json)?;
    }

    let settings_path = home_dir.join(".claude").join("settings.json");
    remove_claude_like_hooks(&settings_path, AgentKind::ClaudeCode)
}

fn connect_codex(
    tb_abs_path: &str,
    env_report: &EnvSelfCheckReport,
    home_dir: &Path,
) -> Result<()> {
    let key = mcp_server_key();
    if let Some(cli) = find_cli_in_report(env_report, &["codex"]) {
        let _ = run_cli_with_timeout(
            Path::new(&cli),
            &["mcp", "remove", &key],
            home_dir,
            CLI_MCP_TIMEOUT,
        );
        let status = run_cli_with_timeout(
            Path::new(&cli),
            &["mcp", "add", &key, "--", tb_abs_path, "mcp"],
            home_dir,
            CLI_MCP_TIMEOUT,
        )?;
        if !status.success {
            return Err(SidecarError::Internal(format!(
                "codex mcp add failed: {}",
                status.stderr.trim()
            )));
        }
    }

    let hooks_path = home_dir.join(".codex").join("hooks.json");
    merge_claude_like_hooks(&hooks_path, tb_abs_path, AgentKind::Codex)
}

fn disconnect_codex(env_report: &EnvSelfCheckReport, home_dir: &Path) -> Result<()> {
    let key = mcp_server_key();
    if let Some(cli) = find_cli_in_report(env_report, &["codex"]) {
        let _ = run_cli_with_timeout(
            Path::new(&cli),
            &["mcp", "remove", &key],
            home_dir,
            CLI_MCP_TIMEOUT,
        );
    }

    let hooks_path = home_dir.join(".codex").join("hooks.json");
    remove_claude_like_hooks(&hooks_path, AgentKind::Codex)
}

fn connect_cursor(tb_abs_path: &str, home_dir: &Path) -> Result<()> {
    let mcp_path = home_dir.join(".cursor").join("mcp.json");
    merge_mcp_server_json(&mcp_path, tb_abs_path)?;

    let hooks_path = home_dir.join(".cursor").join("hooks.json");
    merge_cursor_hooks(&hooks_path, tb_abs_path)
}

fn disconnect_cursor(home_dir: &Path) -> Result<()> {
    let mcp_path = home_dir.join(".cursor").join("mcp.json");
    remove_mcp_server_json(&mcp_path)?;

    let hooks_path = home_dir.join(".cursor").join("hooks.json");
    remove_cursor_hooks(&hooks_path)
}

fn connect_antigravity(tb_abs_path: &str, home_dir: &Path) -> Result<()> {
    let mcp_path = home_dir
        .join(".gemini")
        .join("antigravity")
        .join("mcp_config.json");
    merge_mcp_server_json(&mcp_path, tb_abs_path)
}

fn disconnect_antigravity(home_dir: &Path) -> Result<()> {
    let mcp_path = home_dir
        .join(".gemini")
        .join("antigravity")
        .join("mcp_config.json");
    remove_mcp_server_json(&mcp_path)
}

const DSH_MCP_BEGIN_MARKER: &str = "# BEGIN PINGTODO MCP";
const DSH_MCP_END_MARKER: &str = "# END PINGTODO MCP";

fn dsh_patch_has_mcp_server(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let key = mcp_server_key();
    let expected_id = format!("id: mcp-{key}");
    let expected_server = format!("serverName: {key}");
    raw.contains(DSH_MCP_BEGIN_MARKER)
        || (raw.contains(&expected_id) && raw.contains(&expected_server))
}

fn yaml_double_quote(raw: &str) -> String {
    let escaped = raw.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn strip_dsh_managed_block(raw: &str) -> String {
    let mut out = Vec::new();
    let mut skipping = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == DSH_MCP_BEGIN_MARKER {
            skipping = true;
            continue;
        }
        if skipping {
            if trimmed == DSH_MCP_END_MARKER {
                skipping = false;
            }
            continue;
        }
        out.push(line);
    }
    // Trim trailing blank lines cleanly while preserving original content.
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    if out.is_empty() {
        String::new()
    } else {
        format!("{}\n", out.join("\n"))
    }
}

fn connect_dsh(tb_abs_path: &str, home_dir: &Path) -> Result<()> {
    let patch_path = resolve_dsh_patch_path(home_dir);
    let existing = fs::read_to_string(&patch_path).unwrap_or_default();
    let cleaned = strip_dsh_managed_block(&existing);
    let key = mcp_server_key();
    let block = format!(
        "{DSH_MCP_BEGIN_MARKER}\n\
- insert:\n\
    - id: mcp-{key}\n\
      name: \"@deepseek-ai/dsh-mcp-client\"\n\
      config:\n\
        serverName: {key}\n\
        transport: stdio\n\
        command: {}\n\
        args:\n\
          - \"mcp\"\n\
{DSH_MCP_END_MARKER}\n",
        yaml_double_quote(tb_abs_path)
    );

    let next = if cleaned.trim().is_empty() || cleaned.trim() == "[]" {
        block
    } else {
        format!("{cleaned}\n{block}")
    };

    backup_file_if_exists(&patch_path)?;
    atomic_write_bytes(&patch_path, next.as_bytes())
}

fn disconnect_dsh(home_dir: &Path) -> Result<()> {
    let patch_path = resolve_dsh_patch_path(home_dir);
    if !patch_path.exists() {
        return Ok(());
    }
    let existing = fs::read_to_string(&patch_path)?;
    if !existing.contains(DSH_MCP_BEGIN_MARKER) {
        return Ok(());
    }
    let cleaned = strip_dsh_managed_block(&existing);
    let next = if cleaned.trim().is_empty() {
        "[]\n".to_string()
    } else {
        cleaned
    };
    backup_file_if_exists(&patch_path)?;
    atomic_write_bytes(&patch_path, next.as_bytes())
}

fn opencode_json_has_mcp_server(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    let key = mcp_server_key();
    let Some(mcp_obj) = val.get("mcp").and_then(|v| v.as_object()) else {
        return false;
    };
    if mcp_obj.contains_key(&key) {
        return true;
    }
    mcp_obj
        .get("servers")
        .and_then(|v| v.as_object())
        .is_some_and(|servers| servers.contains_key(&key))
}

fn connect_opencode(tb_abs_path: &str, home_dir: &Path) -> Result<()> {
    let config_path = home_dir
        .join(".config")
        .join("opencode")
        .join("opencode.json");
    let mut root = read_json_object_or_empty(&config_path)?;
    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| SidecarError::Internal("expected JSON object".to_string()))?;

    let mcp_val = root_obj
        .entry("mcp")
        .or_insert_with(|| Value::Object(Map::new()));
    if !mcp_val.is_object() {
        return Err(SidecarError::InvalidArgs(format!(
            "'mcp' in {} is not a JSON object",
            config_path.display()
        )));
    }
    let mcp_obj = mcp_val
        .as_object_mut()
        .ok_or_else(|| SidecarError::Internal("expected mcp object".to_string()))?;

    let key = mcp_server_key();
    if let Some(servers_obj) = mcp_obj.get_mut("servers").and_then(|v| v.as_object_mut()) {
        servers_obj.insert(
            key.clone(),
            json!({
                "type": "local",
                "command": [tb_abs_path, "mcp"]
            }),
        );
        mcp_obj.remove(&key);
    } else {
        mcp_obj.insert(
            key,
            json!({
                "type": "local",
                "command": [tb_abs_path, "mcp"],
                "enabled": true
            }),
        );
    }

    write_json_atomic_with_backup(&config_path, &root)
}

fn disconnect_opencode(home_dir: &Path) -> Result<()> {
    let config_path = home_dir
        .join(".config")
        .join("opencode")
        .join("opencode.json");
    if !config_path.exists() {
        return Ok(());
    }
    let mut root = read_json_object_or_empty(&config_path)?;
    let key = mcp_server_key();
    let mut removed = false;
    if let Some(mcp_obj) = root.get_mut("mcp").and_then(|v| v.as_object_mut()) {
        if mcp_obj.remove(&key).is_some() {
            removed = true;
        }
        if let Some(servers_obj) = mcp_obj.get_mut("servers").and_then(|v| v.as_object_mut()) {
            if servers_obj.remove(&key).is_some() {
                removed = true;
            }
        }
    }
    if removed {
        write_json_atomic_with_backup(&config_path, &root)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// JSON & TOML Inspection / Atomic Merge Helpers
// ---------------------------------------------------------------------------

fn backup_file_if_exists(path: &Path) -> Result<()> {
    if !path.exists() {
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

fn read_json_object_or_empty(path: &Path) -> Result<Value> {
    if !path.exists() {
        return Ok(json!({}));
    }
    let raw = fs::read_to_string(path)?;
    if raw.trim().is_empty() {
        return Ok(json!({}));
    }
    let parsed: Value = serde_json::from_str(&raw)?;
    if !parsed.is_object() {
        return Err(SidecarError::InvalidArgs(format!(
            "expected JSON object in {}",
            path.display()
        )));
    }
    Ok(parsed)
}

fn write_json_atomic_with_backup(path: &Path, value: &Value) -> Result<()> {
    backup_file_if_exists(path)?;
    let pretty = serde_json::to_string_pretty(value)?;
    atomic_write_bytes(path, format!("{pretty}\n").as_bytes())
}

fn json_has_mcp_server(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    let key = mcp_server_key();
    val.get("mcpServers")
        .and_then(|s| s.as_object())
        .is_some_and(|m| m.contains_key(&key))
}

fn codex_toml_has_mcp_server(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let key = mcp_server_key();
    let header_plain = format!("[mcp_servers.{key}]");
    let header_quoted = format!("[mcp_servers.\"{key}\"]");
    raw.lines().any(|line| {
        let trimmed = line.trim();
        trimmed == header_plain || trimmed == header_quoted
    })
}

fn merge_mcp_server_json(path: &Path, tb_abs_path: &str) -> Result<()> {
    let mut root = read_json_object_or_empty(path)?;
    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| SidecarError::Internal("expected JSON object".to_string()))?;

    let servers_val = root_obj
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()));
    if !servers_val.is_object() {
        return Err(SidecarError::InvalidArgs(format!(
            "'mcpServers' in {} is not a JSON object",
            path.display()
        )));
    }
    let servers_obj = servers_val
        .as_object_mut()
        .ok_or_else(|| SidecarError::Internal("expected mcpServers object".to_string()))?;

    servers_obj.insert(
        mcp_server_key(),
        json!({
            "command": tb_abs_path,
            "args": ["mcp"]
        }),
    );

    write_json_atomic_with_backup(path, &root)
}

fn remove_mcp_server_json(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let mut root = read_json_object_or_empty(path)?;
    let removed = root
        .get_mut("mcpServers")
        .and_then(|s| s.as_object_mut())
        .and_then(|m| m.remove(&mcp_server_key()))
        .is_some();

    if removed {
        write_json_atomic_with_backup(path, &root)?;
    }
    Ok(())
}

fn format_hook_command(tb_abs_path: &str, agent: AgentKind, event_slug: &str) -> String {
    let quoted_bin = if tb_abs_path.contains(' ') {
        format!("\"{}\"", tb_abs_path.replace('"', "\\\""))
    } else {
        tb_abs_path.to_string()
    };
    format!(
        "{quoted_bin} hook --agent {} --event {event_slug}",
        agent.cli_slug()
    )
}

fn is_sidecar_hook_command(cmd: &str, agent: AgentKind) -> bool {
    let needle = format!(" hook --agent {} --event ", agent.cli_slug());
    cmd.contains(&needle)
}

fn claude_entry_is_sidecar(entry: &Value, agent: AgentKind) -> bool {
    entry
        .get("hooks")
        .and_then(|inner| inner.as_array())
        .is_some_and(|arr| {
            arr.iter().any(|h| {
                h.get("command")
                    .and_then(|c| c.as_str())
                    .is_some_and(|c| is_sidecar_hook_command(c, agent))
            })
        })
}

fn claude_like_hooks_connected(path: &Path, agent: AgentKind) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(root) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    let Some(hooks) = root.get("hooks").and_then(|h| h.as_object()) else {
        return false;
    };

    ["UserPromptSubmit", "PostToolUse", "Stop"]
        .iter()
        .all(|event_key| {
            hooks
                .get(*event_key)
                .and_then(|v| v.as_array())
                .is_some_and(|arr| arr.iter().any(|e| claude_entry_is_sidecar(e, agent)))
        })
}

fn merge_claude_like_hooks(path: &Path, tb_abs_path: &str, agent: AgentKind) -> Result<()> {
    let mut root = read_json_object_or_empty(path)?;
    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| SidecarError::Internal("expected JSON object".to_string()))?;

    let hooks_val = root_obj
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    if !hooks_val.is_object() {
        return Err(SidecarError::InvalidArgs(format!(
            "'hooks' in {} is not a JSON object",
            path.display()
        )));
    }
    let hooks_obj = hooks_val
        .as_object_mut()
        .ok_or_else(|| SidecarError::Internal("expected hooks object".to_string()))?;

    let specs = [
        ("UserPromptSubmit", "prompt", None),
        (
            "PostToolUse",
            "tool",
            Some("Edit|MultiEdit|Write|NotebookEdit|Bash"),
        ),
        ("Stop", "stop", None),
    ];

    for (event_key, event_slug, matcher) in specs {
        let arr_val = hooks_obj
            .entry(event_key)
            .or_insert_with(|| Value::Array(Vec::new()));
        if !arr_val.is_array() {
            return Err(SidecarError::InvalidArgs(format!(
                "'hooks.{event_key}' in {} is not a JSON array",
                path.display()
            )));
        }
        let arr = arr_val
            .as_array_mut()
            .ok_or_else(|| SidecarError::Internal("expected hook array".to_string()))?;

        // Idempotent: remove any previous Sidecar entry before inserting fresh one.
        arr.retain(|entry| !claude_entry_is_sidecar(entry, agent));

        let cmd = format_hook_command(tb_abs_path, agent, event_slug);
        let mut entry = Map::new();
        if let Some(m) = matcher {
            entry.insert("matcher".to_string(), Value::String(m.to_string()));
        }
        entry.insert(
            "hooks".to_string(),
            json!([
                {
                    "type": "command",
                    "command": cmd,
                    "timeout": 3
                }
            ]),
        );
        arr.push(Value::Object(entry));
    }

    write_json_atomic_with_backup(path, &root)
}

fn remove_claude_like_hooks(path: &Path, agent: AgentKind) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let mut root = read_json_object_or_empty(path)?;
    let mut changed = false;

    if let Some(hooks_obj) = root.get_mut("hooks").and_then(|h| h.as_object_mut()) {
        for event_key in ["UserPromptSubmit", "PostToolUse", "Stop"] {
            if let Some(arr) = hooks_obj.get_mut(event_key).and_then(|v| v.as_array_mut()) {
                let before = arr.len();
                arr.retain(|entry| !claude_entry_is_sidecar(entry, agent));
                if arr.len() != before {
                    changed = true;
                }
            }
        }
    }

    if changed {
        write_json_atomic_with_backup(path, &root)?;
    }
    Ok(())
}

fn cursor_entry_is_sidecar(entry: &Value) -> bool {
    entry
        .get("command")
        .and_then(|c| c.as_str())
        .is_some_and(|c| is_sidecar_hook_command(c, AgentKind::Cursor))
}

fn cursor_hooks_connected(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(root) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    let Some(hooks) = root.get("hooks").and_then(|h| h.as_object()) else {
        return false;
    };

    ["afterFileEdit", "stop"].iter().all(|event_key| {
        hooks
            .get(*event_key)
            .and_then(|v| v.as_array())
            .is_some_and(|arr| arr.iter().any(cursor_entry_is_sidecar))
    })
}

fn merge_cursor_hooks(path: &Path, tb_abs_path: &str) -> Result<()> {
    let mut root = read_json_object_or_empty(path)?;
    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| SidecarError::Internal("expected JSON object".to_string()))?;

    root_obj.entry("version").or_insert_with(|| json!(1));
    let hooks_val = root_obj
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    if !hooks_val.is_object() {
        return Err(SidecarError::InvalidArgs(format!(
            "'hooks' in {} is not a JSON object",
            path.display()
        )));
    }
    let hooks_obj = hooks_val
        .as_object_mut()
        .ok_or_else(|| SidecarError::Internal("expected hooks object".to_string()))?;

    for (event_key, event_slug) in [
        ("beforeSubmitPrompt", "prompt"),
        ("afterFileEdit", "tool"),
        ("stop", "stop"),
    ] {
        let arr_val = hooks_obj
            .entry(event_key)
            .or_insert_with(|| Value::Array(Vec::new()));
        if !arr_val.is_array() {
            return Err(SidecarError::InvalidArgs(format!(
                "'hooks.{event_key}' in {} is not a JSON array",
                path.display()
            )));
        }
        let arr = arr_val
            .as_array_mut()
            .ok_or_else(|| SidecarError::Internal("expected hook array".to_string()))?;

        arr.retain(|e| !cursor_entry_is_sidecar(e));
        arr.push(json!({
            "command": format_hook_command(tb_abs_path, AgentKind::Cursor, event_slug)
        }));
    }

    write_json_atomic_with_backup(path, &root)
}

fn remove_cursor_hooks(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let mut root = read_json_object_or_empty(path)?;
    let mut changed = false;

    if let Some(hooks_obj) = root.get_mut("hooks").and_then(|h| h.as_object_mut()) {
        for event_key in ["beforeSubmitPrompt", "afterFileEdit", "stop"] {
            if let Some(arr) = hooks_obj.get_mut(event_key).and_then(|v| v.as_array_mut()) {
                let before = arr.len();
                arr.retain(|e| !cursor_entry_is_sidecar(e));
                if arr.len() != before {
                    changed = true;
                }
            }
        }
    }

    if changed {
        write_json_atomic_with_backup(path, &root)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Bounded Subprocess Helper for Official Agent CLIs
// ---------------------------------------------------------------------------

struct CliRunResult {
    success: bool,
    stderr: String,
}

fn run_cli_with_timeout(
    program: &Path,
    args: &[&str],
    home_dir: &Path,
    timeout: Duration,
) -> Result<CliRunResult> {
    let mut cmd = crate::command_for_program(program);
    cmd.args(args)
        .env("HOME", home_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        cmd.env("USERPROFILE", home_dir);
    }

    let mut child = cmd.spawn().map_err(|e| {
        SidecarError::Internal(format!("failed to invoke {}: {e}", program.display()))
    })?;

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait()? {
            Some(status) => {
                let output = child.wait_with_output()?;
                return Ok(CliRunResult {
                    success: status.success(),
                    stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                });
            }
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(SidecarError::Internal(format!(
                        "command {} timed out after {}ms",
                        program.display(),
                        timeout.as_millis()
                    )));
                }
                thread::sleep(Duration::from_millis(15));
            }
        }
    }
}

/// Resolve the backup file path that would be created for `path`.
pub fn backup_path_for(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("config");
    path.with_file_name(format!("{file_name}{}", BrandConfig::BACKUP_SUFFIX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_env_report() -> EnvSelfCheckReport {
        EnvSelfCheckReport {
            resolved_git_path: Some("/usr/bin/git".to_string()),
            detected_agents: Vec::new(),
            tb_in_path: false,
            shell_path_entries: Vec::new(),
        }
    }

    #[test]
    fn claude_connect_preserves_existing_settings_and_rolls_back_cleanly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path();
        let claude_dir = home.join(".claude");
        fs::create_dir_all(&claude_dir).expect("mkdir .claude");

        let settings_path = claude_dir.join("settings.json");
        let original_settings = json!({
            "model": "claude-opus-4-6",
            "env": {
                "ANTHROPIC_BASE_URL": "https://proxy.example.test"
            },
            "hooks": {
                "Stop": [
                    {
                        "hooks": [
                            { "type": "command", "command": "echo user-custom-stop" }
                        ]
                    }
                ]
            }
        });
        fs::write(
            &settings_path,
            serde_json::to_string_pretty(&original_settings).unwrap(),
        )
        .expect("write settings");

        let env = empty_env_report();
        let tb_bin = home.join("bin").join("pingtodo");

        // Connect (idempotently twice)
        let st1 = connect_agent(AgentKind::ClaudeCode, &tb_bin, &env, home).expect("connect 1");
        assert!(st1.installed);
        assert!(st1.mcp_connected);
        assert!(st1.hooks_connected);

        let st2 = connect_agent(AgentKind::ClaudeCode, &tb_bin, &env, home).expect("connect 2");
        assert!(st2.mcp_connected);
        assert!(st2.hooks_connected);

        // Backup was created
        assert!(backup_path_for(&settings_path).exists());

        // Original keys & user hook preserved, no duplicate sidecar hook
        let after_connect: Value =
            serde_json::from_str(&fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(after_connect["model"], "claude-opus-4-6");
        assert_eq!(
            after_connect["env"]["ANTHROPIC_BASE_URL"],
            "https://proxy.example.test"
        );
        let stop_hooks = after_connect["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop_hooks.len(), 2);

        // Disconnect removes only sidecar entries
        let st3 = disconnect_agent(AgentKind::ClaudeCode, &env, home).expect("disconnect");
        assert!(!st3.mcp_connected);
        assert!(!st3.hooks_connected);

        let after_disconnect: Value =
            serde_json::from_str(&fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(after_disconnect["model"], "claude-opus-4-6");
        let stop_hooks_after = after_disconnect["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop_hooks_after.len(), 1);
        assert_eq!(
            stop_hooks_after[0]["hooks"][0]["command"],
            "echo user-custom-stop"
        );
    }

    #[test]
    fn cursor_and_antigravity_atomic_merge_and_disconnect() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path();

        let cursor_dir = home.join(".cursor");
        fs::create_dir_all(&cursor_dir).unwrap();
        fs::write(
            cursor_dir.join("mcp.json"),
            r#"{"mcpServers":{"other":{"command":"npx","args":["other"]}}}"#,
        )
        .unwrap();

        let agy_dir = home.join(".gemini").join("antigravity");
        fs::create_dir_all(&agy_dir).unwrap();
        fs::write(
            agy_dir.join("mcp_config.json"),
            r#"{"mcpServers":{"existing":{"command":"node","args":["s.js"]}}}"#,
        )
        .unwrap();

        let env = empty_env_report();
        let tb_bin = home.join("PingTodo App").join("pingtodo");

        let c_status = connect_agent(AgentKind::Cursor, &tb_bin, &env, home).expect("cursor");
        assert!(c_status.installed);
        assert!(c_status.mcp_connected);
        assert!(c_status.hooks_connected);
        assert!(backup_path_for(&cursor_dir.join("mcp.json")).exists());
        let cursor_mcp_on: Value =
            serde_json::from_str(&fs::read_to_string(cursor_dir.join("mcp.json")).unwrap())
                .unwrap();
        assert!(cursor_mcp_on["mcpServers"].get("pingtodo").is_some());

        let a_status =
            connect_agent(AgentKind::Antigravity, &tb_bin, &env, home).expect("antigravity");
        assert!(a_status.installed);
        assert!(a_status.mcp_connected);
        assert!(!a_status.hooks_connected);
        assert!(backup_path_for(&agy_dir.join("mcp_config.json")).exists());
        let agy_mcp_on: Value =
            serde_json::from_str(&fs::read_to_string(agy_dir.join("mcp_config.json")).unwrap())
                .unwrap();
        assert!(agy_mcp_on["mcpServers"].get("pingtodo").is_some());

        // Disconnect both and confirm existing user servers remain untouched
        let c_off = disconnect_agent(AgentKind::Cursor, &env, home).expect("cursor off");
        assert!(!c_off.mcp_connected);
        assert!(!c_off.hooks_connected);
        let cursor_mcp: Value =
            serde_json::from_str(&fs::read_to_string(cursor_dir.join("mcp.json")).unwrap())
                .unwrap();
        assert!(cursor_mcp["mcpServers"]["other"].is_object());
        assert!(cursor_mcp["mcpServers"].get("pingtodo").is_none());

        let a_off = disconnect_agent(AgentKind::Antigravity, &env, home).expect("agy off");
        assert!(!a_off.mcp_connected);
        let agy_mcp: Value =
            serde_json::from_str(&fs::read_to_string(agy_dir.join("mcp_config.json")).unwrap())
                .unwrap();
        assert!(agy_mcp["mcpServers"]["existing"].is_object());
        assert!(agy_mcp["mcpServers"].get("pingtodo").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn codex_connect_invokes_cli_and_merges_hooks_json() {
        use crate::DetectedTool;
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path();
        fs::create_dir_all(home.join(".codex")).unwrap();

        // Create a mock `codex` CLI script that writes/removes `[mcp_servers.sidecar]` in $HOME/.codex/config.toml
        let mock_codex = home.join("mock-codex.sh");
        let script = r#"#!/bin/sh
CFG="$HOME/.codex/config.toml"
if [ "$1" = "mcp" ] && [ "$2" = "add" ]; then
  printf '\n[mcp_servers.%s]\ncommand = "%s"\n' "$3" "$5" >> "$CFG"
  exit 0
fi
if [ "$1" = "mcp" ] && [ "$2" = "remove" ]; then
  if [ -f "$CFG" ]; then
    grep -v "mcp_servers\.$3" "$CFG" > "$CFG.tmp" || true
    mv "$CFG.tmp" "$CFG"
  fi
  exit 0
fi
exit 0
"#;
        fs::write(&mock_codex, script).unwrap();
        let mut perms = fs::metadata(&mock_codex).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&mock_codex, perms).unwrap();

        let env = EnvSelfCheckReport {
            resolved_git_path: Some("/usr/bin/git".to_string()),
            detected_agents: vec![DetectedTool {
                name: "codex".to_string(),
                path: mock_codex.to_string_lossy().into_owned(),
            }],
            tb_in_path: false,
            shell_path_entries: Vec::new(),
        };
        let tb_bin = home.join("pingtodo");

        let st = connect_agent(AgentKind::Codex, &tb_bin, &env, home).expect("connect codex");
        assert!(st.installed);
        assert!(st.mcp_connected);
        assert!(st.hooks_connected);

        let all = detect_all_agents(&env, home);
        assert_eq!(all.len(), 6);
        assert_eq!(all[1].agent, AgentKind::Codex);
        assert!(all[1].mcp_connected);
        assert!(all[1].hooks_connected);

        let off = disconnect_agent(AgentKind::Codex, &env, home).expect("disconnect codex");
        assert!(!off.mcp_connected);
        assert!(!off.hooks_connected);
    }

    #[test]
    fn dsh_and_opencode_connect_preserve_existing_config_and_disconnect_cleanly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path();

        // Seed existing DSH desktop cordis.patch.yml with user settings
        let dsh_profile = home.join(".dsh").join("profiles").join("desktop");
        fs::create_dir_all(&dsh_profile).unwrap();
        let dsh_patch = dsh_profile.join("cordis.patch.yml");
        fs::write(
            &dsh_patch,
            "- id: ui-theme\n  name: \"@deepseek-ai/dsh-client-ui-theme\"\n  config:\n    preference: light\n",
        )
        .unwrap();

        // Seed existing OpenCode opencode.json with user providers
        let oc_dir = home.join(".config").join("opencode");
        fs::create_dir_all(&oc_dir).unwrap();
        let oc_cfg = oc_dir.join("opencode.json");
        fs::write(
            &oc_cfg,
            r#"{"$schema":"https://opencode.ai/config.json","model":"deepseek-v4-flash"}"#,
        )
        .unwrap();

        let env = EnvSelfCheckReport {
            resolved_git_path: Some("/usr/bin/git".to_string()),
            detected_agents: Vec::new(),
            tb_in_path: false,
            shell_path_entries: Vec::new(),
        };
        let tb_bin = home.join("pingtodo");

        // Connect DSH twice (idempotent)
        let d1 = connect_agent(AgentKind::Dsh, &tb_bin, &env, home).expect("dsh 1");
        let d2 = connect_agent(AgentKind::Dsh, &tb_bin, &env, home).expect("dsh 2");
        assert!(d1.installed && d1.mcp_connected);
        assert!(d2.mcp_connected);
        let dsh_raw = fs::read_to_string(&dsh_patch).unwrap();
        assert!(dsh_raw.contains("preference: light"));
        assert_eq!(dsh_raw.matches(DSH_MCP_BEGIN_MARKER).count(), 1);
        assert!(dsh_raw.contains("serverName: pingtodo"));

        // Disconnect DSH and confirm original YAML remains intact
        let d_off = disconnect_agent(AgentKind::Dsh, &env, home).expect("dsh off");
        assert!(!d_off.mcp_connected);
        let dsh_after = fs::read_to_string(&dsh_patch).unwrap();
        assert!(dsh_after.contains("preference: light"));
        assert!(!dsh_after.contains(DSH_MCP_BEGIN_MARKER));

        // Connect OpenCode
        let o1 = connect_agent(AgentKind::OpenCode, &tb_bin, &env, home).expect("opencode 1");
        assert!(o1.installed && o1.mcp_connected);
        let oc_val: Value = serde_json::from_str(&fs::read_to_string(&oc_cfg).unwrap()).unwrap();
        assert_eq!(oc_val["model"], "deepseek-v4-flash");
        assert_eq!(oc_val["mcp"]["pingtodo"]["type"], "local");
        assert_eq!(oc_val["mcp"]["pingtodo"]["command"][1], "mcp");

        // Disconnect OpenCode and confirm user config stays intact
        let o_off = disconnect_agent(AgentKind::OpenCode, &env, home).expect("opencode off");
        assert!(!o_off.mcp_connected);
        let oc_after: Value = serde_json::from_str(&fs::read_to_string(&oc_cfg).unwrap()).unwrap();
        assert_eq!(oc_after["model"], "deepseek-v4-flash");
        assert!(oc_after["mcp"].get("pingtodo").is_none());
    }

    #[test]
    fn windows_desktop_app_detector_finds_localappdata_programs_installs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let programs = dir.path().join("LocalAppData").join("Programs");
        let pf = dir.path().join("ProgramFiles");
        fs::create_dir_all(&programs).unwrap();
        fs::create_dir_all(&pf).unwrap();

        assert!(!windows_desktop_app_installed_in_roots(
            "Cursor",
            &programs,
            Some(&pf)
        ));
        assert!(!windows_desktop_app_installed_in_roots(
            "Antigravity",
            &programs,
            Some(&pf)
        ));

        let cursor_exe = programs.join("cursor").join("Cursor.exe");
        fs::create_dir_all(cursor_exe.parent().unwrap()).unwrap();
        fs::write(&cursor_exe, b"MZ").unwrap();

        let agy_cmd = programs
            .join("Antigravity")
            .join("bin")
            .join("antigravity.cmd");
        fs::create_dir_all(agy_cmd.parent().unwrap()).unwrap();
        fs::write(&agy_cmd, b"@echo off\n").unwrap();

        assert!(windows_desktop_app_installed_in_roots(
            "Cursor",
            &programs,
            Some(&pf)
        ));
        assert!(windows_desktop_app_installed_in_roots(
            "Antigravity",
            &programs,
            Some(&pf)
        ));
        assert!(!windows_desktop_app_installed_in_roots(
            "OpenCode",
            &programs,
            Some(&pf)
        ));
    }
}
