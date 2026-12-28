//! Controlled recursive Git repository & multi-tool Worktree scanner (PRD 3.2.1 F1).
//!
//! Features:
//! - Symlink cycle detection via canonicalized path tracking + Unix `(dev, ino)` deduplication.
//! - Hard directory pruning blacklist (`node_modules`, `.venv`, `target`, etc.).
//! - Privileged hidden worktree namespace penetration (`.claude/worktrees/*`,
//!   `.vibe-kanban-workspaces/*`, `.codex/worktrees/*`, `.cursor/worktrees/*`,
//!   `.grok-build/worktrees/*`, `.worktrees/*`, `worktrees/*`).
//! - Bidirectional topology discovery:
//!   - Form A: Main repo `.git/` directory + reverse index of `.git/worktrees/*/gitdir`
//!     (discovers external linked worktrees outside `scan_roots` and flags `MissingWorktreeDir`).
//!   - Form B: Linked worktree `.git` pointer file (`gitdir:` + `commondir` resolution,
//!     and flags `BrokenGitdirLink`).
//! - Accurate [`SourceTool`] classification.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::watcher::is_todo_markdown_filename;
use crate::{LocalPathDiscovery, OrphanReason, SourceTool, SuggestedRoot, DEFAULT_MAX_SCAN_DEPTH};

/// Hard directory pruning blacklist (PRD 3.2.1). Never traversed and never Tier-2 watched.
pub const PRUNE_BLACKLIST: &[&str] = &[
    "node_modules",
    ".venv",
    "venv",
    "target",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".turbo",
    "vendor",
    "Pods",
    "DerivedData",
    "__pycache__",
    ".gradle",
    ".cargo",
    ".Trash",
];

/// Hidden parent directories whose `worktrees` child holds coding agent worktrees.
const HIDDEN_WORKTREE_PARENTS: &[&str] = &[
    ".claude",
    ".codex",
    ".cursor",
    ".grok-build",
    ".dsh",
    ".opencode",
];

/// Hidden directories whose direct children are coding agent worktrees.
const HIDDEN_WORKTREE_CONTAINERS: &[&str] = &[".vibe-kanban-workspaces", ".worktrees"];

/// A discovered Git worktree (main, linked, or orphan) ready for probing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredWorktree {
    /// First 16 hex chars of SHA-256 of canonical common `.git` path.
    pub repo_id: String,
    /// Directory name of the main repository.
    pub repo_name: String,
    /// Canonical absolute path of the main repository root.
    pub main_repo_path: PathBuf,
    /// Canonical absolute path of this worktree (or normalized path when missing on disk).
    pub worktree_path: PathBuf,
    /// Git metadata directory for this worktree (e.g. `<main>/.git` or `<main>/.git/worktrees/<id>`).
    pub git_dir: PathBuf,
    /// Common `.git` directory shared by all worktrees of the same repository.
    pub common_git_dir: PathBuf,
    /// Classified originating tool.
    pub source_tool: SourceTool,
    /// Present if the worktree metadata or directory is broken/missing.
    pub orphan_reason: Option<OrphanReason>,
}

/// Returns `true` if `dir_name` is on the hard pruning blacklist.
pub fn is_pruned_dir_name(dir_name: &str) -> bool {
    PRUNE_BLACKLIST.contains(&dir_name)
}

/// Compute the stable 16-hex-char `repo_id` from a canonical common `.git` path.
pub fn compute_repo_id(common_git_dir: &Path) -> String {
    let canonical =
        dunce::canonicalize(common_git_dir).unwrap_or_else(|_| common_git_dir.to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(canonical.to_string_lossy().as_bytes());
    let digest = hex::encode(hasher.finalize());
    digest[..16].to_string()
}

/// Classify [`SourceTool`] from a worktree path and whether it is the main worktree.
pub fn classify_source_tool(worktree_path: &Path, is_main_worktree: bool) -> SourceTool {
    if is_main_worktree {
        return SourceTool::MainWorktree;
    }
    let normalized = normalize_slashes(worktree_path);
    if normalized.contains("/.claude/worktrees/") {
        SourceTool::ClaudeCode
    } else if normalized.contains("/.codex/worktrees/") {
        SourceTool::Codex
    } else if normalized.contains("/.vibe-kanban-workspaces/") {
        SourceTool::VibeKanban
    } else if normalized.contains("/.grok-build/worktrees/") {
        SourceTool::GrokBuild
    } else if normalized.contains("/.cursor/worktrees/") {
        SourceTool::Cursor
    } else if normalized.contains("/.dsh/worktrees/") {
        SourceTool::Dsh
    } else if normalized.contains("/.opencode/worktrees/") {
        SourceTool::OpenCode
    } else {
        SourceTool::GitCli
    }
}

fn normalize_slashes(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if s.ends_with('/') {
        s
    } else {
        format!("{s}/")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VisitMode {
    Normal,
    /// Inside `.claude`, `.codex`, `.cursor`, or `.grok-build`: only descend into `worktrees`.
    HiddenWorktreeParent,
    /// Inside `.../worktrees`, `.vibe-kanban-workspaces`, or `.worktrees`: scan children as worktrees.
    WorktreeContainer,
}

#[derive(Debug)]
struct QueueEntry {
    path: PathBuf,
    depth: u8,
    mode: VisitMode,
}

/// Scan the configured `roots` up to `max_scan_depth` (clamped to `1..=8`, default `5`).
pub fn scan_roots(roots: &[PathBuf], max_scan_depth: u8) -> Vec<DiscoveredWorktree> {
    let effective_max_depth = if max_scan_depth == 0 {
        DEFAULT_MAX_SCAN_DEPTH
    } else {
        max_scan_depth.clamp(1, 8)
    };

    let mut discovered: BTreeMap<PathBuf, DiscoveredWorktree> = BTreeMap::new();
    let mut visited_realpaths: HashSet<PathBuf> = HashSet::new();
    #[cfg(unix)]
    let mut visited_inodes: HashSet<(u64, u64)> = HashSet::new();

    let mut queue: VecDeque<QueueEntry> = VecDeque::new();
    for root in roots {
        if root.is_dir() {
            queue.push_back(QueueEntry {
                path: root.clone(),
                depth: 0,
                mode: VisitMode::Normal,
            });
        }
    }

    while let Some(entry) = queue.pop_front() {
        let Ok(canonical) = dunce::canonicalize(&entry.path) else {
            continue;
        };

        // Symlink cycle guard: canonical path + Unix (dev, ino).
        if !visited_realpaths.insert(canonical.clone()) {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let Ok(meta) = fs::metadata(&canonical) {
                if !visited_inodes.insert((meta.dev(), meta.ino())) {
                    continue;
                }
            }
        }

        // Check if this directory is a Git repository (Form A) or linked worktree (Form B).
        let dot_git = canonical.join(".git");
        let mut is_git_root = false;
        if let Ok(git_meta) = fs::symlink_metadata(&dot_git) {
            if git_meta.is_dir() {
                if let Some(main_wt) = inspect_main_repo(&canonical, &dot_git, &mut discovered) {
                    insert_worktree(&mut discovered, main_wt);
                    is_git_root = true;
                }
            } else if git_meta.is_file() {
                let linked_wt = inspect_linked_worktree(&canonical, &dot_git);
                insert_worktree(&mut discovered, linked_wt);
                is_git_root = true;
            }
        }

        // Even if we hit max_depth on a git root, still penetrate its privileged worktree containers.
        if is_git_root {
            enqueue_privileged_containers(&canonical, entry.depth, &mut queue);
        }

        if entry.mode == VisitMode::Normal && entry.depth >= effective_max_depth {
            continue;
        }

        let Ok(read_dir) = fs::read_dir(&canonical) else {
            // Silently ignore EACCES or transient disappearance.
            continue;
        };

        for child_res in read_dir {
            let Ok(child) = child_res else {
                continue;
            };
            let file_name_os = child.file_name();
            let Some(name) = file_name_os.to_str() else {
                continue;
            };

            if name == ".git" || is_pruned_dir_name(name) {
                continue;
            }

            let child_path = child.path();
            let Ok(child_meta) = fs::metadata(&child_path) else {
                continue;
            };
            if !child_meta.is_dir() {
                continue;
            }

            match entry.mode {
                VisitMode::HiddenWorktreeParent => {
                    if name == "worktrees" {
                        queue.push_back(QueueEntry {
                            path: child_path,
                            depth: entry.depth,
                            mode: VisitMode::WorktreeContainer,
                        });
                    }
                }
                VisitMode::WorktreeContainer => {
                    // Direct child of a worktree container (e.g. .claude/worktrees/wt-1).
                    // Inspect it as a normal node at depth = effective_max_depth so we inspect its
                    // `.git` without recursing deeply into its source tree.
                    queue.push_back(QueueEntry {
                        path: child_path,
                        depth: effective_max_depth,
                        mode: VisitMode::Normal,
                    });
                }
                VisitMode::Normal => {
                    if HIDDEN_WORKTREE_PARENTS.contains(&name) {
                        queue.push_back(QueueEntry {
                            path: child_path,
                            depth: entry.depth,
                            mode: VisitMode::HiddenWorktreeParent,
                        });
                    } else if HIDDEN_WORKTREE_CONTAINERS.contains(&name) || name == "worktrees" {
                        queue.push_back(QueueEntry {
                            path: child_path,
                            depth: entry.depth,
                            mode: VisitMode::WorktreeContainer,
                        });
                    } else if name.starts_with('.') {
                        // Skip non-whitelisted hidden directories (.cache, .vscode, .idea, etc.).
                        continue;
                    } else if !is_git_root {
                        // Only recurse into normal subdirectories if we haven't already found a repo
                        // here (privileged worktree namespaces inside repos are handled above).
                        queue.push_back(QueueEntry {
                            path: child_path,
                            depth: entry.depth.saturating_add(1),
                            mode: VisitMode::Normal,
                        });
                    }
                }
            }
        }
    }

    discovered.into_values().collect()
}

fn enqueue_privileged_containers(repo_root: &Path, depth: u8, queue: &mut VecDeque<QueueEntry>) {
    for parent in HIDDEN_WORKTREE_PARENTS {
        let p = repo_root.join(parent);
        if p.is_dir() {
            queue.push_back(QueueEntry {
                path: p,
                depth,
                mode: VisitMode::HiddenWorktreeParent,
            });
        }
    }
    for container in HIDDEN_WORKTREE_CONTAINERS
        .iter()
        .chain(std::iter::once(&"worktrees"))
    {
        let p = repo_root.join(container);
        if p.is_dir() {
            queue.push_back(QueueEntry {
                path: p,
                depth,
                mode: VisitMode::WorktreeContainer,
            });
        }
    }
}

/// Form A: Main repository with `.git/` directory. Also reverse-indexes `.git/worktrees/*/gitdir`.
fn inspect_main_repo(
    repo_root: &Path,
    dot_git_dir: &Path,
    discovered: &mut BTreeMap<PathBuf, DiscoveredWorktree>,
) -> Option<DiscoveredWorktree> {
    if !dot_git_dir.join("HEAD").is_file() || !dot_git_dir.join("config").is_file() {
        return None;
    }

    let common_git_dir =
        dunce::canonicalize(dot_git_dir).unwrap_or_else(|_| dot_git_dir.to_path_buf());
    let main_repo_path = dunce::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let repo_id = compute_repo_id(&common_git_dir);
    let repo_name = dir_name_or_fallback(&main_repo_path);

    // Reverse-index `.git/worktrees/*/gitdir` to discover external linked worktrees & orphans.
    let worktrees_meta_dir = common_git_dir.join("worktrees");
    if let Ok(entries) = fs::read_dir(&worktrees_meta_dir) {
        for entry_res in entries {
            let Ok(entry) = entry_res else {
                continue;
            };
            let wt_meta_dir = entry.path();
            if !wt_meta_dir.is_dir() {
                continue;
            }
            let gitdir_file = wt_meta_dir.join("gitdir");
            let Ok(raw_gitdir) = fs::read_to_string(&gitdir_file) else {
                continue;
            };
            let trimmed = raw_gitdir.trim();
            if trimmed.is_empty() {
                continue;
            }

            let target_path = resolve_path_relative_to(&wt_meta_dir, trimmed);
            // `gitdir` normally points to `<worktree>/.git`.
            let wt_dir = if target_path.file_name().and_then(|n| n.to_str()) == Some(".git") {
                target_path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or(target_path)
            } else {
                target_path
            };

            if wt_dir.is_dir() {
                let canonical_wt = dunce::canonicalize(&wt_dir).unwrap_or(wt_dir);
                let source_tool = classify_source_tool(&canonical_wt, false);
                let wt = DiscoveredWorktree {
                    repo_id: repo_id.clone(),
                    repo_name: repo_name.clone(),
                    main_repo_path: main_repo_path.clone(),
                    worktree_path: canonical_wt,
                    git_dir: dunce::canonicalize(&wt_meta_dir).unwrap_or(wt_meta_dir),
                    common_git_dir: common_git_dir.clone(),
                    source_tool,
                    orphan_reason: None,
                };
                insert_worktree(discovered, wt);
            } else {
                // Directory was deleted without `git worktree prune` -> MissingWorktreeDir orphan.
                let source_tool = classify_source_tool(&wt_dir, false);
                let wt = DiscoveredWorktree {
                    repo_id: repo_id.clone(),
                    repo_name: repo_name.clone(),
                    main_repo_path: main_repo_path.clone(),
                    worktree_path: wt_dir,
                    git_dir: dunce::canonicalize(&wt_meta_dir).unwrap_or(wt_meta_dir),
                    common_git_dir: common_git_dir.clone(),
                    source_tool,
                    orphan_reason: Some(OrphanReason::MissingWorktreeDir),
                };
                insert_worktree(discovered, wt);
            }
        }
    }

    Some(DiscoveredWorktree {
        repo_id,
        repo_name,
        main_repo_path: main_repo_path.clone(),
        worktree_path: main_repo_path,
        git_dir: common_git_dir.clone(),
        common_git_dir,
        source_tool: SourceTool::MainWorktree,
        orphan_reason: None,
    })
}

/// Form B: Linked worktree with a `.git` regular file containing `gitdir: <path>`.
fn inspect_linked_worktree(worktree_root: &Path, dot_git_file: &Path) -> DiscoveredWorktree {
    let canonical_wt =
        dunce::canonicalize(worktree_root).unwrap_or_else(|_| worktree_root.to_path_buf());
    let source_tool = classify_source_tool(&canonical_wt, false);

    let parsed_gitdir = fs::read_to_string(dot_git_file)
        .ok()
        .and_then(|content| parse_gitdir_pointer(&content))
        .map(|raw| resolve_path_relative_to(&canonical_wt, &raw));

    if let Some(git_dir) = parsed_gitdir {
        if git_dir.is_dir() {
            let canonical_git_dir = dunce::canonicalize(&git_dir).unwrap_or(git_dir);
            let common_git_dir = resolve_common_git_dir(&canonical_git_dir);
            let main_repo_path = common_git_dir
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| canonical_wt.clone());
            let main_repo_path = dunce::canonicalize(&main_repo_path).unwrap_or(main_repo_path);
            let repo_id = compute_repo_id(&common_git_dir);
            let repo_name = dir_name_or_fallback(&main_repo_path);

            return DiscoveredWorktree {
                repo_id,
                repo_name,
                main_repo_path,
                worktree_path: canonical_wt,
                git_dir: canonical_git_dir,
                common_git_dir,
                source_tool,
                orphan_reason: None,
            };
        }
    }

    // Broken gitdir link -> BrokenGitdirLink orphan.
    let repo_id = compute_repo_id(&canonical_wt);
    let repo_name = dir_name_or_fallback(&canonical_wt);
    DiscoveredWorktree {
        repo_id,
        repo_name,
        main_repo_path: canonical_wt.clone(),
        worktree_path: canonical_wt.clone(),
        git_dir: dot_git_file.to_path_buf(),
        common_git_dir: dot_git_file.to_path_buf(),
        source_tool,
        orphan_reason: Some(OrphanReason::BrokenGitdirLink),
    }
}

fn parse_gitdir_pointer(content: &str) -> Option<String> {
    let first_line = content.lines().next()?.trim();
    let rest = first_line.strip_prefix("gitdir:")?.trim();
    if rest.is_empty() {
        None
    } else {
        Some(rest.to_string())
    }
}

fn resolve_common_git_dir(git_dir: &Path) -> PathBuf {
    let commondir_file = git_dir.join("commondir");
    if let Ok(raw) = fs::read_to_string(&commondir_file) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let resolved = resolve_path_relative_to(git_dir, trimmed);
            return dunce::canonicalize(&resolved).unwrap_or(resolved);
        }
    }
    git_dir.to_path_buf()
}

fn resolve_path_relative_to(base: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

fn dir_name_or_fallback(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn insert_worktree(
    discovered: &mut BTreeMap<PathBuf, DiscoveredWorktree>,
    candidate: DiscoveredWorktree,
) {
    let key = candidate.worktree_path.clone();
    match discovered.get(&key) {
        Some(existing) if existing.orphan_reason.is_none() && candidate.orphan_reason.is_some() => {
            // Keep healthy record over orphan record.
        }
        _ => {
            discovered.insert(key, candidate);
        }
    }
}

/// Heavy OS / user media directories skipped during lightweight onboarding auto-discovery.
const DISCOVERY_PRUNE_NAMES: &[&str] = &[
    "Library",
    "Applications",
    "Movies",
    "Music",
    "Pictures",
    "Videos",
    "Public",
    "Downloads",
    "AppData",
    "Favorites",
    "Saved Games",
    "Parallels",
    "Virtual Machines.localized",
    "iCloud Drive",
    "Dropbox",
    "Google Drive",
    "OneDrive",
    "Creative Cloud Files",
];

/// macOS bundle directory suffixes never entered during lightweight onboarding auto-discovery.
const DISCOVERY_BUNDLE_EXTS: &[&str] = &[
    ".app",
    ".xcodeproj",
    ".xcworkspace",
    ".bundle",
    ".framework",
    ".photoslibrary",
    ".pkg",
    ".dmg",
    ".sparsebundle",
];

/// Hard cap on visited directories during lightweight onboarding auto-discovery.
const DISCOVERY_MAX_VISITED_DIRS: usize = 4000;

/// Maximum depth relative to each discovery starting root (`~`, `~/Documents`, `~/Desktop`).
const DISCOVERY_MAX_DEPTH: u8 = 3;

/// Lightweight local path discovery for Onboarding Step 1.
///
/// Scans `~`, `~/Documents`, and `~/Desktop` (each up to depth 3, strictly pruning hidden
/// directories, [`PRUNE_BLACKLIST`], heavy macOS system/media folders, and `.app` bundles)
/// to suggest real parent directories containing Git repositories and real directories
/// already containing `todo-YYYY-MM-DD.md` files.
pub fn discover_suggested_roots(home_dir: &Path) -> LocalPathDiscovery {
    let canonical_home = dunce::canonicalize(home_dir).unwrap_or_else(|_| home_dir.to_path_buf());

    #[derive(Debug)]
    struct DiscoveryNode {
        path: PathBuf,
        depth: u8,
        skip_special_roots: bool,
    }

    let mut queue: VecDeque<DiscoveryNode> = VecDeque::new();
    let mut visited_realpaths: HashSet<PathBuf> = HashSet::new();
    #[cfg(unix)]
    let mut visited_inodes: HashSet<(u64, u64)> = HashSet::new();

    if canonical_home.is_dir() {
        queue.push_back(DiscoveryNode {
            path: canonical_home.clone(),
            depth: 0,
            skip_special_roots: true,
        });
    }
    for sub in ["Documents", "Desktop"] {
        let p = canonical_home.join(sub);
        if p.is_dir() {
            queue.push_back(DiscoveryNode {
                path: p,
                depth: 0,
                skip_special_roots: false,
            });
        }
    }

    let mut repo_parent_counts: HashMap<PathBuf, u32> = HashMap::new();
    let mut notes_dir_counts: HashMap<PathBuf, u32> = HashMap::new();
    let mut visited_count: usize = 0;

    while let Some(node) = queue.pop_front() {
        if visited_count >= DISCOVERY_MAX_VISITED_DIRS {
            break;
        }
        let Ok(canonical) = dunce::canonicalize(&node.path) else {
            continue;
        };
        if !visited_realpaths.insert(canonical.clone()) {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let Ok(meta) = fs::metadata(&canonical) {
                if !visited_inodes.insert((meta.dev(), meta.ino())) {
                    continue;
                }
            }
        }
        visited_count += 1;

        // Detect Git repo (Form A `.git/` dir or Form B `.git` worktree pointer file).
        if canonical != canonical_home {
            let dot_git = canonical.join(".git");
            if let Ok(git_meta) = fs::symlink_metadata(&dot_git) {
                if (git_meta.is_dir() && dot_git.join("HEAD").is_file()) || git_meta.is_file() {
                    if let Some(parent) = canonical.parent() {
                        *repo_parent_counts.entry(parent.to_path_buf()).or_insert(0) += 1;
                    }
                    // Do not recurse into a Git repository's internal source tree.
                    continue;
                }
            }
        }

        let Ok(entries) = fs::read_dir(&canonical) else {
            continue;
        };

        for entry_res in entries {
            let Ok(entry) = entry_res else {
                continue;
            };
            let file_name_os = entry.file_name();
            let Some(name) = file_name_os.to_str() else {
                continue;
            };
            let child_path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };

            if file_type.is_file() {
                if is_todo_markdown_filename(name) {
                    *notes_dir_counts.entry(canonical.clone()).or_insert(0) += 1;
                }
                continue;
            }

            if !file_type.is_dir() || node.depth >= DISCOVERY_MAX_DEPTH {
                continue;
            }

            if name.starts_with('.')
                || is_pruned_dir_name(name)
                || DISCOVERY_PRUNE_NAMES.contains(&name)
                || has_discovery_bundle_ext(name)
            {
                continue;
            }
            if node.skip_special_roots && matches!(name, "Documents" | "Desktop") {
                continue;
            }

            queue.push_back(DiscoveryNode {
                path: child_path,
                depth: node.depth.saturating_add(1),
                skip_special_roots: false,
            });
        }
    }

    let mut suggested_roots: Vec<SuggestedRoot> = repo_parent_counts
        .into_iter()
        .map(|(parent, repo_count)| SuggestedRoot {
            path: format_tilde_path(&parent, &canonical_home),
            repo_count,
        })
        .collect();
    suggested_roots.sort_by(|a, b| b.repo_count.cmp(&a.repo_count).then(a.path.cmp(&b.path)));
    suggested_roots.truncate(12);

    let mut notes_entries: Vec<(String, u32)> = notes_dir_counts
        .into_iter()
        .map(|(dir, count)| (format_tilde_path(&dir, &canonical_home), count))
        .collect();
    notes_entries.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    notes_entries.truncate(8);
    let suggested_notes_dirs = notes_entries.into_iter().map(|(p, _)| p).collect();

    LocalPathDiscovery {
        suggested_roots,
        suggested_notes_dirs,
    }
}

fn has_discovery_bundle_ext(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    DISCOVERY_BUNDLE_EXTS.iter().any(|ext| lower.ends_with(ext))
}

fn format_tilde_path(path: &Path, canonical_home: &Path) -> String {
    if path == canonical_home {
        return "~".to_string();
    }
    if let Ok(rel) = path.strip_prefix(canonical_home) {
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if !rel_str.is_empty() {
            return format!("~/{rel_str}");
        }
    }
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_source_tool_matches_all_agent_namespaces() {
        assert_eq!(
            classify_source_tool(Path::new("/code/app"), true),
            SourceTool::MainWorktree
        );
        assert_eq!(
            classify_source_tool(Path::new("/code/app/.claude/worktrees/feat-1"), false),
            SourceTool::ClaudeCode
        );
        assert_eq!(
            classify_source_tool(Path::new("/Users/me/.codex/worktrees/fix-2"), false),
            SourceTool::Codex
        );
        assert_eq!(
            classify_source_tool(Path::new("/code/app/.vibe-kanban-workspaces/ui"), false),
            SourceTool::VibeKanban
        );
        assert_eq!(
            classify_source_tool(Path::new("/code/app/.grok-build/worktrees/x"), false),
            SourceTool::GrokBuild
        );
        assert_eq!(
            classify_source_tool(Path::new("/code/app/.cursor/worktrees/y"), false),
            SourceTool::Cursor
        );
        assert_eq!(
            classify_source_tool(Path::new("/tmp/other-wt"), false),
            SourceTool::GitCli
        );
    }

    #[test]
    fn broken_gitdir_pointer_detected_as_orphan() {
        let dir = tempfile::tempdir().expect("tempdir");
        let wt = dir.path().join("broken-wt");
        fs::create_dir_all(&wt).expect("mkdir");
        fs::write(
            wt.join(".git"),
            "gitdir: /nonexistent/path/to/.git/worktrees/x\n",
        )
        .expect("write .git");

        let found = scan_roots(&[dir.path().to_path_buf()], 5);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].orphan_reason, Some(OrphanReason::BrokenGitdirLink));
    }
}
