//! Core contract and concurrency stress test suite for `sidecar-core`:
//! 1. Complex GFM sample 100% lossless line-level byte preservation (Frontmatter, tables,
//!    code blocks, 3 consecutive blank lines, HTML comments, indented sub-notes, Chinese/Emoji, CRLF).
//! 2. 100 concurrent writes + interleaved external editor modifications stress test.
//! 3. 04:00 logical day boundary & `carry >= 3` three-branch triage (Split / ArchiveIcebox / Drop).
//! 4. `tb init` idempotent `@AGENTS.md` injection (3x zero-destruction) & `--uninstall`.
//! 5. AES-256-GCM roundtrip, AAD tamper detection, 64 KB pruning & default zero-egress.
//! 6. Read-only `ops-daily.md` parsing & P0 promotion + UDS IPC (`0600`) roundtrip.

use std::collections::HashSet;
use std::fs;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use chrono::{Local, NaiveDate, TimeZone};
use serde_json::json;
use tempfile::TempDir;

use sidecar_core::bridge_init::{
    run_bridge_init, AgentsMdAction, BridgeInitOptions, ClaudeMdAction,
};
use sidecar_core::carryover::{
    apply_carryover_decision, carryover_into_empty_today, icebox_file_path, rollover_if_needed,
};
use sidecar_core::ipc_protocol::{UnixIpcClient, DEFAULT_IPC_TIMEOUT};
use sidecar_core::markdown_patch::{
    atomic_write_bytes, logical_date_for, sha256_hex, todo_file_path, AddTodoRequest,
    PatchTodoRequest, SelfWriteHashGuard, TodoStore,
};
use sidecar_core::ops_reader::{
    ops_daily_file_path, promote_ops_alert_to_p0, read_ops_daily, read_ops_daily_for_date,
    resolve_ops_daily_path,
};
use sidecar_core::scanner::discover_suggested_roots;
use sidecar_core::snapshot_webhook::{
    decrypt_snapshot, encrypt_snapshot, generate_e2ee_master_key, sanitize_worktree_label,
    validate_webhook_url, WebhookCircuitState, WebhookPublisher, MAX_WEBHOOK_PAYLOAD_BYTES,
};
use sidecar_core::{
    BrandConfig, CarryoverDecision, HealthLevel, HealthSummary, IpcMode, IpcRequest, IpcResponse,
    LocalIpcTransport, OpsAlertSeverity, RepoBinding, SidecarError, SidecarSnapshotPlaintext,
    SnapshotTodoItem, SnapshotWorktreeItem, SourceTool, TodoPriority, TodoStatus, TrayState,
    WebhookConfig,
};

// ---------------------------------------------------------------------------
// 1. Complex GFM Lossless Line-Level In-Place Patch (100% non-target byte fidelity)
// ---------------------------------------------------------------------------

#[test]
fn gfm_complex_sample_lossless_line_level_patch_preserves_every_other_byte() {
    let tmp = TempDir::new().expect("tempdir");
    let date = NaiveDate::from_ymd_opt(2026, 12, 25).expect("valid date");
    let file_path = todo_file_path(tmp.path(), date);

    // Construct a complex GFM document with CRLF, YAML Frontmatter, table, fenced code block
    // (containing a fake checkbox!), 3 consecutive blank lines, HTML comments, asterisk bullet,
    // indented sub-notes, and Chinese + Emoji.
    let raw_sample = concat!(
        "---\r\n",
        "aliases: [今日待办, 🚀 冲刺]\r\n",
        "owner: alice\r\n",
        "---\r\n",
        "# Todo 2026-12-25 🚀\r\n",
        "\r\n",
        "\r\n",
        "\r\n",
        "<!-- 用户私有注释：严禁自动格式化 -->\r\n",
        "自由段落：今天重点推进支付网关和边缘节点监控。\r\n",
        "\r\n",
        "| 服务 | 负责人 | 状态 |\r\n",
        "| :--- | :---: | ---: |\r\n",
        "| billing | OPC | ✅ |\r\n",
        "\r\n",
        "```markdown\r\n",
        "- [ ] 代码块内的假任务不应被解析\r\n",
        "```\r\n",
        "\r\n",
        "## P0 今日必达\r\n",
        "* [ ] 修复 Stripe 回调签名校验 🔥 #security @payment-gateway/fix-stripe <!-- id:t-8f3a carry:1 -->\r\n",
        "  - 缩进子备注 1：保留精确空格与 `code`\r\n",
        "  - 缩进子备注 2：验证 300s 时间窗口\r\n",
        "\r\n",
        "## P1\r\n",
        "- [ ] 核对 12 月账单 #ops <!-- id:t-1122 -->\r\n",
    );

    fs::write(&file_path, raw_sample.as_bytes()).expect("write sample");

    let store = TodoStore::new(tmp.path().to_path_buf());
    let doc_before = store.read_document(date).expect("parse sample");

    // Fake checkbox inside code block must be ignored; exactly 2 real tasks parsed.
    assert_eq!(doc_before.items.len(), 2);
    let target = &doc_before.items[0];
    assert_eq!(target.id, "t-8f3a");
    assert_eq!(target.priority, TodoPriority::P0);
    assert_eq!(target.carry_count, 1);
    assert_eq!(target.tags, vec!["security"]);
    assert_eq!(
        target.repo_binding,
        Some(RepoBinding {
            repo: "payment-gateway".to_string(),
            branch: Some("fix-stripe".to_string()),
        })
    );
    assert_eq!(target.block_end_line, target.line_index + 2);

    // Patch target line to Done with commit SHA
    let (updated_item, prev_status, _doc_after) = store
        .patch_todo(
            date,
            PatchTodoRequest {
                id_or_index: "t-8f3a".to_string(),
                expected_line_sha256: Some(target.line_sha256.clone()),
                new_status: Some(TodoStatus::Done),
                repo_binding: None,
                commit_sha: Some("7f8e9a0".to_string()),
                append_note: None,
            },
        )
        .expect("patch should succeed");

    assert_eq!(prev_status, TodoStatus::Pending);
    assert_eq!(updated_item.status, TodoStatus::Done);
    assert_eq!(updated_item.commit_sha.as_deref(), Some("7f8e9a0"));

    // Byte-by-byte diff: split by CRLF and assert EVERY line except target.line_index is 100% identical
    let after_raw = fs::read_to_string(&file_path).expect("read patched file");
    let before_lines: Vec<&str> = raw_sample.split_inclusive("\r\n").collect();
    let after_lines: Vec<&str> = after_raw.split_inclusive("\r\n").collect();
    assert_eq!(before_lines.len(), after_lines.len());

    for (idx, (b, a)) in before_lines.iter().zip(after_lines.iter()).enumerate() {
        if idx == target.line_index {
            // Asterisk bullet `*` and CRLF must be preserved on the patched line too!
            assert!(
                a.starts_with("* [x] "),
                "expected preserved `* [x] `, got: {a}"
            );
            assert!(a.contains("`commit:7f8e9a0`"));
            assert!(a.contains("<!-- id:t-8f3a carry:1 -->"));
            assert!(a.ends_with("\r\n"));
        } else {
            assert_eq!(
                b.as_bytes(),
                a.as_bytes(),
                "non-target line {idx} bytes changed!"
            );
        }
    }

    // Verify SelfWriteHashGuard recorded the write
    let after_sha = sha256_hex(after_raw.as_bytes());
    assert!(store.hash_guard().is_self_write(&file_path, &after_sha));
    assert!(!store.hash_guard().is_self_write(&file_path, "0000deadbeef"));
}

// ---------------------------------------------------------------------------
// 2. 100 Concurrent Writes + Interleaved External Editor Modifications Stress Test
// ---------------------------------------------------------------------------

#[test]
fn stress_100_concurrent_writes_with_interleaved_external_editor_edits() {
    let tmp = TempDir::new().expect("tempdir");
    let date = NaiveDate::from_ymd_opt(2026, 12, 25).expect("valid date");
    let notes_dir = tmp.path().to_path_buf();
    let file_path = todo_file_path(&notes_dir, date);

    let store = TodoStore::new(notes_dir.clone());
    // Seed 10 initial tasks so concurrent threads can both add and patch
    let mut seed_ids = Vec::new();
    for i in 0..10 {
        let (item, _) = store
            .add_todo(
                date,
                AddTodoRequest {
                    title: format!("Seed task #{i}"),
                    priority: TodoPriority::P1,
                    tags: vec!["seed".to_string()],
                    repo_binding: None,
                    alert_id: None,
                    ..AddTodoRequest::default()
                },
            )
            .expect("seed add");
        seed_ids.push(item.id);
    }

    let hash_guard = Arc::new(SelfWriteHashGuard::default());
    let mut external_markers = Vec::new();

    // 10 waves x 10 concurrent threads = 100 concurrent writes, interleaved with 10 external editor saves
    for wave in 0..10usize {
        // Interleaved external editor edit (inserting a unique free-form note paragraph at top)
        let ext_marker = format!("> External Obsidian Note Wave #{wave}: 保持专注不丢数据");
        external_markers.push(ext_marker.clone());
        {
            let existing = fs::read_to_string(&file_path).expect("read for external edit");
            let updated = format!("{ext_marker}\n{existing}");
            atomic_write_bytes(&file_path, updated.as_bytes()).expect("external atomic write");
            // External write must NOT be treated as a self-write by hash guard
            assert!(!hash_guard.is_self_write(&file_path, &sha256_hex(updated.as_bytes())));
        }

        let mut handles = Vec::new();
        for (worker, seed_id) in seed_ids.iter().enumerate().take(10) {
            let dir_clone = notes_dir.clone();
            let guard_clone = Arc::clone(&hash_guard);
            let target_id = seed_id.clone();
            handles.push(thread::spawn(move || {
                let s = TodoStore::with_hash_guard(dir_clone, guard_clone);
                if (wave + worker) % 2 == 0 {
                    s.add_todo(
                        date,
                        AddTodoRequest {
                            title: format!("Concurrent task w{wave}-t{worker}"),
                            priority: TodoPriority::P0,
                            tags: vec!["stress".to_string()],
                            repo_binding: None,
                            alert_id: None,
                            ..AddTodoRequest::default()
                        },
                    )
                    .map(|_| ())
                } else {
                    let status = if wave % 2 == 0 {
                        TodoStatus::Doing
                    } else {
                        TodoStatus::Done
                    };
                    s.patch_todo(
                        date,
                        PatchTodoRequest {
                            id_or_index: target_id,
                            expected_line_sha256: None,
                            new_status: Some(status),
                            repo_binding: None,
                            commit_sha: if status == TodoStatus::Done {
                                Some(format!("a1b2c{wave}{worker}"))
                            } else {
                                None
                            },
                            append_note: None,
                        },
                    )
                    .map(|_| ())
                }
            }));
        }

        for h in handles {
            let res = h.join().expect("thread must not panic");
            assert!(res.is_ok(), "concurrent write failed: {res:?}");
        }
    }

    // Verify 0 leftover .tmp files
    for entry in fs::read_dir(&notes_dir).expect("read dir") {
        let name = entry
            .expect("dir entry")
            .file_name()
            .to_string_lossy()
            .to_string();
        assert!(
            !name.contains(".tmp."),
            "leftover temporary file detected: {name}"
        );
    }

    let final_content = fs::read_to_string(&file_path).expect("read final file");
    let final_doc = store.read_document(date).expect("parse final file");

    // 10 seed tasks + 50 newly added tasks (half of 100 ops) = 60 tasks, 0 lost!
    assert_eq!(final_doc.items.len(), 60);

    // Every single one of the 10 external editor note paragraphs must be 100% preserved!
    for marker in &external_markers {
        assert!(
            final_content.contains(marker),
            "external editor note was lost: {marker}"
        );
    }
}

// ---------------------------------------------------------------------------
// 3. 04:00 Logical Day Boundary & `carry >= 3` Three-Branch Triage Coverage
// ---------------------------------------------------------------------------

#[test]
fn logical_day_0400_boundary_and_carry_3_three_branch_triage() {
    // 3a. Verify 04:00 rollover boundary
    let late_night = Local
        .with_ymd_and_hms(2026, 12, 26, 3, 59, 59)
        .earliest()
        .expect("local dt");
    let rollover_exact = Local
        .with_ymd_and_hms(2026, 12, 26, 4, 0, 0)
        .earliest()
        .expect("local dt");
    let morning = Local
        .with_ymd_and_hms(2026, 12, 26, 4, 1, 0)
        .earliest()
        .expect("local dt");

    let day_25 = NaiveDate::from_ymd_opt(2026, 12, 25).expect("date");
    let day_26 = NaiveDate::from_ymd_opt(2026, 12, 26).expect("date");

    assert_eq!(logical_date_for(late_night, 4), day_25);
    assert_eq!(logical_date_for(rollover_exact, 4), day_26);
    assert_eq!(logical_date_for(morning, 4), day_26);

    // 3b. Prepare historical todo-2026-12-25.md with 1 done, 1 carry:0, and 3 carry:2 items
    let tmp = TempDir::new().expect("tempdir");
    let notes_dir = tmp.path();
    let yest_path = todo_file_path(notes_dir, day_25);

    let yest_md = concat!(
        "# Todo 2026-12-25\n\n",
        "## P0\n",
        "- [x] Completed yesterday task `commit:1122334` <!-- id:t-done -->\n",
        "- [~] Active carry0 task @app/main <!-- id:t-c000 carry:0 -->\n",
        "- [ ] Stale split candidate #arch @core/rbac <!-- id:t-spl3 carry:2 -->\n",
        "- [ ] Stale icebox candidate #ops <!-- id:t-ice3 carry:2 -->\n",
        "  - Sub-note A must move to icebox\n",
        "  - Sub-note B must move to icebox\n",
        "- [ ] Stale drop candidate #misc <!-- id:t-drp3 carry:2 -->\n",
    );
    fs::write(&yest_path, yest_md).expect("write yesterday");
    let yest_sha_before = sha256_hex(yest_md.as_bytes());

    let mut active_bindings = HashSet::new();
    active_bindings.insert(("app".to_string(), Some("main".to_string())));

    // At 03:59, rollover targets day_25 which already exists -> no new file created!
    let r_late = rollover_if_needed(notes_dir, late_night, 4, &active_bindings, None)
        .expect("rollover at 03:59");
    assert!(!r_late.created_new_file);
    assert!(!todo_file_path(notes_dir, day_26).exists());

    // At 04:01, rollover creates day_26 and carries unfinished tasks with carry+1
    let r_morning = rollover_if_needed(notes_dir, morning, 4, &active_bindings, None)
        .expect("rollover at 04:01");
    assert!(r_morning.created_new_file);
    assert_eq!(r_morning.target_date, "2026-12-26");
    assert_eq!(r_morning.source_date.as_deref(), Some("2026-12-25"));
    assert_eq!(r_morning.carried_count, 4);
    assert_eq!(r_morning.triage_required_ids.len(), 3);

    // Running rollover a second time is 100% idempotent
    let r_second = rollover_if_needed(notes_dir, morning, 4, &active_bindings, None)
        .expect("idempotent rollover");
    assert!(!r_second.created_new_file);
    assert_eq!(r_second.carried_count, 0);

    // Historical file must remain 100% untouched
    let yest_sha_after = sha256_hex(&fs::read(&yest_path).expect("read yest"));
    assert_eq!(yest_sha_before, yest_sha_after);

    let store = TodoStore::new(notes_dir.to_path_buf());
    let doc_26 = store.read_document(day_26).expect("read day 26");
    assert!(doc_26.items.iter().all(|it| it.id != "t-done"));
    let c0_item = doc_26
        .items
        .iter()
        .find(|it| it.id == "t-c000")
        .expect("c0");
    assert_eq!(c0_item.carry_count, 1);
    assert_eq!(c0_item.status, TodoStatus::Doing); // preserved because @app/main is active

    // Branch A: SPLIT
    let doc_after_split = apply_carryover_decision(
        notes_dir,
        day_26,
        "t-spl3",
        CarryoverDecision::Split {
            subtasks: vec![
                "Define RBAC role table".to_string(),
                "Add middleware guard".to_string(),
            ],
        },
        None,
    )
    .expect("split decision");
    let split_parent = doc_after_split
        .items
        .iter()
        .find(|it| it.id == "t-spl3")
        .expect("parent still present as dropped");
    assert_eq!(split_parent.status, TodoStatus::Dropped);
    let new_subtasks: Vec<_> = doc_after_split
        .items
        .iter()
        .filter(|it| {
            it.title.contains("Define RBAC role table") || it.title.contains("Add middleware guard")
        })
        .collect();
    assert_eq!(new_subtasks.len(), 2);
    for st in &new_subtasks {
        assert_eq!(st.carry_count, 0);
        assert!(st.tags.contains(&"arch".to_string()));
        assert_eq!(
            st.repo_binding,
            Some(RepoBinding {
                repo: "core".to_string(),
                branch: Some("rbac".to_string()),
            })
        );
    }

    // Branch B: ARCHIVE_ICEBOX (moves task + 2 sub-notes to icebox.md and deletes from today)
    let doc_after_icebox = apply_carryover_decision(
        notes_dir,
        day_26,
        "t-ice3",
        CarryoverDecision::ArchiveIcebox,
        None,
    )
    .expect("archive icebox decision");
    assert!(doc_after_icebox.items.iter().all(|it| it.id != "t-ice3"));
    let icebox_content = fs::read_to_string(icebox_file_path(notes_dir)).expect("read icebox");
    assert!(icebox_content.contains("## 2026-12-26 归档"));
    assert!(icebox_content.contains("Stale icebox candidate"));
    assert!(icebox_content.contains("Sub-note A must move to icebox"));
    assert!(icebox_content.contains("Sub-note B must move to icebox"));
    assert!(icebox_content.contains("archived_from:2026-12-26"));

    // Branch C: DROP
    let doc_after_drop =
        apply_carryover_decision(notes_dir, day_26, "t-drp3", CarryoverDecision::Drop, None)
            .expect("drop decision");
    let dropped_item = doc_after_drop
        .items
        .iter()
        .find(|it| it.id == "t-drp3")
        .expect("dropped item");
    assert_eq!(dropped_item.status, TodoStatus::Dropped);
    assert!(!dropped_item.triage_required);
    let today_raw = fs::read_to_string(todo_file_path(notes_dir, day_26)).expect("read day 26");
    assert!(today_raw.contains("triage:dropped"));
}

// ---------------------------------------------------------------------------
// 4. `tb init` Idempotent `@AGENTS.md` Injection (3x) & `--uninstall`
// ---------------------------------------------------------------------------

#[test]
fn tb_init_idempotent_claude_md_bridge_3x_and_uninstall() {
    let tmp = TempDir::new().expect("tempdir");
    let repo = tmp.path();

    let original_claude =
        "---\ntitle: Team Rules\n---\n# My Existing Project Rules\nDo not touch legacy auth.\n";
    fs::write(repo.join("CLAUDE.md"), original_claude).expect("write CLAUDE.md");

    // Pre-existing Claude hook to verify deep-merge preservation
    fs::create_dir_all(repo.join(".claude")).expect("mkdir .claude");
    fs::write(
        repo.join(".claude/settings.local.json"),
        r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"echo custom"}]}]}}"#,
    )
    .expect("write settings.local.json");

    let opts = BridgeInitOptions {
        target_dir: repo.to_path_buf(),
        hooks: vec!["claude".to_string(), "cursor".to_string()],
        uninstall: false,
        dry_run: false,
    };

    // Run 1: creates AGENTS.md, prepends @AGENTS.md after frontmatter in CLAUDE.md, merges hooks
    let r1 = run_bridge_init(&opts).expect("init 1");
    assert_eq!(r1.agents_md_action, AgentsMdAction::Created);
    assert_eq!(r1.claude_md_action, ClaudeMdAction::PrependedImport);
    assert!(r1.hooks_installed.contains(&"claude".to_string()));
    assert!(r1.hooks_installed.contains(&"cursor".to_string()));

    // Backup must exist
    assert!(repo
        .join(format!("CLAUDE.md{}", BrandConfig::BACKUP_SUFFIX))
        .exists());

    // Run 2 & Run 3: strictly idempotent (zero duplicate @AGENTS.md!)
    let claude_after_1 = fs::read_to_string(repo.join("CLAUDE.md")).expect("read CLAUDE.md");
    let agents_after_1 = fs::read_to_string(repo.join("AGENTS.md")).expect("read AGENTS.md");
    assert_eq!(claude_after_1.matches("@AGENTS.md").count(), 1);
    assert!(claude_after_1
        .starts_with("---\ntitle: Team Rules\n---\n@AGENTS.md\n\n# My Existing Project Rules\n"));
    assert!(claude_after_1.contains("Do not touch legacy auth."));

    for _ in 0..2 {
        let r = run_bridge_init(&opts).expect("repeat init");
        assert_eq!(r.agents_md_action, AgentsMdAction::Unchanged);
        assert_eq!(r.claude_md_action, ClaudeMdAction::AlreadyImported);
        assert!(r.hooks_installed.is_empty());
    }
    assert_eq!(
        fs::read_to_string(repo.join("CLAUDE.md")).expect("read"),
        claude_after_1
    );
    assert_eq!(
        fs::read_to_string(repo.join("AGENTS.md")).expect("read"),
        agents_after_1
    );

    // PreToolUse hook preserved alongside Stop hook
    let settings: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(repo.join(".claude/settings.local.json")).expect("read settings"),
    )
    .expect("valid json");
    assert!(settings["hooks"]["PreToolUse"].as_array().unwrap().len() == 1);
    assert!(settings["hooks"]["Stop"].as_array().unwrap().len() == 1);

    // Uninstall cleanly removes @AGENTS.md, managed AGENTS.md, and our hooks
    let uninstall_opts = BridgeInitOptions {
        target_dir: repo.to_path_buf(),
        hooks: vec!["claude".to_string(), "cursor".to_string()],
        uninstall: true,
        dry_run: false,
    };
    let ru = run_bridge_init(&uninstall_opts).expect("uninstall");
    assert_eq!(ru.agents_md_action, AgentsMdAction::Removed);
    assert_eq!(ru.claude_md_action, ClaudeMdAction::RemovedImport);
    assert_eq!(
        fs::read_to_string(repo.join("CLAUDE.md")).expect("read restored CLAUDE.md"),
        original_claude
    );
    assert!(!repo.join("AGENTS.md").exists());

    // Repo without CLAUDE.md must NOT create CLAUDE.md
    let clean_repo = TempDir::new().expect("clean repo");
    let rc = run_bridge_init(&BridgeInitOptions::new(clean_repo.path().to_path_buf()))
        .expect("init clean repo");
    assert_eq!(rc.claude_md_action, ClaudeMdAction::NotNeeded);
    assert!(!clean_repo.path().join("CLAUDE.md").exists());
}

// ---------------------------------------------------------------------------
// 5. AES-256-GCM Roundtrip, AAD Tamper Detection, 64 KB Pruning & Default Zero-Egress
// ---------------------------------------------------------------------------

#[tokio::test]
async fn snapshot_webhook_aes256gcm_roundtrip_aad_tamper_64kb_pruning_and_zero_egress() {
    let master_key = generate_e2ee_master_key();
    assert!(master_key.starts_with(BrandConfig::E2EE_KEY_PREFIX));

    // Path sanitization strips home prefix
    let sanitized = sanitize_worktree_label(
        "/Users/alice/code/payment/.claude/worktrees/wt1",
        "/Users/alice/code/payment",
        Some(std::path::Path::new("/Users/alice")),
    );
    assert_eq!(sanitized, ".claude/worktrees/wt1");
    assert!(!sanitized.contains("alice"));

    let plaintext = SidecarSnapshotPlaintext {
        schema_version: 1,
        generated_at: 1_798_214_400,
        date: "2026-12-25".to_string(),
        tray_state: TrayState::Critical,
        health_summary: HealthSummary {
            red: 1,
            yellow: 0,
            green: 2,
        },
        worktrees: vec![SnapshotWorktreeItem {
            repo_name: "payment-gateway".to_string(),
            worktree_label: sanitized,
            source_tool: SourceTool::ClaudeCode,
            branch: "fix-stripe".to_string(),
            is_detached: false,
            dirty_count: 3,
            untracked_count: 1,
            conflict_count: 0,
            ahead: 1,
            behind: 0,
            is_orphan: false,
            head_sha: "a1b2c3d".to_string(),
            head_subject: "wip: verify stripe signature".to_string(),
            last_activity_at: 1_798_210_000,
            health_level: HealthLevel::Red,
        }],
        todos: vec![SnapshotTodoItem {
            id: "t-8f3a".to_string(),
            priority: TodoPriority::P0,
            status: TodoStatus::Doing,
            title: "Fix Stripe webhook signature".to_string(),
            commit_sha: None,
            carry_count: 1,
            triage_required: false,
        }],
        active_ops_alerts_count: 1,
    };

    let device_id = "d4e5f6a7-8901-4b2c-9d3e-1f2a3b4c5d6e";
    let envelope =
        encrypt_snapshot(&plaintext, &master_key, device_id, 42, false).expect("encrypt snapshot");

    // Outer envelope must not leak plaintext strings
    let env_json = serde_json::to_string(&envelope).expect("serialize envelope");
    assert!(!env_json.contains("payment-gateway"));
    assert!(!env_json.contains("Stripe"));

    // Decrypt roundtrip succeeds
    let decrypted = decrypt_snapshot(&envelope, &master_key).expect("decrypt snapshot");
    assert_eq!(decrypted, plaintext);

    // AAD tamper detection: flipping has_critical_transition must fail auth
    let mut tampered = envelope.clone();
    tampered.has_critical_transition = true;
    let tamper_err = decrypt_snapshot(&tampered, &master_key).expect_err("tampered AAD must fail");
    assert!(matches!(tamper_err, SidecarError::CryptoAuthFailed(_)));

    // 64 KB pruning: 500 Green + 5 Red worktrees + 30 Todos
    let mut huge = plaintext.clone();
    huge.health_summary = HealthSummary {
        red: 5,
        yellow: 0,
        green: 500,
    };
    huge.worktrees.clear();
    for i in 0..5 {
        huge.worktrees.push(SnapshotWorktreeItem {
            repo_name: format!("critical-repo-{i}"),
            worktree_label: format!(".claude/worktrees/red-{i}"),
            source_tool: SourceTool::ClaudeCode,
            branch: format!("fix/red-issue-{i}"),
            is_detached: false,
            dirty_count: 4,
            untracked_count: 2,
            conflict_count: 1,
            ahead: 1,
            behind: 0,
            is_orphan: false,
            head_sha: format!("dead{i:03x}"),
            head_subject: format!("critical commit subject {i} {}", "x".repeat(80)),
            last_activity_at: 1_798_210_000,
            health_level: HealthLevel::Red,
        });
    }
    for i in 0..500 {
        huge.worktrees.push(SnapshotWorktreeItem {
            repo_name: format!("green-repo-{i:04}"),
            worktree_label: format!("worktrees/clean-branch-{i:04}-{}", "z".repeat(60)),
            source_tool: SourceTool::MainWorktree,
            branch: format!(
                "feature/very-long-unique-branch-name-{i:04}-{}",
                "q".repeat(50)
            ),
            is_detached: false,
            dirty_count: 0,
            untracked_count: 0,
            conflict_count: 0,
            ahead: 0,
            behind: 0,
            is_orphan: false,
            head_sha: format!("{i:07x}"),
            head_subject: format!("chore: unique clean commit {i:04} {}", "m".repeat(100)),
            last_activity_at: 1_798_210_000 + i as i64,
            health_level: HealthLevel::Green,
        });
    }
    huge.todos = (0..30)
        .map(|i| SnapshotTodoItem {
            id: format!("t-{i:04x}"),
            priority: TodoPriority::P1,
            status: TodoStatus::Pending,
            title: format!("Todo item #{i}"),
            commit_sha: None,
            carry_count: 0,
            triage_required: false,
        })
        .collect();

    let pruned_env =
        encrypt_snapshot(&huge, &master_key, device_id, 43, false).expect("encrypt huge snapshot");
    let pruned_size = serde_json::to_vec(&pruned_env).unwrap().len();
    assert!(
        pruned_size <= MAX_WEBHOOK_PAYLOAD_BYTES,
        "envelope size {pruned_size} exceeded 64 KB"
    );
    let decrypted_huge = decrypt_snapshot(&pruned_env, &master_key).expect("decrypt huge");
    let red_count = decrypted_huge
        .worktrees
        .iter()
        .filter(|w| w.health_level == HealthLevel::Red)
        .count();
    assert_eq!(red_count, 5);
    assert_eq!(decrypted_huge.todos.len(), 30);
    assert_eq!(decrypted_huge.health_summary.green, 500);

    // URL validation: reject public http://, allow https:// and localhost
    assert!(validate_webhook_url("https://relay.example.com/hook").is_ok());
    assert!(validate_webhook_url("http://127.0.0.1:8787/hook").is_ok());
    assert!(matches!(
        validate_webhook_url("http://example.com/hook"),
        Err(SidecarError::InsecureWebhookUrl(_))
    ));

    // Default config has enabled=false -> zero network egress
    let default_cfg = WebhookConfig::default();
    assert!(!default_cfg.enabled);
    let mut publisher = WebhookPublisher::new().expect("publisher");
    let sent = publisher
        .publish_if_enabled(&default_cfg, &master_key, &plaintext, false)
        .await
        .expect("disabled webhook returns Ok(false)");
    assert!(!sent);

    // Circuit breaker opens on 10 consecutive failures with 5s->15s->60s->300s backoff
    let mut circuit = WebhookCircuitState::default();
    let now = Instant::now();
    for attempt in 1..=10u32 {
        let opened = circuit.record_failure(now, format!("err {attempt}"));
        if attempt == 1 {
            assert_eq!(circuit.next_backoff_duration(), Duration::from_secs(5));
        } else if attempt == 2 {
            assert_eq!(circuit.next_backoff_duration(), Duration::from_secs(15));
        } else if attempt == 3 {
            assert_eq!(circuit.next_backoff_duration(), Duration::from_secs(60));
        } else if attempt >= 4 {
            assert_eq!(circuit.next_backoff_duration(), Duration::from_secs(300));
        }
        assert_eq!(opened, attempt == 10);
    }
    assert!(circuit.is_circuit_open(now + Duration::from_secs(60)));
}

// ---------------------------------------------------------------------------
// 6. Read-only `ops-daily.md` & UDS IPC (`0600`) Contract Tests
// ---------------------------------------------------------------------------

#[test]
fn ops_daily_readonly_and_promote_to_p0() {
    let tmp = TempDir::new().expect("tempdir");
    let notes_dir = tmp.path();
    let date = NaiveDate::from_ymd_opt(2026, 12, 25).expect("date");

    // Missing ops-daily.md silently returns empty list
    assert!(read_ops_daily(notes_dir, &[]).is_empty());

    let ops_content = concat!(
        "# Daily Ops\n\n",
        "> [!CRITICAL] Stripe Webhook 502 spike @payment-gateway\n",
        "> 502 rate reached 12% in us-east-1.\n\n",
        "> [!WARNING] Disk usage at 85%\n",
        "> repo: infra-ops\n",
    );
    let ops_path = ops_daily_file_path(notes_dir);
    fs::write(&ops_path, ops_content).expect("write ops-daily");
    let ops_sha_before = sha256_hex(ops_content.as_bytes());

    let alerts = read_ops_daily(notes_dir, &[]);
    assert_eq!(alerts.len(), 2);
    assert_eq!(alerts[0].severity, OpsAlertSeverity::Critical);
    assert_eq!(alerts[0].matched_repo.as_deref(), Some("payment-gateway"));
    assert_eq!(alerts[1].severity, OpsAlertSeverity::Warning);
    assert_eq!(alerts[1].matched_repo.as_deref(), Some("infra-ops"));

    // Promote critical alert to P0
    let (item, _doc) =
        promote_ops_alert_to_p0(notes_dir, date, &alerts[0], None, None).expect("promote alert");
    assert_eq!(item.priority, TodoPriority::P0);
    assert!(item.tags.contains(&"ops".to_string()));
    assert_eq!(
        item.repo_binding.as_ref().map(|r| r.repo.as_str()),
        Some("payment-gateway")
    );

    // ops-daily.md must remain 100% untouched (read-only)
    let ops_sha_after = sha256_hex(&fs::read(&ops_path).expect("read ops-daily"));
    assert_eq!(ops_sha_before, ops_sha_after);
}

#[cfg(unix)]
#[tokio::test]
async fn unix_ipc_server_enforces_0600_and_roundtrips_json_line() {
    use sidecar_core::ipc_protocol::UnixIpcServer;
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().expect("tempdir");
    let sock_path = tmp.path().join(BrandConfig::UNIX_SOCKET_NAME);

    // Offline client returns recognizable SidecarError::Ipc
    let offline_client = UnixIpcClient::new(sock_path.clone());
    let offline_err = offline_client
        .send_request(&IpcRequest::Ping, DEFAULT_IPC_TIMEOUT)
        .expect_err("offline must fail");
    assert!(matches!(offline_err, SidecarError::Ipc(_)));

    let server = UnixIpcServer::bind(sock_path.clone()).expect("bind unix socket");
    let mode = fs::metadata(&sock_path)
        .expect("socket metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "socket permissions must be 0600");

    let (tx, rx) = tokio::sync::watch::channel(false);
    let handler = Arc::new(|req: IpcRequest| async move {
        match req {
            IpcRequest::Ping => IpcResponse::success(IpcMode::Ipc, json!({ "pong": true })),
            _ => IpcResponse::success(IpcMode::Ipc, json!({ "handled": true })),
        }
    });

    let server_task = tokio::spawn(async move { server.serve_until(handler, rx).await });

    // Roundtrip from blocking thread (like tb CLI)
    let client = UnixIpcClient::new(sock_path);
    let resp = tokio::task::spawn_blocking(move || {
        client.send_request(&IpcRequest::Ping, DEFAULT_IPC_TIMEOUT)
    })
    .await
    .expect("join")
    .expect("ping ok");

    assert!(resp.ok);
    assert_eq!(resp.mode, Some(IpcMode::Ipc));
    assert_eq!(resp.data.unwrap()["pong"], true);

    let _ = tx.send(true);
    let _ = server_task.await;
}

#[cfg(windows)]
#[tokio::test]
async fn windows_ipc_server_roundtrips_json_line_and_cleans_up_endpoint() {
    use sidecar_core::ipc_protocol::{resolve_windows_endpoint_path, IpcClient, IpcServer};

    let tmp = TempDir::new().expect("tempdir");
    let sock_path = tmp.path().join(BrandConfig::UNIX_SOCKET_NAME);
    let endpoint_path = resolve_windows_endpoint_path(&sock_path);

    let offline_client = UnixIpcClient::new(sock_path.clone());
    let offline_err = offline_client
        .send(&IpcRequest::Ping, DEFAULT_IPC_TIMEOUT)
        .expect_err("offline must fail");
    assert!(matches!(offline_err, SidecarError::Ipc(_)));

    let server = IpcServer::bind(sock_path.clone()).expect("bind windows loopback IPC");
    assert!(
        endpoint_path.is_file(),
        "ipc-endpoint.json must exist after bind"
    );

    let (tx, rx) = tokio::sync::watch::channel(false);
    let handler = Arc::new(|req: IpcRequest| async move {
        match req {
            IpcRequest::Ping => IpcResponse::success(IpcMode::Ipc, json!({ "pong": true })),
            _ => IpcResponse::success(IpcMode::Ipc, json!({ "handled": true })),
        }
    });

    let server_task = tokio::spawn(async move { server.serve_until(handler, rx).await });

    let client = IpcClient::new(sock_path);
    let resp = tokio::task::spawn_blocking(move || {
        client.send_request(&IpcRequest::Ping, DEFAULT_IPC_TIMEOUT)
    })
    .await
    .expect("join")
    .expect("ping ok");

    assert!(resp.ok);
    assert_eq!(resp.mode, Some(IpcMode::Ipc));
    assert_eq!(resp.data.unwrap()["pong"], true);

    let _ = tx.send(true);
    let _ = server_task.await;
    assert!(
        !endpoint_path.exists(),
        "ipc-endpoint.json must be cleaned up on drop"
    );
}

// ---------------------------------------------------------------------------
// 7. Real-World Enhancements: Bracket Tags, Sub-Notes, Dated Chinese Ops Report,
//    Empty-Skeleton Carryover, and Local Path Auto-Discovery
// ---------------------------------------------------------------------------

#[test]
fn bracket_tags_and_indented_subnotes_parse_and_patch_losslessly() {
    let tmp = TempDir::new().expect("tempdir");
    let date = NaiveDate::from_ymd_opt(2026, 12, 25).expect("valid date");
    let file_path = todo_file_path(tmp.path(), date);

    let md = concat!(
        "# 2026-12-25 今日工作 Checklist\n\n",
        "## P0 · 立刻止血\n\n",
        "- [ ] [数据分析] 排查 `market-collector` 报价刷新暴跌 87%\n",
        "  - 查 `pnpm run collector:status` 与 VPS 同步日志\n",
        "  - 确认 48h `stale` 阈值未触发\n",
        "- [x] [SEO/GEO] 确认 `website` 上线 #release\n",
        "  - 核验 `/sitemap-site.xml`\n\n",
        "## P1 · 核心增长\n\n",
        "- [ ] [Git SEO] 完善 `l0vest0rm/ping4u` README 门面\n",
        "  - 补充 T0 #2 背书链接\n",
        "- [ ] [Ping4U](https://ping4u.cc) 保持链接不被误识别为分类标签\n",
    );
    fs::write(&file_path, md).expect("write md");

    let store = TodoStore::new(tmp.path().to_path_buf());
    let doc = store.read_document(date).expect("parse");
    assert_eq!(doc.items.len(), 4);

    assert_eq!(doc.items[0].tags, vec!["数据分析"]);
    assert_eq!(
        doc.items[0].clean_text,
        "排查 `market-collector` 报价刷新暴跌 87%"
    );
    assert_eq!(
        doc.items[0].notes,
        vec![
            "查 `pnpm run collector:status` 与 VPS 同步日志",
            "确认 48h `stale` 阈值未触发",
        ]
    );

    assert_eq!(doc.items[1].tags, vec!["SEO/GEO", "release"]);
    assert_eq!(doc.items[1].clean_text, "确认 `website` 上线");
    assert_eq!(doc.items[1].notes, vec!["核验 `/sitemap-site.xml`"]);

    assert_eq!(doc.items[2].tags, vec!["Git SEO"]);
    assert_eq!(
        doc.items[2].clean_text,
        "完善 `l0vest0rm/ping4u` README 门面"
    );
    assert_eq!(doc.items[2].notes, vec!["补充 T0 #2 背书链接"]);

    // Markdown link at start of task must NOT be stripped as a bracket tag!
    assert!(doc.items[3].tags.is_empty());
    assert!(doc.items[3]
        .clean_text
        .starts_with("[Ping4U](https://ping4u.cc)"));

    // Patching item 0 to Done must preserve sub-notes byte-for-byte
    let (_, _, patched_doc) = store
        .patch_todo(
            date,
            PatchTodoRequest {
                id_or_index: doc.items[0].id.clone(),
                expected_line_sha256: Some(doc.items[0].line_sha256.clone()),
                new_status: Some(TodoStatus::Done),
                repo_binding: None,
                commit_sha: None,
                append_note: None,
            },
        )
        .expect("patch item 0");
    assert_eq!(patched_doc.items[0].status, TodoStatus::Done);
    assert_eq!(patched_doc.items[0].notes, doc.items[0].notes);
    let raw_after = fs::read_to_string(&file_path).expect("read after");
    assert!(raw_after.contains("  - 查 `pnpm run collector:status` 与 VPS 同步日志\n"));
    assert!(raw_after.contains("  - 确认 48h `stale` 阈值未触发\n"));
}

#[test]
fn ops_daily_dated_chinese_report_resolution_and_alert_parsing() {
    let tmp = TempDir::new().expect("tempdir");
    let notes_dir = tmp.path();

    let report_25 = concat!(
        "# 运营日报 2026-12-25\n",
        "- **大盘健康度灯号**：🟡 **需警惕（昨日报价刷新暴跌）**\n",
    );
    let report_26 = concat!(
        "# Ping4U 官网每日运营分析报告（2026-12-26）\n\n",
        "- **大盘健康度灯号**：🟡 **需警惕（昨日真人点商家 139 次创新高，但在售商品与 GSC 产品摘要连续 3 天双双缩水）**\n",
        "- **四大源抓取完整度**：**3 / 4 可用**\n",
        "  - 🟢 **PostHog**：**采集成功**\n",
        "  - 🔴 **Ping4U 官网后台（`/admin/feedback`、`/admin/market`）**：**连续第 4 天待人工补登** — 访问后台仍跳转至 `https://sso.ping4u.cc/login` 邮箱验证码登录页。\n\n",
        "| 指标 | 状态 |\n",
        "| :--- | :--- |\n",
        "| 首周留存 | 🟡 **低于目标** |\n",
    );
    // Extra non-exact dated file that must be ignored by dated report discovery
    fs::write(
        notes_dir.join("2026-12-29-user-source-behavior-14d.md"),
        "- 🔴 should not be matched\n",
    )
    .expect("write extra");
    fs::write(notes_dir.join("2026-12-25.md"), report_25).expect("write 25");
    fs::write(notes_dir.join("2026-12-26.md"), report_26).expect("write 26");

    let d26 = NaiveDate::from_ymd_opt(2026, 12, 26).expect("d26");
    let d27 = NaiveDate::from_ymd_opt(2026, 12, 27).expect("d27");

    // Exact date match
    assert_eq!(
        resolve_ops_daily_path(notes_dir, Some(d26)),
        Some(notes_dir.join("2026-12-26.md"))
    );
    // Missing date falls back to latest exact YYYY-MM-DD.md (2026-12-26.md, NOT 2026-12-29-...)
    assert_eq!(
        resolve_ops_daily_path(notes_dir, Some(d27)),
        Some(notes_dir.join("2026-12-26.md"))
    );

    let alerts = read_ops_daily_for_date(notes_dir, Some(d26), &[]);
    assert_eq!(alerts.len(), 2);
    // Sorted Critical first, then Warning
    assert_eq!(alerts[0].severity, OpsAlertSeverity::Critical);
    assert!(alerts[0].title.contains("Ping4U 官网后台"));
    assert!(alerts[0].body.contains("sso.ping4u.cc/login"));
    assert_eq!(alerts[1].severity, OpsAlertSeverity::Warning);
    assert_eq!(alerts[1].title, "大盘健康度灯号：需警惕");
    assert!(alerts[1].body.contains("GSC 产品摘要连续 3 天双双缩水"));
}

#[test]
fn carryover_into_precreated_empty_skeleton_preserves_headers_and_subnotes() {
    let tmp = TempDir::new().expect("tempdir");
    let notes_dir = tmp.path();
    let d25 = NaiveDate::from_ymd_opt(2026, 12, 25).expect("d25");
    let d26 = NaiveDate::from_ymd_opt(2026, 12, 26).expect("d26");

    let yest_md = concat!(
        "# 2026-12-25 今日工作 Checklist\n\n",
        "## P0 · 立刻止血\n\n",
        "- [x] [数据分析] 已完成项不应结转\n",
        "  - 完成备注\n\n",
        "## P1 · 核心增长\n\n",
        "- [ ] [Git SEO] 完善 README 门面\n",
        "  - 补充 T0 #2 背书链接\n",
        "- [ ] [社区分发] 投稿周刊\n",
        "  - 附实测数据\n\n",
        "## P2 · 收口\n\n",
        "- [ ] [产品迭代] 清理旧分支\n",
    );
    let today_empty_skeleton = concat!(
        "# 2026-12-26 今日工作 Checklist\n\n",
        "> 真源文件：看板与本地编辑器实时同步。\n\n",
        "## P0 · 立刻止血 & 线上验收闭环\n\n",
        "## P1 · 核心增长（Git SEO / GEO / 社区分发）\n\n",
        "## P2 · 产品迭代收口 & 分支 / Worktree 清理\n",
    );

    let yest_path = todo_file_path(notes_dir, d25);
    let today_path = todo_file_path(notes_dir, d26);
    fs::write(&yest_path, yest_md).expect("write yest");
    fs::write(&today_path, today_empty_skeleton).expect("write empty today");
    let yest_sha_before = sha256_hex(yest_md.as_bytes());

    let (report, doc) =
        carryover_into_empty_today(notes_dir, d26, &HashSet::new(), None).expect("carryover");
    assert_eq!(report.carried_count, 3);
    assert_eq!(report.source_date.as_deref(), Some("2026-12-25"));
    assert!(!report.created_new_file);
    assert_eq!(doc.items.len(), 3);
    assert_eq!(doc.items[0].priority, TodoPriority::P1);
    assert_eq!(doc.items[0].tags, vec!["Git SEO"]);
    assert_eq!(doc.items[0].notes, vec!["补充 T0 #2 背书链接"]);
    assert_eq!(doc.items[0].carry_count, 1);
    assert_eq!(doc.items[2].priority, TodoPriority::P2);

    // Custom headings & callout preserved verbatim
    let today_after = fs::read_to_string(&today_path).expect("read today");
    assert!(today_after.contains("> 真源文件：看板与本地编辑器实时同步。"));
    assert!(today_after.contains("## P1 · 核心增长（Git SEO / GEO / 社区分发）"));
    assert!(today_after.contains("## P2 · 产品迭代收口 & 分支 / Worktree 清理"));

    // Yesterday strictly untouched
    let yest_sha_after = sha256_hex(&fs::read(&yest_path).expect("read yest"));
    assert_eq!(yest_sha_before, yest_sha_after);

    // Running a second time is strictly idempotent (0 duplicates)
    let (report2, doc2) =
        carryover_into_empty_today(notes_dir, d26, &HashSet::new(), None).expect("idempotent");
    assert_eq!(report2.carried_count, 0);
    assert_eq!(doc2.items.len(), 3);
}

#[test]
fn discover_suggested_roots_finds_nested_git_parents_and_notes_dirs_while_pruning() {
    let fake_home = TempDir::new().expect("fake home");
    let home = fake_home.path();

    // Real nested repos at ~/Documents/ChatGPT/R2D/<repo> (depth 3 from ~/Documents)
    let r2d = home.join("Documents/ChatGPT/R2D");
    for repo in ["r2d", "website", "ping4u"] {
        let git_dir = r2d.join(repo).join(".git");
        fs::create_dir_all(&git_dir).expect("mkdir .git");
        fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").expect("HEAD");
    }
    // Real notes dir at ~/Documents/ChatGPT/R2D/ops-reports
    let ops_dir = r2d.join("ops-reports");
    fs::create_dir_all(&ops_dir).expect("mkdir ops");
    fs::write(ops_dir.join("todo-2026-12-25.md"), "# Todo\n").expect("write todo");

    // Heavy/pruned directories that MUST be ignored
    for ignored in [
        "Library/Caches/fake-repo/.git",
        ".hidden-dir/secret-repo/.git",
        "Documents/node_modules/pkg/.git",
        "Desktop/MyApp.app/Contents/.git",
    ] {
        let p = home.join(ignored);
        fs::create_dir_all(&p).expect("mkdir ignored");
        fs::write(p.join("HEAD"), "ref: refs/heads/main\n").expect("HEAD");
    }

    let discovery = discover_suggested_roots(home);
    assert_eq!(discovery.suggested_roots.len(), 1);
    assert_eq!(discovery.suggested_roots[0].path, "~/Documents/ChatGPT/R2D");
    assert_eq!(discovery.suggested_roots[0].repo_count, 3);
    assert_eq!(
        discovery.suggested_notes_dirs,
        vec!["~/Documents/ChatGPT/R2D/ops-reports"]
    );
}
