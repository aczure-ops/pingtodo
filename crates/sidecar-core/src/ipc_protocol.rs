//! F3: macOS / Unix Domain Socket JSON-Line IPC server and client (`~/.sidecar/sidecar.sock`,
//! mode `0600`, client hard timeout `150ms` for instant offline fallback).

use std::fs;
use std::future::Future;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader as TokioBufReader};
use tokio::sync::watch;

use crate::{BrandConfig, IpcRequest, IpcResponse, LocalIpcTransport, Result, SidecarError};

/// Hard client timeout (150ms) so `tb` CLI immediately falls back to offline `direct_lock`
/// when the desktop daemon is not running or unresponsive.
pub const DEFAULT_IPC_TIMEOUT: Duration = Duration::from_millis(150);

/// Unix Domain Socket IPC client implementing [`LocalIpcTransport`].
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

        #[cfg(not(unix))]
        {
            let _ = (request, timeout);
            Err(SidecarError::Ipc(
                "Unix Domain Socket IPC is only available on Unix platforms".to_string(),
            ))
        }
    }

    fn is_daemon_reachable(&self, timeout: Duration) -> bool {
        self.send_request(&IpcRequest::Ping, timeout)
            .map(|resp| resp.ok)
            .unwrap_or(false)
    }

    fn endpoint_display(&self) -> String {
        self.socket_path.to_string_lossy().to_string()
    }
}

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
