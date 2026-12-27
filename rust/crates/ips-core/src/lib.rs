use ips_protocol::{
    receive_data_stream, ProtocolError, ShareKind, SharedItem, TransferSummary,
    DEFAULT_MAX_TRANSFER_BYTES, MAX_DISPLAY_NAME_BYTES, MAX_TEXT_SHARE_BYTES,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, RwLock};
use thiserror::Error;
use tokio::io::AsyncRead;

pub const DEFAULT_PORT: u16 = 2411;
pub const MIN_USER_PORT: u16 = 1024;
pub const MAX_USER_PORT: u16 = 65535;
pub const MIN_PASSWORD_CHARS: usize = 8;
pub const MAX_GROUPABLE_FILE_BYTES: u64 = 300 * 1024 * 1024; // 300 MiB (upstream parity)
pub const POLL_THROTTLE_MS: u64 = 1_000;
pub const SERVER_KILL_DETECTION_WINDOW_MS: u64 = 5 * 60 * 1_000; // 5 minutes

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CoreError {
    #[error("share identifier must not be empty")]
    EmptyShareId,
    #[error("text share must declare its byte size")]
    MissingTextSize,
    #[error("text share size {size} exceeds maximum {max} bytes")]
    TextTooLarge { size: usize, max: usize },
    #[error("text share must not be empty")]
    EmptyText,
    #[error("port {0} is out of allowed unprivileged range (1024..=65535)")]
    InvalidPort(u32),
    #[error("password must be at least {MIN_PASSWORD_CHARS} characters long")]
    PasswordTooShort,
    #[error("cannot enable encryption before a sharing password has been configured")]
    EncryptionKeyMissing,
    #[error("internal lock poisoned")]
    LockPoisoned,
    #[error("protocol or I/O failure: {0}")]
    TransferFailed(String),
}

/// Validates a wire `SharedItem` metadata record.
pub fn validate_share(item: &SharedItem) -> Result<(), CoreError> {
    if item.id.trim().is_empty() {
        return Err(CoreError::EmptyShareId);
    }
    if item.kind == ShareKind::Text {
        match item.size_bytes {
            None => return Err(CoreError::MissingTextSize),
            Some(sz) if sz > MAX_TEXT_SHARE_BYTES as u64 => {
                return Err(CoreError::TextTooLarge {
                    size: usize::try_from(sz).unwrap_or(usize::MAX),
                    max: MAX_TEXT_SHARE_BYTES,
                });
            }
            Some(_) => {}
        }
    }
    item.validate()
        .map_err(|e| CoreError::TransferFailed(e.to_string()))
}

/// Sanitizes an untrusted filename (e.g., from Android `OpenableColumns.DISPLAY_NAME` or remote peer)
/// to guarantee a single safe path component with zero directory-traversal risk.
pub fn sanitize_filename(raw: &str, fallback_stem: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect::<String>();

    let trimmed = base.trim().trim_start_matches('.').trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        let safe_fallback: String = fallback_stem
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .take(48)
            .collect();
        let stem = if safe_fallback.is_empty() {
            "share"
        } else {
            &safe_fallback
        };
        return format!("{stem}.bin");
    }

    // Enforce MAX_DISPLAY_NAME_BYTES (<= 200 UTF-8 bytes) while preserving extension if present.
    const MAX_LEN: usize = if 200 < MAX_DISPLAY_NAME_BYTES {
        200
    } else {
        MAX_DISPLAY_NAME_BYTES
    };
    if trimmed.len() <= MAX_LEN {
        return trimmed.to_string();
    }

    if let Some((stem, ext)) = trimmed.rsplit_once('.') {
        if !ext.is_empty() && ext.len() <= 24 {
            let budget = MAX_LEN.saturating_sub(ext.len() + 1);
            let truncated_stem = truncate_utf8(stem, budget);
            if !truncated_stem.is_empty() {
                return format!("{truncated_stem}.{ext}");
            }
        }
    }

    truncate_utf8(trimmed, MAX_LEN).to_string()
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub fn validate_port(port: u32) -> Result<u16, CoreError> {
    if (u32::from(MIN_USER_PORT)..=u32::from(MAX_USER_PORT)).contains(&port) {
        Ok(port as u16)
    } else {
        Err(CoreError::InvalidPort(port))
    }
}

pub fn validate_password(password: &str) -> Result<(), CoreError> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(CoreError::PasswordTooShort);
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppConfig {
    pub port: u16,
    pub encryption_enabled: bool,
    pub hide_clipboard_in_notifications: bool,
    pub max_transfer_bytes: u64,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            encryption_enabled: false,
            hide_clipboard_in_notifications: false,
            max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
        }
    }
}

impl AppConfig {
    pub fn set_port(&mut self, port: u32) -> Result<bool, CoreError> {
        let valid = validate_port(port)?;
        let changed = self.port != valid;
        self.port = valid;
        Ok(changed)
    }

    pub fn set_encryption_enabled(
        &mut self,
        enabled: bool,
        has_configured_key: bool,
    ) -> Result<(), CoreError> {
        if enabled && !has_configured_key {
            return Err(CoreError::EncryptionKeyMissing);
        }
        self.encryption_enabled = enabled;
        Ok(())
    }
}

/// Platform-neutral backing source for an actively shared item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareSource {
    /// UTF-8 text or clipboard string.
    Text(String),
    /// Local filesystem path (used in host tests and cached files).
    FilePath(PathBuf),
    /// Opaque platform handle (e.g. Android `content://` URI resolved via `PlatformBridge`).
    PlatformUri(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredShare {
    pub item: SharedItem,
    pub source: ShareSource,
}

struct RegistryInner {
    server_instance_id: String,
    last_timestamp_ms: u64,
    next_seq: u64,
    entries: Vec<RegisteredShare>,
}

/// Thread-safe registry of items currently shared by the local profile's server.
#[derive(Clone)]
pub struct ShareRegistry {
    inner: Arc<RwLock<RegistryInner>>,
}

impl Default for ShareRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ShareRegistry {
    pub fn new() -> Self {
        Self::with_instance_id(generate_random_hex_id(16))
    }

    pub fn with_instance_id(server_instance_id: String) -> Self {
        Self {
            inner: Arc::new(RwLock::new(RegistryInner {
                server_instance_id,
                last_timestamp_ms: 0,
                next_seq: 1,
                entries: Vec::new(),
            })),
        }
    }

    pub fn server_instance_id(&self) -> Result<String, CoreError> {
        let guard = self.inner.read().map_err(|_| CoreError::LockPoisoned)?;
        Ok(guard.server_instance_id.clone())
    }

    pub fn rotate_instance_id(&self) -> Result<String, CoreError> {
        let mut guard = self.inner.write().map_err(|_| CoreError::LockPoisoned)?;
        let new_id = generate_random_hex_id(16);
        guard.server_instance_id = new_id.clone();
        Ok(new_id)
    }

    pub fn add_text(&self, text: String, now_unix_ms: u64) -> Result<SharedItem, CoreError> {
        if text.is_empty() {
            return Err(CoreError::EmptyText);
        }
        if text.len() > MAX_TEXT_SHARE_BYTES {
            return Err(CoreError::TextTooLarge {
                size: text.len(),
                max: MAX_TEXT_SHARE_BYTES,
            });
        }

        let mut guard = self.inner.write().map_err(|_| CoreError::LockPoisoned)?;
        // Deduplicate identical text shares (upstream ServerService.addTextItem parity).
        guard
            .entries
            .retain(|e| !matches!(&e.source, ShareSource::Text(existing) if existing == &text));

        let ts = next_monotonic_timestamp(&mut guard, now_unix_ms);
        let id = allocate_share_id(&mut guard);
        let item = SharedItem {
            id,
            created_at_unix_ms: ts,
            kind: ShareKind::Text,
            display_name: None,
            mime_type: Some("text/plain; charset=utf-8".into()),
            size_bytes: Some(text.len() as u64),
        };
        guard.entries.push(RegisteredShare {
            item: item.clone(),
            source: ShareSource::Text(text),
        });
        Ok(item)
    }

    pub fn add_file(
        &self,
        source: ShareSource,
        raw_display_name: &str,
        mime_type: Option<String>,
        size_bytes: Option<u64>,
        now_unix_ms: u64,
    ) -> Result<SharedItem, CoreError> {
        if matches!(source, ShareSource::Text(_)) {
            return Err(CoreError::TransferFailed(
                "add_file called with ShareSource::Text".into(),
            ));
        }

        let mut guard = self.inner.write().map_err(|_| CoreError::LockPoisoned)?;
        // Deduplicate identical file/URI shares (upstream ServerService.addFileItem parity).
        guard.entries.retain(|e| e.source != source);

        let ts = next_monotonic_timestamp(&mut guard, now_unix_ms);
        let id = allocate_share_id(&mut guard);
        let safe_name = sanitize_filename(raw_display_name, &id);
        let clean_mime = mime_type
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty());

        let item = SharedItem {
            id,
            created_at_unix_ms: ts,
            kind: ShareKind::File,
            display_name: Some(safe_name),
            mime_type: clean_mime,
            size_bytes,
        };
        validate_share(&item)?;
        guard.entries.push(RegisteredShare {
            item: item.clone(),
            source,
        });
        Ok(item)
    }

    pub fn list_after(&self, after_unix_ms: Option<u64>) -> Result<Vec<SharedItem>, CoreError> {
        let guard = self.inner.read().map_err(|_| CoreError::LockPoisoned)?;
        let threshold = after_unix_ms.unwrap_or(0);
        Ok(guard
            .entries
            .iter()
            .filter(|e| e.item.created_at_unix_ms > threshold)
            .map(|e| e.item.clone())
            .collect())
    }

    pub fn get(&self, share_id: &str) -> Result<Option<RegisteredShare>, CoreError> {
        let guard = self.inner.read().map_err(|_| CoreError::LockPoisoned)?;
        Ok(guard
            .entries
            .iter()
            .find(|e| e.item.id == share_id)
            .cloned())
    }

    pub fn clear(&self) -> Result<(), CoreError> {
        let mut guard = self.inner.write().map_err(|_| CoreError::LockPoisoned)?;
        guard.entries.clear();
        Ok(())
    }

    pub fn len(&self) -> Result<usize, CoreError> {
        let guard = self.inner.read().map_err(|_| CoreError::LockPoisoned)?;
        Ok(guard.entries.len())
    }

    pub fn is_empty(&self) -> Result<bool, CoreError> {
        Ok(self.len()? == 0)
    }

    /// Formats the foreground server notification body matching all upstream `ServerService` modes.
    pub fn server_notification_summary(&self, hide_clipboard: bool) -> Result<String, CoreError> {
        let guard = self.inner.read().map_err(|_| CoreError::LockPoisoned)?;
        if guard.entries.is_empty() {
            return Ok("Ready (no active items)".into());
        }
        if guard.entries.len() == 1 {
            let entry = &guard.entries[0];
            return Ok(match (&entry.item.kind, &entry.source) {
                (ShareKind::Text, ShareSource::Text(t)) => {
                    if hide_clipboard {
                        "Sharing text (hidden for privacy)".into()
                    } else {
                        format!("Sharing text \"{}\"", preview_single_line(t, 64))
                    }
                }
                (ShareKind::File, _) => {
                    let name = entry.item.display_name.as_deref().unwrap_or("file");
                    let size = entry
                        .item
                        .size_bytes
                        .map(format_human_bytes)
                        .unwrap_or_else(|| "unknown size".into());
                    format!("Sharing file \"{name}\" ({size})")
                }
                _ => "Sharing item".into(),
            });
        }

        let all_text = guard.entries.iter().all(|e| e.item.kind == ShareKind::Text);
        if all_text {
            if hide_clipboard {
                return Ok("Sharing text (hidden for privacy)".into());
            }
            if let Some(ShareSource::Text(last_text)) = guard.entries.last().map(|e| &e.source) {
                return Ok(format!(
                    "Sharing {} texts (latest: \"{}\")",
                    guard.entries.len(),
                    preview_single_line(last_text, 48)
                ));
            }
        }

        let total_bytes: u64 = guard.entries.iter().filter_map(|e| e.item.size_bytes).sum();
        Ok(format!(
            "Sharing {} items ({})",
            guard.entries.len(),
            format_human_bytes(total_bytes)
        ))
    }
}

fn next_monotonic_timestamp(inner: &mut RegistryInner, now_unix_ms: u64) -> u64 {
    let ts = now_unix_ms.max(inner.last_timestamp_ms.saturating_add(1));
    inner.last_timestamp_ms = ts;
    ts
}

fn allocate_share_id(inner: &mut RegistryInner) -> String {
    let seq = inner.next_seq;
    inner.next_seq = inner.next_seq.saturating_add(1);
    format!("s{seq:06}-{rand}", rand = generate_random_hex_id(6))
}

fn generate_random_hex_id(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    if getrandom::getrandom(&mut buf).is_err() {
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(37).wrapping_add(11);
        }
    }
    hex::encode(buf)
}

fn preview_single_line(text: &str, max_chars: usize) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .take(max_chars + 1)
        .collect();
    if cleaned.chars().count() > max_chars {
        let head: String = cleaned.chars().take(max_chars).collect();
        format!("{head}…")
    } else {
        cleaned
    }
}

pub fn format_human_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MIB {
        format!("{:.1} KB", b / KIB)
    } else if b < GIB {
        format!("{:.1} MB", b / MIB)
    } else {
        format!("{:.2} GB", b / GIB)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupedShares {
    pub individual: Vec<SharedItem>,
    pub grouped_by_mime: BTreeMap<String, Vec<SharedItem>>,
}

/// Groups newly discovered shares into individual notifications vs MIME-grouped file notifications,
/// preserving exact upstream parity (`ClientService.groupSharesByType`, 300 MiB threshold).
pub fn group_received_shares(shares: &[SharedItem]) -> GroupedShares {
    let mut individual = Vec::new();
    let mut buckets: BTreeMap<String, Vec<SharedItem>> = BTreeMap::new();

    for item in shares {
        let groupable = item.kind == ShareKind::File
            && item
                .size_bytes
                .is_some_and(|sz| sz <= MAX_GROUPABLE_FILE_BYTES)
            && item
                .mime_type
                .as_ref()
                .is_some_and(|m| !m.trim().is_empty());

        if groupable {
            let mime = item.mime_type.clone().unwrap_or_default();
            buckets.entry(mime).or_default().push(item.clone());
        } else {
            individual.push(item.clone());
        }
    }

    let mut grouped_by_mime = BTreeMap::new();
    for (mime, mut items) in buckets {
        if items.len() == 1 {
            if let Some(single) = items.pop() {
                individual.push(single);
            }
        } else if items.len() > 1 {
            grouped_by_mime.insert(mime, items);
        }
    }

    GroupedShares {
        individual,
        grouped_by_mime,
    }
}

/// Tracks client polling throttle and remote `server_instance_id` / timestamp cursor.
#[derive(Debug, Clone, Default)]
pub struct ClientPollTracker {
    last_check_unix_ms: Option<u64>,
    last_server_instance_id: Option<String>,
    last_seen_timestamp_ms: u64,
}

impl ClientPollTracker {
    pub fn should_poll(&mut self, now_unix_ms: u64) -> bool {
        if let Some(prev) = self.last_check_unix_ms {
            if now_unix_ms.saturating_sub(prev) < POLL_THROTTLE_MS {
                return false;
            }
        }
        self.last_check_unix_ms = Some(now_unix_ms);
        true
    }

    /// Returns the `after` cursor to send to the server. Note that if the server restarted
    /// with a new `server_instance_id`, callers can detect that via `record_shares_response`.
    pub fn current_cursor(&self, known_server_id: Option<&str>) -> Option<u64> {
        match (&self.last_server_instance_id, known_server_id) {
            (Some(saved), Some(current)) if saved != current => None,
            _ if self.last_seen_timestamp_ms == 0 => None,
            _ => Some(self.last_seen_timestamp_ms),
        }
    }

    /// Records a response from `server_instance_id`. Returns `true` if `server_instance_id` changed
    /// (meaning the caller should re-query from `None` if it sent a stale `after` cursor).
    pub fn record_shares_response(
        &mut self,
        server_instance_id: &str,
        items: &[SharedItem],
    ) -> bool {
        let instance_changed = self
            .last_server_instance_id
            .as_deref()
            .is_some_and(|prev| prev != server_instance_id);
        if instance_changed {
            self.last_seen_timestamp_ms = 0;
        }
        self.last_server_instance_id = Some(server_instance_id.to_string());
        if let Some(max_ts) = items.iter().map(|i| i.created_at_unix_ms).max() {
            self.last_seen_timestamp_ms = self.last_seen_timestamp_ms.max(max_ts);
        }
        instance_changed
    }

    pub fn reset(&mut self) {
        self.last_check_unix_ms = None;
        self.last_server_instance_id = None;
        self.last_seen_timestamp_ms = 0;
    }
}

/// Pure-Rust equivalent of upstream `ServerMonitor.kt` (detects background profile/service kills).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServerLifecycleMonitor {
    started_at_unix_ms: Option<u64>,
}

impl ServerLifecycleMonitor {
    pub fn record_started(&mut self, now_unix_ms: u64) {
        self.started_at_unix_ms = Some(now_unix_ms);
    }

    pub fn record_clean_stop(&mut self) {
        self.started_at_unix_ms = None;
    }

    /// If the server is NOT currently running in this profile, returns `true` once (and clears
    /// the marker) when an unclean shutdown happened within the 5-minute warning window.
    pub fn consume_unexpected_kill_warning(
        &mut self,
        is_server_running: bool,
        now_unix_ms: u64,
    ) -> bool {
        if is_server_running {
            return false;
        }
        if let Some(started) = self.started_at_unix_ms.take() {
            return now_unix_ms.saturating_sub(started) <= SERVER_KILL_DETECTION_WINDOW_MS;
        }
        false
    }
}

/// Streams a `DataChunk* + DataEnd(sha256)` payload into a secure sibling `.part` temporary file,
/// verifies size and SHA-256 digest, flushes to storage, and atomically renames to `final_path`.
/// Guaranteed to remove the temporary `.part` file on any error or cancellation.
pub async fn atomic_receive_to_path<R, F>(
    source: &mut R,
    dest_dir: &Path,
    raw_file_name: &str,
    expected_size: Option<u64>,
    max_bytes: u64,
    cancel: Option<&AtomicBool>,
    on_progress: F,
) -> Result<(PathBuf, TransferSummary), ProtocolError>
where
    R: AsyncRead + Unpin,
    F: FnMut(u64, Option<u64>),
{
    let safe_name = sanitize_filename(raw_file_name, "download");
    let final_path = unique_destination_path(dest_dir, &safe_name).await;
    let temp_name = format!(".{safe_name}.ips-part-{}", generate_random_hex_id(8));
    let temp_path = dest_dir.join(temp_name);

    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)
        .await?;

    let recv_result = receive_data_stream(
        source,
        &mut file,
        expected_size,
        max_bytes,
        cancel,
        on_progress,
    )
    .await;

    let summary = match recv_result {
        Ok(s) => s,
        Err(e) => {
            drop(file);
            let _ = tokio::fs::remove_file(&temp_path).await;
            return Err(e);
        }
    };

    if let Err(e) = file.sync_all().await {
        drop(file);
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(ProtocolError::Io(e));
    }
    drop(file);

    if let Err(e) = tokio::fs::rename(&temp_path, &final_path).await {
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(ProtocolError::Io(e));
    }

    Ok((final_path, summary))
}

async fn unique_destination_path(dest_dir: &Path, safe_name: &str) -> PathBuf {
    let candidate = dest_dir.join(safe_name);
    if tokio::fs::try_exists(&candidate).await.unwrap_or(false) {
        let (stem, ext) = match safe_name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, Some(e)),
            _ => (safe_name, None),
        };
        for idx in 1..=999u32 {
            let numbered = match ext {
                Some(e) => format!("{stem} ({idx}).{e}"),
                None => format!("{stem} ({idx})"),
            };
            let next = dest_dir.join(numbered);
            if !tokio::fs::try_exists(&next).await.unwrap_or(false) {
                return next;
            }
        }
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;
    use ips_protocol::{send_data_stream, FRAME_HEADER_LEN};
    use proptest::prelude::*;
    use std::io::Cursor;

    #[test]
    fn rejects_empty_id_and_oversized_text() {
        let item = SharedItem {
            id: " ".into(),
            created_at_unix_ms: 0,
            kind: ShareKind::Text,
            display_name: None,
            mime_type: None,
            size_bytes: Some(4),
        };
        assert_eq!(validate_share(&item), Err(CoreError::EmptyShareId));

        let no_size_text = SharedItem {
            id: "t1".into(),
            created_at_unix_ms: 0,
            kind: ShareKind::Text,
            display_name: None,
            mime_type: None,
            size_bytes: None,
        };
        assert_eq!(
            validate_share(&no_size_text),
            Err(CoreError::MissingTextSize)
        );
    }

    #[test]
    fn sanitize_filename_blocks_path_traversal_and_preserves_extension() {
        assert_eq!(
            sanitize_filename("../../shared_prefs/encryption_prefs.xml", "fb"),
            "encryption_prefs.xml"
        );
        assert_eq!(sanitize_filename("..\\..\\evil.apk", "fb"), "evil.apk");
        assert_eq!(sanitize_filename("...", "fb_01"), "fb_01.bin");
        assert_eq!(sanitize_filename("   ", "fb_02"), "fb_02.bin");
        assert_eq!(sanitize_filename(".hidden.txt", "fb"), "hidden.txt");

        let long_name = format!("{}.pdf", "a".repeat(400));
        let clean = sanitize_filename(&long_name, "fb");
        assert!(clean.len() <= 200);
        assert!(clean.ends_with(".pdf"));
    }

    proptest! {
        #[test]
        fn sanitize_filename_never_produces_separators_or_dotdot(raw in ".*") {
            let out = sanitize_filename(&raw, "fallback");
            prop_assert!(!out.is_empty());
            prop_assert!(!out.contains('/'));
            prop_assert!(!out.contains('\\'));
            prop_assert!(!out.contains('\0'));
            prop_assert_ne!(out.as_str(), ".");
            prop_assert_ne!(out.as_str(), "..");
            prop_assert!(out.len() <= 200);
        }
    }

    #[test]
    fn config_enforces_port_range_and_encryption_key_prerequisite() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.set_port(80), Err(CoreError::InvalidPort(80)));
        assert_eq!(cfg.set_port(70000), Err(CoreError::InvalidPort(70000)));
        assert_eq!(cfg.set_port(2411), Ok(false));
        assert_eq!(cfg.set_port(9000), Ok(true));

        assert_eq!(
            cfg.set_encryption_enabled(true, false),
            Err(CoreError::EncryptionKeyMissing)
        );
        assert_eq!(cfg.set_encryption_enabled(true, true), Ok(()));
        assert!(cfg.encryption_enabled);
        assert_eq!(validate_password("short"), Err(CoreError::PasswordTooShort));
        assert_eq!(validate_password("correct-horse-battery"), Ok(()));
    }

    #[test]
    fn registry_deduplicates_assigns_monotonic_timestamps_and_formats_summaries() {
        let reg = ShareRegistry::with_instance_id("srv-abc".into());
        let t1 = reg.add_text("hello world".into(), 1_000).unwrap();
        assert_eq!(
            reg.server_notification_summary(false).unwrap(),
            "Sharing text \"hello world\""
        );
        assert_eq!(
            reg.server_notification_summary(true).unwrap(),
            "Sharing text (hidden for privacy)"
        );

        // Adding another item at the same wall-clock ms still gets strictly larger timestamp
        let f1 = reg
            .add_file(
                ShareSource::PlatformUri("content://media/1".into()),
                "../photo.jpg",
                Some("image/jpeg".into()),
                Some(2048),
                1_000,
            )
            .unwrap();
        assert!(f1.created_at_unix_ms > t1.created_at_unix_ms);
        assert_eq!(f1.display_name.as_deref(), Some("photo.jpg"));

        // Re-sharing identical text deduplicates and bumps timestamp
        let t1_again = reg.add_text("hello world".into(), 1_000).unwrap();
        assert_eq!(reg.len().unwrap(), 2);
        assert!(t1_again.created_at_unix_ms > f1.created_at_unix_ms);

        let delta = reg.list_after(Some(f1.created_at_unix_ms)).unwrap();
        assert_eq!(delta.len(), 1);
        assert_eq!(delta[0].id, t1_again.id);
    }

    #[test]
    fn grouping_matches_upstream_300mib_mime_rules() {
        let mk = |id: &str, kind: ShareKind, mime: Option<&str>, size: Option<u64>| SharedItem {
            id: id.into(),
            created_at_unix_ms: 1,
            kind,
            display_name: Some(id.into()),
            mime_type: mime.map(Into::into),
            size_bytes: size,
        };

        let items = vec![
            mk("img1", ShareKind::File, Some("image/jpeg"), Some(1024)),
            mk("img2", ShareKind::File, Some("image/jpeg"), Some(2048)),
            mk("pdf1", ShareKind::File, Some("application/pdf"), Some(4096)), // singleton -> individual
            mk(
                "huge1",
                ShareKind::File,
                Some("video/mp4"),
                Some(MAX_GROUPABLE_FILE_BYTES + 1),
            ),
            mk(
                "huge2",
                ShareKind::File,
                Some("video/mp4"),
                Some(MAX_GROUPABLE_FILE_BYTES + 2),
            ),
            mk("txt1", ShareKind::Text, Some("text/plain"), Some(12)),
        ];

        let grouped = group_received_shares(&items);
        assert_eq!(grouped.grouped_by_mime.len(), 1);
        assert_eq!(grouped.grouped_by_mime["image/jpeg"].len(), 2);
        assert_eq!(grouped.individual.len(), 4);
    }

    #[test]
    fn server_lifecycle_monitor_warns_only_within_five_minute_window() {
        let mut mon = ServerLifecycleMonitor::default();
        mon.record_started(10_000);
        assert!(!mon.consume_unexpected_kill_warning(true, 20_000));
        assert!(mon.consume_unexpected_kill_warning(false, 20_000));
        // Consumed once -> no repeat spam
        assert!(!mon.consume_unexpected_kill_warning(false, 25_000));

        // Outside 5-minute window -> no false alarm
        mon.record_started(10_000);
        assert!(!mon
            .consume_unexpected_kill_warning(false, 10_000 + SERVER_KILL_DETECTION_WINDOW_MS + 1));
    }

    #[tokio::test]
    async fn atomic_receive_writes_verified_file_and_cleans_temp_on_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let data = b"grapheneos verified cross-profile payload".to_vec();
        let mut src = Cursor::new(data.clone());
        let mut wire = Vec::new();
        send_data_stream(&mut src, &mut wire, 1024 * 1024, None)
            .await
            .unwrap();

        let mut reader = Cursor::new(wire.clone());
        let (path, summary) = atomic_receive_to_path(
            &mut reader,
            dir.path(),
            "../report.txt",
            Some(data.len() as u64),
            1024 * 1024,
            None,
            |_, _| {},
        )
        .await
        .unwrap();

        assert_eq!(path.file_name().unwrap().to_str().unwrap(), "report.txt");
        assert_eq!(tokio::fs::read(&path).await.unwrap(), data);
        assert_eq!(summary.bytes_transferred, data.len() as u64);

        // Tamper with wire bytes -> must fail and leave zero `.ips-part-*` files behind!
        let mut corrupted = wire;
        corrupted[FRAME_HEADER_LEN + 2] ^= 0xff;
        let mut bad_reader = Cursor::new(corrupted);
        let err = atomic_receive_to_path(
            &mut bad_reader,
            dir.path(),
            "corrupted.txt",
            Some(data.len() as u64),
            1024 * 1024,
            None,
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ProtocolError::IntegrityMismatch { .. }));

        let mut entries = std::fs::read_dir(dir.path()).unwrap();
        let remaining: Vec<String> = entries
            .by_ref()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(remaining, vec!["report.txt"]);
    }

    #[tokio::test]
    async fn atomic_receive_cleans_temp_on_interrupted_eof_and_numbers_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let payload: Vec<u8> = (0..(256 * 1024 + 333)).map(|i| (i % 239) as u8).collect();
        let mut src = Cursor::new(payload.clone());
        let mut wire = Vec::new();
        send_data_stream(&mut src, &mut wire, 10 * 1024 * 1024, None)
            .await
            .unwrap();

        // Simulate abrupt connection drop mid-transfer (halfway through wire frames)
        let truncated = wire[..wire.len() / 2].to_vec();
        let mut dropped_reader = Cursor::new(truncated);
        let drop_err = atomic_receive_to_path(
            &mut dropped_reader,
            dir.path(),
            "backup.tar.zst",
            Some(payload.len() as u64),
            10 * 1024 * 1024,
            None,
            |_, _| {},
        )
        .await;
        assert!(drop_err.is_err());

        // Directory must still be 100% empty (no `.ips-part-*` leftovers)
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        // Two clean transfers with the same filename must not overwrite each other
        let mut r1 = Cursor::new(wire.clone());
        let (p1, _) = atomic_receive_to_path(
            &mut r1,
            dir.path(),
            "backup.tar.zst",
            Some(payload.len() as u64),
            10 * 1024 * 1024,
            None,
            |_, _| {},
        )
        .await
        .unwrap();

        let mut r2 = Cursor::new(wire);
        let (p2, _) = atomic_receive_to_path(
            &mut r2,
            dir.path(),
            "backup.tar.zst",
            Some(payload.len() as u64),
            10 * 1024 * 1024,
            None,
            |_, _| {},
        )
        .await
        .unwrap();

        assert_ne!(p1, p2);
        assert_eq!(p1.file_name().unwrap().to_str().unwrap(), "backup.tar.zst");
        assert_eq!(
            p2.file_name().unwrap().to_str().unwrap(),
            "backup.tar (1).zst"
        );
    }
}
