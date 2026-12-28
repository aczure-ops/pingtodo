//! Ultra-fast (`< 15ms`) fail-open lifecycle hook handler (`tb hook --agent ... --event ...`).
//!
//! Reads Hook JSON permissively from stdin, forwards an [`IpcRequest::AgentHook`] packet to
//! `~/.sidecar/sidecar.sock` with a hard 80ms timeout, and silently swallows all errors so
//! it **always** exits `0` and never blocks or disrupts the host coding agent.

use std::io::{self, IsTerminal, Read};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use sidecar_core::ipc_protocol::UnixIpcClient;
use sidecar_core::markdown_patch::resolve_home_dir;
use sidecar_core::{
    AgentHookEventKind, AgentHookPayload, AgentKind, IpcRequest, LocalIpcTransport,
};

/// Hard IPC timeout (80ms) for fire-and-forget hook forwarding.
const HOOK_IPC_TIMEOUT: Duration = Duration::from_millis(80);

/// Maximum stdin payload read (256 KiB) to guarantee bounded memory & latency.
const MAX_STDIN_BYTES: u64 = 256 * 1024;

/// Execute `tb hook --agent <claude|codex|cursor> --event <prompt|tool|stop>`.
///
/// Never returns an error; always completes cleanly for exit code `0`.
pub fn run_hook(agent_arg: &str, event_arg: &str) {
    let Some(agent) = AgentKind::from_cli_str(agent_arg) else {
        return;
    };
    let Some(event) = AgentHookEventKind::from_cli_str(event_arg) else {
        return;
    };

    let raw_stdin = read_stdin_nonblocking_safe();
    let payload = parse_hook_payload(agent, event, &raw_stdin);

    let Ok(home_dir) = resolve_home_dir() else {
        return;
    };
    let client = UnixIpcClient::from_home_dir(&home_dir);
    let _ = client.send_request(&IpcRequest::AgentHook(payload), HOOK_IPC_TIMEOUT);
}

fn read_stdin_nonblocking_safe() -> String {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return String::new();
    }
    let mut buf = String::new();
    let _ = stdin.lock().take(MAX_STDIN_BYTES).read_to_string(&mut buf);
    buf
}

/// Permissively extract hook fields from stdin JSON across Claude Code, Codex, and Cursor schemas.
pub fn parse_hook_payload(
    agent: AgentKind,
    event: AgentHookEventKind,
    raw_stdin: &str,
) -> AgentHookPayload {
    let parsed: Option<Value> = serde_json::from_str(raw_stdin.trim()).ok();
    let obj = parsed.as_ref().and_then(|v| v.as_object());

    let pick_str = |keys: &[&str]| -> Option<String> {
        let map = obj?;
        for k in keys {
            if let Some(s) = map.get(*k).and_then(|v| v.as_str()) {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
        None
    };

    let session_id = pick_str(&[
        "session_id",
        "conversation_id",
        "sessionId",
        "transcript_path",
    ]);
    let cwd = pick_str(&["cwd", "workspace_root", "working_directory", "root"]).or_else(|| {
        std::env::current_dir()
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    });
    let prompt = pick_str(&["prompt", "user_prompt", "message", "text"]);
    let tool_name = pick_str(&["tool_name", "tool", "name"]).or_else(|| {
        if agent == AgentKind::Cursor && event == AgentHookEventKind::PostToolUse {
            Some("afterFileEdit".to_string())
        } else {
            None
        }
    });
    let file_path = pick_str(&["file_path", "path", "target_file"]).or_else(|| {
        let tool_input = obj?.get("tool_input")?.as_object()?;
        for k in ["file_path", "path", "notebook_path", "target_file"] {
            if let Some(s) = tool_input.get(k).and_then(|v| v.as_str()) {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
        None
    });

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    AgentHookPayload {
        agent,
        event,
        session_id,
        cwd,
        prompt,
        tool_name,
        file_path,
        timestamp,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hook_payload_handles_claude_codex_cursor_and_malformed_stdin() {
        let claude_json = r#"{
            "session_id": "sess-123",
            "cwd": "/tmp/repo",
            "tool_name": "Edit",
            "tool_input": { "file_path": "/tmp/repo/src/lib.rs" }
        }"#;
        let p = parse_hook_payload(
            AgentKind::ClaudeCode,
            AgentHookEventKind::PostToolUse,
            claude_json,
        );
        assert_eq!(p.session_id.as_deref(), Some("sess-123"));
        assert_eq!(p.cwd.as_deref(), Some("/tmp/repo"));
        assert_eq!(p.tool_name.as_deref(), Some("Edit"));
        assert_eq!(p.file_path.as_deref(), Some("/tmp/repo/src/lib.rs"));

        // Malformed stdin never panics
        let broken = parse_hook_payload(
            AgentKind::Codex,
            AgentHookEventKind::UserPromptSubmit,
            "not valid json {{{",
        );
        assert_eq!(broken.agent, AgentKind::Codex);
        assert_eq!(broken.prompt, None);
    }
}
