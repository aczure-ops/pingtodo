//! Optional `--lan` read-only LAN HTTP + SSE server (default OFF, zero bound ports).
//!
//! Security & privacy invariants:
//! 1. Disabled by default: zero TCP sockets are bound until explicitly enabled.
//! 2. Uses a 256-bit cryptographically random one-time token validated with constant-time
//!    comparison on every `/api/snapshot` and `/api/events` request.
//! 3. Physically registers ONLY read-only `GET` routes (zero `POST`/`PUT`/`PATCH`/`DELETE`).
//! 4. Sanitizes host home-directory prefixes (`$HOME` -> `~`) in all snapshots and SSE frames.
//! 5. Automatically expires and tears down the listener after `ttl_minutes` (default 120 min).

use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use futures_core::Stream;
use qrcode::render::svg;
use qrcode::QrCode;
use rand::RngCore;
use serde::Deserialize;
use sidecar_core::{
    AgentActivityUpdatedEvent, DashboardSnapshot, LanStatus, OpsAlertUpdatedEvent,
    TodoUpdatedEvent, TrayPillState, WaitingReviewsUpdatedEvent, WorktreeDiffEvent,
};
use tokio::sync::{broadcast, mpsc, watch};

use crate::AppState;

/// Default LAN session auto-expiration TTL (120 minutes).
pub const DEFAULT_LAN_TTL_MINUTES: u32 = 120;

/// Real-time events fanned out to connected LAN SSE clients.
#[derive(Debug, Clone)]
pub enum LanSseEvent {
    WorktreeDiff(WorktreeDiffEvent),
    TodoUpdated(TodoUpdatedEvent),
    OpsAlertUpdated(OpsAlertUpdatedEvent),
    TrayPillState(TrayPillState),
    WaitingReviewsUpdated(WaitingReviewsUpdatedEvent),
    AgentActivityUpdated(AgentActivityUpdatedEvent),
}

/// Lifecycle handle for the optional LAN read-only HTTP + SSE server.
#[derive(Default)]
pub struct LanServerHandle {
    shutdown_tx: Option<watch::Sender<bool>>,
    status: LanStatusInner,
}

#[derive(Debug, Clone, Default)]
struct LanStatusInner {
    enabled: bool,
    url: Option<String>,
    expires_at: Option<i64>,
    qr_svg: Option<String>,
}

impl From<&LanStatusInner> for LanStatus {
    fn from(inner: &LanStatusInner) -> Self {
        Self {
            enabled: inner.enabled,
            url: inner.url.clone(),
            expires_at: inner.expires_at,
            qr_svg: inner.qr_svg.clone(),
        }
    }
}

impl LanServerHandle {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return current [`LanStatus`], automatically clearing status if TTL has elapsed.
    pub fn status(&mut self) -> LanStatus {
        if self.status.enabled {
            if let Some(exp) = self.status.expires_at {
                if current_unix_ts() >= exp {
                    self.stop();
                }
            }
        }
        LanStatus::from(&self.status)
    }

    /// Start the read-only LAN HTTP + SSE server if not already running.
    pub async fn start(
        &mut self,
        app_state: Arc<AppState>,
        port: Option<u16>,
        ttl_minutes: Option<u32>,
    ) -> Result<LanStatus, String> {
        if self.status.enabled {
            if let Some(exp) = self.status.expires_at {
                if current_unix_ts() < exp {
                    return Ok(LanStatus::from(&self.status));
                }
            }
            self.stop();
        }

        let ttl_mins = ttl_minutes
            .unwrap_or(DEFAULT_LAN_TTL_MINUTES)
            .clamp(5, 1440);
        let now_ts = current_unix_ts();
        let expires_at = now_ts + i64::from(ttl_mins) * 60;

        let token = generate_256bit_token();
        let bind_addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port.unwrap_or(0)));
        let listener = tokio::net::TcpListener::bind(bind_addr)
            .await
            .map_err(|e| format!("failed to bind LAN server on {bind_addr}: {e}"))?;
        let bound_port = listener
            .local_addr()
            .map_err(|e| format!("failed to query LAN local_addr: {e}"))?
            .port();

        let lan_ip = detect_lan_ipv4().unwrap_or(Ipv4Addr::LOCALHOST);
        let url = format!("http://{lan_ip}:{bound_port}/?token={token}");
        let qr_svg = render_qr_svg(&url);

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let router_state = Arc::new(LanRouterState {
            app_state: Arc::clone(&app_state),
            token,
            expires_at,
            home_prefix: dirs::home_dir().map(|p| p.to_string_lossy().into_owned()),
            shutdown_rx: shutdown_rx.clone(),
        });

        // Strictly read-only GET routes only — physically no write endpoints.
        let router = Router::new()
            .route("/", get(handle_index))
            .route("/api/snapshot", get(handle_snapshot))
            .route("/api/v1/snapshot", get(handle_snapshot))
            .route("/api/events", get(handle_events))
            .with_state(router_state);

        // Spawn Axum server with graceful shutdown.
        let mut serve_shutdown = shutdown_rx.clone();
        tokio::spawn(async move {
            let server = axum::serve(listener, router).with_graceful_shutdown(async move {
                loop {
                    if *serve_shutdown.borrow() {
                        break;
                    }
                    if serve_shutdown.changed().await.is_err() {
                        break;
                    }
                }
            });
            let _ = server.await;
        });

        // Spawn auto-expiration timer so the server tears down cleanly after TTL.
        let auto_shutdown_tx = shutdown_tx.clone();
        let ttl_dur = Duration::from_secs(u64::from(ttl_mins) * 60);
        tokio::spawn(async move {
            tokio::select! {
                _ = tokio::time::sleep(ttl_dur) => {
                    let _ = auto_shutdown_tx.send(true);
                }
                _ = shutdown_rx.changed() => {}
            }
        });

        self.shutdown_tx = Some(shutdown_tx);
        self.status = LanStatusInner {
            enabled: true,
            url: Some(url),
            expires_at: Some(expires_at),
            qr_svg,
        };

        Ok(LanStatus::from(&self.status))
    }

    /// Immediately shut down the LAN server and release its bound port.
    pub fn stop(&mut self) -> LanStatus {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(true);
        }
        self.status = LanStatusInner::default();
        LanStatus::from(&self.status)
    }
}

impl Drop for LanServerHandle {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

struct LanRouterState {
    app_state: Arc<AppState>,
    token: String,
    expires_at: i64,
    home_prefix: Option<String>,
    shutdown_rx: watch::Receiver<bool>,
}

#[derive(Debug, Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

fn validate_token(
    state: &LanRouterState,
    query: &TokenQuery,
    headers: &HeaderMap,
) -> Result<(), StatusCode> {
    if current_unix_ts() >= state.expires_at {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let provided = query.token.as_deref().or_else(|| {
        headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .map(str::trim)
    });

    match provided {
        Some(candidate) if constant_time_eq(candidate.as_bytes(), state.token.as_bytes()) => Ok(()),
        _ => Err(StatusCode::UNAUTHORIZED),
    }
}

async fn handle_index(
    State(state): State<Arc<LanRouterState>>,
    Query(query): Query<TokenQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(code) = validate_token(&state, &query, &headers) {
        return (code, "Unauthorized: missing or expired PingTodo LAN token").into_response();
    }

    let html = r#"<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>PingTodo · LAN Read-Only Cockpit</title>
  <style>
    :root { color-scheme: dark light; font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif; }
    body { margin: 0; padding: 16px; max-width: 780px; margin-inline: auto; line-height: 1.5; }
    .badge { display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 12px; font-weight: 600; }
    .red { background: #ef444422; color: #ef4444; }
    .yellow { background: #f59e0b22; color: #d97706; }
    .green { background: #10b98122; color: #059669; }
    .card { border: 1px solid #8884; border-radius: 10px; padding: 12px 14px; margin: 8px 0; }
    .muted { opacity: 0.72; font-size: 13px; }
    h1 { font-size: 18px; margin: 0 0 8px; }
    h2 { font-size: 14px; margin: 18px 0 8px; text-transform: uppercase; letter-spacing: 0.04em; opacity: 0.75; }
    code { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 12px; }
  </style>
</head>
<body>
  <h1>PingTodo · 只读局域网伴侣</h1>
  <div id="pill" class="muted">正在连接只读快照...</div>
  <h2>Worktrees</h2>
  <div id="worktrees"></div>
  <h2>Today's Todos</h2>
  <div id="todos"></div>
  <script>
    const params = new URLSearchParams(location.search);
    const token = params.get("token") || "";
    const qs = "?token=" + encodeURIComponent(token);
    let snapshot = null;
    function esc(s) { return String(s ?? "").replace(/[&<>"]/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[c])); }
    function render() {
      if (!snapshot) return;
      document.getElementById("pill").textContent = snapshot.tray_pill.tooltip;
      const wtEl = document.getElementById("worktrees");
      wtEl.innerHTML = snapshot.worktrees.map(w =>
        `<div class="card"><div><span class="badge ${esc(w.health_level)}">${esc(w.health_level.toUpperCase())}</span> <strong>${esc(w.repo_name)}</strong> · <code>${esc(w.branch)}</code></div><div class="muted">${esc(w.worktree_path)} · dirty:${w.dirty_count} untracked:${w.untracked_count} ahead:${w.ahead} behind:${w.behind}</div></div>`
      ).join("") || `<div class="muted">暂无 Worktree</div>`;
      const tdEl = document.getElementById("todos");
      tdEl.innerHTML = snapshot.todo_doc.items.map(t =>
        `<div class="card"><strong>[${esc(t.priority)}]</strong> [${esc(t.status)}] ${esc(t.title)}</div>`
      ).join("") || `<div class="muted">今日暂无待办</div>`;
    }
    fetch("/api/snapshot" + qs).then(r => r.json()).then(d => { snapshot = d; render(); });
    const es = new EventSource("/api/events" + qs);
    es.addEventListener("worktree-diff", e => {
      if (!snapshot) return;
      const diff = JSON.parse(e.data);
      const map = new Map(snapshot.worktrees.map(w => [w.worktree_path, w]));
      for (const p of diff.removed_paths) map.delete(p);
      for (const w of diff.upserted) map.set(w.worktree_path, w);
      snapshot.worktrees = Array.from(map.values());
      snapshot.health_summary = diff.summary;
      render();
    });
    es.addEventListener("todo-updated", e => {
      if (!snapshot) return;
      snapshot.todo_doc = JSON.parse(e.data).doc;
      render();
    });
    es.addEventListener("tray-pill-state", e => {
      if (!snapshot) return;
      snapshot.tray_pill = JSON.parse(e.data);
      render();
    });
  </script>
</body>
</html>"#;

    Html(html).into_response()
}

async fn handle_snapshot(
    State(state): State<Arc<LanRouterState>>,
    Query(query): Query<TokenQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(code) = validate_token(&state, &query, &headers) {
        return (code, "Unauthorized").into_response();
    }

    match state.app_state.build_dashboard_snapshot(None, false) {
        Ok(mut snap) => {
            sanitize_snapshot(&mut snap, state.home_prefix.as_deref());
            Json(snap).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("snapshot error: {e}"),
        )
            .into_response(),
    }
}

async fn handle_events(
    State(state): State<Arc<LanRouterState>>,
    Query(query): Query<TokenQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(code) = validate_token(&state, &query, &headers) {
        return (code, "Unauthorized").into_response();
    }

    let mut rx = state.app_state.lan_events_tx.subscribe();
    let mut shutdown_rx = state.shutdown_rx.clone();
    let home_prefix = state.home_prefix.clone();
    let expires_at = state.expires_at;
    let (tx, mpsc_rx) = mpsc::channel::<Event>(64);

    tokio::spawn(async move {
        loop {
            if current_unix_ts() >= expires_at || *shutdown_rx.borrow() {
                break;
            }
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                recv = rx.recv() => {
                    match recv {
                        Ok(evt) => {
                            if let Some(sse_evt) = encode_lan_sse_event(evt, home_prefix.as_deref()) {
                                if tx.send(sse_evt).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    Sse::new(MpscSseStream { rx: mpsc_rx })
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("ping"),
        )
        .into_response()
}

struct MpscSseStream {
    rx: mpsc::Receiver<Event>,
}

impl Stream for MpscSseStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(event)) => Poll::Ready(Some(Ok(event))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

fn encode_lan_sse_event(evt: LanSseEvent, home_prefix: Option<&str>) -> Option<Event> {
    match evt {
        LanSseEvent::WorktreeDiff(mut diff) => {
            for wt in &mut diff.upserted {
                wt.main_repo_path = sanitize_path(&wt.main_repo_path, home_prefix);
                wt.worktree_path = sanitize_path(&wt.worktree_path, home_prefix);
            }
            for p in &mut diff.removed_paths {
                *p = sanitize_path(p, home_prefix);
            }
            serde_json::to_string(&diff)
                .ok()
                .map(|data| Event::default().event("worktree-diff").data(data))
        }
        LanSseEvent::TodoUpdated(mut updated) => {
            updated.doc.file_path = sanitize_path(&updated.doc.file_path, home_prefix);
            serde_json::to_string(&updated)
                .ok()
                .map(|data| Event::default().event("todo-updated").data(data))
        }
        LanSseEvent::OpsAlertUpdated(alerts) => serde_json::to_string(&alerts)
            .ok()
            .map(|data| Event::default().event("ops-alert-updated").data(data)),
        LanSseEvent::TrayPillState(pill) => serde_json::to_string(&pill)
            .ok()
            .map(|data| Event::default().event("tray-pill-state").data(data)),
        LanSseEvent::WaitingReviewsUpdated(mut updated) => {
            for item in &mut updated.items {
                if let Some(ref mut path) = item.target_path {
                    *path = sanitize_path(path, home_prefix);
                }
            }
            serde_json::to_string(&updated)
                .ok()
                .map(|data| Event::default().event("waiting-reviews-updated").data(data))
        }
        LanSseEvent::AgentActivityUpdated(mut updated) => {
            for session in &mut updated.sessions {
                session.cwd = sanitize_path(&session.cwd, home_prefix);
                for step in &mut session.steps {
                    if let Some(ref mut fp) = step.file_path {
                        *fp = sanitize_path(fp, home_prefix);
                    }
                }
            }
            serde_json::to_string(&updated)
                .ok()
                .map(|data| Event::default().event("agent-activity-updated").data(data))
        }
    }
}

fn sanitize_snapshot(snap: &mut DashboardSnapshot, home_prefix: Option<&str>) {
    for wt in &mut snap.worktrees {
        wt.main_repo_path = sanitize_path(&wt.main_repo_path, home_prefix);
        wt.worktree_path = sanitize_path(&wt.worktree_path, home_prefix);
    }
    for item in &mut snap.waiting_reviews {
        if let Some(ref mut path) = item.target_path {
            *path = sanitize_path(path, home_prefix);
        }
    }
    for item in &mut snap.todo_doc.items {
        if let Some(ref mut path) = item.origin_path {
            *path = sanitize_path(path, home_prefix);
        }
    }
    for session in &mut snap.active_sessions {
        session.cwd = sanitize_path(&session.cwd, home_prefix);
        for step in &mut session.steps {
            if let Some(ref mut fp) = step.file_path {
                *fp = sanitize_path(fp, home_prefix);
            }
        }
    }
    snap.todo_doc.file_path = sanitize_path(&snap.todo_doc.file_path, home_prefix);
}

/// Strip host `$HOME` / `%USERPROFILE%` prefix from filesystem paths before exposing over LAN.
pub fn sanitize_path(raw: &str, home_prefix: Option<&str>) -> String {
    if let Some(home) = home_prefix {
        let trimmed_home = home.trim_end_matches(['/', '\\']);
        if !trimmed_home.is_empty() {
            if let Some(rest) = raw.strip_prefix(trimmed_home) {
                if rest.is_empty() {
                    return "~".to_string();
                }
                if rest.starts_with('/') || rest.starts_with('\\') {
                    return format!("~{rest}");
                }
            }
        }
    }
    raw.to_string()
}

/// Generate a 256-bit cryptographically random one-time LAN token.
pub fn generate_256bit_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    format!("sc_lan_{}", hex::encode(bytes))
}

/// Constant-time byte slice equality check for token verification.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn render_qr_svg(content: &str) -> Option<String> {
    let code = QrCode::new(content.as_bytes()).ok()?;
    let svg_str = code
        .render::<svg::Color>()
        .min_dimensions(180, 180)
        .dark_color(svg::Color("#111827"))
        .light_color(svg::Color("#ffffff"))
        .build();
    Some(svg_str)
}

fn detect_lan_ipv4() -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    // No packet is actually sent on UDP connect; OS picks the outbound LAN interface.
    sock.connect("8.8.8.8:80").ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() => Some(ip),
        _ => None,
    }
}

fn current_unix_ts() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_256_bit_random_and_constant_time_verified() {
        let t1 = generate_256bit_token();
        let t2 = generate_256bit_token();
        assert!(t1.starts_with("sc_lan_"));
        assert_eq!(t1.len(), "sc_lan_".len() + 64);
        assert_ne!(t1, t2);
        assert!(constant_time_eq(t1.as_bytes(), t1.as_bytes()));
        assert!(!constant_time_eq(t1.as_bytes(), t2.as_bytes()));
    }

    #[test]
    fn sanitize_path_strips_home_prefix() {
        assert_eq!(
            sanitize_path("/Users/alice/code/repo", Some("/Users/alice")),
            "~/code/repo"
        );
        assert_eq!(
            sanitize_path("/opt/other/repo", Some("/Users/alice")),
            "/opt/other/repo"
        );
        assert_eq!(
            sanitize_path(r"C:\Users\alice\code\repo", Some(r"C:\Users\alice")),
            r"~\code\repo"
        );
        assert_eq!(
            sanitize_path("/Users/alice2/code/repo", Some("/Users/alice")),
            "/Users/alice2/code/repo"
        );
    }

    #[test]
    fn qr_svg_renders_valid_svg() {
        let svg = render_qr_svg("http://192.168.1.10:54120/?token=sc_lan_test").unwrap();
        assert!(svg.contains("<svg"));
        assert!(svg.contains("</svg>"));
    }

    #[test]
    fn sanitize_snapshot_strips_home_prefix_from_waiting_reviews() {
        let mut snap = DashboardSnapshot {
            worktrees: Vec::new(),
            health_summary: sidecar_core::HealthSummary::default(),
            todo_doc: sidecar_core::TodoDocument {
                date: "2026-12-26".to_string(),
                file_path: "/Users/alice/Documents/PingTodoNotes/todo-2026-12-26.md".to_string(),
                file_sha256: String::new(),
                counts: sidecar_core::TodoCounts::default(),
                items: Vec::new(),
            },
            ops_alerts: Vec::new(),
            waiting_reviews: vec![sidecar_core::WaitingReviewItem {
                id: "ag:abc123456789:1700000000".to_string(),
                source: sidecar_core::ReviewItemSource::AntigravityArtifact,
                agent_label: "Antigravity".to_string(),
                title: "Preview".to_string(),
                summary: "Summary".to_string(),
                waiting_kind: sidecar_core::ReviewWaitingKind::Completed,
                pending_blocker: None,
                search_query: None,
                target_path: Some(
                    "/Users/alice/.gemini/antigravity/brain/conv/transit_check_preview.md"
                        .to_string(),
                ),
                repo_name: None,
                branch: None,
                finished_at: 1_700_000_000,
                session_id: Some("conv".to_string()),
            }],
            active_sessions: Vec::new(),
            matched_sessions: std::collections::HashMap::new(),
            tray_pill: TrayPillState {
                state: sidecar_core::TrayState::Healthy,
                label: "就绪".to_string(),
                tooltip: "PingTodo".to_string(),
            },
            demo_mode: false,
            git_available: true,
        };
        sanitize_snapshot(&mut snap, Some("/Users/alice"));
        assert_eq!(
            snap.waiting_reviews[0].target_path.as_deref(),
            Some("~/.gemini/antigravity/brain/conv/transit_check_preview.md")
        );
        assert_eq!(
            snap.todo_doc.file_path,
            "~/Documents/PingTodoNotes/todo-2026-12-26.md"
        );
    }
}
