# Inter Profile Sharing — Rust + Slint (Release 1: GrapheneOS)

A memory-safe Rust + Slint rewrite of [VentralDigital/InterProfileSharing](https://github.com/VentralDigital/InterProfileSharing) (`v1.2`), engineered for **GrapheneOS** on Android 17+ (`SDK 37`, verified on Google Pixel 10 Pro) with zero Google Play Services dependencies.

The application uses package ID `digital.ventral.ips.rust` and is implemented as a **100% pure-Rust codebase** (`android:hasCode="false"`, zero Kotlin/Java source files, zero Gradle scripts, and zero `.dex` bytecode) across [`rust/`](./) and [`../android-rust/`](../android-rust/).

---

## Architecture

```
rust/
├── rust-toolchain.toml         # Pinned Rust 1.101.0 + aarch64-linux-android target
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
    └── security-review.md

android-rust/                   # Pure-Rust APK packaging (`android:hasCode="false"`, 0 Kotlin/Java/DEX)
├── AndroidManifest.xml         # OS-built-in `android.app.NativeActivity` (`MAIN`, `SEND`, `SEND_MULTIPLE`)
├── build-android.sh            # 16 KB-aligned NDK r30 cross-compile + `aapt2` / `zipalign -P 16` / `apksigner`
├── grant-grapheneos-permissions.sh
└── res/                        # Declarative XML strings & launcher shortcuts only
```

### Key Security & Reliability Improvements over Upstream v1.2

| Area | Upstream Kotlin (`v1.2`) | Rust + Slint (`Release 1`) |
|---|---|---|
| Password KDF | Custom 2-round SHA-256 (`EncryptionUtils.kt`) | **Argon2id v0x13** (`m=64 MiB, t=3, p=1`), hardware-wrapped in `AndroidKeyStore` AES-256-GCM |
| Peer Authentication | None when unencrypted; unauthenticated `SHUTDOWN` DoS | Ephemeral **X25519 + PSK mutual HMAC-SHA256** handshake; strict zero-downgrade mode binding |
| Stream Encryption | Unframed single-shot or raw AES-GCM without sequence AAD | Chunked **ChaCha20-Poly1305** (`EncryptedStream`) with 64-bit monotonic sequence nonces & direction AAD |
| Framing & Allocation | Unbounded newline/JSON reads & whole-file RAM buffers | `IPSF` 9-byte headers validated *before* allocation (`64 KiB` control cap, `256 KiB` chunk cap) |
| File Integrity & Atomicity | No end-to-end hash check; partial downloads visible on error | Streaming **SHA-256** verified before `MediaStore.Downloads` `IS_PENDING = 0` or atomic `.ips-part-*` rename |
| `0`-byte & `.vcf` Streams | Rejected `size == 0` / unknown-length streams | Full support for `Some(0)` empty files and `None` unknown-size streams (e.g. Contacts `.vcf`) |

---

## Host Prerequisites & Verification

Requires Rust (`1.101.0` via `rustup`), JDK 17+, and Android SDK (`platforms;android-34`, `build-tools;34.0.0`, `ndk;30.0.16248370`).

```bash
cd rust
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

---

## Building the GrapheneOS APK

From the repository root:

```bash
# Debug APK (for local ADB installation & testing)
./android-rust/build-android.sh Debug

# Reproducible Unsigned Release APK (vcsInfo & Play dependenciesInfo stripped)
./android-rust/build-android.sh Release
```

`build-android.sh` enforces:
1. `cargo build --release --locked` against `Cargo.lock`.
2. `16 KB` (`0x4000`) ELF `LOAD` segment alignment (`llvm-readelf -l`) required by modern ARM64 Pixel kernels.
3. Zero unresolved C++ STL dynamic symbols (`llvm-nm -u -D` check for `_ZNSt6`) matching Slint's Skia NDK r30 ABI.

### Optional Release APK Signing

Never commit keystores or passwords to Git. To produce a v2/v3-signed Release APK, provide credentials via environment variables:

```bash
IPS_KEYSTORE_PATH=/path/to/release.jks \
IPS_KEYSTORE_PASSWORD="..." \
IPS_KEY_ALIAS="ips-release" \
IPS_KEY_PASSWORD="..." \
./android-rust/build-android.sh Release
```

---

## GrapheneOS Installation & One-Time Cross-Profile Setup

Hardware testing on **Google Pixel 10 Pro (`blazer`, GrapheneOS Android 17 / SDK 37)** proved that Android 17's kernel `netd` eBPF filter drops cross-profile `127.0.0.1` TCP SYN packets unless **every participating profile** holds `android.permission.INTERACT_ACROSS_USERS` and is force-stopped once after granting (see [`docs/grapheneos-transport-results.md`](docs/grapheneos-transport-results.md)).

1. **Install the APK into each participating GrapheneOS profile** (for example Owner `0` and Private `10`):
   ```bash
   adb install --user 0 android-rust/dist/ips-rust-debug.apk
   adb install --user 10 android-rust/dist/ips-rust-debug.apk
   ```
   *(Alternatively, install in Owner and use GrapheneOS **Owner -> Settings -> System -> Users -> \<Profile\> -> Install available apps**.)*

2. **Grant symmetric cross-profile loopback permission via ADB**:
   ```bash
   ./android-rust/grant-grapheneos-permissions.sh 0 10
   ```
   If you forget this step, **IPS (Rust)** detects the missing grant on Android 17+, displays a red **"Cross-Profile Loopback Permission Required"** banner with a one-tap **Copy ADB Command** button, and refuses to leave partial/staged files behind.

3. **GrapheneOS Per-App Toggles**:
   - Keep **Network** enabled (`127.0.0.1` AF_INET sockets require Android's `INTERNET` / `inet` GID; the app never binds `0.0.0.0` or connects to external hosts).
   - Allow **Notifications** when prompted so incoming share actions (`Copy to Clipboard`, `Add to Downloads`, `Download & Share…`, `Stop Sharing`) appear.
   - Enable **App Info -> App battery usage -> Allow background usage** in profiles that send large files while switched into the background.

---

## Platform Scope

- **Release 1 (Current)**: Validated specifically for **GrapheneOS** (`GrapheneOsLoopbackTransport` + `UserMediatedBundleTransport` encrypted offline bundle engine).
- **Release 2 (Planned)**: Stock Google Android and other Android 17+ distributions (`StandardAndroidTransport`) will be evaluated separately without compromising GrapheneOS security boundaries.

---

## License & Attribution

Licensed under **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)** — see [`../LICENSE`](../LICENSE).

Based on the original [InterProfileSharing](https://github.com/VentralDigital/InterProfileSharing) Android application by **Ventral Digital**.
