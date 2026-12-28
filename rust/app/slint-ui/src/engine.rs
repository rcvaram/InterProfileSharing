use ips_core::{
    group_received_shares, validate_password, AppConfig, ClientPollTracker, RegisteredShare,
    ServerLifecycleMonitor, ShareRegistry, ShareSource,
};
use ips_crypto::{KdfParams, KeyMaterial, SecurityMode};
use ips_protocol::{ShareKind, TransferSummary};
use ips_transport::{
    evaluate_grapheneos_readiness, BoxedAsyncRead, DefaultShareOpener, GrapheneOsLoopbackTransport,
    PlatformTransportStatus, RunningServer, ServerConfig, ShareClient, ShareStreamOpener,
    TransportReadiness,
};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedState {
    config: AppConfig,
    lifecycle_monitor: ServerLifecycleMonitor,
}

/// Structured notification instructions returned by Rust `poll_remote_shares` so the thin Android
/// host layer only renders `Notification`s without owning business/grouping logic.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotificationPlanItem {
    InterruptionWarning,
    SharedText {
        share_id: String,
        text: String,
        hide_in_notification: bool,
    },
    SharedFile {
        share_id: String,
        display_name: String,
        mime_type: String,
        size_bytes: Option<u64>,
    },
    SharedFileGroup {
        mime_type: String,
        files: Vec<GroupFileSpec>,
        total_size_bytes: u64,
    },
    RemoteShutdownPrompt,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GroupFileSpec {
    pub share_id: String,
    pub display_name: String,
    pub mime_type: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiSnapshot {
    pub readiness_level: &'static str,
    pub readiness_title: String,
    pub readiness_detail: String,
    pub adb_grant_command: String,
    pub transport_enabled: bool,
    pub profile_info_text: String,
    pub server_running: bool,
    pub server_summary: String,
    pub remote_server_active: bool,
    pub encryption_enabled: bool,
    pub password_configured: bool,
    pub hide_clipboard: bool,
    pub port: u16,
}

/// Host OS callbacks implemented by Android JNI in production and by a mock/desktop adapter in tests.
pub trait PlatformCallbacks: Send + Sync + 'static {
    fn query_transport_status(&self) -> PlatformTransportStatus;
    fn load_wrapped_master_key(&self) -> Result<Option<[u8; 32]>, String>;
    fn store_wrapped_master_key(&self, key: &[u8; 32]) -> Result<(), String>;
    fn open_platform_uri_read_fd(&self, uri: &str) -> Result<i32, String>;
    fn request_pick_files(&self) -> Result<String, String>;
    fn request_share_clipboard(&self) -> Result<String, String>;
    fn copy_text_to_clipboard(&self, label: &str, text: &str) -> Result<(), String>;
    fn ensure_foreground_server_service(&self, summary: &str);
    fn stop_foreground_server_service(&self);
    fn clear_active_notifications(&self);
    fn has_active_notifications(&self) -> bool;
    fn post_notifications(&self, items: &[NotificationPlanItem]);
}

/// No-op desktop callback implementation allowing `cargo run` and `cargo test` on Linux hosts.
pub struct DesktopPlatformCallbacks {
    key: Mutex<Option<[u8; 32]>>,
}

impl Default for DesktopPlatformCallbacks {
    fn default() -> Self {
        Self {
            key: Mutex::new(None),
        }
    }
}

impl PlatformCallbacks for DesktopPlatformCallbacks {
    fn query_transport_status(&self) -> PlatformTransportStatus {
        PlatformTransportStatus {
            package_name: "digital.ventral.ips.rust".into(),
            user_id: 0,
            sdk_int: 37,
            has_internet_permission: true,
            socket_probe_ok: true,
            has_notifications_permission: true,
            has_interact_across_users: true,
        }
    }

    fn load_wrapped_master_key(&self) -> Result<Option<[u8; 32]>, String> {
        Ok(*self.key.lock().map_err(|_| "lock poisoned")?)
    }

    fn store_wrapped_master_key(&self, key: &[u8; 32]) -> Result<(), String> {
        *self.key.lock().map_err(|_| "lock poisoned")? = Some(*key);
        Ok(())
    }

    fn open_platform_uri_read_fd(&self, uri: &str) -> Result<i32, String> {
        Err(format!(
            "Android content URI not available on desktop: {uri}"
        ))
    }

    fn request_pick_files(&self) -> Result<String, String> {
        Err("Android document picker is only available on Android.".into())
    }
    fn request_share_clipboard(&self) -> Result<String, String> {
        Err("Android clipboard bridge is only available on Android.".into())
    }
    fn copy_text_to_clipboard(&self, _label: &str, _text: &str) -> Result<(), String> {
        Ok(())
    }
    fn ensure_foreground_server_service(&self, _summary: &str) {}
    fn stop_foreground_server_service(&self) {}
    fn clear_active_notifications(&self) {}
    fn has_active_notifications(&self) -> bool {
        false
    }
    fn post_notifications(&self, _items: &[NotificationPlanItem]) {}
}

struct BridgeShareOpener {
    callbacks: Arc<dyn PlatformCallbacks>,
}

impl ShareStreamOpener for BridgeShareOpener {
    fn open_share(
        &self,
        share: RegisteredShare,
    ) -> Pin<Box<dyn Future<Output = Result<BoxedAsyncRead, String>> + Send>> {
        let cb = self.callbacks.clone();
        Box::pin(async move {
            match &share.source {
                ShareSource::PlatformUri(uri) => {
                    let raw_fd = cb.open_platform_uri_read_fd(uri)?;
                    if raw_fd < 0 {
                        return Err(format!("invalid file descriptor for URI {uri}"));
                    }
                    #[cfg(unix)]
                    {
                        use std::os::fd::{FromRawFd, OwnedFd};
                        // SAFETY: `open_platform_uri_read_fd` returns a freshly detached `ParcelFileDescriptor`
                        // (`detachFd()`) transferring exclusive ownership of the open descriptor to Rust.
                        let owned = unsafe { OwnedFd::from_raw_fd(raw_fd) };
                        let std_file = std::fs::File::from(owned);
                        let async_file = tokio::fs::File::from_std(std_file);
                        let boxed: BoxedAsyncRead = Box::pin(async_file);
                        Ok(boxed)
                    }
                    #[cfg(not(unix))]
                    {
                        let _ = raw_fd;
                        Err("detached raw FDs require a Unix/Android target".into())
                    }
                }
                _ => DefaultShareOpener.open_share(share).await,
            }
        })
    }
}

const MAX_PRESTAGE_FILE_BYTES: u64 = 300 * 1024 * 1024;
const RECEIVED_CACHE_TTL_SECS: u64 = 6 * 60 * 60;

fn humanize_transport_error(raw: &str) -> String {
    if raw.contains("timed out (client_handshake)") {
        "Sending profile is paused in the background by Android — briefly open ProfileBridge in the sending profile to wake it, then try again.".into()
    } else {
        raw.to_string()
    }
}

pub struct AppEngine {
    runtime: tokio::runtime::Runtime,
    state_file: PathBuf,
    received_cache_dir: PathBuf,
    state: Mutex<PersistedState>,
    master_key: Mutex<Option<Arc<KeyMaterial>>>,
    registry: ShareRegistry,
    running_server: Mutex<Option<RunningServer>>,
    remote_server_active: Mutex<bool>,
    poll_tracker: Mutex<ClientPollTracker>,
    callbacks: Arc<dyn PlatformCallbacks>,
    kdf_params: KdfParams,
    ui_refresh_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    ui_banner_hook: Mutex<Option<BannerHook>>,
}

type BannerHook = Arc<dyn Fn(String) + Send + Sync>;

impl AppEngine {
    pub fn new(
        storage_dir: PathBuf,
        callbacks: Arc<dyn PlatformCallbacks>,
        kdf_params: KdfParams,
    ) -> Result<Arc<Self>, String> {
        std::fs::create_dir_all(&storage_dir)
            .map_err(|e| format!("failed to create storage_dir: {e}"))?;
        let state_file = storage_dir.join("ips_state_v1.json");
        let received_cache_dir = storage_dir.join("received_staging");
        prune_stale_received_cache(&received_cache_dir);
        let mut persisted: PersistedState = std::fs::read(&state_file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();

        let loaded_key = callbacks
            .load_wrapped_master_key()
            .ok()
            .flatten()
            .map(|bytes| Arc::new(KeyMaterial::from_bytes(bytes)));

        if loaded_key.is_none() && persisted.config.encryption_enabled {
            persisted.config.encryption_enabled = false;
        }

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| format!("failed to start Tokio runtime: {e}"))?;

        Ok(Arc::new(Self {
            runtime,
            state_file,
            received_cache_dir,
            state: Mutex::new(persisted),
            master_key: Mutex::new(loaded_key),
            registry: ShareRegistry::new(),
            running_server: Mutex::new(None),
            remote_server_active: Mutex::new(false),
            poll_tracker: Mutex::new(ClientPollTracker::default()),
            callbacks,
            kdf_params,
            ui_refresh_hook: Mutex::new(None),
            ui_banner_hook: Mutex::new(None),
        }))
    }

    pub fn set_ui_refresh_hook(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut guard) = self.ui_refresh_hook.lock() {
            *guard = Some(hook);
        }
    }

    pub fn notify_ui_refresh(&self) {
        let hook = self.ui_refresh_hook.lock().ok().and_then(|g| g.clone());
        if let Some(h) = hook {
            h();
        }
    }

    pub fn set_ui_banner_hook(&self, hook: Arc<dyn Fn(String) + Send + Sync>) {
        if let Ok(mut guard) = self.ui_banner_hook.lock() {
            *guard = Some(hook);
        }
    }

    pub fn notify_ui_banner(&self, message: impl Into<String>) {
        let msg = message.into();
        let hook = self.ui_banner_hook.lock().ok().and_then(|g| g.clone());
        if let Some(h) = hook {
            h(msg);
        } else {
            self.notify_ui_refresh();
        }
    }

    pub fn callbacks(&self) -> &Arc<dyn PlatformCallbacks> {
        &self.callbacks
    }

    pub fn runtime_handle(&self) -> tokio::runtime::Handle {
        self.runtime.handle().clone()
    }

    pub fn is_server_running(&self) -> bool {
        if let Ok(mut guard) = self.running_server.lock() {
            if let Some(srv) = guard.as_ref() {
                if srv.is_stopped() {
                    *guard = None;
                    return false;
                }
                return true;
            }
        }
        false
    }

    pub fn snapshot(&self) -> UiSnapshot {
        let status = self.callbacks.query_transport_status();
        let readiness = evaluate_grapheneos_readiness(&status);
        let cfg = self
            .state
            .lock()
            .map(|s| s.config.clone())
            .unwrap_or_default();
        let has_key = self.master_key.lock().map(|k| k.is_some()).unwrap_or(false);
        let server_running = self.is_server_running();
        let server_summary = if server_running {
            self.registry
                .server_notification_summary(cfg.hide_clipboard_in_notifications)
                .unwrap_or_else(|_| "Sharing active".into())
        } else {
            "Not currently sharing".into()
        };
        let remote_active = self
            .remote_server_active
            .lock()
            .map(|r| *r)
            .unwrap_or(false);

        let (
            readiness_level,
            readiness_title,
            readiness_detail,
            adb_grant_command,
            transport_enabled,
        ) = match readiness {
            TransportReadiness::Ready { warning: None } => (
                "ready",
                "GrapheneOS Loopback Ready".to_string(),
                format!(
                    "127.0.0.1:{} • Offline cross-profile transport active",
                    cfg.port
                ),
                String::new(),
                true,
            ),
            TransportReadiness::Ready {
                warning: Some(warn),
            } => (
                "warning",
                "GrapheneOS Loopback Ready (Notifications Disabled)".to_string(),
                warn,
                String::new(),
                true,
            ),
            TransportReadiness::BlockedMissingNetworkPermission { guidance } => (
                "blocked",
                "Missing GrapheneOS Network Permission".to_string(),
                guidance,
                String::new(),
                false,
            ),
            TransportReadiness::BlockedMissingInteractAcrossUsers {
                adb_grant_command,
                guidance,
            } => (
                "blocked",
                "Cross-Profile Loopback Permission Required".to_string(),
                guidance,
                adb_grant_command,
                false,
            ),
        };

        let profile_info_text = format!(
            "Profile User ID: {} • Android SDK: {} • Network: {} • Cross-User: {} • Notifications: {}",
            status.user_id,
            status.sdk_int,
            if status.has_internet_permission && status.socket_probe_ok {
                "Granted"
            } else {
                "Denied"
            },
            if status.sdk_int < 37 || status.has_interact_across_users {
                "Granted"
            } else {
                "Missing (ADB required)"
            },
            if status.has_notifications_permission {
                "Granted"
            } else {
                "Missing"
            }
        );

        UiSnapshot {
            readiness_level,
            readiness_title,
            readiness_detail,
            adb_grant_command,
            transport_enabled,
            profile_info_text,
            server_running,
            server_summary,
            remote_server_active: remote_active,
            encryption_enabled: cfg.encryption_enabled,
            password_configured: has_key,
            hide_clipboard: cfg.hide_clipboard_in_notifications,
            port: cfg.port,
        }
    }

    fn current_security_mode(&self) -> Result<SecurityMode, String> {
        let enc_on = self
            .state
            .lock()
            .map_err(|_| "state lock poisoned")?
            .config
            .encryption_enabled;
        if !enc_on {
            return Ok(SecurityMode::Unauthenticated);
        }
        let key = self
            .master_key
            .lock()
            .map_err(|_| "key lock poisoned")?
            .clone()
            .ok_or_else(|| "encryption enabled without configured master key".to_string())?;
        Ok(SecurityMode::Authenticated(key))
    }

    fn current_transport(&self) -> GrapheneOsLoopbackTransport {
        let port = self
            .state
            .lock()
            .map(|s| s.config.port)
            .unwrap_or(ips_core::DEFAULT_PORT);
        let status = self.callbacks.query_transport_status();
        GrapheneOsLoopbackTransport::new(port).with_platform_status(status)
    }

    fn persist_state(&self) {
        let Ok(guard) = self.state.lock() else {
            return;
        };
        let Ok(bytes) = serde_json::to_vec_pretty(&*guard) else {
            return;
        };
        drop(guard);
        let tmp = self.state_file.with_extension("json.tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &self.state_file);
        }
    }

    pub fn share_text(self: &Arc<Self>, text: String) -> Result<String, String> {
        self.registry
            .add_text(text, now_unix_ms())
            .map_err(|e| e.to_string())?;
        self.ensure_server_running_and_update_notification()
    }

    pub fn share_platform_uri(
        self: &Arc<Self>,
        uri: String,
        display_name: String,
        mime_type: Option<String>,
        size_bytes: Option<u64>,
    ) -> Result<String, String> {
        self.registry
            .add_file(
                ShareSource::PlatformUri(uri),
                &display_name,
                mime_type,
                size_bytes,
                now_unix_ms(),
            )
            .map_err(|e| e.to_string())?;
        self.ensure_server_running_and_update_notification()
    }

    pub fn share_local_file_path(
        self: &Arc<Self>,
        path: PathBuf,
        display_name: String,
        mime_type: Option<String>,
    ) -> Result<String, String> {
        let size = std::fs::metadata(&path).ok().map(|m| m.len());
        self.registry
            .add_file(
                ShareSource::FilePath(path),
                &display_name,
                mime_type,
                size,
                now_unix_ms(),
            )
            .map_err(|e| e.to_string())?;
        self.ensure_server_running_and_update_notification()
    }

    fn ensure_server_running_and_update_notification(self: &Arc<Self>) -> Result<String, String> {
        let (hide_clip, max_bytes) = {
            let s = self.state.lock().map_err(|_| "state lock poisoned")?;
            (
                s.config.hide_clipboard_in_notifications,
                s.config.max_transfer_bytes,
            )
        };

        if !self.is_server_running() {
            // Upstream UX parity: clear stale client notifications and transient receive cache when starting local sharing.
            self.callbacks.clear_active_notifications();
            self.clear_received_cache();
            let transport = self.current_transport();
            let mode = self.current_security_mode()?;
            let opener = Arc::new(BridgeShareOpener {
                callbacks: self.callbacks.clone(),
            });
            let engine_weak = Arc::downgrade(self);

            let srv = match self.runtime.block_on(ips_transport::start_loopback_server(
                &transport,
                self.registry.clone(),
                opener,
                ServerConfig {
                    security_mode: mode,
                    max_transfer_bytes: max_bytes,
                    preempt_existing: true,
                },
                move || {
                    if let Some(eng) = engine_weak.upgrade() {
                        let _ = eng.registry.clear();
                        if let Ok(mut st) = eng.state.lock() {
                            st.lifecycle_monitor.record_clean_stop();
                        }
                        eng.persist_state();
                        eng.callbacks.stop_foreground_server_service();
                        eng.notify_ui_refresh();
                    }
                },
            )) {
                Ok(s) => s,
                Err(e) => {
                    // Roll back staged registry entries & wipe platform share_staging on failed bind/permission check.
                    let _ = self.registry.clear();
                    self.callbacks.stop_foreground_server_service();
                    self.notify_ui_refresh();
                    return Err(e.to_string());
                }
            };

            if let Ok(mut guard) = self.running_server.lock() {
                *guard = Some(srv);
            }
            if let Ok(mut st) = self.state.lock() {
                st.lifecycle_monitor.record_started(now_unix_ms());
            }
            self.persist_state();
        }

        let summary = self
            .registry
            .server_notification_summary(hide_clip)
            .map_err(|e| e.to_string())?;
        self.callbacks.ensure_foreground_server_service(&summary);
        self.notify_ui_refresh();
        Ok(summary)
    }

    pub fn stop_local_server(&self) {
        let existing = self.running_server.lock().ok().and_then(|mut g| g.take());
        if let Some(srv) = existing {
            self.runtime.block_on(srv.shutdown_and_join());
        }
        let _ = self.registry.clear();
        if let Ok(mut st) = self.state.lock() {
            st.lifecycle_monitor.record_clean_stop();
        }
        self.persist_state();
        self.callbacks.stop_foreground_server_service();
        self.notify_ui_refresh();
    }

    pub fn set_sharing_password(self: &Arc<Self>, password: &str) -> Result<(), String> {
        validate_password(password).map_err(|e| e.to_string())?;
        let derived = KeyMaterial::derive_pairing_psk(password, self.kdf_params)
            .map_err(|e| e.to_string())?;
        self.callbacks
            .store_wrapped_master_key(derived.as_bytes())?;

        if let Ok(mut k) = self.master_key.lock() {
            *k = Some(Arc::new(derived));
        }
        if let Ok(mut st) = self.state.lock() {
            let _ = st.config.set_encryption_enabled(true, true);
        }
        self.persist_state();
        if let Ok(mut pt) = self.poll_tracker.lock() {
            pt.reset();
        }
        self.clear_received_cache();
        if self.is_server_running() {
            self.stop_local_server();
        }
        self.notify_ui_refresh();
        Ok(())
    }

    pub fn set_encryption_enabled(&self, enabled: bool) -> Result<(), String> {
        let has_key = self.master_key.lock().map(|k| k.is_some()).unwrap_or(false);
        {
            let mut st = self.state.lock().map_err(|_| "state lock poisoned")?;
            st.config
                .set_encryption_enabled(enabled, has_key)
                .map_err(|e| e.to_string())?;
        }
        self.persist_state();
        if let Ok(mut pt) = self.poll_tracker.lock() {
            pt.reset();
        }
        self.clear_received_cache();
        if self.is_server_running() {
            self.stop_local_server();
        }
        self.notify_ui_refresh();
        Ok(())
    }

    pub fn set_hide_clipboard(&self, hide: bool) {
        if let Ok(mut st) = self.state.lock() {
            st.config.hide_clipboard_in_notifications = hide;
        }
        self.persist_state();
        if self.is_server_running() {
            if let Ok(summary) = self.registry.server_notification_summary(hide) {
                self.callbacks.ensure_foreground_server_service(&summary);
            }
        }
        self.notify_ui_refresh();
    }

    pub fn update_port(&self, port_str: &str) -> Result<u16, String> {
        let parsed: u32 = port_str
            .trim()
            .parse()
            .map_err(|_| "Port must be a number between 1024 and 65535.".to_string())?;
        let changed = {
            let mut st = self.state.lock().map_err(|_| "state lock poisoned")?;
            st.config.set_port(parsed).map_err(|e| e.to_string())?
        };
        self.persist_state();
        if changed {
            self.callbacks.clear_active_notifications();
            self.clear_received_cache();
            if let Ok(mut pt) = self.poll_tracker.lock() {
                pt.reset();
            }
            if self.is_server_running() {
                self.stop_local_server();
            }
        }
        self.notify_ui_refresh();
        Ok(parsed as u16)
    }

    fn clear_received_cache(&self) {
        if self.received_cache_dir.exists() {
            let _ = std::fs::remove_dir_all(&self.received_cache_dir);
        }
    }

    fn received_cache_paths(&self, share_id: &str) -> Option<(PathBuf, PathBuf, PathBuf)> {
        if share_id.is_empty() || share_id.len() > 128 {
            return None;
        }
        let hex_id = hex::encode(share_id.as_bytes());
        Some((
            self.received_cache_dir.join(format!("{hex_id}.ips-part")),
            self.received_cache_dir.join(format!("{hex_id}.verified")),
            self.received_cache_dir.join(format!("{hex_id}.sha256")),
        ))
    }

    /// Pre-downloads and SHA-256-verifies incoming file shares into app-private
    /// `noBackupFilesDir/received_staging/` during `poll_remote_shares` while the sending
    /// GrapheneOS profile is active and unfrozen, without touching public `Downloads` until
    /// the user explicitly taps **Add to Downloads** or **Download & Share…**.
    fn prestage_remote_file(&self, client: &ShareClient, share_id: &str, size_bytes: Option<u64>) {
        if size_bytes.is_some_and(|sz| sz > MAX_PRESTAGE_FILE_BYTES) {
            return;
        }
        let Some((part_path, verified_path, sha_path)) = self.received_cache_paths(share_id) else {
            return;
        };
        if verified_path.is_file() && sha_path.is_file() {
            return;
        }
        if std::fs::create_dir_all(&self.received_cache_dir).is_err() {
            return;
        }

        let res: Result<TransferSummary, String> = self.runtime.block_on(async {
            let mut file = tokio::fs::File::create(&part_path)
                .await
                .map_err(|e| e.to_string())?;
            let (_name, _mime, summary) = client
                .fetch_file_to_writer(share_id, &mut file, None, |_, _| {})
                .await
                .map_err(|e| e.to_string())?;
            file.sync_all().await.map_err(|e| e.to_string())?;
            Ok(summary)
        });

        match res {
            Ok(summary) => {
                if std::fs::write(&sha_path, summary.sha256_hex.as_bytes()).is_ok()
                    && std::fs::rename(&part_path, &verified_path).is_ok()
                {
                    return;
                }
                let _ = std::fs::remove_file(&part_path);
                let _ = std::fs::remove_file(&sha_path);
                let _ = std::fs::remove_file(&verified_path);
            }
            Err(_) => {
                let _ = std::fs::remove_file(&part_path);
            }
        }
    }

    /// Polls the remote profile's server, posts notifications via `PlatformCallbacks`,
    /// and returns a human-readable status message.
    pub fn poll_remote_shares(&self, force: bool) -> Result<String, String> {
        let now = now_unix_ms();
        let mut plan = Vec::new();

        // Check if our own server was unexpectedly killed by background profile limits.
        let server_running = self.is_server_running();
        let was_killed = {
            let mut st = self.state.lock().map_err(|_| "state lock poisoned")?;
            st.lifecycle_monitor
                .consume_unexpected_kill_warning(server_running, now)
        };
        if was_killed {
            self.persist_state();
            plan.push(NotificationPlanItem::InterruptionWarning);
        }

        if server_running {
            if !plan.is_empty() {
                self.callbacks.post_notifications(&plan);
            }
            return Ok("This profile is currently sharing items.".into());
        }

        let cursor = {
            let mut pt = self.poll_tracker.lock().map_err(|_| "poll lock poisoned")?;
            if !force && !pt.should_poll(now) {
                return Ok("Skipped poll (throttled).".into());
            }
            pt.current_cursor(None)
        };

        let max_bytes = self
            .state
            .lock()
            .map(|s| s.config.max_transfer_bytes)
            .unwrap_or(ips_protocol::DEFAULT_MAX_TRANSFER_BYTES);
        let transport = self.current_transport();
        let mode = self.current_security_mode()?;
        let client = ShareClient::new(transport, mode).with_max_transfer_bytes(max_bytes);

        let mut snapshot = match self.runtime.block_on(client.list_shares(cursor)) {
            Ok(s) => s,
            Err(ips_transport::TransportError::Connection(_))
            | Err(ips_transport::TransportError::Timeout("tcp_connect")) => {
                if let Ok(mut r) = self.remote_server_active.lock() {
                    *r = false;
                }
                if !plan.is_empty() {
                    self.callbacks.post_notifications(&plan);
                }
                self.notify_ui_refresh();
                return Ok("No active sharing session found in other profiles.".into());
            }
            Err(e) => {
                if !plan.is_empty() {
                    self.callbacks.post_notifications(&plan);
                }
                self.notify_ui_refresh();
                return Err(format!(
                    "Check failed: {}",
                    humanize_transport_error(&e.to_string())
                ));
            }
        };

        if let Ok(mut r) = self.remote_server_active.lock() {
            *r = true;
        }

        // If the remote server restarted with a fresh `server_instance_id` while we queried with
        // an older `after` cursor, wipe stale cached files and re-fetch from `None` so no shares are missed!
        let instance_changed = {
            let mut pt = self.poll_tracker.lock().map_err(|_| "poll lock poisoned")?;
            pt.record_shares_response(&snapshot.server_instance_id, &snapshot.items)
        };
        if instance_changed {
            self.clear_received_cache();
        }
        if instance_changed && cursor.is_some() {
            if let Ok(full) = self.runtime.block_on(client.list_shares(None)) {
                if let Ok(mut pt) = self.poll_tracker.lock() {
                    pt.record_shares_response(&full.server_instance_id, &full.items);
                }
                snapshot = full;
            }
        }

        let hide_clip = self
            .state
            .lock()
            .map(|s| s.config.hide_clipboard_in_notifications)
            .unwrap_or(false);

        if snapshot.items.is_empty() {
            if !self.callbacks.has_active_notifications() {
                plan.push(NotificationPlanItem::RemoteShutdownPrompt);
            }
            if !plan.is_empty() {
                self.callbacks.post_notifications(&plan);
            }
            self.notify_ui_refresh();
            return Ok("Remote profile is sharing (all items already notified).".into());
        }

        let grouped = group_received_shares(&snapshot.items);
        let mut new_count = 0usize;

        for item in grouped.individual {
            match item.kind {
                ShareKind::Text => {
                    if let Ok(text) = self.runtime.block_on(client.fetch_text(&item.id)) {
                        plan.push(NotificationPlanItem::SharedText {
                            share_id: item.id,
                            text,
                            hide_in_notification: hide_clip,
                        });
                        new_count += 1;
                    }
                }
                ShareKind::File => {
                    self.prestage_remote_file(&client, &item.id, item.size_bytes);
                    plan.push(NotificationPlanItem::SharedFile {
                        share_id: item.id.clone(),
                        display_name: item
                            .display_name
                            .unwrap_or_else(|| format!("{}.bin", item.id)),
                        mime_type: item
                            .mime_type
                            .unwrap_or_else(|| "application/octet-stream".into()),
                        size_bytes: item.size_bytes,
                    });
                    new_count += 1;
                }
            }
        }

        for (mime, items) in grouped.grouped_by_mime {
            let total_size_bytes: u64 = items.iter().filter_map(|i| i.size_bytes).sum();
            let files: Vec<GroupFileSpec> = items
                .into_iter()
                .map(|i| {
                    let sz = i.size_bytes.unwrap_or(0);
                    self.prestage_remote_file(&client, &i.id, i.size_bytes);
                    GroupFileSpec {
                        display_name: i
                            .display_name
                            .clone()
                            .unwrap_or_else(|| format!("{}.bin", i.id)),
                        mime_type: i
                            .mime_type
                            .unwrap_or_else(|| "application/octet-stream".into()),
                        size_bytes: sz,
                        share_id: i.id,
                    }
                })
                .collect();
            new_count += files.len();
            plan.push(NotificationPlanItem::SharedFileGroup {
                mime_type: mime,
                files,
                total_size_bytes,
            });
        }

        if !plan.is_empty() {
            self.callbacks.post_notifications(&plan);
        }
        self.notify_ui_refresh();
        Ok(format!(
            "Received {new_count} new shared item(s) — check notifications."
        ))
    }

    pub fn stop_remote_server(&self) -> Result<(), String> {
        let transport = self.current_transport();
        let mode = self.current_security_mode()?;
        let client = ShareClient::new(transport, mode);
        self.runtime
            .block_on(client.stop_remote_server())
            .map_err(|e| humanize_transport_error(&e.to_string()))?;
        if let Ok(mut r) = self.remote_server_active.lock() {
            *r = false;
        }
        self.clear_received_cache();
        self.notify_ui_refresh();
        Ok(())
    }

    /// Writes a remote file share into a detached write file descriptor (such as an Android
    /// `MediaStore.Downloads` pending entry), serving from the SHA-256-verified app-private
    /// `received_staging` cache when available (immune to Android 17 background profile freezing)
    /// or streaming live with full SHA-256 verification before returning.
    #[cfg(unix)]
    pub fn download_share_to_detached_fd(
        &self,
        share_id: &str,
        raw_write_fd: i32,
    ) -> Result<TransferSummary, String> {
        use std::os::fd::{FromRawFd, OwnedFd};
        if raw_write_fd < 0 {
            return Err("invalid destination file descriptor".into());
        }
        // SAFETY: `raw_write_fd` is detached via `ParcelFileDescriptor.detachFd()` on the JNI side.
        let owned = unsafe { OwnedFd::from_raw_fd(raw_write_fd) };
        let mut std_file = std::fs::File::from(owned);

        if let Some((_part_path, verified_path, sha_path)) = self.received_cache_paths(share_id) {
            if verified_path.is_file() {
                if let (Ok(mut cached_reader), Ok(sha_hex)) = (
                    std::fs::File::open(&verified_path),
                    std::fs::read_to_string(&sha_path),
                ) {
                    let sha_trimmed = sha_hex.trim().to_string();
                    if sha_trimmed.len() == 64 {
                        let copied = std::io::copy(&mut cached_reader, &mut std_file)
                            .map_err(|e| format!("failed writing verified file: {e}"))?;
                        std_file
                            .sync_all()
                            .map_err(|e| format!("fsync failed: {e}"))?;
                        return Ok(TransferSummary {
                            bytes_transferred: copied,
                            sha256_hex: sha_trimmed,
                        });
                    }
                }
            }
        }

        let max_bytes = self
            .state
            .lock()
            .map(|s| s.config.max_transfer_bytes)
            .unwrap_or(ips_protocol::DEFAULT_MAX_TRANSFER_BYTES);

        let transport = self.current_transport();
        let mode = self.current_security_mode()?;
        let client = ShareClient::new(transport, mode).with_max_transfer_bytes(max_bytes);

        self.runtime.block_on(async move {
            let mut async_file = tokio::fs::File::from_std(std_file);
            let (_name, _mime, summary) = client
                .fetch_file_to_writer(share_id, &mut async_file, None, |_, _| {})
                .await
                .map_err(|e| humanize_transport_error(&e.to_string()))?;
            async_file
                .sync_all()
                .await
                .map_err(|e| format!("fsync failed: {e}"))?;
            Ok(summary)
        })
    }

    pub fn on_notification_dismissed(&self) {
        let remote_active = self
            .remote_server_active
            .lock()
            .map(|r| *r)
            .unwrap_or(false);
        if remote_active && !self.callbacks.has_active_notifications() {
            self.callbacks
                .post_notifications(&[NotificationPlanItem::RemoteShutdownPrompt]);
        }
    }
}

fn prune_stale_received_cache(cache_dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        let is_part = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e == "ips-part");
        let is_expired = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|mtime| now.duration_since(mtime).ok())
            .is_some_and(|age| age.as_secs() > RECEIVED_CACHE_TTL_SECS);
        if is_part || is_expired {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::IntoRawFd;

    struct MockBridge {
        key: Mutex<Option<[u8; 32]>>,
        posted: Mutex<Vec<NotificationPlanItem>>,
        has_interact_across_users: std::sync::atomic::AtomicBool,
        stop_service_calls: std::sync::atomic::AtomicUsize,
    }

    impl Default for MockBridge {
        fn default() -> Self {
            Self {
                key: Mutex::new(None),
                posted: Mutex::new(Vec::new()),
                has_interact_across_users: std::sync::atomic::AtomicBool::new(true),
                stop_service_calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    impl PlatformCallbacks for MockBridge {
        fn query_transport_status(&self) -> PlatformTransportStatus {
            PlatformTransportStatus {
                package_name: "digital.ventral.ips.rust".into(),
                user_id: 0,
                sdk_int: 37,
                has_internet_permission: true,
                socket_probe_ok: true,
                has_notifications_permission: true,
                has_interact_across_users: self
                    .has_interact_across_users
                    .load(std::sync::atomic::Ordering::SeqCst),
            }
        }

        fn load_wrapped_master_key(&self) -> Result<Option<[u8; 32]>, String> {
            Ok(*self.key.lock().unwrap())
        }

        fn store_wrapped_master_key(&self, key: &[u8; 32]) -> Result<(), String> {
            *self.key.lock().unwrap() = Some(*key);
            Ok(())
        }

        fn open_platform_uri_read_fd(&self, uri: &str) -> Result<i32, String> {
            let path = uri.strip_prefix("file://").ok_or("expected file://")?;
            let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
            Ok(f.into_raw_fd())
        }

        fn request_pick_files(&self) -> Result<String, String> {
            Ok("Opened Files app".into())
        }
        fn request_share_clipboard(&self) -> Result<String, String> {
            Ok("Clipboard shared".into())
        }
        fn copy_text_to_clipboard(&self, _label: &str, _text: &str) -> Result<(), String> {
            Ok(())
        }
        fn ensure_foreground_server_service(&self, _summary: &str) {}
        fn stop_foreground_server_service(&self) {
            self.stop_service_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        fn clear_active_notifications(&self) {}
        fn has_active_notifications(&self) -> bool {
            false
        }
        fn post_notifications(&self, items: &[NotificationPlanItem]) {
            self.posted.lock().unwrap().extend_from_slice(items);
        }
    }

    const FAST_KDF: KdfParams = KdfParams {
        m_cost_kib: 8_192,
        t_cost: 1,
        p_cost: 1,
    };

    #[test]
    fn engine_end_to_end_two_profiles_encrypted_share_poll_and_fd_download() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();

        let bridge_a = Arc::new(MockBridge::default());
        let bridge_b = Arc::new(MockBridge::default());

        let eng_a = AppEngine::new(dir_a.path().to_path_buf(), bridge_a.clone(), FAST_KDF).unwrap();
        let eng_b = AppEngine::new(dir_b.path().to_path_buf(), bridge_b.clone(), FAST_KDF).unwrap();

        // Find a free port above 1024
        let probe_sock = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let free_port = probe_sock.local_addr().unwrap().port();
        drop(probe_sock);

        eng_a.update_port(&free_port.to_string()).unwrap();
        eng_b.update_port(&free_port.to_string()).unwrap();

        // Configure matching Sharing Password in both profiles
        eng_a
            .set_sharing_password("grapheneos-pixel10pro-key")
            .unwrap();
        eng_b
            .set_sharing_password("grapheneos-pixel10pro-key")
            .unwrap();

        assert!(eng_a.snapshot().encryption_enabled);
        assert!(eng_b.snapshot().encryption_enabled);

        // Profile A shares text + a detached-FD URI file
        let sample_src = dir_a.path().join("photo.png");
        let sample_bytes = b"PNG-BINARY-DATA-ACROSS-PROFILES-1234567890";
        std::fs::write(&sample_src, sample_bytes).unwrap();

        eng_a
            .share_text("secret note from profile A".into())
            .unwrap();
        eng_a
            .share_platform_uri(
                format!("file://{}", sample_src.display()),
                "photo.png".into(),
                Some("image/png".into()),
                Some(sample_bytes.len() as u64),
            )
            .unwrap();
        assert!(eng_a.is_server_running());

        // Profile B polls and gets structured notifications
        let status = eng_b.poll_remote_shares(true).unwrap();
        assert!(status.contains("2 new shared item"));

        let plans = bridge_b.posted.lock().unwrap().clone();
        assert_eq!(plans.len(), 2);

        let mut file_share_id = None;
        let mut saw_text = false;
        for p in plans {
            match p {
                NotificationPlanItem::SharedText { text, .. } => {
                    assert_eq!(text, "secret note from profile A");
                    saw_text = true;
                }
                NotificationPlanItem::SharedFile { share_id, .. } => {
                    file_share_id = Some(share_id);
                }
                other => panic!("unexpected plan item: {other:?}"),
            }
        }
        assert!(saw_text);

        // Profile B downloads file directly into a detached file descriptor
        let dest_path = dir_b.path().join("downloaded_photo.png");
        let dest_file = std::fs::File::create(&dest_path).unwrap();
        let summary = eng_b
            .download_share_to_detached_fd(&file_share_id.unwrap(), dest_file.into_raw_fd())
            .unwrap();
        assert_eq!(summary.bytes_transferred, sample_bytes.len() as u64);
        assert_eq!(std::fs::read(&dest_path).unwrap(), sample_bytes);

        // Profile B stops remote sharing on Profile A
        eng_b.stop_remote_server().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(80));
        assert!(!eng_a.is_server_running());
    }

    #[test]
    fn share_attempt_rolls_back_registry_and_cleans_staging_when_permission_blocked() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = Arc::new(MockBridge::default());
        bridge
            .has_interact_across_users
            .store(false, std::sync::atomic::Ordering::SeqCst);

        let eng = AppEngine::new(dir.path().to_path_buf(), bridge.clone(), FAST_KDF).unwrap();
        assert_eq!(eng.snapshot().readiness_level, "blocked");
        assert!(!eng.snapshot().transport_enabled);

        let err = eng
            .share_text("must not linger in registry".into())
            .unwrap_err();
        assert!(err.contains("permission is missing"));
        assert!(!eng.is_server_running());
        assert!(eng.registry.is_empty().unwrap());
        assert!(
            bridge
                .stop_service_calls
                .load(std::sync::atomic::Ordering::SeqCst)
                >= 1
        );
    }

    #[test]
    fn download_succeeds_from_verified_cache_even_after_sender_freezes_or_stops() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();

        let bridge_a = Arc::new(MockBridge::default());
        let bridge_b = Arc::new(MockBridge::default());

        let eng_a = AppEngine::new(dir_a.path().to_path_buf(), bridge_a, FAST_KDF).unwrap();
        let eng_b = AppEngine::new(dir_b.path().to_path_buf(), bridge_b.clone(), FAST_KDF).unwrap();

        let probe_sock = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let free_port = probe_sock.local_addr().unwrap().port();
        drop(probe_sock);

        eng_a.update_port(&free_port.to_string()).unwrap();
        eng_b.update_port(&free_port.to_string()).unwrap();

        let payload = b"VERIFIED-PAYLOAD-IMMUNE-TO-ANDROID-17-CGROUP-FREEZER";
        let src_path = dir_a.path().join("document.pdf");
        std::fs::write(&src_path, payload).unwrap();

        eng_a
            .share_platform_uri(
                format!("file://{}", src_path.display()),
                "document.pdf".into(),
                Some("application/pdf".into()),
                Some(payload.len() as u64),
            )
            .unwrap();

        // Profile B polls right after profile switch while Profile A is active.
        eng_b.poll_remote_shares(true).unwrap();
        let plans = bridge_b.posted.lock().unwrap().clone();
        let share_id = match &plans[0] {
            NotificationPlanItem::SharedFile { share_id, .. } => share_id.clone(),
            other => panic!("expected SharedFile plan, got {other:?}"),
        };

        // Simulate Android 17 CachedAppOptimizer freezing / stopping Profile A before the user taps Download.
        eng_a.stop_local_server();
        assert!(!eng_a.is_server_running());

        let dest_path = dir_b.path().join("saved_document.pdf");
        let dest_file = std::fs::File::create(&dest_path).unwrap();
        let summary = eng_b
            .download_share_to_detached_fd(&share_id, dest_file.into_raw_fd())
            .unwrap();
        assert_eq!(summary.bytes_transferred, payload.len() as u64);
        assert_eq!(summary.sha256_hex.len(), 64);
        assert_eq!(std::fs::read(&dest_path).unwrap(), payload);
    }
}
