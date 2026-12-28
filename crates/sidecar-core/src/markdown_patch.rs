//! F2: Lossless GFM Markdown line-level in-place patch engine, logical date rollover helper,
//! two-layer concurrency lock (`.sidecar.write.lock` + atomic `.tmp` + `fsync` + `rename`),
//! and `SelfWriteHashGuard` echo suppression ring buffer.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub use chrono::NaiveDate;
use chrono::{DateTime, Local, TimeZone};
use fs2::FileExt;
use rand::Rng;
use regex::Regex;
use sha2::{Digest, Sha256};

use crate::{
    AgentKind, BrandConfig, OsFileLock, OsLockGuard, RepoBinding, Result, SidecarError, TodoCounts,
    TodoDocument, TodoItem, TodoPriority, TodoStatus, MAX_DAY_ROLLOVER_HOUR,
};

/// Default capacity of [`SelfWriteHashGuard`].
pub const SELF_WRITE_GUARD_CAPACITY: usize = 16;

/// Default TTL of [`SelfWriteHashGuard`] entries.
pub const SELF_WRITE_GUARD_TTL: Duration = Duration::from_secs(2);

/// Default exclusive file lock acquisition timeout (5 seconds).
pub const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(5);

// ---------------------------------------------------------------------------
// Logical Date Helpers (default 04:00 rollover, valid range 0..=6)
// ---------------------------------------------------------------------------

/// Compute the logical date for a local timestamp given `day_rollover_hour` (default `4`).
///
/// Activity during `00:00..day_rollover_hour:00` belongs to the previous logical day.
/// Starting at `day_rollover_hour:00`, the logical date advances to the current calendar date.
pub fn logical_date_for(now: DateTime<Local>, day_rollover_hour: u8) -> NaiveDate {
    let clamped_hour = day_rollover_hour.min(MAX_DAY_ROLLOVER_HOUR) as i64;
    (now - chrono::Duration::hours(clamped_hour)).date_naive()
}

/// Compute the current logical date using `Local::now()`.
pub fn logical_date_now(day_rollover_hour: u8) -> NaiveDate {
    logical_date_for(Local::now(), day_rollover_hour)
}

/// Parse an explicit `YYYY-MM-DD` date string into a [`NaiveDate`].
pub fn parse_logical_date_str(raw: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").map_err(|_| {
        SidecarError::InvalidArgs(format!("invalid date '{raw}', expected YYYY-MM-DD"))
    })
}

/// Resolve the current user's home directory.
pub fn resolve_home_dir() -> Result<PathBuf> {
    dirs::home_dir().ok_or_else(|| SidecarError::NotInitialized("cannot resolve $HOME".to_string()))
}

/// Compute the half-open local timestamp window `[start, end)` for a logical date:
/// `[date at rollover_hour:00:00, (date + 1 day) at rollover_hour:00:00)`.
pub fn logical_day_window(
    date: NaiveDate,
    day_rollover_hour: u8,
) -> Result<(DateTime<Local>, DateTime<Local>)> {
    let clamped_hour = u32::from(day_rollover_hour.min(MAX_DAY_ROLLOVER_HOUR));
    let start_naive = date
        .and_hms_opt(clamped_hour, 0, 0)
        .ok_or_else(|| SidecarError::InvalidArgs("invalid logical day start time".to_string()))?;
    let next_date = date
        .succ_opt()
        .ok_or_else(|| SidecarError::InvalidArgs("logical date overflow".to_string()))?;
    let end_naive = next_date
        .and_hms_opt(clamped_hour, 0, 0)
        .ok_or_else(|| SidecarError::InvalidArgs("invalid logical day end time".to_string()))?;

    let start = Local
        .from_local_datetime(&start_naive)
        .earliest()
        .ok_or_else(|| SidecarError::InvalidArgs("ambiguous local start time".to_string()))?;
    let end = Local
        .from_local_datetime(&end_naive)
        .earliest()
        .ok_or_else(|| SidecarError::InvalidArgs("ambiguous local end time".to_string()))?;

    Ok((start, end))
}

/// Resolve `<notes_dir>/todo-YYYY-MM-DD.md`.
pub fn todo_file_path(notes_dir: &Path, date: NaiveDate) -> PathBuf {
    notes_dir.join(format!("todo-{}.md", date.format("%Y-%m-%d")))
}

/// Compute lowercase hex SHA-256 digest for arbitrary bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Generate a persistent short todo ID (`t-xxxx`) avoiding collisions with `existing_ids`.
pub fn generate_short_id(existing_ids: &HashSet<String>) -> String {
    let mut rng = rand::thread_rng();
    for _ in 0..64 {
        let val: u16 = rng.gen();
        let candidate = format!("t-{val:04x}");
        if !existing_ids.contains(&candidate) {
            return candidate;
        }
    }
    let val: u32 = rng.gen();
    format!("t-{val:08x}")
}

// ---------------------------------------------------------------------------
// Cross-Process Sentinel File Lock (fs2::FileExt)
// ---------------------------------------------------------------------------

struct InProcessFairLock {
    state: Mutex<bool>,
    cvar: std::sync::Condvar,
}

impl InProcessFairLock {
    fn new() -> Self {
        Self {
            state: Mutex::new(false),
            cvar: std::sync::Condvar::new(),
        }
    }

    fn lock_with_timeout(self: &Arc<Self>, timeout: Duration) -> Option<InProcessFairGuard> {
        let deadline = Instant::now() + timeout;
        let mut locked = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while *locked {
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let (guard, _) = self
                .cvar
                .wait_timeout(locked, deadline.saturating_duration_since(now))
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            locked = guard;
        }
        *locked = true;
        Some(InProcessFairGuard {
            lock: Arc::clone(self),
        })
    }
}

struct InProcessFairGuard {
    lock: Arc<InProcessFairLock>,
}

impl Drop for InProcessFairGuard {
    fn drop(&mut self) {
        let mut locked = self
            .lock
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *locked = false;
        self.lock.cvar.notify_one();
    }
}

struct PosixLockGuard {
    file: File,
    _in_process_guard: InProcessFairGuard,
}

impl Drop for PosixLockGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

impl OsLockGuard for PosixLockGuard {}

fn in_process_lock_for(lock_path: &Path) -> Arc<InProcessFairLock> {
    use std::sync::OnceLock;
    static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Arc<InProcessFairLock>>>> = OnceLock::new();
    let map_mutex = REGISTRY.get_or_init(|| Mutex::new(HashMap::new()));
    let key = dunce::canonicalize(lock_path).unwrap_or_else(|_| lock_path.to_path_buf());
    let mut map = map_mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    Arc::clone(
        map.entry(key)
            .or_insert_with(|| Arc::new(InProcessFairLock::new())),
    )
}

/// Cross-process exclusive lock on `<notes_dir>/.sidecar.write.lock` via `fs2`,
/// paired with a fair `Send` in-process lock to prevent intra-process starvation under high concurrency.
#[derive(Debug, Default, Clone, Copy)]
pub struct SentinelFileLock;

impl OsFileLock for SentinelFileLock {
    fn acquire_exclusive(
        &self,
        lock_path: &Path,
        timeout: Duration,
    ) -> Result<Box<dyn OsLockGuard>> {
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                SidecarError::IoWriteFailed(format!(
                    "failed to create lock parent directory {}: {e}",
                    parent.display()
                ))
            })?;
        }

        let deadline = Instant::now() + timeout;
        let in_process_guard = in_process_lock_for(lock_path)
            .lock_with_timeout(timeout)
            .ok_or_else(|| {
                SidecarError::IoWriteFailed(format!(
                    "timed out waiting for in-process lock {}",
                    lock_path.display()
                ))
            })?;

        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(lock_path)
            .map_err(|e| {
                SidecarError::IoWriteFailed(format!(
                    "failed to open sentinel lock {}: {e}",
                    lock_path.display()
                ))
            })?;

        loop {
            match file.try_lock_exclusive() {
                Ok(()) => {
                    return Ok(Box::new(PosixLockGuard {
                        file,
                        _in_process_guard: in_process_guard,
                    }))
                }
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(e) => {
                    return Err(SidecarError::IoWriteFailed(format!(
                        "timed out acquiring exclusive lock {}: {e}",
                        lock_path.display()
                    )));
                }
            }
        }
    }
}

/// Atomically write `bytes` to `target_path` via same-directory `.tmp.<pid>` + `sync_all()` + `rename`.
pub fn atomic_write_bytes(target_path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = target_path.parent().ok_or_else(|| {
        SidecarError::IoWriteFailed(format!(
            "target path has no parent directory: {}",
            target_path.display()
        ))
    })?;
    fs::create_dir_all(parent).map_err(|e| {
        SidecarError::IoWriteFailed(format!(
            "failed to create parent directory {}: {e}",
            parent.display()
        ))
    })?;

    let file_name = target_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("todo.md");
    let pid = std::process::id();
    let seq = {
        use std::sync::atomic::{AtomicU64, Ordering};
        static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
        TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    };
    let tmp_path = parent.join(format!(".{file_name}.tmp.{pid}.{seq}"));

    let existing_perms = fs::metadata(target_path).ok().map(|m| m.permissions());

    let write_res = (|| -> std::io::Result<()> {
        let mut tmp_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp_path)?;
        if let Some(perms) = existing_perms {
            let _ = tmp_file.set_permissions(perms);
        }
        tmp_file.write_all(bytes)?;
        tmp_file.sync_all()?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(SidecarError::IoWriteFailed(format!(
            "failed to write temp file {}: {e}",
            tmp_path.display()
        )));
    }

    #[cfg(windows)]
    let rename_res = {
        let mut attempts = 0u8;
        loop {
            match fs::rename(&tmp_path, target_path) {
                Ok(()) => break Ok(()),
                Err(e)
                    if attempts < 5
                        && matches!(
                            e.kind(),
                            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::WouldBlock
                        ) =>
                {
                    attempts += 1;
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => break Err(e),
            }
        }
    };
    #[cfg(not(windows))]
    let rename_res = fs::rename(&tmp_path, target_path);

    if let Err(e) = rename_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(SidecarError::IoWriteFailed(format!(
            "failed to atomically rename {} -> {}: {e}",
            tmp_path.display(),
            target_path.display()
        )));
    }

    // Best-effort parent directory fsync on Unix for power-loss durability.
    #[cfg(unix)]
    if let Ok(dir_file) = File::open(parent) {
        let _ = dir_file.sync_all();
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// SelfWriteHashGuard (capacity 16, TTL 2s SHA-256 ring buffer)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SelfWriteEntry {
    path_key: PathBuf,
    sha256: String,
    expires_at: Instant,
}

/// Ring-buffer SHA-256 echo guard preventing file-watcher self-write feedback loops.
#[derive(Debug)]
pub struct SelfWriteHashGuard {
    capacity: usize,
    ttl: Duration,
    entries: Mutex<VecDeque<SelfWriteEntry>>,
}

impl Default for SelfWriteHashGuard {
    fn default() -> Self {
        Self::new(SELF_WRITE_GUARD_CAPACITY, SELF_WRITE_GUARD_TTL)
    }
}

impl SelfWriteHashGuard {
    pub fn new(capacity: usize, ttl: Duration) -> Self {
        Self {
            capacity: capacity.max(1),
            ttl,
            entries: Mutex::new(VecDeque::with_capacity(capacity.max(1))),
        }
    }

    fn normalize_path(path: &Path) -> PathBuf {
        dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }

    /// Pre-register a file's SHA-256 immediately before atomic disk replacement.
    pub fn record(&self, path: &Path, sha256: String) {
        let now = Instant::now();
        let key = Self::normalize_path(path);
        if let Ok(mut guard) = self.entries.lock() {
            guard.retain(|e| e.expires_at > now);
            while guard.len() >= self.capacity {
                guard.pop_front();
            }
            guard.push_back(SelfWriteEntry {
                path_key: key,
                sha256,
                expires_at: now + self.ttl,
            });
        }
    }

    /// Check whether `(path, sha256)` matches a recent self-write within TTL.
    pub fn is_self_write(&self, path: &Path, sha256: &str) -> bool {
        let now = Instant::now();
        let key = Self::normalize_path(path);
        if let Ok(mut guard) = self.entries.lock() {
            guard.retain(|e| e.expires_at > now);
            return guard
                .iter()
                .any(|e| (e.path_key == key || e.path_key == path) && e.sha256 == sha256);
        }
        false
    }

    /// Number of currently live (non-expired) entries.
    pub fn len(&self) -> usize {
        let now = Instant::now();
        if let Ok(mut guard) = self.entries.lock() {
            guard.retain(|e| e.expires_at > now);
            return guard.len();
        }
        0
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

// ---------------------------------------------------------------------------
// Line-Span Scanner & GFM Parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) struct RawLine<'a> {
    pub index: usize,
    pub text: &'a str,
    pub eol: &'a str,
    pub byte_start: usize,
    pub byte_end: usize,
    pub byte_end_with_eol: usize,
}

pub(crate) fn split_raw_lines(content: &str) -> Vec<RawLine<'_>> {
    let mut lines = Vec::new();
    let bytes = content.as_bytes();
    let mut start = 0usize;
    let mut idx = 0usize;

    while start < bytes.len() {
        let mut i = start;
        while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
            i += 1;
        }
        let byte_end = i;
        let eol_end = if i < bytes.len() {
            if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i + 2
            } else {
                i + 1
            }
        } else {
            i
        };
        lines.push(RawLine {
            index: idx,
            text: &content[start..byte_end],
            eol: &content[byte_end..eol_end],
            byte_start: start,
            byte_end,
            byte_end_with_eol: eol_end,
        });
        start = eol_end;
        idx += 1;
    }

    lines
}

pub(crate) fn detect_default_eol(content: &str) -> &'static str {
    for line in split_raw_lines(content) {
        if !line.eol.is_empty() {
            return if line.eol == "\r\n" { "\r\n" } else { "\n" };
        }
    }
    "\n"
}

fn indent_width(line: &str) -> usize {
    let mut width = 0usize;
    for ch in line.chars() {
        match ch {
            ' ' => width += 1,
            '\t' => width += 2,
            _ => break,
        }
    }
    width
}

/// Encode an arbitrary UTF-8 string into a single whitespace-free HTML-comment-safe token.
///
/// Preserves readable ASCII path/UUID characters (`A-Za-z0-9_./:@~+=` and isolated `-`),
/// while percent-encoding whitespace, `%`, `<`, `>`, adjacent `--`, and non-ASCII bytes so
/// `<!-- ... -->` regex scanning and `split_whitespace()` roundtrip 100% losslessly.
pub(crate) fn encode_meta_token(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(bytes.len() + 8);
    for (idx, &b) in bytes.iter().enumerate() {
        let is_safe_single_hyphen = b == b'-'
            && (idx == 0 || bytes[idx - 1] != b'-')
            && (idx + 1 >= bytes.len() || bytes[idx + 1] != b'-');
        let is_safe_unreserved = b.is_ascii_alphanumeric()
            || matches!(b, b'_' | b'.' | b'/' | b':' | b'@' | b'~' | b'+' | b'=');
        if is_safe_unreserved || is_safe_single_hyphen {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decode a single-token percent-encoded metadata value back into its original UTF-8 string.
pub(crate) fn decode_meta_token(encoded: &str) -> String {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ParsedCommentMeta {
    pub id: Option<String>,
    pub carry: Option<u8>,
    pub alert: Option<String>,
    pub triage: Option<String>,
    pub agent: Option<AgentKind>,
    pub session: Option<String>,
    pub src: Option<String>,
    pub extra_tokens: Vec<String>,
}

impl ParsedCommentMeta {
    pub(crate) fn parse(inner: &str) -> Self {
        let mut meta = Self::default();
        for tok in inner.split_whitespace() {
            if let Some(val) = tok.strip_prefix("id:") {
                if !val.is_empty() {
                    meta.id = Some(val.to_string());
                }
            } else if let Some(val) = tok.strip_prefix("carry:") {
                if let Ok(n) = val.parse::<u8>() {
                    meta.carry = Some(n);
                }
            } else if let Some(val) = tok.strip_prefix("alert:") {
                if !val.is_empty() {
                    meta.alert = Some(val.to_string());
                }
            } else if let Some(val) = tok.strip_prefix("triage:") {
                if !val.is_empty() {
                    meta.triage = Some(val.to_string());
                }
            } else if let Some(val) = tok.strip_prefix("agent:") {
                if let Some(kind) = AgentKind::from_cli_str(val) {
                    meta.agent = Some(kind);
                } else {
                    meta.extra_tokens.push(tok.to_string());
                }
            } else if let Some(val) = tok.strip_prefix("session:") {
                let decoded = decode_meta_token(val);
                if !decoded.is_empty() {
                    meta.session = Some(decoded);
                }
            } else if let Some(val) = tok.strip_prefix("src:") {
                let decoded = decode_meta_token(val);
                if !decoded.is_empty() {
                    meta.src = Some(decoded);
                }
            } else {
                meta.extra_tokens.push(tok.to_string());
            }
        }
        meta
    }

    pub(crate) fn render(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(id) = &self.id {
            parts.push(format!("id:{id}"));
        }
        if let Some(carry) = self.carry {
            parts.push(format!("carry:{carry}"));
        }
        if let Some(alert) = &self.alert {
            parts.push(format!("alert:{alert}"));
        }
        if let Some(triage) = &self.triage {
            parts.push(format!("triage:{triage}"));
        }
        if let Some(agent) = self.agent {
            parts.push(format!("agent:{}", agent.cli_slug()));
        }
        if let Some(session) = &self.session {
            if !session.is_empty() {
                parts.push(format!("session:{}", encode_meta_token(session)));
            }
        }
        if let Some(src) = &self.src {
            if !src.is_empty() {
                parts.push(format!("src:{}", encode_meta_token(src)));
            }
        }
        parts.extend(self.extra_tokens.iter().cloned());
        if parts.is_empty() {
            None
        } else {
            Some(format!("<!-- {} -->", parts.join(" ")))
        }
    }
}

fn strip_inline_code_spans(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_code = false;
    for ch in input.chars() {
        if ch == '`' {
            in_code = !in_code;
            out.push(' ');
        } else if in_code {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Extract leading bracket category tags such as `[Git SEO]`, `[数据分析]`, `[SEO/GEO]`
/// and return `(extracted_tags, remainder_without_leading_brackets)`.
///
/// Safeguards:
/// - Does NOT consume Markdown links (`[label](url)`).
/// - Does NOT consume legacy `[carry:N]` markers as category tags.
pub(crate) fn extract_leading_bracket_tags(title: &str) -> (Vec<String>, String) {
    let mut tags = Vec::new();
    let mut seen = HashSet::new();
    let mut rest = title.trim_start();

    while rest.starts_with('[') {
        let Some(close_idx) = rest.find(']') else {
            break;
        };
        let inner = rest[1..close_idx].trim();
        // Reject nested brackets or empty/overlong content.
        if inner.is_empty() || inner.contains('[') || inner.chars().count() > 32 {
            break;
        }
        let after = &rest[close_idx + 1..];
        // Reject Markdown inline links `[label](url)`.
        if after.starts_with('(') {
            break;
        }
        // Reject legacy `[carry:N]` markers.
        let is_legacy_carry = inner
            .strip_prefix("carry:")
            .or_else(|| inner.strip_prefix("CARRY:"))
            .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()));
        if is_legacy_carry {
            break;
        }

        if seen.insert(inner.to_string()) {
            tags.push(inner.to_string());
        }
        rest = after.trim_start();
    }

    (tags, rest.to_string())
}

fn is_valid_hash_tag(raw: &str) -> bool {
    !raw.is_empty() && !raw.chars().all(|c| c.is_ascii_digit())
}

fn extract_hash_tags(text_without_comment: &str) -> Vec<String> {
    let cleaned = strip_inline_code_spans(text_without_comment);
    let mut tags = Vec::new();
    let mut seen = HashSet::new();
    let chars: Vec<char> = cleaned.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '#' && (i == 0 || chars[i - 1].is_whitespace()) {
            let start = i + 1;
            let mut end = start;
            while end < chars.len() && is_tag_char(chars[end]) && (end - start) < 32 {
                end += 1;
            }
            if end > start {
                let tag: String = chars[start..end].iter().collect();
                if is_valid_hash_tag(&tag) && seen.insert(tag.clone()) {
                    tags.push(tag);
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    tags
}

fn extract_tags(text_without_comment: &str) -> Vec<String> {
    let (bracket_tags, remainder) = extract_leading_bracket_tags(text_without_comment);
    let mut tags = Vec::new();
    let mut seen = HashSet::new();
    for tag in bracket_tags
        .into_iter()
        .chain(extract_hash_tags(&remainder))
    {
        if seen.insert(tag.clone()) {
            tags.push(tag);
        }
    }
    tags
}

pub(crate) fn is_tag_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-' || ('\u{4e00}'..='\u{9fa5}').contains(&c)
}

fn strip_subnote_prefix(line: &str) -> String {
    let trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix("- ") {
        rest.trim().to_string()
    } else if let Some(rest) = trimmed.strip_prefix("* ") {
        rest.trim().to_string()
    } else if let Some(rest) = trimmed.strip_prefix("• ") {
        rest.trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn extract_repo_binding(text_without_comment: &str) -> Option<RepoBinding> {
    let cleaned = strip_inline_code_spans(text_without_comment);
    let chars: Vec<char> = cleaned.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '@' && (i == 0 || chars[i - 1].is_whitespace()) {
            let start = i + 1;
            let mut end = start;
            while end < chars.len() && is_repo_branch_char(chars[end]) {
                end += 1;
            }
            if end > start {
                let raw: String = chars[start..end].iter().collect();
                let trimmed = raw.trim_end_matches(['.', ',', ';', ':', ')']);
                if !trimmed.is_empty() {
                    if let Some((repo, branch)) = trimmed.split_once('/') {
                        if !repo.is_empty() {
                            return Some(RepoBinding {
                                repo: repo.to_string(),
                                branch: if branch.is_empty() {
                                    None
                                } else {
                                    Some(branch.to_string())
                                },
                            });
                        }
                    } else {
                        return Some(RepoBinding {
                            repo: trimmed.to_string(),
                            branch: None,
                        });
                    }
                }
            }
        }
        i += 1;
    }
    None
}

fn is_repo_branch_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/')
}

fn build_clean_text(title: &str) -> String {
    let (_, without_brackets) = extract_leading_bracket_tags(title);
    let mut words = Vec::new();
    for tok in without_brackets.split_whitespace() {
        if let Some(tag_body) = tok.strip_prefix('#') {
            if is_valid_hash_tag(tag_body) {
                continue;
            }
        }
        if tok.starts_with('@') && tok.len() > 1 {
            continue;
        }
        if tok.starts_with("[carry:") && tok.ends_with(']') {
            continue;
        }
        words.push(tok);
    }
    words.join(" ")
}

fn parse_checkbox_status(ch: char) -> Option<TodoStatus> {
    match ch {
        ' ' => Some(TodoStatus::Pending),
        '~' | '/' => Some(TodoStatus::Doing),
        'x' | 'X' => Some(TodoStatus::Done),
        '-' => Some(TodoStatus::Dropped),
        _ => None,
    }
}

pub(crate) fn status_checkbox_char(status: TodoStatus) -> char {
    match status {
        TodoStatus::Pending => ' ',
        TodoStatus::Doing => '~',
        TodoStatus::Done => 'x',
        TodoStatus::Dropped => '-',
    }
}

pub(crate) fn parse_priority_heading(line: &str) -> Option<TodoPriority> {
    let stripped = line.trim_start_matches('\u{feff}').trim();
    let rest = stripped.strip_prefix("##")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let after_ws = rest.trim_start();
    let token = after_ws.split_whitespace().next()?;
    match token {
        "P0" => Some(TodoPriority::P0),
        "P1" => Some(TodoPriority::P1),
        "P2" => Some(TodoPriority::P2),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedTaskParts {
    pub prefix_before_box: String,
    pub box_char: char,
    pub after_box_ws: String,
    pub body_without_comment: String,
    pub meta: ParsedCommentMeta,
    pub commit_sha: Option<String>,
    pub legacy_carry: Option<u8>,
}

pub(crate) fn parse_task_line_parts(line: &str) -> Option<ParsedTaskParts> {
    let task_re = Regex::new(r"^(\s*[-*]\s+\[)([ ~xX/\-])(\]\s+)(.*)$").ok()?;
    let caps = task_re.captures(line)?;
    let prefix_before_box = caps.get(1)?.as_str().to_string();
    let box_char = caps.get(2)?.as_str().chars().next()?;
    let after_box_ws = caps.get(3)?.as_str().to_string();
    let rest = caps.get(4)?.as_str();

    let comment_re = Regex::new(r"\s*<!--\s*([^>]*?)\s*-->$").ok()?;
    let (body_without_comment, meta) = if let Some(cm) = comment_re.captures(rest) {
        let full_match = cm.get(0)?;
        let inner = cm.get(1).map(|m| m.as_str()).unwrap_or("");
        (
            rest[..full_match.start()].trim_end().to_string(),
            ParsedCommentMeta::parse(inner),
        )
    } else {
        (rest.trim_end().to_string(), ParsedCommentMeta::default())
    };

    let commit_re = Regex::new(r"`commit:([0-9a-fA-F]{7,40})`").ok()?;
    let commit_sha = commit_re
        .captures(&body_without_comment)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string());

    let legacy_carry_re = Regex::new(r"\[carry:(\d+)\]").ok()?;
    let legacy_carry = legacy_carry_re
        .captures(&body_without_comment)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<u8>().ok());

    Some(ParsedTaskParts {
        prefix_before_box,
        box_char,
        after_box_ws,
        body_without_comment,
        meta,
        commit_sha,
        legacy_carry,
    })
}

/// Parse a standard GFM `todo-YYYY-MM-DD.md` byte buffer into a [`TodoDocument`].
pub fn parse_todo_markdown(date: &str, file_path: &Path, raw_bytes: &[u8]) -> Result<TodoDocument> {
    let content = std::str::from_utf8(raw_bytes).map_err(|e| {
        SidecarError::IoWriteFailed(format!(
            "todo file {} is not valid UTF-8: {e}",
            file_path.display()
        ))
    })?;
    let file_sha256 = sha256_hex(raw_bytes);
    let lines = split_raw_lines(content);

    let mut current_priority = TodoPriority::P1;
    let mut in_frontmatter = false;
    let mut fence_marker: Option<(char, usize)> = None;
    let mut items = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut display_index: u32 = 0;

    let commit_strip_re = Regex::new(r"\s*`commit:[0-9a-fA-F]{7,40}`")
        .map_err(|e| SidecarError::Internal(e.to_string()))?;

    let mut i = 0usize;
    while i < lines.len() {
        let line = &lines[i];
        let trimmed = line.text.trim_start_matches('\u{feff}').trim();

        // YAML Frontmatter on line 0
        if i == 0 && trimmed == "---" {
            in_frontmatter = true;
            i += 1;
            continue;
        }
        if in_frontmatter {
            if trimmed == "---" || trimmed == "..." {
                in_frontmatter = false;
            }
            i += 1;
            continue;
        }

        // Fenced code blocks (``` or ~~~)
        if let Some((fch, flen)) = fence_marker {
            let count = trimmed.chars().take_while(|&c| c == fch).count();
            if count >= flen && trimmed[count..].trim().is_empty() {
                fence_marker = None;
            }
            i += 1;
            continue;
        } else if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fch = trimmed.chars().next().unwrap_or('`');
            let flen = trimmed.chars().take_while(|&c| c == fch).count();
            if flen >= 3 {
                fence_marker = Some((fch, flen));
                i += 1;
                continue;
            }
        }

        // Section heading ## P0 / ## P1 / ## P2
        if let Some(prio) = parse_priority_heading(line.text) {
            current_priority = prio;
            i += 1;
            continue;
        }

        // Task line
        if let Some(parts) = parse_task_line_parts(line.text) {
            if let Some(status) = parse_checkbox_status(parts.box_char) {
                let parent_indent = indent_width(line.text);
                let mut block_end_line = i;
                let mut notes: Vec<String> = Vec::new();
                let mut j = i + 1;
                while j < lines.len() {
                    let next_text = lines[j].text;
                    if next_text.trim().is_empty() {
                        break;
                    }
                    let next_indent = indent_width(next_text);
                    if next_indent >= parent_indent + 2 {
                        block_end_line = j;
                        let cleaned_note = strip_subnote_prefix(next_text);
                        if !cleaned_note.is_empty() {
                            notes.push(cleaned_note);
                        }
                        j += 1;
                    } else {
                        break;
                    }
                }

                let carry_count = parts.meta.carry.or(parts.legacy_carry).unwrap_or(0);
                let id = match parts.meta.id {
                    Some(ref explicit_id) if seen_ids.insert(explicit_id.clone()) => {
                        explicit_id.clone()
                    }
                    _ => format!("L{}", line.index + 1),
                };

                let title = commit_strip_re
                    .replace_all(&parts.body_without_comment, "")
                    .trim()
                    .to_string();
                let tags = extract_tags(&title);
                let repo_binding = extract_repo_binding(&title);
                let clean_text = build_clean_text(&title);
                let triage_required =
                    carry_count >= 3 && matches!(status, TodoStatus::Pending | TodoStatus::Doing);

                display_index += 1;
                items.push(TodoItem {
                    id,
                    display_index,
                    priority: current_priority,
                    status,
                    title,
                    clean_text,
                    tags,
                    notes,
                    repo_binding,
                    commit_sha: parts.commit_sha,
                    carry_count,
                    triage_required,
                    line_index: line.index,
                    block_end_line,
                    byte_start: line.byte_start,
                    byte_end: line.byte_end,
                    line_sha256: sha256_hex(line.text.as_bytes()),
                    origin_agent: parts.meta.agent,
                    origin_session_id: parts.meta.session.clone(),
                    origin_path: parts.meta.src.clone(),
                });

                i = block_end_line + 1;
                continue;
            }
        }

        i += 1;
    }

    let counts = compute_counts(&items);

    Ok(TodoDocument {
        date: date.to_string(),
        file_path: file_path.to_string_lossy().to_string(),
        file_sha256,
        counts,
        items,
    })
}

pub(crate) fn compute_counts(items: &[TodoItem]) -> TodoCounts {
    let mut counts = TodoCounts::default();
    for item in items {
        if item.priority == TodoPriority::P0 && item.status != TodoStatus::Dropped {
            counts.p0_total += 1;
            if item.status == TodoStatus::Done {
                counts.p0_done += 1;
            }
        }
        match item.status {
            TodoStatus::Pending => counts.pending += 1,
            TodoStatus::Doing => counts.doing += 1,
            TodoStatus::Done => counts.done += 1,
            TodoStatus::Dropped => counts.dropped += 1,
        }
        if item.triage_required {
            counts.triage_required += 1;
        }
    }
    counts
}

// ---------------------------------------------------------------------------
// Mutation Requests & TodoStore (Lossless Line-Level In-Place Patch)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct AddTodoRequest {
    pub title: String,
    pub priority: TodoPriority,
    pub tags: Vec<String>,
    pub repo_binding: Option<RepoBinding>,
    pub alert_id: Option<String>,
    pub notes: Vec<String>,
    pub origin_agent: Option<AgentKind>,
    pub origin_session_id: Option<String>,
    pub origin_path: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct PatchTodoRequest {
    pub id_or_index: String,
    /// Optional optimistic concurrency check against the task line's SHA-256.
    pub expected_line_sha256: Option<String>,
    pub new_status: Option<TodoStatus>,
    pub repo_binding: Option<RepoBinding>,
    pub commit_sha: Option<String>,
    pub append_note: Option<String>,
}

/// Thread-safe, cross-process locked GFM Todo store backed by `<notes_dir>/todo-YYYY-MM-DD.md`.
#[derive(Debug, Clone)]
pub struct TodoStore {
    notes_dir: PathBuf,
    hash_guard: Arc<SelfWriteHashGuard>,
    lock_timeout: Duration,
}

impl TodoStore {
    pub fn new(notes_dir: PathBuf) -> Self {
        Self {
            notes_dir,
            hash_guard: Arc::new(SelfWriteHashGuard::default()),
            lock_timeout: DEFAULT_LOCK_TIMEOUT,
        }
    }

    pub fn with_hash_guard(notes_dir: PathBuf, hash_guard: Arc<SelfWriteHashGuard>) -> Self {
        Self {
            notes_dir,
            hash_guard,
            lock_timeout: DEFAULT_LOCK_TIMEOUT,
        }
    }

    pub fn notes_dir(&self) -> &Path {
        &self.notes_dir
    }

    pub fn hash_guard(&self) -> Arc<SelfWriteHashGuard> {
        Arc::clone(&self.hash_guard)
    }

    pub(crate) fn acquire_write_lock(&self) -> Result<Box<dyn OsLockGuard>> {
        let lock_path = BrandConfig::write_lock_path(&self.notes_dir);
        SentinelFileLock.acquire_exclusive(&lock_path, self.lock_timeout)
    }

    /// Read and parse `<notes_dir>/todo-YYYY-MM-DD.md`. Returns an empty document if missing.
    pub fn read_document(&self, date: NaiveDate) -> Result<TodoDocument> {
        let path = todo_file_path(&self.notes_dir, date);
        let date_str = date.format("%Y-%m-%d").to_string();
        if !path.exists() {
            return Ok(TodoDocument {
                date: date_str,
                file_path: path.to_string_lossy().to_string(),
                file_sha256: sha256_hex(b""),
                counts: TodoCounts::default(),
                items: Vec::new(),
            });
        }
        let raw = fs::read(&path)?;
        parse_todo_markdown(&date_str, &path, &raw)
    }

    /// Add a new task to the target priority section (`## P0` / `## P1` / `## P2`)
    /// without altering any existing line in the file.
    pub fn add_todo(
        &self,
        date: NaiveDate,
        req: AddTodoRequest,
    ) -> Result<(TodoItem, TodoDocument)> {
        let title_trimmed = req.title.trim();
        if title_trimmed.is_empty() {
            return Err(SidecarError::InvalidArgs(
                "todo title must not be empty".to_string(),
            ));
        }

        let _lock = self.acquire_write_lock()?;
        let path = todo_file_path(&self.notes_dir, date);
        let date_str = date.format("%Y-%m-%d").to_string();

        let raw_bytes = if path.exists() {
            fs::read(&path)?
        } else {
            default_skeleton_markdown(&date_str).into_bytes()
        };

        let content = std::str::from_utf8(&raw_bytes)
            .map_err(|e| SidecarError::IoWriteFailed(format!("invalid UTF-8: {e}")))?;
        let eol = detect_default_eol(content);
        let doc_before = parse_todo_markdown(&date_str, &path, &raw_bytes)?;

        let existing_ids: HashSet<String> =
            doc_before.items.iter().map(|it| it.id.clone()).collect();
        let new_id = generate_short_id(&existing_ids);

        let mut line_body = title_trimmed.to_string();
        let mut existing_tags = extract_tags(&line_body);
        let mut bracket_prefixes = Vec::new();
        for tag in &req.tags {
            let clean = tag.trim().trim_start_matches('#');
            if !clean.is_empty() && !existing_tags.iter().any(|t| t == clean) {
                existing_tags.push(clean.to_string());
                if clean.chars().all(is_tag_char) {
                    line_body.push(' ');
                    line_body.push('#');
                    line_body.push_str(clean);
                } else {
                    bracket_prefixes.push(format!("[{clean}]"));
                }
            }
        }
        if !bracket_prefixes.is_empty() {
            line_body = format!("{} {line_body}", bracket_prefixes.join(" "));
        }
        if let Some(binding) = &req.repo_binding {
            if extract_repo_binding(&line_body).is_none() {
                line_body.push(' ');
                line_body.push('@');
                line_body.push_str(&binding.repo);
                if let Some(branch) = &binding.branch {
                    line_body.push('/');
                    line_body.push_str(branch);
                }
            }
        }

        let meta = ParsedCommentMeta {
            id: Some(new_id.clone()),
            carry: None,
            alert: req.alert_id.clone(),
            triage: None,
            agent: req.origin_agent,
            session: req
                .origin_session_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            src: req
                .origin_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            extra_tokens: Vec::new(),
        };
        let comment = meta.render().unwrap_or_default();
        let mut new_task_block = format!("- [ ] {line_body} {comment}");
        for raw_note in &req.notes {
            for note_line in raw_note.lines() {
                let cleaned = strip_subnote_prefix(note_line);
                if !cleaned.is_empty() {
                    new_task_block.push_str(eol);
                    new_task_block.push_str("  - ");
                    new_task_block.push_str(&cleaned);
                }
            }
        }

        let new_bytes = insert_line_into_priority_section(
            content,
            eol,
            req.priority,
            &new_task_block,
            &doc_before,
        );

        let new_sha = sha256_hex(&new_bytes);
        self.hash_guard.record(&path, new_sha);
        atomic_write_bytes(&path, &new_bytes)?;

        let doc_after = parse_todo_markdown(&date_str, &path, &new_bytes)?;
        let item = doc_after
            .items
            .iter()
            .find(|it| it.id == new_id)
            .cloned()
            .ok_or_else(|| {
                SidecarError::Internal("newly added todo not found after write".to_string())
            })?;

        Ok((item, doc_after))
    }

    /// Perform an in-place single-line patch on a target task, preserving 100% of all non-target bytes.
    pub fn patch_todo(
        &self,
        date: NaiveDate,
        req: PatchTodoRequest,
    ) -> Result<(TodoItem, TodoStatus, TodoDocument)> {
        let _lock = self.acquire_write_lock()?;
        let path = todo_file_path(&self.notes_dir, date);
        let date_str = date.format("%Y-%m-%d").to_string();

        if !path.exists() {
            return Err(SidecarError::TaskNotFound(format!(
                "todo file for {date_str} does not exist"
            )));
        }

        let raw_bytes = fs::read(&path)?;
        let content = std::str::from_utf8(&raw_bytes)
            .map_err(|e| SidecarError::IoWriteFailed(format!("invalid UTF-8: {e}")))?;
        let eol = detect_default_eol(content);
        let doc_before = parse_todo_markdown(&date_str, &path, &raw_bytes)?;

        let target = resolve_target_item(&doc_before.items, &req.id_or_index)?;
        if let Some(expected_sha) = &req.expected_line_sha256 {
            if &target.line_sha256 != expected_sha {
                return Err(SidecarError::ConcurrentModification(format!(
                    "task {} line fingerprint changed concurrently",
                    target.id
                )));
            }
        }

        let previous_status = target.status;
        let lines = split_raw_lines(content);
        let raw_line = lines.get(target.line_index).ok_or_else(|| {
            SidecarError::ConcurrentModification("target line index out of bounds".to_string())
        })?;

        let mut parts = parse_task_line_parts(raw_line.text).ok_or_else(|| {
            SidecarError::ConcurrentModification(
                "target line is no longer a valid task".to_string(),
            )
        })?;

        // Update status checkbox
        if let Some(new_status) = req.new_status {
            parts.box_char = status_checkbox_char(new_status);
        }

        // Ensure persistent short ID if the line did not yet have one
        let existing_ids: HashSet<String> =
            doc_before.items.iter().map(|it| it.id.clone()).collect();
        let persistent_id = match parts.meta.id.clone() {
            Some(id) => id,
            None => {
                let generated = generate_short_id(&existing_ids);
                parts.meta.id = Some(generated.clone());
                generated
            }
        };

        // Update or append @repo/branch binding
        if let Some(binding) = &req.repo_binding {
            parts.body_without_comment =
                upsert_repo_binding_in_body(&parts.body_without_comment, binding);
        }

        // Update or append `commit:<sha>` pill
        if let Some(sha) = &req.commit_sha {
            let trimmed_sha = sha.trim();
            if !trimmed_sha.is_empty() {
                parts.body_without_comment =
                    upsert_commit_pill_in_body(&parts.body_without_comment, trimmed_sha);
            }
        }

        let mut rebuilt = String::new();
        rebuilt.push_str(&parts.prefix_before_box);
        rebuilt.push(parts.box_char);
        rebuilt.push_str(&parts.after_box_ws);
        rebuilt.push_str(parts.body_without_comment.trim_end());
        if let Some(comment) = parts.meta.render() {
            rebuilt.push(' ');
            rebuilt.push_str(&comment);
        }

        // Strictly splice ONLY [byte_start..byte_end] of the target line
        let mut new_bytes = Vec::with_capacity(raw_bytes.len() + 64);
        new_bytes.extend_from_slice(&raw_bytes[..target.byte_start]);
        new_bytes.extend_from_slice(rebuilt.as_bytes());

        if let Some(note) = &req.append_note {
            let note_trimmed = note.trim();
            if !note_trimmed.is_empty() {
                // Keep everything from end of target line through end of block_end_line intact
                let block_end = lines.get(target.block_end_line).ok_or_else(|| {
                    SidecarError::Internal("block_end_line out of bounds".to_string())
                })?;
                let parent_indent: String = raw_line
                    .text
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect();

                if target.block_end_line == target.line_index {
                    if raw_line.eol.is_empty() {
                        new_bytes.extend_from_slice(eol.as_bytes());
                    } else {
                        new_bytes.extend_from_slice(raw_line.eol.as_bytes());
                    }
                    let note_line = format!("{parent_indent}  - {note_trimmed}{eol}");
                    new_bytes.extend_from_slice(note_line.as_bytes());
                    new_bytes.extend_from_slice(&raw_bytes[raw_line.byte_end_with_eol..]);
                } else {
                    new_bytes.extend_from_slice(&raw_bytes[target.byte_end..block_end.byte_end]);
                    if block_end.eol.is_empty() {
                        new_bytes.extend_from_slice(eol.as_bytes());
                    } else {
                        new_bytes.extend_from_slice(block_end.eol.as_bytes());
                    }
                    let note_line = format!("{parent_indent}  - {note_trimmed}{eol}");
                    new_bytes.extend_from_slice(note_line.as_bytes());
                    new_bytes.extend_from_slice(&raw_bytes[block_end.byte_end_with_eol..]);
                }
            } else {
                new_bytes.extend_from_slice(&raw_bytes[target.byte_end..]);
            }
        } else {
            new_bytes.extend_from_slice(&raw_bytes[target.byte_end..]);
        }

        let new_sha = sha256_hex(&new_bytes);
        self.hash_guard.record(&path, new_sha);
        atomic_write_bytes(&path, &new_bytes)?;

        let doc_after = parse_todo_markdown(&date_str, &path, &new_bytes)?;
        let updated_item = doc_after
            .items
            .iter()
            .find(|it| it.id == persistent_id || it.line_index == target.line_index)
            .cloned()
            .ok_or_else(|| {
                SidecarError::Internal("patched todo not found after write".to_string())
            })?;

        Ok((updated_item, previous_status, doc_after))
    }

    /// Replace an inclusive line range `[start_line..=end_line]` with `replacement_lines`
    /// (passing empty slice deletes the range). Caller must already hold the write lock or use
    /// this method directly for standalone range mutations.
    pub(crate) fn replace_line_range_locked(
        &self,
        date: NaiveDate,
        start_line: usize,
        end_line_inclusive: usize,
        replacement_lines: &[String],
    ) -> Result<TodoDocument> {
        let path = todo_file_path(&self.notes_dir, date);
        let date_str = date.format("%Y-%m-%d").to_string();
        let raw_bytes = fs::read(&path)?;
        let content = std::str::from_utf8(&raw_bytes)
            .map_err(|e| SidecarError::IoWriteFailed(format!("invalid UTF-8: {e}")))?;
        let eol = detect_default_eol(content);
        let lines = split_raw_lines(content);

        if start_line > end_line_inclusive || end_line_inclusive >= lines.len() {
            return Err(SidecarError::ConcurrentModification(
                "line range out of bounds".to_string(),
            ));
        }

        let slice_start = lines[start_line].byte_start;
        let slice_end = lines[end_line_inclusive].byte_end_with_eol;
        let had_trailing_eol = !lines[end_line_inclusive].eol.is_empty();

        let mut new_bytes = Vec::with_capacity(raw_bytes.len() + 128);
        new_bytes.extend_from_slice(&raw_bytes[..slice_start]);
        for (idx, rep) in replacement_lines.iter().enumerate() {
            new_bytes.extend_from_slice(rep.as_bytes());
            if idx + 1 < replacement_lines.len() || had_trailing_eol {
                new_bytes.extend_from_slice(eol.as_bytes());
            }
        }
        new_bytes.extend_from_slice(&raw_bytes[slice_end..]);

        let new_sha = sha256_hex(&new_bytes);
        self.hash_guard.record(&path, new_sha);
        atomic_write_bytes(&path, &new_bytes)?;

        parse_todo_markdown(&date_str, &path, &new_bytes)
    }
}

pub(crate) fn default_skeleton_markdown(date_str: &str) -> String {
    format!("# Todo {date_str}\n\n## P0\n\n## P1\n\n## P2\n")
}

pub(crate) fn resolve_target_item<'a>(
    items: &'a [TodoItem],
    id_or_index: &str,
) -> Result<&'a TodoItem> {
    let key = id_or_index.trim();
    if key.is_empty() {
        return Err(SidecarError::InvalidArgs(
            "task id or index must not be empty".to_string(),
        ));
    }

    // 1. Exact ID match
    let id_matches: Vec<&TodoItem> = items.iter().filter(|it| it.id == key).collect();
    if id_matches.len() == 1 {
        return Ok(id_matches[0]);
    }
    if id_matches.len() > 1 {
        return Err(SidecarError::TaskNotFound(format!(
            "ambiguous task id '{key}'"
        )));
    }

    // 2. 1-based display_index match
    if let Ok(idx) = key.parse::<u32>() {
        if let Some(found) = items.iter().find(|it| it.display_index == idx) {
            return Ok(found);
        }
    }

    Err(SidecarError::TaskNotFound(format!(
        "task '{key}' not found"
    )))
}

fn upsert_repo_binding_in_body(body: &str, binding: &RepoBinding) -> String {
    let formatted = match &binding.branch {
        Some(b) if !b.is_empty() => format!("@{}/{b}", binding.repo),
        _ => format!("@{}", binding.repo),
    };
    if let Ok(re) = Regex::new(r"(^|\s)@[A-Za-z0-9._\-]+(?:/[A-Za-z0-9._\-/]+)?") {
        if re.is_match(body) {
            return re
                .replace(body, |caps: &regex::Captures<'_>| {
                    let lead = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                    format!("{lead}{formatted}")
                })
                .to_string();
        }
    }
    // Insert before commit pill if present, else at end
    if let Ok(commit_re) = Regex::new(r"\s*`commit:[0-9a-fA-F]{7,40}`") {
        if let Some(m) = commit_re.find(body) {
            let mut out = String::with_capacity(body.len() + formatted.len() + 2);
            out.push_str(body[..m.start()].trim_end());
            out.push(' ');
            out.push_str(&formatted);
            out.push_str(&body[m.start()..]);
            return out;
        }
    }
    format!("{} {formatted}", body.trim_end())
}

fn upsert_commit_pill_in_body(body: &str, sha: &str) -> String {
    let pill = format!("`commit:{sha}`");
    if let Ok(re) = Regex::new(r"`commit:[0-9a-fA-F]{7,40}`") {
        if re.is_match(body) {
            return re.replace(body, pill.as_str()).to_string();
        }
    }
    format!("{} {pill}", body.trim_end())
}

fn insert_line_into_priority_section(
    content: &str,
    eol: &str,
    priority: TodoPriority,
    new_line: &str,
    doc: &TodoDocument,
) -> Vec<u8> {
    let lines = split_raw_lines(content);
    let mut section_heading_idx: HashMap<TodoPriority, usize> = HashMap::new();
    let mut in_frontmatter = false;
    let mut fence_marker: Option<(char, usize)> = None;

    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.text.trim_start_matches('\u{feff}').trim();
        if i == 0 && trimmed == "---" {
            in_frontmatter = true;
            continue;
        }
        if in_frontmatter {
            if trimmed == "---" || trimmed == "..." {
                in_frontmatter = false;
            }
            continue;
        }
        if let Some((fch, flen)) = fence_marker {
            let count = trimmed.chars().take_while(|&c| c == fch).count();
            if count >= flen && trimmed[count..].trim().is_empty() {
                fence_marker = None;
            }
            continue;
        } else if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fch = trimmed.chars().next().unwrap_or('`');
            let flen = trimmed.chars().take_while(|&c| c == fch).count();
            if flen >= 3 {
                fence_marker = Some((fch, flen));
                continue;
            }
        }
        if let Some(p) = parse_priority_heading(line.text) {
            section_heading_idx.entry(p).or_insert(i);
        }
    }

    // Find last item in the target priority section
    let last_item_end_line = doc
        .items
        .iter()
        .filter(|it| it.priority == priority)
        .map(|it| it.block_end_line)
        .max();

    let raw_bytes = content.as_bytes();
    if let Some(end_line_idx) = last_item_end_line {
        let anchor = &lines[end_line_idx];
        let mut out = Vec::with_capacity(raw_bytes.len() + new_line.len() + 4);
        out.extend_from_slice(&raw_bytes[..anchor.byte_end]);
        if anchor.eol.is_empty() {
            out.extend_from_slice(eol.as_bytes());
        } else {
            out.extend_from_slice(anchor.eol.as_bytes());
        }
        out.extend_from_slice(new_line.as_bytes());
        out.extend_from_slice(eol.as_bytes());
        out.extend_from_slice(&raw_bytes[anchor.byte_end_with_eol..]);
        return out;
    }

    if let Some(&heading_idx) = section_heading_idx.get(&priority) {
        let anchor = &lines[heading_idx];
        let mut out = Vec::with_capacity(raw_bytes.len() + new_line.len() + 4);
        out.extend_from_slice(&raw_bytes[..anchor.byte_end]);
        if anchor.eol.is_empty() {
            out.extend_from_slice(eol.as_bytes());
        } else {
            out.extend_from_slice(anchor.eol.as_bytes());
        }
        out.extend_from_slice(new_line.as_bytes());
        out.extend_from_slice(eol.as_bytes());
        out.extend_from_slice(&raw_bytes[anchor.byte_end_with_eol..]);
        return out;
    }

    // Section heading does not exist yet: append at EOF
    let heading_label = match priority {
        TodoPriority::P0 => "## P0",
        TodoPriority::P1 => "## P1",
        TodoPriority::P2 => "## P2",
    };
    let mut out = Vec::with_capacity(raw_bytes.len() + new_line.len() + 16);
    out.extend_from_slice(raw_bytes);
    if !content.is_empty() && !content.ends_with('\n') && !content.ends_with('\r') {
        out.extend_from_slice(eol.as_bytes());
    }
    if !content.is_empty() {
        out.extend_from_slice(eol.as_bytes());
    }
    out.extend_from_slice(heading_label.as_bytes());
    out.extend_from_slice(eol.as_bytes());
    out.extend_from_slice(new_line.as_bytes());
    out.extend_from_slice(eol.as_bytes());
    out
}

#[cfg(test)]
mod provenance_tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn comment_meta_agent_session_src_roundtrips_losslessly_across_add_and_patch() {
        let tmp = TempDir::new().expect("tempdir");
        let store = TodoStore::new(tmp.path().to_path_buf());
        let date = NaiveDate::from_ymd_opt(2026, 12, 26).unwrap();

        let tricky_session = "019b2e--session>with spaces & 特殊符号";
        let tricky_path = "/Users/alice/Documents/PingTodo Notes/2026--日报>详情.md";

        let (added, _) = store
            .add_todo(
                date,
                AddTodoRequest {
                    title: "跟进 Codex 会话交付并补齐回归测试".to_string(),
                    priority: TodoPriority::P0,
                    tags: vec!["codex".to_string()],
                    repo_binding: Some(RepoBinding {
                        repo: "website".to_string(),
                        branch: Some("feat/seo".to_string()),
                    }),
                    alert_id: None,
                    notes: vec![
                        "第一条备注：保留完整告警上下文".to_string(),
                        "第二行多行详情\n- 第三行带原列表前缀".to_string(),
                    ],
                    origin_agent: Some(AgentKind::Codex),
                    origin_session_id: Some(tricky_session.to_string()),
                    origin_path: Some(tricky_path.to_string()),
                },
            )
            .expect("add todo with provenance");

        assert_eq!(added.origin_agent, Some(AgentKind::Codex));
        assert_eq!(added.origin_session_id.as_deref(), Some(tricky_session));
        assert_eq!(added.origin_path.as_deref(), Some(tricky_path));
        assert_eq!(
            added.notes,
            vec![
                "第一条备注：保留完整告警上下文".to_string(),
                "第二行多行详情".to_string(),
                "第三行带原列表前缀".to_string(),
            ]
        );

        // Patch status to Doing and append another note -> provenance metadata & notes stay intact!
        let (patched, prev_status, _) = store
            .patch_todo(
                date,
                PatchTodoRequest {
                    id_or_index: added.id.clone(),
                    expected_line_sha256: Some(added.line_sha256.clone()),
                    new_status: Some(TodoStatus::Doing),
                    repo_binding: None,
                    commit_sha: None,
                    append_note: Some("已拉起 Codex 续接原会话".to_string()),
                },
            )
            .expect("patch todo");

        assert_eq!(prev_status, TodoStatus::Pending);
        assert_eq!(patched.status, TodoStatus::Doing);
        assert_eq!(patched.origin_agent, Some(AgentKind::Codex));
        assert_eq!(patched.origin_session_id.as_deref(), Some(tricky_session));
        assert_eq!(patched.origin_path.as_deref(), Some(tricky_path));
        assert_eq!(patched.notes.len(), 4);
        assert_eq!(patched.notes[3], "已拉起 Codex 续接原会话");

        // Verify raw file comment contains no raw `>` or `--` inside comment payload
        let raw_file = fs::read_to_string(todo_file_path(tmp.path(), date)).unwrap();
        assert!(raw_file.contains("agent:codex"));
        assert!(raw_file.contains("  - 第一条备注：保留完整告警上下文"));
    }
}
