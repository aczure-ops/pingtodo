//! `--demo` isolated virtual sandbox generator (PRD 3.2.4 F4).
//!
//! Creates a realistic, physically isolated temporary workspace containing:
//! - 4 real Git repositories and 7 multi-tool worktrees covering Red (stale dirty >24h,
//!   detached HEAD with dirty file, missing-dir orphan), Yellow (unpushed ahead=2), and
//!   Green (clean synced) states;
//! - `<sandbox>/notes/todo-YYYY-MM-DD.md` with P0/P1/P2 tasks including a `carry:3` 3-day
//!   triage item;
//! - `<sandbox>/notes/ops-daily.md` with `[!CRITICAL]` and `[!WARNING]` GFM alerts;
//! - Isolated `<sandbox>/config.json` and `sidecar-demo.sock` path (never touches real
//!   `~/.sidecar/config.json` or user repositories).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use chrono::{Duration as ChronoDuration, Local};

use crate::{AppConfig, BrandConfig, Result, SidecarError, DEFAULT_DAY_ROLLOVER_HOUR};

/// Handle to a generated `--demo` sandbox directory and its isolated configuration.
#[derive(Debug, Clone)]
pub struct DemoSandbox {
    pub root: PathBuf,
    pub repos_dir: PathBuf,
    pub notes_dir: PathBuf,
    pub config_path: PathBuf,
    pub socket_path: PathBuf,
    pub config: AppConfig,
    pub repos_created: usize,
    pub worktrees_created: usize,
}

impl DemoSandbox {
    /// Build a complete, isolated `--demo` sandbox.
    ///
    /// If `base_dir` is `None`, creates a uniquely named directory under `std::env::temp_dir()`.
    pub fn create(base_dir: Option<&Path>) -> Result<Self> {
        let root = match base_dir {
            Some(dir) => {
                fs::create_dir_all(dir)?;
                dunce::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
            }
            None => {
                let unique = format!("pingtodo-demo-{}", uuid::Uuid::new_v4().simple());
                let p = std::env::temp_dir().join(unique);
                fs::create_dir_all(&p)?;
                dunce::canonicalize(&p).unwrap_or(p)
            }
        };

        let remotes_dir = root.join(".demo-remotes");
        let repos_dir = root.join("repos");
        let notes_dir = root.join("notes");
        fs::create_dir_all(&remotes_dir)?;
        fs::create_dir_all(&repos_dir)?;
        fs::create_dir_all(&notes_dir)?;

        // 1. Repo 1: `payment-gateway` (main clean Green + `.claude/worktrees/fix-stripe-webhook` dirty Red/Yellow)
        let payment_repo = init_repo_with_remote(
            &repos_dir.join("payment-gateway"),
            &remotes_dir.join("payment-gateway.git"),
            "init: bootstrap payment gateway",
        )?;
        let claude_wt = payment_repo
            .join(".claude")
            .join("worktrees")
            .join("fix-stripe-webhook");
        fs::create_dir_all(claude_wt.parent().expect("parent"))?;
        git_cmd(
            &payment_repo,
            &[
                "worktree",
                "add",
                "-b",
                "fix-stripe-webhook",
                &claude_wt.to_string_lossy(),
            ],
        )?;
        fs::write(
            claude_wt.join("webhook_verify.rs"),
            "// wip: verify Stripe-Signature tolerance <= 300s\n",
        )?;
        fs::write(
            claude_wt.join("README.md"),
            "# payment-gateway\n\nWIP stripe replay guard\n",
        )?;

        // 2. Repo 2: `billing-api` (main clean Green + `.codex/worktrees/feat-csv-export` unpushed ahead=2 Yellow)
        let billing_repo = init_repo_with_remote(
            &repos_dir.join("billing-api"),
            &remotes_dir.join("billing-api.git"),
            "init: bootstrap billing api",
        )?;
        let codex_wt = billing_repo
            .join(".codex")
            .join("worktrees")
            .join("feat-csv-export");
        fs::create_dir_all(codex_wt.parent().expect("parent"))?;
        git_cmd(
            &billing_repo,
            &[
                "worktree",
                "add",
                "-b",
                "feat-csv-export",
                &codex_wt.to_string_lossy(),
            ],
        )?;
        git_cmd(&codex_wt, &["push", "-u", "origin", "feat-csv-export"])?;
        fs::write(codex_wt.join("csv_stream.rs"), "pub fn stream_csv() {}\n")?;
        git_cmd(&codex_wt, &["add", "csv_stream.rs"])?;
        git_cmd(
            &codex_wt,
            &["commit", "-m", "feat: add streaming CSV writer"],
        )?;
        fs::write(
            codex_wt.join("csv_stream.rs"),
            "pub fn stream_csv() { /* tenant isolation */ }\n",
        )?;
        git_cmd(&codex_wt, &["add", "csv_stream.rs"])?;
        git_cmd(
            &codex_wt,
            &["commit", "-m", "feat: enforce tenant scope on CSV export"],
        )?;

        // 3. Repo 3: `web-cockpit` (main clean + detached dirty Red R4 + missing-dir orphan Red R3)
        let web_repo = init_repo_with_remote(
            &repos_dir.join("web-cockpit"),
            &remotes_dir.join("web-cockpit.git"),
            "init: bootstrap web cockpit",
        )?;
        let detached_wt = web_repo
            .join(".vibe-kanban-workspaces")
            .join("ui-experiment");
        fs::create_dir_all(detached_wt.parent().expect("parent"))?;
        git_cmd(
            &web_repo,
            &[
                "worktree",
                "add",
                "--detach",
                &detached_wt.to_string_lossy(),
            ],
        )?;
        fs::write(
            detached_wt.join("draft.tsx"),
            "export const Draft = () => null;\n",
        )?;

        let orphan_wt = root.join("deleted-agent-wt");
        git_cmd(
            &web_repo,
            &[
                "worktree",
                "add",
                "-b",
                "chore/abandoned-agent",
                &orphan_wt.to_string_lossy(),
            ],
        )?;
        // Intentionally delete directory without `git worktree prune` -> MissingWorktreeDir Red R3.
        fs::remove_dir_all(&orphan_wt)?;

        // 4. Repo 4: `docs-site` (clean synced Green G1)
        let _docs_repo = init_repo_with_remote(
            &repos_dir.join("docs-site"),
            &remotes_dir.join("docs-site.git"),
            "docs: publish v1.0 quickstart",
        )?;

        // 5. Write logical-day todo-YYYY-MM-DD.md with carry:3 stale triage item.
        let logical_date = (Local::now()
            - ChronoDuration::hours(i64::from(DEFAULT_DAY_ROLLOVER_HOUR)))
        .format("%Y-%m-%d")
        .to_string();
        let todo_path = notes_dir.join(format!("todo-{logical_date}.md"));
        let todo_content = format!(
            "# Todo {logical_date}\n\n\
            > Demo sandbox mode — isolated from your real repositories and notes.\n\n\
            ## P0\n\
            - [~] 修复 Stripe 回调签名重放校验 #security @payment-gateway/fix-stripe-webhook <!-- id:t-8f3a carry:1 -->\n\
              - 注意检查 `Stripe-Signature` 时间戳容差不能超过 300s\n\
            - [ ] 重构全站权限 RBAC 模型 #arch <!-- id:t-90e2 carry:3 -->\n\
            - [x] 补齐多租户账单导出 CSV 流式接口 #billing @billing-api/feat-csv-export `commit:a1b2c3d` <!-- id:t-4c19 -->\n\n\
            ## P1\n\
            - [ ] 核对 12 月 CDN 流量账单异常峰值 #ops <!-- id:t-3b12 carry:0 -->\n\n\
            ## P2\n\
            - [-] ~~调研自建 Kubernetes 集群~~ <!-- id:t-11ab carry:3 triage:dropped -->\n"
        );
        fs::write(&todo_path, todo_content)?;

        // 6. Write ops-daily.md with [!CRITICAL] and [!WARNING] GFM alert blocks.
        let ops_path = notes_dir.join("ops-daily.md");
        let ops_content = format!(
            "# Ops Daily {logical_date}\n\n\
            > [!CRITICAL] Stripe Webhook 502 激增 @payment-gateway\n\
            > 过去 15 分钟回调失败率上升至 8.4%，请优先检查签名校验超时配置。\n\n\
            > [!WARNING] 账单导出队列积压超过 200 条 @billing-api\n\
            > 建议合入流式 CSV 导出分支后观察 Worker 内存水位。\n"
        );
        fs::write(&ops_path, ops_content)?;

        // 6b. Write a realistic demo delivery artifact for the "Waiting on You" review inbox.
        let demo_review_path = notes_dir.join("transit_check_preview.md");
        let demo_review_content = "# 支付回调幂等与签名容差方案预览\n\n\
            > Demo 演示交付物：默认停留在右侧「待你验收」收件箱，零污染你的正式 `todo.md`。\n\n\
            - 校验 `Stripe-Signature` 时间戳容差 `<= 300s`\n\
            - 增加事件 ID 幂等去重窗口（24h）\n\
            - 补齐 502 重试积压监控告警阈值\n";
        fs::write(&demo_review_path, demo_review_content)?;

        // 7. Write isolated sandbox config.json.
        let config = AppConfig {
            scan_roots: vec![repos_dir.clone()],
            notes_dir: Some(notes_dir.clone()),
            ..AppConfig::default()
        };
        let config_path = root.join(BrandConfig::CONFIG_FILE_NAME);
        let config_json = serde_json::to_string_pretty(&config)?;
        fs::write(&config_path, config_json)?;

        let socket_path = BrandConfig::demo_unix_socket_path(&root);

        Ok(Self {
            root,
            repos_dir,
            notes_dir,
            config_path,
            socket_path,
            config,
            repos_created: 4,
            worktrees_created: 8, // 4 main + 4 linked (1 claude, 1 codex, 1 detached vibe, 1 orphan)
        })
    }

    /// Remove the entire temporary sandbox directory cleanly.
    pub fn cleanup(&self) -> Result<()> {
        if self.root.exists() {
            fs::remove_dir_all(&self.root)?;
        }
        Ok(())
    }
}

fn init_repo_with_remote(
    repo_dir: &Path,
    bare_remote: &Path,
    initial_msg: &str,
) -> Result<PathBuf> {
    fs::create_dir_all(bare_remote)?;
    git_cmd(bare_remote, &["init", "--bare", "-q"])?;

    fs::create_dir_all(repo_dir)?;
    git_cmd(repo_dir, &["init", "-q", "-b", "main"])?;
    // Ignore nested agent worktree containers in the main repo so main stays Green (clean).
    let exclude_path = repo_dir.join(".git").join("info").join("exclude");
    if let Some(parent) = exclude_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(
        &exclude_path,
        ".claude/\n.codex/\n.vibe-kanban-workspaces/\n.cursor/\n.grok-build/\n",
    )?;
    fs::write(
        repo_dir.join("README.md"),
        format!(
            "# {}\n",
            repo_dir.file_name().unwrap_or_default().to_string_lossy()
        ),
    )?;
    git_cmd(repo_dir, &["add", "README.md"])?;
    git_cmd(repo_dir, &["commit", "-q", "-m", initial_msg])?;
    git_cmd(
        repo_dir,
        &["remote", "add", "origin", &bare_remote.to_string_lossy()],
    )?;
    git_cmd(repo_dir, &["push", "-q", "-u", "origin", "main"])?;

    Ok(dunce::canonicalize(repo_dir).unwrap_or_else(|_| repo_dir.to_path_buf()))
}

fn git_cmd(cwd: &Path, args: &[&str]) -> Result<()> {
    let mut cmd = Command::new("git");
    crate::apply_no_window(&mut cmd);
    let output = cmd
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "PingTodo Demo")
        .env("GIT_AUTHOR_EMAIL", "demo@pingtodo.local")
        .env("GIT_COMMITTER_NAME", "PingTodo Demo")
        .env("GIT_COMMITTER_EMAIL", "demo@pingtodo.local")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", crate::NULL_DEVICE_PATH)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;

    if !output.status.success() {
        return Err(SidecarError::GitContext(format!(
            "demo git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}
