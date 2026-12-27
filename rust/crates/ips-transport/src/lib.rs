use ips_core::{
    atomic_receive_to_path, sanitize_filename, validate_share, RegisteredShare, ShareRegistry,
    ShareSource,
};
use ips_crypto::{
    client_handshake, open_password_envelope, seal_password_envelope, server_handshake,
    CryptoError, EncryptedStream, KdfParams, SecurityMode, SessionInfo,
};
use ips_protocol::{
    read_request, read_response, receive_data_stream, send_data_stream, write_request,
    write_response, ErrorCode, ProtocolError, Request, Response, ShareKind, SharedItem,
    TransferSummary, DEFAULT_MAX_TRANSFER_BYTES, MAX_TEXT_SHARE_BYTES,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::future::Future;
use std::io::Cursor;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};
use tokio::time::timeout;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    /// Release 1 validated GrapheneOS loopback TCP transport (`127.0.0.1`).
    GrapheneOsLoopback,
    /// Release 2 placeholder for non-GrapheneOS Android distributions.
    StandardAndroid,
    /// Offline user-mediated encrypted bundle export/import fallback.
    UserMediated,
}

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("transport is not implemented for this release: {0}")]
    NotSupportedInRelease(&'static str),
    #[error("permission is missing: {0}")]
    PermissionMissing(String),
    #[error("operation timed out ({0})")]
    Timeout(&'static str),
    #[error("connection failed: {0}")]
    Connection(String),
    #[error("address already in use: {0}")]
    AddressInUse(SocketAddr),
    #[error("cryptographic handshake or record error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("protocol error: {0}")]
    Protocol(#[from] ProtocolError),
    #[error("remote error ({code:?}): {message}")]
    Remote { code: ErrorCode, message: String },
    #[error("share source could not be opened: {0}")]
    SourceOpen(String),
    #[error("received text share is not valid UTF-8")]
    InvalidUtf8Text,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// A connected bidirectional byte stream. Authentication and framing are
/// layered above this interface; concrete transports must not bypass policy.
pub trait ConnectedStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T> ConnectedStream for T where T: AsyncRead + AsyncWrite + Unpin + Send {}

pub trait Transport: Send + Sync {
    fn kind(&self) -> TransportKind;
    fn is_available(&self) -> Result<(), TransportError>;
}

/// Snapshot of Android/GrapheneOS runtime permissions and OS build facts reported by the host layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformTransportStatus {
    pub package_name: String,
    pub user_id: u32,
    pub sdk_int: u32,
    pub has_internet_permission: bool,
    pub socket_probe_ok: bool,
    pub has_notifications_permission: bool,
    pub has_interact_across_users: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportReadiness {
    /// Transport can bind and communicate across GrapheneOS profiles.
    Ready { warning: Option<String> },
    /// GrapheneOS per-app `Network` toggle is revoked (`socket()` or `INTERNET` denied).
    BlockedMissingNetworkPermission { guidance: String },
    /// Android 17+ (`SDK >= 37`) kernel eBPF blocks cross-profile loopback without symmetric ADB grant.
    BlockedMissingInteractAcrossUsers {
        adb_grant_command: String,
        guidance: String,
    },
}

impl TransportReadiness {
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }
}

/// Evaluates GrapheneOS cross-profile transport readiness using rules experimentally proven in M2.
pub fn evaluate_grapheneos_readiness(status: &PlatformTransportStatus) -> TransportReadiness {
    if !status.has_internet_permission || !status.socket_probe_ok {
        return TransportReadiness::BlockedMissingNetworkPermission {
            guidance: "Enable the GrapheneOS 'Network' permission for this app in App Info -> Permissions. \
                       The app binds exclusively to 127.0.0.1 and never accesses the Internet."
                .into(),
        };
    }

    if status.sdk_int >= 37 && !status.has_interact_across_users {
        let pkg = &status.package_name;
        let uid = status.user_id;
        let cmd = format!(
            "adb shell pm grant --user {uid} {pkg} android.permission.INTERACT_ACROSS_USERS && \
             adb shell am force-stop --user {uid} {pkg}"
        );
        return TransportReadiness::BlockedMissingInteractAcrossUsers {
            adb_grant_command: cmd,
            guidance: format!(
                "GrapheneOS / Android 17 blocks cross-profile 127.0.0.1 traffic unless BOTH the \
                 sending and receiving profiles hold INTERACT_ACROSS_USERS. Grant via ADB for user {uid} \
                 (and every other participating profile)."
            ),
        };
    }

    let warning = if !status.has_notifications_permission {
        Some(
            "Notifications permission is disabled; incoming shares and foreground server controls require notifications."
                .into(),
        )
    } else {
        None
    };

    TransportReadiness::Ready { warning }
}

#[derive(Debug, Clone, Copy)]
pub struct TransportTimeouts {
    pub connect: Duration,
    pub handshake: Duration,
    pub control_io: Duration,
    pub data_transfer: Duration,
    pub max_concurrent_clients: usize,
}

impl Default for TransportTimeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_millis(1_500),
            handshake: Duration::from_secs(4),
            control_io: Duration::from_secs(5),
            data_transfer: Duration::from_secs(300),
            max_concurrent_clients: 8,
        }
    }
}

/// Release 1 GrapheneOS loopback TCP transport (`127.0.0.1:<port>`).
/// Never binds `0.0.0.0` or external LAN interfaces.
#[derive(Debug, Clone)]
pub struct GrapheneOsLoopbackTransport {
    port: u16,
    timeouts: TransportTimeouts,
    readiness: Option<PlatformTransportStatus>,
}

impl GrapheneOsLoopbackTransport {
    pub fn new(port: u16) -> Self {
        Self {
            port,
            timeouts: TransportTimeouts::default(),
            readiness: None,
        }
    }

    pub fn with_timeouts(mut self, timeouts: TransportTimeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    pub fn with_platform_status(mut self, status: PlatformTransportStatus) -> Self {
        self.readiness = Some(status);
        self
    }

    pub fn socket_addr(&self) -> SocketAddr {
        SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, self.port))
    }

    pub fn timeouts(&self) -> TransportTimeouts {
        self.timeouts
    }
}

impl Transport for GrapheneOsLoopbackTransport {
    fn kind(&self) -> TransportKind {
        TransportKind::GrapheneOsLoopback
    }

    fn is_available(&self) -> Result<(), TransportError> {
        if let Some(status) = &self.readiness {
            match evaluate_grapheneos_readiness(status) {
                TransportReadiness::Ready { .. } => Ok(()),
                TransportReadiness::BlockedMissingNetworkPermission { guidance } => {
                    Err(TransportError::PermissionMissing(guidance))
                }
                TransportReadiness::BlockedMissingInteractAcrossUsers { guidance, .. } => {
                    Err(TransportError::PermissionMissing(guidance))
                }
            }
        } else {
            Ok(())
        }
    }
}

/// Placeholder for Release 2 standard Android transport so multi-transport dispatch compiles cleanly.
#[derive(Debug, Default, Clone)]
pub struct StandardAndroidTransport;

impl Transport for StandardAndroidTransport {
    fn kind(&self) -> TransportKind {
        TransportKind::StandardAndroid
    }

    fn is_available(&self) -> Result<(), TransportError> {
        Err(TransportError::NotSupportedInRelease(
            "StandardAndroidTransport is deferred to Release 2 (GrapheneOS Release 1 only)",
        ))
    }
}

const BUNDLE_AAD: &[u8] = b"ips-v1-user-mediated-bundle";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct EncryptedBundlePayload {
    item: SharedItem,
    sha256_hex: String,
    data: Vec<u8>,
}

/// Offline user-mediated encrypted bundle transport (`TransportKind::UserMediated`).
/// Wraps a `SharedItem` + raw payload + SHA-256 digest inside a versioned Argon2id +
/// ChaCha20-Poly1305 AEAD envelope for environments where direct cross-profile sockets are disabled.
#[derive(Debug, Clone, Default)]
pub struct UserMediatedBundleTransport {
    kdf_params: KdfParams,
}

impl UserMediatedBundleTransport {
    pub fn with_kdf_params(kdf_params: KdfParams) -> Self {
        Self { kdf_params }
    }

    pub fn export_bundle(
        &self,
        password: &str,
        mut item: SharedItem,
        data: Vec<u8>,
    ) -> Result<Vec<u8>, TransportError> {
        item.size_bytes = Some(data.len() as u64);
        if let Some(raw_name) = &item.display_name {
            item.display_name = Some(sanitize_filename(raw_name, &item.id));
        }
        validate_share(&item).map_err(|e| TransportError::SourceOpen(e.to_string()))?;
        let sha256_hex = hex::encode(Sha256::digest(&data));
        let inner = EncryptedBundlePayload {
            item,
            sha256_hex,
            data,
        };
        let encoded = serde_json::to_vec(&inner).map_err(|e| TransportError::Protocol(e.into()))?;
        let sealed = seal_password_envelope(password, self.kdf_params, &encoded, BUNDLE_AAD)?;
        Ok(sealed)
    }

    pub fn import_bundle(
        &self,
        password: &str,
        envelope: &[u8],
    ) -> Result<(SharedItem, Vec<u8>), TransportError> {
        let opened = open_password_envelope(password, envelope, BUNDLE_AAD)?;
        let mut parsed: EncryptedBundlePayload =
            serde_json::from_slice(&opened).map_err(|e| TransportError::Protocol(e.into()))?;
        if let Some(raw_name) = &parsed.item.display_name {
            parsed.item.display_name = Some(sanitize_filename(raw_name, &parsed.item.id));
        }
        validate_share(&parsed.item).map_err(|e| ProtocolError::Validation(e.to_string()))?;
        if let Some(expected_sz) = parsed.item.size_bytes {
            if expected_sz != parsed.data.len() as u64 {
                return Err(ProtocolError::SizeMismatch {
                    expected: expected_sz,
                    actual: parsed.data.len() as u64,
                }
                .into());
            }
        }
        let actual_hex = hex::encode(Sha256::digest(&parsed.data));
        if actual_hex != parsed.sha256_hex {
            return Err(ProtocolError::IntegrityMismatch {
                expected: parsed.sha256_hex,
                actual: actual_hex,
            }
            .into());
        }
        Ok((parsed.item, parsed.data))
    }
}

impl Transport for UserMediatedBundleTransport {
    fn kind(&self) -> TransportKind {
        TransportKind::UserMediated
    }

    fn is_available(&self) -> Result<(), TransportError> {
        Ok(())
    }
}

pub type BoxedAsyncRead = Pin<Box<dyn AsyncRead + Send + Unpin>>;

/// Abstracts opening a `RegisteredShare` into an async byte stream so `ips-transport` remains
/// independent of Android `ContentResolver` / JNI details.
pub trait ShareStreamOpener: Send + Sync + 'static {
    fn open_share(
        &self,
        share: RegisteredShare,
    ) -> Pin<Box<dyn Future<Output = Result<BoxedAsyncRead, String>> + Send>>;
}

/// Default filesystem + in-memory text opener (used on host and for cached files).
/// Android host bridge wraps/extends this to open `ShareSource::PlatformUri("content://...")`
/// via detached `ParcelFileDescriptor` raw file descriptors.
#[derive(Debug, Default, Clone)]
pub struct DefaultShareOpener;

impl ShareStreamOpener for DefaultShareOpener {
    fn open_share(
        &self,
        share: RegisteredShare,
    ) -> Pin<Box<dyn Future<Output = Result<BoxedAsyncRead, String>> + Send>> {
        Box::pin(async move {
            match share.source {
                ShareSource::Text(text) => {
                    let reader: BoxedAsyncRead = Box::pin(Cursor::new(text.into_bytes()));
                    Ok(reader)
                }
                ShareSource::FilePath(path) => {
                    let file = tokio::fs::File::open(&path)
                        .await
                        .map_err(|e| format!("failed to open {}: {e}", path.display()))?;
                    let reader: BoxedAsyncRead = Box::pin(file);
                    Ok(reader)
                }
                ShareSource::PlatformUri(uri) => Err(format!(
                    "platform URI '{uri}' requires an Android PlatformBridge opener"
                )),
            }
        })
    }
}

pub struct ServerConfig {
    pub security_mode: SecurityMode,
    pub max_transfer_bytes: u64,
    pub preempt_existing: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            security_mode: SecurityMode::Unauthenticated,
            max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
            preempt_existing: true,
        }
    }
}

/// Handle to a running loopback `ShareServer`.
pub struct RunningServer {
    local_addr: SocketAddr,
    shutdown_tx: watch::Sender<bool>,
    stopped_rx: watch::Receiver<bool>,
    join_handle: tokio::task::JoinHandle<()>,
}

impl RunningServer {
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn is_stopped(&self) -> bool {
        *self.stopped_rx.borrow()
    }

    pub fn request_shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    pub async fn wait_stopped(&mut self) {
        while !*self.stopped_rx.borrow() {
            if self.stopped_rx.changed().await.is_err() {
                break;
            }
        }
    }

    pub async fn shutdown_and_join(mut self) {
        self.request_shutdown();
        self.wait_stopped().await;
        let _ = self.join_handle.await;
    }
}

/// Spawns an authenticated loopback sharing server bound strictly to `127.0.0.1`.
/// If `config.preempt_existing` is true and the port is already occupied by another profile's
/// `ShareServer`, sends an authenticated `StopSharing` request first to free the port.
pub async fn start_loopback_server<O, F>(
    transport: &GrapheneOsLoopbackTransport,
    registry: ShareRegistry,
    opener: Arc<O>,
    config: ServerConfig,
    on_remote_stop: F,
) -> Result<RunningServer, TransportError>
where
    O: ShareStreamOpener,
    F: Fn() + Send + Sync + 'static,
{
    transport.is_available()?;
    let addr = transport.socket_addr();

    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && config.preempt_existing => {
            // Attempt authenticated preemption of the previous profile's server.
            let client = ShareClient::new(transport.clone(), config.security_mode.clone());
            let preempt_err = client.stop_remote_server().await.err();
            let mut bound = None;
            for _ in 0..10 {
                tokio::time::sleep(Duration::from_millis(60)).await;
                if let Ok(l) = TcpListener::bind(addr).await {
                    bound = Some(l);
                    break;
                }
            }
            match bound {
                Some(l) => l,
                None => {
                    if let Some(TransportError::Crypto(crypto_err)) = preempt_err {
                        return Err(TransportError::Crypto(crypto_err));
                    }
                    return Err(TransportError::AddressInUse(addr));
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            return Err(TransportError::AddressInUse(addr));
        }
        Err(e) => return Err(TransportError::Io(e)),
    };

    let local_addr = listener.local_addr()?;
    let timeouts = transport.timeouts();
    let semaphore = Arc::new(Semaphore::new(timeouts.max_concurrent_clients.max(1)));
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let (stopped_tx, stopped_rx) = watch::channel(false);
    let shutdown_for_clients = shutdown_tx.clone();
    let on_remote_stop = Arc::new(on_remote_stop);

    let join_handle = tokio::spawn(async move {
        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                accept_res = listener.accept() => {
                    let (tcp, _peer) = match accept_res {
                        Ok(pair) => pair,
                        Err(_) => continue,
                    };
                    let _ = tcp.set_nodelay(true);
                    let permit = match semaphore.clone().try_acquire_owned() {
                        Ok(p) => p,
                        Err(_) => {
                            drop(tcp);
                            continue;
                        }
                    };
                    let reg = registry.clone();
                    let op = opener.clone();
                    let mode = config.security_mode.clone();
                    let max_bytes = config.max_transfer_bytes;
                    let stop_tx = shutdown_for_clients.clone();
                    let remote_cb = on_remote_stop.clone();

                    tokio::spawn(async move {
                        let _permit = permit;
                        let _ = handle_server_connection(
                            tcp,
                            reg,
                            op,
                            mode,
                            timeouts,
                            max_bytes,
                            stop_tx,
                            remote_cb,
                        )
                        .await;
                    });
                }
            }
        }
        let _ = stopped_tx.send(true);
    });

    Ok(RunningServer {
        local_addr,
        shutdown_tx,
        stopped_rx,
        join_handle,
    })
}

#[allow(clippy::too_many_arguments)]
async fn handle_server_connection<O: ShareStreamOpener>(
    tcp: TcpStream,
    registry: ShareRegistry,
    opener: Arc<O>,
    mode: SecurityMode,
    timeouts: TransportTimeouts,
    max_transfer_bytes: u64,
    shutdown_tx: watch::Sender<bool>,
    on_remote_stop: Arc<dyn Fn() + Send + Sync>,
) -> Result<(), TransportError> {
    let (mut stream, _session): (EncryptedStream<TcpStream>, SessionInfo) =
        timeout(timeouts.handshake, server_handshake(tcp, &mode))
            .await
            .map_err(|_| TransportError::Timeout("server_handshake"))??;

    let req = timeout(timeouts.control_io, read_request(&mut stream))
        .await
        .map_err(|_| TransportError::Timeout("read_request"))??;

    let server_instance_id = registry
        .server_instance_id()
        .unwrap_or_else(|_| "srv-unknown".into());

    match req {
        Request::Ping => {
            let resp = Response::Pong { server_instance_id };
            timeout(timeouts.control_io, write_response(&mut stream, &resp))
                .await
                .map_err(|_| TransportError::Timeout("write_pong"))??;
        }
        Request::ListShares { after } => {
            let items = registry.list_after(after).unwrap_or_default();
            let resp = Response::Shares {
                server_instance_id,
                items,
            };
            timeout(timeouts.control_io, write_response(&mut stream, &resp))
                .await
                .map_err(|_| TransportError::Timeout("write_shares"))??;
        }
        Request::FetchShare { share_id } => {
            let found = registry.get(&share_id).ok().flatten();
            let Some(reg_share) = found else {
                let err_resp = Response::Error {
                    code: ErrorCode::NotFound,
                    message: format!("share '{share_id}' is no longer available"),
                };
                let _ = timeout(timeouts.control_io, write_response(&mut stream, &err_resp)).await;
                return Ok(());
            };

            if let Some(sz) = reg_share.item.size_bytes {
                if sz > max_transfer_bytes {
                    let err_resp = Response::Error {
                        code: ErrorCode::TransferTooLarge,
                        message: format!("share size {sz} exceeds server limit"),
                    };
                    let _ =
                        timeout(timeouts.control_io, write_response(&mut stream, &err_resp)).await;
                    return Ok(());
                }
            }

            let ready = Response::TransferReady {
                share_id: reg_share.item.id.clone(),
                kind: reg_share.item.kind,
                size_bytes: reg_share.item.size_bytes,
                mime_type: reg_share.item.mime_type.clone(),
                display_name: reg_share.item.display_name.clone(),
            };

            let mut source_reader = match opener.open_share(reg_share).await {
                Ok(r) => r,
                Err(msg) => {
                    let err_resp = Response::Error {
                        code: ErrorCode::Internal,
                        message: msg,
                    };
                    let _ =
                        timeout(timeouts.control_io, write_response(&mut stream, &err_resp)).await;
                    return Ok(());
                }
            };

            timeout(timeouts.control_io, write_response(&mut stream, &ready))
                .await
                .map_err(|_| TransportError::Timeout("write_transfer_ready"))??;

            timeout(
                timeouts.data_transfer,
                send_data_stream(&mut source_reader, &mut stream, max_transfer_bytes, None),
            )
            .await
            .map_err(|_| TransportError::Timeout("send_data_stream"))??;
        }
        Request::StopSharing => {
            let _ = timeout(
                timeouts.control_io,
                write_response(&mut stream, &Response::Stopped),
            )
            .await;
            let _ = stream.shutdown().await;
            let _ = shutdown_tx.send(true);
            on_remote_stop();
            return Ok(());
        }
    }

    let _ = stream.shutdown().await;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharesSnapshot {
    pub server_instance_id: String,
    pub items: Vec<SharedItem>,
    pub peer_authenticated: bool,
}

#[derive(Debug, Clone)]
pub struct ShareClient {
    transport: GrapheneOsLoopbackTransport,
    security_mode: SecurityMode,
    max_transfer_bytes: u64,
}

impl ShareClient {
    pub fn new(transport: GrapheneOsLoopbackTransport, security_mode: SecurityMode) -> Self {
        Self {
            transport,
            security_mode,
            max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
        }
    }

    pub fn with_max_transfer_bytes(mut self, max_bytes: u64) -> Self {
        self.max_transfer_bytes = max_bytes;
        self
    }

    async fn connect_authenticated(
        &self,
    ) -> Result<(EncryptedStream<TcpStream>, SessionInfo), TransportError> {
        self.transport.is_available()?;
        let timeouts = self.transport.timeouts();
        let addr = self.transport.socket_addr();

        let tcp = timeout(timeouts.connect, TcpStream::connect(addr))
            .await
            .map_err(|_| TransportError::Timeout("tcp_connect"))?
            .map_err(|e| TransportError::Connection(e.to_string()))?;
        let _ = tcp.set_nodelay(true);

        let (enc, info) = timeout(
            timeouts.handshake,
            client_handshake(tcp, &self.security_mode),
        )
        .await
        .map_err(|_| TransportError::Timeout("client_handshake"))??;

        Ok((enc, info))
    }

    pub async fn ping(&self) -> Result<String, TransportError> {
        let timeouts = self.transport.timeouts();
        let (mut stream, _) = self.connect_authenticated().await?;
        timeout(
            timeouts.control_io,
            write_request(&mut stream, &Request::Ping),
        )
        .await
        .map_err(|_| TransportError::Timeout("write_ping"))??;

        let resp = timeout(timeouts.control_io, read_response(&mut stream))
            .await
            .map_err(|_| TransportError::Timeout("read_pong"))??;
        let _ = stream.shutdown().await;

        match resp {
            Response::Pong { server_instance_id } => Ok(server_instance_id),
            Response::Error { code, message } => Err(TransportError::Remote { code, message }),
            other => Err(TransportError::Connection(format!(
                "unexpected response to Ping: {other:?}"
            ))),
        }
    }

    pub async fn list_shares(&self, after: Option<u64>) -> Result<SharesSnapshot, TransportError> {
        let timeouts = self.transport.timeouts();
        let (mut stream, info) = self.connect_authenticated().await?;
        timeout(
            timeouts.control_io,
            write_request(&mut stream, &Request::ListShares { after }),
        )
        .await
        .map_err(|_| TransportError::Timeout("write_list_shares"))??;

        let resp = timeout(timeouts.control_io, read_response(&mut stream))
            .await
            .map_err(|_| TransportError::Timeout("read_shares"))??;
        let _ = stream.shutdown().await;

        match resp {
            Response::Shares {
                server_instance_id,
                items,
            } => Ok(SharesSnapshot {
                server_instance_id,
                items,
                peer_authenticated: info.peer_authenticated,
            }),
            Response::Error { code, message } => Err(TransportError::Remote { code, message }),
            other => Err(TransportError::Connection(format!(
                "unexpected response to ListShares: {other:?}"
            ))),
        }
    }

    pub async fn fetch_text(&self, share_id: &str) -> Result<String, TransportError> {
        let timeouts = self.transport.timeouts();
        let (mut stream, _) = self.connect_authenticated().await?;
        timeout(
            timeouts.control_io,
            write_request(
                &mut stream,
                &Request::FetchShare {
                    share_id: share_id.to_string(),
                },
            ),
        )
        .await
        .map_err(|_| TransportError::Timeout("write_fetch_text"))??;

        let resp = timeout(timeouts.control_io, read_response(&mut stream))
            .await
            .map_err(|_| TransportError::Timeout("read_transfer_ready"))??;

        match resp {
            Response::TransferReady {
                kind: ShareKind::Text,
                size_bytes,
                ..
            } => {
                let mut buf = Vec::new();
                timeout(
                    timeouts.control_io,
                    receive_data_stream(
                        &mut stream,
                        &mut buf,
                        size_bytes,
                        MAX_TEXT_SHARE_BYTES as u64,
                        None,
                        |_, _| {},
                    ),
                )
                .await
                .map_err(|_| TransportError::Timeout("receive_text_stream"))??;
                let _ = stream.shutdown().await;
                String::from_utf8(buf).map_err(|_| TransportError::InvalidUtf8Text)
            }
            Response::TransferReady {
                kind: ShareKind::File,
                ..
            } => Err(TransportError::Connection(
                "expected Text share but remote served File".into(),
            )),
            Response::Error { code, message } => Err(TransportError::Remote { code, message }),
            other => Err(TransportError::Connection(format!(
                "unexpected response to FetchShare(text): {other:?}"
            ))),
        }
    }

    /// Streams a shared file into `dest_writer` (for example a detached Android `MediaStore.Downloads`
    /// pending file descriptor wrapped in `tokio::fs::File`), verifying size and SHA-256 before returning.
    pub async fn fetch_file_to_writer<W, F>(
        &self,
        share_id: &str,
        dest_writer: &mut W,
        cancel: Option<&AtomicBool>,
        on_progress: F,
    ) -> Result<(Option<String>, Option<String>, TransferSummary), TransportError>
    where
        W: AsyncWrite + Unpin,
        F: FnMut(u64, Option<u64>),
    {
        let timeouts = self.transport.timeouts();
        let (mut stream, _) = self.connect_authenticated().await?;
        timeout(
            timeouts.control_io,
            write_request(
                &mut stream,
                &Request::FetchShare {
                    share_id: share_id.to_string(),
                },
            ),
        )
        .await
        .map_err(|_| TransportError::Timeout("write_fetch_file"))??;

        let resp = timeout(timeouts.control_io, read_response(&mut stream))
            .await
            .map_err(|_| TransportError::Timeout("read_transfer_ready"))??;

        match resp {
            Response::TransferReady {
                size_bytes,
                display_name,
                mime_type,
                ..
            } => {
                let summary = timeout(
                    timeouts.data_transfer,
                    receive_data_stream(
                        &mut stream,
                        dest_writer,
                        size_bytes,
                        self.max_transfer_bytes,
                        cancel,
                        on_progress,
                    ),
                )
                .await
                .map_err(|_| TransportError::Timeout("receive_file_stream"))??;
                let _ = stream.shutdown().await;
                Ok((display_name, mime_type, summary))
            }
            Response::Error { code, message } => Err(TransportError::Remote { code, message }),
            other => Err(TransportError::Connection(format!(
                "unexpected response to FetchShare(file): {other:?}"
            ))),
        }
    }

    /// Streams a shared file atomically into `dest_dir` via a sibling `.part` temporary file,
    /// committing the rename only after SHA-256 verification succeeds.
    pub async fn fetch_file_to_dir<F>(
        &self,
        share_id: &str,
        dest_dir: &Path,
        fallback_name: &str,
        cancel: Option<&AtomicBool>,
        on_progress: F,
    ) -> Result<(PathBuf, TransferSummary), TransportError>
    where
        F: FnMut(u64, Option<u64>),
    {
        let timeouts = self.transport.timeouts();
        let (mut stream, _) = self.connect_authenticated().await?;
        timeout(
            timeouts.control_io,
            write_request(
                &mut stream,
                &Request::FetchShare {
                    share_id: share_id.to_string(),
                },
            ),
        )
        .await
        .map_err(|_| TransportError::Timeout("write_fetch_file"))??;

        let resp = timeout(timeouts.control_io, read_response(&mut stream))
            .await
            .map_err(|_| TransportError::Timeout("read_transfer_ready"))??;

        match resp {
            Response::TransferReady {
                size_bytes,
                display_name,
                ..
            } => {
                let raw_name = display_name.as_deref().unwrap_or(fallback_name);
                let res = timeout(
                    timeouts.data_transfer,
                    atomic_receive_to_path(
                        &mut stream,
                        dest_dir,
                        raw_name,
                        size_bytes,
                        self.max_transfer_bytes,
                        cancel,
                        on_progress,
                    ),
                )
                .await
                .map_err(|_| TransportError::Timeout("atomic_receive_to_path"))??;
                let _ = stream.shutdown().await;
                Ok(res)
            }
            Response::Error { code, message } => Err(TransportError::Remote { code, message }),
            other => Err(TransportError::Connection(format!(
                "unexpected response to FetchShare(dir): {other:?}"
            ))),
        }
    }

    pub async fn stop_remote_server(&self) -> Result<(), TransportError> {
        let timeouts = self.transport.timeouts();
        let (mut stream, _) = self.connect_authenticated().await?;
        timeout(
            timeouts.control_io,
            write_request(&mut stream, &Request::StopSharing),
        )
        .await
        .map_err(|_| TransportError::Timeout("write_stop_sharing"))??;

        let resp = timeout(timeouts.control_io, read_response(&mut stream))
            .await
            .map_err(|_| TransportError::Timeout("read_stopped"))??;
        let _ = stream.shutdown().await;

        match resp {
            Response::Stopped => Ok(()),
            Response::Error { code, message } => Err(TransportError::Remote { code, message }),
            other => Err(TransportError::Connection(format!(
                "unexpected response to StopSharing: {other:?}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ips_crypto::{KdfParams, KeyMaterial};
    use std::sync::atomic::Ordering;

    const FAST_KDF: KdfParams = KdfParams {
        m_cost_kib: 8_192,
        t_cost: 1,
        p_cost: 1,
    };

    fn test_psk(pw: &str) -> SecurityMode {
        SecurityMode::Authenticated(Arc::new(
            KeyMaterial::derive_pairing_psk(pw, FAST_KDF).unwrap(),
        ))
    }

    #[test]
    fn grapheneos_readiness_evaluates_network_and_android17_permissions() {
        let missing_net = PlatformTransportStatus {
            package_name: "digital.ventral.ips.rust".into(),
            user_id: 10,
            sdk_int: 37,
            has_internet_permission: false,
            socket_probe_ok: false,
            has_notifications_permission: true,
            has_interact_across_users: true,
        };
        assert!(matches!(
            evaluate_grapheneos_readiness(&missing_net),
            TransportReadiness::BlockedMissingNetworkPermission { .. }
        ));

        let missing_cross_user = PlatformTransportStatus {
            has_internet_permission: true,
            socket_probe_ok: true,
            has_interact_across_users: false,
            ..missing_net.clone()
        };
        match evaluate_grapheneos_readiness(&missing_cross_user) {
            TransportReadiness::BlockedMissingInteractAcrossUsers {
                adb_grant_command, ..
            } => {
                assert!(adb_grant_command.contains("--user 10 digital.ventral.ips.rust"));
            }
            other => panic!("expected BlockedMissingInteractAcrossUsers, got {other:?}"),
        }

        let ready = PlatformTransportStatus {
            has_internet_permission: true,
            socket_probe_ok: true,
            has_interact_across_users: true,
            ..missing_net
        };
        assert_eq!(
            evaluate_grapheneos_readiness(&ready),
            TransportReadiness::Ready { warning: None }
        );
    }

    #[tokio::test]
    async fn authenticated_end_to_end_text_zero_byte_and_large_file_sharing() {
        let src_dir = tempfile::tempdir().unwrap();
        let dst_dir = tempfile::tempdir().unwrap();

        let empty_file = src_dir.path().join("empty.txt");
        tokio::fs::write(&empty_file, b"").await.unwrap();

        let big_payload: Vec<u8> = (0..(512 * 1024 + 137)).map(|i| (i % 251) as u8).collect();
        let big_file = src_dir.path().join("archive.bin");
        tokio::fs::write(&big_file, &big_payload).await.unwrap();

        let registry = ShareRegistry::new();
        let txt_item = registry
            .add_text(
                "https://grapheneos.org/features#improved-user-profiles".into(),
                100,
            )
            .unwrap();
        let empty_item = registry
            .add_file(
                ShareSource::FilePath(empty_file),
                "empty.txt",
                Some("text/plain".into()),
                Some(0),
                101,
            )
            .unwrap();
        let big_item = registry
            .add_file(
                ShareSource::FilePath(big_file),
                "../../archive.bin",
                Some("application/octet-stream".into()),
                Some(big_payload.len() as u64),
                102,
            )
            .unwrap();

        let mode = test_psk("grapheneos-profile-secret-2026");
        let bind_probe = GrapheneOsLoopbackTransport::new(0); // ephemeral port
        let server = start_loopback_server(
            &bind_probe,
            registry.clone(),
            Arc::new(DefaultShareOpener),
            ServerConfig {
                security_mode: mode.clone(),
                max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
                preempt_existing: false,
            },
            || {},
        )
        .await
        .unwrap();

        let port = server.local_addr().port();
        let client_transport = GrapheneOsLoopbackTransport::new(port);
        let client = ShareClient::new(client_transport.clone(), mode);

        // 1. List shares
        let snap = client.list_shares(None).await.unwrap();
        assert!(snap.peer_authenticated);
        assert_eq!(snap.items.len(), 3);

        // 2. Fetch text share
        let fetched_text = client.fetch_text(&txt_item.id).await.unwrap();
        assert_eq!(
            fetched_text,
            "https://grapheneos.org/features#improved-user-profiles"
        );

        // 3. Fetch 0-byte file
        let (empty_dest, empty_sum) = client
            .fetch_file_to_dir(&empty_item.id, dst_dir.path(), "fallback", None, |_, _| {})
            .await
            .unwrap();
        assert_eq!(empty_sum.bytes_transferred, 0);
        assert_eq!(tokio::fs::read(&empty_dest).await.unwrap(), b"");

        // 4. Fetch 512+ KiB binary file with progress callback
        let mut progress_calls = 0usize;
        let (big_dest, big_sum) = client
            .fetch_file_to_dir(&big_item.id, dst_dir.path(), "fallback", None, |_, _| {
                progress_calls += 1;
            })
            .await
            .unwrap();
        assert!(progress_calls > 0);
        assert_eq!(
            big_dest.file_name().unwrap().to_str().unwrap(),
            "archive.bin"
        );
        assert_eq!(big_sum.bytes_transferred, big_payload.len() as u64);
        assert_eq!(tokio::fs::read(&big_dest).await.unwrap(), big_payload);

        // 5. Wrong-password attacker cannot list shares or stop server!
        let bad_client = ShareClient::new(client_transport, test_psk("attacker-wrong-password"));
        assert!(matches!(
            bad_client.list_shares(None).await,
            Err(TransportError::Crypto(CryptoError::AuthenticationFailed))
        ));
        assert!(bad_client.stop_remote_server().await.is_err());
        assert!(!server.is_stopped());

        // 6. Authenticated remote stop shuts down server cleanly
        client.stop_remote_server().await.unwrap();
        server.shutdown_and_join().await;
    }

    #[tokio::test]
    async fn authenticated_server_preempts_previous_profile_server_on_same_port() {
        let mode = test_psk("same-shared-password");
        let reg1 = ShareRegistry::new();
        reg1.add_text("from profile 1".into(), 10).unwrap();

        let remote_stop_called = Arc::new(AtomicBool::new(false));
        let stop_flag = remote_stop_called.clone();

        let mut server1 = start_loopback_server(
            &GrapheneOsLoopbackTransport::new(0),
            reg1,
            Arc::new(DefaultShareOpener),
            ServerConfig {
                security_mode: mode.clone(),
                max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
                preempt_existing: false,
            },
            move || {
                stop_flag.store(true, Ordering::SeqCst);
            },
        )
        .await
        .unwrap();

        let port = server1.local_addr().port();
        let same_port_transport = GrapheneOsLoopbackTransport::new(port);

        // Profile 2 starts on the same port with `preempt_existing = true`
        let reg2 = ShareRegistry::new();
        let item2 = reg2.add_text("from profile 2".into(), 20).unwrap();
        let server2 = start_loopback_server(
            &same_port_transport,
            reg2,
            Arc::new(DefaultShareOpener),
            ServerConfig {
                security_mode: mode.clone(),
                max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
                preempt_existing: true,
            },
            || {},
        )
        .await
        .unwrap();

        server1.wait_stopped().await;
        assert!(remote_stop_called.load(Ordering::SeqCst));

        // Client now sees Profile 2's share on `port`!
        let client = ShareClient::new(same_port_transport, mode);
        let text = client.fetch_text(&item2.id).await.unwrap();
        assert_eq!(text, "from profile 2");

        server2.shutdown_and_join().await;
    }

    #[tokio::test]
    async fn preemption_surfaces_crypto_mismatch_when_other_profile_uses_different_password() {
        let mode1 = test_psk("profile-1-password");
        let mode2 = test_psk("profile-2-different-password");

        let reg1 = ShareRegistry::new();
        reg1.add_text("from profile 1".into(), 10).unwrap();

        let server1 = start_loopback_server(
            &GrapheneOsLoopbackTransport::new(0),
            reg1,
            Arc::new(DefaultShareOpener),
            ServerConfig {
                security_mode: mode1,
                max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
                preempt_existing: false,
            },
            || {},
        )
        .await
        .unwrap();

        let port = server1.local_addr().port();
        let same_port_transport = GrapheneOsLoopbackTransport::new(port);

        let reg2 = ShareRegistry::new();
        reg2.add_text("from profile 2".into(), 20).unwrap();
        let err = match start_loopback_server(
            &same_port_transport,
            reg2,
            Arc::new(DefaultShareOpener),
            ServerConfig {
                security_mode: mode2,
                max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
                preempt_existing: true,
            },
            || {},
        )
        .await
        {
            Ok(_) => panic!("preemption with wrong password must fail"),
            Err(e) => e,
        };
        assert!(matches!(
            err,
            TransportError::Crypto(CryptoError::AuthenticationFailed)
        ));
        assert!(!server1.is_stopped());

        server1.shutdown_and_join().await;
    }

    #[tokio::test]
    async fn unknown_size_vcard_and_concurrent_clients_over_authenticated_loopback() {
        let src_dir = tempfile::tempdir().unwrap();
        let dst_dir = tempfile::tempdir().unwrap();
        let vcf_path = src_dir.path().join("contact.vcf");
        let vcf_bytes = b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Pixel 10 Pro\r\nEND:VCARD\r\n";
        tokio::fs::write(&vcf_path, vcf_bytes).await.unwrap();

        let registry = ShareRegistry::new();
        let vcf_item = registry
            .add_file(
                ShareSource::FilePath(vcf_path),
                "../contact.vcf",
                Some("text/x-vcard".into()),
                None, // Unknown size upfront (Contacts provider behavior)
                500,
            )
            .unwrap();

        let mode = test_psk("concurrent-vcard-secret");
        let server = start_loopback_server(
            &GrapheneOsLoopbackTransport::new(0),
            registry,
            Arc::new(DefaultShareOpener),
            ServerConfig {
                security_mode: mode.clone(),
                max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
                preempt_existing: false,
            },
            || {},
        )
        .await
        .unwrap();

        let port = server.local_addr().port();
        let client = ShareClient::new(GrapheneOsLoopbackTransport::new(port), mode);

        // Fire 6 concurrent downloads against the bounded semaphore server
        let mut tasks = Vec::new();
        for i in 0..6 {
            let c = client.clone();
            let id = vcf_item.id.clone();
            let sub = dst_dir.path().join(format!("c{i}"));
            tokio::fs::create_dir_all(&sub).await.unwrap();
            tasks.push(tokio::spawn(async move {
                c.fetch_file_to_dir(&id, &sub, "fallback.vcf", None, |_, _| {})
                    .await
                    .unwrap()
            }));
        }

        for t in tasks {
            let (saved, sum) = t.await.unwrap();
            assert_eq!(sum.bytes_transferred, vcf_bytes.len() as u64);
            assert_eq!(tokio::fs::read(&saved).await.unwrap(), vcf_bytes);
        }

        server.shutdown_and_join().await;
    }

    #[test]
    fn user_mediated_encrypted_bundle_round_trip_and_tamper_rejection() {
        let bundle_tx = UserMediatedBundleTransport::with_kdf_params(FAST_KDF);
        assert_eq!(bundle_tx.kind(), TransportKind::UserMediated);
        assert!(bundle_tx.is_available().is_ok());

        let item = SharedItem {
            id: "bundle-01".into(),
            created_at_unix_ms: 12345,
            kind: ShareKind::File,
            display_name: Some("../../secret.pdf".into()),
            mime_type: Some("application/pdf".into()),
            size_bytes: None,
        };
        let raw = b"%PDF-1.7-ENCRYPTED-OFFLINE-BUNDLE".to_vec();

        let sealed = bundle_tx
            .export_bundle("offline-bundle-pass", item, raw.clone())
            .unwrap();

        // Wrong password rejected
        assert!(matches!(
            bundle_tx.import_bundle("wrong-bundle-pass", &sealed),
            Err(TransportError::Crypto(CryptoError::AuthenticationFailed))
        ));

        // Tampered ciphertext rejected
        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert!(matches!(
            bundle_tx.import_bundle("offline-bundle-pass", &tampered),
            Err(TransportError::Crypto(CryptoError::AuthenticationFailed))
        ));

        // Valid import sanitizes filename and verifies SHA-256 + byte length
        let (restored_item, restored_bytes) = bundle_tx
            .import_bundle("offline-bundle-pass", &sealed)
            .unwrap();
        assert_eq!(restored_item.display_name.as_deref(), Some("secret.pdf"));
        assert_eq!(restored_item.size_bytes, Some(raw.len() as u64));
        assert_eq!(restored_bytes, raw);
    }
}
