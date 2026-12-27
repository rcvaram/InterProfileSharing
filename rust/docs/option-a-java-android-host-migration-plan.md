# Option A: Rust + Minimal Java Android Host — Migration Plan

- **Repository:** `rcvaram/InterProfileSharing`
- **Target branch:** `rust-migration`
- **Plan date:** 2026-12-27
- **Baseline audit:** `rust/docs/kotlin-usage-audit.md`
- **Scope:** Convert the nine Kotlin classes in the production Rust Android host to Java, remove the Kotlin Android Gradle plugin from that host, and preserve the Rust + Slint application architecture.
- **Status:** Plan only. No application source, build configuration, or runtime behaviour is changed by this document.

## 1. Objective and definition of done

Deliver a production Android APK with:

- Rust owning application workflows, UI (Slint), protocol, cryptography, transport, share state and transfer verification.
- Java owning only Android framework integration and lifecycle entry points.
- No Kotlin source files in `android-rust/rust-app`.
- No Kotlin Android Gradle plugin in the `android-rust` build.
- The existing Rust JNI library and Android framework behaviour preserved.
- No requirement to remove Android ART, Android framework APIs, Gradle, or the JDK used by Android builds.

**Important scope boundary:** Option A applies to the production Rust host under `android-rust/rust-app`. The legacy Kotlin application under `app/` and the Kotlin transport-probe project under `tools/transport-probe/` are separate projects. They remain untouched in this migration and may continue to use Kotlin and their own build configuration.

## 2. Current baseline

The prior static audit found 27 Kotlin files in three independent areas:

| Area | Files | Option A action |
|---|---:|---|
| Production Rust Android host | 9 | Convert all nine to Java |
| Legacy application module (`app/`) | 12 | Leave unchanged for now |
| GrapheneOS transport probe | 6 | Leave unchanged as diagnostic tooling |
| **Total** | **27** | Only the nine production-host files are in scope |

The production host currently applies:

- `com.android.application`
- `org.jetbrains.kotlin.android`

The module currently targets Java 11 bytecode and Kotlin JVM target 11. The Android CI job provisions JDK 17, Android SDK 34 and NDK 30, cross-compiles `aarch64-linux-android`, then packages the ARM64 Rust shared library into the APK using Gradle.

The Rust library is `libips_slint_ui.so`. The launcher is an Android `NativeActivity` subclass, and the Rust entry point is Slint's `android_main`.

## 3. Target architecture

```text
Android framework / ART
        |
        +-- Java MainActivity (NativeActivity / lifecycle / picker / clipboard)
        +-- Java ShareTrampolineActivity (ACTION_SEND / SEND_MULTIPLE)
        +-- Java ServerForegroundService
        +-- Java ClientActionService
        +-- Java ClientBroadcastReceiver
        +-- Java PlatformBridge (static Android API adapter)
        +-- Java KeystoreStorage
        +-- Java UriHelper
        +-- Java RustBridge (native method declarations / library loading)
                         |
                         | JNI
                         v
             libips_slint_ui.so (Rust + Slint)
                         |
             Rust engine / protocol / crypto /
                  transport / application UI
```

Java classes remain Android-managed framework components where Android requires them. The application engine and user-facing Slint UI remain Rust/native. Java is not a performance optimization by itself; this change primarily removes Kotlin from the production host and simplifies its language/toolchain boundary.

## 4. Class-by-class conversion plan

Keep package names, class names, Android component names, method names and JNI descriptors stable wherever possible. Convert one class at a time and compile after each logical group.

| Existing Kotlin class | Java target | Migration notes |
|---|---|---|
| `MainActivity.kt` | `MainActivity.java` | Keep extending `android.app.NativeActivity`; preserve lifecycle forwarding, permission result handling, document picker, clipboard, shortcut actions and executor behaviour. Preserve manifest metadata and launcher registration. |
| `RustBridge.kt` | `RustBridge.java` | Keep `System.loadLibrary("ips_slint_ui")`; declare the same nine `public static native` methods with identical JVM descriptors. Verify exports against `android_jni.rs`. |
| `PlatformBridge.kt` | `PlatformBridge.java` | Convert Kotlin `object` + `@JvmStatic` entry points to Java static methods. Preserve exact class name, method names, static dispatch and descriptors used by Rust class-loader/JNI reflection. Convert notification creation and PendingIntent construction without moving business logic into Java. |
| `KeystoreStorage.kt` | `KeystoreStorage.java` | Preserve AndroidKeyStore AES-GCM wrapping/unwrapping, key alias, transformation, IV/tag format, persisted representation and error behaviour. Do not silently change existing stored-key compatibility. |
| `UriHelper.kt` | `UriHelper.java` | Preserve ContentResolver access, URI grants, staging policy, detached FD ownership, MIME/name/size handling, sanitization and cleanup semantics. Document FD ownership at the Java/Rust boundary. |
| `ServerForegroundService.kt` | `ServerForegroundService.java` | Preserve service lifecycle, foreground notification, stop actions, Rust callbacks and staging cleanup. Verify foreground-service restrictions on target GrapheneOS/Android. |
| `ClientActionService.kt` | `ClientActionService.java` | Preserve every PendingIntent action, polling calls, user-state receiver, MediaStore pending/publish/delete-on-failure flow and chooser actions. Review `ACTION_POLL` separately; remove only after a final full-tree search confirms no producer. |
| `ClientBroadcastReceiver.kt` | `ClientBroadcastReceiver.java` | Preserve manifest receiver filters and boot/package event handling. Test background service-start restrictions on device. |
| `ShareTrampolineActivity.kt` | `ShareTrampolineActivity.java` | Preserve exported Share Sheet entry point, SEND/SEND_MULTIPLE handling, URI grant lifetime and no-history/translucent behaviour. |

No production class is approved for deletion merely because it is being converted. All nine have Android framework or JNI/runtime roles in the prior audit.

## 5. JNI and binary compatibility requirements

The most sensitive part of this migration is preserving the Java-visible ABI expected by Rust.

### 5.1 Rust-to-Java bridge

Rust resolves this exact class name through the application class loader:

`digital.ventral.ips.rust.PlatformBridge`

It invokes static methods by name and JVM descriptor. The Java replacement must preserve these methods and descriptors:

| Method | Required descriptor |
|---|---|
| `queryTransportStatusJson` | `(Landroid/content/Context;)Ljava/lang/String;` |
| `loadMasterKey` | `(Landroid/content/Context;)[B` |
| `storeMasterKey` | `(Landroid/content/Context;[B)Z` |
| `openUriReadFd` | `(Landroid/content/Context;Ljava/lang/String;)I` |
| `requestPickFiles` | `(Landroid/content/Context;)V` |
| `requestShareClipboard` | `(Landroid/content/Context;)V` |
| `copyTextToClipboard` | `(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)V` |
| `ensureForegroundServerService` | `(Landroid/content/Context;Ljava/lang/String;)V` |
| `stopForegroundServerService` | `(Landroid/content/Context;)V` |
| `clearActiveNotifications` | `(Landroid/content/Context;)V` |
| `hasActiveNotifications` | `(Landroid/content/Context;)Z` |
| `postNotificationsJson` | `(Landroid/content/Context;Ljava/lang/String;)V` |

### 5.2 Java-to-Rust native bridge

`RustBridge` must preserve the nine existing static native declarations and their descriptors:

- `nativeOnAppResumed(Context)`
- `nativeShareText(Context, String): String`
- `nativeShareUri(Context, String, String, String, long): String`
- `nativeStopLocalServer(Context)`
- `nativeIsServerRunning(Context): boolean`
- `nativePollRemoteShares(Context, boolean): String`
- `nativeDownloadShareToFd(Context, String, int): String`
- `nativeStopRemoteServer(Context): String`
- `nativeOnNotificationDismissed(Context)`

The JNI exported symbol names in `rust/app/slint-ui/src/android_jni.rs` must remain matched to the Java package/class/method names. Do not change Rust exports just to perform the Kotlin-to-Java conversion.

### 5.3 Runtime and data compatibility

- Preserve the AndroidKeyStore alias and encrypted key blob format.
- Preserve URI permission persistence and staging cleanup rules.
- Preserve detached file descriptor ownership and close semantics.
- Preserve notification action identifiers and PendingIntent request-code/flag behaviour.
- Preserve MediaStore pending state until Rust validation completes; delete incomplete outputs on failure.
- Preserve manifest component class names, exported flags, intent filters and NativeActivity metadata.
- Preserve app package ID and app data location so an in-place update remains possible, subject to normal Android signing/version constraints.

## 6. Gradle changes — only after Java conversion

After all production host Kotlin files have been converted and removed:

1. Remove `id("org.jetbrains.kotlin.android")` from `android-rust/rust-app/build.gradle.kts`.
2. Remove the Kotlin plugin version declaration from `android-rust/build.gradle.kts`.
3. Remove the `kotlinOptions { jvmTarget = "11" }` block.
4. Keep Java `compileOptions` and confirm source/target compatibility.
5. Keep the Android application plugin and current Android SDK/NDK build flow.
6. Confirm no Kotlin plugin is applied transitively or from another script in the `android-rust` build.
7. Do not remove Kotlin plugins from the separate legacy or transport-probe projects as part of this task.

The JDK remains a build prerequisite for the Android Gradle toolchain. Java source will compile to Android DEX bytecode and run on ART. The Rust shared library remains native ARM64 code.

## 7. Recommended implementation phases

### Phase 0 — Freeze and measure the baseline

- Record the exact source commit and ensure the branch is clean.
- Build the current Debug and Release APKs.
- Save APK hashes, APK file sizes, installed package size, DEX/native library sizes and dependency reports.
- Capture baseline device behaviour and timings on the same Pixel/GrapheneOS version used for acceptance.
- Run the existing Rust and Android CI workflows and retain their artifacts.

**Exit gate:** Reproducible baseline APKs and a passing baseline build.

### Phase 1 — Establish Java/JNI contract tests

- Create a checked-in inventory of all Rust JNI native methods and Rust-to-Java static bridge methods.
- Add a script or test that checks Java method names/descriptors against the Rust JNI contract.
- Add checks for manifest component class names and required NativeActivity metadata.
- Record key alias/format, URI FD ownership and notification action contracts.

**Exit gate:** The existing Kotlin implementation passes the contract checks before conversion begins.

### Phase 2 — Convert leaf/platform utility classes

Suggested order:

1. `KeystoreStorage`
2. `UriHelper`
3. `RustBridge`

Convert each to Java, compile, and run targeted tests. Keep class and method names stable.

**Exit gate:** Java classes compile and key/URI/JNI boundary tests pass.

### Phase 3 — Convert Rust-facing PlatformBridge

- Convert Kotlin object semantics to Java static methods.
- Preserve every Rust-reflected class and method descriptor listed above.
- Preserve notification JSON parsing and PendingIntent action construction exactly.
- Verify Rust can load the Java class and invoke every bridge method on a device.

**Exit gate:** JNI bridge smoke test passes for every method, including Keystore and URI FD paths.

### Phase 4 — Convert Android component entry points

Suggested order:

1. `ServerForegroundService`
2. `ClientActionService`
3. `ClientBroadcastReceiver`
4. `ShareTrampolineActivity`
5. `MainActivity`

Preserve manifest registration and intent contracts. Convert the launcher activity last because it hosts the Slint NativeActivity lifecycle and connects several flows.

**Exit gate:** All launcher, Share Sheet, shortcut, service, receiver and notification action tests pass.

### Phase 5 — Remove Kotlin from production host build

- Confirm `android-rust/rust-app/src/main` has no `.kt` files.
- Remove Kotlin plugin declarations and Kotlin compiler options from the `android-rust` project only.
- Build Debug and Release APKs from a clean workspace.
- Inspect APK contents to verify the ARM64 Rust library and expected Java/DEX components are present.
- Run Android Lint and dependency analysis.

**Exit gate:** Clean Gradle build with no Kotlin plugin or Kotlin source in the production Rust host.

### Phase 6 — Device acceptance and regression

Run the test matrix in §8 on the Pixel 10 Pro / GrapheneOS profiles. Do not call the migration complete based only on compilation.

**Exit gate:** All critical workflows pass; no regression in cross-profile transport, security or persistence.

### Phase 7 — Compare size and performance

Compare original Kotlin app, current Rust+Kotlin host and Rust+Java host using the same build type, device, OS, profile state, data and test conditions. Report measured results, not estimates.

**Exit gate:** A reproducible report states APK size, installed size, startup, memory, CPU and transfer results. Do not claim a performance improvement unless the measurements support it.

## 8. Required validation matrix

| Area | Required tests |
|---|---|
| Build | Clean Debug and Release builds; Rust tests/Clippy; Android Lint; APK inspection |
| Native loading | `System.loadLibrary`, NativeActivity metadata, Slint startup and Rust `android_main` |
| JNI | All nine native methods and all twelve Rust-to-Java static bridge methods |
| Lifecycle | Cold launch, resume, pause, recreation, permission result and process restart |
| Share Sheet | Single text, single file, multiple files, URI grant expiry and malformed input |
| File picker | Single/multiple selection, persistable grants, provider errors, large files and cleanup |
| Clipboard | Plain text, multiple items, content URI, empty clipboard and clipboard restrictions |
| Local server | Start, notification update, user stop, service destruction, process death and restart |
| Client actions | Copy text, single download, group download, download-and-share, remote stop and dismissal |
| Storage | MediaStore pending/publish only after verified transfer; cleanup on error/cancel |
| Keystore | First creation, store/load, process restart, profile isolation, invalidation and upgrade |
| Receiver | Boot, locked boot, package replaced/unsuspended and background-start restrictions |
| GrapheneOS | Owner-to-secondary and secondary-to-secondary profile matrix; permission and process lifecycle |
| Upgrade | Install Java-host APK over existing package without losing app data or wrapped master key |

Test both successful and failure paths. A successful build does not prove Android framework behaviour or GrapheneOS cross-profile connectivity.

## 9. Risks and controls

| Risk | Control |
|---|---|
| Kotlin object static method ABI changes during Java conversion | Keep class/method names and descriptors; inspect compiled bytecode with `javap` or DEX tooling and run on-device JNI smoke tests. |
| Rust cannot find PlatformBridge after conversion | Keep the exact fully qualified class name and class-loader lookup contract. |
| AndroidKeyStore data becomes unreadable | Preserve alias, algorithm, IV/tag format and stored blob format; test upgrade using existing data. |
| URI permission or FD lifetime changes | Document ownership and test provider-backed URIs, detached descriptors and cleanup. |
| Activity/service lifecycle regression | Convert components separately and test framework dispatch on device. |
| Notification PendingIntent behaviour changes | Preserve action strings, target components, request codes and flags; test every action. |
| Legacy/probe Kotlin accidentally removed | Scope changes to `android-rust/rust-app` and its Gradle build only. |
| Claimed size/speed improvements do not materialize | Benchmark all three baselines and publish measured numbers. |

## 10. Explicit non-goals

This plan does **not**:

- Remove Android ART or the Android application framework.
- Remove the JDK or Gradle from the Android build.
- Rewrite Rust application logic or the Slint UI.
- Change the wire protocol, cryptographic format, transport or profile architecture.
- Change package ID, signing identity, app storage paths or permissions as part of language conversion.
- Remove the legacy Kotlin application or transport-probe project.
- Redesign the UI.
- Claim that Java is faster or smaller than Kotlin.
- Remove any production Android component without a separately reviewed replacement and passing regression tests.

## 11. Completion checklist

- [ ] Baseline source commit, APKs and measurements recorded.
- [ ] JNI and Android component contract tests added and passing.
- [ ] All nine production host Kotlin classes converted to Java.
- [ ] No `.kt` files remain under `android-rust/rust-app`.
- [ ] Kotlin Android plugin removed from `android-rust` only.
- [ ] Rust JNI names/descriptors unchanged and verified.
- [ ] Keystore and URI compatibility tests pass.
- [ ] Manifest, Share Sheet, shortcuts, services, receiver and notification actions pass.
- [ ] Clean Debug and Release builds pass.
- [ ] Pixel 10 Pro GrapheneOS acceptance matrix passes.
- [ ] Size/performance comparison report completed.
- [ ] Legacy app and transport-probe projects remain intact.

## 12. Final engineering decision

Proceed with Option A as a controlled language migration of the production Android adapter, not as a rewrite of the application.

The first implementation task should be Phase 0 and Phase 1: freeze the baseline and add contract checks. Do not begin by deleting the Kotlin plugin or bulk-renaming source files. Keep the current Rust engine, Slint UI, JNI contract, package identity and Android behaviour stable until the Java host has passed the same tests.
