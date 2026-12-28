use crate::android_content::{
    clear_staging, download_verified_to_mediastore, open_detached_read_fd, resolve_and_stage_uri,
    ResolvedShareUri,
};
use crate::android_dex_picker::{build_picker_fragment_dex, PICKER_FRAGMENT_CLASS_DOT};
use crate::android_keystore::{load_master_key, store_master_key};
use crate::android_notifications::{
    cancel_all_notifications, cancel_notification, ensure_channel, get_notification_manager,
    has_active_share_notifications, has_post_notifications_permission, new_notification_builder,
    notify_builder, pending_activity, post_local_server_notification, post_notification_plan,
    ACTION_COPY_TEXT, ACTION_DOWNLOAD_GROUP, ACTION_DOWNLOAD_SINGLE, ACTION_NOTIFICATION_DISMISSED,
    ACTION_REMOTE_SHUTDOWN, ACTION_SHARE_GROUP, ACTION_SHARE_SINGLE, ACTION_STOP_LOCAL,
    EXTRA_FILE_MIME, EXTRA_FILE_NAME, EXTRA_GROUP_JSON, EXTRA_NOTIFICATION_ID, EXTRA_SHARE_ID,
    EXTRA_TEXT, ICON_DOWNLOAD, ICON_DOWNLOAD_DONE, ICON_ERROR, INTENT_FLAG_ACTIVITY_CLEAR_TOP,
    INTENT_FLAG_ACTIVITY_NEW_TASK, INTENT_FLAG_GRANT_READ_URI, LOCAL_SERVER_NOTIFICATION_ID,
    PI_FLAG_IMMUTABLE, PI_FLAG_UPDATE_CURRENT, REMOTE_SHUTDOWN_NOTIFICATION_ID,
};
use crate::engine::{AppEngine, GroupFileSpec, NotificationPlanItem, PlatformCallbacks};
use crate::ui_binding::bind_window;
use crate::MainWindow;
use ips_core::{format_human_bytes, sanitize_filename};
use ips_crypto::KdfParams;
use ips_transport::PlatformTransportStatus;
use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::jint;
use jni::{JNIEnv, JavaVM, NativeMethod};
use slint::android::android_activity::{MainEvent, PollEvent};
use slint::ComponentHandle;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const ACTION_SHORTCUT_SHARE_CLIPBOARD: &str = "digital.ventral.ips.rust.action.SHARE_CLIPBOARD";
pub const ACTION_SHORTCUT_CHECK_SHARES: &str = "digital.ventral.ips.rust.action.CHECK_SHARES";

const PICKER_REQUEST_CODE: i32 = 2002;
const ACTIVITY_RESULT_OK: i32 = -1;
const INTENT_FLAG_GRANT_PERSISTABLE_URI: i32 = 0x0000_0040;
const PICKER_FRAGMENT_TAG: &str = "ips_rust_picker";

static GLOBAL_ENGINE: OnceLock<Arc<AppEngine>> = OnceLock::new();
static GLOBAL_ANDROID_BRIDGE: OnceLock<Arc<PureRustAndroidCallbacks>> = OnceLock::new();
static ACTIVE_UI_WINDOWS: AtomicUsize = AtomicUsize::new(0);

struct UiWindowCountGuard;

impl UiWindowCountGuard {
    fn acquire() -> Self {
        ACTIVE_UI_WINDOWS.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for UiWindowCountGuard {
    fn drop(&mut self) {
        ACTIVE_UI_WINDOWS.fetch_sub(1, Ordering::SeqCst);
    }
}

struct PureRustAndroidCallbacks {
    vm: JavaVM,
    app_context: GlobalRef,
    no_backup_dir: PathBuf,
    focused_activity: Mutex<Option<GlobalRef>>,
    picker_class: Mutex<Option<GlobalRef>>,
}

impl PureRustAndroidCallbacks {
    fn set_focused_activity(&self, act: Option<GlobalRef>) {
        if let Ok(mut guard) = self.focused_activity.lock() {
            *guard = act;
        }
    }

    fn current_activity_or_app(&self) -> GlobalRef {
        self.focused_activity
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(|| self.app_context.clone())
    }

    /// Loads (once per process) the synthesized `PickerFragment` via the documented
    /// `InMemoryDexClassLoader` and binds its two native methods with `RegisterNatives`.
    fn ensure_picker_fragment_class(&self, env: &mut JNIEnv<'_>) -> Result<GlobalRef, String> {
        let mut guard = self
            .picker_class
            .lock()
            .map_err(|_| "picker class lock poisoned".to_string())?;
        if let Some(c) = guard.as_ref() {
            return Ok(c.clone());
        }

        let dex = build_picker_fragment_dex();
        let arr = env.byte_array_from_slice(&dex).map_err(|e| e.to_string())?;
        let arr_obj = JObject::from(arr);
        let buf = env
            .call_static_method(
                "java/nio/ByteBuffer",
                "wrap",
                "([B)Ljava/nio/ByteBuffer;",
                &[JValue::Object(&arr_obj)],
            )
            .and_then(|v| v.l())
            .map_err(|e| format!("ByteBuffer.wrap failed: {e}"))?;
        let parent = env
            .call_static_method(
                "java/lang/ClassLoader",
                "getSystemClassLoader",
                "()Ljava/lang/ClassLoader;",
                &[],
            )
            .and_then(|v| v.l())
            .map_err(|e| format!("getSystemClassLoader failed: {e}"))?;
        let loader = env
            .new_object(
                "dalvik/system/InMemoryDexClassLoader",
                "(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V",
                &[JValue::Object(&buf), JValue::Object(&parent)],
            )
            .map_err(|e| format!("InMemoryDexClassLoader failed: {e}"))?;
        let name_j = env
            .new_string(PICKER_FRAGMENT_CLASS_DOT)
            .map_err(|e| e.to_string())?;
        let cls_obj = env
            .call_method(
                &loader,
                "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                &[JValue::Object(&JObject::from(name_j))],
            )
            .and_then(|v| v.l())
            .map_err(|e| format!("loadClass(PickerFragment) failed: {e}"))?;
        let jcls = JClass::from(cls_obj);
        env.register_native_methods(
            &jcls,
            &[
                NativeMethod {
                    name: "nativeRunOnUiThread".into(),
                    sig: "()V".into(),
                    fn_ptr: native_picker_run_on_ui_thread as *mut c_void,
                },
                NativeMethod {
                    name: "nativeOnPickerResult".into(),
                    sig: "(IILandroid/content/Intent;)V".into(),
                    fn_ptr: native_on_picker_result as *mut c_void,
                },
            ],
        )
        .map_err(|e| format!("RegisterNatives failed: {e}"))?;
        let global = env.new_global_ref(&jcls).map_err(|e| e.to_string())?;
        *guard = Some(global.clone());
        log::info!("Loaded synthesized PickerFragment via InMemoryDexClassLoader");
        Ok(global)
    }

    fn with_env<T, F>(&self, f: F) -> Result<T, String>
    where
        F: FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> Result<T, String>,
    {
        let mut env = self
            .vm
            .attach_current_thread()
            .map_err(|e| format!("JNI attach failed: {e}"))?;
        let ctx_ref = self.app_context.clone();
        env.with_local_frame(64, |env| -> jni::errors::Result<Result<T, String>> {
            let res = f(env, ctx_ref.as_obj());
            Ok(finalize_jni_result(env, res))
        })
        .map_err(|e| e.to_string())?
    }

    fn with_focused_context<T, F>(&self, f: F) -> Result<T, String>
    where
        F: FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> Result<T, String>,
    {
        let mut env = self
            .vm
            .attach_current_thread()
            .map_err(|e| format!("JNI attach failed: {e}"))?;
        let ctx_ref = self.current_activity_or_app();
        env.with_local_frame(64, |env| -> jni::errors::Result<Result<T, String>> {
            let res = f(env, ctx_ref.as_obj());
            Ok(finalize_jni_result(env, res))
        })
        .map_err(|e| e.to_string())?
    }
}

fn take_jni_exception_class(env: &mut JNIEnv<'_>) -> Option<String> {
    if !env.exception_check().unwrap_or(false) {
        return None;
    }
    let exc = env.exception_occurred().ok()?;
    let _ = env.exception_clear();
    if exc.is_null() {
        return Some("java.lang.Throwable".into());
    }
    let cls_name = (|| -> Option<String> {
        let cls_obj = env
            .call_method(&exc, "getClass", "()Ljava/lang/Class;", &[])
            .ok()?
            .l()
            .ok()?;
        if cls_obj.is_null() {
            return None;
        }
        let name_obj = env
            .call_method(&cls_obj, "getName", "()Ljava/lang/String;", &[])
            .ok()?
            .l()
            .ok()?;
        if name_obj.is_null() {
            return None;
        }
        env.get_string(&JString::from(name_obj))
            .ok()
            .map(Into::into)
    })();
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    Some(cls_name.unwrap_or_else(|| "java.lang.Throwable".into()))
}

fn finalize_jni_result<T>(env: &mut JNIEnv<'_>, res: Result<T, String>) -> Result<T, String> {
    if let Some(exc_cls) = take_jni_exception_class(env) {
        log::warn!("JNI call raised Java exception: {exc_cls}");
        return match res {
            Ok(_) => Err(format!("Android framework exception: {exc_cls}")),
            Err(e) => Err(format!("{e} ({exc_cls})")),
        };
    }
    res
}

fn check_permission(env: &mut JNIEnv<'_>, ctx: &JObject<'_>, perm: &str) -> bool {
    let Ok(p_j) = env.new_string(perm) else {
        return false;
    };
    let ok = env
        .call_method(
            ctx,
            "checkSelfPermission",
            "(Ljava/lang/String;)I",
            &[JValue::Object(&JObject::from(p_j))],
        )
        .and_then(|v| v.i())
        .map(|v| v == 0)
        .unwrap_or(false);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    ok
}

fn show_toast(env: &mut JNIEnv<'_>, ctx: &JObject<'_>, msg: &str, long_duration: bool) {
    let Ok(msg_j) = env.new_string(msg) else {
        return;
    };
    let dur = i32::from(long_duration);
    if let Ok(toast_val) = env.call_static_method(
        "android/widget/Toast",
        "makeText",
        "(Landroid/content/Context;Ljava/lang/CharSequence;I)Landroid/widget/Toast;",
        &[
            JValue::Object(ctx),
            JValue::Object(&JObject::from(msg_j)),
            JValue::Int(dur),
        ],
    ) {
        if let Ok(toast_obj) = toast_val.l() {
            if !toast_obj.is_null() {
                let _ = env.call_method(&toast_obj, "show", "()V", &[]);
            }
        }
    }
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

fn set_clipboard_plain_text(
    env: &mut JNIEnv<'_>,
    ctx: &JObject<'_>,
    label: &str,
    text: &str,
) -> Result<(), String> {
    let svc_j = env.new_string("clipboard").map_err(|e| e.to_string())?;
    let cm = env
        .call_method(
            ctx,
            "getSystemService",
            "(Ljava/lang/String;)Ljava/lang/Object;",
            &[JValue::Object(&JObject::from(svc_j))],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    if cm.is_null() {
        return Err("ClipboardManager unavailable".into());
    }
    let lbl_j = env.new_string(label).map_err(|e| e.to_string())?;
    let txt_j = env.new_string(text).map_err(|e| e.to_string())?;
    let clip = env
        .call_static_method(
            "android/content/ClipData",
            "newPlainText",
            "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/ClipData;",
            &[
                JValue::Object(&JObject::from(lbl_j)),
                JValue::Object(&JObject::from(txt_j)),
            ],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    env.call_method(
        &cm,
        "setPrimaryClip",
        "(Landroid/content/ClipData;)V",
        &[JValue::Object(&clip)],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

impl PlatformCallbacks for PureRustAndroidCallbacks {
    fn query_transport_status(&self) -> PlatformTransportStatus {
        let socket_probe_ok = std::net::TcpListener::bind("127.0.0.1:0").is_ok();
        let fallback = || PlatformTransportStatus {
            package_name: "digital.ventral.ips.rust".into(),
            user_id: 0,
            sdk_int: 37,
            has_internet_permission: false,
            socket_probe_ok,
            has_notifications_permission: false,
            has_interact_across_users: false,
        };

        self.with_env(|env, ctx| {
            let pkg_obj = env
                .call_method(ctx, "getPackageName", "()Ljava/lang/String;", &[])
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            let package_name: String = env
                .get_string(&JString::from(pkg_obj))
                .map_err(|e| e.to_string())?
                .into();

            let my_uid = env
                .call_static_method("android/os/Process", "myUid", "()I", &[])
                .and_then(|v| v.i())
                .unwrap_or(0);
            let user_id = u32::try_from(my_uid.max(0) / 100_000).unwrap_or(0);

            let sdk_int = env
                .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")
                .and_then(|v| v.i())
                .map(|s| u32::try_from(s.max(0)).unwrap_or(37))
                .unwrap_or(37);

            let has_internet_permission = check_permission(env, ctx, "android.permission.INTERNET");
            let has_notifications_permission =
                check_permission(env, ctx, "android.permission.POST_NOTIFICATIONS");
            let has_interact_across_users =
                check_permission(env, ctx, "android.permission.INTERACT_ACROSS_USERS");

            Ok(PlatformTransportStatus {
                package_name,
                user_id,
                sdk_int,
                has_internet_permission,
                socket_probe_ok,
                has_notifications_permission,
                has_interact_across_users,
            })
        })
        .unwrap_or_else(|_| fallback())
    }

    fn load_wrapped_master_key(&self) -> Result<Option<[u8; 32]>, String> {
        let dir = self.no_backup_dir.clone();
        self.with_env(|env, _ctx| load_master_key(env, &dir))
    }

    fn store_wrapped_master_key(&self, key: &[u8; 32]) -> Result<(), String> {
        let dir = self.no_backup_dir.clone();
        let key_copy = *key;
        self.with_env(|env, _ctx| store_master_key(env, &dir, &key_copy))
    }

    fn open_platform_uri_read_fd(&self, uri: &str) -> Result<i32, String> {
        let dir = self.no_backup_dir.clone();
        let uri_owned = uri.to_string();
        self.with_env(|env, ctx| open_detached_read_fd(env, ctx, &dir, &uri_owned))
    }

    fn request_pick_files(&self) -> Result<String, String> {
        let act_ref = self
            .focused_activity
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .ok_or_else(|| "Main UI activity is not active".to_string())?;

        let res = self.with_env(|env, _app_ctx| {
            let act_obj = act_ref.as_obj();
            if !is_activity_usable(env, act_obj) {
                return Err("Main UI activity is finishing or destroyed".into());
            }

            let probe_intent = build_open_document_intent(env)?;
            let pm = env
                .call_method(
                    act_obj,
                    "getPackageManager",
                    "()Landroid/content/pm/PackageManager;",
                    &[],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            if pm.is_null() {
                return Err("PackageManager unavailable".into());
            }
            let resolved = env
                .call_method(
                    &pm,
                    "resolveActivity",
                    "(Landroid/content/Intent;I)Landroid/content/pm/ResolveInfo;",
                    &[JValue::Object(&probe_intent), JValue::Int(0)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            if resolved.is_null() {
                return Err(
                    "No Android document picker found; share files via any app's Share menu."
                        .into(),
                );
            }

            let cls_ref = self.ensure_picker_fragment_class(env)?;
            let cls_local = env
                .new_local_ref(cls_ref.as_obj())
                .map_err(|e| e.to_string())?;
            let jcls = JClass::from(cls_local);
            let runnable = env
                .new_object(&jcls, "()V", &[])
                .map_err(|e| format!("PickerFragment.<init> failed: {e}"))?;

            env.call_method(
                act_obj,
                "runOnUiThread",
                "(Ljava/lang/Runnable;)V",
                &[JValue::Object(&runnable)],
            )
            .map_err(|e| format!("runOnUiThread failed: {e}"))?;

            Ok("Select one or multiple files to share…".to_string())
        });

        match &res {
            Ok(_) => log::info!("Dispatched pure-Rust ACTION_OPEN_DOCUMENT picker to UI thread"),
            Err(err) => log::error!("Failed dispatching pure-Rust document picker: {err}"),
        }
        res
    }

    fn request_share_clipboard(&self) -> Result<String, String> {
        let engine = GLOBAL_ENGINE
            .get()
            .cloned()
            .ok_or_else(|| "AppEngine not initialized".to_string())?;
        let bridge = GLOBAL_ANDROID_BRIDGE
            .get()
            .cloned()
            .ok_or_else(|| "Android bridge not initialized".to_string())?;
        let res = share_clipboard_from_focused_context(&bridge, &engine);
        match &res {
            Ok(summary) => log::info!("Shared clipboard content ({summary})"),
            Err(err) => log::warn!("Clipboard share failed: {err}"),
        }
        res
    }

    fn copy_text_to_clipboard(&self, label: &str, text: &str) -> Result<(), String> {
        let lbl = label.to_string();
        let txt = text.to_string();
        let res = self.with_env(|env, ctx| {
            set_clipboard_plain_text(env, ctx, &lbl, &txt)?;
            show_toast(env, ctx, "Copied to clipboard", false);
            Ok(())
        });
        if let Err(err) = &res {
            log::error!("Failed copying text to clipboard: {err}");
        }
        res
    }

    fn ensure_foreground_server_service(&self, summary: &str) {
        let s = summary.to_string();
        if let Err(err) = self.with_env(|env, ctx| post_local_server_notification(env, ctx, &s)) {
            log::warn!("Failed posting local server notification: {err}");
        }
    }

    fn stop_foreground_server_service(&self) {
        clear_staging(&self.no_backup_dir);
        if let Err(err) =
            self.with_env(|env, ctx| cancel_notification(env, ctx, LOCAL_SERVER_NOTIFICATION_ID))
        {
            log::warn!("Failed cancelling local server notification: {err}");
        }
    }

    fn clear_active_notifications(&self) {
        if let Err(err) = self.with_env(cancel_all_notifications) {
            log::warn!("Failed clearing active notifications: {err}");
        }
    }

    fn has_active_notifications(&self) -> bool {
        self.with_env(has_active_share_notifications)
            .unwrap_or(false)
    }

    fn post_notifications(&self, items: &[NotificationPlanItem]) {
        let owned = items.to_vec();
        if let Err(err) = self.with_env(|env, ctx| post_notification_plan(env, ctx, &owned)) {
            log::error!("Failed posting notification plan: {err}");
        }
    }
}

fn share_clipboard_from_focused_context(
    bridge: &PureRustAndroidCallbacks,
    engine: &Arc<AppEngine>,
) -> Result<String, String> {
    let dir = bridge.no_backup_dir.clone();
    let extracted: Result<(Vec<String>, Vec<ResolvedShareUri>), String> = bridge
        .with_focused_context(|env, ctx| {
            let svc_j = env.new_string("clipboard").map_err(|e| e.to_string())?;
            let cm = env
                .call_method(
                    ctx,
                    "getSystemService",
                    "(Ljava/lang/String;)Ljava/lang/Object;",
                    &[JValue::Object(&JObject::from(svc_j))],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            if cm.is_null() {
                return Err("ClipboardManager unavailable".into());
            }
            let clip = env
                .call_method(&cm, "getPrimaryClip", "()Landroid/content/ClipData;", &[])
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            if clip.is_null() {
                show_toast(env, ctx, "Clipboard is empty.", false);
                return Err("Clipboard is empty.".into());
            }
            let count = env
                .call_method(&clip, "getItemCount", "()I", &[])
                .map_err(|e| e.to_string())?
                .i()
                .map_err(|e| e.to_string())?;
            if count <= 0 {
                show_toast(env, ctx, "Clipboard is empty.", false);
                return Err("Clipboard is empty.".into());
            }

            let mut texts = Vec::new();
            let mut files = Vec::new();

            for i in 0..count {
                let item = env
                    .call_method(
                        &clip,
                        "getItemAt",
                        "(I)Landroid/content/ClipData$Item;",
                        &[JValue::Int(i)],
                    )
                    .map_err(|e| e.to_string())?
                    .l()
                    .map_err(|e| e.to_string())?;
                if item.is_null() {
                    continue;
                }
                let uri = env
                    .call_method(&item, "getUri", "()Landroid/net/Uri;", &[])
                    .map_err(|e| e.to_string())?
                    .l()
                    .map_err(|e| e.to_string())?;
                if !uri.is_null() {
                    let scheme_obj = env
                        .call_method(&uri, "getScheme", "()Ljava/lang/String;", &[])
                        .and_then(|v| v.l())
                        .unwrap_or_else(|_| JObject::null());
                    if !scheme_obj.is_null() {
                        if let Ok(js) = env.get_string(&JString::from(scheme_obj)) {
                            let scheme: String = js.into();
                            if scheme.eq_ignore_ascii_case("content") {
                                if let Ok(staged) = resolve_and_stage_uri(env, ctx, &dir, &uri) {
                                    files.push(staged);
                                    continue;
                                }
                            }
                        }
                    }
                }

                let cs = env
                    .call_method(
                        &item,
                        "coerceToText",
                        "(Landroid/content/Context;)Ljava/lang/CharSequence;",
                        &[JValue::Object(ctx)],
                    )
                    .and_then(|v| v.l())
                    .unwrap_or_else(|_| JObject::null());
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_clear();
                }
                if !cs.is_null() {
                    let s_obj = env
                        .call_method(&cs, "toString", "()Ljava/lang/String;", &[])
                        .and_then(|v| v.l())
                        .unwrap_or_else(|_| JObject::null());
                    if !s_obj.is_null() {
                        if let Ok(js) = env.get_string(&JString::from(s_obj)) {
                            let txt: String = js.into();
                            if !txt.trim().is_empty() {
                                texts.push(txt);
                            }
                        }
                    }
                }
            }

            Ok((texts, files))
        });

    let (texts, files) = extracted?;
    if texts.is_empty() && files.is_empty() {
        let _ = bridge.with_env(|env, ctx| {
            show_toast(env, ctx, "Clipboard item is not shareable.", false);
            Ok(())
        });
        return Err("Clipboard item is not shareable.".into());
    }

    let mut last_summary = String::new();
    for t in texts {
        last_summary = engine.share_text(t)?;
    }
    for f in files {
        last_summary = engine.share_platform_uri(
            f.staged_uri,
            f.display_name,
            Some(f.mime_type),
            Some(f.size_bytes),
        )?;
    }

    let _ = bridge.with_env(|env, ctx| {
        show_toast(env, ctx, "Clipboard shared with other profiles.", false);
        Ok(())
    });
    engine.notify_ui_refresh();
    Ok(last_summary)
}

fn is_activity_usable(env: &mut JNIEnv<'_>, act: &JObject<'_>) -> bool {
    let finishing = env
        .call_method(act, "isFinishing", "()Z", &[])
        .and_then(|v| v.z())
        .unwrap_or(true);
    let destroyed = env
        .call_method(act, "isDestroyed", "()Z", &[])
        .and_then(|v| v.z())
        .unwrap_or(true);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    !finishing && !destroyed
}

fn build_open_document_intent<'a>(env: &mut JNIEnv<'a>) -> Result<JObject<'a>, String> {
    let action = env
        .new_string("android.intent.action.OPEN_DOCUMENT")
        .map_err(|e| e.to_string())?;
    let intent = env
        .new_object(
            "android/content/Intent",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&JObject::from(action))],
        )
        .map_err(|e| e.to_string())?;
    let cat = env
        .new_string("android.intent.category.OPENABLE")
        .map_err(|e| e.to_string())?;
    env.call_method(
        &intent,
        "addCategory",
        "(Ljava/lang/String;)Landroid/content/Intent;",
        &[JValue::Object(&JObject::from(cat))],
    )
    .map_err(|e| e.to_string())?;
    let ty = env.new_string("*/*").map_err(|e| e.to_string())?;
    env.call_method(
        &intent,
        "setType",
        "(Ljava/lang/String;)Landroid/content/Intent;",
        &[JValue::Object(&JObject::from(ty))],
    )
    .map_err(|e| e.to_string())?;
    let key = env
        .new_string("android.intent.extra.ALLOW_MULTIPLE")
        .map_err(|e| e.to_string())?;
    env.call_method(
        &intent,
        "putExtra",
        "(Ljava/lang/String;Z)Landroid/content/Intent;",
        &[JValue::Object(&JObject::from(key)), JValue::Bool(1)],
    )
    .map_err(|e| e.to_string())?;
    env.call_method(
        &intent,
        "addFlags",
        "(I)Landroid/content/Intent;",
        &[JValue::Int(
            INTENT_FLAG_GRANT_READ_URI | INTENT_FLAG_GRANT_PERSISTABLE_URI,
        )],
    )
    .map_err(|e| e.to_string())?;
    Ok(intent)
}

fn picker_ui_thread_launch(env: &mut JNIEnv<'_>, cls: &JClass<'_>) -> Result<(), String> {
    let bridge = GLOBAL_ANDROID_BRIDGE
        .get()
        .cloned()
        .ok_or_else(|| "Android bridge not initialized".to_string())?;
    let act_ref = bridge
        .focused_activity
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "Main UI activity is not active".to_string())?;
    let act = act_ref.as_obj();
    if !is_activity_usable(env, act) {
        return Err("Main UI activity is finishing or destroyed".into());
    }

    let fm = env
        .call_method(
            act,
            "getFragmentManager",
            "()Landroid/app/FragmentManager;",
            &[],
        )
        .and_then(|v| v.l())
        .map_err(|e| e.to_string())?;
    let tag = env
        .new_string(PICKER_FRAGMENT_TAG)
        .map_err(|e| e.to_string())?;
    let tag_obj = JObject::from(tag);
    let mut frag = env
        .call_method(
            &fm,
            "findFragmentByTag",
            "(Ljava/lang/String;)Landroid/app/Fragment;",
            &[JValue::Object(&tag_obj)],
        )
        .and_then(|v| v.l())
        .map_err(|e| e.to_string())?;
    if frag.is_null() {
        frag = env
            .new_object(cls, "()V", &[])
            .map_err(|e| format!("PickerFragment.<init> failed: {e}"))?;
        let tx = env
            .call_method(
                &fm,
                "beginTransaction",
                "()Landroid/app/FragmentTransaction;",
                &[],
            )
            .and_then(|v| v.l())
            .map_err(|e| e.to_string())?;
        env.call_method(
            &tx,
            "add",
            "(Landroid/app/Fragment;Ljava/lang/String;)Landroid/app/FragmentTransaction;",
            &[JValue::Object(&frag), JValue::Object(&tag_obj)],
        )
        .map_err(|e| e.to_string())?;
        env.call_method(&tx, "commitNowAllowingStateLoss", "()V", &[])
            .map_err(|e| format!("commitNowAllowingStateLoss failed: {e}"))?;
    }

    let intent = build_open_document_intent(env)?;
    env.call_method(
        &frag,
        "startActivityForResult",
        "(Landroid/content/Intent;I)V",
        &[JValue::Object(&intent), JValue::Int(PICKER_REQUEST_CODE)],
    )
    .map_err(|e| format!("startActivityForResult failed: {e}"))?;
    Ok(())
}

/// Runs on Android's Java main UI thread (via `Activity.runOnUiThread(PickerFragment)`).
extern "system" fn native_picker_run_on_ui_thread(mut env: JNIEnv<'_>, cls: JClass<'_>) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let res = picker_ui_thread_launch(&mut env, &cls);
        let res = finalize_jni_result(&mut env, res);
        if let Err(err) = res {
            log::error!("Document picker launch failed on UI thread: {err}");
            if let Some(engine) = GLOBAL_ENGINE.get() {
                engine.notify_ui_banner(format!("File picker failed: {err}"));
            }
        }
    }));
}

/// Removes the transient headless `PickerFragment` from `FragmentManager` once `onActivityResult`
/// fires so Android never attempts to restore an `InMemoryDexClassLoader` fragment across process death.
fn detach_picker_fragment(env: &mut JNIEnv<'_>, bridge: &PureRustAndroidCallbacks) {
    let Some(act_ref) = bridge.focused_activity.lock().ok().and_then(|g| g.clone()) else {
        return;
    };
    let act = act_ref.as_obj();
    if !is_activity_usable(env, act) {
        return;
    }
    let _ = (|| -> Result<(), jni::errors::Error> {
        let fm = env
            .call_method(
                act,
                "getFragmentManager",
                "()Landroid/app/FragmentManager;",
                &[],
            )?
            .l()?;
        if fm.is_null() {
            return Ok(());
        }
        let tag = env.new_string(PICKER_FRAGMENT_TAG)?;
        let frag = env
            .call_method(
                &fm,
                "findFragmentByTag",
                "(Ljava/lang/String;)Landroid/app/Fragment;",
                &[JValue::Object(&JObject::from(tag))],
            )?
            .l()?;
        if !frag.is_null() {
            let tx = env
                .call_method(
                    &fm,
                    "beginTransaction",
                    "()Landroid/app/FragmentTransaction;",
                    &[],
                )?
                .l()?;
            if !tx.is_null() {
                let _ = env.call_method(
                    &tx,
                    "remove",
                    "(Landroid/app/Fragment;)Landroid/app/FragmentTransaction;",
                    &[JValue::Object(&frag)],
                );
                let _ = env.call_method(&tx, "commitAllowingStateLoss", "()I", &[]);
            }
        }
        Ok(())
    })();
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

fn collect_picker_uris(env: &mut JNIEnv<'_>, data: &JObject<'_>) -> Result<Vec<GlobalRef>, String> {
    let mut out = Vec::new();
    let clip = env
        .call_method(data, "getClipData", "()Landroid/content/ClipData;", &[])
        .and_then(|v| v.l())
        .map_err(|e| e.to_string())?;
    if !clip.is_null() {
        let count = env
            .call_method(&clip, "getItemCount", "()I", &[])
            .and_then(|v| v.i())
            .map_err(|e| e.to_string())?;
        for i in 0..count {
            let item = env
                .call_method(
                    &clip,
                    "getItemAt",
                    "(I)Landroid/content/ClipData$Item;",
                    &[JValue::Int(i)],
                )
                .and_then(|v| v.l())
                .map_err(|e| e.to_string())?;
            if item.is_null() {
                continue;
            }
            let uri = env
                .call_method(&item, "getUri", "()Landroid/net/Uri;", &[])
                .and_then(|v| v.l())
                .map_err(|e| e.to_string())?;
            if !uri.is_null() {
                out.push(env.new_global_ref(&uri).map_err(|e| e.to_string())?);
            }
        }
    }
    if out.is_empty() {
        let uri = env
            .call_method(data, "getData", "()Landroid/net/Uri;", &[])
            .and_then(|v| v.l())
            .map_err(|e| e.to_string())?;
        if !uri.is_null() {
            out.push(env.new_global_ref(&uri).map_err(|e| e.to_string())?);
        }
    }
    Ok(out)
}

/// Runs on Android's Java main UI thread when the document picker returns.
extern "system" fn native_on_picker_result(
    mut env: JNIEnv<'_>,
    _cls: JClass<'_>,
    req_code: jint,
    res_code: jint,
    data: JObject<'_>,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        handle_picker_result_inner(&mut env, req_code, res_code, &data);
    }));
}

fn handle_picker_result_inner(
    env: &mut JNIEnv<'_>,
    req_code: jint,
    res_code: jint,
    data: &JObject<'_>,
) {
    if req_code != PICKER_REQUEST_CODE {
        return;
    }
    let (Some(engine), Some(bridge)) = (
        GLOBAL_ENGINE.get().cloned(),
        GLOBAL_ANDROID_BRIDGE.get().cloned(),
    ) else {
        return;
    };
    detach_picker_fragment(env, &bridge);
    if res_code != ACTIVITY_RESULT_OK || data.is_null() {
        engine.notify_ui_banner("File selection cancelled.");
        return;
    }

    let uris = {
        let r = collect_picker_uris(env, data);
        finalize_jni_result(env, r)
    };
    let uris = match uris {
        Ok(u) if !u.is_empty() => u,
        Ok(_) => {
            engine.notify_ui_banner("No files were selected.");
            return;
        }
        Err(err) => {
            log::error!("Failed reading picker result: {err}");
            engine.notify_ui_banner(format!("Share failed: {err}"));
            return;
        }
    };

    // Best-effort persistable grant (virtual providers may refuse; staging below is the guarantee).
    let resolver_uris: Vec<GlobalRef> = uris.clone();
    let _ = bridge.with_env(|env, ctx| {
        let resolver = env
            .call_method(
                ctx,
                "getContentResolver",
                "()Landroid/content/ContentResolver;",
                &[],
            )
            .and_then(|v| v.l())
            .map_err(|e| e.to_string())?;
        for u in &resolver_uris {
            let _ = env.call_method(
                &resolver,
                "takePersistableUriPermission",
                "(Landroid/net/Uri;I)V",
                &[JValue::Object(u.as_obj()), JValue::Int(1)],
            );
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
        }
        Ok(())
    });

    // Stage off the UI thread so large copies cannot trigger an ANR.
    std::thread::spawn(move || {
        let dir = bridge.no_backup_dir.clone();
        let staged: Result<Vec<ResolvedShareUri>, String> = bridge.with_env(|env, ctx| {
            let mut items = Vec::with_capacity(uris.len());
            for (idx, u) in uris.iter().enumerate() {
                let staged = resolve_and_stage_uri(env, ctx, &dir, u.as_obj())
                    .map_err(|e| format!("failed staging selected file #{}: {e}", idx + 1))?;
                items.push(staged);
            }
            Ok(items)
        });

        let result = staged.and_then(|items| {
            let n = items.len();
            let mut summary = String::new();
            for item in items {
                summary = engine.share_platform_uri(
                    item.staged_uri,
                    item.display_name,
                    Some(item.mime_type),
                    Some(item.size_bytes),
                )?;
            }
            Ok((n, summary))
        });

        match result {
            Ok((n, summary)) => {
                log::info!("Picker selection: shared {n} file(s)");
                let _ = bridge.with_env(|env, ctx| {
                    show_toast(env, ctx, &format!("Sharing {n} file(s)."), false);
                    Ok(())
                });
                engine.notify_ui_banner(format!("Active: {summary}"));
            }
            Err(err) => {
                log::error!("Picker share failed: {err}");
                if !engine.is_server_running() {
                    clear_staging(&dir);
                }
                let msg = format!("Share failed: {err}");
                let m2 = msg.clone();
                let _ = bridge.with_env(|env, ctx| {
                    show_toast(env, ctx, &m2, true);
                    Ok(())
                });
                engine.notify_ui_banner(msg);
            }
        }
    });
}

fn init_logger_once() {
    static LOGGER: OnceLock<()> = OnceLock::new();
    LOGGER.get_or_init(|| {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("IpsPureRust"),
        );
    });
}

fn ensure_engine_and_bridge(
    env: &mut JNIEnv<'_>,
    activity: &JObject<'_>,
) -> Result<(Arc<AppEngine>, Arc<PureRustAndroidCallbacks>), String> {
    init_logger_once();
    if let (Some(eng), Some(br)) = (GLOBAL_ENGINE.get(), GLOBAL_ANDROID_BRIDGE.get()) {
        return Ok((eng.clone(), br.clone()));
    }

    let vm = env.get_java_vm().map_err(|e| e.to_string())?;

    let app_ctx_local = env
        .call_method(
            activity,
            "getApplicationContext",
            "()Landroid/content/Context;",
            &[],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    let effective_ctx = if app_ctx_local.is_null() {
        activity
    } else {
        &app_ctx_local
    };
    let app_context = env
        .new_global_ref(effective_ctx)
        .map_err(|e| e.to_string())?;

    let dir_obj = env
        .call_method(
            effective_ctx,
            "getNoBackupFilesDir",
            "()Ljava/io/File;",
            &[],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    let path_obj = env
        .call_method(&dir_obj, "getAbsolutePath", "()Ljava/lang/String;", &[])
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    let storage_path: String = env
        .get_string(&JString::from(path_obj))
        .map_err(|e| e.to_string())?
        .into();
    let no_backup_dir = PathBuf::from(&storage_path);

    let bridge = Arc::new(PureRustAndroidCallbacks {
        vm,
        app_context,
        no_backup_dir,
        focused_activity: Mutex::new(None),
        picker_class: Mutex::new(None),
    });
    let callbacks: Arc<dyn PlatformCallbacks> = bridge.clone();
    let created = AppEngine::new(PathBuf::from(storage_path), callbacks, KdfParams::default())?;

    let _ = GLOBAL_ANDROID_BRIDGE.set(bridge);
    let _ = GLOBAL_ENGINE.set(created);

    Ok((
        GLOBAL_ENGINE.get().expect("engine initialized").clone(),
        GLOBAL_ANDROID_BRIDGE
            .get()
            .expect("bridge initialized")
            .clone(),
    ))
}

fn get_intent_string_extra(
    env: &mut JNIEnv<'_>,
    intent: &JObject<'_>,
    key: &str,
) -> Option<String> {
    let k = env.new_string(key).ok()?;
    let val = env
        .call_method(
            intent,
            "getStringExtra",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[JValue::Object(&JObject::from(k))],
        )
        .and_then(|v| v.l())
        .ok()?;
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
        return None;
    }
    if val.is_null() {
        None
    } else {
        env.get_string(&JString::from(val)).ok().map(Into::into)
    }
}

fn get_intent_int_extra(
    env: &mut JNIEnv<'_>,
    intent: &JObject<'_>,
    key: &str,
    default: i32,
) -> i32 {
    let Ok(k) = env.new_string(key) else {
        return default;
    };
    let val = env
        .call_method(
            intent,
            "getIntExtra",
            "(Ljava/lang/String;I)I",
            &[JValue::Object(&JObject::from(k)), JValue::Int(default)],
        )
        .and_then(|v| v.i())
        .unwrap_or(default);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    val
}

fn request_post_notifications_if_needed(env: &mut JNIEnv<'_>, activity: &JObject<'_>) {
    if has_post_notifications_permission(env, activity) {
        return;
    }
    let Ok(perm_j) = env.new_string("android.permission.POST_NOTIFICATIONS") else {
        return;
    };
    let Ok(arr) = env.new_object_array(1, "java/lang/String", &perm_j) else {
        return;
    };
    let _ = env.call_method(
        activity,
        "requestPermissions",
        "([Ljava/lang/String;I)V",
        &[JValue::Object(&JObject::from(arr)), JValue::Int(2001)],
    );
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

enum IntentOutcome {
    /// Action completed headlessly; finish this transient `NativeActivity` instance immediately.
    FinishImmediately,
    /// Proceed to launch the Slint `MainWindow` UI with optional initial status & shortcut flags.
    LaunchUi {
        initial_banner: Option<String>,
        pending_clipboard_shortcut: bool,
        force_poll_on_start: bool,
    },
}

fn handle_startup_intent(
    env: &mut JNIEnv<'_>,
    activity: &JObject<'_>,
    engine: &Arc<AppEngine>,
    bridge: &Arc<PureRustAndroidCallbacks>,
) -> IntentOutcome {
    let intent = match env
        .call_method(activity, "getIntent", "()Landroid/content/Intent;", &[])
        .and_then(|v| v.l())
    {
        Ok(obj) if !obj.is_null() => obj,
        _ => {
            return IntentOutcome::LaunchUi {
                initial_banner: None,
                pending_clipboard_shortcut: false,
                force_poll_on_start: false,
            };
        }
    };

    let action: String = env
        .call_method(&intent, "getAction", "()Ljava/lang/String;", &[])
        .and_then(|v| v.l())
        .ok()
        .and_then(|o| {
            if o.is_null() {
                None
            } else {
                env.get_string(&JString::from(o)).ok().map(Into::into)
            }
        })
        .unwrap_or_default();

    log::info!(
        "Handling NativeActivity startup intent: action='{}'",
        if action.is_empty() {
            "<empty>"
        } else {
            &action
        }
    );

    match action.as_str() {
        ACTION_STOP_LOCAL => {
            engine.stop_local_server();
            show_toast(env, activity, "Stopped sharing.", false);
            IntentOutcome::FinishImmediately
        }
        ACTION_COPY_TEXT => {
            if let Some(text) = get_intent_string_extra(env, &intent, EXTRA_TEXT) {
                let _ = set_clipboard_plain_text(env, activity, "Shared Text", &text);
                show_toast(env, activity, "Text copied to clipboard", false);
            }
            IntentOutcome::FinishImmediately
        }
        ACTION_REMOTE_SHUTDOWN => {
            match engine.stop_remote_server() {
                Ok(()) => {
                    let _ = cancel_notification(env, activity, REMOTE_SHUTDOWN_NOTIFICATION_ID);
                    show_toast(env, activity, "Stopped remote sharing.", false);
                }
                Err(err) => {
                    show_toast(env, activity, &format!("Remote stop failed: {err}"), true);
                }
            }
            IntentOutcome::FinishImmediately
        }
        ACTION_NOTIFICATION_DISMISSED => {
            engine.on_notification_dismissed();
            IntentOutcome::FinishImmediately
        }
        ACTION_DOWNLOAD_SINGLE | ACTION_SHARE_SINGLE => {
            let share_after = action == ACTION_SHARE_SINGLE;
            let Some(share_id) = get_intent_string_extra(env, &intent, EXTRA_SHARE_ID) else {
                return IntentOutcome::FinishImmediately;
            };
            let raw_name = get_intent_string_extra(env, &intent, EXTRA_FILE_NAME)
                .unwrap_or_else(|| "download.bin".into());
            let mime = get_intent_string_extra(env, &intent, EXTRA_FILE_MIME)
                .unwrap_or_else(|| "application/octet-stream".into());
            let notif_id = get_intent_int_extra(env, &intent, EXTRA_NOTIFICATION_ID, 22_000);
            execute_single_download_action(
                env,
                activity,
                engine,
                &share_id,
                &raw_name,
                &mime,
                notif_id,
                share_after,
            );
            IntentOutcome::FinishImmediately
        }
        ACTION_DOWNLOAD_GROUP | ACTION_SHARE_GROUP => {
            let share_after = action == ACTION_SHARE_GROUP;
            let Some(json) = get_intent_string_extra(env, &intent, EXTRA_GROUP_JSON) else {
                return IntentOutcome::FinishImmediately;
            };
            let Ok(files) = serde_json::from_str::<Vec<GroupFileSpec>>(&json) else {
                return IntentOutcome::FinishImmediately;
            };
            let notif_id = get_intent_int_extra(env, &intent, EXTRA_NOTIFICATION_ID, 24_000);
            execute_group_download_action(env, activity, engine, &files, notif_id, share_after);
            IntentOutcome::FinishImmediately
        }
        "android.intent.action.SEND" | "android.intent.action.SEND_MULTIPLE" => {
            let res = process_incoming_share_intent(
                env,
                activity,
                &intent,
                &action,
                engine,
                &bridge.no_backup_dir,
            );
            let ui_already_open = ACTIVE_UI_WINDOWS.load(Ordering::SeqCst) > 0;
            match res {
                Ok(summary) => {
                    show_toast(env, activity, &summary, false);
                    let banner = format!("Active: {summary}");
                    if ui_already_open {
                        engine.notify_ui_banner(banner);
                        IntentOutcome::FinishImmediately
                    } else {
                        engine.notify_ui_refresh();
                        IntentOutcome::LaunchUi {
                            initial_banner: Some(banner),
                            pending_clipboard_shortcut: false,
                            force_poll_on_start: false,
                        }
                    }
                }
                Err(err) => {
                    if !engine.is_server_running() {
                        clear_staging(&bridge.no_backup_dir);
                    }
                    let msg = if err.to_ascii_lowercase().contains("permission is missing") {
                        "Cross-profile permission required — see setup card below.".to_string()
                    } else {
                        format!("Share failed: {err}")
                    };
                    show_toast(env, activity, &msg, true);
                    if ui_already_open {
                        engine.notify_ui_banner(msg);
                        IntentOutcome::FinishImmediately
                    } else {
                        engine.notify_ui_refresh();
                        IntentOutcome::LaunchUi {
                            initial_banner: Some(msg),
                            pending_clipboard_shortcut: false,
                            force_poll_on_start: false,
                        }
                    }
                }
            }
        }
        ACTION_SHORTCUT_SHARE_CLIPBOARD => IntentOutcome::LaunchUi {
            initial_banner: Some("Reading clipboard…".into()),
            pending_clipboard_shortcut: true,
            force_poll_on_start: false,
        },
        ACTION_SHORTCUT_CHECK_SHARES => IntentOutcome::LaunchUi {
            initial_banner: Some("Checking other profiles…".into()),
            pending_clipboard_shortcut: false,
            force_poll_on_start: true,
        },
        _ => IntentOutcome::LaunchUi {
            initial_banner: None,
            pending_clipboard_shortcut: false,
            force_poll_on_start: false,
        },
    }
}

fn extract_uris_from_share_intent<'local>(
    env: &mut JNIEnv<'local>,
    intent: &JObject<'_>,
    is_multiple: bool,
) -> Result<Vec<JObject<'local>>, String> {
    let mut uris = Vec::new();
    let uri_cls = env
        .find_class("android/net/Uri")
        .map_err(|e| e.to_string())?;
    let key_j = env
        .new_string("android.intent.extra.STREAM")
        .map_err(|e| e.to_string())?;
    let key_obj = JObject::from(key_j);
    let uri_cls_obj = JObject::from(uri_cls);

    if is_multiple {
        let list_obj = env
            .call_method(
                intent,
                "getParcelableArrayListExtra",
                "(Ljava/lang/String;Ljava/lang/Class;)Ljava/util/ArrayList;",
                &[JValue::Object(&key_obj), JValue::Object(&uri_cls_obj)],
            )
            .and_then(|v| v.l())
            .unwrap_or_else(|_| JObject::null());
        let _ = take_jni_exception_class(env);
        if !list_obj.is_null() {
            let size = env
                .call_method(&list_obj, "size", "()I", &[])
                .and_then(|v| v.i())
                .unwrap_or(0);
            for idx in 0..size {
                let elem = env
                    .call_method(
                        &list_obj,
                        "get",
                        "(I)Ljava/lang/Object;",
                        &[JValue::Int(idx)],
                    )
                    .map_err(|e| e.to_string())?
                    .l()
                    .map_err(|e| e.to_string())?;
                if !elem.is_null() {
                    uris.push(elem);
                }
            }
        }
    } else {
        let uri_obj = env
            .call_method(
                intent,
                "getParcelableExtra",
                "(Ljava/lang/String;Ljava/lang/Class;)Ljava/lang/Object;",
                &[JValue::Object(&key_obj), JValue::Object(&uri_cls_obj)],
            )
            .and_then(|v| v.l())
            .unwrap_or_else(|_| JObject::null());
        let _ = take_jni_exception_class(env);
        if !uri_obj.is_null() {
            uris.push(uri_obj);
        }
    }

    // Fallback to Intent.getClipData() for apps that attach shared file URIs only via ClipData.
    if uris.is_empty() {
        let clip = env
            .call_method(intent, "getClipData", "()Landroid/content/ClipData;", &[])
            .and_then(|v| v.l())
            .unwrap_or_else(|_| JObject::null());
        let _ = take_jni_exception_class(env);
        if !clip.is_null() {
            let count = env
                .call_method(&clip, "getItemCount", "()I", &[])
                .and_then(|v| v.i())
                .unwrap_or(0);
            for i in 0..count {
                let item = env
                    .call_method(
                        &clip,
                        "getItemAt",
                        "(I)Landroid/content/ClipData$Item;",
                        &[JValue::Int(i)],
                    )
                    .and_then(|v| v.l())
                    .unwrap_or_else(|_| JObject::null());
                if !item.is_null() {
                    let u = env
                        .call_method(&item, "getUri", "()Landroid/net/Uri;", &[])
                        .and_then(|v| v.l())
                        .unwrap_or_else(|_| JObject::null());
                    if !u.is_null() {
                        uris.push(u);
                    }
                }
            }
        }
    }

    Ok(uris)
}

fn process_incoming_share_intent(
    env: &mut JNIEnv<'_>,
    activity: &JObject<'_>,
    intent: &JObject<'_>,
    action: &str,
    engine: &Arc<AppEngine>,
    no_backup_dir: &std::path::Path,
) -> Result<String, String> {
    let is_multiple = action == "android.intent.action.SEND_MULTIPLE";
    let uris = extract_uris_from_share_intent(env, intent, is_multiple)?;

    // Always prioritize attached file/stream URIs over EXTRA_TEXT captions (critical for .vcf, .txt, and captioned media).
    if !uris.is_empty() {
        let mut staged_items = Vec::with_capacity(uris.len());
        for (idx, u) in uris.iter().enumerate() {
            match resolve_and_stage_uri(env, activity, no_backup_dir, u) {
                Ok(staged) => {
                    log::info!(
                        "Staged incoming share URI #{idx} ({} bytes, mime={})",
                        staged.size_bytes,
                        staged.mime_type
                    );
                    staged_items.push(staged);
                }
                Err(err) => {
                    log::error!("Failed staging incoming share URI #{idx}: {err}");
                    return Err(format!("failed staging shared file #{}: {err}", idx + 1));
                }
            }
        }

        let count = staged_items.len();
        let mut summary = String::new();
        for item in staged_items {
            summary = engine.share_platform_uri(
                item.staged_uri,
                item.display_name,
                Some(item.mime_type),
                Some(item.size_bytes),
            )?;
        }
        log::info!("Activated local sharing server for {count} incoming file(s)");
        return Ok(summary);
    }

    if !is_multiple {
        if let Some(shared_text) = get_intent_string_extra(env, intent, "android.intent.extra.TEXT")
        {
            if !shared_text.trim().is_empty() {
                let len = shared_text.len();
                let summary = engine.share_text(shared_text)?;
                log::info!("Activated local sharing server for incoming text ({len} bytes)");
                return Ok(summary);
            }
        }
    }

    log::warn!("Incoming {action} intent had neither accessible stream URIs nor text");
    Err(format!(
        "incoming {action} intent contained no accessible stream or text"
    ))
}

#[allow(clippy::too_many_arguments)]
fn execute_single_download_action(
    env: &mut JNIEnv<'_>,
    activity: &JObject<'_>,
    engine: &Arc<AppEngine>,
    share_id: &str,
    raw_name: &str,
    mime: &str,
    notif_id: i32,
    share_after: bool,
) {
    let safe_name = sanitize_filename(raw_name, "download");
    let can_notify = has_post_notifications_permission(env, activity);
    if can_notify {
        let _ = ensure_channel(env, activity);
        if let Ok(nm) = get_notification_manager(env, activity) {
            let title = if share_after {
                format!("Downloading {safe_name} for sharing")
            } else {
                format!("Downloading {safe_name}")
            };
            if let Ok(b) = new_notification_builder(
                env,
                activity,
                ICON_DOWNLOAD,
                &title,
                "Verifying SHA-256…",
                false,
                true,
                false,
            ) {
                let _ = env.call_method(
                    &b,
                    "setProgress",
                    "(IIZ)Landroid/app/Notification$Builder;",
                    &[JValue::Int(0), JValue::Int(0), JValue::Bool(1)],
                );
                let _ = notify_builder(env, &nm, notif_id, &b);
            }
        }
    }

    let dl_res = download_verified_to_mediastore(env, activity, engine, share_id, &safe_name, mime);

    match dl_res {
        Err(err) => {
            log::error!("Verified single-file download failed for share_id={share_id}: {err}");
            let detail = format!("Could not save {safe_name}: {err}");
            show_toast(env, activity, &detail, true);
            if can_notify {
                if let Ok(nm) = get_notification_manager(env, activity) {
                    if let Ok(b) = new_notification_builder(
                        env,
                        activity,
                        ICON_ERROR,
                        if share_after {
                            "Share failed"
                        } else {
                            "Download failed"
                        },
                        &detail,
                        true,
                        false,
                        true,
                    ) {
                        let _ = notify_builder(env, &nm, notif_id, &b);
                    }
                }
            }
        }
        Ok(uri_global) => {
            log::info!(
                "Verified single-file download committed to MediaStore.Downloads for share_id={share_id}"
            );
            if !share_after {
                show_toast(
                    env,
                    activity,
                    &format!("{safe_name} saved to Downloads"),
                    false,
                );
                if can_notify {
                    if let Ok(nm) = get_notification_manager(env, activity) {
                        if let Ok(b) = new_notification_builder(
                            env,
                            activity,
                            ICON_DOWNLOAD_DONE,
                            "Download complete (SHA-256 verified)",
                            &format!("{safe_name} saved to Downloads"),
                            false,
                            false,
                            true,
                        ) {
                            if let Ok(act_j) = env.new_string("android.intent.action.VIEW") {
                                if let Ok(view_intent) = env.new_object(
                                    "android/content/Intent",
                                    "(Ljava/lang/String;)V",
                                    &[JValue::Object(&JObject::from(act_j))],
                                ) {
                                    if let Ok(mime_j) = env.new_string(mime) {
                                        let _ = env.call_method(
                                            &view_intent,
                                            "setDataAndType",
                                            "(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;",
                                            &[
                                                JValue::Object(uri_global.as_obj()),
                                                JValue::Object(&JObject::from(mime_j)),
                                            ],
                                        );
                                        let _ = env.call_method(
                                            &view_intent,
                                            "addFlags",
                                            "(I)Landroid/content/Intent;",
                                            &[JValue::Int(
                                                INTENT_FLAG_ACTIVITY_NEW_TASK
                                                    | INTENT_FLAG_GRANT_READ_URI,
                                            )],
                                        );
                                        if let Ok(pi) = pending_activity(
                                            env,
                                            activity,
                                            notif_id,
                                            &view_intent,
                                            PI_FLAG_IMMUTABLE | PI_FLAG_UPDATE_CURRENT,
                                        ) {
                                            let _ = env.call_method(
                                                &b,
                                                "setContentIntent",
                                                "(Landroid/app/PendingIntent;)Landroid/app/Notification$Builder;",
                                                &[JValue::Object(&pi)],
                                            );
                                        }
                                    }
                                }
                            }
                            let _ = notify_builder(env, &nm, notif_id, &b);
                        }
                    }
                }
            } else {
                let _ = cancel_notification(env, activity, notif_id);
                let _ = launch_single_share_chooser(
                    env,
                    activity,
                    uri_global.as_obj(),
                    &safe_name,
                    mime,
                );
            }
        }
    }
}

fn launch_single_share_chooser(
    env: &mut JNIEnv<'_>,
    activity: &JObject<'_>,
    uri: &JObject<'_>,
    safe_name: &str,
    mime: &str,
) -> Result<(), String> {
    let act_j = env
        .new_string("android.intent.action.SEND")
        .map_err(|e| e.to_string())?;
    let send = env
        .new_object(
            "android/content/Intent",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&JObject::from(act_j))],
        )
        .map_err(|e| e.to_string())?;
    let mime_j = env.new_string(mime).map_err(|e| e.to_string())?;
    let _ = env.call_method(
        &send,
        "setType",
        "(Ljava/lang/String;)Landroid/content/Intent;",
        &[JValue::Object(&JObject::from(mime_j))],
    );
    let stream_j = env
        .new_string("android.intent.extra.STREAM")
        .map_err(|e| e.to_string())?;
    let _ = env.call_method(
        &send,
        "putExtra",
        "(Ljava/lang/String;Landroid/os/Parcelable;)Landroid/content/Intent;",
        &[
            JValue::Object(&JObject::from(stream_j)),
            JValue::Object(uri),
        ],
    );
    let _ = env.call_method(
        &send,
        "addFlags",
        "(I)Landroid/content/Intent;",
        &[JValue::Int(INTENT_FLAG_GRANT_READ_URI)],
    );

    let title_j = env
        .new_string(format!("Share {safe_name} via"))
        .map_err(|e| e.to_string())?;
    let chooser = env
        .call_static_method(
            "android/content/Intent",
            "createChooser",
            "(Landroid/content/Intent;Ljava/lang/CharSequence;)Landroid/content/Intent;",
            &[
                JValue::Object(&send),
                JValue::Object(&JObject::from(title_j)),
            ],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    let _ = env.call_method(
        &chooser,
        "addFlags",
        "(I)Landroid/content/Intent;",
        &[JValue::Int(
            INTENT_FLAG_ACTIVITY_NEW_TASK | INTENT_FLAG_ACTIVITY_CLEAR_TOP,
        )],
    );
    env.call_method(
        activity,
        "startActivity",
        "(Landroid/content/Intent;)V",
        &[JValue::Object(&chooser)],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn execute_group_download_action(
    env: &mut JNIEnv<'_>,
    activity: &JObject<'_>,
    engine: &Arc<AppEngine>,
    files: &[GroupFileSpec],
    notif_id: i32,
    share_after: bool,
) {
    let can_notify = has_post_notifications_permission(env, activity);
    if can_notify {
        let _ = ensure_channel(env, activity);
    }
    let total_bytes: u64 = files.iter().map(|f| f.size_bytes).sum::<u64>().max(1);
    let mut downloaded_bytes: u64 = 0;
    let mut saved_uris: Vec<GlobalRef> = Vec::with_capacity(files.len());

    for spec in files {
        if can_notify {
            let pct = ((downloaded_bytes.saturating_mul(100)) / total_bytes).min(100) as i32;
            let _ = env.with_local_frame(32, |env| -> jni::errors::Result<()> {
                if let Ok(nm) = get_notification_manager(env, activity) {
                    if let Ok(b) = new_notification_builder(
                        env,
                        activity,
                        ICON_DOWNLOAD,
                        &format!("Downloading {} files…", files.len()),
                        &format!("{pct}% of {}", format_human_bytes(total_bytes)),
                        false,
                        true,
                        false,
                    ) {
                        let _ = env.call_method(
                            &b,
                            "setProgress",
                            "(IIZ)Landroid/app/Notification$Builder;",
                            &[JValue::Int(100), JValue::Int(pct), JValue::Bool(0)],
                        );
                        let _ = notify_builder(env, &nm, notif_id, &b);
                    }
                }
                Ok(())
            });
        }

        let res = env.with_local_frame(
            48,
            |env| -> jni::errors::Result<Result<GlobalRef, String>> {
                Ok(download_verified_to_mediastore(
                    env,
                    activity,
                    engine,
                    &spec.share_id,
                    &spec.display_name,
                    &spec.mime_type,
                ))
            },
        );

        if let Ok(Ok(uri_ref)) = res {
            saved_uris.push(uri_ref);
            downloaded_bytes = downloaded_bytes.saturating_add(spec.size_bytes);
        }
    }

    if saved_uris.len() != files.len() {
        show_toast(
            env,
            activity,
            &format!("Downloaded {} of {} files", saved_uris.len(), files.len()),
            true,
        );
        if can_notify {
            if let Ok(nm) = get_notification_manager(env, activity) {
                if let Ok(b) = new_notification_builder(
                    env,
                    activity,
                    ICON_ERROR,
                    if share_after {
                        "Share failed"
                    } else {
                        "Download incomplete"
                    },
                    &format!("Downloaded {} of {} files", saved_uris.len(), files.len()),
                    false,
                    false,
                    true,
                ) {
                    let _ = notify_builder(env, &nm, notif_id, &b);
                }
            }
        }
        return;
    }

    if !share_after {
        show_toast(
            env,
            activity,
            &format!("{} files saved to Downloads", saved_uris.len()),
            false,
        );
        if can_notify {
            if let Ok(nm) = get_notification_manager(env, activity) {
                if let Ok(b) = new_notification_builder(
                    env,
                    activity,
                    ICON_DOWNLOAD_DONE,
                    "Download complete (SHA-256 verified)",
                    &format!("{} files saved to Downloads", saved_uris.len()),
                    false,
                    false,
                    true,
                ) {
                    if let Ok(act_j) = env.new_string("android.intent.action.VIEW_DOWNLOADS") {
                        if let Ok(open_dl) = env.new_object(
                            "android/content/Intent",
                            "(Ljava/lang/String;)V",
                            &[JValue::Object(&JObject::from(act_j))],
                        ) {
                            let _ = env.call_method(
                                &open_dl,
                                "addFlags",
                                "(I)Landroid/content/Intent;",
                                &[JValue::Int(INTENT_FLAG_ACTIVITY_NEW_TASK)],
                            );
                            if let Ok(pi) = pending_activity(
                                env,
                                activity,
                                notif_id,
                                &open_dl,
                                PI_FLAG_IMMUTABLE | PI_FLAG_UPDATE_CURRENT,
                            ) {
                                let _ = env.call_method(
                                    &b,
                                    "setContentIntent",
                                    "(Landroid/app/PendingIntent;)Landroid/app/Notification$Builder;",
                                    &[JValue::Object(&pi)],
                                );
                            }
                        }
                    }
                    let _ = notify_builder(env, &nm, notif_id, &b);
                }
            }
        }
    } else {
        let _ = cancel_notification(env, activity, notif_id);
        let first_mime = files.first().map(|f| f.mime_type.as_str()).unwrap_or("*/*");
        let _ = launch_group_share_chooser(env, activity, &saved_uris, first_mime);
    }
}

fn launch_group_share_chooser(
    env: &mut JNIEnv<'_>,
    activity: &JObject<'_>,
    uris: &[GlobalRef],
    mime: &str,
) -> Result<(), String> {
    let list = env
        .new_object("java/util/ArrayList", "()V", &[])
        .map_err(|e| e.to_string())?;
    for u in uris {
        let _ = env
            .call_method(
                &list,
                "add",
                "(Ljava/lang/Object;)Z",
                &[JValue::Object(u.as_obj())],
            )
            .map_err(|e| e.to_string())?;
    }

    let act_j = env
        .new_string("android.intent.action.SEND_MULTIPLE")
        .map_err(|e| e.to_string())?;
    let send = env
        .new_object(
            "android/content/Intent",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&JObject::from(act_j))],
        )
        .map_err(|e| e.to_string())?;
    let mime_j = env.new_string(mime).map_err(|e| e.to_string())?;
    let _ = env.call_method(
        &send,
        "setType",
        "(Ljava/lang/String;)Landroid/content/Intent;",
        &[JValue::Object(&JObject::from(mime_j))],
    );
    let stream_j = env
        .new_string("android.intent.extra.STREAM")
        .map_err(|e| e.to_string())?;
    let _ = env.call_method(
        &send,
        "putParcelableArrayListExtra",
        "(Ljava/lang/String;Ljava/util/ArrayList;)Landroid/content/Intent;",
        &[
            JValue::Object(&JObject::from(stream_j)),
            JValue::Object(&list),
        ],
    );
    let _ = env.call_method(
        &send,
        "addFlags",
        "(I)Landroid/content/Intent;",
        &[JValue::Int(INTENT_FLAG_GRANT_READ_URI)],
    );

    let title_j = env
        .new_string(format!("Share {} files via", uris.len()))
        .map_err(|e| e.to_string())?;
    let chooser = env
        .call_static_method(
            "android/content/Intent",
            "createChooser",
            "(Landroid/content/Intent;Ljava/lang/CharSequence;)Landroid/content/Intent;",
            &[
                JValue::Object(&send),
                JValue::Object(&JObject::from(title_j)),
            ],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    let _ = env.call_method(
        &chooser,
        "addFlags",
        "(I)Landroid/content/Intent;",
        &[JValue::Int(
            INTENT_FLAG_ACTIVITY_NEW_TASK | INTENT_FLAG_ACTIVITY_CLEAR_TOP,
        )],
    );
    env.call_method(
        activity,
        "startActivity",
        "(Landroid/content/Intent;)V",
        &[JValue::Object(&chooser)],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    init_logger_once();

    let startup: Result<
        (
            Arc<AppEngine>,
            Arc<PureRustAndroidCallbacks>,
            GlobalRef,
            IntentOutcome,
        ),
        String,
    > = unsafe {
        let vm_res = JavaVM::from_raw(app.vm_as_ptr() as *mut _).map_err(|e| e.to_string());
        match vm_res {
            Ok(vm) => match vm.attach_current_thread() {
                Ok(mut env) => {
                    let act = JObject::from_raw(app.activity_as_ptr() as jni::sys::jobject);
                    (|| {
                        let act_global = env.new_global_ref(&act).map_err(|e| e.to_string())?;
                        let (engine, bridge) = ensure_engine_and_bridge(&mut env, &act)?;
                        let outcome = handle_startup_intent(&mut env, &act, &engine, &bridge);
                        if matches!(outcome, IntentOutcome::FinishImmediately) {
                            let _ = env.call_method(&act, "finish", "()V", &[]);
                        } else {
                            request_post_notifications_if_needed(&mut env, &act);
                        }
                        if env.exception_check().unwrap_or(false) {
                            let _ = env.exception_describe();
                            let _ = env.exception_clear();
                        }
                        Ok((engine, bridge, act_global, outcome))
                    })()
                }
                Err(e) => Err(e.to_string()),
            },
            Err(e) => Err(e),
        }
    };

    let (engine, bridge, activity_global, outcome) = match startup {
        Ok(tuple) => tuple,
        Err(err) => {
            log::error!("Pure-Rust startup initialization failed: {err}");
            return;
        }
    };

    let (initial_banner, pending_clipboard_shortcut, force_poll_on_start) = match outcome {
        IntentOutcome::FinishImmediately => {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            let mut destroyed = false;
            while !destroyed && std::time::Instant::now() < deadline {
                app.poll_events(Some(std::time::Duration::from_millis(50)), |ev| {
                    if matches!(ev, PollEvent::Main(MainEvent::Destroy)) {
                        destroyed = true;
                    }
                });
            }
            return;
        }
        IntentOutcome::LaunchUi {
            initial_banner,
            pending_clipboard_shortcut,
            force_poll_on_start,
        } => (
            initial_banner,
            pending_clipboard_shortcut,
            force_poll_on_start,
        ),
    };

    let _ui_guard = UiWindowCountGuard::acquire();
    bridge.set_focused_activity(Some(activity_global));

    let pending_clip_flag = Arc::new(AtomicBool::new(pending_clipboard_shortcut));
    let eng_events = engine.clone();
    let br_events = bridge.clone();
    let clip_flag_events = pending_clip_flag.clone();

    if let Err(e) = slint::android::init_with_event_listener(app, move |event| match event {
        PollEvent::Main(MainEvent::Resume { .. }) => {
            eng_events.notify_ui_refresh();
            let e_bg = eng_events.clone();
            std::thread::spawn(move || {
                let _ = e_bg.poll_remote_shares(false);
            });
        }
        PollEvent::Main(MainEvent::GainedFocus)
            if clip_flag_events.swap(false, Ordering::SeqCst) =>
        {
            let e_bg = eng_events.clone();
            let b_bg = br_events.clone();
            std::thread::spawn(move || {
                let _ = share_clipboard_from_focused_context(&b_bg, &e_bg);
            });
        }
        _ => {}
    }) {
        log::error!("Failed to initialize Slint Android backend: {e}");
        bridge.set_focused_activity(None);
        return;
    }

    let window = match MainWindow::new() {
        Ok(w) => w,
        Err(e) => {
            log::error!("Failed to construct Slint MainWindow: {e}");
            bridge.set_focused_activity(None);
            return;
        }
    };

    bind_window(&window, engine.clone());
    if let Some(banner) = initial_banner {
        window.set_status_banner(banner.into());
    }

    {
        let eng_bg = engine.clone();
        std::thread::spawn(move || {
            let _ = eng_bg.poll_remote_shares(force_poll_on_start);
        });
    }

    if let Err(e) = window.run() {
        log::error!("Slint event loop exited with error: {e}");
    }
    bridge.set_focused_activity(None);
}
