//! Embedded single-binary atomic CLI (`pingtodo`) for PingTodo.
//!
//! Supports `init`, `list`, `add`, `doing`, `done`, `ship-log`, `demo`, and `lan`
//! with standardized exit codes (`0..=7`) and dual-mode IPC / offline `direct_lock` routing.

mod client;
mod hook_handler;
mod mcp_server;

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use serde_json::json;

use sidecar_core::bridge_init::{run_bridge_init, BridgeInitOptions};
use sidecar_core::{BrandConfig, IpcMode, IpcRequest, IpcResponse, Result, SidecarError};

use crate::client::{
    detect_cwd_repo_binding, detect_git_toplevel, format_response, parse_priority,
    parse_repo_binding, parse_status_filter, resolve_commit_sha, CliContext,
};

#[derive(Debug, Parser)]
#[command(
    name = BrandConfig::CLI_BIN_NAME,
    version,
    about = "Atomic local Todo & multi-worktree CLI"
)]
struct Cli {
    /// Emit machine-readable JSON output to stdout.
    #[arg(long, global = true)]
    json: bool,

    /// Override the notes directory from config.
    #[arg(long, global = true, value_name = "PATH")]
    notes_dir: Option<PathBuf>,

    /// Enable verbose diagnostic output on stderr.
    #[arg(long, global = true)]
    verbose: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Idempotently inject AGENTS.md, CLAUDE.md @AGENTS.md bridge, and optional hooks.
    Init {
        /// Target user home directory instead of current git repository.
        #[arg(long)]
        global: bool,

        /// Comma-separated agent hooks to configure (claude,codex,cursor).
        #[arg(long, value_delimiter = ',')]
        hooks: Vec<String>,

        /// Run non-interactively with defaults.
        #[arg(long)]
        non_interactive: bool,

        /// Idempotently remove injected managed blocks, imports, and hooks.
        #[arg(long)]
        uninstall: bool,

        /// Show planned actions without modifying files.
        #[arg(long)]
        dry_run: bool,
    },

    /// List todos for the current logical day (or --date).
    List {
        /// Logical date (YYYY-MM-DD). Defaults to current logical day (04:00 rollover).
        #[arg(long)]
        date: Option<String>,

        /// Filter by status: pending|doing|done|dropped|all.
        #[arg(long, default_value = "all")]
        status: String,

        /// Filter by priority: P0|P1|P2.
        #[arg(long)]
        priority: Option<String>,
    },

    /// Atomically add a new todo to the current logical day's Markdown file.
    Add {
        /// Task title text.
        title: String,

        /// Task priority (P0, P1, P2).
        #[arg(short = 'p', long, default_value = "P1")]
        priority: String,

        /// Explicit repo/branch binding (e.g. payment-gateway/fix-stripe).
        #[arg(long)]
        repo: Option<String>,

        /// Auto-detect @repo/branch from current Git worktree if --repo is omitted.
        #[arg(long)]
        auto_repo: bool,

        /// Attach one or more #tags.
        #[arg(long = "tag")]
        tags: Vec<String>,

        /// Logical date override (YYYY-MM-DD).
        #[arg(long)]
        date: Option<String>,
    },

    /// Mark a task as in-progress (`- [~]`) and optionally bind @repo/branch.
    Doing {
        /// Persistent task ID (e.g. t-8f3a) or 1-based display index.
        id_or_index: String,

        /// Explicit repo/branch binding; defaults to current worktree if inside a Git repo.
        #[arg(long)]
        branch: Option<String>,

        /// Logical date override (YYYY-MM-DD).
        #[arg(long)]
        date: Option<String>,
    },

    /// Mark a task as completed (`- [x]`), optionally attaching a commit SHA and sub-note.
    Done {
        /// Persistent task ID (e.g. t-8f3a) or 1-based display index.
        id_or_index: String,

        /// Commit SHA or `HEAD` to resolve current worktree HEAD short SHA.
        #[arg(long)]
        commit: Option<String>,

        /// Optional indented sub-note appended beneath the task.
        #[arg(long)]
        note: Option<String>,

        /// Logical date override (YYYY-MM-DD).
        #[arg(long)]
        date: Option<String>,
    },

    /// Synthesize deterministic evening Ship Log for the logical day window.
    ShipLog {
        /// Logical date (YYYY-MM-DD).
        #[arg(long)]
        date: Option<String>,

        /// Filter commits by author email.
        #[arg(long)]
        author: Option<String>,

        /// Output format: md|json.
        #[arg(long, default_value = "md")]
        format: String,

        /// Copy generated Markdown to system clipboard (`pbcopy` on macOS, PowerShell/`clip.exe` on Windows).
        #[arg(long)]
        copy: bool,
    },

    /// Create or clean up an isolated `--demo` sandbox directory.
    Demo {
        /// Custom directory for the demo sandbox.
        #[arg(long)]
        dir: Option<PathBuf>,

        /// Remove the demo sandbox directory.
        #[arg(long)]
        cleanup: bool,
    },

    /// Control the desktop daemon's read-only LAN QR dashboard (requires running daemon).
    Lan {
        /// Enable LAN read-only dashboard.
        #[arg(long, conflicts_with = "disable")]
        enable: bool,

        /// Disable LAN read-only dashboard.
        #[arg(long, conflicts_with = "enable")]
        disable: bool,

        /// Query current LAN dashboard status.
        #[arg(long)]
        status: bool,

        /// Optional port override.
        #[arg(long)]
        port: Option<u16>,

        /// Session TTL in minutes (default 120, max 240).
        #[arg(long)]
        ttl: Option<u32>,
    },

    /// Run a standard JSON-RPC 2.0 stdio MCP Server exposing PingTodo Todo & Status tools.
    Mcp,

    /// Fail-open lifecycle hook endpoint invoked by Claude Code, Codex CLI, or Cursor.
    Hook {
        /// Originating agent (claude|codex|cursor).
        #[arg(long)]
        agent: String,

        /// Lifecycle event name (prompt|tool|stop).
        #[arg(long)]
        event: String,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok((output, exit_code)) => {
            if !output.is_empty() {
                println!("{output}");
            }
            ExitCode::from(exit_code as u8)
        }
        Err((err, as_json)) => {
            let code = err.exit_code();
            if as_json {
                let resp = IpcResponse::from_error(&err);
                if let Ok(s) = serde_json::to_string(&resp) {
                    println!("{s}");
                }
            } else {
                eprintln!("Error [{}]: {}", err.error_code(), err);
            }
            ExitCode::from(code as u8)
        }
    }
}

fn run(cli: Cli) -> std::result::Result<(String, i32), (SidecarError, bool)> {
    let as_json = cli.json;
    match execute_command(cli) {
        Ok((out, code)) => Ok((out, code)),
        Err(err) => Err((err, as_json)),
    }
}

fn execute_command(cli: Cli) -> Result<(String, i32)> {
    // Fail-open fast path for `tb hook`: never fail on cwd lookup or config errors.
    if let Commands::Hook { agent, event } = cli.command {
        hook_handler::run_hook(&agent, &event);
        return Ok((String::new(), 0));
    }

    let cwd = std::env::current_dir()?;

    match cli.command {
        Commands::Init {
            global,
            hooks,
            non_interactive: _,
            uninstall,
            dry_run,
        } => {
            let target_dir = if global {
                sidecar_core::markdown_patch::resolve_home_dir()?
            } else {
                detect_git_toplevel(&cwd).unwrap_or(cwd)
            };

            let report = run_bridge_init(&BridgeInitOptions {
                target_dir,
                hooks,
                uninstall,
                dry_run,
            })?;
            let resp = IpcResponse::success(IpcMode::DirectLock, serde_json::to_value(&report)?);
            Ok((format_response(&resp, cli.json), 0))
        }

        Commands::List {
            date,
            status,
            priority,
        } => {
            let ctx = CliContext::discover(cli.notes_dir)?;
            let status_filter = parse_status_filter(&status)?;
            let priority_filter = match priority {
                Some(p) => Some(parse_priority(&p)?),
                None => None,
            };
            let resp = ctx.execute(IpcRequest::ListTodos {
                date,
                status: status_filter,
                priority: priority_filter,
            })?;
            if !resp.ok {
                return Ok((format_response(&resp, cli.json), exit_code_from_resp(&resp)));
            }
            if cli.json {
                Ok((format_response(&resp, true), 0))
            } else {
                Ok((render_todo_list_table(&resp), 0))
            }
        }

        Commands::Add {
            title,
            priority,
            repo,
            auto_repo,
            tags,
            date,
        } => {
            let ctx = CliContext::discover(cli.notes_dir)?;
            let prio = parse_priority(&priority)?;
            let repo_binding = match repo {
                Some(r) => Some(parse_repo_binding(&r)?),
                None if auto_repo => detect_cwd_repo_binding(&cwd),
                None => None,
            };
            let resp = ctx.execute(IpcRequest::AddTodo {
                title,
                priority: prio,
                repo_binding,
                tags,
                date,
            })?;
            let code = if resp.ok {
                0
            } else {
                exit_code_from_resp(&resp)
            };
            Ok((format_response(&resp, cli.json), code))
        }

        Commands::Doing {
            id_or_index,
            branch,
            date,
        } => {
            let ctx = CliContext::discover(cli.notes_dir)?;
            let repo_binding = match branch {
                Some(b) => Some(parse_repo_binding(&b)?),
                None => detect_cwd_repo_binding(&cwd),
            };
            let resp = ctx.execute(IpcRequest::MarkDoing {
                id_or_index,
                repo_binding,
                date,
            })?;
            let code = if resp.ok {
                0
            } else {
                exit_code_from_resp(&resp)
            };
            Ok((format_response(&resp, cli.json), code))
        }

        Commands::Done {
            id_or_index,
            commit,
            note,
            date,
        } => {
            let ctx = CliContext::discover(cli.notes_dir)?;
            let resolved_commit = match commit {
                Some(c) => Some(resolve_commit_sha(&cwd, &c)?),
                None => None,
            };
            let resp = ctx.execute(IpcRequest::MarkDone {
                id_or_index,
                commit_sha: resolved_commit,
                note,
                date,
            })?;
            let code = if resp.ok {
                0
            } else {
                exit_code_from_resp(&resp)
            };
            Ok((format_response(&resp, cli.json), code))
        }

        Commands::ShipLog {
            date,
            author,
            format,
            copy,
        } => {
            let ctx = CliContext::discover(cli.notes_dir)?;
            let resp = ctx.execute(IpcRequest::ShipLog { date, author })?;
            if !resp.ok {
                return Ok((format_response(&resp, cli.json), exit_code_from_resp(&resp)));
            }
            if copy {
                if let Some(md) = resp
                    .data
                    .as_ref()
                    .and_then(|d| d.get("markdown"))
                    .and_then(|v| v.as_str())
                {
                    let _ = copy_to_clipboard(md);
                }
            }
            let emit_json = cli.json || format.eq_ignore_ascii_case("json");
            Ok((format_response(&resp, emit_json), 0))
        }

        Commands::Demo { dir, cleanup } => {
            let sandbox_root = dir.unwrap_or_else(|| {
                std::env::temp_dir().join(format!(
                    "{}-demo-sandbox",
                    BrandConfig::APP_DISPLAY_NAME.to_ascii_lowercase()
                ))
            });
            if cleanup {
                if sandbox_root.exists() {
                    fs::remove_dir_all(&sandbox_root)?;
                }
                let resp = IpcResponse::success(
                    IpcMode::DirectLock,
                    json!({
                        "sandbox_root": sandbox_root.to_string_lossy(),
                        "cleaned": true,
                    }),
                );
                return Ok((format_response(&resp, cli.json), 0));
            }
            fs::create_dir_all(&sandbox_root)?;
            let resp = IpcResponse::success(
                IpcMode::DirectLock,
                json!({
                    "sandbox_root": sandbox_root.to_string_lossy(),
                    "socket_path": BrandConfig::demo_unix_socket_path(&sandbox_root).to_string_lossy(),
                }),
            );
            Ok((format_response(&resp, cli.json), 0))
        }

        Commands::Lan {
            enable,
            disable,
            status: _,
            port,
            ttl,
        } => {
            let ctx = CliContext::discover(cli.notes_dir)?;
            let enable_opt = if enable {
                Some(true)
            } else if disable {
                Some(false)
            } else {
                None
            };
            let resp = ctx.execute(IpcRequest::LanControl {
                enable: enable_opt,
                port,
                ttl_minutes: ttl,
            })?;
            let code = if resp.ok {
                0
            } else {
                exit_code_from_resp(&resp)
            };
            Ok((format_response(&resp, cli.json), code))
        }

        Commands::Mcp => {
            let ctx = CliContext::discover(cli.notes_dir)?;
            mcp_server::run_stdio_server(&ctx)?;
            Ok((String::new(), 0))
        }

        Commands::Hook { .. } => unreachable!("handled in fast path"),
    }
}

fn exit_code_from_resp(resp: &IpcResponse) -> i32 {
    match resp.error.as_ref().map(|e| e.code.as_str()) {
        Some("ERR_INVALID_ARGS" | "ERR_INSECURE_WEBHOOK_URL") => 2,
        Some("ERR_TASK_NOT_FOUND") => 3,
        Some("ERR_CONCURRENT_MODIFICATION") => 4,
        Some("ERR_NOT_INITIALIZED") => 5,
        Some("ERR_GIT_CONTEXT" | "GIT_PROBE_TIMEOUT_3S") => 6,
        Some("ERR_DAEMON_REQUIRED") => 7,
        _ => 1,
    }
}

fn render_todo_list_table(resp: &IpcResponse) -> String {
    let Some(data) = &resp.data else {
        return String::new();
    };
    let date = data.get("date").and_then(|v| v.as_str()).unwrap_or("");
    let items = data
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut out = format!("Todo {date} ({} items)\n", items.len());
    for item in items {
        let idx = item
            .get("display_index")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let prio = item
            .get("priority")
            .and_then(|v| v.as_str())
            .unwrap_or("P1");
        let status = item
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("pending");
        let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let mark = match status {
            "doing" => "[~]",
            "done" => "[x]",
            "dropped" => "[-]",
            _ => "[ ]",
        };
        out.push_str(&format!("{idx:>2}. {mark} [{prio}] ({id}) {title}\n"));
    }
    out.trim_end().to_string()
}

fn copy_to_clipboard(text: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let mut child = Command::new("pbcopy")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(text.as_bytes())?;
        }
        let _ = child.wait();
    }
    #[cfg(target_os = "windows")]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let mut ps = Command::new("powershell.exe");
        sidecar_core::apply_no_window(&mut ps);
        ps.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::InputEncoding = [System.Text.Encoding]::UTF8; Set-Clipboard -Value ([Console]::In.ReadToEnd())",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

        let ps_ok = match ps.spawn() {
            Ok(mut child) => {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                matches!(child.wait(), Ok(s) if s.success())
            }
            Err(_) => false,
        };

        if !ps_ok {
            let mut clip = Command::new("clip.exe");
            sidecar_core::apply_no_window(&mut clip);
            let mut child = clip
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(text.as_bytes())?;
            }
            let _ = child.wait();
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = text;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(1);

    struct TestDir {
        path: PathBuf,
    }

    impl TestDir {
        fn new() -> Self {
            let n = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("tb-cli-test-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create test dir");
            Self { path }
        }

        fn path(&self) -> &std::path::Path {
            &self.path
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn cli_offline_add_doing_done_list_roundtrip() {
        let tmp = TestDir::new();
        let notes = tmp.path().to_path_buf();

        // Add P0 task
        let cli_add = Cli::parse_from([
            BrandConfig::CLI_BIN_NAME,
            "--json",
            "--notes-dir",
            notes.to_str().unwrap(),
            "add",
            "Fix Stripe webhook timeout",
            "-p",
            "P0",
            "--tag",
            "billing",
            "--date",
            "2026-12-25",
        ]);
        let (out_add, code_add) = run(cli_add).expect("add should succeed");
        assert_eq!(code_add, 0);
        let v_add: serde_json::Value = serde_json::from_str(&out_add).expect("valid json");
        assert_eq!(v_add["ok"], true);
        assert_eq!(v_add["mode"], "direct_lock");
        let task_id = v_add["data"]["item"]["id"].as_str().unwrap().to_string();

        // Mark doing
        let cli_doing = Cli::parse_from([
            BrandConfig::CLI_BIN_NAME,
            "--json",
            "--notes-dir",
            notes.to_str().unwrap(),
            "doing",
            &task_id,
            "--branch",
            "payment/feat-stripe",
            "--date",
            "2026-12-25",
        ]);
        let (out_doing, code_doing) = run(cli_doing).expect("doing should succeed");
        assert_eq!(code_doing, 0);
        let v_doing: serde_json::Value = serde_json::from_str(&out_doing).expect("valid json");
        assert_eq!(v_doing["data"]["item"]["status"], "doing");
        assert_eq!(
            v_doing["data"]["item"]["repo_binding"]["branch"],
            "feat-stripe"
        );

        // Mark done with commit and note
        let cli_done = Cli::parse_from([
            BrandConfig::CLI_BIN_NAME,
            "--json",
            "--notes-dir",
            notes.to_str().unwrap(),
            "done",
            &task_id,
            "--commit",
            "9f8e7d6",
            "--note",
            "Verified retry idempotency",
            "--date",
            "2026-12-25",
        ]);
        let (out_done, code_done) = run(cli_done).expect("done should succeed");
        assert_eq!(code_done, 0);
        let v_done: serde_json::Value = serde_json::from_str(&out_done).expect("valid json");
        assert_eq!(v_done["data"]["item"]["status"], "done");
        assert_eq!(v_done["data"]["item"]["commit_sha"], "9f8e7d6");

        // Invalid task ID returns exit code 3
        let cli_missing = Cli::parse_from([
            BrandConfig::CLI_BIN_NAME,
            "--json",
            "--notes-dir",
            notes.to_str().unwrap(),
            "done",
            "t-nonexistent",
            "--date",
            "2026-12-25",
        ]);
        let err = run(cli_missing).expect_err("missing task should fail");
        assert_eq!(err.0.exit_code(), 3);
        assert_eq!(err.0.error_code(), "ERR_TASK_NOT_FOUND");
    }

    #[test]
    fn cli_lan_without_daemon_returns_exit_code_7() {
        let tmp = TestDir::new();
        let cli_lan = Cli::parse_from([
            BrandConfig::CLI_BIN_NAME,
            "--json",
            "--notes-dir",
            tmp.path().to_str().unwrap(),
            "lan",
            "--enable",
        ]);
        let err = run(cli_lan).expect_err("lan requires daemon");
        assert_eq!(err.0.exit_code(), 7);
        assert_eq!(err.0.error_code(), "ERR_DAEMON_REQUIRED");
    }
}
