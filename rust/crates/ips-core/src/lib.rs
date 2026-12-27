use ips_protocol::{ShareKind, SharedItem};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CoreError {
    #[error("share identifier must not be empty")]
    EmptyShareId,
    #[error("file share must have a size")]
    MissingFileSize,
}

pub fn validate_share(item: &SharedItem) -> Result<(), CoreError> {
    if item.id.trim().is_empty() {
        return Err(CoreError::EmptyShareId);
    }
    if item.kind == ShareKind::File && item.size_bytes.is_none() {
        return Err(CoreError::MissingFileSize);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_id() {
        let item = SharedItem {
            id: " ".into(),
            created_at_unix_ms: 0,
            kind: ShareKind::Text,
            display_name: None,
            mime_type: None,
            size_bytes: None,
        };
        assert_eq!(validate_share(&item), Err(CoreError::EmptyShareId));
    }
}
