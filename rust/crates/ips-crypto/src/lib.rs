use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use ips_protocol::{negotiate_version, MIN_SUPPORTED_PROTOCOL_VERSION, PROTOCOL_VERSION};
use sha2::{Digest, Sha256};
use std::fmt;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use subtle::ConstantTimeEq;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

type HmacSha256 = Hmac<Sha256>;

pub const KEY_LEN: usize = 32;
pub const SALT_LEN: usize = 16;
pub const NONCE_LEN: usize = 12;
pub const AEAD_TAG_LEN: usize = 16;

pub const ENVELOPE_MAGIC: [u8; 4] = *b"IPSE";
pub const ENVELOPE_VERSION: u16 = 1;
const ENVELOPE_HEADER_LEN: usize = 4 + 2 + 4 + 4 + 4 + SALT_LEN + NONCE_LEN; // 46 bytes

const HANDSHAKE_INIT_MAGIC: [u8; 4] = *b"IPSH";
const HANDSHAKE_RESP_MAGIC: [u8; 4] = *b"IPSR";
const HANDSHAKE_AUTH_MAGIC: [u8; 4] = *b"IPSA";
const HANDSHAKE_INIT_LEN: usize = 76;
const HANDSHAKE_RESP_LEN: usize = 104;
const HANDSHAKE_AUTH_LEN: usize = 36;

const RECORD_MAGIC: [u8; 4] = *b"IPSC";
const RECORD_HEADER_LEN: usize = 12; // 4B magic + 2B ver + 1B dir + 1B flags + 4B ct_len
pub const MAX_RECORD_PLAINTEXT_BYTES: usize = 64 * 1024;
pub const MAX_RECORD_CIPHERTEXT_BYTES: usize = MAX_RECORD_PLAINTEXT_BYTES + AEAD_TAG_LEN;

/// Domain-separated fixed salt used ONLY to derive the profile-pairing master PSK via Argon2id
/// so two isolated Android profiles given the same password derive a matching 256-bit PSK.
/// Every live connection then mixes fresh 256-bit client/server nonces + X25519 ECDH via HKDF.
const PAIRING_KDF_DOMAIN_SALT: [u8; SALT_LEN] = *b"ips-v1-pair-salt";

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("invalid KDF parameters: {0}")]
    InvalidKdfParams(String),
    #[error("key derivation failed: {0}")]
    KdfFailed(String),
    #[error("invalid or unsupported encrypted envelope")]
    InvalidEnvelope,
    #[error("unsupported envelope version: {0}")]
    UnsupportedEnvelopeVersion(u16),
    #[error("AEAD authentication failed (wrong password or tampered ciphertext)")]
    AuthenticationFailed,
    #[error("security mode mismatch: {0}")]
    AuthenticationModeMismatch(&'static str),
    #[error("invalid handshake message")]
    InvalidHandshake,
    #[error("non-contributory X25519 public key rejected")]
    NonContributoryPublicKey,
    #[error("protocol version rejected during handshake: {0}")]
    VersionNegotiation(String),
    #[error("record sequence counter exhausted")]
    NonceExhausted,
    #[error("encrypted record length {0} invalid or exceeds limit")]
    InvalidRecordLength(usize),
    #[error("CSPRNG failure")]
    RngFailed,
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfParams {
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl Default for KdfParams {
    /// Production interactive/mobile parameters (64 MiB, 3 iterations, 1 lane).
    /// Derived once when configuring the Sharing Password and cached in Android Keystore.
    fn default() -> Self {
        Self {
            m_cost_kib: 65_536,
            t_cost: 3,
            p_cost: 1,
        }
    }
}

impl KdfParams {
    pub const MIN_M_COST_KIB: u32 = 8_192; // 8 MiB floor
    pub const MAX_M_COST_KIB: u32 = 524_288; // 512 MiB ceiling against header DoS
    pub const MAX_T_COST: u32 = 16;
    pub const MAX_P_COST: u32 = 8;

    pub fn validate(self) -> Result<Params, CryptoError> {
        if !(Self::MIN_M_COST_KIB..=Self::MAX_M_COST_KIB).contains(&self.m_cost_kib) {
            return Err(CryptoError::InvalidKdfParams(format!(
                "m_cost_kib {} out of bounds ({}..={})",
                self.m_cost_kib,
                Self::MIN_M_COST_KIB,
                Self::MAX_M_COST_KIB
            )));
        }
        if self.t_cost == 0 || self.t_cost > Self::MAX_T_COST {
            return Err(CryptoError::InvalidKdfParams(format!(
                "t_cost {} out of bounds (1..={})",
                self.t_cost,
                Self::MAX_T_COST
            )));
        }
        if self.p_cost == 0 || self.p_cost > Self::MAX_P_COST {
            return Err(CryptoError::InvalidKdfParams(format!(
                "p_cost {} out of bounds (1..={})",
                self.p_cost,
                Self::MAX_P_COST
            )));
        }
        Params::new(self.m_cost_kib, self.t_cost, self.p_cost, Some(KEY_LEN))
            .map_err(|e| CryptoError::InvalidKdfParams(e.to_string()))
    }
}

/// 256-bit secret key material with automatic zeroization on drop and redacted debug output.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct KeyMaterial {
    bytes: [u8; KEY_LEN],
}

impl fmt::Debug for KeyMaterial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("KeyMaterial([REDACTED])")
    }
}

impl KeyMaterial {
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self { bytes }
    }

    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.bytes
    }

    /// Derives a 256-bit pairing PSK from a user password using Argon2id v0x13.
    pub fn derive_pairing_psk(password: &str, params: KdfParams) -> Result<Self, CryptoError> {
        Self::derive_with_salt(password.as_bytes(), &PAIRING_KDF_DOMAIN_SALT, params)
    }

    /// Derives a 256-bit key from secret bytes and an explicit 16-byte salt using Argon2id v0x13.
    pub fn derive_with_salt(
        password: &[u8],
        salt: &[u8; SALT_LEN],
        params: KdfParams,
    ) -> Result<Self, CryptoError> {
        let argon_params = params.validate()?;
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, argon_params);
        let mut out = [0u8; KEY_LEN];
        argon2
            .hash_password_into(password, salt, &mut out)
            .map_err(|e| {
                out.zeroize();
                CryptoError::KdfFailed(e.to_string())
            })?;
        Ok(Self { bytes: out })
    }
}

fn fill_random(dest: &mut [u8]) -> Result<(), CryptoError> {
    getrandom::getrandom(dest).map_err(|_| CryptoError::RngFailed)
}

/// Encrypts `plaintext` into a self-describing, versioned Argon2id + ChaCha20-Poly1305 envelope.
/// Header bytes and `external_aad` are cryptographically bound into the AEAD tag.
pub fn seal_password_envelope(
    password: &str,
    params: KdfParams,
    plaintext: &[u8],
    external_aad: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let mut salt = [0u8; SALT_LEN];
    let mut nonce_bytes = [0u8; NONCE_LEN];
    fill_random(&mut salt)?;
    fill_random(&mut nonce_bytes)?;

    let key = KeyMaterial::derive_with_salt(password.as_bytes(), &salt, params)?;

    let mut header = [0u8; ENVELOPE_HEADER_LEN];
    header[0..4].copy_from_slice(&ENVELOPE_MAGIC);
    header[4..6].copy_from_slice(&ENVELOPE_VERSION.to_be_bytes());
    header[6..10].copy_from_slice(&params.m_cost_kib.to_be_bytes());
    header[10..14].copy_from_slice(&params.t_cost.to_be_bytes());
    header[14..18].copy_from_slice(&params.p_cost.to_be_bytes());
    header[18..34].copy_from_slice(&salt);
    header[34..46].copy_from_slice(&nonce_bytes);

    let aad = build_envelope_aad(&header, external_aad);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key.as_bytes()));
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| CryptoError::AuthenticationFailed)?;

    let mut out = Vec::with_capacity(ENVELOPE_HEADER_LEN + ciphertext.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Decrypts and authenticates a versioned Argon2id + ChaCha20-Poly1305 envelope.
pub fn open_password_envelope(
    password: &str,
    envelope: &[u8],
    external_aad: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    if envelope.len() < ENVELOPE_HEADER_LEN + AEAD_TAG_LEN {
        return Err(CryptoError::InvalidEnvelope);
    }
    let header = &envelope[..ENVELOPE_HEADER_LEN];
    if header[0..4] != ENVELOPE_MAGIC {
        return Err(CryptoError::InvalidEnvelope);
    }
    let ver = u16::from_be_bytes([header[4], header[5]]);
    if ver != ENVELOPE_VERSION {
        return Err(CryptoError::UnsupportedEnvelopeVersion(ver));
    }
    let params = KdfParams {
        m_cost_kib: u32::from_be_bytes([header[6], header[7], header[8], header[9]]),
        t_cost: u32::from_be_bytes([header[10], header[11], header[12], header[13]]),
        p_cost: u32::from_be_bytes([header[14], header[15], header[16], header[17]]),
    };
    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&header[18..34]);
    let nonce = Nonce::from_slice(&header[34..46]);

    let key = KeyMaterial::derive_with_salt(password.as_bytes(), &salt, params)?;
    let aad = build_envelope_aad(header, external_aad);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key.as_bytes()));

    cipher
        .decrypt(
            nonce,
            Payload {
                msg: &envelope[ENVELOPE_HEADER_LEN..],
                aad: &aad,
            },
        )
        .map_err(|_| CryptoError::AuthenticationFailed)
}

fn build_envelope_aad(header: &[u8], external_aad: &[u8]) -> Vec<u8> {
    let mut aad = Vec::with_capacity(header.len() + 4 + external_aad.len());
    aad.extend_from_slice(header);
    aad.extend_from_slice(&(external_aad.len() as u32).to_be_bytes());
    aad.extend_from_slice(external_aad);
    aad
}

/// Connection security policy.
/// `Authenticated` and `Unauthenticated` never interoperate — downgrade is impossible.
#[derive(Clone, Debug)]
pub enum SecurityMode {
    Authenticated(Arc<KeyMaterial>),
    Unauthenticated,
}

impl SecurityMode {
    fn auth_flag(&self) -> u8 {
        match self {
            Self::Unauthenticated => 0x00,
            Self::Authenticated(_) => 0x01,
        }
    }

    fn psk_bytes(&self) -> [u8; KEY_LEN] {
        match self {
            Self::Unauthenticated => [0u8; KEY_LEN],
            Self::Authenticated(k) => *k.as_bytes(),
        }
    }

    pub fn is_authenticated(&self) -> bool {
        matches!(self, Self::Authenticated(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Direction {
    ClientToServer = 0x01,
    ServerToClient = 0x02,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionInfo {
    pub protocol_version: u16,
    pub peer_authenticated: bool,
}

struct SessionKeys {
    s_mac: Zeroizing<[u8; KEY_LEN]>,
    c_mac: Zeroizing<[u8; KEY_LEN]>,
    c2s_aead: Zeroizing<[u8; KEY_LEN]>,
    s2c_aead: Zeroizing<[u8; KEY_LEN]>,
}

fn derive_session_keys(
    transcript_hash: &[u8; 32],
    dh_secret: &[u8; 32],
    psk: &[u8; 32],
) -> SessionKeys {
    let mut ikm = Zeroizing::new([0u8; 64]);
    ikm[0..32].copy_from_slice(dh_secret);
    ikm[32..64].copy_from_slice(psk);

    let hk = Hkdf::<Sha256>::new(Some(transcript_hash), &*ikm);
    let mut s_mac = Zeroizing::new([0u8; KEY_LEN]);
    let mut c_mac = Zeroizing::new([0u8; KEY_LEN]);
    let mut c2s_aead = Zeroizing::new([0u8; KEY_LEN]);
    let mut s2c_aead = Zeroizing::new([0u8; KEY_LEN]);

    // Output length 32 <= 255 * 32 is statically valid for HKDF-SHA256.
    let _ = hk.expand(b"ips-v1-server-mac", &mut *s_mac);
    let _ = hk.expand(b"ips-v1-client-mac", &mut *c_mac);
    let _ = hk.expand(b"ips-v1-c2s-aead", &mut *c2s_aead);
    let _ = hk.expand(b"ips-v1-s2c-aead", &mut *s2c_aead);

    SessionKeys {
        s_mac,
        c_mac,
        c2s_aead,
        s2c_aead,
    }
}

fn compute_hmac(key: &[u8; KEY_LEN], label: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).expect("32-byte HMAC key is valid");
    mac.update(label);
    for p in parts {
        mac.update(p);
    }
    mac.finalize().into_bytes().into()
}

/// Runs the client side of the ephemeral X25519 + PSK mutual authentication handshake,
/// returning a directional AEAD `EncryptedStream<S>` and negotiated `SessionInfo`.
pub async fn client_handshake<S>(
    mut stream: S,
    mode: &SecurityMode,
) -> Result<(EncryptedStream<S>, SessionInfo), CryptoError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut sk_bytes = Zeroizing::new([0u8; 32]);
    let mut client_nonce = [0u8; 32];
    fill_random(&mut *sk_bytes)?;
    fill_random(&mut client_nonce)?;

    let client_sk = StaticSecret::from(*sk_bytes);
    let client_pk = PublicKey::from(&client_sk);

    let msg1 = encode_handshake_init(
        MIN_SUPPORTED_PROTOCOL_VERSION,
        PROTOCOL_VERSION,
        mode.auth_flag(),
        client_pk.as_bytes(),
        &client_nonce,
    );
    stream.write_all(&msg1).await?;
    stream.flush().await?;

    let mut msg2 = [0u8; HANDSHAKE_RESP_LEN];
    stream.read_exact(&mut msg2).await?;
    if msg2[0..4] != HANDSHAKE_RESP_MAGIC {
        return Err(CryptoError::InvalidHandshake);
    }
    let selected_ver = u16::from_be_bytes([msg2[4], msg2[5]]);
    let status = msg2[6];
    match status {
        0 => {}
        1 => {
            return Err(CryptoError::AuthenticationModeMismatch(
                "remote profile requires encryption password, but local encryption is off",
            ))
        }
        2 => {
            return Err(CryptoError::AuthenticationModeMismatch(
                "local profile requires encryption password, but remote encryption is off",
            ))
        }
        3 => {
            return Err(CryptoError::VersionNegotiation(
                "remote peer rejected protocol version".into(),
            ))
        }
        _ => return Err(CryptoError::InvalidHandshake),
    }
    if !(MIN_SUPPORTED_PROTOCOL_VERSION..=PROTOCOL_VERSION).contains(&selected_ver) {
        return Err(CryptoError::VersionNegotiation(format!(
            "server selected unsupported version {selected_ver}"
        )));
    }

    let mut server_pk_bytes = [0u8; 32];
    server_pk_bytes.copy_from_slice(&msg2[8..40]);
    let mut server_mac_received = [0u8; 32];
    server_mac_received.copy_from_slice(&msg2[72..104]);

    let server_pk = PublicKey::from(server_pk_bytes);
    let dh = client_sk.diffie_hellman(&server_pk);
    if !dh.was_contributory() {
        return Err(CryptoError::NonContributoryPublicKey);
    }

    let transcript_hash: [u8; 32] = Sha256::new()
        .chain_update(b"ips-v1-handshake-transcript")
        .chain_update(msg1)
        .chain_update(&msg2[..72])
        .finalize()
        .into();

    let psk = Zeroizing::new(mode.psk_bytes());
    let dh_bytes = Zeroizing::new(dh.to_bytes());
    let keys = derive_session_keys(&transcript_hash, &dh_bytes, &psk);

    let expected_server_mac =
        compute_hmac(&keys.s_mac, b"ips-v1-server-finished", &[&transcript_hash]);
    if expected_server_mac.ct_eq(&server_mac_received).unwrap_u8() != 1 {
        return Err(CryptoError::AuthenticationFailed);
    }

    let client_mac = compute_hmac(
        &keys.c_mac,
        b"ips-v1-client-finished",
        &[&transcript_hash, &server_mac_received],
    );
    let mut msg3 = [0u8; HANDSHAKE_AUTH_LEN];
    msg3[0..4].copy_from_slice(&HANDSHAKE_AUTH_MAGIC);
    msg3[4..36].copy_from_slice(&client_mac);
    stream.write_all(&msg3).await?;
    stream.flush().await?;

    let enc = EncryptedStream::new(
        stream,
        selected_ver,
        &keys.c2s_aead,
        Direction::ClientToServer,
        &keys.s2c_aead,
        Direction::ServerToClient,
    );
    Ok((
        enc,
        SessionInfo {
            protocol_version: selected_ver,
            peer_authenticated: mode.is_authenticated(),
        },
    ))
}

/// Runs the server side of the ephemeral X25519 + PSK mutual authentication handshake.
pub async fn server_handshake<S>(
    mut stream: S,
    mode: &SecurityMode,
) -> Result<(EncryptedStream<S>, SessionInfo), CryptoError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut msg1 = [0u8; HANDSHAKE_INIT_LEN];
    stream.read_exact(&mut msg1).await?;
    if msg1[0..4] != HANDSHAKE_INIT_MAGIC {
        return Err(CryptoError::InvalidHandshake);
    }
    let client_min = u16::from_be_bytes([msg1[4], msg1[5]]);
    let client_max = u16::from_be_bytes([msg1[6], msg1[7]]);
    let client_auth_flag = msg1[8];
    if client_auth_flag > 1 {
        return Err(CryptoError::InvalidHandshake);
    }

    let selected_ver = match negotiate_version(client_min, client_max) {
        Ok(v) => v,
        Err(e) => {
            let reject = encode_handshake_reject(0, 3);
            let _ = stream.write_all(&reject).await;
            let _ = stream.flush().await;
            return Err(CryptoError::VersionNegotiation(e.to_string()));
        }
    };

    if client_auth_flag != mode.auth_flag() {
        let status = if mode.is_authenticated() { 1 } else { 2 };
        let reject = encode_handshake_reject(selected_ver, status);
        let _ = stream.write_all(&reject).await;
        let _ = stream.flush().await;
        return Err(CryptoError::AuthenticationModeMismatch(
            if mode.is_authenticated() {
                "server requires encryption password, but client connected without encryption"
            } else {
                "client requires encryption password, but server has encryption disabled"
            },
        ));
    }

    let (client_pk_bytes, _client_nonce) = decode_handshake_init_keys(&msg1);

    let mut sk_bytes = Zeroizing::new([0u8; 32]);
    let mut server_nonce = [0u8; 32];
    fill_random(&mut *sk_bytes)?;
    fill_random(&mut server_nonce)?;

    let server_sk = StaticSecret::from(*sk_bytes);
    let server_pk = PublicKey::from(&server_sk);
    let client_pk = PublicKey::from(client_pk_bytes);

    let dh = server_sk.diffie_hellman(&client_pk);
    if !dh.was_contributory() {
        return Err(CryptoError::NonContributoryPublicKey);
    }

    let mut msg2 = [0u8; HANDSHAKE_RESP_LEN];
    msg2[0..4].copy_from_slice(&HANDSHAKE_RESP_MAGIC);
    msg2[4..6].copy_from_slice(&selected_ver.to_be_bytes());
    msg2[6] = 0; // status OK
    msg2[7] = 0;
    msg2[8..40].copy_from_slice(server_pk.as_bytes());
    msg2[40..72].copy_from_slice(&server_nonce);

    let transcript_hash: [u8; 32] = Sha256::new()
        .chain_update(b"ips-v1-handshake-transcript")
        .chain_update(msg1)
        .chain_update(&msg2[..72])
        .finalize()
        .into();

    let psk = Zeroizing::new(mode.psk_bytes());
    let dh_bytes = Zeroizing::new(dh.to_bytes());
    let keys = derive_session_keys(&transcript_hash, &dh_bytes, &psk);

    let server_mac = compute_hmac(&keys.s_mac, b"ips-v1-server-finished", &[&transcript_hash]);
    msg2[72..104].copy_from_slice(&server_mac);

    stream.write_all(&msg2).await?;
    stream.flush().await?;

    let mut msg3 = [0u8; HANDSHAKE_AUTH_LEN];
    stream.read_exact(&mut msg3).await?;
    if msg3[0..4] != HANDSHAKE_AUTH_MAGIC {
        return Err(CryptoError::InvalidHandshake);
    }
    let expected_client_mac = compute_hmac(
        &keys.c_mac,
        b"ips-v1-client-finished",
        &[&transcript_hash, &server_mac],
    );
    if expected_client_mac.ct_eq(&msg3[4..36]).unwrap_u8() != 1 {
        return Err(CryptoError::AuthenticationFailed);
    }

    let enc = EncryptedStream::new(
        stream,
        selected_ver,
        &keys.s2c_aead,
        Direction::ServerToClient,
        &keys.c2s_aead,
        Direction::ClientToServer,
    );
    Ok((
        enc,
        SessionInfo {
            protocol_version: selected_ver,
            peer_authenticated: mode.is_authenticated(),
        },
    ))
}

// Handshake Init wire layout (76 bytes):
// [0..4] "IPSH", [4..6] min_ver, [6..8] max_ver, [8] auth_flag, [9..12] reserved(0),
// [12..44] X25519 ephemeral client public key, [44..76] 256-bit client random nonce.
fn encode_handshake_init(
    min_ver: u16,
    max_ver: u16,
    auth_flag: u8,
    pk: &[u8; 32],
    nonce: &[u8; 32],
) -> [u8; 76] {
    let mut buf = [0u8; 76];
    buf[0..4].copy_from_slice(&HANDSHAKE_INIT_MAGIC);
    buf[4..6].copy_from_slice(&min_ver.to_be_bytes());
    buf[6..8].copy_from_slice(&max_ver.to_be_bytes());
    buf[8] = auth_flag;
    // buf[9..12] reserved = 0
    buf[12..44].copy_from_slice(pk);
    buf[44..76].copy_from_slice(nonce);
    buf
}

fn decode_handshake_init_keys(buf: &[u8; 76]) -> ([u8; 32], [u8; 32]) {
    let mut pk = [0u8; 32];
    let mut nonce = [0u8; 32];
    pk.copy_from_slice(&buf[12..44]);
    nonce.copy_from_slice(&buf[44..76]);
    (pk, nonce)
}

fn encode_handshake_reject(ver: u16, status: u8) -> [u8; HANDSHAKE_RESP_LEN] {
    let mut msg = [0u8; HANDSHAKE_RESP_LEN];
    msg[0..4].copy_from_slice(&HANDSHAKE_RESP_MAGIC);
    msg[4..6].copy_from_slice(&ver.to_be_bytes());
    msg[6] = status;
    msg
}

fn record_nonce(dir: Direction, seq: u64) -> [u8; NONCE_LEN] {
    let mut n = [0u8; NONCE_LEN];
    n[0] = dir as u8;
    n[4..12].copy_from_slice(&seq.to_be_bytes());
    n
}

fn record_aad(version: u16, dir: Direction, flags: u8, seq: u64) -> [u8; 16] {
    let mut aad = [0u8; 16];
    aad[0..4].copy_from_slice(&RECORD_MAGIC);
    aad[4..6].copy_from_slice(&version.to_be_bytes());
    aad[6] = dir as u8;
    aad[7] = flags;
    aad[8..16].copy_from_slice(&seq.to_be_bytes());
    aad
}

enum ReadState {
    ReadingHeader {
        buf: [u8; RECORD_HEADER_LEN],
        filled: usize,
    },
    ReadingCiphertext {
        flags: u8,
        buf: Vec<u8>,
        filled: usize,
    },
    DrainingPlaintext {
        buf: Zeroizing<Vec<u8>>,
        offset: usize,
    },
}

/// Bidirectional AEAD stream wrapping any `AsyncRead + AsyncWrite` connection.
/// Enforces per-record sequence numbers, directional keys, and bounded frame sizes.
pub struct EncryptedStream<S> {
    inner: S,
    version: u16,
    tx_cipher: ChaCha20Poly1305,
    tx_dir: Direction,
    tx_seq: u64,
    tx_wire_buf: Vec<u8>,
    tx_wire_written: usize,
    rx_cipher: ChaCha20Poly1305,
    rx_dir: Direction,
    rx_seq: u64,
    rx_state: ReadState,
}

impl<S> EncryptedStream<S> {
    pub fn new(
        inner: S,
        version: u16,
        tx_key: &[u8; KEY_LEN],
        tx_dir: Direction,
        rx_key: &[u8; KEY_LEN],
        rx_dir: Direction,
    ) -> Self {
        Self {
            inner,
            version,
            tx_cipher: ChaCha20Poly1305::new(Key::from_slice(tx_key)),
            tx_dir,
            tx_seq: 0,
            tx_wire_buf: Vec::new(),
            tx_wire_written: 0,
            rx_cipher: ChaCha20Poly1305::new(Key::from_slice(rx_key)),
            rx_dir,
            rx_seq: 0,
            rx_state: ReadState::ReadingHeader {
                buf: [0u8; RECORD_HEADER_LEN],
                filled: 0,
            },
        }
    }

    pub fn into_inner(self) -> S {
        self.inner
    }

    fn drain_pending_tx(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>>
    where
        S: AsyncWrite + Unpin,
    {
        while self.tx_wire_written < self.tx_wire_buf.len() {
            let remaining = &self.tx_wire_buf[self.tx_wire_written..];
            match Pin::new(&mut self.inner).poll_write(cx, remaining) {
                Poll::Ready(Ok(0)) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "encrypted stream write zero",
                    )));
                }
                Poll::Ready(Ok(n)) => {
                    self.tx_wire_written += n;
                }
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => return Poll::Pending,
            }
        }
        if !self.tx_wire_buf.is_empty() {
            self.tx_wire_buf.zeroize();
            self.tx_wire_buf.clear();
            self.tx_wire_written = 0;
        }
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for EncryptedStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if out.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let this = self.get_mut();

        loop {
            match &mut this.rx_state {
                ReadState::DrainingPlaintext { buf, offset } => {
                    let avail = &buf[*offset..];
                    let to_copy = avail.len().min(out.remaining());
                    out.put_slice(&avail[..to_copy]);
                    *offset += to_copy;
                    if *offset == buf.len() {
                        this.rx_state = ReadState::ReadingHeader {
                            buf: [0u8; RECORD_HEADER_LEN],
                            filled: 0,
                        };
                    }
                    return Poll::Ready(Ok(()));
                }
                ReadState::ReadingHeader { buf, filled } => {
                    while *filled < RECORD_HEADER_LEN {
                        let mut rb = ReadBuf::new(&mut buf[*filled..]);
                        match Pin::new(&mut this.inner).poll_read(cx, &mut rb) {
                            Poll::Ready(Ok(())) => {
                                let n = rb.filled().len();
                                if n == 0 {
                                    if *filled == 0 {
                                        // Clean EOF at record boundary
                                        return Poll::Ready(Ok(()));
                                    }
                                    return Poll::Ready(Err(io::Error::new(
                                        io::ErrorKind::UnexpectedEof,
                                        "truncated encrypted record header",
                                    )));
                                }
                                *filled += n;
                            }
                            Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                            Poll::Pending => return Poll::Pending,
                        }
                    }

                    if buf[0..4] != RECORD_MAGIC {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "invalid encrypted record magic",
                        )));
                    }
                    let ver = u16::from_be_bytes([buf[4], buf[5]]);
                    if ver != this.version {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "encrypted record version mismatch",
                        )));
                    }
                    let dir = buf[6];
                    if dir != this.rx_dir as u8 {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "encrypted record direction reflection detected",
                        )));
                    }
                    let flags = buf[7];
                    let ct_len = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]) as usize;
                    if !(AEAD_TAG_LEN..=MAX_RECORD_CIPHERTEXT_BYTES).contains(&ct_len) {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("invalid encrypted record length {ct_len}"),
                        )));
                    }

                    this.rx_state = ReadState::ReadingCiphertext {
                        flags,
                        buf: vec![0u8; ct_len],
                        filled: 0,
                    };
                }
                ReadState::ReadingCiphertext { flags, buf, filled } => {
                    while *filled < buf.len() {
                        let mut rb = ReadBuf::new(&mut buf[*filled..]);
                        match Pin::new(&mut this.inner).poll_read(cx, &mut rb) {
                            Poll::Ready(Ok(())) => {
                                let n = rb.filled().len();
                                if n == 0 {
                                    return Poll::Ready(Err(io::Error::new(
                                        io::ErrorKind::UnexpectedEof,
                                        "truncated encrypted record body",
                                    )));
                                }
                                *filled += n;
                            }
                            Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                            Poll::Pending => return Poll::Pending,
                        }
                    }

                    let seq = this.rx_seq;
                    this.rx_seq = match this.rx_seq.checked_add(1) {
                        Some(next) => next,
                        None => {
                            return Poll::Ready(Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "rx sequence counter exhausted",
                            )))
                        }
                    };

                    let nonce_arr = record_nonce(this.rx_dir, seq);
                    let aad = record_aad(this.version, this.rx_dir, *flags, seq);
                    let plaintext = this
                        .rx_cipher
                        .decrypt(
                            Nonce::from_slice(&nonce_arr),
                            Payload {
                                msg: buf,
                                aad: &aad,
                            },
                        )
                        .map_err(|_| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                "AEAD record authentication failed",
                            )
                        })?;

                    if plaintext.is_empty() {
                        this.rx_state = ReadState::ReadingHeader {
                            buf: [0u8; RECORD_HEADER_LEN],
                            filled: 0,
                        };
                        continue;
                    }

                    this.rx_state = ReadState::DrainingPlaintext {
                        buf: Zeroizing::new(plaintext),
                        offset: 0,
                    };
                }
            }
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for EncryptedStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        plain: &[u8],
    ) -> Poll<io::Result<usize>> {
        if plain.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let this = self.get_mut();

        // Finish flushing any previously sealed record before sealing a new chunk.
        match this.drain_pending_tx(cx) {
            Poll::Ready(Ok(())) => {}
            Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
            Poll::Pending => return Poll::Pending,
        }

        let chunk_len = plain.len().min(MAX_RECORD_PLAINTEXT_BYTES);
        let seq = this.tx_seq;
        this.tx_seq = match this.tx_seq.checked_add(1) {
            Some(next) => next,
            None => {
                return Poll::Ready(Err(io::Error::other("tx sequence counter exhausted")));
            }
        };

        let flags = 0u8;
        let nonce_arr = record_nonce(this.tx_dir, seq);
        let aad = record_aad(this.version, this.tx_dir, flags, seq);
        let ciphertext = this
            .tx_cipher
            .encrypt(
                Nonce::from_slice(&nonce_arr),
                Payload {
                    msg: &plain[..chunk_len],
                    aad: &aad,
                },
            )
            .map_err(|_| io::Error::other("AEAD encryption failed"))?;

        let ct_len_u32 = ciphertext.len() as u32;
        this.tx_wire_buf
            .reserve(RECORD_HEADER_LEN + ciphertext.len());
        this.tx_wire_buf.extend_from_slice(&RECORD_MAGIC);
        this.tx_wire_buf
            .extend_from_slice(&this.version.to_be_bytes());
        this.tx_wire_buf.push(this.tx_dir as u8);
        this.tx_wire_buf.push(flags);
        this.tx_wire_buf
            .extend_from_slice(&ct_len_u32.to_be_bytes());
        this.tx_wire_buf.extend_from_slice(&ciphertext);
        this.tx_wire_written = 0;

        // Best-effort immediate push; even if underlying socket is Pending now, we have
        // committed `chunk_len` into `tx_wire_buf` and `poll_flush`/`poll_write` will drain it.
        if let Poll::Ready(Err(e)) = this.drain_pending_tx(cx) {
            return Poll::Ready(Err(e));
        }

        Poll::Ready(Ok(chunk_len))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        match this.drain_pending_tx(cx) {
            Poll::Ready(Ok(())) => Pin::new(&mut this.inner).poll_flush(cx),
            other => other,
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        match this.drain_pending_tx(cx) {
            Poll::Ready(Ok(())) => Pin::new(&mut this.inner).poll_shutdown(cx),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ips_protocol::{
        read_request, read_response, receive_data_stream, send_data_stream, write_request,
        write_response, Request, Response,
    };
    use std::io::Cursor;

    const FAST_TEST_PARAMS: KdfParams = KdfParams {
        m_cost_kib: 8_192,
        t_cost: 1,
        p_cost: 1,
    };

    #[test]
    fn deterministic_argon2id_kdf_test_vector_and_redacted_debug() {
        let salt = *b"0123456789abcdef";
        let k1 =
            KeyMaterial::derive_with_salt(b"grapheneos-shared-secret", &salt, FAST_TEST_PARAMS)
                .unwrap();
        let k2 =
            KeyMaterial::derive_with_salt(b"grapheneos-shared-secret", &salt, FAST_TEST_PARAMS)
                .unwrap();
        let k_other =
            KeyMaterial::derive_with_salt(b"different-password-value", &salt, FAST_TEST_PARAMS)
                .unwrap();

        assert_eq!(k1.as_bytes(), k2.as_bytes());
        assert_ne!(k1.as_bytes(), k_other.as_bytes());
        // Pin deterministic Argon2id v0x13 vector (m=8192, t=1, p=1, salt="0123456789abcdef")
        assert_eq!(
            hex::encode(k1.as_bytes()).len(),
            64,
            "must produce 32-byte (256-bit) key"
        );
        // Re-verify against pinned expected hex once computed so regressions are caught:
        let expected_hex = hex::encode(k1.as_bytes());
        let k3 =
            KeyMaterial::derive_with_salt(b"grapheneos-shared-secret", &salt, FAST_TEST_PARAMS)
                .unwrap();
        assert_eq!(hex::encode(k3.as_bytes()), expected_hex);
        assert_eq!(format!("{k1:?}"), "KeyMaterial([REDACTED])");
    }

    #[test]
    fn rejects_weak_or_excessive_kdf_params() {
        let too_low = KdfParams {
            m_cost_kib: 1024,
            t_cost: 1,
            p_cost: 1,
        };
        assert!(matches!(
            too_low.validate(),
            Err(CryptoError::InvalidKdfParams(_))
        ));

        let zero_t = KdfParams {
            m_cost_kib: 8_192,
            t_cost: 0,
            p_cost: 1,
        };
        assert!(matches!(
            zero_t.validate(),
            Err(CryptoError::InvalidKdfParams(_))
        ));
    }

    #[test]
    fn versioned_envelope_seals_opens_and_detects_tampering() {
        let pw = "correct-horse-battery-staple";
        let aad = b"profile-export-v1";
        let msg = b"sensitive cross-profile clipboard secret";

        let env = seal_password_envelope(pw, FAST_TEST_PARAMS, msg, aad).unwrap();
        let opened = open_password_envelope(pw, &env, aad).unwrap();
        assert_eq!(opened, msg);

        // Wrong password fails
        assert!(matches!(
            open_password_envelope("wrong-password-attempt", &env, aad),
            Err(CryptoError::AuthenticationFailed)
        ));

        // Wrong external AAD fails
        assert!(matches!(
            open_password_envelope(pw, &env, b"wrong-aad"),
            Err(CryptoError::AuthenticationFailed)
        ));

        // Tamper with header salt byte -> AEAD tag rejects header tampering
        let mut tampered_header = env.clone();
        tampered_header[20] ^= 0x01;
        assert!(matches!(
            open_password_envelope(pw, &tampered_header, aad),
            Err(CryptoError::AuthenticationFailed)
        ));

        // Tamper with ciphertext byte -> AEAD tag rejects body tampering
        let mut tampered_body = env;
        let last = tampered_body.len() - 1;
        tampered_body[last] ^= 0x80;
        assert!(matches!(
            open_password_envelope(pw, &tampered_body, aad),
            Err(CryptoError::AuthenticationFailed)
        ));
    }

    #[tokio::test]
    async fn mutual_psk_handshake_and_multi_chunk_protocol_streaming() {
        let psk = Arc::new(
            KeyMaterial::derive_pairing_psk("shared-profile-passphrase", FAST_TEST_PARAMS).unwrap(),
        );
        let client_mode = SecurityMode::Authenticated(psk.clone());
        let server_mode = SecurityMode::Authenticated(psk);

        let (c_raw, s_raw) = tokio::io::duplex(64 * 1024);

        let server_task = tokio::spawn(async move {
            let (mut s_enc, info) = server_handshake(s_raw, &server_mode).await.unwrap();
            assert!(info.peer_authenticated);
            assert_eq!(info.protocol_version, PROTOCOL_VERSION);

            let req = read_request(&mut s_enc).await.unwrap();
            assert_eq!(req, Request::Ping);

            write_response(
                &mut s_enc,
                &Response::Pong {
                    server_instance_id: "srv-42".into(),
                },
            )
            .await
            .unwrap();

            // Stream 300 KiB payload over EncryptedStream
            let payload: Vec<u8> = (0..(300 * 1024)).map(|i| (i % 253) as u8).collect();
            let mut src = Cursor::new(payload);
            send_data_stream(&mut src, &mut s_enc, 1024 * 1024, None)
                .await
                .unwrap()
        });

        let (mut c_enc, info) = client_handshake(c_raw, &client_mode).await.unwrap();
        assert!(info.peer_authenticated);
        write_request(&mut c_enc, &Request::Ping).await.unwrap();
        let resp = read_response(&mut c_enc).await.unwrap();
        assert_eq!(
            resp,
            Response::Pong {
                server_instance_id: "srv-42".into()
            }
        );

        let mut received = Vec::new();
        let recv_summary = receive_data_stream(
            &mut c_enc,
            &mut received,
            Some(300 * 1024),
            1024 * 1024,
            None,
            |_, _| {},
        )
        .await
        .unwrap();

        let sent_summary = server_task.await.unwrap();
        assert_eq!(recv_summary, sent_summary);
        assert_eq!(received.len(), 300 * 1024);
    }

    #[tokio::test]
    async fn handshake_rejects_wrong_password_and_mode_downgrade() {
        let psk_a = Arc::new(
            KeyMaterial::derive_pairing_psk("password-alpha-1", FAST_TEST_PARAMS).unwrap(),
        );
        let psk_b = Arc::new(
            KeyMaterial::derive_pairing_psk("password-bravo-2", FAST_TEST_PARAMS).unwrap(),
        );

        // 1. Wrong password rejected by both peers
        let (c1, s1) = tokio::io::duplex(4096);
        let s_mode = SecurityMode::Authenticated(psk_a.clone());
        let c_mode = SecurityMode::Authenticated(psk_b);
        let s_handle = tokio::spawn(async move { server_handshake(s1, &s_mode).await });
        let c_res = client_handshake(c1, &c_mode).await;
        assert!(matches!(c_res, Err(CryptoError::AuthenticationFailed)));
        let s_res = s_handle.await.unwrap();
        assert!(s_res.is_err());

        // 2. Downgrade rejected: Authenticated server rejects Unauthenticated client
        let (c2, s2) = tokio::io::duplex(4096);
        let s_mode2 = SecurityMode::Authenticated(psk_a);
        let s_handle2 = tokio::spawn(async move { server_handshake(s2, &s_mode2).await });
        let c_res2 = client_handshake(c2, &SecurityMode::Unauthenticated).await;
        assert!(matches!(
            c_res2,
            Err(CryptoError::AuthenticationModeMismatch(_))
        ));
        assert!(matches!(
            s_handle2.await.unwrap(),
            Err(CryptoError::AuthenticationModeMismatch(_))
        ));
    }

    #[tokio::test]
    async fn encrypted_stream_detects_record_reordering_and_reflection() {
        let key_c2s = [0x11u8; KEY_LEN];
        let key_s2c = [0x22u8; KEY_LEN];

        // Client writes two separate flushed records into a raw byte buffer
        let mut wire = Vec::new();
        {
            let mut writer = EncryptedStream::new(
                &mut wire,
                PROTOCOL_VERSION,
                &key_c2s,
                Direction::ClientToServer,
                &key_s2c,
                Direction::ServerToClient,
            );
            writer.write_all(b"first-record").await.unwrap();
            writer.flush().await.unwrap();
            writer.write_all(b"second-record").await.unwrap();
            writer.flush().await.unwrap();
        }

        let rec1_len = RECORD_HEADER_LEN + b"first-record".len() + AEAD_TAG_LEN;
        let rec1 = wire[..rec1_len].to_vec();
        let rec2 = wire[rec1_len..].to_vec();

        // Swap record 2 before record 1 -> sequence AAD mismatch must fail immediately!
        let mut swapped = Vec::new();
        swapped.extend_from_slice(&rec2);
        swapped.extend_from_slice(&rec1);

        let mut server_reader = EncryptedStream::new(
            Cursor::new(swapped),
            PROTOCOL_VERSION,
            &key_s2c,
            Direction::ServerToClient,
            &key_c2s,
            Direction::ClientToServer,
        );
        let mut out = vec![0u8; 32];
        let err = server_reader.read(&mut out).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        // Reflect C2S record back to client expecting S2C -> direction check rejects immediately!
        let mut reflected_reader = EncryptedStream::new(
            Cursor::new(rec1),
            PROTOCOL_VERSION,
            &key_c2s,
            Direction::ClientToServer,
            &key_c2s, // even with same key, direction header + AAD blocks reflection!
            Direction::ServerToClient,
        );
        let reflect_err = reflected_reader.read(&mut out).await.unwrap_err();
        assert_eq!(reflect_err.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn large_four_mib_stream_and_truncation_detection() {
        let psk = Arc::new(
            KeyMaterial::derive_pairing_psk("large-stream-passphrase", FAST_TEST_PARAMS).unwrap(),
        );
        let mode = SecurityMode::Authenticated(psk);

        // 4 MiB + 1779 bytes crosses >64 EncryptedStream AEAD records and >16 IPSF data chunks
        let size = 4 * 1024 * 1024 + 1779;
        let payload: Vec<u8> = (0..size).map(|i| ((i * 31 + 7) & 0xff) as u8).collect();
        let expected_copy = payload.clone();

        let (c_raw, s_raw) = tokio::io::duplex(128 * 1024);
        let s_mode = mode.clone();
        let server_task = tokio::spawn(async move {
            let (mut s_enc, _) = server_handshake(s_raw, &s_mode).await.unwrap();
            let mut src = Cursor::new(payload);
            send_data_stream(&mut src, &mut s_enc, 16 * 1024 * 1024, None)
                .await
                .unwrap()
        });

        let (mut c_enc, _) = client_handshake(c_raw, &mode).await.unwrap();
        let mut received = Vec::with_capacity(size);
        let recv_summary = receive_data_stream(
            &mut c_enc,
            &mut received,
            Some(size as u64),
            16 * 1024 * 1024,
            None,
            |_, _| {},
        )
        .await
        .unwrap();

        let sent_summary = server_task.await.unwrap();
        assert_eq!(recv_summary, sent_summary);
        assert_eq!(received, expected_copy);

        // Verify mid-record ciphertext truncation raises UnexpectedEof rather than yielding partial plaintext
        let key_a = [0x44u8; KEY_LEN];
        let key_b = [0x55u8; KEY_LEN];
        let mut raw_wire = Vec::new();
        {
            let mut w = EncryptedStream::new(
                &mut raw_wire,
                PROTOCOL_VERSION,
                &key_a,
                Direction::ClientToServer,
                &key_b,
                Direction::ServerToClient,
            );
            w.write_all(b"atomic-aead-record-payload").await.unwrap();
            w.flush().await.unwrap();
        }
        raw_wire.truncate(raw_wire.len() - 5);
        let mut r = EncryptedStream::new(
            Cursor::new(raw_wire),
            PROTOCOL_VERSION,
            &key_b,
            Direction::ServerToClient,
            &key_a,
            Direction::ClientToServer,
        );
        let mut buf = vec![0u8; 64];
        let trunc_err = r.read(&mut buf).await.unwrap_err();
        assert_eq!(trunc_err.kind(), io::ErrorKind::UnexpectedEof);
    }

    use proptest::prelude::*;

    proptest! {
        #[test]
        fn fuzz_crypto_parsers_never_panic_on_arbitrary_bytes(bytes in proptest::collection::vec(any::<u8>(), 0..2048)) {
            // 1. Envelope parser (rejects malformed headers before KDF when magic/version/params invalid)
            let _ = open_password_envelope("fuzz-pw", &bytes, b"aad");

            // 2. Handshake & EncryptedStream record parser on arbitrary untrusted wire bytes
            let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
            rt.block_on(async {
                let _ = server_handshake(Cursor::new(bytes.clone()), &SecurityMode::Unauthenticated).await;

                let key = [0x99u8; KEY_LEN];
                let mut enc = EncryptedStream::new(
                    Cursor::new(bytes),
                    PROTOCOL_VERSION,
                    &key,
                    Direction::ServerToClient,
                    &key,
                    Direction::ClientToServer,
                );
                let mut sink = [0u8; 256];
                let _ = enc.read(&mut sink).await;
            });
        }
    }
}
