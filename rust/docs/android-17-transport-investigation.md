# Android 17 / GrapheneOS transport investigation

## Problem statement

Android 17/API 37 changes cross-profile loopback behavior. The upstream project
documents an ADB-granted `INTERACT_ACROSS_USERS` workaround. A manifest
declaration alone does not grant a privileged permission.

`ACCESS_LOCAL_NETWORK` concerns LAN access. It must not be treated as a grant
of cross-user/profile access.

## Candidate transports to test

| Candidate | Constraint | Status |
|---|---|---|
| Loopback TCP | Cross-profile loopback restrictions; upstream ADB grant is documented fallback | Baseline experiment |
| Device LAN address | Local-network permission, firewall and profile isolation need measurement | Prototype only |
| Android cross-profile APIs | Many APIs require managed-profile relationships or profile-owner privileges | Investigate exact applicability |
| ContentProvider/Binder | Exported components do not automatically bypass Android user isolation | Do not assume |
| Unix domain socket | Namespace and app sandbox boundaries may prevent cross-user access | Low priority |
| Bluetooth/Wi-Fi Direct | User consent, radio, discovery and profile restrictions | Optional future transport |
| User-mediated export/import | Supported fallback, but not seamless | Fallback |

## Required device experiment matrix

Record Android build fingerprint, GrapheneOS version, profile type/user ID,
app installation state, permissions, network state, bind/connect errors and
results after profile switching or stopping.

Test Owner -> secondary, secondary -> Owner, secondary -> secondary,
work profile/private space separately, Wi-Fi off, airplane mode, and
permission grant/deny/revoke.

## Provisional architecture decision

Implement a transport abstraction. Do not hard-code LAN or loopback into the
domain layer. Keep production sharing disabled until a transport passes
security and compatibility tests. ADB-granted loopback may be an explicit
opt-in compatibility mode, not silently granted or circumvented.

## Security requirements

- No unauthenticated listener on all interfaces.
- Explicit peer authentication before listing or fetching content.
- Bounded frame sizes and transfer sizes.
- Timeouts and cancellation.
- Content hashes and atomic destination writes.
- No plaintext temporary files by default.
- Clear user-visible transport and permission state.
