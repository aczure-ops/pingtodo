//! F3: Cross-platform local JSON-Line IPC server and client (`150ms` client hard timeout for
//! instant offline fallback).
//!
//! - **Unix (`#[cfg(unix)]`)**: Unix Domain Socket (`~/.pingtodo/pingtodo.sock`, mode `0600`).
//! - **Windows (`#[cfg(windows)]`)**: Loopback TCP (`127.0.0.1:0`) paired with an atomically
//!   written endpoint descriptor (`~/.pingtodo/ipc-endpoint.json`: `{"port": u16, "token": "<hex>"}`)
//!   carrying a 256-bit random authentication token verified on every request.

use std::fs;
use std::future::Future;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader as TokioBufReader};
use tokio::sync::watch;

use crate::{BrandConfig, IpcRequest, IpcResponse, LocalIpcTransport, Result, SidecarError};

/// Hard client timeout (150ms) so `pingtodo` CLI immediately falls back to offline `direct_lock`
/// when the desktop daemon is not running or unresponsive.
pub const DEFAULT_IPC_TIMEOUT: Duration = Duration::from_millis(150);

/// Cross-platform local IPC client alias (Unix Domain Socket on Unix, authenticated loopback TCP on Windows).
pub type IpcClient = UnixIpcClient;

/// Cross-platform local IPC server alias (Unix Domain Socket on Unix, authenticated loopback TCP on Windows).
#[cfg(any(unix, windows))]
pub type IpcServer = UnixIpcServer;

/// Map a configured socket or endpoint path into the Windows loopback endpoint JSON file path:
/// - `<dir>/pingtodo.sock` -> `<dir>/ipc-endpoint.json`
/// - `<dir>/<custom>.json` -> `<dir>/<custom>.json`
/// - `<dir>/pingtodo-demo.sock` -> `<dir>/pingtodo-demo-endpoint.json`
pub fn resolve_windows_endpoint_path(socket_or_endpoint_path: &Path) -> PathBuf {
    if socket_or_endpoint_path.file_name().and_then(|n| n.to_str())
        == Some(BrandConfig::UNIX_SOCKET_NAME)
    {
        return socket_or_endpoint_path.with_file_name(BrandConfig::WINDOWS_IPC_ENDPOINT_NAME);
    }
    if socket_or_endpoint_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    {
        return socket_or_endpoint_path.to_path_buf();
    }
    if let Some(stem) = socket_or_endpoint_path.file_stem().and_then(|s| s.to_str()) {
        return socket_or_endpoint_path.with_file_name(format!("{stem}-endpoint.json"));
    }
    socket_or_endpoint_path.join(BrandConfig::WINDOWS_IPC_ENDPOINT_NAME)
}

/// Local IPC client implementing [`LocalIpcTransport`].
///
/// Uses Unix Domain Sockets on Unix and authenticated `127.0.0.1` loopback TCP on Windows.
#[derive(Debug, Clone)]
pub struct UnixIpcClient {
    socket_path: PathBuf,
}

impl UnixIpcClient {
    pub fn new(socket_path: PathBuf) -> Self {
        Self { socket_path }
    }

    pub fn from_home_dir(home_dir: &Path) -> Self {
        Self {
            socket_path: BrandConfig::unix_socket_path(home_dir),
        }
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Convenience inherent wrapper around [`LocalIpcTransport::send_request`].
    pub fn send(&self, request: &IpcRequest, timeout: Duration) -> Result<IpcResponse> {
        self.send_request(request, timeout)
    }
}

impl LocalIpcTransport for UnixIpcClient {
    fn send_request(&self, request: &IpcRequest, timeout: Duration) -> Result<IpcResponse> {
        #[cfg(unix)]
        {
            use std::os::unix::net::UnixStream;

            let mut stream = UnixStream::connect(&self.socket_path).map_err(|e| {
                SidecarError::Ipc(format!(
                    "cannot connect to IPC socket {}: {e}",
                    self.socket_path.display()
                ))
            })?;

            stream
                .set_write_timeout(Some(timeout))
                .map_err(|e| SidecarError::Ipc(format!("failed to set write timeout: {e}")))?;
            stream
                .set_read_timeout(Some(timeout))
                .map_err(|e| SidecarError::Ipc(format!("failed to set read timeout: {e}")))?;

            let mut payload = serde_json::to_string(request)?;
            payload.push('\n');
            stream
                .write_all(payload.as_bytes())
                .and_then(|_| stream.flush())
                .map_err(|e| SidecarError::Ipc(format!("IPC write failed: {e}")))?;

            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            let bytes_read = reader
                .read_line(&mut line)
                .map_err(|e| SidecarError::Ipc(format!("IPC read timed out or failed: {e}")))?;

            if bytes_read == 0 {
                return Err(SidecarError::Ipc(
                    "IPC server closed connection without response".to_string(),
                ));
            }

            let response: IpcResponse = serde_json::from_str(line.trim_end())
                .map_err(|e| SidecarError::Ipc(format!("invalid IPC response JSON: {e}")))?;
            Ok(response)
        }

        #[cfg(windows)]
        {
            let endpoint_path = resolve_windows_endpoint_path(&self.socket_path);
            loopback_ipc::send_loopback_request(&endpoint_path, request, timeout)
        }

        #[cfg(not(any(unix, windows)))]
        {
            let _ = (request, timeout);
            Err(SidecarError::Ipc(
                "Local IPC transport is not supported on this platform".to_string(),
            ))
        }
    }

    fn is_daemon_reachable(&self, timeout: Duration) -> bool {
        self.send_request(&IpcRequest::Ping, timeout)
            .map(|resp| resp.ok)
            .unwrap_or(false)
    }

    fn endpoint_display(&self) -> String {
        #[cfg(windows)]
        {
            resolve_windows_endpoint_path(&self.socket_path)
                .to_string_lossy()
                .to_string()
        }
        #[cfg(not(windows))]
        {
            self.socket_path.to_string_lossy().to_string()
        }
    }
}

// ---------------------------------------------------------------------------
// Unix Domain Socket IPC Server (100% Untouched on Unix)
// ---------------------------------------------------------------------------

/// Async Unix Domain Socket JSON-Line IPC server enforcing `0600` socket permissions.
#[cfg(unix)]
pub struct UnixIpcServer {
    socket_path: PathBuf,
    listener: tokio::net::UnixListener,
}

#[cfg(unix)]
impl UnixIpcServer {
    /// Bind the Unix Domain Socket at `socket_path`, enforcing directory `0700` (if created)
    /// and socket file mode `0600`.
    pub fn bind(socket_path: PathBuf) -> Result<Self> {
        use std::os::unix::fs::PermissionsExt;

        if let Some(parent) = socket_path.parent() {
            if !parent.exists() {
                fs::create_dir_all(parent)?;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
        }

        if socket_path.exists() {
            let _ = fs::remove_file(&socket_path);
        }

        let listener = tokio::net::UnixListener::bind(&socket_path).map_err(|e| {
            SidecarError::Ipc(format!(
                "failed to bind Unix socket {}: {e}",
                socket_path.display()
            ))
        })?;

        fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600)).map_err(|e| {
            let _ = fs::remove_file(&socket_path);
            SidecarError::Ipc(format!(
                "failed to set 0600 permissions on {}: {e}",
                socket_path.display()
            ))
        })?;

        Ok(Self {
            socket_path,
            listener,
        })
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Accept and dispatch JSON-Line [`IpcRequest`] connections until `shutdown` receives `true`.
    pub async fn serve_until<F, Fut>(
        self,
        handler: Arc<F>,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<()>
    where
        F: Fn(IpcRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = IpcResponse> + Send + 'static,
    {
        loop {
            tokio::select! {
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                }
                accept_res = self.listener.accept() => {
                    match accept_res {
                        Ok((stream, _addr)) => {
                            let h = Arc::clone(&handler);
                            tokio::spawn(async move {
                                handle_connection(stream, h).await;
                            });
                        }
                        Err(e) => {
                            return Err(SidecarError::Ipc(format!("IPC accept error: {e}")));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
impl Drop for UnixIpcServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket_path);
    }
}

#[cfg(unix)]
async fn handle_connection<F, Fut>(stream: tokio::net::UnixStream, handler: Arc<F>)
where
    F: Fn(IpcRequest) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = IpcResponse> + Send + 'static,
{
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = TokioBufReader::new(read_half);
    let mut line = String::new();

    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let response = match serde_json::from_str::<IpcRequest>(trimmed) {
                    Ok(req) => handler(req).await,
                    Err(e) => {
                        let err = SidecarError::InvalidArgs(format!("invalid IPC request: {e}"));
                        IpcResponse::from_error(&err)
                    }
                };
                if let Ok(mut encoded) = serde_json::to_string(&response) {
                    encoded.push('\n');
                    if write_half.write_all(encoded.as_bytes()).await.is_err() {
                        break;
                    }
                    let _ = write_half.flush().await;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Windows Loopback TCP IPC Server (127.0.0.1:0 + Atomic ipc-endpoint.json)
// ---------------------------------------------------------------------------

/// Async loopback TCP JSON-Line IPC server on Windows (`127.0.0.1:0` + 256-bit auth token in
/// `~/.pingtodo/ipc-endpoint.json`).
#[cfg(windows)]
pub struct UnixIpcServer {
    inner: loopback_ipc::LoopbackIpcServer,
}

#[cfg(windows)]
impl UnixIpcServer {
    /// Bind an ephemeral loopback listener on `127.0.0.1:0` and atomically publish its
    /// port + 256-bit auth token to the resolved `ipc-endpoint.json` file.
    pub fn bind(socket_path: PathBuf) -> Result<Self> {
        let endpoint_path = resolve_windows_endpoint_path(&socket_path);
        let inner = loopback_ipc::LoopbackIpcServer::bind(endpoint_path)?;
        Ok(Self { inner })
    }

    pub fn socket_path(&self) -> &Path {
        self.inner.endpoint_path()
    }

    /// Accept and dispatch authenticated JSON-Line [`IpcRequest`] connections until `shutdown` receives `true`.
    pub async fn serve_until<F, Fut>(
        self,
        handler: Arc<F>,
        shutdown: watch::Receiver<bool>,
    ) -> Result<()>
    where
        F: Fn(IpcRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = IpcResponse> + Send + 'static,
    {
        self.inner.serve_until(handler, shutdown).await
    }
}

// ---------------------------------------------------------------------------
// Authenticated Loopback TCP Transport (compiled on Windows AND in all unit tests)
// ---------------------------------------------------------------------------

#[cfg(any(windows, test))]
mod loopback_ipc {
    use super::*;
    use std::net::{SocketAddr, TcpListener as StdTcpListener, TcpStream as StdTcpStream};

    use rand::rngs::OsRng;
    use rand::RngCore;
    use serde::{Deserialize, Serialize};

    use crate::markdown_patch::atomic_write_bytes;

    /// Persisted JSON descriptor at `~/.pingtodo/ipc-endpoint.json`.
    #[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
    pub struct IpcEndpointDescriptor {
        pub port: u16,
        pub token: String,
    }

    #[derive(Debug, Serialize)]
    struct AuthenticatedIpcEnvelopeRef<'a> {
        token: &'a str,
        request: &'a IpcRequest,
    }

    #[derive(Debug, Deserialize)]
    struct AuthenticatedIpcEnvelopeOwned {
        token: String,
        request: IpcRequest,
    }

    fn generate_auth_token() -> String {
        let mut raw = [0u8; 32];
        OsRng.fill_bytes(&mut raw);
        hex::encode(raw)
    }

    fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
        if a.len() != b.len() {
            return false;
        }
        let mut diff = 0u8;
        for (&x, &y) in a.iter().zip(b.iter()) {
            diff |= x ^ y;
        }
        diff == 0
    }

    pub fn read_endpoint_descriptor(endpoint_path: &Path) -> Result<IpcEndpointDescriptor> {
        let raw = fs::read_to_string(endpoint_path).map_err(|e| {
            SidecarError::Ipc(format!(
                "cannot read IPC endpoint {}: {e}",
                endpoint_path.display()
            ))
        })?;
        let desc: IpcEndpointDescriptor = serde_json::from_str(raw.trim()).map_err(|e| {
            SidecarError::Ipc(format!(
                "invalid IPC endpoint JSON {}: {e}",
                endpoint_path.display()
            ))
        })?;
        if desc.port == 0
            || desc.token.len() != 64
            || !desc.token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(SidecarError::Ipc(format!(
                "corrupted IPC endpoint descriptor {}",
                endpoint_path.display()
            )));
        }
        Ok(desc)
    }

    pub fn send_loopback_request_with_token(
        addr: SocketAddr,
        token: &str,
        request: &IpcRequest,
        timeout: Duration,
    ) -> Result<IpcResponse> {
        let mut stream = StdTcpStream::connect_timeout(&addr, timeout).map_err(|e| {
            SidecarError::Ipc(format!("cannot connect to local IPC at {addr}: {e}"))
        })?;
        let _ = stream.set_nodelay(true);
        stream
            .set_write_timeout(Some(timeout))
            .map_err(|e| SidecarError::Ipc(format!("failed to set write timeout: {e}")))?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| SidecarError::Ipc(format!("failed to set read timeout: {e}")))?;

        let envelope = AuthenticatedIpcEnvelopeRef { token, request };
        let mut payload = serde_json::to_string(&envelope)?;
        payload.push('\n');
        stream
            .write_all(payload.as_bytes())
            .and_then(|_| stream.flush())
            .map_err(|e| SidecarError::Ipc(format!("IPC write failed: {e}")))?;

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        let bytes_read = reader
            .read_line(&mut line)
            .map_err(|e| SidecarError::Ipc(format!("IPC read timed out or failed: {e}")))?;

        if bytes_read == 0 {
            return Err(SidecarError::Ipc(
                "IPC server closed connection without response".to_string(),
            ));
        }

        let response: IpcResponse = serde_json::from_str(line.trim_end())
            .map_err(|e| SidecarError::Ipc(format!("invalid IPC response JSON: {e}")))?;
        Ok(response)
    }

    pub fn send_loopback_request(
        endpoint_path: &Path,
        request: &IpcRequest,
        timeout: Duration,
    ) -> Result<IpcResponse> {
        let desc = read_endpoint_descriptor(endpoint_path)?;
        let addr = SocketAddr::from(([127, 0, 0, 1], desc.port));
        send_loopback_request_with_token(addr, &desc.token, request, timeout)
    }

    pub struct LoopbackIpcServer {
        endpoint_path: PathBuf,
        auth_token: Arc<String>,
        listener: tokio::net::TcpListener,
    }

    impl LoopbackIpcServer {
        pub fn bind(endpoint_path: PathBuf) -> Result<Self> {
            if let Some(parent) = endpoint_path.parent() {
                if !parent.exists() {
                    fs::create_dir_all(parent)?;
                }
            }

            let std_listener = StdTcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
                .map_err(|e| {
                    SidecarError::Ipc(format!("failed to bind loopback IPC listener: {e}"))
                })?;
            let port = std_listener
                .local_addr()
                .map_err(|e| SidecarError::Ipc(format!("failed to read IPC listener addr: {e}")))?
                .port();
            std_listener.set_nonblocking(true).map_err(|e| {
                SidecarError::Ipc(format!("failed to set IPC listener nonblocking: {e}"))
            })?;
            let listener = tokio::net::TcpListener::from_std(std_listener).map_err(|e| {
                SidecarError::Ipc(format!("failed to adopt tokio TCP listener: {e}"))
            })?;

            let token = generate_auth_token();
            let descriptor = IpcEndpointDescriptor {
                port,
                token: token.clone(),
            };
            let serialized = serde_json::to_string(&descriptor)?;
            atomic_write_bytes(&endpoint_path, serialized.as_bytes())?;

            Ok(Self {
                endpoint_path,
                auth_token: Arc::new(token),
                listener,
            })
        }

        pub fn endpoint_path(&self) -> &Path {
            &self.endpoint_path
        }

        pub async fn serve_until<F, Fut>(
            self,
            handler: Arc<F>,
            mut shutdown: watch::Receiver<bool>,
        ) -> Result<()>
        where
            F: Fn(IpcRequest) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = IpcResponse> + Send + 'static,
        {
            loop {
                tokio::select! {
                    _ = shutdown.changed() => {
                        if *shutdown.borrow() {
                            break;
                        }
                    }
                    accept_res = self.listener.accept() => {
                        match accept_res {
                            Ok((stream, _addr)) => {
                                let _ = stream.set_nodelay(true);
                                let h = Arc::clone(&handler);
                                let token = Arc::clone(&self.auth_token);
                                tokio::spawn(async move {
                                    handle_tcp_connection(stream, token, h).await;
                                });
                            }
                            Err(e) => {
                                return Err(SidecarError::Ipc(format!("IPC accept error: {e}")));
                            }
                        }
                    }
                }
            }
            Ok(())
        }
    }

    impl Drop for LoopbackIpcServer {
        fn drop(&mut self) {
            // Only remove the endpoint file if it still belongs to this server instance
            // (or is unreadable/corrupted), preventing a race with a newly restarted daemon.
            let should_remove = match read_endpoint_descriptor(&self.endpoint_path) {
                Ok(desc) => constant_time_eq(desc.token.as_bytes(), self.auth_token.as_bytes()),
                Err(_) => true,
            };
            if should_remove {
                let _ = fs::remove_file(&self.endpoint_path);
            }
        }
    }

    async fn handle_tcp_connection<F, Fut>(
        stream: tokio::net::TcpStream,
        expected_token: Arc<String>,
        handler: Arc<F>,
    ) where
        F: Fn(IpcRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = IpcResponse> + Send + 'static,
    {
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = TokioBufReader::new(read_half);
        let mut line = String::new();

        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let mut auth_failed = false;
                    let response =
                        match serde_json::from_str::<AuthenticatedIpcEnvelopeOwned>(trimmed) {
                            Ok(env) => {
                                if constant_time_eq(env.token.as_bytes(), expected_token.as_bytes())
                                {
                                    handler(env.request).await
                                } else {
                                    auth_failed = true;
                                    let err = SidecarError::CryptoAuthFailed(
                                        "invalid IPC authentication token".to_string(),
                                    );
                                    IpcResponse::from_error(&err)
                                }
                            }
                            Err(e) => {
                                let err = SidecarError::InvalidArgs(format!(
                                    "invalid authenticated IPC request: {e}"
                                ));
                                IpcResponse::from_error(&err)
                            }
                        };
                    if let Ok(mut encoded) = serde_json::to_string(&response) {
                        encoded.push('\n');
                        if write_half.write_all(encoded.as_bytes()).await.is_err() {
                            break;
                        }
                        let _ = write_half.flush().await;
                    }
                    if auth_failed {
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::IpcMode;
    use serde_json::json;

    #[test]
    fn windows_endpoint_path_maps_default_demo_and_explicit_json() {
        let home_sock = Path::new("/fake/.pingtodo/pingtodo.sock");
        assert_eq!(
            resolve_windows_endpoint_path(home_sock),
            PathBuf::from("/fake/.pingtodo/ipc-endpoint.json")
        );

        let demo_sock = Path::new("/tmp/sandbox/pingtodo-demo.sock");
        assert_eq!(
            resolve_windows_endpoint_path(demo_sock),
            PathBuf::from("/tmp/sandbox/pingtodo-demo-endpoint.json")
        );

        let explicit = Path::new("/fake/.pingtodo/ipc-endpoint.json");
        assert_eq!(resolve_windows_endpoint_path(explicit), explicit);
    }

    #[tokio::test]
    async fn loopback_tcp_ipc_roundtrip_auth_rejection_and_drop_cleanup() {
        use std::net::SocketAddr;

        let tmp = tempfile::tempdir().expect("tempdir");
        let sock_path = tmp.path().join(BrandConfig::UNIX_SOCKET_NAME);
        let endpoint_path = resolve_windows_endpoint_path(&sock_path);
        assert_eq!(endpoint_path, tmp.path().join("ipc-endpoint.json"));

        // 1. Offline client returns SidecarError::Ipc
        let offline_err = loopback_ipc::send_loopback_request(
            &endpoint_path,
            &IpcRequest::Ping,
            DEFAULT_IPC_TIMEOUT,
        )
        .expect_err("offline must fail");
        assert!(matches!(offline_err, SidecarError::Ipc(_)));

        // 2. Bind server and verify atomic ipc-endpoint.json schema
        let server = loopback_ipc::LoopbackIpcServer::bind(endpoint_path.clone())
            .expect("bind loopback IPC");
        assert_eq!(server.endpoint_path(), endpoint_path.as_path());
        let desc = loopback_ipc::read_endpoint_descriptor(&endpoint_path)
            .expect("valid endpoint descriptor");
        assert!(desc.port > 0);
        assert_eq!(desc.token.len(), 64);

        let (tx, rx) = watch::channel(false);
        let handler = Arc::new(|req: IpcRequest| async move {
            match req {
                IpcRequest::Ping => IpcResponse::success(IpcMode::Ipc, json!({ "pong": true })),
                _ => IpcResponse::success(IpcMode::Ipc, json!({ "handled": true })),
            }
        });
        let server_task = tokio::spawn(async move { server.serve_until(handler, rx).await });

        // 3. Valid token roundtrip succeeds
        let ep_ok = endpoint_path.clone();
        let resp = tokio::task::spawn_blocking(move || {
            loopback_ipc::send_loopback_request(&ep_ok, &IpcRequest::Ping, DEFAULT_IPC_TIMEOUT)
        })
        .await
        .expect("join")
        .expect("ping ok");
        assert!(resp.ok);
        assert_eq!(resp.mode, Some(IpcMode::Ipc));
        assert_eq!(resp.data.unwrap()["pong"], true);

        // 4. Forged/wrong token is rejected with ERR_CRYPTO_AUTH_FAILED
        let port = desc.port;
        let bad_resp = tokio::task::spawn_blocking(move || {
            let addr = SocketAddr::from(([127, 0, 0, 1], port));
            loopback_ipc::send_loopback_request_with_token(
                addr,
                &"0".repeat(64),
                &IpcRequest::Ping,
                DEFAULT_IPC_TIMEOUT,
            )
        })
        .await
        .expect("join")
        .expect("structured error response");
        assert!(!bad_resp.ok);
        assert_eq!(
            bad_resp.error.as_ref().map(|e| e.code.as_str()),
            Some("ERR_CRYPTO_AUTH_FAILED")
        );

        // 5. Shutdown drops server and cleans up ipc-endpoint.json
        let _ = tx.send(true);
        server_task.await.expect("server join").expect("server ok");
        assert!(
            !endpoint_path.exists(),
            "ipc-endpoint.json must be removed when IpcServer drops"
        );
    }
}
