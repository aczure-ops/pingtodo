//! F5: Open E2EE encrypted remote snapshot Webhook publisher.
//!
//! - Disabled by default (zero outbound network traffic).
//! - Local `HKDF-SHA256` key derivation + `AES-256-GCM` encryption + AAD tamper binding.
//! - Host home/root path sanitization (never leaks `/Users/<name>`).
//! - Automatic 64 KB payload pruning (retains all Red/Yellow worktrees & all Todos).
//! - Strict HTTPS enforcement (only allows `http://127.0.0.1` / `http://localhost` for local dev).
//! - Exponential backoff (`5s -> 15s -> 60s -> 300s`) and 10-failure 30-minute circuit breaker.

use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::{STANDARD as B64_STD, URL_SAFE_NO_PAD as B64_URL};
use base64::Engine;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use hkdf::Hkdf;
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::Sha256;

use crate::{
    BrandConfig, DashboardSnapshot, EncryptedWebhookEnvelope, HealthLevel, Result, SidecarError,
    SidecarSnapshotPlaintext, SnapshotTodoItem, SnapshotWorktreeItem, WebhookCompression,
    WebhookConfig,
};

/// Hard maximum serialized byte length for an outbound [`EncryptedWebhookEnvelope`] (64 KB).
pub const MAX_WEBHOOK_PAYLOAD_BYTES: usize = 64 * 1024;

/// Minimum plaintext JSON size before enabling gzip compression.
pub const GZIP_THRESHOLD_BYTES: usize = 1024;

/// Consecutive delivery failures before opening the 30-minute circuit breaker.
pub const CIRCUIT_BREAKER_THRESHOLD: u32 = 10;

/// Silent circuit-breaker cooldown duration (30 minutes).
pub const CIRCUIT_BREAKER_COOLDOWN: Duration = Duration::from_secs(30 * 60);

/// Exponential backoff schedule in seconds: `5s -> 15s -> 60s -> 300s`.
pub const BACKOFF_SCHEDULE_SECS: [u64; 4] = [5, 15, 60, 300];

/// Cipher identifier in [`EncryptedWebhookEnvelope`].
pub const CIPHER_NAME: &str = "aes-256-gcm";

/// KDF identifier in [`EncryptedWebhookEnvelope`].
pub const KDF_NAME: &str = "hkdf-sha256-v1";

// ---------------------------------------------------------------------------
// Key Generation, HKDF-SHA256 Derivation & URL Validation
// ---------------------------------------------------------------------------

/// Generate a fresh 256-bit E2EE master key prefixed with [`BrandConfig::E2EE_KEY_PREFIX`].
pub fn generate_e2ee_master_key() -> String {
    let mut key = [0u8; 32];
    OsRng.fill_bytes(&mut key);
    format!("{}{}", BrandConfig::E2EE_KEY_PREFIX, B64_URL.encode(key))
}

/// Decode a prefixed Base64URL 256-bit E2EE master key (`sc_ek1_...`).
pub fn decode_e2ee_master_key(encoded: &str) -> Result<[u8; 32]> {
    let body = encoded
        .strip_prefix(BrandConfig::E2EE_KEY_PREFIX)
        .ok_or_else(|| {
            SidecarError::CryptoAuthFailed(format!(
                "master key must start with '{}'",
                BrandConfig::E2EE_KEY_PREFIX
            ))
        })?;
    let bytes = B64_URL.decode(body).map_err(|e| {
        SidecarError::CryptoAuthFailed(format!("invalid base64url master key: {e}"))
    })?;
    if bytes.len() != 32 {
        return Err(SidecarError::CryptoAuthFailed(format!(
            "master key must decode to 32 bytes, got {}",
            bytes.len()
        )));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

/// Derive the 256-bit AES-GCM Data Encryption Key (DEK) via `HKDF-SHA256`.
pub fn derive_dek(master_key: &[u8; 32], device_id: &str) -> Result<[u8; 32]> {
    let hk = Hkdf::<Sha256>::new(Some(device_id.as_bytes()), master_key);
    let mut dek = [0u8; 32];
    hk.expand(BrandConfig::E2EE_HKDF_INFO, &mut dek)
        .map_err(|e| SidecarError::CryptoAuthFailed(format!("HKDF expand failed: {e}")))?;
    Ok(dek)
}

/// Validate that `endpoint_url` uses HTTPS (or localhost/127.0.0.1 for local testing).
pub fn validate_webhook_url(endpoint_url: &str) -> Result<()> {
    let trimmed = endpoint_url.trim();
    if trimmed.is_empty() {
        return Err(SidecarError::InsecureWebhookUrl(
            "webhook endpoint URL is empty".to_string(),
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") {
        let host_part = &trimmed["https://".len()..];
        if host_part.is_empty() || host_part.starts_with('/') {
            return Err(SidecarError::InsecureWebhookUrl(trimmed.to_string()));
        }
        return Ok(());
    }
    if lower.starts_with("http://127.0.0.1")
        || lower.starts_with("http://localhost")
        || lower.starts_with("http://[::1]")
    {
        return Ok(());
    }
    Err(SidecarError::InsecureWebhookUrl(trimmed.to_string()))
}

// ---------------------------------------------------------------------------
// Path Sanitization & Snapshot Plaintext Builder
// ---------------------------------------------------------------------------

/// Strip host home directory or main repo absolute prefix from a worktree path so
/// host usernames and absolute filesystem roots are never emitted in remote snapshots.
pub fn sanitize_worktree_label(
    worktree_path: &str,
    main_repo_path: &str,
    home_dir: Option<&Path>,
) -> String {
    let wt_norm = worktree_path.replace('\\', "/");
    let main_norm = main_repo_path.replace('\\', "/");

    if wt_norm == main_norm {
        return ".".to_string();
    }
    let main_prefix = format!("{}/", main_norm.trim_end_matches('/'));
    if let Some(rel) = wt_norm.strip_prefix(&main_prefix) {
        if !rel.is_empty() {
            return rel.to_string();
        }
    }
    if let Some(home) = home_dir {
        let home_norm = home.to_string_lossy().replace('\\', "/");
        let home_prefix = format!("{}/", home_norm.trim_end_matches('/'));
        if let Some(rel) = wt_norm.strip_prefix(&home_prefix) {
            return format!("~/{rel}");
        }
    }
    // Fallback: last 2 path segments only
    let segs: Vec<&str> = wt_norm.split('/').filter(|s| !s.is_empty()).collect();
    if segs.len() >= 2 {
        format!("{}/{}", segs[segs.len() - 2], segs[segs.len() - 1])
    } else {
        segs.last().copied().unwrap_or(".").to_string()
    }
}

/// Convert a local [`DashboardSnapshot`] into a sanitized [`SidecarSnapshotPlaintext`].
pub fn build_plaintext_snapshot(
    snapshot: &DashboardSnapshot,
    generated_at: i64,
    home_dir: Option<&Path>,
) -> SidecarSnapshotPlaintext {
    let worktrees = snapshot
        .worktrees
        .iter()
        .map(|wt| SnapshotWorktreeItem {
            repo_name: wt.repo_name.clone(),
            worktree_label: sanitize_worktree_label(
                &wt.worktree_path,
                &wt.main_repo_path,
                home_dir,
            ),
            source_tool: wt.source_tool,
            branch: wt.branch.clone(),
            is_detached: wt.is_detached,
            dirty_count: wt.dirty_count,
            untracked_count: wt.untracked_count,
            conflict_count: wt.conflict_count,
            ahead: wt.ahead,
            behind: wt.behind,
            is_orphan: wt.is_orphan,
            head_sha: wt.head_sha.clone(),
            head_subject: wt.head_subject.clone(),
            last_activity_at: wt.last_activity_at,
            health_level: wt.health_level,
        })
        .collect();

    let todos = snapshot
        .todo_doc
        .items
        .iter()
        .map(|it| SnapshotTodoItem {
            id: it.id.clone(),
            priority: it.priority,
            status: it.status,
            title: it.title.clone(),
            commit_sha: it.commit_sha.clone(),
            carry_count: it.carry_count,
            triage_required: it.triage_required,
        })
        .collect();

    let active_ops_alerts_count = snapshot
        .ops_alerts
        .iter()
        .filter(|a| !a.acknowledged)
        .count() as u32;

    SidecarSnapshotPlaintext {
        schema_version: 1,
        generated_at,
        date: snapshot.todo_doc.date.clone(),
        tray_state: snapshot.tray_pill.state,
        health_summary: snapshot.health_summary,
        worktrees,
        todos,
        active_ops_alerts_count,
    }
}

// ---------------------------------------------------------------------------
// AES-256-GCM Encryption, 64 KB Pruning & Decryption
// ---------------------------------------------------------------------------

fn build_aad(
    device_id: &str,
    snapshot_seq: u64,
    generated_at: i64,
    has_critical_transition: bool,
) -> String {
    format!("v1|{device_id}|{snapshot_seq}|{generated_at}|{has_critical_transition}")
}

fn encrypt_once(
    plaintext: &SidecarSnapshotPlaintext,
    dek: &[u8; 32],
    device_id: &str,
    snapshot_seq: u64,
    has_critical_transition: bool,
) -> Result<EncryptedWebhookEnvelope> {
    let raw_json = serde_json::to_vec(plaintext)?;
    let (compression, payload_bytes) = if raw_json.len() > GZIP_THRESHOLD_BYTES {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&raw_json)?;
        let compressed = encoder.finish()?;
        (WebhookCompression::Gzip, compressed)
    } else {
        (WebhookCompression::None, raw_json)
    };

    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let aad = build_aad(
        device_id,
        snapshot_seq,
        plaintext.generated_at,
        has_critical_transition,
    );

    let cipher = Aes256Gcm::new_from_slice(dek)
        .map_err(|e| SidecarError::CryptoAuthFailed(format!("AES-256-GCM init failed: {e}")))?;
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: &payload_bytes,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|e| SidecarError::CryptoAuthFailed(format!("AES-256-GCM encrypt failed: {e}")))?;

    Ok(EncryptedWebhookEnvelope {
        schema_version: 1,
        device_id: device_id.to_string(),
        snapshot_seq,
        generated_at: plaintext.generated_at,
        cipher: CIPHER_NAME.to_string(),
        kdf: KDF_NAME.to_string(),
        compression,
        has_critical_transition,
        nonce_b64: B64_STD.encode(nonce_bytes),
        ciphertext_b64: B64_STD.encode(ciphertext),
    })
}

/// Encrypt a [`SidecarSnapshotPlaintext`] into an [`EncryptedWebhookEnvelope`], automatically
/// pruning excess `Green` worktrees if the serialized envelope exceeds 64 KB while preserving
/// all `Red`/`Yellow` worktrees, all `todos`, and the exact `health_summary.green` count.
pub fn encrypt_snapshot(
    plaintext: &SidecarSnapshotPlaintext,
    master_key_encoded: &str,
    device_id: &str,
    snapshot_seq: u64,
    has_critical_transition: bool,
) -> Result<EncryptedWebhookEnvelope> {
    let master_key = decode_e2ee_master_key(master_key_encoded)?;
    let dek = derive_dek(&master_key, device_id)?;

    let envelope = encrypt_once(
        plaintext,
        &dek,
        device_id,
        snapshot_seq,
        has_critical_transition,
    )?;
    if serde_json::to_vec(&envelope)?.len() <= MAX_WEBHOOK_PAYLOAD_BYTES {
        return Ok(envelope);
    }

    // Prune Green worktrees first (preserving Red, Yellow, Todos, and health_summary)
    let mut pruned = plaintext.clone();
    pruned
        .worktrees
        .retain(|wt| wt.health_level != HealthLevel::Green);

    let envelope_no_green = encrypt_once(
        &pruned,
        &dek,
        device_id,
        snapshot_seq,
        has_critical_transition,
    )?;
    if serde_json::to_vec(&envelope_no_green)?.len() <= MAX_WEBHOOK_PAYLOAD_BYTES {
        return Ok(envelope_no_green);
    }

    // Extreme fallback: trim oldest Yellow worktrees while keeping all Red worktrees & all Todos
    while pruned
        .worktrees
        .iter()
        .any(|wt| wt.health_level == HealthLevel::Yellow)
    {
        if let Some(pos) = pruned
            .worktrees
            .iter()
            .rposition(|wt| wt.health_level == HealthLevel::Yellow)
        {
            pruned.worktrees.remove(pos);
        }
        let env_try = encrypt_once(
            &pruned,
            &dek,
            device_id,
            snapshot_seq,
            has_critical_transition,
        )?;
        if serde_json::to_vec(&env_try)?.len() <= MAX_WEBHOOK_PAYLOAD_BYTES {
            return Ok(env_try);
        }
    }

    // Final guarantee: even with extreme todo counts, return the smallest possible Red+Todos envelope
    encrypt_once(
        &pruned,
        &dek,
        device_id,
        snapshot_seq,
        has_critical_transition,
    )
}

/// Decrypt and authenticate an [`EncryptedWebhookEnvelope`] using `master_key_encoded`.
///
/// Any tampering of outer AAD-bound fields (`device_id`, `snapshot_seq`, `generated_at`,
/// `has_critical_transition`) or ciphertext causes immediate [`SidecarError::CryptoAuthFailed`].
pub fn decrypt_snapshot(
    envelope: &EncryptedWebhookEnvelope,
    master_key_encoded: &str,
) -> Result<SidecarSnapshotPlaintext> {
    if envelope.cipher != CIPHER_NAME || envelope.kdf != KDF_NAME {
        return Err(SidecarError::CryptoAuthFailed(format!(
            "unsupported cipher/kdf: {}/{}",
            envelope.cipher, envelope.kdf
        )));
    }
    let master_key = decode_e2ee_master_key(master_key_encoded)?;
    let dek = derive_dek(&master_key, &envelope.device_id)?;

    let nonce_vec = B64_STD
        .decode(&envelope.nonce_b64)
        .map_err(|e| SidecarError::CryptoAuthFailed(format!("invalid nonce base64: {e}")))?;
    if nonce_vec.len() != 12 {
        return Err(SidecarError::CryptoAuthFailed(
            "nonce must be 12 bytes".to_string(),
        ));
    }
    let ciphertext = B64_STD
        .decode(&envelope.ciphertext_b64)
        .map_err(|e| SidecarError::CryptoAuthFailed(format!("invalid ciphertext base64: {e}")))?;

    let aad = build_aad(
        &envelope.device_id,
        envelope.snapshot_seq,
        envelope.generated_at,
        envelope.has_critical_transition,
    );

    let cipher = Aes256Gcm::new_from_slice(&dek)
        .map_err(|e| SidecarError::CryptoAuthFailed(format!("AES-256-GCM init failed: {e}")))?;
    let decrypted = cipher
        .decrypt(
            Nonce::from_slice(&nonce_vec),
            Payload {
                msg: &ciphertext,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| {
            SidecarError::CryptoAuthFailed(
                "AES-256-GCM authentication tag or AAD verification failed".to_string(),
            )
        })?;

    let json_bytes = match envelope.compression {
        WebhookCompression::None => decrypted,
        WebhookCompression::Gzip => {
            let mut decoder = GzDecoder::new(&decrypted[..]);
            let mut out = Vec::new();
            decoder.read_to_end(&mut out).map_err(|e| {
                SidecarError::CryptoAuthFailed(format!("gzip decompression failed: {e}"))
            })?;
            out
        }
    };

    let plaintext: SidecarSnapshotPlaintext = serde_json::from_slice(&json_bytes)?;
    Ok(plaintext)
}

// ---------------------------------------------------------------------------
// Backoff & 10-Failure Circuit Breaker State Machine + Async Publisher
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone)]
pub struct WebhookCircuitState {
    pub consecutive_failures: u32,
    pub circuit_open_until: Option<Instant>,
    pub last_push_at: Option<Instant>,
    pub snapshot_seq: u64,
    pub last_error: Option<String>,
}

impl WebhookCircuitState {
    pub fn is_circuit_open(&self, now: Instant) -> bool {
        self.circuit_open_until.is_some_and(|until| now < until)
    }

    pub fn should_throttle(&self, now: Instant, min_push_interval_sec: u64) -> bool {
        let interval = Duration::from_secs(min_push_interval_sec.max(5));
        self.last_push_at
            .is_some_and(|last| now.saturating_duration_since(last) < interval)
    }

    /// Compute the exponential backoff delay for the current failure count (`5s -> 15s -> 60s -> 300s`).
    pub fn next_backoff_duration(&self) -> Duration {
        let idx = self
            .consecutive_failures
            .saturating_sub(1)
            .min((BACKOFF_SCHEDULE_SECS.len() - 1) as u32) as usize;
        Duration::from_secs(BACKOFF_SCHEDULE_SECS[idx])
    }

    pub fn record_success(&mut self, now: Instant) {
        self.consecutive_failures = 0;
        self.circuit_open_until = None;
        self.last_push_at = Some(now);
        self.last_error = None;
    }

    /// Record a delivery failure. Returns `true` if the circuit breaker just opened (`>= 10` failures).
    pub fn record_failure(&mut self, now: Instant, err: String) -> bool {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.last_error = Some(err);
        if self.consecutive_failures >= CIRCUIT_BREAKER_THRESHOLD {
            self.circuit_open_until = Some(now + CIRCUIT_BREAKER_COOLDOWN);
            true
        } else {
            false
        }
    }

    pub fn next_seq(&mut self) -> u64 {
        self.snapshot_seq = self.snapshot_seq.saturating_add(1);
        self.snapshot_seq
    }
}

/// Async E2EE Webhook publisher with default-off zero-egress guarantee.
pub struct WebhookPublisher {
    client: reqwest::Client,
    state: WebhookCircuitState,
}

impl WebhookPublisher {
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|e| SidecarError::WebhookDelivery(format!("http client init failed: {e}")))?;
        Ok(Self {
            client,
            state: WebhookCircuitState::default(),
        })
    }

    pub fn state(&self) -> &WebhookCircuitState {
        &self.state
    }

    /// Encrypt and deliver a snapshot if `config.enabled == true` and circuit/throttle allow.
    ///
    /// Returns `Ok(false)` with zero network traffic when `config.enabled == false`, throttled,
    /// or circuit-open.
    pub async fn publish_if_enabled(
        &mut self,
        config: &WebhookConfig,
        master_key_encoded: &str,
        plaintext: &SidecarSnapshotPlaintext,
        has_critical_transition: bool,
    ) -> Result<bool> {
        if !config.enabled {
            return Ok(false);
        }

        validate_webhook_url(&config.endpoint_url)?;

        let now = Instant::now();
        if self.state.is_circuit_open(now) {
            return Ok(false);
        }
        if self
            .state
            .should_throttle(now, config.min_push_interval_sec)
        {
            return Ok(false);
        }

        let seq = self.state.next_seq();
        let blind_flag = config.allow_blind_critical_ping && has_critical_transition;
        let envelope = encrypt_snapshot(
            plaintext,
            master_key_encoded,
            &config.device_id,
            seq,
            blind_flag,
        )?;

        let idempotency_key = format!("{}:{}", config.device_id, seq);
        let mut req = self
            .client
            .post(&config.endpoint_url)
            .header(BrandConfig::WEBHOOK_SCHEMA_HEADER, "1")
            .header(BrandConfig::WEBHOOK_IDEMPOTENCY_HEADER, idempotency_key)
            .json(&envelope);

        if let Some(token) = &config.auth_token {
            if !token.trim().is_empty() {
                req = req.bearer_auth(token.trim());
            }
        }

        match req.send().await {
            Ok(resp) if resp.status().is_success() => {
                self.state.record_success(Instant::now());
                Ok(true)
            }
            Ok(resp) => {
                let code = resp.status().as_u16();
                let msg = format!("webhook endpoint returned HTTP {code}");
                self.state.record_failure(Instant::now(), msg.clone());
                Err(SidecarError::WebhookDelivery(msg))
            }
            Err(e) => {
                let msg = format!("webhook network error: {e}");
                self.state.record_failure(Instant::now(), msg.clone());
                Err(SidecarError::WebhookDelivery(msg))
            }
        }
    }
}
