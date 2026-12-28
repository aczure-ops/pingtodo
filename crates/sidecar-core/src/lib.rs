//! Core pure-Rust engine for PingTodo.
//!
//! Architectural constraints enforced here:
//! 1. Single-point branding via [`BrandConfig`] (zero scattered hardcoded names/paths).
//! 2. Unified [`SidecarError`] with stable error codes and CLI exit codes.
//! 3. Cross-platform OS abstraction traits (`EnvResolver`, `ProcessSpawner`,
//!    `LocalIpcTransport`, `OsFileLock`, `PlatformPaths`, `SecretStore`, `ExternalLauncher`)
//!    so v1.0 ships macOS cleanly while v1.1 plugs in Windows without touching business logic.

use std::path::{Path, PathBuf};
use std::time::Duration;

use thiserror::Error;

pub mod agent_connector;
pub mod auto_todo;
pub mod bridge_init;
pub mod carryover;
pub mod demo_sandbox;
pub mod env_resolver;
pub mod git_probe;
pub mod ipc_protocol;
pub mod markdown_patch;
pub mod models;
pub mod ops_reader;
pub mod review_queue;
pub mod scanner;
pub mod session_matcher;
pub mod ship_log;
pub mod snapshot_webhook;
pub mod watcher;

pub use models::*;

/// Single source of truth for all brand-facing names, paths, sockets, and protocol markers.
///
/// Any future rebrand only modifies constants in this struct; no other module may hardcode
/// `PingTodo`, `pingtodo`, `.pingtodo`, `pingtodo.sock`, `\\.\pipe\pingtodo-ipc`, or `pingtodo://`.
pub struct BrandConfig;

impl BrandConfig {
    /// Desktop application display name.
    pub const APP_DISPLAY_NAME: &'static str = "PingTodo";
    /// Bundle / application identifier.
    pub const APP_IDENTIFIER: &'static str = "cc.ping4u.pingtodo";
    /// Embedded single-binary CLI command name.
    pub const CLI_BIN_NAME: &'static str = "pingtodo";
    /// Local user config directory under `$HOME`.
    pub const CONFIG_DIR_NAME: &'static str = ".pingtodo";
    /// Local JSON config file name inside [`Self::CONFIG_DIR_NAME`].
    pub const CONFIG_FILE_NAME: &'static str = "config.json";
    /// Default notes folder name under `~/Documents` when no Obsidian vault is selected.
    pub const DEFAULT_NOTES_DIR_NAME: &'static str = "PingTodoNotes";
    /// macOS / Unix Domain Socket filename inside [`Self::CONFIG_DIR_NAME`].
    pub const UNIX_SOCKET_NAME: &'static str = "pingtodo.sock";
    /// Isolated Unix Domain Socket filename used by `--demo` sandbox mode.
    pub const DEMO_UNIX_SOCKET_NAME: &'static str = "pingtodo-demo.sock";
    /// Windows loopback IPC endpoint descriptor filename inside [`Self::CONFIG_DIR_NAME`].
    pub const WINDOWS_IPC_ENDPOINT_NAME: &'static str = "ipc-endpoint.json";
    /// Reserved Windows Named Pipe endpoint for v1.1.
    pub const WINDOWS_PIPE_NAME: &'static str = r"\\.\pipe\pingtodo-ipc";
    /// Cross-process sentinel lock file placed alongside `todo-YYYY-MM-DD.md`.
    pub const WRITE_LOCK_FILE_NAME: &'static str = ".pingtodo.write.lock";
    /// Backup suffix created before modifying existing agent hook configs.
    pub const BACKUP_SUFFIX: &'static str = ".pingtodo.bak";
    /// Prefix for all Tauri real-time frontend events.
    pub const EVENT_PREFIX: &'static str = "pingtodo://";
    /// Managed block opening marker inside `AGENTS.md`.
    pub const AGENTS_BLOCK_START: &'static str = "<!-- pingtodo:cli:start v1 -->";
    /// Managed block closing marker inside `AGENTS.md`.
    pub const AGENTS_BLOCK_END: &'static str = "<!-- pingtodo:cli:end -->";
    /// Delimiter start used when probing macOS Login Shell `$PATH`.
    pub const PATH_PROBE_BEGIN: &'static str = "__PINGTODO_PATH_BEGIN__";
    /// Delimiter end used when probing macOS Login Shell `$PATH`.
    pub const PATH_PROBE_END: &'static str = "__PINGTODO_PATH_END__";
    /// Prefix for local E2EE master keys (256-bit Base64URL).
    pub const E2EE_KEY_PREFIX: &'static str = "sc_ek1_";
    /// HKDF-SHA256 info string for deriving the AES-256-GCM DEK.
    pub const E2EE_HKDF_INFO: &'static [u8] = b"pingtodo-e2ee-aes256gcm-v1";
    /// Outbound Webhook schema version HTTP header.
    pub const WEBHOOK_SCHEMA_HEADER: &'static str = "X-PingTodo-Schema-Version";
    /// Outbound Webhook idempotency HTTP header.
    pub const WEBHOOK_IDEMPOTENCY_HEADER: &'static str = "X-PingTodo-Idempotency-Key";
    /// Keychain / Credential Manager service name.
    pub const SECRET_SERVICE_NAME: &'static str = "cc.ping4u.pingtodo";

    /// Build a full event name with [`Self::EVENT_PREFIX`], e.g. `pingtodo://worktree-diff`.
    pub fn event_name(suffix: &str) -> String {
        format!("{}{}", Self::EVENT_PREFIX, suffix)
    }

    /// Resolve `~/.pingtodo` given a user home directory.
    pub fn config_dir(home_dir: &Path) -> PathBuf {
        home_dir.join(Self::CONFIG_DIR_NAME)
    }

    /// Resolve `~/.pingtodo/config.json` given a user home directory.
    pub fn config_path(home_dir: &Path) -> PathBuf {
        Self::config_dir(home_dir).join(Self::CONFIG_FILE_NAME)
    }

    /// Resolve `~/.pingtodo/pingtodo.sock` given a user home directory.
    pub fn unix_socket_path(home_dir: &Path) -> PathBuf {
        Self::config_dir(home_dir).join(Self::UNIX_SOCKET_NAME)
    }

    /// Resolve `~/.pingtodo/ipc-endpoint.json` given a user home directory (Windows loopback IPC).
    pub fn windows_ipc_endpoint_path(home_dir: &Path) -> PathBuf {
        Self::config_dir(home_dir).join(Self::WINDOWS_IPC_ENDPOINT_NAME)
    }

    /// Resolve the demo sandbox Unix socket path inside a sandbox root directory.
    pub fn demo_unix_socket_path(sandbox_root: &Path) -> PathBuf {
        sandbox_root.join(Self::DEMO_UNIX_SOCKET_NAME)
    }

    /// Resolve `<notes_dir>/.pingtodo.write.lock`.
    pub fn write_lock_path(notes_dir: &Path) -> PathBuf {
        notes_dir.join(Self::WRITE_LOCK_FILE_NAME)
    }

    /// Resolve `~/Documents/PingTodoNotes` given a user home directory.
    pub fn default_notes_dir(home_dir: &Path) -> PathBuf {
        home_dir
            .join("Documents")
            .join(Self::DEFAULT_NOTES_DIR_NAME)
    }
}

/// Unified error type across `sidecar-core`, `tb-cli`, and `src-tauri`.
#[derive(Debug, Error)]
pub enum SidecarError {
    #[error("I/O or write failure: {0}")]
    Io(#[from] std::io::Error),

    #[error("Write or lock acquisition failed: {0}")]
    IoWriteFailed(String),

    #[error("Invalid arguments: {0}")]
    InvalidArgs(String),

    #[error("Task not found or ambiguous: {0}")]
    TaskNotFound(String),

    #[error("Concurrent modification detected: {0}")]
    ConcurrentModification(String),

    #[error("PingTodo configuration not initialized: {0}")]
    NotInitialized(String),

    #[error("Git context unavailable or invalid: {0}")]
    GitContext(String),

    #[error("Git probe timed out after {timeout_ms}ms: {path}")]
    GitProbeTimeout { path: String, timeout_ms: u64 },

    #[error("Desktop daemon is required for this command: {0}")]
    DaemonRequired(String),

    #[error("IPC transport error: {0}")]
    Ipc(String),

    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("Insecure webhook URL (HTTPS required except localhost): {0}")]
    InsecureWebhookUrl(String),

    #[error("Cryptographic authentication or decryption failed: {0}")]
    CryptoAuthFailed(String),

    #[error("Webhook delivery failed: {0}")]
    WebhookDelivery(String),

    #[error("Internal error: {0}")]
    Internal(String),
}

impl SidecarError {
    /// Stable machine-readable error code matching PRD 3.2.3 & F5.
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::Io(_) | Self::IoWriteFailed(_) => "ERR_IO_WRITE_FAILED",
            Self::InvalidArgs(_) => "ERR_INVALID_ARGS",
            Self::TaskNotFound(_) => "ERR_TASK_NOT_FOUND",
            Self::ConcurrentModification(_) => "ERR_CONCURRENT_MODIFICATION",
            Self::NotInitialized(_) => "ERR_NOT_INITIALIZED",
            Self::GitContext(_) => "ERR_GIT_CONTEXT",
            Self::GitProbeTimeout { .. } => "GIT_PROBE_TIMEOUT_3S",
            Self::DaemonRequired(_) => "ERR_DAEMON_REQUIRED",
            Self::Ipc(_) => "ERR_IPC_UNAVAILABLE",
            Self::Serialization(_) => "ERR_SERIALIZATION",
            Self::InsecureWebhookUrl(_) => "ERR_INSECURE_WEBHOOK_URL",
            Self::CryptoAuthFailed(_) => "ERR_CRYPTO_AUTH_FAILED",
            Self::WebhookDelivery(_) => "ERR_WEBHOOK_DELIVERY",
            Self::Internal(_) => "ERR_INTERNAL",
        }
    }

    /// Standard CLI exit code contract per PRD 3.2.3 (1..=7).
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Io(_) | Self::IoWriteFailed(_) => 1,
            Self::InvalidArgs(_) | Self::InsecureWebhookUrl(_) => 2,
            Self::TaskNotFound(_) => 3,
            Self::ConcurrentModification(_) => 4,
            Self::NotInitialized(_) => 5,
            Self::GitContext(_) | Self::GitProbeTimeout { .. } => 6,
            Self::DaemonRequired(_) => 7,
            Self::Ipc(_)
            | Self::Serialization(_)
            | Self::CryptoAuthFailed(_)
            | Self::WebhookDelivery(_)
            | Self::Internal(_) => 1,
        }
    }
}

pub type Result<T> = std::result::Result<T, SidecarError>;

// ---------------------------------------------------------------------------
// Cross-platform OS abstraction traits (PRD 3.5.3)
// ---------------------------------------------------------------------------

/// Output of an isolated, timeout-bounded read-only child process invocation.
#[derive(Debug, Clone)]
pub struct ProcessOutput {
    pub status_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Resolves real user `$PATH`, `git` binary, and installed coding agent CLIs.
///
/// - v1.0 macOS: Login Shell `$SHELL -lic` delimiter extraction with 2s timeout + static fallback.
/// - v1.1 Windows: Shim penetration (`scoop\shims\git.exe` / `Git\cmd\git.exe` -> `mingw64\bin\git.exe`).
pub trait EnvResolver: Send + Sync {
    /// Resolve the effective `PATH` entries for GUI-launched processes.
    fn resolve_shell_path(&self, timeout: Duration) -> Vec<PathBuf>;

    /// Locate the real executable path for `git`.
    fn resolve_git_binary(&self) -> Option<PathBuf>;

    /// Detect installed local agent CLIs (e.g. `claude`, `codex`, `cursor`, `code`).
    fn detect_agent_clis(&self) -> Vec<DetectedTool>;

    /// Run a full environment self-check report (`--self-check-env`).
    fn self_check(&self) -> EnvSelfCheckReport;
}

/// Spawns read-only external commands without shell interpolation, enforcing timeout & hard kill.
///
/// - v1.0 macOS: `tokio::process::Command` + `SIGKILL` on timeout.
/// - v1.1 Windows: `CREATE_NO_WINDOW (0x08000000)` + Job Object `KILL_ON_JOB_CLOSE`.
pub trait ProcessSpawner: Send + Sync {
    /// Execute `program` with exact `args` in `cwd`, killing it if `timeout` elapses.
    fn run_readonly_command(
        &self,
        program: &Path,
        args: &[&str],
        cwd: &Path,
        env_overrides: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<ProcessOutput>;
}

/// Local IPC transport between `tb` CLI and the desktop daemon.
///
/// - v1.0 macOS: Unix Domain Socket (`~/.sidecar/sidecar.sock`, mode `0600`).
/// - v1.1 Windows: Named Pipe (`\\.\pipe\sidecar-ipc`) bound to current user SID.
pub trait LocalIpcTransport: Send + Sync {
    /// Send a single JSON-Line request with a fast connect/read timeout (default 150ms).
    fn send_request(&self, request: &IpcRequest, timeout: Duration) -> Result<IpcResponse>;

    /// Quick probe indicating whether the desktop daemon IPC endpoint is reachable.
    fn is_daemon_reachable(&self, timeout: Duration) -> bool;

    /// Human-readable endpoint path for diagnostics.
    fn endpoint_display(&self) -> String;
}

/// RAII guard representing a held OS-level exclusive file lock.
pub trait OsLockGuard: Send {}

/// Cross-process exclusive file lock on sentinel `.sidecar.write.lock`.
///
/// - v1.0 macOS: POSIX `flock(LOCK_EX)`.
/// - v1.1 Windows: `LockFileEx`.
pub trait OsFileLock: Send + Sync {
    /// Acquire an exclusive lock on `lock_path`, timing out after `timeout`.
    fn acquire_exclusive(
        &self,
        lock_path: &Path,
        timeout: Duration,
    ) -> Result<Box<dyn OsLockGuard>>;
}

/// Resolves platform-specific config directories, notes defaults, and Obsidian vaults.
///
/// - v1.0 macOS: `~/Library/Application Support/obsidian/obsidian.json`, `~/.sidecar`, etc.
/// - v1.1 Windows: `%APPDATA%\Obsidian\obsidian.json`, `%LOCALAPPDATA%\Sidecar`, etc.
pub trait PlatformPaths: Send + Sync {
    fn home_dir(&self) -> Result<PathBuf>;
    fn config_dir(&self) -> Result<PathBuf>;
    fn config_path(&self) -> Result<PathBuf>;
    fn default_notes_dir(&self) -> Result<PathBuf>;
    fn ipc_endpoint(&self, demo_sandbox_root: Option<&Path>) -> Result<PathBuf>;
    fn discover_obsidian_vaults(&self) -> Vec<PathBuf>;
}

/// Platform secure secret store for F5 E2EE master key (`sc_ek1_...`).
///
/// - v1.0 macOS: Keychain.
/// - v1.1 Windows: Credential Manager.
pub trait SecretStore: Send + Sync {
    fn get_secret(&self, account: &str) -> Result<Option<String>>;
    fn set_secret(&self, account: &str, secret: &str) -> Result<()>;
    fn delete_secret(&self, account: &str) -> Result<()>;
}

/// Opens a worktree path in an external IDE, terminal, or file manager (strictly read-only).
pub trait ExternalLauncher: Send + Sync {
    fn open(&self, target: ExternalTarget, path: &Path) -> Result<()>;
}

// ---------------------------------------------------------------------------
// Cross-platform Child Process & Local Tool Helpers (Zero Console Flash on Windows)
// ---------------------------------------------------------------------------

/// Windows `CREATE_NO_WINDOW` process creation flag (`0x08000000`) preventing flashing
/// `cmd.exe` / `conhost.exe` console windows when spawning background child processes.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Platform null device path (`NUL` on Windows, `/dev/null` on Unix) for isolating
/// Git global config and disabling hooks safely across OSes.
pub const NULL_DEVICE_PATH: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

/// Hardened `-c` Git config override disabling hooks on the current OS.
pub const HARDENED_HOOKS_PATH_ARG: &str = if cfg!(windows) {
    "core.hooksPath=NUL"
} else {
    "core.hooksPath=/dev/null"
};

/// Apply `CREATE_NO_WINDOW` on Windows to a `std::process::Command` (no-op on Unix).
pub fn apply_no_window(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Apply `CREATE_NO_WINDOW` on Windows to a `tokio::process::Command` (no-op on Unix).
pub fn apply_no_window_tokio(cmd: &mut tokio::process::Command) -> &mut tokio::process::Command {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Returns `true` if `path` has a Windows batch script extension (`.cmd` or `.bat`, case-insensitive).
pub fn is_windows_batch_script(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

/// Build a `std::process::Command` for `program` with `CREATE_NO_WINDOW` on Windows,
/// automatically routing `.cmd` / `.bat` scripts through `cmd.exe /D /C call` on Windows so
/// paths with spaces and arguments are preserved cleanly.
pub fn command_for_program(program: &Path) -> std::process::Command {
    #[cfg(windows)]
    let mut cmd = if is_windows_batch_script(program) {
        let mut c = std::process::Command::new("cmd.exe");
        c.args(["/D", "/C", "call"]).arg(program);
        c
    } else {
        std::process::Command::new(program)
    };
    #[cfg(not(windows))]
    let mut cmd = std::process::Command::new(program);

    apply_no_window(&mut cmd);
    cmd
}

/// Resolve the platform `sqlite3` CLI executable path/name.
///
/// - macOS: `/usr/bin/sqlite3`
/// - Windows: `sqlite3.exe`
/// - Linux / other Unix: `sqlite3`
pub fn sqlite3_binary_name() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "/usr/bin/sqlite3"
    }
    #[cfg(target_os = "windows")]
    {
        "sqlite3.exe"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        "sqlite3"
    }
}

/// Candidate OpenCode data directories for `home_dir` across Unix (`~/.local/share/opencode`)
/// and Windows (`%LOCALAPPDATA%\opencode` / `<home>\AppData\Local\opencode`).
pub fn opencode_data_dirs(home_dir: &Path) -> Vec<PathBuf> {
    let env_local_appdata = if dirs::home_dir().is_some_and(|real| real == home_dir) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        None
    };
    opencode_data_dirs_with_local_appdata(home_dir, env_local_appdata.as_deref())
}

/// Pure testable helper returning ordered OpenCode data directory candidates.
pub fn opencode_data_dirs_with_local_appdata(
    home_dir: &Path,
    local_appdata: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs = vec![home_dir.join(".local").join("share").join("opencode")];
    if let Some(local) = local_appdata {
        let p = local.join("opencode");
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    let home_local = home_dir.join("AppData").join("Local").join("opencode");
    if !dirs.contains(&home_local) {
        dirs.push(home_local);
    }
    dirs
}

/// Locate an existing `opencode.db` across Unix and Windows OpenCode data directories.
pub fn find_opencode_db_path(home_dir: &Path) -> Option<PathBuf> {
    opencode_data_dirs(home_dir)
        .into_iter()
        .map(|d| d.join("opencode.db"))
        .find(|p| p.is_file())
}

/// Pure testable helper locating `opencode.db` given explicit `home_dir` and optional `LOCALAPPDATA`.
pub fn resolve_opencode_db_path_with_local_appdata(
    home_dir: &Path,
    local_appdata: Option<&Path>,
) -> Option<PathBuf> {
    opencode_data_dirs_with_local_appdata(home_dir, local_appdata)
        .into_iter()
        .map(|d| d.join("opencode.db"))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod process_helper_tests {
    use super::*;

    #[test]
    fn windows_batch_script_detection_is_case_insensitive() {
        assert!(is_windows_batch_script(Path::new("claude.cmd")));
        assert!(is_windows_batch_script(Path::new("CODEX.CMD")));
        assert!(is_windows_batch_script(Path::new("tool.bat")));
        assert!(is_windows_batch_script(Path::new("TOOL.BAT")));
        assert!(!is_windows_batch_script(Path::new("git.exe")));
        assert!(!is_windows_batch_script(Path::new("pingtodo")));
    }

    #[test]
    fn opencode_db_resolver_checks_unix_and_windows_localappdata_locations() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        let local_appdata = tmp.path().join("CustomLocalAppData");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&local_appdata).unwrap();

        assert!(resolve_opencode_db_path_with_local_appdata(&home, Some(&local_appdata)).is_none());

        // Windows %LOCALAPPDATA%\opencode\opencode.db fallback
        let win_db = local_appdata.join("opencode").join("opencode.db");
        std::fs::create_dir_all(win_db.parent().unwrap()).unwrap();
        std::fs::write(&win_db, b"sqlite").unwrap();
        assert_eq!(
            resolve_opencode_db_path_with_local_appdata(&home, Some(&local_appdata)),
            Some(win_db.clone())
        );

        // Unix ~/.local/share/opencode/opencode.db takes precedence when present
        let unix_db = home
            .join(".local")
            .join("share")
            .join("opencode")
            .join("opencode.db");
        std::fs::create_dir_all(unix_db.parent().unwrap()).unwrap();
        std::fs::write(&unix_db, b"sqlite").unwrap();
        assert_eq!(
            resolve_opencode_db_path_with_local_appdata(&home, Some(&local_appdata)),
            Some(unix_db)
        );
    }
}
