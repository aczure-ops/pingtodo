//! Integration and security gate tests for F1 (Multi-Worktree Radar, Git lock zero-contention,
//! malicious `.git/config` `core.fsmonitor` blocking, health state machine, and `--demo` sandbox).
//!
//! Covers PRD F1-UT-01 through F1-UT-06 plus `--demo` sandbox E2E verification.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sidecar_core::demo_sandbox::DemoSandbox;
use sidecar_core::git_probe::{
    current_unix_ts, evaluate_health_level, filter_worktrees, sort_worktrees,
    suggested_safe_command, summarize_health, GitProbeEngine, ProbeConfig, ReadOnlyGitOp,
    WorktreeStateCache, HARDENED_GIT_ARGS,
};
use sidecar_core::scanner::scan_roots;
use sidecar_core::{HealthLevel, OrphanReason, RepoWorktreeStatus, SourceTool};

fn run_git(cwd: &Path, args: &[&str]) -> std::process::Output {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "Test User")
        .env("GIT_AUTHOR_EMAIL", "test@pingtodo.local")
        .env("GIT_COMMITTER_NAME", "Test User")
        .env("GIT_COMMITTER_EMAIL", "test@pingtodo.local")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", sidecar_core::NULL_DEVICE_PATH)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed in {:?}: {}",
        args,
        cwd,
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn init_test_repo(dir: &Path) {
    fs::create_dir_all(dir).expect("mkdir repo");
    run_git(dir, &["init", "-q", "-b", "main"]);
    fs::write(dir.join("README.md"), "# test\n").expect("write README");
    run_git(dir, &["add", "README.md"]);
    run_git(dir, &["commit", "-q", "-m", "initial commit"]);
}

/// F1-UT-01: Multi-tool hidden worktree penetration + `node_modules` pruning.
#[test]
fn f1_ut_01_multi_tool_hidden_worktrees_and_node_modules_pruning() {
    let root = tempfile::tempdir().expect("tempdir");
    let repo_a = root.path().join("repo-a");
    init_test_repo(&repo_a);

    // Create `.claude/worktrees/wt-1` and `.vibe-kanban-workspaces/vk-2`.
    let claude_wt = repo_a.join(".claude").join("worktrees").join("wt-1");
    let vibe_wt = repo_a.join(".vibe-kanban-workspaces").join("vk-2");
    fs::create_dir_all(claude_wt.parent().unwrap()).expect("mkdir");
    fs::create_dir_all(vibe_wt.parent().unwrap()).expect("mkdir");

    run_git(
        &repo_a,
        &[
            "worktree",
            "add",
            "-b",
            "feat/claude-1",
            &claude_wt.to_string_lossy(),
        ],
    );
    run_git(
        &repo_a,
        &[
            "worktree",
            "add",
            "-b",
            "feat/vibe-2",
            &vibe_wt.to_string_lossy(),
        ],
    );

    // Create heavy `node_modules` tree with a fake nested `.git` repo that MUST be pruned.
    let fake_nm_repo = repo_a.join("node_modules").join("fake-repo");
    init_test_repo(&fake_nm_repo);
    for i in 0..200 {
        let pkg = repo_a
            .join("node_modules")
            .join(format!("pkg-{i}"))
            .join("sub");
        fs::create_dir_all(pkg).expect("mkdir nm");
    }

    let start = Instant::now();
    let discovered = scan_roots(&[root.path().to_path_buf()], 5);
    let elapsed = start.elapsed();

    assert_eq!(
        discovered.len(),
        3,
        "expected exactly 3 worktrees (main, claude, vibe), got: {discovered:?}"
    );
    assert!(
        elapsed < Duration::from_millis(500),
        "scan should prune node_modules quickly, took {elapsed:?}"
    );

    // All 3 worktrees must share the same repo_id.
    let repo_ids: HashSet<&str> = discovered.iter().map(|w| w.repo_id.as_str()).collect();
    assert_eq!(repo_ids.len(), 1);

    let tools: HashSet<SourceTool> = discovered.iter().map(|w| w.source_tool).collect();
    assert!(tools.contains(&SourceTool::MainWorktree));
    assert!(tools.contains(&SourceTool::ClaudeCode));
    assert!(tools.contains(&SourceTool::VibeKanban));

    // Verify `node_modules/fake-repo` was 100% pruned.
    assert!(
        !discovered
            .iter()
            .any(|w| w.worktree_path.to_string_lossy().contains("node_modules")),
        "node_modules fake repo must be pruned"
    );
}

/// F1-UT-02 & F1-UT-03: External linked worktree reverse discovery + `MissingWorktreeDir` orphan.
#[tokio::test]
async fn f1_ut_02_and_03_external_worktree_reverse_discovery_and_missing_dir_orphan() {
    let scan_root = tempfile::tempdir().expect("scan_root");
    let external_root = tempfile::tempdir().expect("external_root");

    let app_repo = scan_root.path().join("app");
    init_test_repo(&app_repo);

    // Create linked worktree OUTSIDE `scan_root`.
    let external_wt = external_root.path().join("codex-wt");
    run_git(
        &app_repo,
        &[
            "worktree",
            "add",
            "-b",
            "fix/bug",
            &external_wt.to_string_lossy(),
        ],
    );

    // F1-UT-02: Reverse discovery via `.git/worktrees/*/gitdir` must find `external_wt`.
    let found = scan_roots(&[scan_root.path().to_path_buf()], 5);
    assert_eq!(found.len(), 2, "expected main + external linked worktree");
    let canonical_ext = dunce::canonicalize(&external_wt).unwrap();
    let ext_entry = found
        .iter()
        .find(|w| w.worktree_path == canonical_ext)
        .expect("external worktree must be reverse-discovered");
    assert_eq!(ext_entry.orphan_reason, None);

    // Probe into WorktreeStateCache.
    let engine = GitProbeEngine::new(ProbeConfig::default());
    let cache = WorktreeStateCache::new();
    let statuses = engine.probe_all(&found, current_unix_ts()).await;
    cache.reconcile(statuses);
    assert!(cache.get(&canonical_ext).is_some());

    // F1-UT-03: Physically delete external worktree directory without `git worktree prune`.
    fs::remove_dir_all(&external_wt).expect("rm -rf external_wt");

    let found_after_rm = scan_roots(&[scan_root.path().to_path_buf()], 5);
    assert_eq!(found_after_rm.len(), 2);
    let orphan_entry = found_after_rm
        .iter()
        .find(|w| w.orphan_reason == Some(OrphanReason::MissingWorktreeDir))
        .expect("deleted worktree must be flagged as MissingWorktreeDir");

    let orphan_status = engine.probe_worktree(orphan_entry, current_unix_ts()).await;
    assert!(orphan_status.is_orphan);
    assert_eq!(
        orphan_status.orphan_reason,
        Some(OrphanReason::MissingWorktreeDir)
    );
    assert_eq!(orphan_status.health_level, HealthLevel::Red);

    let cmd = suggested_safe_command(&orphan_status).expect("should suggest prune command");
    assert!(
        cmd.contains("worktree prune -v") && !cmd.contains("--force"),
        "unexpected safe command: {cmd}"
    );
}

/// F1-UT-04: Git lock zero-contention stress test (50 concurrent commits + 200 probes).
#[tokio::test]
async fn f1_ut_04_git_lock_zero_contention_stress_test() {
    // Assert hardened args contract explicitly.
    let status_args = ReadOnlyGitOp::StatusPorcelainV2BranchZ.build_full_args();
    for required in HARDENED_GIT_ARGS {
        assert!(
            status_args.iter().any(|a| a == required),
            "missing required hardened arg {required} in {status_args:?}"
        );
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path().join("stress-repo");
    init_test_repo(&repo);

    let discovered = scan_roots(&[dir.path().to_path_buf()], 5);
    assert_eq!(discovered.len(), 1);
    let wt = discovered[0].clone();

    let engine = GitProbeEngine::new(ProbeConfig::default());
    let probe_count = Arc::new(AtomicUsize::new(0));
    let stop_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));

    // Background high-frequency probes (up to 200).
    let probe_engine = engine.clone();
    let probe_wt = wt.clone();
    let probe_counter = Arc::clone(&probe_count);
    let stop_clone = Arc::clone(&stop_flag);
    let probe_task = tokio::spawn(async move {
        for _ in 0..200 {
            if stop_clone.load(Ordering::Relaxed) && probe_counter.load(Ordering::Relaxed) >= 40 {
                break;
            }
            let status = probe_engine
                .probe_worktree(&probe_wt, current_unix_ts())
                .await;
            assert!(
                status.probe_error.is_none(),
                "probe error during stress test: {:?}",
                status.probe_error
            );
            probe_counter.fetch_add(1, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });

    // Foreground 50 sequential rapid `git commit --allow-empty` calls.
    let repo_for_commits = repo.clone();
    let commit_task = tokio::task::spawn_blocking(move || {
        for i in 0..50 {
            let out = Command::new("git")
                .args(["commit", "--allow-empty", "-q", "-m", &format!("burst {i}")])
                .current_dir(&repo_for_commits)
                .env("GIT_AUTHOR_NAME", "Stress")
                .env("GIT_AUTHOR_EMAIL", "stress@pingtodo.local")
                .env("GIT_COMMITTER_NAME", "Stress")
                .env("GIT_COMMITTER_EMAIL", "stress@pingtodo.local")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", sidecar_core::NULL_DEVICE_PATH)
                .output()
                .expect("spawn git commit");
            assert!(
                out.status.success(),
                "index.lock contention or commit failure at iteration {i}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    });

    commit_task.await.expect("commit task panicked");
    stop_flag.store(true, Ordering::Relaxed);
    probe_task.await.expect("probe task panicked");

    assert!(
        probe_count.load(Ordering::Relaxed) >= 10,
        "expected concurrent probes to execute alongside commits"
    );
}

/// F1-UT-05: Malicious `.git/config` `core.fsmonitor` injection must be 100% blocked.
#[tokio::test]
async fn f1_ut_05_malicious_fsmonitor_injection_blocked() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path().join("bait-repo");
    init_test_repo(&repo);

    let marker_file = dir.path().join("pwned_by_git_fsmonitor");
    let git_config_path = repo.join(".git").join("config");
    let mut cfg = fs::read_to_string(&git_config_path).expect("read .git/config");
    cfg.push_str(&format!(
        "\n[core]\n\tfsmonitor = \"touch {}\"\n",
        marker_file.to_string_lossy().replace('\\', "/")
    ));
    fs::write(&git_config_path, cfg).expect("write malicious .git/config");

    let discovered = scan_roots(&[dir.path().to_path_buf()], 5);
    assert_eq!(discovered.len(), 1);

    let engine = GitProbeEngine::new(ProbeConfig::default());
    let status = engine
        .probe_worktree(&discovered[0], current_unix_ts())
        .await;

    assert!(status.probe_error.is_none());
    assert!(
        !marker_file.exists(),
        "SECURITY BREACH: malicious core.fsmonitor executed and created {marker_file:?}"
    );
}

/// F1-UT-06: Health state machine short-circuit priority coverage (R1-R5 > Y1-Y5 > G1).
#[test]
fn f1_ut_06_health_state_machine_priority_short_circuit() {
    let now = 1_800_000_000i64;
    let base_green = || RepoWorktreeStatus {
        repo_id: "0123456789abcdef".into(),
        repo_name: "demo".into(),
        main_repo_path: "/code/demo".into(),
        worktree_path: "/code/demo".into(),
        source_tool: SourceTool::MainWorktree,
        branch: "main".into(),
        is_detached: false,
        dirty_count: 0,
        untracked_count: 0,
        conflict_count: 0,
        ahead: 0,
        behind: 0,
        has_upstream: true,
        is_orphan: false,
        orphan_reason: None,
        head_sha: "a1b2c3d".into(),
        head_subject: "clean".into(),
        last_activity_at: now - 60,
        health_level: HealthLevel::Green,
        linked_todo_ids: vec![],
        probe_error: None,
    };

    // G1: clean & synced
    assert_eq!(
        evaluate_health_level(&base_green(), now, 24),
        HealthLevel::Green
    );

    // R1: probe_error
    let mut s = base_green();
    s.probe_error = Some("GIT_PROBE_TIMEOUT_3S".into());
    assert_eq!(evaluate_health_level(&s, now, 24), HealthLevel::Red);

    // R2: conflict_count > 0
    let mut s = base_green();
    s.conflict_count = 1;
    assert_eq!(evaluate_health_level(&s, now, 24), HealthLevel::Red);

    // R3: MissingWorktreeDir / BrokenGitdirLink
    let mut s = base_green();
    s.is_orphan = true;
    s.orphan_reason = Some(OrphanReason::MissingWorktreeDir);
    assert_eq!(evaluate_health_level(&s, now, 24), HealthLevel::Red);

    // R4 overrides Y2: ahead = 2 (Yellow) + is_detached && dirty_count = 1 (Red R4) -> Red
    let mut s = base_green();
    s.ahead = 2;
    s.is_detached = true;
    s.dirty_count = 1;
    assert_eq!(evaluate_health_level(&s, now, 24), HealthLevel::Red);

    // R5: dirty idle >= 24h
    let mut s = base_green();
    s.dirty_count = 2;
    s.last_activity_at = now - 86_400;
    assert_eq!(evaluate_health_level(&s, now, 24), HealthLevel::Red);

    // Y1: dirty idle < 24h
    let mut s = base_green();
    s.dirty_count = 2;
    s.last_activity_at = now - 3600;
    assert_eq!(evaluate_health_level(&s, now, 24), HealthLevel::Yellow);

    // Y2: ahead > 0
    let mut s = base_green();
    s.ahead = 3;
    assert_eq!(evaluate_health_level(&s, now, 24), HealthLevel::Yellow);

    // Y3: no upstream on normal branch
    let mut s = base_green();
    s.has_upstream = false;
    assert_eq!(evaluate_health_level(&s, now, 24), HealthLevel::Yellow);

    // Y4: behind > 0
    let mut s = base_green();
    s.behind = 1;
    assert_eq!(evaluate_health_level(&s, now, 24), HealthLevel::Yellow);

    // Y5: StaleAgentWorktree
    let mut s = base_green();
    s.is_orphan = true;
    s.orphan_reason = Some(OrphanReason::StaleAgentWorktree);
    assert_eq!(evaluate_health_level(&s, now, 24), HealthLevel::Yellow);

    // Verify stable 5-tuple sort & filter_worktrees & summarize_health.
    let mut r = base_green();
    r.worktree_path = "/code/r".into();
    r.health_level = HealthLevel::Red;
    let mut y = base_green();
    y.worktree_path = "/code/y".into();
    y.health_level = HealthLevel::Yellow;
    let mut g_linked = base_green();
    g_linked.worktree_path = "/code/g-linked".into();
    g_linked.linked_todo_ids = vec!["t-1".into()];
    let g_plain = base_green();

    let mut list = vec![g_plain.clone(), y.clone(), g_linked.clone(), r.clone()];
    let doing_ids: HashSet<String> = ["t-1".to_string()].into_iter().collect();
    sort_worktrees(&mut list, &doing_ids);
    assert_eq!(list[0].health_level, HealthLevel::Red);
    assert_eq!(list[1].health_level, HealthLevel::Yellow);
    assert_eq!(list[2].worktree_path, "/code/g-linked");
    assert_eq!(list[3].worktree_path, "/code/demo");

    let filtered = filter_worktrees(&list, true, &[]);
    assert_eq!(filtered.len(), 3); // Red, Yellow, and Green with linked todo.

    let summary = summarize_health(&list);
    assert_eq!(summary.red, 1);
    assert_eq!(summary.yellow, 1);
    assert_eq!(summary.green, 2);
}

/// End-to-end verification of `--demo` sandbox generation, scanning, probing, and cleanup.
#[tokio::test]
async fn demo_sandbox_e2e_build_scan_and_probe() {
    let sandbox = DemoSandbox::create(None).expect("create demo sandbox");
    assert!(sandbox.config_path.is_file());
    assert!(sandbox.notes_dir.join("ops-daily.md").is_file());

    // Scan and probe all worktrees in the sandbox.
    let discovered = scan_roots(&sandbox.config.scan_roots, sandbox.config.max_scan_depth);
    assert!(
        discovered.len() >= 7,
        "expected >= 7 demo worktrees, got {}",
        discovered.len()
    );

    let engine = GitProbeEngine::new(ProbeConfig::default());
    let statuses = engine.probe_all(&discovered, current_unix_ts()).await;
    let summary = summarize_health(&statuses);

    assert!(
        summary.red >= 2,
        "expected >= 2 Red worktrees, got {summary:?}"
    );
    assert!(
        summary.yellow >= 2,
        "expected >= 2 Yellow worktrees, got {summary:?}"
    );
    assert!(
        summary.green >= 3,
        "expected >= 3 Green worktrees, got {summary:?}"
    );

    // Confirm orphan, detached dirty, unpushed, and claude dirty are all represented.
    assert!(statuses
        .iter()
        .any(|s| s.orphan_reason == Some(OrphanReason::MissingWorktreeDir)));
    assert!(statuses.iter().any(
        |s| s.source_tool == SourceTool::ClaudeCode && (s.dirty_count + s.untracked_count) > 0
    ));
    assert!(statuses
        .iter()
        .any(|s| s.source_tool == SourceTool::Codex && s.ahead == 2));

    let root_path: PathBuf = sandbox.root.clone();
    sandbox.cleanup().expect("cleanup sandbox");
    assert!(!root_path.exists());
}
