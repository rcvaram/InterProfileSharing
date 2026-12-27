# GrapheneOS & Android 17+ Cross-Profile Transport Investigation

## Scope & Phasing

- **Release 1 (Current Focus):** Experimentally determine the most reliable, secure cross-profile transport on **GrapheneOS (Google Pixel 10 Pro)** across Owner, Secondary Users, and (if configured) Private Space / Work Profile, with minimal permissions and zero Google Play dependencies.
- **Release 2 (Deferred):** Generalize and test against stock Android and other Android distributions after Release 1 is validated on GrapheneOS.

## Technical Background

Android 17 (API 37) enforces cross-profile loopback isolation in kernel eBPF (`packages/modules/Connectivity/bpf/progs/netd.c`) regardless of `targetSdkVersion`. Same-profile loopback remains permitted; cross-profile loopback is dropped unless explicit cross-user/cross-profile exemptions apply (e.g., same app holding `INTERACT_ACROSS_USERS` or, for managed profiles, `INTERACT_ACROSS_PROFILES`).

GrapheneOS-specific properties that MUST be tested directly on hardware rather than assumed:
- GrapheneOS per-app **Network** permission toggle (revoking denies socket creation with `EACCES`/`EPERM`).
- GrapheneOS multi-user **Allow running in background** toggle per secondary user (and "End session" behavior).
- Exact Android SDK level and GrapheneOS eBPF/SELinux behavior on the target Pixel 10 Pro.
- `ACCESS_LOCAL_NETWORK` (API 37+) governs external LAN discovery/access — do **not** assume it enables cross-profile loopback or same-device LAN IP communication (Linux `local` routing table sends packets addressed to a local interface IP over `lo`).

## Candidate Transports for M2 Probe (`digital.ventral.ips.probe`)

| Candidate | Hypothesis Before Device Test | M2 Diagnostic Test |
|---|---|---|
| Loopback TCP (`127.0.0.1`, `::1`) | Baseline. Works on Android <=16; blocked on Android 17 unless `INTERACT_ACROSS_USERS` (ADB) or managed-profile exemption is held. Works in Airplane Mode. | Bind & connect across profiles; capture exact `ErrnoException`, RTT, and survival across profile switch. |
| Device LAN IP (`wlan0` IPv4/IPv6) | Likely routed through `lo` on-device and subject to same eBPF filter; fails in Airplane Mode / Wi-Fi off / VPN. | Enumerate non-loopback local IPs, bind explicitly, attempt cross-profile connect with Wi-Fi on/off and `ACCESS_LOCAL_NETWORK` granted/denied. |
| `CrossProfileApps` / `INTERACT_ACROSS_PROFILES` | Supported for managed/work profiles; typically empty for GrapheneOS secondary users. | Query `getTargetUserProfiles()`, `canInteractAcrossProfiles()`, `canRequestInteractAcrossProfiles()`. |
| Exported `ContentProvider` / Binder | Enforces `INTERACT_ACROSS_USERS` across users (`SecurityException` without grant). | Attempt cross-user query to probe provider; log exact `SecurityException` or result. |
| Unix Domain Sockets (`LocalServerSocket`) | Expected `EACCES` across users due to per-user SELinux MLS categories (`levelFrom=all`). | Test abstract namespace socket connect across profiles; record exact errno. |
| Bluetooth / Wi-Fi Direct | Single radio cannot self-pair across profiles on one device; fails offline. | Out of scope for single-device self-transfer. |
| User-Mediated Export/Import (SAF) | Always supported as manual fallback (e.g., encrypted `.ips` bundle via USB/shared location). | Fallback design only; no network probe required. |

## Required GrapheneOS Device Experiment Matrix (Pixel 10 Pro)

Record for every test run:
- `Build.FINGERPRINT`, `Build.DISPLAY`, GrapheneOS build number, `Build.VERSION.SDK_INT`, `Build.VERSION.RELEASE`
- `adb shell pm list users` (profile IDs, types, running state)
- Profile pairs: `Owner (0) -> Secondary (10+)`, `Secondary -> Owner`, `Secondary A -> Secondary B`, plus Private Space / Work Profile if present
- Network states: Wi-Fi ON, Wi-Fi OFF / Airplane Mode, VPN ON (if applicable)
- Permission states: GrapheneOS Network permission ON vs OFF, `ACCESS_LOCAL_NETWORK` (if API 37+), `INTERACT_ACROSS_USERS` NOT granted vs explicitly ADB-granted
- Lifecycle states: foreground switch to other profile with `Allow running in background` ON vs OFF

## Architecture Boundary

`ips-transport` defines platform-agnostic async traits so:
- `GrapheneOsTransport` (Release 1) encapsulates GrapheneOS-validated transport & permission checks.
- `StandardAndroidTransport` (Release 2) can be added later without modifying `ips-protocol`, `ips-crypto`, `ips-core`, or `ips-slint-ui`.
- No transport silently bypasses Android/GrapheneOS security boundaries; no unauthenticated all-interface listeners are ever opened.
