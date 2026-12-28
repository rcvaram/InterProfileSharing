# ProfileBridge — Rust + Slint for GrapheneOS

> [!IMPORTANT]
> **Android 17+ / GrapheneOS Cross-Profile Requirement:** Android 17's kernel `netd` eBPF filter blocks cross-profile `127.0.0.1` loopback traffic by default. For **ProfileBridge** (`digital.ventral.ips.rust`) to communicate between GrapheneOS user profiles, grant `android.permission.INTERACT_ACROSS_USERS` once via ADB in **each participating profile** using [`./android-rust/grant-grapheneos-permissions.sh`](./android-rust/grant-grapheneos-permissions.sh) (see [GrapheneOS Installation & Setup](#grapheneos-installation--one-time-setup)).

**ProfileBridge** enables fast, offline, cryptographically authenticated sharing of **files, text, links, and clipboard contents** between isolated Android user profiles on **GrapheneOS** — without cloud services, external servers, USB drives, or Google Play Services.

This repository is a **100% pure-Rust + Slint** implementation of [VentralDigital/InterProfileSharing](https://github.com/VentralDigital/InterProfileSharing) (`v1.2`), verified on **Google Pixel 10 Pro (`blazer`, GrapheneOS Android 17 / SDK 37)**.

- **Zero Kotlin or Java source files** anywhere in the repository (enforced in CI).
- **Zero Gradle scripts or JVM bytecode** (`android:hasCode="false"`, **0 `.dex` files** in the packaged APK).
- **16 KB (`0x4000`) ELF & ZIP page-aligned** ARM64 native binary (`libips_slint_ui.so`) packaged directly with Android SDK `aapt2`, `zipalign -P 16`, and `apksigner`.

---

## Features

- **Share Single & Multiple Files**: Select one or multiple files directly in-app via Android's **Document Picker** (`ACTION_OPEN_DOCUMENT`, powered by a pure-Rust runtime-synthesized `InMemoryDexClassLoader` `Fragment` with zero `.dex` files in the APK) or share any file type (`0`-byte empty files, photos, archives, PDFs, Contacts `.vcf` streams, multi-megabyte binaries) from GrapheneOS Files, Gallery, Contacts, or any app via Android's **System Share Sheet** (`ACTION_SEND` / `ACTION_SEND_MULTIPLE`).
- **Share Text & URLs**: Send text or links directly from the Slint UI or from any browser/app's Share menu.
- **Share Clipboard**: One-tap sharing of current clipboard text, URLs, or copied `content://` media URIs, plus an optional **Hide clipboard/text in notifications** privacy mode.
- **Smart Incoming Notifications**:
  - Text shares offer **Copy to Clipboard** and **Share via…**.
  - File shares offer **Add to Downloads** and **Download & Share…** (grouping multiple files of the same MIME type up to `300 MiB` with determinate progress).
  - Atomic `MediaStore.Downloads` writes (`IS_PENDING = 1` until full **SHA-256** digest & byte count are verified in Rust; automatically deleted on any error).
- **Remote Server Control**: Stop an active sharing session from either the sending profile or the receiving profile (**Stop Remote** / notification **Stop Sharing**).
- **Modern Cryptography**:
  - **Argon2id v0x13** (`64 MiB` RAM, `t = 3`, `p = 1`) password key derivation, wrapped at rest with hardware-backed **`AndroidKeyStore` AES-256-GCM** in `noBackupFilesDir` (`android:allowBackup="false"`).
  - Ephemeral **X25519 ECDH + 256-bit random nonces + PSK** mutual **HMAC-SHA256** handshake (forward-secret, replay-proof, strict zero-downgrade between encrypted and unencrypted modes).
  - Directional **ChaCha20-Poly1305** chunked record stream (`EncryptedStream`) with 64-bit monotonic sequence nonces and header/direction AAD.

---

## Repository Structure

```text
.
├── .github/workflows/
│   ├── rust-android-ci.yml         # CI: Rust tests/Clippy, desktop & 0-DEX APK builds
│   └── android-release.yml         # Main-branch SemVer release: signed ARM64 APK + GitHub Release
├── android-rust/                   # Declarative pure-Rust Android APK packaging (android:hasCode="false")
│   ├── AndroidManifest.xml         # Built-in android.app.NativeActivity + .ShareReceiverActivity alias
│   ├── build-android.sh            # NDK r30 locked build + aapt2 + zipalign -P 16 + apksigner
│   ├── grant-grapheneos-permissions.sh
│   └── res/                        # XML strings and launcher shortcuts
├── rust/
│   ├── Cargo.toml                  # Cargo workspace (GPL-3.0-or-later, edition 2021, MSRV 1.82)
│   ├── rust-toolchain.toml         # Pinned Rust 1.101.0 (rustfmt, clippy, aarch64-linux-android)
│   ├── crates/
│   │   ├── ips-protocol/           # Protocol v1, version negotiation, bounded IPSF framing, streaming SHA-256
│   │   ├── ips-crypto/             # Argon2id KDF, X25519+PSK mutual auth, ChaCha20-Poly1305 stream & envelopes
│   │   ├── ips-core/               # ShareRegistry, path-traversal sanitization, 300 MiB grouping, atomic .ips-part-* I/O
│   │   └── ips-transport/          # GrapheneOsLoopbackTransport, UserMediatedBundleTransport, StandardAndroidTransport
│   ├── app/
│   │   └── slint-ui/               # AppEngine, Slint UI (ui/main.slint), Pure-Rust JNI modules, desktop binary
│   └── docs/                       # Architecture audits, GrapheneOS hardware probe results, security review
├── metadata/                       # Upstream F-Droid / Fastlane store descriptions & reference screenshots
├── PRIVACY.md                      # Zero-data-collection privacy policy
└── LICENSE                         # GNU General Public License v3.0
```

---

## Release process

Releases are created from `main` after a pull request is merged. The Android release workflow increments the patch component of the latest `vMAJOR.MINOR.PATCH` tag, builds and verifies a signed ARM64 APK, and publishes it as a GitHub Release. The workflow requires the production signing secrets documented in the repository's Actions settings. Protect `main` with pull-request and required-CI rules; do not push directly to it.

## Building from Source

### 1. Prerequisites

- **Rust** (`1.101.0` via `rustup` — automatically selected by [`rust/rust-toolchain.toml`](./rust/rust-toolchain.toml)):
  ```bash
  rustup target add aarch64-linux-android
  rustup component add rustfmt clippy
  ```
- **Android SDK & NDK** (`ANDROID_HOME`, default `$HOME/Android/Sdk`):
  - `platform-tools`
  - `platforms;android-34`
  - `build-tools;35.0.0` (or `37.0.0`, providing `aapt2`, `zipalign -P 16`, and `apksigner`)
  - `ndk;30.0.16248370` (matches Slint's prebuilt Skia C++ STL ABI and 16 KB page alignment)
- **JDK 17+** (for `keytool` / `apksigner`).

### 2. Run Rust Formatting, Unit/Integration/Fuzz Tests & Clippy

```bash
cd rust
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

### 3. Build Standalone Linux Desktop UI (Optional)

```bash
cd rust
cargo build --release --locked -p ips-slint-ui --bin ips-slint-ui
./target/release/ips-slint-ui
```

### 4. Build Pure-Rust GrapheneOS APKs

From the repository root:

```bash
# Debug APK -> android-rust/dist/profilebridge-debug.apk
./android-rust/build-android.sh Debug

# Reproducible Unsigned Release APK -> android-rust/dist/profilebridge-release-unsigned.apk
./android-rust/build-android.sh Release
```

To build a **v2/v3-signed Release APK** (`android-rust/dist/profilebridge-release.apk`) without ever committing secrets to Git:

```bash
IPS_KEYSTORE_PATH=/path/to/release.jks \
IPS_KEYSTORE_PASSWORD="..." \
IPS_KEY_ALIAS="profilebridge-release" \
IPS_KEY_PASSWORD="..." \
./android-rust/build-android.sh Release
```

---

## GrapheneOS Installation & One-Time Setup

1. **Install into each participating GrapheneOS user profile** (for example Owner `0` and Secondary Profile `10`):
   ```bash
   adb install --user 0 android-rust/dist/profilebridge-debug.apk
   adb install --user 10 android-rust/dist/profilebridge-debug.apk
   ```
   *(Or install once in Owner and enable via GrapheneOS **Settings -> System -> Users -> \<Profile\> -> Install available apps**.)*

2. **Grant symmetric cross-profile loopback permission via ADB**:
   On Android 17+, **both** the sending and receiving profiles must hold `INTERACT_ACROSS_USERS` and be force-stopped once so `netd`'s eBPF UID map refreshes:
   ```bash
   ./android-rust/grant-grapheneos-permissions.sh 0 10
   ```

3. **Recommended GrapheneOS App Settings**:
   - **Network**: Keep **Enabled** (`127.0.0.1` loopback sockets require Android's `INTERNET` / `inet` GID; the app never binds `0.0.0.0` or connects to the Internet).
   - **Notifications**: **Allow** when prompted so incoming share notifications and action buttons appear.
   - **Encryption**: Open **Settings** inside **ProfileBridge** in each profile and set the **exact same Sharing Password** (minimum 8 characters) to enable authenticated ChaCha20-Poly1305 encryption.

---

## Pure-Rust Android Lifecycle Notes (`android:hasCode="false"`)

Because the APK contains **zero Java/Kotlin classes and zero `.dex` bytecode**, it runs directly on Android's framework-provided `android.app.NativeActivity` (plus the declarative `.ShareReceiverActivity` `<activity-alias>`):

1. **Sharing Files**: Tap **Select files** inside **ProfileBridge** to choose one or multiple files directly in Android's Document Picker, or select files in GrapheneOS **Files**, **Gallery**, or **Contacts** and tap **Share -> ProfileBridge**. Incoming `content://` streams are staged immediately into app-private `noBackupFilesDir/share_staging/` (failing closed if URI access is denied) and wiped automatically when sharing stops.
2. **Switching Profiles While Sharing**: Because AOSP provides no `NativeService` for `android:hasCode="false"` APKs, the `127.0.0.1` server runs inside the `NativeActivity` process. Keep **ProfileBridge** open in recents (do not swipe it closed) when switching to the receiving profile. Incoming files up to `300 MiB` are automatically pre-verified (SHA-256) into the receiving profile's private `noBackupFilesDir/received_staging/` cache during polling so tapping **Add to Downloads** succeeds immediately even after Android 17 freezes backgrounded profiles.
3. **Receiving Shares**: Switch to the target profile and open **ProfileBridge** (it polls automatically on launch/resume) or tap **Check for shared items**.

---

## Troubleshooting

- **"Cross-Profile Loopback Permission Required" banner**: Run `./android-rust/grant-grapheneos-permissions.sh <profile_a> <profile_b>` (or tap **Copy ADB Grant Command** in the app) ensuring **every** participating profile is included.
- **"Missing GrapheneOS Network Permission" banner**: Enable **App Info -> Permissions -> Network** in GrapheneOS settings.
- **"Authentication failed" / "Security mode mismatch"**: Verify both profiles have **Enable Authenticated Encryption** set identically and use the exact same **Sharing Password** and **TCP Port** (default `2411`).
- **Runtime diagnostics**: Inspect structured, PII-redacted Rust logs via:
  ```bash
  adb logcat -s IpsPureRust
  ```

---

## Documentation Index

- [`BRANDING.md`](./BRANDING.md) — ProfileBridge product identity, icon and naming conventions
- [`docs/BRANCH_PROTECTION.md`](./docs/BRANCH_PROTECTION.md) — Main-branch protection & automated SemVer release guide
- [`rust/README.md`](./rust/README.md) — Rust workspace & crate developer guide
- [`rust/docs/ui-redesign.md`](./rust/docs/ui-redesign.md) — Android-first Material 3 Slint UI audit, UX spec & design system
- [`rust/docs/implementation-plan.md`](./rust/docs/implementation-plan.md) — GrapheneOS-first Release 1 roadmap & milestone status
- [`rust/docs/grapheneos-transport-results.md`](./rust/docs/grapheneos-transport-results.md) — Empirical Android 17 / Pixel 10 Pro cross-profile transport matrix
- [`rust/docs/security-review.md`](./rust/docs/security-review.md) — Threat model, cryptographic design & M7 hardening audit
- [`rust/docs/rust-only-android-migration-plan.md`](./rust/docs/rust-only-android-migration-plan.md) — Pure-Rust NDK/JNI architecture analysis & completed migration checklist
- [`rust/docs/repository-audit.md`](./rust/docs/repository-audit.md) — Original upstream `v1.2` feature & security audit
- [`PRIVACY.md`](./PRIVACY.md) — Privacy policy

---

## License & Attribution

Licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)** — see [`LICENSE`](./LICENSE).

Originally inspired by and migrated from [VentralDigital/InterProfileSharing](https://github.com/VentralDigital/InterProfileSharing) by **Ventral Digital**.
