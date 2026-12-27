# Upstream Repository Audit (Complete Source Audit — M0/M1)

- **Upstream repository:** `https://github.com/VentralDigital/InterProfileSharing`
- **Pinned baseline commit (`main`):** `4a5a86c676916a55939628da3594f960c76a2598` (`Merge pull request #40 from royce-c/typo`, directly following `7ac42de v1.2 Release prep`)
- **Upstream release metadata:** `applicationId = "digital.ventral.ips"`, `versionCode = 3`, `versionName = "1.2"`, `minSdk = 34`, `targetSdk = 34`, `compileSdk = 34`, `GPL-3.0-or-later`.

## Complete Source Inventory (`app/`)

| File | LOC | Key Responsibilities |
|---|---:|---|
| `MainActivity.kt` | 428 | Compose UI (portrait/landscape), `ACTION_SEND`/`ACTION_SEND_MULTIPLE` & shortcuts (`SHARE_FILE`, `SHARE_CLIPBOARD`), multi-file picker (`OpenMultipleDocuments`), clipboard read (text + `content://` media), `POST_NOTIFICATIONS` request, Android 17 `INTERACT_ACROSS_USERS` alert, `onResume()` client poll trigger. |
| `BaseService.kt` | 177 | Gson DTOs (`SharedItem`, `ClientRequest`), `ServiceChannel` (`IMPORTANCE_LOW`), shared prefs (`port`, `encryption`, `hide_clipboard`), loopback port probe, `sendStopSharing()`, active notification helpers. |
| `ServerService.kt` | 399 | Foreground `dataSync` service, auto-preempts remote server via `STOP_SHARING`, binds `127.0.0.1:<port>`, handles `SHARES_SINCE`, `FETCH_FILE`, `STOP_SHARING`, deduplicates items, manages placeholder & live notifications, clears cache on destroy, displays bind failure toast. |
| `ClientService.kt` | 891 | Runtime receiver (`USER_PRESENT`, `USER_UNLOCKED`, `USER_FOREGROUND`), 1s throttled poll, `ServerMonitor.wasKilled` warning, MIME grouping (`<= 300 MiB`), individual & grouped notifications (Download / Download & Share / Copy / Share), remote shutdown notification, streaming download to `MediaStore.Downloads` (`IS_PENDING`). |
| `EncryptionUtils.kt` | 211 | Double-SHA-256 key derivation, `EncryptedSharedPreferences` key storage, Tink `AesGcmJce` framed `EncryptingOutputStream` / `DecryptingInputStream`. |
| `FileUtils.kt` | 75 | Display name / size / MIME resolution, cache fallback for unknown-size URIs (e.g., Contacts `.vcf`), `FileProvider` URI helper, cache cleanup. |
| `SettingsActivity.kt` | 120 | Encryption toggle, password input (min 8 chars, never persisted in plaintext), hide-clipboard privacy toggle, TCP port (`1024..65535`, resets client polling and stops running server). |
| `ServerMonitor.kt` | 42 | Tracks server start timestamp in prefs to warn user (within 5 min) if background profile/service was killed. |
| `ClientServiceStarter.kt` | 55 | Manifest `BroadcastReceiver` for 8 system broadcasts (`BOOT_COMPLETED`, `LOCKED_BOOT_COMPLETED`, `DREAMING_STOPPED`, `BATTERY_OKAY`, `POWER_CONNECTED`, `POWER_DISCONNECTED`, `MY_PACKAGE_REPLACED`, `MY_PACKAGE_UNSUSPENDED`). |

## Wire Protocol (Upstream Legacy v0)

- Transport: TCP on `127.0.0.1`, default port `2411`.
- Framing: newline-delimited JSON for requests and `SHARES_SINCE` response; raw unframed byte stream of length `item.size` for `FETCH_FILE` response.
- Actions:
  1. `{"action":"SHARES_SINCE","timestamp":<ms>}\n` -> JSON array of `SharedItem` (`type`: `"FILE"` | `"TEXT"`, `timestamp`, `uri`, `name`, `size`, `mimeType`, `text`).
  2. `{"action":"FETCH_FILE","uri":"<content://...>"}\n` -> raw file bytes.
  3. `{"action":"STOP_SHARING"}\n` -> server closes and stops itself; no response.
- Optional encryption stream format: `[4B big-endian ciphertext_len][12B random_aad][Tink AesGcmJce(12B_internal_iv || ciphertext || 16B_tag)]`.

## Security & Correctness Defects Identified in Upstream (Do Not Replicate)

1. **Weak KDF (`EncryptionUtils.kt:28-32`):** Unsalted double SHA-256 (`SHA256(SHA256(pw) || "|digital.ventral.ips|SharedPassword")`); vulnerable to offline brute-force.
2. **Broken Stream Framing (`EncryptionUtils.kt:114-209`):** Passes 12B `iv` as Tink's AAD parameter (not nonce); lacks chunk sequence numbers and end-of-stream finality flag (vulnerable to chunk reordering/duplication/truncation); silently turns AEAD failures into EOF (`-1`); `EncryptingOutputStream` does not override `write(Int)`; `BODY_SIZE_LIMIT = 100 MiB` allows allocation DoS.
3. **Path Traversal (`FileUtils.kt:56-64`):** `File(context.cacheDir, getFileName(context, uri))` trusts `OpenableColumns.DISPLAY_NAME` without sanitization.
4. **Concurrency Race (`ServerService.kt:18`):** `sharingList` mutated on Main thread and read on `Dispatchers.IO` with no synchronization.
5. **No Peer Authentication / Replay Protection:** Unencrypted `STOP_SHARING` allows local DoS; encrypted `STOP_SHARING` is replayable forever.
6. **Unbounded Reads & Missing Timeouts:** Unbounded `reader.readLine()`, missing `soTimeout` on server/client sockets, missing connect timeout in `fetchFileToDownloads`.
7. **Missing Integrity Check & 0-Byte File Bug:** No SHA-256 file verification; `size > 0` check rejects 0-byte files.
8. **Minor Upstream Bugs:** Stale `hasKey` & fallthrough `return true` in `SettingsActivity.kt:69-82`; hardcoded `"digital.ventral.ips"` in `MainActivity.kt:53`; background `startService()` from `BroadcastReceiver` on Android 14+ in `ClientServiceStarter.kt:51`; `allowBackup="true"` with empty rules in `AndroidManifest.xml:20`.

## Feature-Parity Checklist (Mapped to Original Kotlin)

1. Single file share (`ACTION_SEND`) — `MainActivity.kt:95-109`
2. Multi-file share (`ACTION_SEND_MULTIPLE`) — `MainActivity.kt:111-115`
3. Contacts / unknown-size URI sharing (`.vcf`) — `MainActivity.kt:47-49`, `FileUtils.kt:56-64`
4. In-app multi-file picker (`OpenMultipleDocuments`) — `MainActivity.kt:135-150`
5. Text / URL share (`ACTION_SEND` `text/plain`) — `MainActivity.kt:99-102`
6. Clipboard share (text + `content://` image/media) — `MainActivity.kt:155-197`
7. Home screen shortcuts (`share_file`, `share_clipboard`) — `shortcuts.xml`, `MainActivity.kt:117-128`
8. Foreground server service + immediate placeholder + Stop action — `ServerService.kt:217-253`
9. Share deduplication — `ServerService.kt:258-292`
10. Auto-preempt previous profile's server (`STOP_SHARING`) — `ServerService.kt:57-62`
11. Client polling triggers (resume, user events, broadcasts, 1s throttle) — `ClientService.kt:70-153`, `ClientServiceStarter.kt`
12. MIME grouping (`<= 300 MiB`, same MIME, count > 1) — `ClientService.kt:302-318`
13. Single & grouped item notifications (Download / Download & Share / Copy / Share) — `ClientService.kt:327-403`
14. Streaming download to `MediaStore.Downloads` (`IS_PENDING`) + failure cleanup — `ClientService.kt:810-890`
15. Post-download open / Downloads / Share chooser notifications — `ClientService.kt:648-697`
16. Remote shutdown prompt when notifications cleared — `ClientService.kt:243-277`, `587-592`
17. Background kill interruption detection (5-min window) — `ServerMonitor.kt`, `ClientService.kt:175-178`
18. Clear active notifications on server start — `ServerService.kt:35`
19. Settings: Encryption toggle & password (min 8 chars, Keystore-wrapped key) — `SettingsActivity.kt:46-82`
20. Settings: Privacy toggle to hide shared text/clipboard from notifications — `root_preferences.xml:26-31`
21. Settings: Port configuration (`1024..65535`) with poll reset & server stop — `SettingsActivity.kt:85-108`
22. Transport/permission readiness status & clear guidance — `MainActivity.kt:248-256`, `ServerService.kt:345-353`
23. System/Dark theme & portrait/landscape adaptive UI — `MainActivity.kt:362-384`, `Theme.kt`
24. Localization (11 languages) — `res/values-*/strings.xml`
