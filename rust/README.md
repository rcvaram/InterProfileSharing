# ProfileBridge — Rust Workspace Guide

This directory contains the Cargo workspace for **ProfileBridge (`digital.ventral.ips.rust`)** — a 100% pure-Rust + Slint rewrite of [VentralDigital/InterProfileSharing](https://github.com/VentralDigital/InterProfileSharing) (`v1.2`) targeting **GrapheneOS** (Android 17+ / `SDK 37`, verified on Google Pixel 10 Pro).

For full end-user setup and troubleshooting instructions, see the root [`../README.md`](../README.md).

---

## Workspace Layout

```text
rust/
├── Cargo.toml                  # Workspace manifest (GPL-3.0-or-later, edition 2021, MSRV 1.82)
├── rust-toolchain.toml         # Pinned Rust 1.101.0 (rustfmt, clippy, aarch64-linux-android)
├── crates/
│   ├── ips-protocol/           # Protocol v1, version negotiation, bounded IPSF framing, streaming SHA-256
│   ├── ips-crypto/             # Argon2id v0x13 KDF, X25519+PSK mutual auth, directional ChaCha20-Poly1305 stream & envelopes
│   ├── ips-core/               # Thread-safe ShareRegistry, filename sanitization, 300 MiB MIME grouping, atomic `.ips-part-*` writes
│   └── ips-transport/          # Multi-transport traits: GrapheneOsLoopbackTransport, UserMediatedBundleTransport, StandardAndroidTransport (Release 2)
├── app/
│   └── slint-ui/               # AppEngine, Slint UI (`ui/main.slint`), Pure-Rust Android JNI (`libips_slint_ui.so`), desktop binary
└── docs/
    ├── repository-audit.md
    ├── android-17-transport-investigation.md
    ├── grapheneos-transport-results.md
    ├── implementation-plan.md
    ├── kotlin-usage-audit.md
    ├── option-a-java-android-host-migration-plan.md
    ├── rust-only-android-migration-plan.md
    └── security-review.md

../android-rust/                # Pure-Rust APK packaging (`android:hasCode="false"`, 0 Kotlin/Java/Gradle/DEX)
├── AndroidManifest.xml         # OS-built-in `android.app.NativeActivity` + `.ShareReceiverActivity` alias
├── build-android.sh            # 16 KB-aligned NDK r30 cross-compile + `aapt2` / `zipalign -P 16` / `apksigner`
├── grant-grapheneos-permissions.sh
└── res/                        # Declarative XML strings & launcher shortcuts only
```

---

## Pure-Rust Android JNI Modules (`app/slint-ui/src/`)

Compiled only on `#[cfg(target_os = "android")]` into `libips_slint_ui.so` (`cdylib`), with **zero** custom Java/Kotlin classes:

- [`app/slint-ui/src/android_jni.rs`](./app/slint-ui/src/android_jni.rs): `android_main` NDK entrypoint, `PureRustAndroidCallbacks`, JNI exception class capture (`finalize_jni_result`), `ACTION_SEND` / `ACTION_SEND_MULTIPLE` (`EXTRA_STREAM` + `ClipData`) routing, `ACTION_OPEN_DOCUMENT` picker dispatch via `InMemoryDexClassLoader`, `ClipboardManager` integration, and `IpsPureRust` `logcat` diagnostics.
- [`app/slint-ui/src/android_dex_picker.rs`](./app/slint-ui/src/android_dex_picker.rs): Pure-Rust Dalvik DEX `035` synthesizer (`PickerFragment extends android.app.Fragment implements java.lang.Runnable`), verified by AOSP `dexdump` in unit tests (zero `.java`/`.kt` files, zero `.dex` packaged in APK).
- [`app/slint-ui/src/android_keystore.rs`](./app/slint-ui/src/android_keystore.rs): Direct JNI bindings to `java.security.KeyStore` (`AndroidKeyStore`), `KeyGenerator`, `KeyGenParameterSpec$Builder`, and `Cipher` (`AES/GCM/NoPadding`) wrapping the 32-byte Argon2id master key in `noBackupFilesDir/wrapped_master_key_v1.bin`.
- [`app/slint-ui/src/android_content.rs`](./app/slint-ui/src/android_content.rs): `ContentResolver` metadata queries (`OpenableColumns`), fail-closed URI staging in `noBackupFilesDir/share_staging/`, detached `ParcelFileDescriptor` (`OwnedFd`) zero-copy readers, and verified `MediaStore.Downloads` (`IS_PENDING = 1` + Rust SHA-256 verification).
- [`app/slint-ui/src/android_notifications.rs`](./app/slint-ui/src/android_notifications.rs): `NotificationChannel`, `Notification$Builder`, `BigTextStyle`, and `PendingIntent.getActivity` (`FLAG_ACTIVITY_NEW_TASK | FLAG_ACTIVITY_MULTIPLE_TASK`) action routing.

---

## Developer Verification Commands

```bash
# Host formatting, 32 unit/integration/proptest tests, and strict Clippy
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings

# Cross-target Android Clippy (requires ANDROID_NDK_ROOT pointing to NDK 30.0.16248370)
cargo clippy -p ips-slint-ui --lib --target aarch64-linux-android -- -D warnings

# Build 16 KB-aligned zero-DEX Debug & Release APKs (run from repo root)
../android-rust/build-android.sh Debug
../android-rust/build-android.sh Release
```

---

## License

Licensed under **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)** — see [`../LICENSE`](../LICENSE).
