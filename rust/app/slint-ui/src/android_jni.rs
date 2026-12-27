use crate::engine::{AppEngine, NotificationPlanItem, PlatformCallbacks};
use crate::ui_binding::bind_window;
use crate::MainWindow;
use ips_crypto::KdfParams;
use ips_transport::PlatformTransportStatus;
use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
use jni::sys::{jboolean, jint, jlong, JNI_TRUE};
use jni::{JNIEnv, JavaVM};
use slint::ComponentHandle;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

static GLOBAL_ENGINE: OnceLock<Arc<AppEngine>> = OnceLock::new();

struct AndroidPlatformCallbacks {
    vm: JavaVM,
    app_context: GlobalRef,
    bridge_class: GlobalRef,
}

impl AndroidPlatformCallbacks {
    fn with_env<T, F>(&self, f: F) -> Result<T, String>
    where
        F: FnOnce(&mut JNIEnv<'_>, &JClass<'_>, &JObject<'_>) -> Result<T, String>,
    {
        let mut env = self
            .vm
            .attach_current_thread()
            .map_err(|e| format!("JNI attach failed: {e}"))?;
        let cls_obj = self.bridge_class.as_obj();
        let cls: &JClass<'_> = cls_obj.into();
        let ctx = self.app_context.as_obj();
        let result = f(&mut env, cls, ctx);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
        result
    }
}

#[derive(serde::Deserialize)]
struct KotlinTransportStatusDto {
    package_name: String,
    user_id: u32,
    sdk_int: u32,
    has_internet_permission: bool,
    socket_probe_ok: bool,
    has_notifications_permission: bool,
    has_interact_across_users: bool,
}

impl PlatformCallbacks for AndroidPlatformCallbacks {
    fn query_transport_status(&self) -> PlatformTransportStatus {
        let fallback = || PlatformTransportStatus {
            package_name: "digital.ventral.ips.rust".into(),
            user_id: 0,
            sdk_int: 37,
            has_internet_permission: false,
            socket_probe_ok: false,
            has_notifications_permission: false,
            has_interact_across_users: false,
        };

        self.with_env(|env, cls, ctx| {
            let val = env
                .call_static_method(
                    cls,
                    "queryTransportStatusJson",
                    "(Landroid/content/Context;)Ljava/lang/String;",
                    &[JValue::Object(ctx)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            if val.is_null() {
                return Err("null status JSON".into());
            }
            let jstr = JString::from(val);
            let json_str: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
            let dto: KotlinTransportStatusDto =
                serde_json::from_str(&json_str).map_err(|e| e.to_string())?;
            Ok(PlatformTransportStatus {
                package_name: dto.package_name,
                user_id: dto.user_id,
                sdk_int: dto.sdk_int,
                has_internet_permission: dto.has_internet_permission,
                socket_probe_ok: dto.socket_probe_ok,
                has_notifications_permission: dto.has_notifications_permission,
                has_interact_across_users: dto.has_interact_across_users,
            })
        })
        .unwrap_or_else(|_| fallback())
    }

    fn load_wrapped_master_key(&self) -> Result<Option<[u8; 32]>, String> {
        self.with_env(|env, cls, ctx| {
            let arr_obj = env
                .call_static_method(
                    cls,
                    "loadMasterKey",
                    "(Landroid/content/Context;)[B",
                    &[JValue::Object(ctx)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            if arr_obj.is_null() {
                return Ok(None);
            }
            let jarr = JByteArray::from(arr_obj);
            let mut bytes = env.convert_byte_array(&jarr).map_err(|e| e.to_string())?;
            if bytes.len() != 32 {
                let bad_len = bytes.len();
                zeroize::Zeroize::zeroize(&mut bytes);
                return Err(format!("invalid stored master key length {bad_len}"));
            }
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            zeroize::Zeroize::zeroize(&mut bytes);
            Ok(Some(key))
        })
    }

    fn store_wrapped_master_key(&self, key: &[u8; 32]) -> Result<(), String> {
        self.with_env(|env, cls, ctx| {
            let jarr = env.byte_array_from_slice(key).map_err(|e| e.to_string())?;
            let jarr_obj = JObject::from(jarr);
            let ok = env
                .call_static_method(
                    cls,
                    "storeMasterKey",
                    "(Landroid/content/Context;[B)Z",
                    &[JValue::Object(ctx), JValue::Object(&jarr_obj)],
                )
                .map_err(|e| e.to_string())?
                .z()
                .map_err(|e| e.to_string())?;
            if ok {
                Ok(())
            } else {
                Err("AndroidKeyStore key wrap failed".into())
            }
        })
    }

    fn open_platform_uri_read_fd(&self, uri: &str) -> Result<i32, String> {
        self.with_env(|env, cls, ctx| {
            let juri = env.new_string(uri).map_err(|e| e.to_string())?;
            let juri_obj = JObject::from(juri);
            let fd = env
                .call_static_method(
                    cls,
                    "openUriReadFd",
                    "(Landroid/content/Context;Ljava/lang/String;)I",
                    &[JValue::Object(ctx), JValue::Object(&juri_obj)],
                )
                .map_err(|e| e.to_string())?
                .i()
                .map_err(|e| e.to_string())?;
            if fd < 0 {
                Err(format!("ContentResolver failed to open FD for {uri}"))
            } else {
                Ok(fd)
            }
        })
    }

    fn request_pick_files(&self) {
        let _ = self.with_env(|env, cls, ctx| {
            env.call_static_method(
                cls,
                "requestPickFiles",
                "(Landroid/content/Context;)V",
                &[JValue::Object(ctx)],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        });
    }

    fn request_share_clipboard(&self) {
        let _ = self.with_env(|env, cls, ctx| {
            env.call_static_method(
                cls,
                "requestShareClipboard",
                "(Landroid/content/Context;)V",
                &[JValue::Object(ctx)],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        });
    }

    fn copy_text_to_clipboard(&self, label: &str, text: &str) {
        let _ = self.with_env(|env, cls, ctx| {
            let jlabel = env.new_string(label).map_err(|e| e.to_string())?;
            let jtext = env.new_string(text).map_err(|e| e.to_string())?;
            let l_obj = JObject::from(jlabel);
            let t_obj = JObject::from(jtext);
            env.call_static_method(
                cls,
                "copyTextToClipboard",
                "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)V",
                &[
                    JValue::Object(ctx),
                    JValue::Object(&l_obj),
                    JValue::Object(&t_obj),
                ],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        });
    }

    fn ensure_foreground_server_service(&self, summary: &str) {
        let _ = self.with_env(|env, cls, ctx| {
            let jsum = env.new_string(summary).map_err(|e| e.to_string())?;
            let s_obj = JObject::from(jsum);
            env.call_static_method(
                cls,
                "ensureForegroundServerService",
                "(Landroid/content/Context;Ljava/lang/String;)V",
                &[JValue::Object(ctx), JValue::Object(&s_obj)],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        });
    }

    fn stop_foreground_server_service(&self) {
        let _ = self.with_env(|env, cls, ctx| {
            env.call_static_method(
                cls,
                "stopForegroundServerService",
                "(Landroid/content/Context;)V",
                &[JValue::Object(ctx)],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        });
    }

    fn clear_active_notifications(&self) {
        let _ = self.with_env(|env, cls, ctx| {
            env.call_static_method(
                cls,
                "clearActiveNotifications",
                "(Landroid/content/Context;)V",
                &[JValue::Object(ctx)],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        });
    }

    fn has_active_notifications(&self) -> bool {
        self.with_env(|env, cls, ctx| {
            env.call_static_method(
                cls,
                "hasActiveNotifications",
                "(Landroid/content/Context;)Z",
                &[JValue::Object(ctx)],
            )
            .map_err(|e| e.to_string())?
            .z()
            .map_err(|e| e.to_string())
        })
        .unwrap_or(false)
    }

    fn post_notifications(&self, items: &[NotificationPlanItem]) {
        let Ok(json) = serde_json::to_string(items) else {
            return;
        };
        let _ = self.with_env(|env, cls, ctx| {
            let jjson = env.new_string(&json).map_err(|e| e.to_string())?;
            let j_obj = JObject::from(jjson);
            env.call_static_method(
                cls,
                "postNotificationsJson",
                "(Landroid/content/Context;Ljava/lang/String;)V",
                &[JValue::Object(ctx), JValue::Object(&j_obj)],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        });
    }
}

fn init_logger_once() {
    static LOGGER: OnceLock<()> = OnceLock::new();
    LOGGER.get_or_init(|| {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("IpsRust"),
        );
    });
}

fn ensure_engine_from_jni(
    env: &mut JNIEnv<'_>,
    context: &JObject<'_>,
) -> Result<Arc<AppEngine>, String> {
    init_logger_once();
    if let Some(existing) = GLOBAL_ENGINE.get() {
        return Ok(existing.clone());
    }

    let vm = env.get_java_vm().map_err(|e| e.to_string())?;
    let app_ctx_local = env
        .call_method(
            context,
            "getApplicationContext",
            "()Landroid/content/Context;",
            &[],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    let effective_ctx = if app_ctx_local.is_null() {
        context
    } else {
        &app_ctx_local
    };
    let app_context = env
        .new_global_ref(effective_ctx)
        .map_err(|e| e.to_string())?;

    // Resolve PlatformBridge via the application Context's ClassLoader so it succeeds from any thread.
    let class_loader = env
        .call_method(
            effective_ctx,
            "getClassLoader",
            "()Ljava/lang/ClassLoader;",
            &[],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    let bridge_name = env
        .new_string("digital.ventral.ips.rust.PlatformBridge")
        .map_err(|e| e.to_string())?;
    let bridge_name_obj = JObject::from(bridge_name);
    let loaded_cls = env
        .call_method(
            &class_loader,
            "loadClass",
            "(Ljava/lang/String;)Ljava/lang/Class;",
            &[JValue::Object(&bridge_name_obj)],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    let bridge_class = env.new_global_ref(loaded_cls).map_err(|e| e.to_string())?;

    // Query noBackupFilesDir path for storing non-secret app config JSON.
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
    let path_jstr = JString::from(path_obj);
    let storage_path: String = env
        .get_string(&path_jstr)
        .map_err(|e| e.to_string())?
        .into();

    let callbacks: Arc<dyn PlatformCallbacks> = Arc::new(AndroidPlatformCallbacks {
        vm,
        app_context,
        bridge_class,
    });

    let created = AppEngine::new(PathBuf::from(storage_path), callbacks, KdfParams::default())?;
    let _ = GLOBAL_ENGINE.set(created);
    Ok(GLOBAL_ENGINE.get().expect("engine initialized").clone())
}

fn jstring_to_rust(env: &mut JNIEnv<'_>, s: &JString<'_>) -> Option<String> {
    if s.is_null() {
        return None;
    }
    env.get_string(s).ok().map(Into::into)
}

fn rust_to_jstring<'a>(env: &mut JNIEnv<'a>, s: &str) -> JString<'a> {
    env.new_string(s)
        .unwrap_or_else(|_| JString::from(JObject::null()))
}

#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    init_logger_once();
    let engine_res: Result<Arc<AppEngine>, String> = unsafe {
        let vm = JavaVM::from_raw(app.vm_as_ptr() as *mut _).map_err(|e| e.to_string());
        match vm {
            Ok(vm) => match vm.attach_current_thread() {
                Ok(mut env) => {
                    let act = JObject::from_raw(app.activity_as_ptr() as jni::sys::jobject);
                    let res = ensure_engine_from_jni(&mut env, &act);
                    // Prevent dropping borrowed raw jobject reference!
                    std::mem::forget(act);
                    res
                }
                Err(e) => Err(e.to_string()),
            },
            Err(e) => Err(e),
        }
    };

    if let Err(e) = slint::android::init(app) {
        log::error!("Failed to initialize Slint Android backend: {e}");
        return;
    }

    let window = match MainWindow::new() {
        Ok(w) => w,
        Err(e) => {
            log::error!("Failed to construct Slint MainWindow: {e}");
            return;
        }
    };

    match engine_res {
        Ok(engine) => {
            bind_window(&window, engine.clone());
            // Trigger a background poll whenever the UI opens (upstream MainActivity.onResume parity).
            std::thread::spawn(move || {
                let _ = engine.poll_remote_shares(false);
            });
        }
        Err(err) => {
            log::error!("Engine init failed: {err}");
            window.set_readiness_level("blocked".into());
            window.set_readiness_title("Initialization Error".into());
            window.set_readiness_detail(err.into());
            window.set_transport_enabled(false);
        }
    }

    if let Err(e) = window.run() {
        log::error!("Slint event loop exited with error: {e}");
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_digital_ventral_ips_rust_RustBridge_nativeOnAppResumed<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
) {
    if let Ok(engine) = ensure_engine_from_jni(&mut env, &context) {
        engine.notify_ui_refresh();
        std::thread::spawn(move || {
            let _ = engine.poll_remote_shares(false);
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_digital_ventral_ips_rust_RustBridge_nativeShareText<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
    text: JString<'local>,
) -> JString<'local> {
    let Some(rust_text) = jstring_to_rust(&mut env, &text) else {
        return rust_to_jstring(&mut env, "ERR:empty text");
    };
    match ensure_engine_from_jni(&mut env, &context).and_then(|eng| eng.share_text(rust_text)) {
        Ok(summary) => rust_to_jstring(&mut env, &format!("OK:{summary}")),
        Err(err) => rust_to_jstring(&mut env, &format!("ERR:{err}")),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_digital_ventral_ips_rust_RustBridge_nativeShareUri<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
    uri: JString<'local>,
    display_name: JString<'local>,
    mime_type: JString<'local>,
    size_bytes: jlong,
) -> JString<'local> {
    let Some(u) = jstring_to_rust(&mut env, &uri) else {
        return rust_to_jstring(&mut env, "ERR:missing URI");
    };
    let name = jstring_to_rust(&mut env, &display_name).unwrap_or_else(|| "shared_file".into());
    let mime = jstring_to_rust(&mut env, &mime_type).filter(|m| !m.is_empty());
    let opt_size = if size_bytes >= 0 {
        Some(size_bytes as u64)
    } else {
        None
    };

    match ensure_engine_from_jni(&mut env, &context)
        .and_then(|eng| eng.share_platform_uri(u, name, mime, opt_size))
    {
        Ok(summary) => rust_to_jstring(&mut env, &format!("OK:{summary}")),
        Err(err) => rust_to_jstring(&mut env, &format!("ERR:{err}")),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_digital_ventral_ips_rust_RustBridge_nativeStopLocalServer<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
) {
    if let Ok(engine) = ensure_engine_from_jni(&mut env, &context) {
        engine.stop_local_server();
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_digital_ventral_ips_rust_RustBridge_nativeIsServerRunning<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
) -> jboolean {
    let running = ensure_engine_from_jni(&mut env, &context)
        .map(|eng| eng.is_server_running())
        .unwrap_or(false);
    if running {
        JNI_TRUE
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_digital_ventral_ips_rust_RustBridge_nativePollRemoteShares<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
    force: jboolean,
) -> JString<'local> {
    let is_force = force == JNI_TRUE;
    match ensure_engine_from_jni(&mut env, &context)
        .and_then(|eng| eng.poll_remote_shares(is_force))
    {
        Ok(msg) => rust_to_jstring(&mut env, &format!("OK:{msg}")),
        Err(err) => rust_to_jstring(&mut env, &format!("ERR:{err}")),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_digital_ventral_ips_rust_RustBridge_nativeDownloadShareToFd<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
    share_id: JString<'local>,
    detached_write_fd: jint,
) -> JString<'local> {
    let Some(sid) = jstring_to_rust(&mut env, &share_id) else {
        return rust_to_jstring(&mut env, "ERR:missing share_id");
    };
    match ensure_engine_from_jni(&mut env, &context)
        .and_then(|eng| eng.download_share_to_detached_fd(&sid, detached_write_fd))
    {
        Ok(summary) => rust_to_jstring(
            &mut env,
            &format!("OK:{}:{}", summary.bytes_transferred, summary.sha256_hex),
        ),
        Err(err) => rust_to_jstring(&mut env, &format!("ERR:{err}")),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_digital_ventral_ips_rust_RustBridge_nativeStopRemoteServer<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
) -> JString<'local> {
    match ensure_engine_from_jni(&mut env, &context).and_then(|eng| eng.stop_remote_server()) {
        Ok(()) => rust_to_jstring(&mut env, "OK"),
        Err(err) => rust_to_jstring(&mut env, &format!("ERR:{err}")),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_digital_ventral_ips_rust_RustBridge_nativeOnNotificationDismissed<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
) {
    if let Ok(engine) = ensure_engine_from_jni(&mut env, &context) {
        engine.on_notification_dismissed();
    }
}
