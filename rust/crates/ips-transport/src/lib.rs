use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    Loopback,
    Lan,
    AndroidMediated,
    UserMediated,
}

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("transport is not implemented")]
    NotImplemented,
    #[error("permission is missing: {0}")]
    PermissionMissing(&'static str),
    #[error("connection failed: {0}")]
    Connection(String),
}

/// A connected bidirectional byte stream. Authentication and framing are
/// layered above this interface; concrete transports must not bypass policy.
pub trait ConnectedStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T> ConnectedStream for T where T: AsyncRead + AsyncWrite + Unpin + Send {}

pub trait Transport {
    fn kind(&self) -> TransportKind;
    fn is_available(&self) -> Result<(), TransportError>;
}
