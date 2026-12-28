//! Two-tier bounded File Watcher engine backed by `notify` (PRD 3.5.1).
//!
//! - **Tier-1 (`.git` metadata, 100ms debounce)**: Watches each worktree's `.git/HEAD`,
//!   `.git/index`, `.git/refs/` (shallow), and `.git/worktrees/` with minimal OS handle usage.
//! - **Tier-2 (workspace dirs, non-recursive whitelist)**: Walks each worktree while pruning
//!   [`crate::scanner::PRUNE_BLACKLIST`] and `.git`, registering `RecursiveMode::NonRecursive`
//!   handles up to `max_dirs_per_repo` (default 512) and global `MAX_WATCHED_DIRS = 4096`.
//!   When a repo hits either limit, its Tier-2 watches are tripped/degraded to Tier-1 only.
//! - **Visibility-aware throttling**: Dynamically switches Tier-2 debounce between `350ms`
//!   (UI visible) and `2000ms` (UI hidden / background).
//! - **Notes directory**: Watches `<notes_dir>` non-recursively for `todo-YYYY-MM-DD.md`
//!   and `ops-daily.md` changes.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::{Config as NotifyConfig, Event, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;

use crate::scanner::{is_pruned_dir_name, DiscoveredWorktree};
use crate::{Result, SidecarError, WatcherConfig};

/// Global hard cap on Tier-2 watched directories to prevent `EMFILE` handle exhaustion.
pub const MAX_WATCHED_DIRS: usize = 4096;

/// Default per-worktree Tier-2 directory watch cap.
pub const DEFAULT_MAX_DIRS_PER_REPO: usize = 512;

/// Tier-1 `.git` metadata debounce window (ms).
pub const TIER1_DEBOUNCE_MS: u64 = 100;

/// Tier-2 workspace debounce window when UI is visible (ms).
pub const TIER2_VISIBLE_DEBOUNCE_MS: u64 = 350;

/// Tier-2 workspace debounce window when UI is hidden in background (ms).
pub const TIER2_HIDDEN_DEBOUNCE_MS: u64 = 2000;

/// Notes file (`todo-YYYY-MM-DD.md` / `ops-daily.md`) debounce window (ms).
pub const NOTES_DEBOUNCE_MS: u64 = 150;

/// Which watcher tier triggered a worktree refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WatchTier {
    Tier1GitMeta,
    Tier2Workspace,
}

/// High-level debounced events emitted by [`SidecarWatcher`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchEvent {
    WorktreeChanged {
        worktree_path: PathBuf,
        tier: WatchTier,
    },
    TodoFileChanged {
        path: PathBuf,
    },
    OpsDailyChanged {
        path: PathBuf,
    },
    Tier2Degraded {
        worktree_path: PathBuf,
        reason: String,
    },
}

/// Diagnostic snapshot of watcher handle utilization and degraded worktrees.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatcherStats {
    pub tier1_watches: usize,
    pub tier2_watches: usize,
    pub degraded_worktrees: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
enum RegisteredTarget {
    Tier1(PathBuf),
    Tier2(PathBuf),
    NotesDir,
}

#[derive(Debug, Default)]
struct WatchRegistry {
    /// Watched filesystem path -> target classification.
    path_to_target: HashMap<PathBuf, RegisteredTarget>,
    /// Total Tier-1 watches registered.
    tier1_count: usize,
    /// Total Tier-2 watches registered across all worktrees.
    tier2_count: usize,
    /// Worktrees whose Tier-2 watches were tripped by per-repo or global limits.
    degraded_worktrees: HashSet<PathBuf>,
    /// Optional notes directory being watched.
    notes_dir: Option<PathBuf>,
}

impl WatchRegistry {
    fn classify_event_path(&self, raw_path: &Path) -> Option<PendingKey> {
        let canonical_or_raw =
            dunce::canonicalize(raw_path).unwrap_or_else(|_| raw_path.to_path_buf());

        // Check notes directory first.
        if let Some(notes_dir) = &self.notes_dir {
            if canonical_or_raw.starts_with(notes_dir) {
                if let Some(file_name) = canonical_or_raw.file_name().and_then(|n| n.to_str()) {
                    if is_todo_markdown_filename(file_name) {
                        return Some(PendingKey::TodoFile(canonical_or_raw));
                    }
                    if is_ops_daily_markdown_filename(file_name) {
                        return Some(PendingKey::OpsDaily(canonical_or_raw));
                    }
                }
                return None;
            }
        }

        // Exact or ancestor match against registered Tier-1 / Tier-2 paths.
        let mut cursor: Option<&Path> = Some(&canonical_or_raw);
        while let Some(p) = cursor {
            if let Some(target) = self.path_to_target.get(p) {
                return match target {
                    RegisteredTarget::Tier1(wt) => Some(PendingKey::Worktree {
                        worktree_path: wt.clone(),
                        tier: WatchTier::Tier1GitMeta,
                    }),
                    RegisteredTarget::Tier2(wt) => Some(PendingKey::Worktree {
                        worktree_path: wt.clone(),
                        tier: WatchTier::Tier2Workspace,
                    }),
                    RegisteredTarget::NotesDir => None,
                };
            }
            cursor = p.parent();
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum PendingKey {
    Worktree {
        worktree_path: PathBuf,
        tier: WatchTier,
    },
    TodoFile(PathBuf),
    OpsDaily(PathBuf),
}

/// Managed two-tier file watcher with visibility-aware debounce and handle circuit breaker.
pub struct SidecarWatcher {
    watcher: RecommendedWatcher,
    config: WatcherConfig,
    registry: Arc<Mutex<WatchRegistry>>,
    ui_visible: Arc<AtomicBool>,
    event_tx: mpsc::UnboundedSender<WatchEvent>,
    _debounce_task: tokio::task::JoinHandle<()>,
}

impl SidecarWatcher {
    /// Start a new two-tier watcher and return `(watcher_handle, event_receiver)`.
    pub fn start(config: WatcherConfig) -> Result<(Self, mpsc::UnboundedReceiver<WatchEvent>)> {
        let (raw_tx, mut raw_rx) = mpsc::unbounded_channel::<PathBuf>();
        let (event_tx, event_rx) = mpsc::unbounded_channel::<WatchEvent>();
        let registry = Arc::new(Mutex::new(WatchRegistry::default()));
        let ui_visible = Arc::new(AtomicBool::new(true));

        let notify_tx = raw_tx.clone();
        let watcher = RecommendedWatcher::new(
            move |res: notify::Result<Event>| {
                if let Ok(event) = res {
                    for path in event.paths {
                        let _ = notify_tx.send(path);
                    }
                }
            },
            NotifyConfig::default(),
        )
        .map_err(|e| SidecarError::Internal(format!("failed to initialize file watcher: {e}")))?;

        let reg_clone = Arc::clone(&registry);
        let vis_clone = Arc::clone(&ui_visible);
        let out_tx = event_tx.clone();

        let debounce_task = tokio::spawn(async move {
            let mut pending: HashMap<PendingKey, Instant> = HashMap::new();
            let mut ticker = tokio::time::interval(Duration::from_millis(50));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                tokio::select! {
                    maybe_path = raw_rx.recv() => {
                        let Some(path) = maybe_path else {
                            break;
                        };
                        let key = {
                            let guard = reg_clone.lock().unwrap_or_else(|e| e.into_inner());
                            guard.classify_event_path(&path)
                        };
                        if let Some(k) = key {
                            let debounce = match &k {
                                PendingKey::Worktree { tier: WatchTier::Tier1GitMeta, .. } => {
                                    Duration::from_millis(TIER1_DEBOUNCE_MS)
                                }
                                PendingKey::Worktree { tier: WatchTier::Tier2Workspace, .. } => {
                                    if vis_clone.load(Ordering::Relaxed) {
                                        Duration::from_millis(TIER2_VISIBLE_DEBOUNCE_MS)
                                    } else {
                                        Duration::from_millis(TIER2_HIDDEN_DEBOUNCE_MS)
                                    }
                                }
                                PendingKey::TodoFile(_) | PendingKey::OpsDaily(_) => {
                                    Duration::from_millis(NOTES_DEBOUNCE_MS)
                                }
                            };
                            pending.insert(k, Instant::now() + debounce);
                        }
                    }
                    _ = ticker.tick() => {
                        if pending.is_empty() {
                            continue;
                        }
                        let now = Instant::now();
                        let ready: Vec<PendingKey> = pending
                            .iter()
                            .filter(|(_, due)| now >= **due)
                            .map(|(k, _)| k.clone())
                            .collect();
                        for k in ready {
                            pending.remove(&k);
                            let evt = match k {
                                PendingKey::Worktree { worktree_path, tier } => {
                                    WatchEvent::WorktreeChanged { worktree_path, tier }
                                }
                                PendingKey::TodoFile(path) => WatchEvent::TodoFileChanged { path },
                                PendingKey::OpsDaily(path) => WatchEvent::OpsDailyChanged { path },
                            };
                            if out_tx.send(evt).is_err() {
                                return;
                            }
                        }
                    }
                }
            }
        });

        Ok((
            Self {
                watcher,
                config,
                registry,
                ui_visible,
                event_tx,
                _debounce_task: debounce_task,
            },
            event_rx,
        ))
    }

    /// Dynamically toggle between visible (`350ms` Tier-2 debounce) and hidden (`2000ms` energy-saving).
    pub fn set_ui_visible(&self, visible: bool) {
        self.ui_visible.store(visible, Ordering::Relaxed);
    }

    /// Return whether the watcher is currently in visible (fast-debounce) mode.
    pub fn is_ui_visible(&self) -> bool {
        self.ui_visible.load(Ordering::Relaxed)
    }

    /// Watch `<notes_dir>` non-recursively for `todo-YYYY-MM-DD.md` and `ops-daily.md`.
    pub fn watch_notes_dir(&mut self, notes_dir: &Path) -> Result<()> {
        if !notes_dir.is_dir() {
            return Ok(());
        }
        let canonical = dunce::canonicalize(notes_dir).unwrap_or_else(|_| notes_dir.to_path_buf());
        self.watcher
            .watch(&canonical, RecursiveMode::NonRecursive)
            .map_err(|e| SidecarError::Internal(format!("watch notes dir failed: {e}")))?;
        let mut guard = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        guard.notes_dir = Some(canonical.clone());
        guard
            .path_to_target
            .insert(canonical, RegisteredTarget::NotesDir);
        Ok(())
    }

    /// Register Tier-1 (`.git` metadata) and bounded Tier-2 (workspace) watches for a worktree.
    pub fn register_worktree(&mut self, wt: &DiscoveredWorktree) -> Result<()> {
        if wt.orphan_reason.is_some() || !wt.worktree_path.is_dir() {
            return Ok(());
        }

        // Tier-1: `.git/HEAD`, `.git/index`, `.git/refs/` (shallow), `.git/worktrees/`.
        let tier1_candidates = collect_tier1_paths(&wt.git_dir, &wt.common_git_dir);
        for p in tier1_candidates {
            let canonical = dunce::canonicalize(&p).unwrap_or(p);
            let already = {
                let guard = self.registry.lock().unwrap_or_else(|e| e.into_inner());
                guard.path_to_target.contains_key(&canonical)
            };
            if already {
                continue;
            }
            if self
                .watcher
                .watch(&canonical, RecursiveMode::NonRecursive)
                .is_ok()
            {
                let mut guard = self.registry.lock().unwrap_or_else(|e| e.into_inner());
                guard
                    .path_to_target
                    .insert(canonical, RegisteredTarget::Tier1(wt.worktree_path.clone()));
                guard.tier1_count += 1;
            }
        }

        // Tier-2: bounded non-recursive workspace directory registration.
        if !self.config.enable_workspace_tier2 {
            return Ok(());
        }

        let global_cap = self.config.max_watched_dirs.min(MAX_WATCHED_DIRS);
        let per_repo_cap = self.config.max_dirs_per_repo;
        let current_global = {
            let guard = self.registry.lock().unwrap_or_else(|e| e.into_inner());
            guard.tier2_count
        };

        let (dirs, degraded_reason) = collect_tier2_workspace_dirs(
            &wt.worktree_path,
            per_repo_cap,
            global_cap.saturating_sub(current_global),
        );

        if let Some(reason) = degraded_reason {
            {
                let mut guard = self.registry.lock().unwrap_or_else(|e| e.into_inner());
                guard.degraded_worktrees.insert(wt.worktree_path.clone());
            }
            let _ = self.event_tx.send(WatchEvent::Tier2Degraded {
                worktree_path: wt.worktree_path.clone(),
                reason,
            });
            return Ok(());
        }

        for dir in dirs {
            let canonical = dunce::canonicalize(&dir).unwrap_or(dir);
            let already = {
                let guard = self.registry.lock().unwrap_or_else(|e| e.into_inner());
                guard.path_to_target.contains_key(&canonical)
            };
            if already {
                continue;
            }
            if self
                .watcher
                .watch(&canonical, RecursiveMode::NonRecursive)
                .is_ok()
            {
                let mut guard = self.registry.lock().unwrap_or_else(|e| e.into_inner());
                guard
                    .path_to_target
                    .insert(canonical, RegisteredTarget::Tier2(wt.worktree_path.clone()));
                guard.tier2_count += 1;
            }
        }

        Ok(())
    }

    /// Explicitly degrade a worktree (e.g. after a 3s probe timeout) to Tier-1 only.
    pub fn degrade_worktree_tier2(&mut self, worktree_path: &Path, reason: &str) {
        let to_unwatch: Vec<PathBuf> = {
            let mut guard = self.registry.lock().unwrap_or_else(|e| e.into_inner());
            guard.degraded_worktrees.insert(worktree_path.to_path_buf());
            let matched: Vec<PathBuf> = guard
                .path_to_target
                .iter()
                .filter_map(|(p, target)| match target {
                    RegisteredTarget::Tier2(wt) if wt == worktree_path => Some(p.clone()),
                    _ => None,
                })
                .collect();
            for p in &matched {
                guard.path_to_target.remove(p);
                guard.tier2_count = guard.tier2_count.saturating_sub(1);
            }
            matched
        };

        for p in to_unwatch {
            let _ = self.watcher.unwatch(&p);
        }

        let _ = self.event_tx.send(WatchEvent::Tier2Degraded {
            worktree_path: worktree_path.to_path_buf(),
            reason: reason.to_string(),
        });
    }

    /// Return current handle counts and degraded worktree list.
    pub fn stats(&self) -> WatcherStats {
        let guard = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        WatcherStats {
            tier1_watches: guard.tier1_count,
            tier2_watches: guard.tier2_count,
            degraded_worktrees: guard.degraded_worktrees.iter().cloned().collect(),
        }
    }
}

fn collect_tier1_paths(git_dir: &Path, common_git_dir: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for base in [git_dir, common_git_dir] {
        if base.is_dir() {
            paths.push(base.to_path_buf());
        }
        for sub in ["HEAD", "index", "refs", "worktrees"] {
            let p = base.join(sub);
            if p.exists() {
                paths.push(p);
            }
        }
        // Watch immediate refs subdirs (e.g., refs/heads, refs/remotes) non-recursively.
        let refs_dir = base.join("refs");
        if let Ok(entries) = fs::read_dir(&refs_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    paths.push(p);
                }
            }
        }
    }
    paths
}

/// Non-recursively collect eligible workspace directories under `worktree_path`, pruning
/// [`crate::scanner::PRUNE_BLACKLIST`] and enforcing per-repo and global watch caps.
pub fn collect_tier2_workspace_dirs(
    worktree_path: &Path,
    per_repo_cap: usize,
    remaining_global_cap: usize,
) -> (Vec<PathBuf>, Option<String>) {
    let mut result = Vec::new();
    let mut queue = VecDeque::new();
    let mut visited = HashSet::new();

    if !worktree_path.is_dir() {
        return (result, None);
    }

    queue.push_back(worktree_path.to_path_buf());

    while let Some(dir) = queue.pop_front() {
        let Ok(canonical) = dunce::canonicalize(&dir) else {
            continue;
        };
        if !visited.insert(canonical.clone()) {
            continue;
        }

        if result.len() >= per_repo_cap {
            return (
                Vec::new(),
                Some(format!("PER_REPO_WATCH_LIMIT_{per_repo_cap}")),
            );
        }
        if result.len() >= remaining_global_cap {
            return (
                Vec::new(),
                Some(format!("GLOBAL_WATCH_LIMIT_{MAX_WATCHED_DIRS}")),
            );
        }

        result.push(canonical.clone());

        let Ok(entries) = fs::read_dir(&canonical) else {
            continue;
        };
        for entry in entries.flatten() {
            let name_os = entry.file_name();
            let Some(name) = name_os.to_str() else {
                continue;
            };
            if name == ".git" || name.starts_with('.') || is_pruned_dir_name(name) {
                continue;
            }
            let child = entry.path();
            if child.is_dir() {
                queue.push_back(child);
            }
        }
    }

    (result, None)
}

/// Returns `true` if `file_name` matches `todo-YYYY-MM-DD.md`.
pub fn is_todo_markdown_filename(file_name: &str) -> bool {
    let Some(rest) = file_name.strip_prefix("todo-") else {
        return false;
    };
    let Some(date_part) = rest.strip_suffix(".md") else {
        return false;
    };
    let bytes = date_part.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit)
}

/// Returns `true` if `file_name` matches `ops-daily.md` or dated `YYYY-MM-DD.md`.
pub fn is_ops_daily_markdown_filename(file_name: &str) -> bool {
    if file_name == "ops-daily.md" {
        return true;
    }
    let Some(date_part) = file_name.strip_suffix(".md") else {
        return false;
    };
    let bytes = date_part.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todo_filename_matcher_accepts_only_valid_dates() {
        assert!(is_todo_markdown_filename("todo-2026-12-25.md"));
        assert!(!is_todo_markdown_filename("todo-latest.md"));
        assert!(!is_todo_markdown_filename("ops-daily.md"));
        assert!(!is_todo_markdown_filename(".todo-2026-12-25.md.tmp.123"));
    }

    #[test]
    fn tier2_collector_prunes_blacklist_and_trips_per_repo_cap() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("src/api")).expect("mkdir");
        fs::create_dir_all(dir.path().join("node_modules/pkg/a/b")).expect("mkdir");
        fs::create_dir_all(dir.path().join("target/debug")).expect("mkdir");

        let (dirs, degraded) = collect_tier2_workspace_dirs(dir.path(), 512, 4096);
        assert!(degraded.is_none());
        assert_eq!(dirs.len(), 3); // root, src, src/api

        // Trip per-repo cap = 2.
        let (dirs_capped, degraded_cap) = collect_tier2_workspace_dirs(dir.path(), 2, 4096);
        assert!(dirs_capped.is_empty());
        assert_eq!(degraded_cap.as_deref(), Some("PER_REPO_WATCH_LIMIT_2"));
    }
}
