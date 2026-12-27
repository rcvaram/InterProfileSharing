# Inter Profile Sharing — Privacy Policy

Last Updated: 27 December 2026

## Overview

**Inter Profile Sharing (Rust + Slint Edition, `digital.ventral.ips.rust`)** is a free, open-source (`GPL-3.0-or-later`) application engineered for local, offline data sharing between user profiles on the same Android / GrapheneOS device.

## Information Collection

We **do not collect, transmit, store externally, or analyze any personal information, telemetry, crash reports, or usage data**.

- **Zero Internet Access**: Although Android requires the `android.permission.INTERNET` permission to open local `AF_INET` sockets on `127.0.0.1`, the application binds and connects **exclusively** to `127.0.0.1` (device loopback) and never communicates with external hosts or servers.
- **Zero Third-Party SDKs or Trackers**: The APK is built from a 100% pure-Rust codebase (`android:hasCode="false"`, zero `.dex` bytecode) with zero Google Play Services, analytics, or advertising libraries.
- **Backups Disabled**: The application manifest sets `android:allowBackup="false"`, and internal state, hardware-wrapped encryption keys, and temporary staged shares are stored inside `noBackupFilesDir`.

## Local Data Handling & Security

- **Local Loopback Scope**: Shared text, clipboard items, and files are served locally over `127.0.0.1` only while an outgoing share session is active, and staging directories are wiped automatically when sharing stops.
- **Recommended Encryption**: Co-resident apps on the same device with network socket access could attempt to connect to the local loopback port if encryption is disabled. Configuring a **Sharing Password** in Settings enables **Argon2id + X25519-PSK + ChaCha20-Poly1305** mutual authentication and authenticated encryption, with the derived 256-bit key wrapped by hardware-backed `AndroidKeyStore` AES-256-GCM.

## Third-Party Distribution Platforms

Platforms used to download source code or APK releases (such as GitHub) operate under their own privacy policies during download. Once installed, the application operates completely offline.

## Attribution

Based on the original open-source [InterProfileSharing](https://github.com/VentralDigital/InterProfileSharing) project by Ventral Digital LLC.
