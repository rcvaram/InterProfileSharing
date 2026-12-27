// Cryptography intentionally not implemented in the scaffold.
// First agree a versioned envelope, KDF parameters, nonce strategy,
// key separation, and compatibility/migration policy.

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("cryptographic format is not implemented")]
    NotImplemented,
}

pub struct KeyMaterial {
    // Keep secret bytes private. Add zeroization when concrete key handling lands.
    _private: (),
}
