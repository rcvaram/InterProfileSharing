# Kotlin Usage & Migration Audit

> [!NOTE]
> **Historical Snapshot (Resolved):** This static audit was recorded at commit `8b251da` prior to the **Path A Pure-Rust Migration**. All **27/27** Kotlin files (`9` in `android-rust/`, `12` in `app/`, and `6` in `tools/transport-probe/`) as well as all Gradle scripts have since been completely replaced by pure-Rust JNI modules (`rust/app/slint-ui/src/android_*.rs`) and removed from `rust-migration` (`0` `.kt`, `.java`, `.kts`, or `.jar` files remain in the repository).

- **Repository:** `rcvaram/ProfileBridge` (formerly `rcvaram/InterProfileSharing`)
- **Audited branch:** `rust-migration`
- **Audited commit:** `8b251da950de12b3cc1dff5e8351df0b43cd9c2b`
- **Audit date:** 2026-12-27
- **Scope:** Kotlin source inventory, Android manifests, Gradle module boundaries, Android component registration, Rust JNI declarations/calls, Kotlin-to-Kotlin call sites, notification actions, launcher shortcuts and the diagnostic app.
- **Method:** Static source and configuration inspection through the repository tree and file contents. This is not a device execution, Android Lint, Gradle build, runtime trace or proof that every Android lifecycle path works on GrapheneOS.

## 1. Executive conclusion

**The production Android host is not Kotlin-free, and none of its nine Kotlin classes is currently proven safe to delete.** All nine classes in `android-rust/rust-app` have a registered Android component role or a concrete call path from Rust/Kotlin.

The migration is best described as:

- Rust owns the application engine, UI (Slint), protocol, cryptography and transport.
- Kotlin currently owns Android framework integration: Activity/NativeActivity lifecycle, content URIs and file descriptors, Android Keystore access, notifications, foreground services, broadcasts, shortcuts and Share Sheet entry points.
- The original Kotlin application remains as a separate legacy Gradle module under `app/`.
- The transport probe remains a separate diagnostic Android project under `tools/transport-probe/`.

A complete migration should mean **no duplicated application/business logic in the new Kotlin host**, not necessarily zero Kotlin source. Android components such as `Activity`, `Service` and `BroadcastReceiver` must still be implemented by Android framework component classes. Kotlin is a reasonable language for this thin adapter layer; replacing it with Java would not itself advance the Rust migration.

### Inventory totals

| Area | Kotlin source files | Role |
|---|---:|---|
| New Rust Android host | 9 | Production Android adapter and component entry points |
| Original `app/` module | 12 | Legacy Kotlin application, including 3 Compose theme files |
| Transport probe | 6 | Diagnostic/test tooling |
| **Total** | **27** | All Kotlin source files found in the audited branch |

No whole Kotlin class in the new Rust host was identified as definitely dead code. One action constant/branch is a likely unused cleanup candidate; see §5.

## 2. New Rust Android host: class-by-class assessment

Source root: `android-rust/rust-app/src/main/java/digital/ventral/ips/rust/`

| Class | Actual responsibility and evidence | Classification | Decision |
|---|---|---|---|
| `MainActivity.kt` | Manifest launcher; extends `NativeActivity`; loads/hosts Slint native library; forwards lifecycle to Rust; requests notification permission; launches document picker; reads clipboard; handles app shortcuts; sends selected URIs/text to Rust JNI. | Android framework entry point + adapter | **Keep** |
| `RustBridge.kt` | Loads `ips_slint_ui`; declares all nine native methods implemented in `android_jni.rs`. Called from Activity, services and trampoline. | JNI boundary | **Keep** |
| `PlatformBridge.kt` | Static adapter called by Rust JNI. Queries Android permission/process/socket status; exposes Keystore, URI FD, picker, clipboard, foreground service, notification operations. Builds notification actions. | Android platform adapter | **Keep; highest-value boundary to keep thin** |
| `KeystoreStorage.kt` | Creates/uses AndroidKeyStore AES-256-GCM key; wraps/un-wraps the 32-byte Rust-derived master key in `noBackupFilesDir`. Called by `PlatformBridge`. | Android security API adapter | **Keep** unless a separately reviewed Rust Android Keystore implementation replaces it |
| `UriHelper.kt` | Resolves `content://` URIs, queries name/size/MIME, persists/stages content as needed, opens detached read FDs, clears staging and sanitizes path components. Called from Activity, PlatformBridge and ClientActionService. | Android ContentResolver adapter | **Keep** |
| `ServerForegroundService.kt` | Manifest service; maintains foreground notification while Rust server runs; handles stop action; asks Rust whether server is running and stops it during destruction; clears URI staging. | Android lifecycle/service entry point | **Keep** |
| `ClientActionService.kt` | Manifest service; handles notification PendingIntents (copy, download, share, remote stop, dismiss); polls Rust; receives user-present/unlocked/foreground events; streams Rust-verified downloads into pending MediaStore entries and publishes only after success. | Android service + notification/MediaStore adapter | **Keep** |
| `ClientBroadcastReceiver.kt` | Manifest receiver for boot, locked boot, dream stop, package replaced and package unsuspended; starts ClientActionService. | Android broadcast entry point | **Keep**, but validate background-start behaviour on target OS |
| `ShareTrampolineActivity.kt` | Manifest activity for `ACTION_SEND` and `ACTION_SEND_MULTIPLE`; stages incoming URI grants before finishing; calls Rust text/file sharing JNI. | Android Share Sheet entry point | **Keep** |

### Detailed class dependency observations

- `MainActivity` is registered as the launcher and has the `android.app.lib_name=ips_slint_ui` metadata required by the NativeActivity integration.
- `PlatformBridge` is resolved by name from Rust's class-loader lookup: `digital.ventral.ips.rust.PlatformBridge`. This is a runtime dependency even though ordinary Kotlin source search alone would not reveal the Rust caller.
- `KeystoreStorage` is reached indirectly through `PlatformBridge.loadMasterKey/storeMasterKey`.
- `UriHelper` has multiple callers; it is not an isolated utility file.
- `ClientActionService` has an anonymous registered BroadcastReceiver inside it in addition to its Android Service role. The inner receiver is not a separate manifest class.
- `ServerForegroundService` and `ClientActionService` are distinct services with different responsibilities; do not merge/remove them without redesigning foreground-server lifecycle and notification-action execution.
- `ShareTrampolineActivity` is a distinct external-intent entry point. The normal launcher Activity is not a substitute for its no-history/translucent share handling.

## 3. Rust JNI contract audit

Rust JNI implementation: `rust/app/slint-ui/src/android_jni.rs`  
Kotlin declarations: `RustBridge.kt`

All nine declared `RustBridge` native methods have matching Rust-exported JNI functions in the inspected source.

| Kotlin native method | Rust JNI export | Kotlin caller(s) | Result |
|---|---|---|---|
| `nativeOnAppResumed(Context)` | `Java_..._nativeOnAppResumed` | `MainActivity.onResume`, permission result callback | Matched |
| `nativeShareText(Context, String)` | `Java_..._nativeShareText` | `MainActivity.shareCurrentClipboard`, `ShareTrampolineActivity` | Matched |
| `nativeShareUri(Context, String, String, String, Long)` | `Java_..._nativeShareUri` | `MainActivity`, `ShareTrampolineActivity` | Matched |
| `nativeStopLocalServer(Context)` | `Java_..._nativeStopLocalServer` | `ServerForegroundService` stop action and destruction | Matched |
| `nativeIsServerRunning(Context)` | `Java_..._nativeIsServerRunning` | `ServerForegroundService.onDestroy` | Matched |
| `nativePollRemoteShares(Context, Boolean)` | `Java_..._nativePollRemoteShares` | `ClientActionService` | Matched |
| `nativeDownloadShareToFd(Context, String, Int)` | `Java_..._nativeDownloadShareToFd` | `ClientActionService.fetchVerifiedToMediaStoreDownloads` | Matched |
| `nativeStopRemoteServer(Context)` | `Java_..._nativeStopRemoteServer` | `ClientActionService` remote shutdown action | Matched |
| `nativeOnNotificationDismissed(Context)` | `Java_..._nativeOnNotificationDismissed` | `ClientActionService` notification dismissal action | Matched |

### Rust-to-Kotlin static bridge calls

Rust's `AndroidPlatformCallbacks` calls the following `PlatformBridge` methods through JNI reflection:

| PlatformBridge method | Android implementation reached |
|---|---|
| `queryTransportStatusJson` | Android permission, SDK, UID/profile and socket status |
| `loadMasterKey` | `KeystoreStorage.loadMasterKey` |
| `storeMasterKey` | `KeystoreStorage.storeMasterKey` |
| `openUriReadFd` | `UriHelper.openDetachedReadFd` |
| `requestPickFiles` | Active MainActivity or launch MainActivity with file shortcut action |
| `requestShareClipboard` | Active MainActivity or launch MainActivity with clipboard shortcut action |
| `copyTextToClipboard` | Android ClipboardManager |
| `ensureForegroundServerService` | Starts/updates ServerForegroundService |
| `stopForegroundServerService` | Stops foreground service and clears URI staging |
| `clearActiveNotifications` | Android NotificationManager |
| `hasActiveNotifications` | Android NotificationManager |
| `postNotificationsJson` | Converts Rust notification plan JSON into Android notifications and PendingIntents |

These methods are part of the live Rust/Kotlin contract. Renaming, changing a JVM signature, moving a method to an instance method, or changing the class name requires a coordinated Rust JNI change.

## 4. Android component and intent registration

Manifest: `android-rust/rust-app/src/main/AndroidManifest.xml`

| Manifest component | Class | Entry path / action |
|---|---|---|
| Launcher Activity | `MainActivity` | `MAIN` + `LAUNCHER`; NativeActivity hosts Slint |
| Share Activity | `ShareTrampolineActivity` | `SEND` and `SEND_MULTIPLE` |
| Service | `ServerForegroundService` | Started/updated/stopped through PlatformBridge; notification stop action |
| Service | `ClientActionService` | Started on app launch/boot; receives notification PendingIntents and user-state polling triggers |
| Receiver | `ClientBroadcastReceiver` | Boot, locked boot, dream stopped, package replaced, package unsuspended |

Shortcuts resource: `android-rust/rust-app/src/main/res/xml/shortcuts.xml`

- `share_file` targets `MainActivity.ACTION_SHORTCUT_SHARE_FILE`.
- `share_clipboard` targets `MainActivity.ACTION_SHORTCUT_SHARE_CLIPBOARD`.
- Both actions are handled by `MainActivity.handleShortcutIntent`.

### Notification action call graph

`PlatformBridge` constructs PendingIntents targeting `ClientActionService`:

| Notification operation | Action | Service behaviour |
|---|---|---|
| Copy received text | `ACTION_COPY_TEXT` | Writes text to Android clipboard |
| Download one file | `ACTION_DOWNLOAD_SINGLE` | Rust fetches/validates into pending MediaStore entry; Kotlin publishes on success |
| Download and share one file | `ACTION_SHARE_SINGLE` | Same verified download, then Android share chooser |
| Download group | `ACTION_DOWNLOAD_GROUP` | Downloads each file; reports incomplete group if not all succeed |
| Download and share group | `ACTION_SHARE_GROUP` | Same group download, then Android multi-share chooser |
| Stop remote sharing | `ACTION_REMOTE_SHUTDOWN` | Calls Rust authenticated remote stop |
| Notification dismissed | `ACTION_NOTIFICATION_DISMISSED` | Calls Rust notification-dismissal handler |

This chain means `PlatformBridge` and `ClientActionService` are both required for the currently implemented notification workflow.

## 5. Confirmed cleanup candidate and review findings

### 5.1 Likely unused action: `ClientActionService.ACTION_POLL`

The constant `ACTION_POLL` and the `onStartCommand` comparison that makes polling forced when this action is supplied appear only inside `ClientActionService.kt`. No producer was found in the inspected production Kotlin files, manifests, shortcuts or Rust JNI source. The service is not exported.

**Recommendation:** remove the unused constant and special-case branch, or deliberately add a caller if a forced service-based poll is intended. This is a method/constant cleanup, **not a reason to remove ClientActionService**. Before removal, run a repository-wide search including any generated code or external integration not present in this branch.

### 5.2 No confirmed removable production Kotlin class

The audit found no new-host class with zero runtime registration/call-path evidence. The following would be unsafe to remove without replacement:

- `PlatformBridge`: called by Rust through class-loader/JNI method lookup.
- `RustBridge`: native entry points called from Kotlin and library loading.
- `MainActivity`: launcher and NativeActivity host.
- `ShareTrampolineActivity`: external Share Sheet target.
- Both services and receiver: manifest/service/notification/lifecycle paths.
- `KeystoreStorage` and `UriHelper`: reachable utility adapters used by the above.

### 5.3 Static inspection cannot prove runtime reachability

A method may be reached through Android framework dispatch, manifest declarations, PendingIntent serialization, JNI reflection, XML shortcuts or class-name strings. A simple text search is insufficient to classify such code as dead. This audit accounted for those paths where visible in the repository.

## 6. Legacy Kotlin application module

The original application remains in `app/` and is included by the repository-root `settings.gradle.kts` as `:app`. It is not the Android project built from `android-rust/settings.gradle.kts`.

| Source file | Role | New Rust host dependency? |
|---|---|---|
| `BaseService.kt` | Legacy shared service helpers/DTOs/preferences | None found |
| `ClientService.kt` | Legacy client polling and notification implementation | None found |
| `ClientServiceStarter.kt` | Legacy boot/event receiver | None found |
| `EncryptionUtils.kt` | Legacy encryption/key-storage implementation | None found |
| `FileUtils.kt` | Legacy URI/file helpers | None found |
| `MainActivity.kt` | Legacy Compose application entry/UI | None found |
| `ServerMonitor.kt` | Legacy server lifecycle monitor | None found |
| `ServerService.kt` | Legacy Kotlin sharing server | None found |
| `SettingsActivity.kt` | Legacy settings UI | None found |
| `ui/theme/Color.kt` | Legacy Compose theme | None found |
| `ui/theme/Theme.kt` | Legacy Compose theme | None found |
| `ui/theme/Type.kt` | Legacy Compose typography | None found |

**Recommendation:** retain this module as a reference until the Rust APK has passed feature-parity and GrapheneOS device acceptance tests. It can then be removed as a separate repository cleanup by removing the root `:app` inclusion and its module files. Do not mix that deletion with the new Android UI redesign or JNI cleanup.

The old app's source is not a dependency of the `android-rust` Gradle project. The fact that both source trees are in the same repository does not make the old Kotlin classes part of the new Rust APK.

## 7. Transport probe Kotlin tooling

The following six Kotlin files belong to `tools/transport-probe/`, a separate diagnostic Android project and package:

| File | Purpose | Recommendation |
|---|---|---|
| `probe-app/.../MainActivity.kt` | Diagnostic UI/entry point | Keep as test tooling |
| `probe-app/.../ProbeClient.kt` | Client-side transport experiment | Keep as test tooling |
| `probe-app/.../ProbeCommandReceiver.kt` | Diagnostic command receiver | Keep as test tooling |
| `probe-app/.../ProbeContentProvider.kt` | Cross-profile provider experiment | Keep as test tooling |
| `probe-app/.../ProbeEnvironment.kt` | Device/profile environment diagnostics | Keep as test tooling |
| `probe-app/.../ProbeServerService.kt` | Diagnostic server service | Keep as test tooling |

These classes are not production dependencies of `digital.ventral.ips.rust`. Preserve them while transport assumptions are still being verified on GrapheneOS. They may be moved to a separate test repository later, but that is a project-organization decision, not a Kotlin migration requirement.

## 8. Gradle and build boundary findings

- Root `settings.gradle.kts` includes only `:app` (legacy application).
- `android-rust/settings.gradle.kts` includes only `:rust-app`.
- `android-rust/rust-app/build.gradle.kts` applies both `com.android.application` and `org.jetbrains.kotlin.android`, because Kotlin source files are compiled into the Android host APK.
- The Android Rust host has no declared third-party app dependencies in its module dependencies block; its Android platform adapter uses framework APIs.
- The Android host build's Kotlin plugin cannot be removed while the nine Kotlin source files remain.
- The separate transport-probe Gradle project has its own source/build boundary.

**Do not remove the Kotlin Gradle plugin or Kotlin Android plugin declaration as a premature migration step.** That would make the Android host fail to compile.

## 9. Recommended target boundary

The desired architecture is:

1. **Rust owns:** app state and workflows, share registry, protocol, transport, cryptography, validation, polling decisions, notification plan content and transfer verification.
2. **Kotlin owns only Android framework integration:** Android component subclasses and lifecycle, ContentResolver/URI grants, AndroidKeyStore calls, MediaStore publication, ClipboardManager, NotificationManager/PendingIntent, permission prompts and Android intent routing.
3. **JNI remains narrow and explicit:** stable method names/signatures, documented ownership rules for detached file descriptors and byte arrays, consistent error propagation.
4. **No Kotlin copy of business logic:** do not reimplement protocol, crypto, peer authentication, polling state, share registry or transfer verification in Kotlin.

Potential future reductions should be evaluated individually:
- Consider whether the notification action service can be split into a very small Android action adapter plus Rust-owned orchestration. Keep Android MediaStore and chooser operations on the Android side.
- Consider whether URI staging policy belongs in Rust core or remains in the Android adapter. Android ContentResolver permission handling itself must remain platform-side.
- Keep AndroidKeyStore access behind the existing narrow interface unless a native implementation is justified and tested.
- Do not replace Android component classes merely to reach a numerical goal of zero Kotlin files.

## 10. Required validation before any deletion

The following checks are not claimed as completed by this static audit:

- [ ] Run repository-wide reference search for candidate methods/constants, including XML, manifest, string class names and JNI signatures.
- [ ] Run Android Lint and compile the `android-rust` release APK.
- [ ] Verify all nine JNI methods are resolved from the packaged `libips_slint_ui.so` on device.
- [ ] Test launcher/resume/permission callback lifecycle.
- [ ] Test single/multiple Android Share Sheet intents and shortcut actions.
- [ ] Test document picker, persistable URI grants, non-persistable Share Sheet URI staging and cleanup.
- [ ] Test clipboard text and content URI sharing.
- [ ] Test foreground server start/update/user-stop/service-destroy behaviour.
- [ ] Test boot/package receiver behaviour under current Android/GrapheneOS background execution rules.
- [ ] Test every notification action: copy, single download, grouped download, share chooser, remote stop and dismissal.
- [ ] Verify MediaStore entries remain pending until Rust integrity verification succeeds and are deleted on failure.
- [ ] Verify AndroidKeyStore create/store/load, app restart, profile isolation, key invalidation and reinstall behaviour.
- [ ] Run the real Pixel/GrapheneOS cross-profile test matrix after the build passes.

## 11. Safe cleanup order

1. Remove or wire the unused `ACTION_POLL` action after a final full-tree search.
2. Add/retain comments documenting Rust JNI call sites and Android component entry points.
3. Add automated checks for JNI method/signature consistency and manifest component coverage where practical.
4. Complete Android Lint/build and device acceptance tests.
5. Only after parity is accepted, remove the legacy `:app` module in a separate commit if the user wants it removed.
6. Keep the transport probe until the GrapheneOS transport investigation and regression tests no longer need it.

## 12. Final decision

| Question | Audit answer |
|---|---|
| Is all Kotlin migration complete? | **No.** The new Android host still has nine Kotlin platform-integration classes. |
| Are those nine classes unused? | **No.** Each has a concrete Android or JNI runtime path. |
| Can any complete production Kotlin class be safely deleted now? | **None identified.** |
| Is there a likely dead item? | `ClientActionService.ACTION_POLL` constant/forced-poll branch; verify with final full-tree search before removal. |
| Can the old Kotlin app be removed? | Eventually, after Rust parity/device acceptance; not as part of this audit. |
| Can the transport probe be removed? | Not recommended while GrapheneOS transport validation is ongoing. |
| Should the UI redesign proceed? | It can proceed after this boundary is accepted, but must preserve the Android host adapters and current JNI contract. |

**Bottom line:** the correct next engineering objective is to keep the nine Kotlin files as a deliberately small Android platform shell, remove only confirmed dead branches, and prove the Rust/Kotlin boundary through build and device tests. Do not attempt a blind Kotlin file deletion or a zero-Kotlin target.
