# Implementation Plan — GrapheneOS First Strategy

## Strategic Phasing

### Release 1 — GrapheneOS First (Primary Target: Google Pixel 10 Pro)
Ship a complete, secure, verified Rust + Slint application specifically for **GrapheneOS** on the Pixel 10 Pro (whatever Android version is installed on the target device), with zero Google Play Services dependencies and real cross-profile text & file sharing validated on hardware.

### Release 2 — Broader Android Compatibility (Deferred until Release 1 is validated)
Only after Release 1 is stable on GrapheneOS, separately evaluate and implement support for stock Google Android, other Android distributions, and broader Android 17+ distribution-specific transport/permission behaviors. Do not spend Release 1 time solving non-GrapheneOS quirks.

### Clean Multi-Transport Architecture Requirement
`ips-protocol`, `ips-crypto`, `ips-core`, and `ips-slint-ui` must remain 100% independent of GrapheneOS-specific or Android-distribution-specific transports. `ips-transport` defines clean traits so `GrapheneOsTransport` (Release 1), `StandardAndroidTransport` (Release 2), and `UserMediatedBundleTransport` (fallback) coexist cleanly.

---

## Side-by-Side Package IDs

- Original upstream Kotlin app (untouched): `digital.ventral.ips`
- M2 GrapheneOS transport probe: `digital.ventral.ips.probe`
- Release 1 Rust + Slint app: `digital.ventral.ips.rust`

---

## Release 1 Milestones

### M0 — Establish Baseline & Host Bootstrap
- Pin upstream commit SHA (`4a5a86c676916a55939628da3594f960c76a2598`).
- Install minimal `rustup` (`rustfmt`, `clippy`, `aarch64-linux-android`, `cargo-ndk`) and Android SDK/NDK.
- Verify `cargo fmt`, `cargo test`, `cargo clippy` on the Rust workspace.
- Build upstream APK unchanged (`./gradlew :app:assembleDebug`).
- Record Pixel 10 Pro GrapheneOS build fingerprint, Android SDK level, and user profile configuration via `adb`.

### M1 — Complete Source & Feature Audit
- Completed in `rust/docs/repository-audit.md` (every Kotlin class, XML resource, preference, intent filter, wire action, and security defect documented).

### M2 — GrapheneOS Cross-Profile Transport Probe (Highest Priority)
- Build standalone diagnostic APK (`tools/transport-probe/`, package `digital.ventral.ips.probe`) with zero file-sharing code.
- Experimentally test candidate transports across real GrapheneOS profiles on Pixel 10 Pro (Owner <-> Secondary User, Secondary <-> Secondary, Private Space / Work Profile if present).
- Verify GrapheneOS `Network` permission toggle behavior, profile background execution (`Allow running in background`), Airplane Mode, Wi-Fi on/off, and permission state.
- Record hard evidence in `rust/docs/grapheneos-transport-results.md` and lock in the Release 1 `GrapheneOsTransport` design.

### M3 — Rust Domain & Protocol (`ips-protocol`, `ips-core`)
- Typed protocol v1 with version negotiation, bounded length-prefixed framing (`MAX_CONTROL_FRAME_BYTES`, `MAX_DATA_CHUNK_BYTES`), streaming file transfers, unknown-size / 0-byte file support, and explicit error taxonomy.
- Thread-safe share registry, deduplication, cursor filtering, 300 MiB MIME grouping, path-traversal filename sanitization, settings validation, cancellation tokens, and background-interruption tracking.
- Unit, property, and fuzz tests.

### M4 — Rust Cryptography (`ips-crypto`)
- Versioned encrypted envelope.
- Argon2id password KDF with explicit parameters + Noise/X25519+PSK mutual authentication handshake (replay-proof, forward-secret, single shared-password UX preserved).
- Chunked AEAD with monotonic sequence nonces and AAD binding `(version, direction, seq, is_final)` to prevent reordering, duplication, reflection, and truncation.
- `zeroize` key hygiene, deterministic test vectors, tamper/wrong-password/truncation tests.

### M5 — GrapheneOS Transport Implementation (`ips-transport`)
- Implement `TransportBackend` trait and `GrapheneOsTransport` using only mechanisms validated by M2 (plus optional `UserMediatedBundleTransport` fallback).
- Strict connect/read/write timeouts, cancellation, bounded transfers, clear actionable GrapheneOS diagnostic errors.
- Host-side loopback integration tests and on-device cross-profile verification.

### M6 — Android Host Bridge + Slint UI (`android-rust/`, `rust/app/slint-ui`)
- Thin persistent Gradle host (`digital.ventral.ips.rust`, zero Google Play Services):
  - Headless `ShareTrampolineActivity` (`ACTION_SEND`, `ACTION_SEND_MULTIPLE`, shortcuts).
  - `MainActivity` hosting Slint `cdylib` (`backend-android-activity-06`).
  - `ServerForegroundService` (`dataSync`), `ClientReceiver`, zero-copy detached-FD `PlatformBridge` (`ContentResolver`, `MediaStore.Downloads` `IS_PENDING` + SHA-256 verification, `ClipboardManager`, `NotificationManager`, `AndroidKeyStore`).
- Complete Slint UI: Main screen (adaptive portrait/landscape, system/dark theme, GrapheneOS transport status), Settings screen (encryption, password, hide clipboard, port), diagnostics view.

### M7 — GrapheneOS Release 1 Verification & Production Hardening
- Real Pixel 10 Pro end-to-end tests across GrapheneOS profiles: text, URL, clipboard (text + image), single/multi-file, large files, 0-byte files, contacts (`.vcf`), profile switching, background kill/recovery, Airplane Mode, GrapheneOS Network permission grant/revoke.
- Fuzz testing, reproducible build verification, APK signing, GPL-3.0 compliance & attribution.

---

## Release 2 (Post-Release 1)
- Evaluate stock Google Android and other distributions (including general Android 17+ restrictions) without disturbing the validated GrapheneOS implementation.
