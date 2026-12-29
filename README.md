<div align="center">
  <img src="./metadata/en-US/images/icon.png" alt="ProfileBridge Logo" width="96" height="96" />
  <h1>ProfileBridge</h1>
  <p><strong>Your profiles. Connected. Your privacy. Preserved.</strong></p>
  <p>
    <a href="https://github.com/rcvaram/ProfileBridge/actions/workflows/rust-android-ci.yml"><img src="https://github.com/rcvaram/ProfileBridge/actions/workflows/rust-android-ci.yml/badge.svg" alt="Rust and Android CI" /></a>
    <a href="https://github.com/rcvaram/ProfileBridge/releases/latest"><img src="https://img.shields.io/github/v/release/rcvaram/ProfileBridge?label=release&color=4c8bf5" alt="Latest Release" /></a>
    <a href="./LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue" alt="License: GPL-3.0-or-later" /></a>
    <img src="https://img.shields.io/badge/platform-GrapheneOS%20%E2%80%A2%20ARM64-12291f?labelColor=171a21&color=5fd39a" alt="Platform: GrapheneOS ARM64" />
    <img src="https://img.shields.io/badge/codebase-100%25%20Pure%20Rust%20%2B%20Slint%20%E2%80%A2%200%20DEX-7cacf8?labelColor=171a21" alt="100% Pure Rust + Slint, 0 DEX" />
  </p>
</div>

---

**ProfileBridge** enables fast, local, cryptographically authenticated sharing of **files, text, links, and clipboard contents** between isolated Android user profiles on **GrapheneOS** — without cloud storage, external servers, USB drives, trackers, or Google Play Services.

Engineered from the ground up as a **100% pure-Rust + Slint** application (verified on **Google Pixel 10 Pro**, GrapheneOS Android 17 / SDK 37):

- **Zero Kotlin or Java source files** anywhere in the repository (enforced in CI).
- **Zero Gradle scripts or JVM bytecode** (`android:hasCode="false"`, **0 `.dex` files** in the APK).
- **16 KB (`0x4000`) ELF & ZIP page-aligned** ARM64 native binary (`libips_slint_ui.so`) packaged directly with Android SDK `aapt2`, `zipalign -P 16`, and `apksigner`.
- **Offline device-only loopback (`127.0.0.1`)** protected by optional **Argon2id + X25519-PSK + ChaCha20-Poly1305** mutual authentication and hardware-backed `AndroidKeyStore` key wrapping.

---

## Interface Preview

| Share Screen | Active Outgoing Share | Security & Diagnostics |
| :---: | :---: | :---: |
| <img src="./metadata/en-US/images/phoneScreenshots/01-share-screen.png" alt="ProfileBridge Share Screen" width="240" /> | <img src="./metadata/en-US/images/phoneScreenshots/02-active-sharing.png" alt="ProfileBridge Active Sharing" width="240" /> | <img src="./metadata/en-US/images/phoneScreenshots/03-settings-screen.png" alt="ProfileBridge Settings Screen" width="240" /> |

---

## GrapheneOS Installation & One-Time Setup

> [!IMPORTANT]
> **Android 17+ / GrapheneOS Cross-Profile Requirement:** Android 17's kernel `netd` eBPF filter isolates `127.0.0.1` loopback traffic by Android user profile (`uid / 100000`). For **ProfileBridge** (`digital.ventral.ips.rust`) to connect across profiles, grant `android.permission.INTERACT_ACROSS_USERS` **once via ADB in every participating profile** (Step 3 below).

### 1. Download & Verify the Release APK

Download `ProfileBridge-v1.0.0-arm64.apk` and `ProfileBridge-v1.0.0-arm64.apk.sha256` from [**GitHub Releases**](https://github.com/rcvaram/ProfileBridge/releases/latest) and verify the checksum:

```bash
sha256sum --check ProfileBridge-v1.0.0-arm64.apk.sha256
```

### 2. Install into Participating GrapheneOS Profiles

Install into each profile you want to bridge (for example Owner `0` and Secondary Profile `10`; run `adb shell pm list users` to inspect your profile IDs):

```bash
adb install --user 0 ProfileBridge-v1.0.0-arm64.apk
adb install --user 10 ProfileBridge-v1.0.0-arm64.apk
```

*(Alternatively, install once in the Owner profile and enable it in other profiles via GrapheneOS **Settings → System → Users → \<Profile\> → Install available apps**.)*

### 3. Grant One-Time Cross-Profile Loopback Permission via ADB

Every participating sending **and** receiving profile must hold `INTERACT_ACROSS_USERS` and be force-stopped once so Android 17's `netd` eBPF UID map refreshes immediately.

**Without cloning the repository** (replace `0 10` with your participating profile IDs):

```bash
for u in 0 10; do
  adb shell pm grant --user "$u" digital.ventral.ips.rust android.permission.INTERACT_ACROSS_USERS
  adb shell am force-stop --user "$u" digital.ventral.ips.rust
done
```

**Or using the repository helper script**:

```bash
./android-rust/grant-grapheneos-permissions.sh 0 10
```

### 4. Recommended App Configuration

1. **Enable Authenticated Encryption**: Open **ProfileBridge → Settings** in each participating profile and set the **exact same Sharing Password** (minimum 8 characters).
2. **Keep Network Permission Enabled**: Android requires `android.permission.INTERNET` (`inet` GID) to open `127.0.0.1` loopback sockets. ProfileBridge binds and connects **exclusively** to `127.0.0.1` and never accesses external networks.
3. **Allow Notifications**: Grant the notification prompt so incoming text/file cards and action buttons appear in the destination profile.

---

## How Sharing Works

1. **Send from Profile A**:
   - **Files**: Tap **Select files** inside ProfileBridge to pick one or multiple files in Android's Document Picker (`ACTION_OPEN_DOCUMENT`), or share any file (`0`-byte files, photos, PDFs, archives, Contacts `.vcf` streams) from any app via **Share → ProfileBridge**.
   - **Clipboard**: Tap **Share clipboard** (or long-press the launcher icon shortcut) to share current clipboard text, URLs, or copied media URIs.
   - **Text or Link**: Type or paste text/URLs directly into the **Text or link** field and tap **Share text** (or share text from any browser/app).
2. **Switch to Profile B**:
   - Keep **ProfileBridge** open in recents (do not swipe it closed) when switching to the destination profile.
3. **Receive in Profile B**:
   - Open **ProfileBridge** in Profile B (it polls automatically on launch/resume) or tap **Check for shared items**.
   - Incoming items appear as structured Android notifications:
     - **Text**: **Copy to Clipboard** or **Share via…** (with optional lock-screen masking when *Hide clipboard in notifications* is enabled).
     - **Files**: **Add to Downloads** or **Download & Share…** (automatically grouping same-MIME files up to `300 MiB` with determinate progress).
   - Tap **Stop sharing** (sender) or **Stop remote sharing** (receiver) at any time to shut down the session and wipe temporary staged data.

---

## Security & Pure-Rust Architecture

| Layer | Implementation Details |
| :--- | :--- |
| **Pure-Rust APK (`hasCode="false"`)** | Built directly onto AOSP's `android.app.NativeActivity` + declarative `.ShareReceiverActivity` `<activity-alias>` with `0` `.dex` files in the APK. For `ACTION_OPEN_DOCUMENT`, Rust synthesizes a minimal verified ~500-byte Dalvik fragment in memory via `InMemoryDexClassLoader` + JNI `RegisterNatives` (`android_dex_picker.rs`) and detaches it immediately upon result. |
| **Password KDF & Key Wrapping** | **Argon2id v0x13** (`64 MiB` memory, `t = 3`, `p = 1`) derives a 256-bit pairing key, wrapped at rest via JNI using hardware-backed **`AndroidKeyStore` AES-256-GCM** in `noBackupFilesDir` (`android:allowBackup="false"`). Keys and ephemeral buffers implement `Zeroize` / `ZeroizeOnDrop`. |
| **Mutual Handshake & Zero-Downgrade** | Ephemeral **X25519 ECDH + 256-bit random nonces + PSK** mixed through **HKDF-SHA256** with mutual constant-time (`subtle`) **HMAC-SHA256** confirmation. `Authenticated` and `Unauthenticated` modes strictly reject each other (`AuthenticationModeMismatch`). |
| **Authenticated Streaming & Framing** | Directional **ChaCha20-Poly1305** records (`IPSC`, max `64 KiB` + 16-byte tag, monotonic 64-bit sequence nonces & direction AAD) wrapping bounded protocol frames (`IPSF`, `64 KiB` control cap, `256 KiB` data chunk cap, streaming **SHA-256** `DataEnd`). |
| **Fail-Closed URI Staging & Downloads** | Sender `content://` URIs fail closed into app-private `noBackupFilesDir/share_staging/` (never falling back to transient grants). Receiver polling pre-verifies incoming files up to `300 MiB` (SHA-256) into private `noBackupFilesDir/received_staging/` so **Add to Downloads** commits atomically to `MediaStore.Downloads` (`IS_PENDING = 1` → `0`) even after Android 17's `CachedAppOptimizer` freezes backgrounded profiles. |

---

## Building from Source

### 1. Prerequisites

- **Rust `1.101.0`** via `rustup` (automatically selected by [`rust/rust-toolchain.toml`](./rust/rust-toolchain.toml)):
  ```bash
  rustup target add aarch64-linux-android
  rustup component add rustfmt clippy
  ```
- **Android SDK & NDK** (`ANDROID_HOME`, default `$HOME/Android/Sdk`):
  - `platform-tools`
  - `platforms;android-34`
  - `build-tools;35.0.0` (or `37.0.0`, providing `aapt2`, `zipalign -P 16`, `apksigner`, and `dexdump`)
  - `ndk;30.0.16248370` (matches Slint's static C++ STL ABI and 16 KB ELF page alignment)
- **JDK 17+** (for `keytool` and `apksigner`).
- *(Optional, for Linux desktop UI binary)*: standard X11/Wayland, `fontconfig`, `freetype`, `xkbcommon`, and Mesa EGL/GL development headers (see [`.github/workflows/rust-android-ci.yml`](./.github/workflows/rust-android-ci.yml)).

### 2. Run Formatting, Tests & Strict Clippy

```bash
cd rust
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

### 3. Build Standalone Linux Desktop Binary (Optional)

```bash
cd rust
cargo build --release --locked -p ips-slint-ui --bin ips-slint-ui
./target/release/ips-slint-ui
```

### 4. Build Pure-Rust GrapheneOS APKs

From the repository root:

```bash
# Debug-signed APK -> android-rust/dist/profilebridge-debug.apk
./android-rust/build-android.sh Debug

# Reproducible unsigned Release APK -> android-rust/dist/profilebridge-release-unsigned.apk
./android-rust/build-android.sh Release
```

To build a **v2/v3-signed Release APK** (`android-rust/dist/profilebridge-release.apk`) locally without storing secrets in Git:

```bash
IPS_KEYSTORE_PATH=/path/to/release.jks \
IPS_KEYSTORE_PASSWORD="..." \
IPS_KEY_ALIAS="profilebridge" \
IPS_KEY_PASSWORD="..." \
VERSION_NAME="1.0.0" \
VERSION_CODE="1000000" \
./android-rust/build-android.sh Release
```

---

## Repository Structure

```text
.
├── .github/workflows/
│   ├── rust-android-ci.yml         # CI: 0-Kotlin/Java check, Rust tests/Clippy, desktop & 0-DEX APK builds
│   └── android-release.yml         # Main-branch SemVer release: signed ARM64 APK + SHA-256 + GitHub Release
├── android-rust/                   # Declarative pure-Rust APK packaging (android:hasCode="false")
│   ├── AndroidManifest.xml         # Built-in android.app.NativeActivity + .ShareReceiverActivity alias
│   ├── build-android.sh            # NDK r30 locked build + aapt2 + zipalign -P 16 + apksigner
│   ├── grant-grapheneos-permissions.sh
│   └── res/                        # Adaptive launcher icon, XML strings, and launcher shortcuts
├── rust/
│   ├── Cargo.toml                  # Cargo workspace (v1.0.0, GPL-3.0-or-later, edition 2021, MSRV 1.82)
│   ├── rust-toolchain.toml         # Pinned Rust 1.101.0 (rustfmt, clippy, aarch64-linux-android)
│   ├── crates/
│   │   ├── ips-protocol/           # Protocol v1, version negotiation, bounded IPSF framing, streaming SHA-256
│   │   ├── ips-crypto/             # Argon2id KDF, X25519+PSK mutual auth, ChaCha20-Poly1305 stream & envelopes
│   │   ├── ips-core/               # ShareRegistry, filename sanitization, 300 MiB grouping, atomic .ips-part-* I/O
│   │   └── ips-transport/          # GrapheneOsLoopbackTransport, UserMediatedBundleTransport, StandardAndroidTransport
│   ├── app/
│   │   └── slint-ui/               # AppEngine, modular Slint UI (ui/), pure-Rust Android JNI, desktop binary
│   └── docs/                       # Architecture audits, GrapheneOS transport results, UI spec, security review
├── docs/BRANCH_PROTECTION.md       # Main-branch ruleset & automated release guide
├── metadata/                       # Localized store listings, changelogs, icons, and UI screenshots
├── BRANDING.md                     # ProfileBridge visual identity & compatibility identifier policy
├── PRIVACY.md                      # Zero-data-collection privacy policy
└── LICENSE                         # GNU General Public License v3.0
```

---

## Automated Release Process

Releases are published automatically from `main` by [`.github/workflows/android-release.yml`](./.github/workflows/android-release.yml) whenever a pull request is merged:

- The initial release publishes **`v1.0.0`** (`versionCode = 1000000`), and subsequent merges increment the SemVer patch version (`v1.0.1`, `v1.0.2`, …) without pushing version-bump commits back to `main`.
- Each release verifies APK v2/v3 signatures, `versionCode`, `versionName`, zero `.dex` bytecode, and 16 KB alignment before publishing `ProfileBridge-v<VERSION>-arm64.apk` and `ProfileBridge-v<VERSION>-arm64.apk.sha256` to GitHub Releases.
- See [`docs/BRANCH_PROTECTION.md`](./docs/BRANCH_PROTECTION.md) for `main` branch protection rules and required GitHub Actions secrets.

---

## Troubleshooting

| Symptom | Resolution |
| :--- | :--- |
| **"Cross-Profile Loopback Permission Required"** | Grant `INTERACT_ACROSS_USERS` via ADB to **every** participating profile (both sender and receiver) using Step 3 above, or tap **Open diagnostics in Settings → Copy ADB command**. |
| **"Missing GrapheneOS Network Permission"** | Enable **App info → Permissions → Network** in GrapheneOS settings (`127.0.0.1` sockets require Android's `INTERNET` permission). |
| **"Authentication failed" / mode mismatch** | Confirm **Authenticated encryption** is set identically in both profiles with the exact same **Sharing Password** and **Listening port** (default `2411`). |
| **"Sending profile is paused in the background"** | Briefly switch back to the sending profile to wake ProfileBridge if Android froze it before the receiving profile polled. |
| **Inspect runtime logs** | Run `adb logcat -s IpsPureRust` (structured diagnostics with filenames, URIs, and clipboard contents redacted). |

---

## Documentation

- [`BRANDING.md`](./BRANDING.md) — Product identity, icon geometry, and retained compatibility identifiers (`digital.ventral.ips.rust`)
- [`PRIVACY.md`](./PRIVACY.md) — Zero-telemetry, offline-only privacy policy
- [`docs/BRANCH_PROTECTION.md`](./docs/BRANCH_PROTECTION.md) — Branch protection policy & signing secrets setup
- [`rust/README.md`](./rust/README.md) — Cargo workspace & pure-Rust JNI module developer guide
- [`rust/docs/ui-redesign.md`](./rust/docs/ui-redesign.md) — Material 3-inspired Slint UI audit, UX specification & design tokens
- [`rust/docs/security-review.md`](./rust/docs/security-review.md) — Threat model, cryptographic design & M7 hardening review
- [`rust/docs/grapheneos-transport-results.md`](./rust/docs/grapheneos-transport-results.md) — Empirical Android 17 / Pixel 10 Pro cross-profile transport matrix
- [`rust/docs/rust-only-android-migration-plan.md`](./rust/docs/rust-only-android-migration-plan.md) — Pure-Rust NDK/JNI architecture & completed migration record
- [`rust/docs/implementation-plan.md`](./rust/docs/implementation-plan.md) — Release 1 milestone roadmap
- [`rust/docs/repository-audit.md`](./rust/docs/repository-audit.md) — Original upstream `v1.2` feature & security audit

---

## License & Attribution

Licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)** — see [`LICENSE`](./LICENSE).

Originally inspired by and migrated from [VentralDigital/InterProfileSharing](https://github.com/VentralDigital/InterProfileSharing) by **Ventral Digital**.
