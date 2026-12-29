# Security Architecture & M7 Hardening Review

## 1. Scope & Threat Model

**Target Platform (Release 1)**: GrapheneOS (Android 17 / API 37, verified on Google Pixel 10 Pro `blazer`).

### Assets Protected
1. Shared plaintext, URLs, clipboard contents, and files (`content://` URIs, images, archives, `.vcf` contacts) crossing GrapheneOS user profile boundaries.
2. User-configured Sharing Password and derived 256-bit pairing master key (`KeyMaterial`).
3. Profile filesystem integrity (`noBackupFilesDir`, `MediaStore.Downloads`) and foreground service availability on `127.0.0.1:<port>`.

### Adversary Capabilities Considered
1. **Unprivileged Co-Resident App in Any Profile**: Any app granted GrapheneOS `Network` (`INTERNET`) shares the device loopback namespace within its own profile (and across profiles if that app somehow holds cross-user socket capability). When **Encryption** is enabled in ProfileBridge, co-resident local apps without the Sharing Password are treated as active network attackers on `127.0.0.1:<port>` capable of observing, injecting, replaying, reordering, reflecting, truncating, or flooding TCP connections.
2. **Malicious or Compromised Peer Profile / Untrusted Metadata**: Malicious `display_name` (`../../...`), NUL/control characters, lied `size_bytes`, oversized frame headers, or mid-transfer bit flips / truncation.
3. **Physical / ADB Log & Backup Exposure**: Accidental cloud/ADB backups of secrets or leakage of keys, URIs, and filenames into system `logcat`.

---

## 2. Upstream v1.2 Security Flaws Remediated

| ID | Upstream Defect (`VentralDigital/InterProfileSharing` v1.2) | Release 1 Rust Mitigation |
|---|---|---|
| `SEC-01` | Custom 2x `SHA-256` password KDF (`EncryptionUtils.deriveKey`) vulnerable to GPU brute-force | Replaced with **Argon2id v0x13** (`KdfParams::default()`: `64 MiB` RAM, `t = 3`, `p = 1`) with strict parameter bounds (`8 MiB ..= 512 MiB`) |
| `SEC-02` | Unauthenticated `SHUTDOWN` command allowed any local process to kill sharing | `StopSharing` runs *inside* the mutually authenticated `EncryptedStream` session; unauthenticated/wrong-password peers fail during handshake |
| `SEC-03` | No forward secrecy or peer authentication before serving metadata | Ephemeral **X25519 ECDH + 256-bit random nonces + Argon2id PSK** mixed via **HKDF-SHA256** with mutual constant-time (`subtle::ConstantTimeEq`) HMAC-SHA256 transcript confirmation |
| `SEC-04` | Potential silent downgrade between encrypted and plaintext modes | Handshake binds `auth_flag` into transcript hash; `Authenticated` and `Unauthenticated` modes strictly reject each other (`CryptoError::AuthenticationModeMismatch`) |
| `SEC-05` | Unbounded stream reads and lack of chunk-order / truncation binding | Two-layer bounded framing: `EncryptedStream` (`IPSC`, max `64 KiB` plaintext + 16B Poly1305 tag, directional keys, monotonic 64-bit sequence AAD) + protocol framing (`IPSF`, `64 KiB` control cap, `256 KiB` data chunk cap, `DataEnd(SHA-256)`) |
| `SEC-06` | Unverified / non-atomic downloads into `Downloads` | Receiver writes to `MediaStore.Downloads` with `IS_PENDING = 1` (or `.ips-part-*` sibling temp file on host), verifies exact byte count + **SHA-256** + `fsync`, and deletes the pending entry on any error |
| `SEC-07` | Path traversal risk on untrusted filenames | `ips_core::sanitize_filename` strips separators, control chars, leading dots, and `..` (verified via `proptest`); `android_content::open_detached_read_fd` enforces canonical path containment inside `noBackupFilesDir/share_staging/` |
| `SEC-08` | Deprecated `EncryptedSharedPreferences` dependency | Zero Kotlin/Java or third-party Android dependencies (`android:hasCode="false"`, zero `.dex`): 32-byte derived key is wrapped directly from Rust JNI using hardware-backed `AndroidKeyStore` `AES/GCM/NoPadding` (256-bit key, 96-bit IV, 128-bit tag) stored in `noBackupFilesDir` with `android:allowBackup="false"` |
| `SEC-09` | Silent fallback to transient URIs or swallowed JNI exceptions | `android_content::resolve_and_stage_uri` fails closed on `SecurityException` / I/O errors without ever falling back to an unstaged transient URI; `finalize_jni_result` captures thrown Java exception class names and propagates them as explicit Rust `Err` values to `IpsPureRust` logs and the Slint UI |

---

## 3. Memory Hygiene & Panic Elimination Audit

- **Zeroization**:
  - `KeyMaterial` derives `Zeroize` and `ZeroizeOnDrop` and implements a redacted `Debug` (`KeyMaterial([REDACTED])`).
  - Ephemeral X25519 secrets, HKDF IKM, directional session keys, `EncryptedStream` decrypted record buffers, and `tx_wire_buf` are wrapped in `Zeroizing` or explicitly `.zeroize()`d after drain.
  - JNI temporary key buffers (`Vec<u8>` in `android_jni.rs`) are zeroized immediately after copying into fixed `[u8; 32]`.
- **No Untrusted Runtime Panics**:
  - Audited all non-test library code across `ips-protocol`, `ips-core`, `ips-crypto`, `ips-transport`, and `ips-slint-ui`.
  - The only `.expect(...)` calls in production code are two compile-time invariants: 32-byte HMAC key initialization (`ips-crypto`) and `OnceLock` retrieval immediately after `.set(...)` (`android_jni.rs`).
  - Fuzz/property tests (`proptest`) verify `read_frame`, `read_request`, `read_response`, `sanitize_filename`, `open_password_envelope`, `server_handshake`, and `EncryptedStream` against arbitrary random byte streams.
- **File Descriptor Ownership**:
  - In `android_content.rs`, Rust detaches descriptors via `ParcelFileDescriptor.detachFd()` over JNI and immediately wraps them in `OwnedFd::from_raw_fd`, ensuring deterministic single-close semantics on all success and error paths.
- **Staging & Log Hygiene**:
  - Failed server startups (e.g., missing Android 17 `INTERACT_ACROSS_USERS` or GrapheneOS `Network` toggle) automatically roll back `ShareRegistry` and invoke `android_content::clear_staging` so private staged copies never linger.
  - Pure-Rust error paths avoid logging shared filenames, clipboard contents, or `content://` URI paths to `logcat`.

---

## 4. Residual Risks & Operational Boundaries

1. **Unencrypted Default Mode**: For upstream UX parity, fresh installs start with `encryption_enabled = false` until the user sets a Sharing Password (`>= 8` characters, automatically enabling encryption). Users sharing sensitive data on devices with untrusted apps granted `Network` permission **should configure a Sharing Password in Settings** on each participating profile.
2. **Manual ADB Permission Grant on Android 17+**: Because GrapheneOS / Android 17 enforces kernel eBPF UID isolation on `127.0.0.1` and `INTERACT_ACROSS_USERS` is a `signature|privileged|development` permission, users must grant it once via ADB (`./android-rust/grant-grapheneos-permissions.sh <uid1> <uid2>`). The app never attempts to bypass Android sandbox or SELinux policies.
3. **Pure-Rust Activity Process Lifecycle (`android:hasCode="false"`)**: Because AOSP provides no `NativeService` class without DEX bytecode, the `127.0.0.1` server runs inside the `android.app.NativeActivity` process rather than a DEX `ForegroundService`. Users should keep **ProfileBridge** open in recents when switching profiles; incoming files up to `300 MiB` are pre-verified (SHA-256) into `noBackupFilesDir/received_staging/` during polling so downloads remain reliable even after Android 17's `CachedAppOptimizer` freezes backgrounded profiles, and `ServerLifecycleMonitor` detects unexpected background kills within 5 minutes and posts actionable guidance.
4. **Release 2 Boundary**: Compatibility with stock Google Android or OEM distributions on Android 17+ has **not** been tested or claimed in Release 1.

---

## 5. GPL-3.0-or-later Compliance

- Root [`LICENSE`](../../LICENSE) preserves the upstream GNU General Public License v3.0.
- Every Cargo crate declares `license = "GPL-3.0-or-later"`.
- Zero proprietary SDKs, Google Play Services libraries, or telemetry frameworks are linked into `libips_slint_ui.so` or `digital.ventral.ips.rust`.
- `dependenciesInfo` and `vcsInfo` blocks are disabled in Release APK builds for F-Droid / GrapheneOS binary transparency.
