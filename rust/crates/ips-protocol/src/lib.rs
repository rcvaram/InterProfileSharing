use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const PROTOCOL_VERSION: u16 = 1;
pub const MIN_SUPPORTED_PROTOCOL_VERSION: u16 = 1;

pub const FRAME_MAGIC: [u8; 4] = *b"IPSF";
pub const FRAME_HEADER_LEN: usize = 9; // 4B magic + 1B kind + 4B big-endian length

pub const MAX_CONTROL_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_DATA_CHUNK_BYTES: usize = 256 * 1024;
pub const MAX_TEXT_SHARE_BYTES: usize = 256 * 1024;
pub const MAX_SHARE_ID_BYTES: usize = 128;
pub const MAX_DISPLAY_NAME_BYTES: usize = 255;
pub const MAX_MIME_TYPE_BYTES: usize = 128;
pub const DEFAULT_MAX_TRANSFER_BYTES: u64 = 10 * 1024 * 1024 * 1024; // 10 GiB
pub const SHA256_LEN: usize = 32;

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("unsupported protocol version range {client_min}..={client_max} (server supports {server_min}..={server_max})")]
    UnsupportedVersion {
        client_min: u16,
        client_max: u16,
        server_min: u16,
        server_max: u16,
    },
    #[error("invalid frame magic")]
    InvalidMagic,
    #[error("unknown frame kind: 0x{0:02x}")]
    InvalidFrameKind(u8),
    #[error("frame payload size {size} exceeds limit {limit} for {kind:?}")]
    FrameTooLarge {
        kind: FrameKind,
        size: usize,
        limit: usize,
    },
    #[error("invalid data end frame length {0} (expected 32-byte SHA-256 digest)")]
    InvalidDataEndLength(usize),
    #[error("unexpected frame kind: expected {expected:?}, got {actual:?}")]
    UnexpectedFrameKind {
        expected: FrameKind,
        actual: FrameKind,
    },
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("transfer size {size} exceeds configured limit {limit}")]
    TransferTooLarge { size: u64, limit: u64 },
    #[error("transfer byte count mismatch: expected {expected}, received {actual}")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("SHA-256 integrity mismatch: expected {expected}, computed {actual}")]
    IntegrityMismatch { expected: String, actual: String },
    #[error("remote peer aborted transfer: {0}")]
    RemoteAborted(String),
    #[error("transfer cancelled")]
    Cancelled,
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Negotiates the highest mutually supported protocol version.
pub fn negotiate_version(client_min: u16, client_max: u16) -> Result<u16, ProtocolError> {
    if client_min == 0 || client_min > client_max {
        return Err(ProtocolError::Validation(format!(
            "invalid version range {client_min}..={client_max}"
        )));
    }
    let lo = client_min.max(MIN_SUPPORTED_PROTOCOL_VERSION);
    let hi = client_max.min(PROTOCOL_VERSION);
    if lo > hi {
        return Err(ProtocolError::UnsupportedVersion {
            client_min,
            client_max,
            server_min: MIN_SUPPORTED_PROTOCOL_VERSION,
            server_max: PROTOCOL_VERSION,
        });
    }
    Ok(hi)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameKind {
    Control = 0x01,
    DataChunk = 0x02,
    DataEnd = 0x03,
    DataAbort = 0x04,
}

impl FrameKind {
    pub fn from_byte(b: u8) -> Result<Self, ProtocolError> {
        match b {
            0x01 => Ok(Self::Control),
            0x02 => Ok(Self::DataChunk),
            0x03 => Ok(Self::DataEnd),
            0x04 => Ok(Self::DataAbort),
            other => Err(ProtocolError::InvalidFrameKind(other)),
        }
    }

    pub fn max_payload_len(self) -> usize {
        match self {
            Self::Control | Self::DataAbort => MAX_CONTROL_FRAME_BYTES,
            Self::DataChunk => MAX_DATA_CHUNK_BYTES,
            Self::DataEnd => SHA256_LEN,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Control(Vec<u8>),
    DataChunk(Vec<u8>),
    DataEnd([u8; SHA256_LEN]),
    DataAbort(String),
}

impl Frame {
    pub fn kind(&self) -> FrameKind {
        match self {
            Self::Control(_) => FrameKind::Control,
            Self::DataChunk(_) => FrameKind::DataChunk,
            Self::DataEnd(_) => FrameKind::DataEnd,
            Self::DataAbort(_) => FrameKind::DataAbort,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Ping,
    ListShares { after: Option<u64> },
    FetchShare { share_id: String },
    StopSharing,
}

impl Request {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if let Self::FetchShare { share_id } = self {
            validate_share_id(share_id)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Pong {
        server_instance_id: String,
    },
    Shares {
        server_instance_id: String,
        items: Vec<SharedItem>,
    },
    TransferReady {
        share_id: String,
        kind: ShareKind,
        size_bytes: Option<u64>,
        mime_type: Option<String>,
        display_name: Option<String>,
    },
    Stopped,
    Error {
        code: ErrorCode,
        message: String,
    },
}

impl Response {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::Pong { server_instance_id } => {
                if server_instance_id.trim().is_empty()
                    || server_instance_id.len() > MAX_SHARE_ID_BYTES
                {
                    return Err(ProtocolError::Validation(
                        "invalid server_instance_id".into(),
                    ));
                }
            }
            Self::Shares {
                server_instance_id,
                items,
            } => {
                if server_instance_id.trim().is_empty()
                    || server_instance_id.len() > MAX_SHARE_ID_BYTES
                {
                    return Err(ProtocolError::Validation(
                        "invalid server_instance_id".into(),
                    ));
                }
                for item in items {
                    item.validate()?;
                }
            }
            Self::TransferReady {
                share_id,
                display_name,
                mime_type,
                ..
            } => {
                validate_share_id(share_id)?;
                validate_optional_len("display_name", display_name, MAX_DISPLAY_NAME_BYTES)?;
                validate_optional_len("mime_type", mime_type, MAX_MIME_TYPE_BYTES)?;
            }
            Self::Stopped => {}
            Self::Error { message, .. } => {
                if message.len() > 4096 {
                    return Err(ProtocolError::Validation("error message too long".into()));
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SharedItem {
    pub id: String,
    pub created_at_unix_ms: u64,
    pub kind: ShareKind,
    pub display_name: Option<String>,
    pub mime_type: Option<String>,
    /// Exact byte size when known upfront (`Some(0)` is valid for empty files/text;
    /// `None` is permitted for dynamically generated Android streams like Contacts `.vcf`).
    pub size_bytes: Option<u64>,
}

impl SharedItem {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_share_id(&self.id)?;
        validate_optional_len("display_name", &self.display_name, MAX_DISPLAY_NAME_BYTES)?;
        validate_optional_len("mime_type", &self.mime_type, MAX_MIME_TYPE_BYTES)?;
        if self.kind == ShareKind::Text {
            match self.size_bytes {
                Some(sz) if sz <= MAX_TEXT_SHARE_BYTES as u64 => {}
                Some(sz) => {
                    return Err(ProtocolError::Validation(format!(
                        "text share size {sz} exceeds MAX_TEXT_SHARE_BYTES ({MAX_TEXT_SHARE_BYTES})"
                    )));
                }
                None => {
                    return Err(ProtocolError::Validation(
                        "text share must declare size_bytes".into(),
                    ));
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ShareKind {
    Text,
    File,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    UnsupportedVersion,
    AuthenticationRequired,
    AuthenticationFailed,
    InvalidRequest,
    NotFound,
    PermissionDenied,
    TransferTooLarge,
    IntegrityMismatch,
    Cancelled,
    Busy,
    Internal,
}

fn validate_share_id(id: &str) -> Result<(), ProtocolError> {
    let trimmed = id.trim();
    if trimmed.is_empty() || id.len() > MAX_SHARE_ID_BYTES {
        return Err(ProtocolError::Validation("invalid share_id length".into()));
    }
    if id.chars().any(|c| c.is_control()) {
        return Err(ProtocolError::Validation(
            "share_id must not contain control characters".into(),
        ));
    }
    Ok(())
}

fn validate_optional_len(
    field: &str,
    val: &Option<String>,
    max_bytes: usize,
) -> Result<(), ProtocolError> {
    if let Some(s) = val {
        if s.len() > max_bytes {
            return Err(ProtocolError::Validation(format!(
                "{field} length {} exceeds {max_bytes}",
                s.len()
            )));
        }
        if s.contains('\0') {
            return Err(ProtocolError::Validation(format!(
                "{field} must not contain NUL bytes"
            )));
        }
    }
    Ok(())
}

/// Writes a single bounded wire frame.
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &Frame,
) -> Result<(), ProtocolError> {
    let (kind, payload): (FrameKind, &[u8]) = match frame {
        Frame::Control(b) => (FrameKind::Control, b.as_slice()),
        Frame::DataChunk(b) => (FrameKind::DataChunk, b.as_slice()),
        Frame::DataEnd(digest) => (FrameKind::DataEnd, digest.as_slice()),
        Frame::DataAbort(msg) => (FrameKind::DataAbort, msg.as_bytes()),
    };
    let limit = kind.max_payload_len();
    if payload.len() > limit {
        return Err(ProtocolError::FrameTooLarge {
            kind,
            size: payload.len(),
            limit,
        });
    }
    if kind == FrameKind::DataEnd && payload.len() != SHA256_LEN {
        return Err(ProtocolError::InvalidDataEndLength(payload.len()));
    }

    let len_u32 = u32::try_from(payload.len()).map_err(|_| ProtocolError::FrameTooLarge {
        kind,
        size: payload.len(),
        limit,
    })?;

    let mut header = [0u8; FRAME_HEADER_LEN];
    header[0..4].copy_from_slice(&FRAME_MAGIC);
    header[4] = kind as u8;
    header[5..9].copy_from_slice(&len_u32.to_be_bytes());

    writer.write_all(&header).await?;
    if !payload.is_empty() {
        writer.write_all(payload).await?;
    }
    Ok(())
}

/// Reads a single bounded wire frame, validating magic, kind, and maximum size BEFORE allocating.
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Frame, ProtocolError> {
    let mut header = [0u8; FRAME_HEADER_LEN];
    reader.read_exact(&mut header).await?;

    if header[0..4] != FRAME_MAGIC {
        return Err(ProtocolError::InvalidMagic);
    }
    let kind = FrameKind::from_byte(header[4])?;
    let len = u32::from_be_bytes([header[5], header[6], header[7], header[8]]) as usize;
    let limit = kind.max_payload_len();
    if len > limit {
        return Err(ProtocolError::FrameTooLarge {
            kind,
            size: len,
            limit,
        });
    }
    if kind == FrameKind::DataEnd && len != SHA256_LEN {
        return Err(ProtocolError::InvalidDataEndLength(len));
    }

    let mut buf = vec![0u8; len];
    if len > 0 {
        reader.read_exact(&mut buf).await?;
    }

    match kind {
        FrameKind::Control => Ok(Frame::Control(buf)),
        FrameKind::DataChunk => Ok(Frame::DataChunk(buf)),
        FrameKind::DataEnd => {
            let mut digest = [0u8; SHA256_LEN];
            digest.copy_from_slice(&buf);
            Ok(Frame::DataEnd(digest))
        }
        FrameKind::DataAbort => {
            let msg = String::from_utf8_lossy(&buf).into_owned();
            Ok(Frame::DataAbort(msg))
        }
    }
}

pub async fn write_request<W: AsyncWrite + Unpin>(
    writer: &mut W,
    req: &Request,
) -> Result<(), ProtocolError> {
    req.validate()?;
    let bytes = serde_json::to_vec(req)?;
    write_frame(writer, &Frame::Control(bytes)).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn read_request<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Request, ProtocolError> {
    match read_frame(reader).await? {
        Frame::Control(bytes) => {
            let req: Request = serde_json::from_slice(&bytes)?;
            req.validate()?;
            Ok(req)
        }
        other => Err(ProtocolError::UnexpectedFrameKind {
            expected: FrameKind::Control,
            actual: other.kind(),
        }),
    }
}

pub async fn write_response<W: AsyncWrite + Unpin>(
    writer: &mut W,
    resp: &Response,
) -> Result<(), ProtocolError> {
    resp.validate()?;
    let bytes = serde_json::to_vec(resp)?;
    write_frame(writer, &Frame::Control(bytes)).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn read_response<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Response, ProtocolError> {
    match read_frame(reader).await? {
        Frame::Control(bytes) => {
            let resp: Response = serde_json::from_slice(&bytes)?;
            resp.validate()?;
            Ok(resp)
        }
        other => Err(ProtocolError::UnexpectedFrameKind {
            expected: FrameKind::Control,
            actual: other.kind(),
        }),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferSummary {
    pub bytes_transferred: u64,
    pub sha256_hex: String,
}

/// Streams raw payload bytes from `source` as bounded `DataChunk` frames followed by `DataEnd(sha256)`.
/// If `cancel` is set or `max_bytes` is exceeded, sends a `DataAbort` frame before returning an error.
pub async fn send_data_stream<R, W>(
    source: &mut R,
    sink: &mut W,
    max_bytes: u64,
    cancel: Option<&AtomicBool>,
) -> Result<TransferSummary, ProtocolError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut hasher = Sha256::new();
    let mut total: u64 = 0;
    let mut chunk = vec![0u8; 64 * 1024]; // 64 KiB read buffer <= MAX_DATA_CHUNK_BYTES

    loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            let _ = write_frame(sink, &Frame::DataAbort("cancelled by sender".into())).await;
            let _ = sink.flush().await;
            return Err(ProtocolError::Cancelled);
        }

        let n = source.read(&mut chunk).await?;
        if n == 0 {
            break;
        }

        total = total.saturating_add(n as u64);
        if total > max_bytes {
            let _ = write_frame(
                sink,
                &Frame::DataAbort("transfer exceeded size limit".into()),
            )
            .await;
            let _ = sink.flush().await;
            return Err(ProtocolError::TransferTooLarge {
                size: total,
                limit: max_bytes,
            });
        }

        hasher.update(&chunk[..n]);
        write_frame(sink, &Frame::DataChunk(chunk[..n].to_vec())).await?;
    }

    let digest_arr: [u8; SHA256_LEN] = hasher.finalize().into();
    write_frame(sink, &Frame::DataEnd(digest_arr)).await?;
    sink.flush().await?;

    Ok(TransferSummary {
        bytes_transferred: total,
        sha256_hex: hex::encode(digest_arr),
    })
}

/// Receives `DataChunk` frames into `dest` until `DataEnd(sha256)` arrives, enforcing `max_bytes`,
/// optional `expected_size`, cancellation, and end-to-end SHA-256 integrity verification.
pub async fn receive_data_stream<R, W, F>(
    source: &mut R,
    dest: &mut W,
    expected_size: Option<u64>,
    max_bytes: u64,
    cancel: Option<&AtomicBool>,
    mut on_progress: F,
) -> Result<TransferSummary, ProtocolError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    F: FnMut(u64, Option<u64>),
{
    if let Some(exp) = expected_size {
        if exp > max_bytes {
            return Err(ProtocolError::TransferTooLarge {
                size: exp,
                limit: max_bytes,
            });
        }
    }

    let mut hasher = Sha256::new();
    let mut total: u64 = 0;

    loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(ProtocolError::Cancelled);
        }

        match read_frame(source).await? {
            Frame::DataChunk(bytes) => {
                if bytes.is_empty() {
                    continue;
                }
                total = total.saturating_add(bytes.len() as u64);
                if total > max_bytes {
                    return Err(ProtocolError::TransferTooLarge {
                        size: total,
                        limit: max_bytes,
                    });
                }
                if let Some(exp) = expected_size {
                    if total > exp {
                        return Err(ProtocolError::SizeMismatch {
                            expected: exp,
                            actual: total,
                        });
                    }
                }
                hasher.update(&bytes);
                dest.write_all(&bytes).await?;
                on_progress(total, expected_size);
            }
            Frame::DataEnd(expected_digest) => {
                if let Some(exp) = expected_size {
                    if total != exp {
                        return Err(ProtocolError::SizeMismatch {
                            expected: exp,
                            actual: total,
                        });
                    }
                }
                let actual_digest: [u8; SHA256_LEN] = hasher.finalize().into();
                if actual_digest != expected_digest {
                    return Err(ProtocolError::IntegrityMismatch {
                        expected: hex::encode(expected_digest),
                        actual: hex::encode(actual_digest),
                    });
                }
                dest.flush().await?;
                return Ok(TransferSummary {
                    bytes_transferred: total,
                    sha256_hex: hex::encode(actual_digest),
                });
            }
            Frame::DataAbort(reason) => {
                return Err(ProtocolError::RemoteAborted(reason));
            }
            Frame::Control(_) => {
                return Err(ProtocolError::UnexpectedFrameKind {
                    expected: FrameKind::DataChunk,
                    actual: FrameKind::Control,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::io::Cursor;

    #[test]
    fn version_negotiation_handles_ranges_and_errors() {
        assert_eq!(negotiate_version(1, 1).unwrap(), 1);
        assert_eq!(negotiate_version(1, 5).unwrap(), 1);
        assert!(matches!(
            negotiate_version(2, 3),
            Err(ProtocolError::UnsupportedVersion { .. })
        ));
        assert!(matches!(
            negotiate_version(0, 1),
            Err(ProtocolError::Validation(_))
        ));
        assert!(matches!(
            negotiate_version(3, 2),
            Err(ProtocolError::Validation(_))
        ));
    }

    #[tokio::test]
    async fn control_messages_round_trip_with_framing() {
        let requests = vec![
            Request::Ping,
            Request::ListShares { after: Some(42) },
            Request::FetchShare {
                share_id: "share-001".into(),
            },
            Request::StopSharing,
        ];
        for req in requests {
            let mut buf = Vec::new();
            write_request(&mut buf, &req).await.unwrap();
            let mut cursor = Cursor::new(buf);
            let decoded = read_request(&mut cursor).await.unwrap();
            assert_eq!(decoded, req);
        }

        let responses = vec![
            Response::Pong {
                server_instance_id: "srv-1".into(),
            },
            Response::Shares {
                server_instance_id: "srv-1".into(),
                items: vec![SharedItem {
                    id: "item-1".into(),
                    created_at_unix_ms: 1000,
                    kind: ShareKind::File,
                    display_name: Some("photo.jpg".into()),
                    mime_type: Some("image/jpeg".into()),
                    size_bytes: Some(0), // 0-byte file supported!
                }],
            },
            Response::TransferReady {
                share_id: "item-1".into(),
                kind: ShareKind::File,
                size_bytes: None, // unknown-size stream supported!
                mime_type: Some("text/x-vcard".into()),
                display_name: Some("contact.vcf".into()),
            },
            Response::Stopped,
            Response::Error {
                code: ErrorCode::AuthenticationRequired,
                message: "password required".into(),
            },
        ];
        for resp in responses {
            let mut buf = Vec::new();
            write_response(&mut buf, &resp).await.unwrap();
            let mut cursor = Cursor::new(buf);
            let decoded = read_response(&mut cursor).await.unwrap();
            assert_eq!(decoded, resp);
        }
    }

    #[tokio::test]
    async fn oversized_frame_header_rejected_before_payload_read() {
        let mut header = [0u8; FRAME_HEADER_LEN];
        header[0..4].copy_from_slice(&FRAME_MAGIC);
        header[4] = FrameKind::Control as u8;
        let oversize = (MAX_CONTROL_FRAME_BYTES as u32) + 1;
        header[5..9].copy_from_slice(&oversize.to_be_bytes());

        let mut cursor = Cursor::new(header.to_vec());
        let err = read_frame(&mut cursor).await.unwrap_err();
        assert!(matches!(
            err,
            ProtocolError::FrameTooLarge {
                kind: FrameKind::Control,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn data_stream_verifies_sha256_zero_byte_and_detects_tampering() {
        // 0-byte stream
        let mut empty_src = Cursor::new(Vec::<u8>::new());
        let mut wire = Vec::new();
        let sent_empty = send_data_stream(&mut empty_src, &mut wire, 1024, None)
            .await
            .unwrap();
        assert_eq!(sent_empty.bytes_transferred, 0);

        let mut wire_reader = Cursor::new(wire);
        let mut out = Vec::new();
        let recv_empty =
            receive_data_stream(&mut wire_reader, &mut out, Some(0), 1024, None, |_, _| {})
                .await
                .unwrap();
        assert_eq!(recv_empty, sent_empty);
        assert!(out.is_empty());

        // Multi-chunk 200 KiB stream
        let payload: Vec<u8> = (0..(200 * 1024)).map(|i| (i % 251) as u8).collect();
        let mut src = Cursor::new(payload.clone());
        let mut wire2 = Vec::new();
        let sent = send_data_stream(&mut src, &mut wire2, 1024 * 1024, None)
            .await
            .unwrap();

        let mut reader_ok = Cursor::new(wire2.clone());
        let mut received = Vec::new();
        let summary = receive_data_stream(
            &mut reader_ok,
            &mut received,
            Some(payload.len() as u64),
            1024 * 1024,
            None,
            |_, _| {},
        )
        .await
        .unwrap();
        assert_eq!(summary, sent);
        assert_eq!(received, payload);

        // Flip 1 bit in payload -> must fail SHA-256 verification
        let mut tampered = wire2;
        tampered[FRAME_HEADER_LEN + 10] ^= 0x01;
        let mut reader_bad = Cursor::new(tampered);
        let mut bad_out = Vec::new();
        let err = receive_data_stream(
            &mut reader_bad,
            &mut bad_out,
            Some(payload.len() as u64),
            1024 * 1024,
            None,
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ProtocolError::IntegrityMismatch { .. }));
    }

    #[tokio::test]
    async fn data_stream_supports_cancellation_and_size_limit() {
        let cancel = AtomicBool::new(true);
        let mut src = Cursor::new(vec![1u8; 1024]);
        let mut wire = Vec::new();
        let err = send_data_stream(&mut src, &mut wire, 4096, Some(&cancel))
            .await
            .unwrap_err();
        assert!(matches!(err, ProtocolError::Cancelled));

        // Receiver sees RemoteAborted frame
        let mut reader = Cursor::new(wire);
        let mut dest = Vec::new();
        let recv_err = receive_data_stream(&mut reader, &mut dest, None, 4096, None, |_, _| {})
            .await
            .unwrap_err();
        assert!(matches!(recv_err, ProtocolError::RemoteAborted(_)));
    }

    #[tokio::test]
    async fn unknown_size_vcard_stream_and_midstream_eof_handling() {
        let vcard = b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:GrapheneOS User\r\nEND:VCARD\r\n".to_vec();
        let mut src = Cursor::new(vcard.clone());
        let mut wire = Vec::new();
        let sent = send_data_stream(&mut src, &mut wire, 65_536, None)
            .await
            .unwrap();

        // Unknown upfront size (`expected_size = None`) succeeds when DataEnd SHA-256 matches
        let mut reader = Cursor::new(wire.clone());
        let mut out = Vec::new();
        let recv = receive_data_stream(&mut reader, &mut out, None, 65_536, None, |_, exp| {
            assert_eq!(exp, None);
        })
        .await
        .unwrap();
        assert_eq!(recv, sent);
        assert_eq!(out, vcard);

        // Truncate wire stream before DataEnd frame (simulates sender profile killed mid-transfer)
        let truncated = wire[..wire.len() - 10].to_vec();
        let mut trunc_reader = Cursor::new(truncated);
        let mut trunc_out = Vec::new();
        let err = receive_data_stream(
            &mut trunc_reader,
            &mut trunc_out,
            None,
            65_536,
            None,
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ProtocolError::Io(_)));
    }

    proptest! {
        #[test]
        fn fuzz_arbitrary_bytes_never_panic_in_frame_or_control_parser(bytes in proptest::collection::vec(any::<u8>(), 0..2048)) {
            let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
            rt.block_on(async {
                let mut c1 = Cursor::new(bytes.clone());
                let _ = read_frame(&mut c1).await;

                let mut c2 = Cursor::new(bytes.clone());
                let _ = read_request(&mut c2).await;

                let mut c3 = Cursor::new(bytes);
                let _ = read_response(&mut c3).await;
            });
        }
    }
}
