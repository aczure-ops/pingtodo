//! Standard JSON-RPC 2.0 stdio MCP Server (`pingtodo mcp`).
//!
//! Supports `initialize` (`protocolVersion: "2024-11-05"`), `notifications/initialized`,
//! `ping`, `tools/list`, and `tools/call` for 5 PingTodo Todo & Status tools:
//! - `pingtodo_list_todos`
//! - `pingtodo_add_todo`
//! - `pingtodo_start_todo`
//! - `pingtodo_complete_todo`
//! - `pingtodo_get_status`
//!
//! All tool operations route through [`CliContext::execute`]: when the desktop daemon is
//! running they use `~/.pingtodo/pingtodo.sock` (triggering live UI shimmer), and when offline
//! they transparently fall back to file-locked direct Markdown writes.

use std::io::{self, BufRead, Write};

use serde_json::{json, Value};

use sidecar_core::{BrandConfig, IpcRequest, Result, TodoPriority};

use crate::client::{
    detect_cwd_repo_binding, parse_priority, parse_repo_binding, parse_status_filter,
    resolve_commit_sha, CliContext,
};

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Run the blocking stdio JSON-RPC 2.0 loop until stdin reaches EOF.
pub fn run_stdio_server(ctx: &CliContext) -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(reply) = handle_jsonrpc_line(trimmed, ctx) {
            writer.write_all(reply.as_bytes())?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
    Ok(())
}

/// Process a single JSON-RPC 2.0 request line, returning `Some(response_json)` for requests
/// or `None` for notifications.
pub fn handle_jsonrpc_line(line: &str, ctx: &CliContext) -> Option<String> {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(
                jsonrpc_error(Value::Null, -32700, format!("Parse error: {e}")).to_string(),
            );
        }
    };

    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications (no "id" field) must not produce a JSON-RPC response.
    if method == "notifications/initialized" || id.is_none() {
        return None;
    }

    let req_id = id.unwrap_or(Value::Null);
    let resp = match method {
        "initialize" => jsonrpc_ok(
            req_id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": BrandConfig::APP_DISPLAY_NAME.to_ascii_lowercase(),
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        ),
        "ping" => jsonrpc_ok(req_id, json!({})),
        "tools/list" => jsonrpc_ok(req_id, json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let tool_result = dispatch_tool_call(name, &args, ctx);
            jsonrpc_ok(req_id, tool_result)
        }
        other => jsonrpc_error(req_id, -32601, format!("Method not found: {other}")),
    };

    Some(resp.to_string())
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_error(id: Value, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn mcp_tool_text_result(payload: Value, is_error: bool) -> Value {
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
    json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "isError": is_error
    })
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "pingtodo_list_todos",
            "description": "List today's PingTodo Todo items (optionally filtered by date, status, or priority).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "date": { "type": "string", "description": "Logical date YYYY-MM-DD (defaults to today)" },
                    "status": { "type": "string", "enum": ["all", "pending", "doing", "done", "dropped"] },
                    "priority": { "type": "string", "enum": ["P0", "P1", "P2"] }
                }
            }
        },
        {
            "name": "pingtodo_add_todo",
            "description": "Atomically add a new Todo item to PingTodo's daily Markdown checklist.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Concise task title" },
                    "priority": { "type": "string", "enum": ["P0", "P1", "P2"], "default": "P1" },
                    "repo": { "type": "string", "description": "Optional repo or repo/branch binding" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "date": { "type": "string", "description": "Logical date YYYY-MM-DD" }
                },
                "required": ["title"]
            }
        },
        {
            "name": "pingtodo_start_todo",
            "description": "Mark a Todo item as in-progress ([~] Doing) and optionally bind @repo/branch.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id_or_index": { "type": "string", "description": "Task ID (e.g. t-8f3a) or 1-based display index" },
                    "branch": { "type": "string", "description": "Optional repo/branch binding" },
                    "date": { "type": "string", "description": "Logical date YYYY-MM-DD" }
                },
                "required": ["id_or_index"]
            }
        },
        {
            "name": "pingtodo_complete_todo",
            "description": "Mark a Todo item as completed ([x] Done), optionally attaching a commit SHA and sub-note.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id_or_index": { "type": "string", "description": "Task ID (e.g. t-8f3a) or 1-based display index" },
                    "commit": { "type": "string", "description": "Commit SHA or 'HEAD' to resolve current worktree HEAD" },
                    "note": { "type": "string", "description": "Optional completion note appended beneath the task" },
                    "date": { "type": "string", "description": "Logical date YYYY-MM-DD" }
                },
                "required": ["id_or_index"]
            }
        },
        {
            "name": "pingtodo_get_status",
            "description": "Get current PingTodo cockpit status (worktree health snapshot when desktop daemon is running, plus today's Todo summary).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "only_abnormal": { "type": "boolean", "description": "Return only Red/Yellow worktrees", "default": false }
                }
            }
        }
    ])
}

fn dispatch_tool_call(name: &str, args: &Value, ctx: &CliContext) -> Value {
    let cwd = std::env::current_dir().ok();

    match name {
        "pingtodo_list_todos" | "sidecar_list_todos" => {
            let date = args
                .get("date")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned);
            let status = match args.get("status").and_then(|v| v.as_str()) {
                Some(s) => match parse_status_filter(s) {
                    Ok(st) => st,
                    Err(e) => return mcp_tool_text_result(json!({ "error": e.to_string() }), true),
                },
                None => None,
            };
            let priority = match args.get("priority").and_then(|v| v.as_str()) {
                Some(p) => match parse_priority(p) {
                    Ok(pr) => Some(pr),
                    Err(e) => return mcp_tool_text_result(json!({ "error": e.to_string() }), true),
                },
                None => None,
            };
            execute_and_wrap(
                ctx,
                IpcRequest::ListTodos {
                    date,
                    status,
                    priority,
                },
            )
        }

        "pingtodo_add_todo" | "sidecar_add_todo" => {
            let Some(title) = args
                .get("title")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return mcp_tool_text_result(
                    json!({ "error": "missing required argument 'title'" }),
                    true,
                );
            };
            let priority = match args.get("priority").and_then(|v| v.as_str()) {
                Some(p) => match parse_priority(p) {
                    Ok(pr) => pr,
                    Err(e) => return mcp_tool_text_result(json!({ "error": e.to_string() }), true),
                },
                None => TodoPriority::P1,
            };
            let repo_binding = match args.get("repo").and_then(|v| v.as_str()) {
                Some(r) => match parse_repo_binding(r) {
                    Ok(rb) => Some(rb),
                    Err(e) => return mcp_tool_text_result(json!({ "error": e.to_string() }), true),
                },
                None => cwd.as_deref().and_then(detect_cwd_repo_binding),
            };
            let tags = args
                .get("tags")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|t| t.as_str().map(ToOwned::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let date = args
                .get("date")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned);

            execute_and_wrap(
                ctx,
                IpcRequest::AddTodo {
                    title: title.to_string(),
                    priority,
                    repo_binding,
                    tags,
                    date,
                },
            )
        }

        "pingtodo_start_todo" | "sidecar_start_todo" => {
            let Some(id_or_index) = args
                .get("id_or_index")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return mcp_tool_text_result(
                    json!({ "error": "missing required argument 'id_or_index'" }),
                    true,
                );
            };
            let repo_binding = match args.get("branch").and_then(|v| v.as_str()) {
                Some(b) => match parse_repo_binding(b) {
                    Ok(rb) => Some(rb),
                    Err(e) => return mcp_tool_text_result(json!({ "error": e.to_string() }), true),
                },
                None => cwd.as_deref().and_then(detect_cwd_repo_binding),
            };
            let date = args
                .get("date")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned);

            execute_and_wrap(
                ctx,
                IpcRequest::MarkDoing {
                    id_or_index: id_or_index.to_string(),
                    repo_binding,
                    date,
                },
            )
        }

        "pingtodo_complete_todo" | "sidecar_complete_todo" => {
            let Some(id_or_index) = args
                .get("id_or_index")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return mcp_tool_text_result(
                    json!({ "error": "missing required argument 'id_or_index'" }),
                    true,
                );
            };
            let commit_sha = match args.get("commit").and_then(|v| v.as_str()) {
                Some(c) => match cwd.as_deref() {
                    Some(dir) => match resolve_commit_sha(dir, c) {
                        Ok(sha) => Some(sha),
                        Err(e) => {
                            return mcp_tool_text_result(json!({ "error": e.to_string() }), true)
                        }
                    },
                    None => Some(c.to_string()),
                },
                None => None,
            };
            let note = args
                .get("note")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned);
            let date = args
                .get("date")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned);

            execute_and_wrap(
                ctx,
                IpcRequest::MarkDone {
                    id_or_index: id_or_index.to_string(),
                    commit_sha,
                    note,
                    date,
                },
            )
        }

        "pingtodo_get_status" | "sidecar_get_status" => {
            let only_abnormal = args
                .get("only_abnormal")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            match ctx.execute(IpcRequest::GetSnapshot { only_abnormal }) {
                Ok(resp) if resp.ok => mcp_tool_text_result(
                    json!({
                        "daemon_online": true,
                        "snapshot": resp.data
                    }),
                    false,
                ),
                _ => {
                    // Graceful offline fallback: return today's Todo document from disk.
                    match ctx.execute_offline(IpcRequest::ListTodos {
                        date: None,
                        status: None,
                        priority: None,
                    }) {
                        Ok(resp) => mcp_tool_text_result(
                            json!({
                                "daemon_online": false,
                                "todo_doc": resp.data
                            }),
                            !resp.ok,
                        ),
                        Err(e) => mcp_tool_text_result(json!({ "error": e.to_string() }), true),
                    }
                }
            }
        }

        other => mcp_tool_text_result(json!({ "error": format!("unknown tool: {other}") }), true),
    }
}

fn execute_and_wrap(ctx: &CliContext, req: IpcRequest) -> Value {
    match ctx.execute(req) {
        Ok(resp) => {
            let is_err = !resp.ok;
            mcp_tool_text_result(
                serde_json::to_value(&resp).unwrap_or_else(|_| json!({})),
                is_err,
            )
        }
        Err(e) => mcp_tool_text_result(
            json!({
                "ok": false,
                "error": {
                    "code": e.error_code(),
                    "message": e.to_string()
                }
            }),
            true,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static MCP_TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

    fn temp_ctx() -> (PathBuf, CliContext) {
        let n = MCP_TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("tb-mcp-test-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        let ctx = CliContext {
            home_dir: dir.clone(),
            config: None,
            notes_dir_override: Some(dir.clone()),
            socket_path: dir.join("nonexistent.sock"),
        };
        (dir, ctx)
    }

    #[test]
    fn mcp_jsonrpc_full_roundtrip() {
        let (dir, ctx) = temp_ctx();

        // 1. initialize
        let init_reply = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
            &ctx,
        )
        .expect("initialize reply");
        let init_val: Value = serde_json::from_str(&init_reply).unwrap();
        assert_eq!(init_val["id"], 1);
        assert_eq!(init_val["result"]["protocolVersion"], "2024-11-05");

        // 2. notifications/initialized -> None
        assert!(handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            &ctx,
        )
        .is_none());

        // 3. ping
        let ping_reply =
            handle_jsonrpc_line(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#, &ctx).unwrap();
        let ping_val: Value = serde_json::from_str(&ping_reply).unwrap();
        assert_eq!(ping_val["result"], json!({}));

        // 4. tools/list -> 5 tools
        let list_reply =
            handle_jsonrpc_line(r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#, &ctx).unwrap();
        let list_val: Value = serde_json::from_str(&list_reply).unwrap();
        let tools = list_val["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 5);

        // 5. tools/call: add -> start -> complete -> list -> status
        let add_reply = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"pingtodo_add_todo","arguments":{"title":"Ship MCP server","priority":"P0","date":"2026-12-26"}}}"#,
            &ctx,
        )
        .unwrap();
        let add_val: Value = serde_json::from_str(&add_reply).unwrap();
        assert_eq!(add_val["result"]["isError"], false);
        let add_inner: Value =
            serde_json::from_str(add_val["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        let task_id = add_inner["data"]["item"]["id"]
            .as_str()
            .unwrap()
            .to_string();

        let start_req = json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "pingtodo_start_todo",
                "arguments": {
                    "id_or_index": task_id,
                    "branch": "pingtodo/feat-mcp",
                    "date": "2026-12-26"
                }
            }
        });
        let start_reply = handle_jsonrpc_line(&start_req.to_string(), &ctx).unwrap();
        let start_val: Value = serde_json::from_str(&start_reply).unwrap();
        assert_eq!(start_val["result"]["isError"], false);

        let complete_req = json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "pingtodo_complete_todo",
                "arguments": {
                    "id_or_index": task_id,
                    "commit": "abc1234",
                    "note": "Verified JSON-RPC roundtrip",
                    "date": "2026-12-26"
                }
            }
        });
        let complete_reply = handle_jsonrpc_line(&complete_req.to_string(), &ctx).unwrap();
        let complete_val: Value = serde_json::from_str(&complete_reply).unwrap();
        assert_eq!(complete_val["result"]["isError"], false);

        let status_reply = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"pingtodo_get_status","arguments":{}}}"#,
            &ctx,
        )
        .unwrap();
        let status_val: Value = serde_json::from_str(&status_reply).unwrap();
        assert_eq!(status_val["result"]["isError"], false);

        let _ = fs::remove_dir_all(&dir);
    }
}
