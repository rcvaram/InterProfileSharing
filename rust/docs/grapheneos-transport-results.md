# GrapheneOS Cross-Profile Transport Experiment Results (M2 — Complete)

## Verified Target Hardware & OS

| Property | Observed Value (`adb shell getprop`) |
|---|---|
| Device | Google Pixel 10 Pro (`blazer`) |
| OS / Build | GrapheneOS `2026121600` |
| Fingerprint | `google/blazer/blazer:17/CP4A.261205.008.B3/2026121600:user/release-keys` |
| Android Release / SDK | Android `17` (API `37`) |
| Security Patch | `2026-12-05` |
| Feature Flag | `feature:grapheneos.version=2026121600` |
| Active Profiles (`pm list users`) | `0:Owner (4c13)`, `10:Private (410)`, `11:Finance (410)`, `12:Home (410)`, `14:Social (410)`, `15:Work (410)` (all full secondary users, not managed work profiles) |
| Probe Package | `digital.ventral.ips.probe` (uninstalled after experiment completion; upstream `digital.ventral.ips` untouched) |

---

## Complete Hardware Experiment Matrix

All tests executed on Wi-Fi (`wlan0 = 192.168.189.168`) with `INTERNET = granted` (`socket_creation_probe: ok = true`) and `ProbeServerService` running as a `dataSync` foreground service.

| Exp | Direction | `ACCESS_LOCAL_NETWORK` | `INTERACT_ACROSS_USERS` | `127.0.0.1:2419` | `[::1]:2420` | Local LAN `192.168.189.168:2421` | Unix Abstract Socket | `CrossProfileApps` | Cross-User `ContentProvider` |
|---|---|---|---|---|---|---|---|---|---|
| **1** | `User 0 -> User 0` (control) | `false` | `false` | **PASS** (13 ms) | **PASS** (24 ms) | **PASS** (13 ms) | **PASS** (9 ms) | `[]`, `false` | **PASS** (14 ms) |
| **2A** | `User 10 -> User 0` | `false` | `false` | **BLOCKED** (2006 ms) | **BLOCKED** (2006 ms) | **BLOCKED** (2007 ms) | **BLOCKED** (`EACCES`, 1 ms) | `[]`, `false` | **BLOCKED** (`SecurityException`) |
| **2B** | `User 0 -> User 10` | `false` | `false` | **BLOCKED** (2018 ms) | **BLOCKED** (2026 ms) | **BLOCKED** (2018 ms) | **BLOCKED** | `[]`, `false` | **BLOCKED** (`SecurityException`) |
| **3A** | `User 10 -> User 0` | **`true` (both)** | `false` | **BLOCKED** (2005 ms) | **BLOCKED** (2005 ms) | **BLOCKED** (2002 ms) | **BLOCKED** (`EACCES`, 1 ms) | `[]`, `false` | **BLOCKED** (`SecurityException`) |
| **3B** | `User 0 -> User 10` | **`true` (both)** | `false` | **BLOCKED** (2006 ms) | **BLOCKED** (2005 ms) | **BLOCKED** (2009 ms) | **BLOCKED** | `[]`, `false` | **BLOCKED** (`SecurityException`) |
| **4A-1** | `User 10 -> User 0` | `false` | **Client (`10`) only** | **BLOCKED** (2014 ms) | **BLOCKED** (2012 ms) | **BLOCKED** (2006 ms) | **BLOCKED** (`EACCES`, 2 ms) | `[]`, `false` | **PASS** (20 ms) |
| **4A-2** | `User 0 -> User 10` | `false` | **Server (`10`) only** | **BLOCKED** (2006 ms) | **BLOCKED** (2006 ms) | **BLOCKED** (2007 ms) | **BLOCKED** (`EACCES`, 1 ms) | `[]`, `false` | **BLOCKED** (`SecurityException`) |
| **4B-1** | `User 10 -> User 0` | `false` | **BOTH (`0` & `10`)** | **PASS** (19 ms) | **PASS** (9 ms) | **PASS** (10 ms) | **BLOCKED** (`EACCES`, 2 ms) | `[]`, `false` | **PASS** (17 ms) |
| **4B-2** | `User 0 -> User 10` | `false` | **BOTH (`0` & `10`)** | **PASS** (17 ms) | **PASS** (11 ms) | **PASS** (8 ms) | **BLOCKED** (`EACCES`, 2 ms) | `[]`, `false` | **PASS** (22 ms) |

---

## Definitive Engineering Conclusions

1. **Symmetric `INTERACT_ACROSS_USERS` is required for cross-profile TCP on GrapheneOS / Android 17:**
   - Kernel eBPF (`netd.c`) drops cross-profile TCP SYN packets unless **both** the server profile and client profile hold `android.permission.INTERACT_ACROSS_USERS` (followed by `am force-stop` after initial grant).
   - If only one profile holds the permission (Exp 4A-1, 4A-2), TCP connections still time out silently after 2000 ms.
2. **`ACCESS_LOCAL_NETWORK` does NOT enable cross-profile communication (Exp 3A, 3B):**
   - Granting `ACCESS_LOCAL_NETWORK` in both profiles leaves loopback (`127.0.0.1`, `[::1]`) and same-device LAN IP (`192.168.189.168`) 100% blocked across profiles.
3. **Same-device LAN IP has zero advantage over `127.0.0.1` and strictly worse security/offline properties:**
   - Same-device packets to `192.168.189.168` traverse Linux `local` routing (`lo`) and hit the exact same eBPF rule as `127.0.0.1`, while needlessly exposing a listener to the Wi-Fi LAN and failing in Airplane Mode. **Never bind to LAN/all-interfaces in Release 1.**
4. **Unix domain sockets are permanently blocked across users by SELinux MLS (`EACCES` in 1–2 ms):**
   - Even when both profiles hold `INTERACT_ACROSS_USERS` (Exp 4B-1, 4B-2), abstract Unix sockets fail with `Permission denied`. Ruled out.
5. **`CrossProfileApps` / `INTERACT_ACROSS_PROFILES` is inapplicable to GrapheneOS secondary users:**
   - GrapheneOS profiles (`10:Private`, `11:Finance`, etc.) are full secondary users (`flag 0x410`), so `targetUserProfiles` is always empty.
6. **Cross-user `ContentProvider` also requires `INTERACT_ACROSS_USERS` on the caller:**
   - Furthermore, an unprivileged app cannot call `UserManager.getUsers()` (requires `MANAGE_USERS`), so a `ContentProvider` client would have to blindly probe user IDs `0..32` and wake dormant profiles, whereas a single `127.0.0.1:<port>` TCP listener only answers when a profile is actively sharing and streams arbitrary multi-GiB files natively in Rust without Binder IPC limits.

---

## Locked-In M2 Transport Architecture Decision for Release 1 (GrapheneOS)

1. **Primary Release 1 Transport (`GrapheneOsLoopbackTransport` in `ips-transport`):**
   - Bind strictly to **`127.0.0.1:<port>`** (default `2411`, configurable `1024..=65535`). Never bind `0.0.0.0` or LAN interfaces.
   - Works 100% offline / in Airplane Mode / under VPN.
   - Layer **mandatory** protocol framing, timeouts, and cryptographic peer authentication + AEAD (when password/key is configured; and strongly guide encryption setup in UI).
   - Expose explicit **GrapheneOS Readiness Diagnostics** in the UI checking:
     - `INTERNET` permission (GrapheneOS Network toggle) via `checkSelfPermission` + socket probe.
     - `POST_NOTIFICATIONS` permission (required for foreground sharing notification & receive notifications).
     - `INTERACT_ACROSS_USERS` permission on `SDK_INT >= 37`, with clear copyable ADB setup instructions warning explicitly that **every participating profile** must have the grant (so users don't hit the asymmetric Exp 4A timeout!).
2. **Clean Multi-Transport Trait Boundary (`ips-transport`):**
   - Keep `TransportListener` / `TransportConnector` / `ConnectedStream` platform-agnostic so Release 2 (`StandardAndroidTransport` or `UserMediatedBundleTransport`) slots in without changing `ips-protocol`, `ips-crypto`, `ips-core`, or `ips-slint-ui`.
