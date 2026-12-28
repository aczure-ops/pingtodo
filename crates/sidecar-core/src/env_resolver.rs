//! Environment & binary path resolver implementing [`crate::EnvResolver`].
//!
//! - **v1.0 macOS**: Probes the user's Login Shell (`$SHELL -lic`) with a hard timeout
//!   (default 2000ms) and delimiter markers ([`BrandConfig::PATH_PROBE_BEGIN`] /
//!   [`BrandConfig::PATH_PROBE_END`]) to extract the real interactive `$PATH` even when
//!   launched from Finder / launchd with a minimal PATH. Merges static Homebrew / Cargo /
//!   local bin fallbacks if the shell hangs or omits them.
//! - **v1.1 Windows**: Cross-platform trait boundary is preserved here; Windows shim
//!   penetration plugs into the `#[cfg(target_os = "windows")]` path.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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

/// macOS (and POSIX) implementation of [`EnvResolver`].
#[derive(Debug, Clone, Default)]
pub struct MacOsEnvResolver {
    /// Optional override for `$SHELL` (primarily for deterministic testing).
    pub shell_override: Option<PathBuf>,
    /// Optional override for `$HOME` (primarily for deterministic testing).
    pub home_override: Option<PathBuf>,
    /// Optional override for login shell probe timeout.
    pub probe_timeout: Option<Duration>,
}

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
    }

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

    /// Build static fallback PATH entries for macOS GUI launches.
    pub fn static_fallback_paths(&self) -> Vec<PathBuf> {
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

    /// Detect `git` plus all configured agent/editor CLIs along with version strings.
    pub fn detect_tools_with_versions(&self) -> Vec<ToolVersionInfo> {
        let paths = self.resolve_shell_path(self.effective_timeout());
        let mut results = Vec::new();
        for name in std::iter::once("git").chain(AGENT_CLI_NAMES.iter().copied()) {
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

        // 1. Try login shell extraction with delimiter isolation and hard timeout.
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

        // 3. Merge static macOS fallback paths (Homebrew, /usr/local/bin, ~/.local/bin, ~/.cargo/bin).
        for p in self.static_fallback_paths() {
            if !p.as_os_str().is_empty() && seen.insert(p.clone()) {
                merged.push(p);
            }
        }

        merged
    }

    fn resolve_git_binary(&self) -> Option<PathBuf> {
        let paths = self.resolve_shell_path(self.effective_timeout());
        find_executable_in_paths("git", &paths)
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
        let resolved_git_path =
            find_executable_in_paths("git", &paths).map(|p| p.to_string_lossy().into_owned());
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

/// Extract `$PATH` from a Unix login shell using strict start/end delimiters and a hard timeout.
///
/// Kills the child process if `timeout` elapses so a hanging `.zshrc` / `.bashrc` can never
/// stall application startup.
#[cfg(unix)]
pub fn probe_login_shell_path(shell: &Path, timeout: Duration) -> Option<String> {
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
    for dir in paths {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let candidate_exe = dir.join(format!("{name}.exe"));
            if is_executable_file(&candidate_exe) {
                return Some(candidate_exe);
            }
        }
    }
    None
}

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
    let mut child = Command::new(binary)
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
        let resolver = MacOsEnvResolver::new();
        let report = resolver.self_check();
        assert!(report.resolved_git_path.is_some());
        assert!(!report.shell_path_entries.is_empty());
    }
}
