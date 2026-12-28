//! Environment & binary path resolver implementing [`crate::EnvResolver`].
//!
//! - **macOS / Unix**: Probes the user's Login Shell (`$SHELL -lic`) with a hard timeout
//!   (default 2000ms) and delimiter markers ([`BrandConfig::PATH_PROBE_BEGIN`] /
//!   [`BrandConfig::PATH_PROBE_END`]) to extract the real interactive `$PATH` even when
//!   launched from Finder / launchd with a minimal PATH. Merges static Homebrew / Cargo /
//!   local bin fallbacks if the shell hangs or omits them.
//! - **Windows**: Penetrates Git shims (`Git\cmd\git.exe`, `scoop\shims\git.exe`,
//!   `%ProgramFiles%\Git\mingw64\bin\git.exe`, `%ProgramFiles(x86)%\Git\mingw64\bin\git.exe`,
//!   `%LOCALAPPDATA%\Programs\Git\mingw64\bin\git.exe`) directly to `mingw64\bin\git.exe` so
//!   high-frequency probes never leave suspended shim orphan processes, and resolves
//!   `.exe` / `.cmd` / `.bat` agent CLIs across standard Windows user/program directories.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread;
use std::time::{Duration, Instant};

use crate::{BrandConfig, DetectedTool, EnvResolver, EnvSelfCheckReport};

/// Default hard timeout for macOS Login Shell `$PATH` extraction (PRD 3.2.4 / F4-UT-02).
pub const DEFAULT_SHELL_PROBE_TIMEOUT: Duration = Duration::from_millis(2000);

/// Default timeout for probing `--version` on discovered binaries.
pub const DEFAULT_VERSION_PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

/// Standard agent & editor CLIs detected during environment self-check.
pub const AGENT_CLI_NAMES: &[&str] = &[
    "claude",
    "codex",
    "agy",
    "antigravity",
    "cursor",
    "dsh",
    "opencode",
    "code",
];

/// Extended tool detection record including optional `--version` output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolVersionInfo {
    pub name: String,
    pub path: PathBuf,
    pub version: Option<String>,
}

/// Cross-platform implementation of [`EnvResolver`] (named `MacOsEnvResolver` for 100%
/// backward compatibility; also aliased as [`PlatformEnvResolver`]).
#[derive(Debug, Clone, Default)]
pub struct MacOsEnvResolver {
    /// Optional override for `$SHELL` (primarily for deterministic Unix testing).
    pub shell_override: Option<PathBuf>,
    /// Optional override for `$HOME` / `%USERPROFILE%` (primarily for deterministic testing).
    pub home_override: Option<PathBuf>,
    /// Optional override for login shell probe timeout.
    pub probe_timeout: Option<Duration>,
}

/// Cross-platform alias for [`MacOsEnvResolver`].
pub type PlatformEnvResolver = MacOsEnvResolver;

impl MacOsEnvResolver {
    /// Create a new resolver using current process environment defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a resolver with custom shell / home overrides (useful in tests).
    pub fn with_overrides(
        shell_override: Option<PathBuf>,
        home_override: Option<PathBuf>,
        probe_timeout: Option<Duration>,
    ) -> Self {
        Self {
            shell_override,
            home_override,
            probe_timeout,
        }
    }

    fn effective_home(&self) -> Option<PathBuf> {
        self.home_override
            .clone()
            .or_else(dirs::home_dir)
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
    }

    #[cfg(unix)]
    fn effective_shell(&self) -> PathBuf {
        if let Some(shell) = &self.shell_override {
            return shell.clone();
        }
        if let Some(shell) = std::env::var_os("SHELL") {
            let pb = PathBuf::from(shell);
            if !pb.as_os_str().is_empty() {
                return pb;
            }
        }
        PathBuf::from("/bin/zsh")
    }

    fn effective_timeout(&self) -> Duration {
        self.probe_timeout.unwrap_or(DEFAULT_SHELL_PROBE_TIMEOUT)
    }

    /// Build static fallback PATH entries for GUI launches on the current OS.
    pub fn static_fallback_paths(&self) -> Vec<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            let home = self.effective_home();
            let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
            let local_appdata = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
            let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
            let program_files_x86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
            windows_static_fallback_paths(
                home.as_deref(),
                appdata.as_deref(),
                local_appdata.as_deref(),
                program_files.as_deref(),
                program_files_x86.as_deref(),
            )
        }

        #[cfg(not(target_os = "windows"))]
        {
            let mut entries = vec![
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/opt/homebrew/sbin"),
                PathBuf::from("/usr/local/bin"),
            ];
            if let Some(home) = self.effective_home() {
                entries.push(home.join(".local").join("bin"));
                entries.push(home.join(".opencode").join("bin"));
                entries.push(home.join(".cargo").join("bin"));
            }
            entries.push(PathBuf::from("/usr/bin"));
            entries.push(PathBuf::from("/bin"));
            entries
        }
    }

    fn resolve_git_in_paths(&self, paths: &[PathBuf]) -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            if let Some(found) = find_executable_in_paths("git", paths) {
                return Some(penetrate_windows_git_shim(&found));
            }
            let home = self.effective_home();
            let local_appdata = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
            let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
            let program_files_x86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
            windows_known_git_paths(
                home.as_deref(),
                local_appdata.as_deref(),
                program_files.as_deref(),
                program_files_x86.as_deref(),
            )
            .into_iter()
            .find(|p| p.is_file())
        }

        #[cfg(not(target_os = "windows"))]
        {
            find_executable_in_paths("git", paths)
        }
    }

    /// Detect `git` plus all configured agent/editor CLIs along with version strings.
    pub fn detect_tools_with_versions(&self) -> Vec<ToolVersionInfo> {
        let paths = self.resolve_shell_path(self.effective_timeout());
        let mut results = Vec::new();
        if let Some(git_path) = self.resolve_git_in_paths(&paths) {
            let version = probe_binary_version(&git_path, DEFAULT_VERSION_PROBE_TIMEOUT);
            results.push(ToolVersionInfo {
                name: "git".to_string(),
                path: git_path,
                version,
            });
        }
        for &name in AGENT_CLI_NAMES {
            if let Some(bin_path) = find_executable_in_paths(name, &paths) {
                let version = probe_binary_version(&bin_path, DEFAULT_VERSION_PROBE_TIMEOUT);
                results.push(ToolVersionInfo {
                    name: name.to_string(),
                    path: bin_path,
                    version,
                });
            }
        }
        results
    }
}

impl EnvResolver for MacOsEnvResolver {
    fn resolve_shell_path(&self, timeout: Duration) -> Vec<PathBuf> {
        let mut merged: Vec<PathBuf> = Vec::new();
        let mut seen: HashSet<PathBuf> = HashSet::new();

        // 1. On Unix, try login shell extraction with delimiter isolation and hard timeout.
        #[cfg(unix)]
        {
            let shell = self.effective_shell();
            if let Some(extracted_raw) = probe_login_shell_path(&shell, timeout) {
                for p in std::env::split_paths(&extracted_raw) {
                    if !p.as_os_str().is_empty() && seen.insert(p.clone()) {
                        merged.push(p);
                    }
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = timeout;
        }

        // 2. Merge current process PATH entries.
        if let Some(current_path) = std::env::var_os("PATH") {
            for p in std::env::split_paths(&current_path) {
                if !p.as_os_str().is_empty() && seen.insert(p.clone()) {
                    merged.push(p);
                }
            }
        }

        // 3. Merge platform static fallback paths.
        for p in self.static_fallback_paths() {
            if !p.as_os_str().is_empty() && seen.insert(p.clone()) {
                merged.push(p);
            }
        }

        merged
    }

    fn resolve_git_binary(&self) -> Option<PathBuf> {
        let paths = self.resolve_shell_path(self.effective_timeout());
        self.resolve_git_in_paths(&paths)
    }

    fn detect_agent_clis(&self) -> Vec<DetectedTool> {
        let paths = self.resolve_shell_path(self.effective_timeout());
        AGENT_CLI_NAMES
            .iter()
            .filter_map(|name| {
                find_executable_in_paths(name, &paths).map(|path| DetectedTool {
                    name: (*name).to_string(),
                    path: path.to_string_lossy().into_owned(),
                })
            })
            .collect()
    }

    fn self_check(&self) -> EnvSelfCheckReport {
        let paths = self.resolve_shell_path(self.effective_timeout());
        let resolved_git_path = self
            .resolve_git_in_paths(&paths)
            .map(|p| p.to_string_lossy().into_owned());
        let detected_agents = AGENT_CLI_NAMES
            .iter()
            .filter_map(|name| {
                find_executable_in_paths(name, &paths).map(|path| DetectedTool {
                    name: (*name).to_string(),
                    path: path.to_string_lossy().into_owned(),
                })
            })
            .collect();
        let tb_in_path = find_executable_in_paths(BrandConfig::CLI_BIN_NAME, &paths).is_some();
        let shell_path_entries = paths
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();

        EnvSelfCheckReport {
            resolved_git_path,
            detected_agents,
            tb_in_path,
            shell_path_entries,
        }
    }
}

/// Return the default platform [`EnvResolver`] implementation.
pub fn default_env_resolver() -> Box<dyn EnvResolver> {
    Box::new(MacOsEnvResolver::new())
}

// ---------------------------------------------------------------------------
// Windows Fallback Paths & Git Shim Penetration (Cross-Platform Testable)
// ---------------------------------------------------------------------------

/// Build ordered Windows static fallback binary directories from standard Windows env roots.
pub fn windows_static_fallback_paths(
    home: Option<&Path>,
    appdata: Option<&Path>,
    local_appdata: Option<&Path>,
    program_files: Option<&Path>,
    program_files_x86: Option<&Path>,
) -> Vec<PathBuf> {
    let mut entries = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !entries.contains(&p) {
            entries.push(p);
        }
    };

    if let Some(h) = home {
        push_unique(h.join(".local").join("bin"));
        push_unique(h.join(".opencode").join("bin"));
        push_unique(h.join(".cargo").join("bin"));
        push_unique(
            h.join("scoop")
                .join("apps")
                .join("git")
                .join("current")
                .join("mingw64")
                .join("bin"),
        );
        push_unique(h.join("scoop").join("shims"));
    }

    if let Some(roaming) = appdata {
        push_unique(roaming.join("npm"));
    } else if let Some(h) = home {
        push_unique(h.join("AppData").join("Roaming").join("npm"));
    }

    let local_buf = local_appdata
        .map(Path::to_path_buf)
        .or_else(|| home.map(|h| h.join("AppData").join("Local")));
    if let Some(local) = local_buf.as_deref() {
        let programs = local.join("Programs");
        push_unique(programs.join("Microsoft VS Code").join("bin"));
        push_unique(
            programs
                .join("cursor")
                .join("resources")
                .join("app")
                .join("bin"),
        );
        push_unique(programs.join("Antigravity").join("bin"));
        push_unique(programs.join("Git").join("mingw64").join("bin"));
        push_unique(programs.join("Git").join("cmd"));
    }

    if let Some(pf) = program_files {
        push_unique(pf.join("Git").join("mingw64").join("bin"));
        push_unique(pf.join("Git").join("cmd"));
    }
    if let Some(pf86) = program_files_x86 {
        push_unique(pf86.join("Git").join("mingw64").join("bin"));
        push_unique(pf86.join("Git").join("cmd"));
    }

    entries
}

/// Build ordered known direct `mingw64\bin\git.exe` (and `mingw32`) install locations on Windows.
pub fn windows_known_git_paths(
    home: Option<&Path>,
    local_appdata: Option<&Path>,
    program_files: Option<&Path>,
    program_files_x86: Option<&Path>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut push_git_root = |root: PathBuf| {
        candidates.push(root.join("mingw64").join("bin").join("git.exe"));
        candidates.push(root.join("mingw32").join("bin").join("git.exe"));
    };

    if let Some(pf) = program_files {
        push_git_root(pf.join("Git"));
    }
    if let Some(pf86) = program_files_x86 {
        push_git_root(pf86.join("Git"));
    }
    if let Some(local) = local_appdata {
        push_git_root(local.join("Programs").join("Git"));
    } else if let Some(h) = home {
        push_git_root(h.join("AppData").join("Local").join("Programs").join("Git"));
    }
    if let Some(h) = home {
        push_git_root(h.join("scoop").join("apps").join("git").join("current"));
    }
    candidates
}

/// Parse a Scoop `.shim` file (e.g. `path = "C:\Users\dev\scoop\apps\git\current\cmd\git.exe"`)
/// and return the extracted target path.
pub fn parse_scoop_shim_target(shim_contents: &str) -> Option<String> {
    for line in shim_contents.lines() {
        let trimmed = line.trim();
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("path") {
            let unquoted = val.trim().trim_matches('"').trim_matches('\'').trim();
            if !unquoted.is_empty() {
                return Some(unquoted.to_string());
            }
        }
    }
    None
}

/// Pure, OS-independent Windows Git shim penetration operating on path strings (`\` or `/`).
///
/// Penetrates:
/// - `...\Git\cmd\git.exe` (or `...\bin\git.exe`) -> `...\Git\mingw64\bin\git.exe` (or `mingw32`)
/// - `...\scoop\shims\git.exe` -> `...\scoop\apps\git\current\mingw64\bin\git.exe` (or `mingw32`)
///
/// Preserves the caller's path separator (`\` on Windows strings, `/` on POSIX paths) and only
/// switches to a penetrated target when `path_exists` confirms the underlying binary exists.
pub fn penetrate_windows_git_shim_str<F>(candidate: &str, path_exists: F) -> String
where
    F: Fn(&str) -> bool,
{
    let sep = if candidate.contains('\\') { '\\' } else { '/' };
    let parts: Vec<&str> = candidate
        .split(['\\', '/'])
        .filter(|s| !s.is_empty())
        .collect();
    let has_leading_sep = candidate.starts_with('/') || candidate.starts_with('\\');

    let Some(file_name) = parts.last() else {
        return candidate.to_string();
    };
    if !file_name.eq_ignore_ascii_case("git.exe") {
        return candidate.to_string();
    }

    // Already pointing to real mingw64/bin/git.exe or mingw32/bin/git.exe.
    if parts.len() >= 3 {
        let grand = parts[parts.len() - 3];
        let parent = parts[parts.len() - 2];
        if parent.eq_ignore_ascii_case("bin")
            && (grand.eq_ignore_ascii_case("mingw64") || grand.eq_ignore_ascii_case("mingw32"))
        {
            return candidate.to_string();
        }
    }

    let join_parts = |prefix: &[&str], suffix: &[&str]| -> String {
        let mut all: Vec<&str> = Vec::with_capacity(prefix.len() + suffix.len());
        all.extend_from_slice(prefix);
        all.extend_from_slice(suffix);
        let joined = all.join(&sep.to_string());
        if has_leading_sep {
            format!("{sep}{joined}")
        } else {
            joined
        }
    };

    if parts.len() >= 3 {
        let parent = parts[parts.len() - 2];
        let grand = parts[parts.len() - 3];

        // Pattern 1: ...\scoop\shims\git.exe -> ...\scoop\apps\git\current\mingw64\bin\git.exe
        if parent.eq_ignore_ascii_case("shims") && grand.eq_ignore_ascii_case("scoop") {
            let scoop_root = &parts[..parts.len() - 2];
            for suffix in [
                &["apps", "git", "current", "mingw64", "bin", "git.exe"][..],
                &["apps", "git", "current", "mingw32", "bin", "git.exe"][..],
                &["apps", "git", "current", "cmd", "git.exe"][..],
            ] {
                let target = join_parts(scoop_root, suffix);
                if path_exists(&target) {
                    return target;
                }
            }
        }

        // Pattern 2: ...\Git\cmd\git.exe or ...\Git\bin\git.exe -> ...\Git\mingw64\bin\git.exe
        if parent.eq_ignore_ascii_case("cmd") || parent.eq_ignore_ascii_case("bin") {
            let git_root = &parts[..parts.len() - 2];
            for suffix in [
                &["mingw64", "bin", "git.exe"][..],
                &["mingw32", "bin", "git.exe"][..],
            ] {
                let target = join_parts(git_root, suffix);
                if path_exists(&target) {
                    return target;
                }
            }
        }
    }

    candidate.to_string()
}

/// Penetrate a Windows `git.exe` shim on the local filesystem (checking optional `.shim` metadata
/// first, then structural `Git\cmd\git.exe` and `scoop\shims\git.exe` penetration).
pub fn penetrate_windows_git_shim(candidate: &Path) -> PathBuf {
    // 1. If a Scoop `.shim` sidecar file exists (e.g. `scoop\shims\git.shim`), follow `path = ...`
    //    and penetrate that target (e.g. `apps\git\current\cmd\git.exe` -> `mingw64\bin\git.exe`).
    let shim_meta = candidate.with_extension("shim");
    if shim_meta.is_file() {
        if let Ok(raw) = std::fs::read_to_string(&shim_meta) {
            if let Some(target_str) = parse_scoop_shim_target(&raw) {
                let penetrated =
                    penetrate_windows_git_shim_str(&target_str, |p| Path::new(p).is_file());
                let pb = PathBuf::from(&penetrated);
                if pb.is_file() {
                    return pb;
                }
            }
        }
    }

    // 2. Direct path-based shim penetration on the local filesystem.
    let cand_str = candidate.to_string_lossy();
    let penetrated = penetrate_windows_git_shim_str(&cand_str, |p| Path::new(p).is_file());
    PathBuf::from(penetrated)
}

/// Locate a Windows executable (`.exe` > `.cmd` > `.bat`) inside `paths`.
///
/// Intentionally skips extensionless POSIX shell scripts (such as Git Bash wrappers in
/// VS Code / npm bin directories) so `CreateProcess` never fails with `ERROR_BAD_EXE_FORMAT`.
pub fn find_windows_executable_in_paths(name: &str, paths: &[PathBuf]) -> Option<PathBuf> {
    let lower = name.to_ascii_lowercase();
    let has_win_ext = lower.ends_with(".exe")
        || lower.ends_with(".cmd")
        || lower.ends_with(".bat")
        || lower.ends_with(".com");

    for dir in paths {
        if has_win_ext {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
            continue;
        }
        for ext in ["exe", "cmd", "bat"] {
            let candidate = dir.join(format!("{name}.{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Extract `$PATH` from a Unix login shell using strict start/end delimiters and a hard timeout.
///
/// Kills the child process if `timeout` elapses so a hanging `.zshrc` / `.bashrc` can never
/// stall application startup.
#[cfg(unix)]
pub fn probe_login_shell_path(shell: &Path, timeout: Duration) -> Option<String> {
    use std::process::Command;

    let probe_cmd = format!(
        "printf '{}%s{}' \"$PATH\"",
        BrandConfig::PATH_PROBE_BEGIN,
        BrandConfig::PATH_PROBE_END
    );

    let mut child = Command::new(shell)
        .args(["-lic", &probe_cmd])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let mut stdout_pipe = child.stdout.take()?;
    let reader_handle = thread::spawn(move || {
        let mut buf = Vec::with_capacity(4096);
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    let exited = loop {
        match child.try_wait() {
            Ok(Some(_status)) => break true,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };

    if !exited {
        return None;
    }

    let raw_bytes = reader_handle.join().ok()?;
    let stdout_str = String::from_utf8_lossy(&raw_bytes);
    extract_delimited_path(&stdout_str)
}

/// Extract the substring enclosed by [`BrandConfig::PATH_PROBE_BEGIN`] and
/// [`BrandConfig::PATH_PROBE_END`], ignoring any surrounding shell startup noise.
pub fn extract_delimited_path(output: &str) -> Option<String> {
    let start_idx = output.find(BrandConfig::PATH_PROBE_BEGIN)?;
    let after_begin = &output[start_idx + BrandConfig::PATH_PROBE_BEGIN.len()..];
    let end_idx = after_begin.find(BrandConfig::PATH_PROBE_END)?;
    let extracted = after_begin[..end_idx].trim();
    if extracted.is_empty() {
        None
    } else {
        Some(extracted.to_string())
    }
}

/// Locate an executable binary named `name` inside the ordered `paths` list.
pub fn find_executable_in_paths(name: &str, paths: &[PathBuf]) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        find_windows_executable_in_paths(name, paths)
    }
    #[cfg(not(windows))]
    {
        for dir in paths {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
        None
    }
}

#[cfg(not(windows))]
fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Run `<binary> --version` with a hard timeout and return the first non-empty line.
pub fn probe_binary_version(binary: &Path, timeout: Duration) -> Option<String> {
    let mut cmd = crate::command_for_program(binary);
    let mut child = cmd
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let mut stdout_pipe = child.stdout.take()?;
    let reader_handle = thread::spawn(move || {
        let mut buf = Vec::with_capacity(256);
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }

    let raw = reader_handle.join().ok()?;
    let text = String::from_utf8_lossy(&raw);
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_delimited_path_strips_shell_plugin_noise() {
        let noisy = format!(
            "oh-my-zsh: welcome!\n{}/opt/homebrew/bin:/usr/bin{}\nbye\n",
            BrandConfig::PATH_PROBE_BEGIN,
            BrandConfig::PATH_PROBE_END
        );
        assert_eq!(
            extract_delimited_path(&noisy).as_deref(),
            Some("/opt/homebrew/bin:/usr/bin")
        );
    }

    #[test]
    fn extract_delimited_path_returns_none_when_missing() {
        assert_eq!(extract_delimited_path("plain noise without markers"), None);
    }

    #[test]
    fn windows_git_shim_penetration_handles_git_cmd_and_scoop_shims() {
        // 1. Standard Git for Windows: Git\cmd\git.exe -> Git\mingw64\bin\git.exe
        let cmd_shim = r"C:\Program Files\Git\cmd\git.exe";
        let real_mingw64 = r"C:\Program Files\Git\mingw64\bin\git.exe";
        assert_eq!(
            penetrate_windows_git_shim_str(cmd_shim, |p| p.eq_ignore_ascii_case(real_mingw64)),
            real_mingw64
        );

        // 2. Per-user LocalAppData Git install: %LOCALAPPDATA%\Programs\Git\cmd\git.exe -> mingw64\bin\git.exe
        let local_shim = r"C:\Users\dev\AppData\Local\Programs\Git\cmd\git.exe";
        let local_real = r"C:\Users\dev\AppData\Local\Programs\Git\mingw64\bin\git.exe";
        assert_eq!(
            penetrate_windows_git_shim_str(local_shim, |p| p.eq_ignore_ascii_case(local_real)),
            local_real
        );

        // 3. Scoop shim: scoop\shims\git.exe -> scoop\apps\git\current\mingw64\bin\git.exe
        let scoop_shim = r"C:\Users\dev\scoop\shims\git.exe";
        let scoop_real = r"C:\Users\dev\scoop\apps\git\current\mingw64\bin\git.exe";
        assert_eq!(
            penetrate_windows_git_shim_str(scoop_shim, |p| p.eq_ignore_ascii_case(scoop_real)),
            scoop_real
        );

        // 4. Already real mingw64\bin\git.exe stays unchanged
        assert_eq!(
            penetrate_windows_git_shim_str(real_mingw64, |_| true),
            real_mingw64
        );

        // 5. Missing mingw64 target falls back cleanly to original candidate
        assert_eq!(
            penetrate_windows_git_shim_str(cmd_shim, |_| false),
            cmd_shim
        );
    }

    #[test]
    fn windows_git_shim_penetration_works_on_real_filesystem_tree_and_scoop_shim_file() {
        let dir = tempfile::tempdir().expect("tempdir");

        // Case A: Git/cmd/git.exe -> Git/mingw64/bin/git.exe
        let git_cmd = dir.path().join("Git").join("cmd").join("git.exe");
        let git_real = dir
            .path()
            .join("Git")
            .join("mingw64")
            .join("bin")
            .join("git.exe");
        std::fs::create_dir_all(git_cmd.parent().unwrap()).unwrap();
        std::fs::create_dir_all(git_real.parent().unwrap()).unwrap();
        std::fs::write(&git_cmd, b"shim").unwrap();
        std::fs::write(&git_real, b"real").unwrap();
        assert_eq!(penetrate_windows_git_shim(&git_cmd), git_real);

        // Case B: scoop/shims/git.exe + git.shim pointing to current/cmd/git.exe -> penetrates to mingw64/bin/git.exe
        let scoop_shim = dir.path().join("scoop").join("shims").join("git.exe");
        let scoop_shim_meta = dir.path().join("scoop").join("shims").join("git.shim");
        let scoop_cmd = dir
            .path()
            .join("scoop")
            .join("apps")
            .join("git")
            .join("current")
            .join("cmd")
            .join("git.exe");
        let scoop_real = dir
            .path()
            .join("scoop")
            .join("apps")
            .join("git")
            .join("current")
            .join("mingw64")
            .join("bin")
            .join("git.exe");
        std::fs::create_dir_all(scoop_shim.parent().unwrap()).unwrap();
        std::fs::create_dir_all(scoop_cmd.parent().unwrap()).unwrap();
        std::fs::create_dir_all(scoop_real.parent().unwrap()).unwrap();
        std::fs::write(&scoop_shim, b"shim").unwrap();
        std::fs::write(&scoop_cmd, b"cmd-shim").unwrap();
        std::fs::write(&scoop_real, b"real").unwrap();
        std::fs::write(
            &scoop_shim_meta,
            format!("path = \"{}\"\n", scoop_cmd.to_string_lossy()),
        )
        .unwrap();
        assert_eq!(penetrate_windows_git_shim(&scoop_shim), scoop_real);

        // Case C: scoop/shims/git.exe without .shim file still penetrates structurally
        std::fs::remove_file(&scoop_shim_meta).unwrap();
        assert_eq!(penetrate_windows_git_shim(&scoop_shim), scoop_real);
    }

    #[test]
    fn windows_executable_lookup_prefers_exe_over_cmd_and_ignores_posix_scripts() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();

        // Extensionless POSIX script (like VS Code's Git Bash wrapper) must be skipped on Windows lookup
        std::fs::write(bin.join("code"), "#!/bin/sh\n").unwrap();
        assert_eq!(
            find_windows_executable_in_paths("code", std::slice::from_ref(&bin)),
            None
        );

        // .bat found when only .bat exists
        let bat = bin.join("code.bat");
        std::fs::write(&bat, "@echo off\n").unwrap();
        assert_eq!(
            find_windows_executable_in_paths("code", std::slice::from_ref(&bin)),
            Some(bat)
        );

        // .cmd preferred over .bat
        let cmd = bin.join("code.cmd");
        std::fs::write(&cmd, "@echo off\n").unwrap();
        assert_eq!(
            find_windows_executable_in_paths("code", std::slice::from_ref(&bin)),
            Some(cmd)
        );

        // .exe preferred over .cmd
        let exe = bin.join("code.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        assert_eq!(
            find_windows_executable_in_paths("code", std::slice::from_ref(&bin)),
            Some(exe)
        );
    }

    #[test]
    fn windows_static_fallback_paths_include_expected_tool_dirs() {
        let home = Path::new("/fake/home");
        let appdata = Path::new("/fake/roaming");
        let local = Path::new("/fake/local");
        let pf = Path::new("/fake/pf");
        let pf86 = Path::new("/fake/pf86");

        let paths = windows_static_fallback_paths(
            Some(home),
            Some(appdata),
            Some(local),
            Some(pf),
            Some(pf86),
        );

        assert!(paths.contains(&home.join(".local").join("bin")));
        assert!(paths.contains(&home.join(".opencode").join("bin")));
        assert!(paths.contains(&home.join(".cargo").join("bin")));
        assert!(paths.contains(&appdata.join("npm")));
        assert!(paths.contains(&local.join("Programs").join("Microsoft VS Code").join("bin")));
        assert!(paths.contains(
            &local
                .join("Programs")
                .join("cursor")
                .join("resources")
                .join("app")
                .join("bin")
        ));
        assert!(paths.contains(&local.join("Programs").join("Antigravity").join("bin")));
        assert!(paths.contains(&pf.join("Git").join("mingw64").join("bin")));
        assert!(paths.contains(&pf86.join("Git").join("mingw64").join("bin")));
        assert!(paths.contains(
            &local
                .join("Programs")
                .join("Git")
                .join("mingw64")
                .join("bin")
        ));
    }

    #[cfg(unix)]
    #[test]
    fn hanging_shell_times_out_and_falls_back_to_static_paths() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let fake_shell = dir.path().join("hang-shell.sh");
        std::fs::write(&fake_shell, "#!/bin/sh\nsleep 10\n").expect("write script");
        let mut perms = std::fs::metadata(&fake_shell).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_shell, perms).expect("chmod");

        let resolver = MacOsEnvResolver::with_overrides(
            Some(fake_shell),
            Some(dir.path().to_path_buf()),
            Some(Duration::from_millis(200)),
        );

        let start = Instant::now();
        let paths = resolver.resolve_shell_path(Duration::from_millis(200));
        let elapsed = start.elapsed();

        assert!(
            elapsed < Duration::from_secs(2),
            "expected fast timeout kill, took {elapsed:?}"
        );
        assert!(paths.contains(&PathBuf::from("/opt/homebrew/bin")));
        assert!(paths.contains(&PathBuf::from("/usr/local/bin")));
        assert!(paths.contains(&dir.path().join(".local").join("bin")));
        assert!(paths.contains(&dir.path().join(".cargo").join("bin")));
    }

    #[test]
    fn self_check_detects_git_on_host() {
        let resolver = PlatformEnvResolver::new();
        let report = resolver.self_check();
        assert!(report.resolved_git_path.is_some());
        assert!(!report.shell_path_entries.is_empty());
    }
}
