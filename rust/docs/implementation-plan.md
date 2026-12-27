# Implementation Plan — GrapheneOS First Strategy

## Strategic Phasing

### Release 1 — GrapheneOS First (Primary Target: Google Pixel 10 Pro)
Ship a complete, secure, verified Rust + Slint application specifically for **GrapheneOS** on the Pixel 10 Pro (whatever Android version is installed on the target device), with zero Google Play Services dependencies and real cross-profile text & file sharing validated on hardware.

### Release 2 — Broader Android Compatibility (Deferred until Release 1 is validated)
Only after Release 1 is stable on GrapheneOS, separately evaluate and implement support for stock Google Android, other Android distributions, and broader Android 17+ distribution-specific transport/permission behaviors. Do not spend Release 1 time solving non-GrapheneOS quirks.

### Clean Multi-Transport Architecture Requirement
`ips-protocol`, `ips-crypto`, `ips-core`, and `ips-slint-ui` must remain 100% independent of GrapheneOS-specific or Android-distribution-specific transports. `ips-transport` defines clean traits so `GrapheneOsTransport` (Release 1), `StandardAndroidTransport` (Release 2), and `UserMediatedBundleTransport` (fallback) coexist cleanly.

---

## Package IDs & Repository Purity

- Upstream reference baseline (preserved on `main` at `4a5a86c676916a55939628da3594f960c76a2598`; removed from `rust-migration` per pure-Rust objective): `digital.ventral.ips`
- M2 GrapheneOS transport probe (completed & removed from `rust-migration`; empirical results archived in [`grapheneos-transport-results.md`](grapheneos-transport-results.md)): `digital.ventral.ips.probe`
- Release 1 Pure-Rust + Slint app (`android:hasCode="false"`, zero Kotlin/Java/Gradle, zero `.dex`): `digital.ventral.ips.rust`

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

### M6 — Pure-Rust Android Integration + Slint UI (`rust/app/slint-ui`, `android-rust/`)
- **100% Rust-only application codebase (`android:hasCode="false"`, zero Kotlin/Java files, zero `.dex` bytecode)**:
  - OS-built-in `android.app.NativeActivity` hosting `libips_slint_ui.so` (`cdylib`, `backend-android-activity-06`) and receiving `MAIN`/`LAUNCHER`, `ACTION_SEND`, `ACTION_SEND_MULTIPLE`, app shortcuts, and notification action `PendingIntent`s.
  - Pure-Rust JNI framework integration (`android_keystore.rs`, `android_content.rs`, `android_notifications.rs`, `android_jni.rs`): hardware-backed `AndroidKeyStore` AES-256-GCM key wrapping, `ContentResolver` metadata & zero-copy detached-FD streaming, `MediaStore.Downloads` (`IS_PENDING = 1` + Rust SHA-256 verification), `ClipboardManager`, `NotificationManager`, runtime permission requests, and POSIX `127.0.0.1` socket readiness probing.
  - Direct Android SDK APK packaging (`aapt2` + uncompressed `zip -0` + `zipalign -P 16 4` + `apksigner`) with zero Gradle/Kotlin/Java toolchain coupling and zero Google Play Services dependencies.
  - Documented AOSP `NativeActivity` OS boundaries (Path A): server runs in the `NativeActivity` process without a DEX `ForegroundService` subclass; file input uses Android's System Share Sheet (`ACTION_SEND` / `ACTION_SEND_MULTIPLE`) or Clipboard rather than `onActivityResult` document picking; remote share polling runs automatically on app launch/resume and manual refresh; notification actions route via `PendingIntent.getActivity` into `NativeActivity`.
- Complete Slint UI: Main screen (adaptive portrait/landscape, system/dark theme, GrapheneOS transport status), Settings screen (encryption, password, hide clipboard, port), diagnostics view.

### M7 — GrapheneOS Release 1 Verification & Production Hardening
- Real Pixel 10 Pro end-to-end tests across GrapheneOS profiles: text, URL, clipboard (text + image), single/multi-file, large files, 0-byte files, contacts (`.vcf`), profile switching, background kill/recovery, Airplane Mode, GrapheneOS Network permission grant/revoke.
- Fuzz testing, reproducible build verification, APK signing, GPL-3.0 compliance & attribution.

---

## Milestone Status Summary

- **M0 & M1 (Completed)**: Upstream baseline `4a5a86c676916a55939628da3594f960c76a2598` built unchanged; full feature & security audit recorded in [`repository-audit.md`](repository-audit.md).
- **M2 (Completed on Hardware)**: `tools/transport-probe` executed across GrapheneOS profiles (`0`, `10`, `14`) on Google Pixel 10 Pro (`blazer`, GrapheneOS `2026121600`, SDK 37); symmetric `INTERACT_ACROSS_USERS` + `am force-stop` requirement proven and recorded in [`grapheneos-transport-results.md`](grapheneos-transport-results.md).
- **M3 (Completed)**: `ips-protocol` + `ips-core` implemented with bounded `IPSF` framing, streaming SHA-256, `0`-byte & unknown-size stream support, atomic `.ips-part-*` writes, and `proptest` fuzzing.
- **M4 (Completed)**: `ips-crypto` implemented with Argon2id v0x13, ephemeral X25519+PSK mutual authentication, directional `ChaCha20-Poly1305` `EncryptedStream`, versioned password envelopes, and `proptest` fuzzing.
- **M5 (Completed)**: `ips-transport` implemented with `GrapheneOsLoopbackTransport`, `UserMediatedBundleTransport` offline encrypted bundle fallback, `StandardAndroidTransport` Release 2 placeholder, authenticated preemption, and concurrency/timeout bounds.
- **M6 (Completed & Hardware-Verified — Pure-Rust Path A)**: 100% Rust-only application (`ips-slint-ui` + `android-rust` with `android:hasCode="false"`, zero Kotlin/Java/Gradle files anywhere in repo, zero `.dex` bytecode) packaged directly via `aapt2` / `zipalign -P 16` / `apksigner` with 16 KB ELF alignment (NDK r30) and `.ShareReceiverActivity` `<activity-alias>`. Verified on Pixel 10 Pro (`58021FDCH00730`, GrapheneOS SDK 37) across `0`-byte, `image/png`, `text/x-vcard` `.vcf`, and `2.5 MiB` `content://` shares, fail-closed `SecurityException` rejection, and `STOP_LOCAL` teardown.
- **M7 (Completed)**: Security & memory-hygiene audit ([`security-review.md`](security-review.md)), large-file/interrupted-transfer/fuzz tests (`32/32` workspace tests), failed-share staging rollback, structured `IpsPureRust` JNI exception diagnostics, pinned `rust-toolchain.toml`, reproducible Release APK build config + env-var signing hook, GitHub Actions CI zero-Kotlin/Java/DEX gate, and `android-rust/grant-grapheneos-permissions.sh`.

---

## Release 2 (Post-Release 1)
- Evaluate stock Google Android and other distributions (including general Android 17+ restrictions) without disturbing the validated GrapheneOS implementation.
