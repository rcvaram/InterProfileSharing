# Upstream repository audit (initial)

Upstream: https://github.com/VentralDigital/InterProfileSharing

## Confirmed from project documentation

- Android package: `digital.ventral.ips`.
- Kotlin application with Android platform services.
- Sharing supports files and short text values.
- Share entry points include the app UI and Android share intents.
- The documented transport is a TCP server/client using localhost loopback.
- Protocol actions: `SHARES_SINCE`, `FETCH_FILE`, `STOP_SHARING`.
- File downloads are written to Downloads.
- A foreground notification exposes a Stop Sharing action.
- Optional encryption uses AES-GCM through Google Tink.
- The documented password-derived key scheme uses SHA-256 with a domain separator.
- The v1.2 documentation instructs users on Android 17+ to grant
  `INTERACT_ACROSS_USERS` using ADB in each relevant Android user.

## Migration implications

1. Keep the original Android implementation intact as a reference and fallback.
2. Treat Android platform integration as a boundary: share intents, content URI
   access, clipboard, notifications, foreground service, lifecycle and storage.
3. Move protocol/domain/transfer/crypto logic into Rust crates.
4. Do not copy the existing key derivation scheme without a security review.
5. Keep the old wire protocol available only in a compatibility adapter if
   interoperability with the original app is required.
6. Use a separate application ID for experimental builds.

## Audit limitations

This is an initial documentation-level audit, not a complete source-code audit.
Before porting, inspect every Kotlin class, XML resource, preference, intent
filter, notification action, background trigger, translation and build setting
at a pinned upstream commit. Record the commit SHA and build/test results.
