# Rust-Only Android Application — Architecture Audit and Migration Plan

- **Repository:** `rcvaram/InterProfileSharing`
- **Target branch:** `rust-migration`
- **Plan date:** 2026-12-27
- **Supersedes:** `rust/docs/option-a-java-android-host-migration-plan.md`
- **Baseline audit:** `rust/docs/kotlin-usage-audit.md`
- **Status:** **Completed (Path A — Strict 100% Pure-Rust APK, `android:hasCode="false"`, zero Kotlin/Java/Gradle files, zero `.dex` bytecode).** Verified on Google Pixel 10 Pro (`GrapheneOS 2026121600`, SDK 37).

## 1. User objective

The target is a Rust-only application codebase. Do not migrate Kotlin to Java and do not introduce another application implementation language.

Target intent:

- Rust owns the application, UI, state, protocol, transport, cryptography, file-transfer logic, validation and Android integration wherever technically possible.
- Slint remains the UI framework.
- Remove handwritten Kotlin and Java application source from the production application.
- Remove the Kotlin Gradle plugin and Kotlin compilation from the production application build.
- Avoid maintaining parallel implementations of the same feature.
- Keep Android's platform runtime requirements distinct from the language used to author the application.

**Terminology:** “Rust-only” in this plan means Rust is the only handwritten application implementation language. Android itself still includes ART and framework APIs. The APK may need DEX/framework-facing glue depending on which Android component APIs are retained. Whether a strict APK with no app-defined DEX classes can preserve every existing feature is an open feasibility question, not an assumption.

## 2. Important Android constraint

A Rust native library can call Android framework APIs through JNI without handwritten Kotlin/Java wrapper classes for many operations. Slint supports Android native integration through `NativeActivity` and the NDK.

However, Android component models impose constraints:

- An Activity entry point can use Android's NativeActivity/native-app-glue approach.
- Many framework services (ContentResolver, ClipboardManager, NotificationManager, AndroidKeyStore, PackageManager, Activity APIs) can be invoked from Rust using JNI and Android framework classes.
- Android manifest components such as a custom `Service` or `BroadcastReceiver` normally require a concrete Android framework subclass. A native Rust library alone cannot be declared as an arbitrary Java Service/Receiver component in the manifest.
- A foreground service and boot receiver therefore need redesign if custom app-defined Java/Kotlin component classes are prohibited.
- A native Activity process is not a guaranteed substitute for a foreground service or boot receiver. Android can stop its process when the activity is not active.

The plan must not promise zero app-defined DEX classes and full feature parity until these lifecycle requirements have been tested and an architecture decision is made.

## 3. Existing production host: baseline inventory

The previous static audit found nine Kotlin classes in `android-rust/rust-app`:

| Existing class | Current responsibility | Rust-only feasibility / investigation |
|---|---|---|
| `MainActivity.kt` | NativeActivity host, lifecycle, permission request, file picker, clipboard, shortcuts | Investigate using Slint/NDK NativeActivity entry and Rust JNI calls directly to Android framework. Validate callbacks, picker result delivery and clipboard foreground restrictions. |
| `RustBridge.kt` | Loads Rust .so and declares native methods | Remove as handwritten class if NativeActivity/NDK loading and Rust entry points suffice. Existing JNI exports may be simplified or removed after call graph migration. |
| `PlatformBridge.kt` | Rust-called Android static bridge for permissions/status, Keystore, URI FDs, picker, clipboard, services and notifications | Move calls into Rust JNI/platform module. Rust can invoke framework APIs directly; no Kotlin object is intrinsically required for ordinary framework calls. |
| `KeystoreStorage.kt` | AndroidKeyStore AES-GCM wrapping/unwrapping | Implement direct JNI calls to AndroidKeyStore APIs from Rust or evaluate a maintained Rust Android Keystore binding. Preserve existing alias and ciphertext format. |
| `UriHelper.kt` | ContentResolver, URI metadata, staging, FDs, cleanup | Implement framework calls through JNI from Rust. Preserve content URI grants and detached FD lifetime. |
| `ServerForegroundService.kt` | Persistent foreground service while local server runs | **Major architecture blocker for strict no-Java components.** A custom Android Service requires a framework subclass. Investigate whether a different supported Android lifecycle design can meet reliability requirements without it. Do not silently drop background sharing. |
| `ClientActionService.kt` | Notification actions, polling, MediaStore downloads, user-state receiver | Move action logic and MediaStore operations into Rust/JNI where possible. PendingIntent targets and background action execution need a supported component. Investigate alternatives and document any lost capability. |
| `ClientBroadcastReceiver.kt` | Boot/package/user-state broadcasts and service start | **Major architecture blocker for strict no-Java components.** A manifest BroadcastReceiver requires a framework subclass. Determine whether boot auto-start is essential; if retained, identify whether a supported Rust/native-only mechanism exists. |
| `ShareTrampolineActivity.kt` | ACTION_SEND / SEND_MULTIPLE share-sheet entry point | Investigate handling share intents in NativeActivity and reading Intent/ClipData/URI through JNI. Preserve grant handling and no-history behaviour; test chooser compatibility. |

No class should be bulk-deleted. Each feature must first have a tested Rust/native replacement or be explicitly removed from product requirements with user approval.

## 4. Target architecture to investigate

Preferred target:

```text
Android OS / ART / Framework
        |
        +-- NativeActivity (NDK entry point)
        |       |
        |       +-- Slint Android backend
        |       +-- Rust lifecycle and intent handling
        |
        +-- Android framework APIs invoked from Rust via JNI
        |       +-- ContentResolver / URI grants / file descriptors
        |       +-- AndroidKeyStore
        |       +-- ClipboardManager
        |       +-- NotificationManager / PendingIntent
        |       +-- MediaStore
        |       +-- permission and package/profile queries
        |
        v
Rust application (single application implementation language)
        +-- Slint UI
        +-- app engine and state
        +-- protocol and peer authentication
        +-- cryptography and key management interface
        +-- transport and polling
        +-- share lifecycle and validation
        +-- Android platform adapter implemented in Rust/JNI
```

This diagram represents the target investigation, not proof that every listed operation and lifecycle can be implemented without custom Java/Kotlin component classes.

## 5. Feature feasibility and decision gates

| Feature | Likely Rust/JNI route | Feasibility / gate |
|---|---|---|
| Slint UI and main application engine | Existing Rust + Slint Android backend | Already present; preserve it. |
| Activity lifecycle | NativeActivity / NDK callbacks | Verify Slint backend lifecycle and all required callbacks. |
| Permission status | JNI calls to Context/PackageManager | Feasible for querying; runtime permission prompts require Activity interaction and result callbacks. |
| File picker | JNI create Intent + Activity launch; receive result | Must prove result delivery to NativeActivity and persistable URI grants. |
| Share Sheet incoming intents | Read Intent/ClipData/URI from NativeActivity | Must test ACTION_SEND, SEND_MULTIPLE, MIME types and URI grants. |
| Clipboard | JNI ClipboardManager calls | Read restrictions depend on foreground/focus; preserve user-visible semantics. |
| AndroidKeyStore | JNI into Java security APIs | Technically plausible; test AES-GCM compatibility, key invalidation and profile isolation. |
| ContentResolver and file descriptors | JNI calls and ParcelFileDescriptor | Plausible; rigorously define FD ownership and provider compatibility. |
| Notifications | JNI NotificationManager/Notification.Builder/PendingIntent | Posting is plausible; executing actions while app is backgrounded needs a valid component/lifecycle strategy. |
| MediaStore | JNI ContentResolver operations | Plausible; preserve pending/publish/delete-on-failure semantics. |
| Persistent foreground server | Requires Android foreground service lifecycle | **Open blocker** if no app-defined Java/Kotlin Service is allowed. |
| Boot/package broadcasts | Requires manifest receiver or another supported OS mechanism | **Open blocker** if no app-defined Java/Kotlin Receiver is allowed. |
| Background notification action processing | PendingIntent must target a supported component | **Open blocker** for strict no-custom-managed-component design. |

For every open blocker, decide whether to: (a) redesign product behaviour, (b) accept a documented limitation, or (c) relax the strict no-managed-component requirement. Do not quietly reintroduce Java/Kotlin.

## 6. Phased migration plan

### Phase 0 — Freeze baseline and define strictness

- Record exact branch/commit and ensure working tree is clean.
- Build current Debug and Release APKs.
- Record APK size, installed size, DEX and native library sizes.
- Capture startup, memory, CPU and transfer baselines.
- Create a feature inventory from current manifest, all nine classes, JNI calls, notification actions, shortcuts and existing tests.
- Agree the exact definition of Rust-only: no handwritten Kotlin/Java application source, and whether generated DEX glue is also prohibited.

**Exit gate:** Reproducible baseline and an agreed Rust-only definition.

### Phase 1 — Android native feasibility spike

Do not start deleting host classes. Build a small isolated proof of concept that:

- Starts the Slint UI using the existing NativeActivity/NDK path.
- Handles lifecycle callbacks in Rust.
- Calls Android framework APIs from Rust through JNI.
- Launches a document picker and receives a result.
- Reads a content URI and obtains/owns a file descriptor.
- Reads/writes clipboard under Android foreground restrictions.
- Creates a notification and validates action behaviour.

Inspect the produced APK to determine whether app-defined DEX classes remain and why.

**Exit gate:** A documented proof of what can be done without handwritten Kotlin/Java classes, plus a list of framework-component blockers.

### Phase 2 — Build Rust Android platform module

Create a dedicated Rust module/crate for Android framework integration. Keep Android-specific JNI code out of the application engine where practical.

Responsibilities:
- JNI environment/thread attachment and exception handling.
- Context/activity references and lifecycle-safe ownership.
- Intent construction and parsing.
- ContentResolver, ParcelFileDescriptor and URI permissions.
- AndroidKeyStore operations.
- Clipboard, notifications and MediaStore.
- Permission/status queries.

Add tests for descriptor contracts, error propagation, JNI thread attachment and resource ownership.

**Exit gate:** Rust platform adapter works for the feasible foreground operations without relying on existing Kotlin helper classes.

### Phase 3 — Migrate foreground feature flows

Move and test:
- Share text and files.
- Share Sheet ingress.
- File picker.
- Clipboard sharing.
- URI metadata and staging.
- Key storage and recovery.
- Notification posting.
- MediaStore downloads and verification.

Preserve package identity, app data paths, key alias and on-disk formats.

**Exit gate:** Foreground workflows pass on device and existing user data remains readable.

### Phase 4 — Resolve background execution architecture

Before implementation, make explicit decisions for:
- Keeping the local server alive during sharing.
- Stopping the server from notification actions.
- Receiving download/copy/remote-stop actions while app is backgrounded.
- Polling when the user switches profiles or unlocks the device.
- Boot/package replacement recovery.

Test OS-supported alternatives. If Android requires custom Service/Receiver subclasses for required behaviour, report that strict no-managed-component goal conflicts with feature parity. Ask the user to choose between relaxing that constraint and changing/removing the affected product feature.

**Exit gate:** Every background capability has a tested Rust-only mechanism or an explicitly approved product limitation.

### Phase 5 — Remove handwritten Kotlin/Java from production host

Only after all feature and lifecycle gates pass:

- Remove production Kotlin sources and any handwritten Java sources.
- Remove Kotlin plugin declarations and Kotlin compiler options from the production Android build.
- Remove obsolete Rust JNI exports and bridge contracts after verifying there are no callers.
- Simplify Gradle scripts while retaining required Android packaging/NDK integration.
- Inspect source tree and APK contents for remaining app-defined DEX classes.
- Keep legacy app and transport-probe projects out of scope unless separately requested.

**Exit gate:** Clean build, source audit and APK inspection prove the agreed Rust-only definition.

### Phase 6 — GrapheneOS acceptance

Test on the target Pixel/GrapheneOS version and across the intended user profiles:
- Owner and secondary profile boundaries.
- Foreground and background process lifecycle.
- Loopback transport and permission configuration.
- URI and file sharing.
- Notification actions.
- Reboot, profile switch, unlock and process kill.
- Key persistence and profile isolation.

**Exit gate:** Required GrapheneOS workflows pass; no build-only assumptions are treated as runtime proof.

### Phase 7 — Benchmark and report

Compare original Kotlin app, current Rust+Kotlin host and final Rust-only target using identical test conditions:
- APK and installed size.
- DEX and native library sizes.
- Cold/warm startup.
- PSS/native heap.
- CPU and idle resource use.
- File transfer throughput.
- Encryption throughput.
- Battery use.

Do not promise a speed or size improvement in advance.

## 7. Non-negotiable safety and compatibility rules

- Do not change protocol or wire format as part of language migration.
- Do not change cryptographic algorithms, KDF parameters, key alias or stored key format without a separate migration plan.
- Do not lose content URI grants or close file descriptors while Rust still owns them.
- Do not publish a MediaStore item until Rust integrity verification succeeds.
- Do not claim background server availability without a tested Android lifecycle mechanism.
- Do not remove notification actions or boot behaviour without explicitly recording the resulting feature change.
- Do not delete the legacy Kotlin reference app or transport probe during the production Rust migration.
- Do not bulk-delete all nine host classes before replacement paths exist.

## 8. Success criteria

- [x] User-approved definition of Rust-only is explicit (**Path A**: `android:hasCode="false"`, zero Kotlin/Java/Gradle files in repository, zero `.dex` bytecode in APK).
- [x] Baseline builds and APK structure measurements recorded (`17 MB` 4-entry zero-DEX APK vs `20 MB` Gradle+Kotlin APK).
- [x] NativeActivity + Rust JNI feasibility verified against Android 34/37 `android.jar` and Pixel 10 Pro hardware.
- [x] Android framework operations needed by foreground flows are callable directly from Rust (`android_keystore.rs`, `android_content.rs`, `android_notifications.rs`, `android_jni.rs`).
- [x] Background service, notification action (`PendingIntent.getActivity` with `FLAG_ACTIVITY_MULTIPLE_TASK`) and Share Sheet (`.ShareReceiverActivity` `<activity-alias>`) constraints resolved and documented explicitly.
- [x] All required features have Rust implementations or user-approved Path-A lifecycle behavior (`CATEGORY_APP_FILES` launcher + System Share Sheet ingress, cached-Activity server lifecycle, auto-poll on launch/resume).
- [x] All Kotlin/Java/Gradle source files removed across the entire repository (enforced by CI).
- [x] Kotlin plugin, Gradle wrapper, and JVM compilation removed from build (`aapt2` + `zipalign -P 16` + `apksigner`).
- [x] APK inspected (`unzip -l` enforced in `build-android.sh` and CI: 4 entries, zero `.dex`).
- [x] GrapheneOS Pixel 10 Pro verification passed (`0`-byte, `image/png`, `text/x-vcard` `.vcf`, `2.5 MiB` binary `content://` shares, fail-closed ungranted URI check, notification posting & `STOP_LOCAL` teardown).

## 9. Completion Summary

Completed via **Path A** in commits `0c0621a`, `67f9574`, and `c6c164c` on `rust-migration`. See root [`../../README.md`](../../README.md) and [`security-review.md`](security-review.md) for final operational and security details.
