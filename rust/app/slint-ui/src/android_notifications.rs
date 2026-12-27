use crate::engine::{GroupFileSpec, NotificationPlanItem};
use ips_core::format_human_bytes;
use jni::objects::{JObject, JObjectArray, JString, JValue};
use jni::JNIEnv;

pub const CHANNEL_ID: &str = "ips_rust_sharing_channel";
pub const LOCAL_SERVER_NOTIFICATION_ID: i32 = 1;
pub const REMOTE_SHUTDOWN_NOTIFICATION_ID: i32 = 1001;
pub const INTERRUPTED_NOTIFICATION_ID: i32 = 1002;

pub const ACTION_STOP_LOCAL: &str = "digital.ventral.ips.rust.STOP_LOCAL";
pub const ACTION_COPY_TEXT: &str = "digital.ventral.ips.rust.COPY_TEXT";
pub const ACTION_DOWNLOAD_SINGLE: &str = "digital.ventral.ips.rust.DOWNLOAD_SINGLE";
pub const ACTION_SHARE_SINGLE: &str = "digital.ventral.ips.rust.SHARE_SINGLE";
pub const ACTION_DOWNLOAD_GROUP: &str = "digital.ventral.ips.rust.DOWNLOAD_GROUP";
pub const ACTION_SHARE_GROUP: &str = "digital.ventral.ips.rust.SHARE_GROUP";
pub const ACTION_REMOTE_SHUTDOWN: &str = "digital.ventral.ips.rust.REMOTE_SHUTDOWN";
pub const ACTION_NOTIFICATION_DISMISSED: &str = "digital.ventral.ips.rust.NOTIFICATION_DISMISSED";

pub const EXTRA_TEXT: &str = "text";
pub const EXTRA_SHARE_ID: &str = "share_id";
pub const EXTRA_FILE_NAME: &str = "file_name";
pub const EXTRA_FILE_MIME: &str = "file_mime";
pub const EXTRA_GROUP_JSON: &str = "group_files_json";
pub const EXTRA_NOTIFICATION_ID: &str = "notification_id";

// android.R.drawable constants
pub const ICON_SHARE: i32 = 17301586; // ic_menu_share
pub const ICON_ERROR: i32 = 17301624; // stat_notify_error
pub const ICON_DOWNLOAD: i32 = 17301633; // stat_sys_download
pub const ICON_DOWNLOAD_DONE: i32 = 17301634; // stat_sys_download_done

// PendingIntent & Intent bitflags
pub const PI_FLAG_IMMUTABLE: i32 = 67_108_864;
pub const PI_FLAG_UPDATE_CURRENT: i32 = 134_217_728;
pub const PI_FLAG_ONE_SHOT: i32 = 1_073_741_824;

pub const INTENT_FLAG_GRANT_READ_URI: i32 = 1;
pub const INTENT_FLAG_ACTIVITY_CLEAR_TOP: i32 = 67_108_864;
pub const INTENT_FLAG_ACTIVITY_MULTIPLE_TASK: i32 = 134_217_728;
pub const INTENT_FLAG_ACTIVITY_NEW_TASK: i32 = 268_435_456;

const IMPORTANCE_LOW: i32 = 2;
const NATIVE_ACTIVITY_CLASS: &str = "android.app.NativeActivity";

fn stable_notif_id(tag: &str) -> i32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in tag.as_bytes() {
        h ^= u32::from(*b);
        h = h.wrapping_mul(0x0100_0193);
    }
    10_000 + ((h & 0x1fff_ffff) as i32) * 4
}

pub fn get_notification_manager<'local>(
    env: &mut JNIEnv<'local>,
    ctx: &JObject<'_>,
) -> Result<JObject<'local>, String> {
    let svc_j = env.new_string("notification").map_err(|e| e.to_string())?;
    let svc_obj = JObject::from(svc_j);
    let nm = env
        .call_method(
            ctx,
            "getSystemService",
            "(Ljava/lang/String;)Ljava/lang/Object;",
            &[JValue::Object(&svc_obj)],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    if nm.is_null() {
        Err("null NotificationManager".into())
    } else {
        Ok(nm)
    }
}

pub fn has_post_notifications_permission(env: &mut JNIEnv<'_>, ctx: &JObject<'_>) -> bool {
    let Ok(perm_j) = env.new_string("android.permission.POST_NOTIFICATIONS") else {
        return false;
    };
    let perm_obj = JObject::from(perm_j);
    let granted = env
        .call_method(
            ctx,
            "checkSelfPermission",
            "(Ljava/lang/String;)I",
            &[JValue::Object(&perm_obj)],
        )
        .and_then(|v| v.i())
        .map(|code| code == 0)
        .unwrap_or(false);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    granted
}

pub fn ensure_channel(env: &mut JNIEnv<'_>, ctx: &JObject<'_>) -> Result<(), String> {
    let nm = get_notification_manager(env, ctx)?;
    let id_j = env.new_string(CHANNEL_ID).map_err(|e| e.to_string())?;
    let name_j = env
        .new_string("Inter Profile Sharing")
        .map_err(|e| e.to_string())?;
    let desc_j = env
        .new_string("Cross-profile sharing status and incoming items")
        .map_err(|e| e.to_string())?;

    let ch = env
        .new_object(
            "android/app/NotificationChannel",
            "(Ljava/lang/String;Ljava/lang/CharSequence;I)V",
            &[
                JValue::Object(&JObject::from(id_j)),
                JValue::Object(&JObject::from(name_j)),
                JValue::Int(IMPORTANCE_LOW),
            ],
        )
        .map_err(|e| e.to_string())?;

    let desc_obj = JObject::from(desc_j);
    let _ = env.call_method(
        &ch,
        "setDescription",
        "(Ljava/lang/String;)V",
        &[JValue::Object(&desc_obj)],
    );
    let _ = env.call_method(&ch, "setShowBadge", "(Z)V", &[JValue::Bool(1)]);
    env.call_method(
        &nm,
        "createNotificationChannel",
        "(Landroid/app/NotificationChannel;)V",
        &[JValue::Object(&ch)],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn package_name(env: &mut JNIEnv<'_>, ctx: &JObject<'_>) -> Result<String, String> {
    let pkg_obj = env
        .call_method(ctx, "getPackageName", "()Ljava/lang/String;", &[])
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    env.get_string(&JString::from(pkg_obj))
        .map(Into::into)
        .map_err(|e| e.to_string())
}

pub fn build_self_activity_intent<'local>(
    env: &mut JNIEnv<'local>,
    ctx: &JObject<'_>,
    action: &str,
) -> Result<JObject<'local>, String> {
    let pkg = package_name(env, ctx)?;
    let act_j = env.new_string(action).map_err(|e| e.to_string())?;
    let intent = env
        .new_object(
            "android/content/Intent",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&JObject::from(act_j))],
        )
        .map_err(|e| e.to_string())?;
    let pkg_j = env.new_string(&pkg).map_err(|e| e.to_string())?;
    let cls_j = env
        .new_string(NATIVE_ACTIVITY_CLASS)
        .map_err(|e| e.to_string())?;
    let _ = env
        .call_method(
            &intent,
            "setClassName",
            "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;",
            &[
                JValue::Object(&JObject::from(pkg_j)),
                JValue::Object(&JObject::from(cls_j)),
            ],
        )
        .map_err(|e| e.to_string())?;
    let flags = if action == "android.intent.action.MAIN" {
        INTENT_FLAG_ACTIVITY_NEW_TASK
    } else {
        INTENT_FLAG_ACTIVITY_NEW_TASK | INTENT_FLAG_ACTIVITY_MULTIPLE_TASK
    };
    let _ = env
        .call_method(
            &intent,
            "addFlags",
            "(I)Landroid/content/Intent;",
            &[JValue::Int(flags)],
        )
        .map_err(|e| e.to_string())?;
    Ok(intent)
}

fn put_intent_str(
    env: &mut JNIEnv<'_>,
    intent: &JObject<'_>,
    key: &str,
    val: &str,
) -> Result<(), String> {
    let k = env.new_string(key).map_err(|e| e.to_string())?;
    let v = env.new_string(val).map_err(|e| e.to_string())?;
    let _ = env
        .call_method(
            intent,
            "putExtra",
            "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;",
            &[
                JValue::Object(&JObject::from(k)),
                JValue::Object(&JObject::from(v)),
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn put_intent_int(
    env: &mut JNIEnv<'_>,
    intent: &JObject<'_>,
    key: &str,
    val: i32,
) -> Result<(), String> {
    let k = env.new_string(key).map_err(|e| e.to_string())?;
    let _ = env
        .call_method(
            intent,
            "putExtra",
            "(Ljava/lang/String;I)Landroid/content/Intent;",
            &[JValue::Object(&JObject::from(k)), JValue::Int(val)],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn pending_activity<'local>(
    env: &mut JNIEnv<'local>,
    ctx: &JObject<'_>,
    req_code: i32,
    intent: &JObject<'_>,
    flags: i32,
) -> Result<JObject<'local>, String> {
    let pi = env
        .call_static_method(
            "android/app/PendingIntent",
            "getActivity",
            "(Landroid/content/Context;ILandroid/content/Intent;I)Landroid/app/PendingIntent;",
            &[
                JValue::Object(ctx),
                JValue::Int(req_code),
                JValue::Object(intent),
                JValue::Int(flags),
            ],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    if pi.is_null() {
        Err("PendingIntent.getActivity returned null".into())
    } else {
        Ok(pi)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn new_notification_builder<'local>(
    env: &mut JNIEnv<'local>,
    ctx: &JObject<'_>,
    icon: i32,
    title: &str,
    body: &str,
    big_text: bool,
    ongoing: bool,
    auto_cancel: bool,
) -> Result<JObject<'local>, String> {
    let ch_j = env.new_string(CHANNEL_ID).map_err(|e| e.to_string())?;
    let builder = env
        .new_object(
            "android/app/Notification$Builder",
            "(Landroid/content/Context;Ljava/lang/String;)V",
            &[JValue::Object(ctx), JValue::Object(&JObject::from(ch_j))],
        )
        .map_err(|e| e.to_string())?;

    let title_j = env.new_string(title).map_err(|e| e.to_string())?;
    let body_j = env.new_string(body).map_err(|e| e.to_string())?;
    let title_obj = JObject::from(title_j);
    let body_obj = JObject::from(body_j);

    let _ = env
        .call_method(
            &builder,
            "setSmallIcon",
            "(I)Landroid/app/Notification$Builder;",
            &[JValue::Int(icon)],
        )
        .map_err(|e| e.to_string())?;
    let _ = env
        .call_method(
            &builder,
            "setContentTitle",
            "(Ljava/lang/CharSequence;)Landroid/app/Notification$Builder;",
            &[JValue::Object(&title_obj)],
        )
        .map_err(|e| e.to_string())?;
    let _ = env
        .call_method(
            &builder,
            "setContentText",
            "(Ljava/lang/CharSequence;)Landroid/app/Notification$Builder;",
            &[JValue::Object(&body_obj)],
        )
        .map_err(|e| e.to_string())?;

    if big_text {
        let style = env
            .new_object("android/app/Notification$BigTextStyle", "()V", &[])
            .map_err(|e| e.to_string())?;
        let _ = env
            .call_method(
                &style,
                "bigText",
                "(Ljava/lang/CharSequence;)Landroid/app/Notification$BigTextStyle;",
                &[JValue::Object(&body_obj)],
            )
            .map_err(|e| e.to_string())?;
        let _ = env
            .call_method(
                &builder,
                "setStyle",
                "(Landroid/app/Notification$Style;)Landroid/app/Notification$Builder;",
                &[JValue::Object(&style)],
            )
            .map_err(|e| e.to_string())?;
    }

    let _ = env
        .call_method(
            &builder,
            "setOngoing",
            "(Z)Landroid/app/Notification$Builder;",
            &[JValue::Bool(u8::from(ongoing))],
        )
        .map_err(|e| e.to_string())?;
    let _ = env
        .call_method(
            &builder,
            "setAutoCancel",
            "(Z)Landroid/app/Notification$Builder;",
            &[JValue::Bool(u8::from(auto_cancel))],
        )
        .map_err(|e| e.to_string())?;

    Ok(builder)
}

pub fn add_notification_action(
    env: &mut JNIEnv<'_>,
    builder: &JObject<'_>,
    label: &str,
    pending_intent: &JObject<'_>,
) -> Result<(), String> {
    let lbl_j = env.new_string(label).map_err(|e| e.to_string())?;
    let act_builder = env
        .new_object(
            "android/app/Notification$Action$Builder",
            "(Landroid/graphics/drawable/Icon;Ljava/lang/CharSequence;Landroid/app/PendingIntent;)V",
            &[
                JValue::Object(&JObject::null()),
                JValue::Object(&JObject::from(lbl_j)),
                JValue::Object(pending_intent),
            ],
        )
        .map_err(|e| e.to_string())?;
    let act = env
        .call_method(
            &act_builder,
            "build",
            "()Landroid/app/Notification$Action;",
            &[],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    let _ = env
        .call_method(
            builder,
            "addAction",
            "(Landroid/app/Notification$Action;)Landroid/app/Notification$Builder;",
            &[JValue::Object(&act)],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn notify_builder(
    env: &mut JNIEnv<'_>,
    nm: &JObject<'_>,
    notif_id: i32,
    builder: &JObject<'_>,
) -> Result<(), String> {
    let notif = env
        .call_method(builder, "build", "()Landroid/app/Notification;", &[])
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    env.call_method(
        nm,
        "notify",
        "(ILandroid/app/Notification;)V",
        &[JValue::Int(notif_id), JValue::Object(&notif)],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn cancel_notification(
    env: &mut JNIEnv<'_>,
    ctx: &JObject<'_>,
    notif_id: i32,
) -> Result<(), String> {
    let nm = get_notification_manager(env, ctx)?;
    env.call_method(&nm, "cancel", "(I)V", &[JValue::Int(notif_id)])
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn cancel_all_notifications(env: &mut JNIEnv<'_>, ctx: &JObject<'_>) -> Result<(), String> {
    let nm = get_notification_manager(env, ctx)?;
    env.call_method(&nm, "cancelAll", "()V", &[])
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn has_active_share_notifications(
    env: &mut JNIEnv<'_>,
    ctx: &JObject<'_>,
) -> Result<bool, String> {
    let nm = get_notification_manager(env, ctx)?;
    let arr_obj = env
        .call_method(
            &nm,
            "getActiveNotifications",
            "()[Landroid/service/notification/StatusBarNotification;",
            &[],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    if arr_obj.is_null() {
        return Ok(false);
    }
    let arr = JObjectArray::from(arr_obj);
    let len = env.get_array_length(&arr).map_err(|e| e.to_string())?;
    for i in 0..len {
        let sbn = env
            .get_object_array_element(&arr, i)
            .map_err(|e| e.to_string())?;
        if !sbn.is_null() {
            let id = env
                .call_method(&sbn, "getId", "()I", &[])
                .map_err(|e| e.to_string())?
                .i()
                .map_err(|e| e.to_string())?;
            if id != INTERRUPTED_NOTIFICATION_ID && id != LOCAL_SERVER_NOTIFICATION_ID {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Posts or updates the ongoing status notification for the active local sharing server.
pub fn post_local_server_notification(
    env: &mut JNIEnv<'_>,
    ctx: &JObject<'_>,
    summary: &str,
) -> Result<(), String> {
    if !has_post_notifications_permission(env, ctx) {
        return Ok(());
    }
    ensure_channel(env, ctx)?;
    let nm = get_notification_manager(env, ctx)?;

    let builder = new_notification_builder(
        env,
        ctx,
        ICON_SHARE,
        "Inter Profile Sharing",
        summary,
        true,
        true,
        false,
    )?;

    let open_intent = build_self_activity_intent(env, ctx, "android.intent.action.MAIN")?;
    let open_pi = pending_activity(
        env,
        ctx,
        LOCAL_SERVER_NOTIFICATION_ID,
        &open_intent,
        PI_FLAG_IMMUTABLE | PI_FLAG_UPDATE_CURRENT,
    )?;
    let _ = env.call_method(
        &builder,
        "setContentIntent",
        "(Landroid/app/PendingIntent;)Landroid/app/Notification$Builder;",
        &[JValue::Object(&open_pi)],
    );

    let stop_intent = build_self_activity_intent(env, ctx, ACTION_STOP_LOCAL)?;
    let stop_pi = pending_activity(
        env,
        ctx,
        LOCAL_SERVER_NOTIFICATION_ID + 1,
        &stop_intent,
        PI_FLAG_IMMUTABLE | PI_FLAG_UPDATE_CURRENT,
    )?;
    add_notification_action(env, &builder, "Stop Sharing", &stop_pi)?;

    notify_builder(env, &nm, LOCAL_SERVER_NOTIFICATION_ID, &builder)
}

pub fn post_notification_plan(
    env: &mut JNIEnv<'_>,
    ctx: &JObject<'_>,
    items: &[NotificationPlanItem],
) -> Result<(), String> {
    if !has_post_notifications_permission(env, ctx) {
        return Ok(());
    }
    ensure_channel(env, ctx)?;
    let nm = get_notification_manager(env, ctx)?;

    for item in items {
        env.with_local_frame(64, |env| -> jni::errors::Result<Result<(), String>> {
            let res = match item {
                NotificationPlanItem::InterruptionWarning => {
                    post_interruption_warning(env, ctx, &nm)
                }
                NotificationPlanItem::RemoteShutdownPrompt => {
                    post_remote_shutdown_prompt(env, ctx, &nm)
                }
                NotificationPlanItem::SharedText {
                    share_id,
                    text,
                    hide_in_notification,
                } => post_shared_text(env, ctx, &nm, share_id, text, *hide_in_notification),
                NotificationPlanItem::SharedFile {
                    share_id,
                    display_name,
                    mime_type,
                    size_bytes,
                } => post_shared_file(
                    env,
                    ctx,
                    &nm,
                    share_id,
                    display_name,
                    mime_type,
                    *size_bytes,
                ),
                NotificationPlanItem::SharedFileGroup {
                    mime_type,
                    files,
                    total_size_bytes,
                } => post_shared_group(env, ctx, &nm, mime_type, files, *total_size_bytes),
            };
            Ok(res)
        })
        .map_err(|e| e.to_string())??;
    }
    Ok(())
}

fn attach_delete_intent(
    env: &mut JNIEnv<'_>,
    ctx: &JObject<'_>,
    builder: &JObject<'_>,
    req_code: i32,
) -> Result<(), String> {
    let del_intent = build_self_activity_intent(env, ctx, ACTION_NOTIFICATION_DISMISSED)?;
    let del_pi = pending_activity(env, ctx, req_code, &del_intent, PI_FLAG_IMMUTABLE)?;
    let _ = env
        .call_method(
            builder,
            "setDeleteIntent",
            "(Landroid/app/PendingIntent;)Landroid/app/Notification$Builder;",
            &[JValue::Object(&del_pi)],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn post_interruption_warning(
    env: &mut JNIEnv<'_>,
    ctx: &JObject<'_>,
    nm: &JObject<'_>,
) -> Result<(), String> {
    let msg = "Sharing was interrupted. Keep IPS open or allow background usage for the sending GrapheneOS profile.";
    let builder = new_notification_builder(
        env,
        ctx,
        ICON_ERROR,
        "Inter Profile Sharing",
        msg,
        true,
        false,
        true,
    )?;
    notify_builder(env, nm, INTERRUPTED_NOTIFICATION_ID, &builder)
}

fn post_remote_shutdown_prompt(
    env: &mut JNIEnv<'_>,
    ctx: &JObject<'_>,
    nm: &JObject<'_>,
) -> Result<(), String> {
    let builder = new_notification_builder(
        env,
        ctx,
        ICON_SHARE,
        "Inter Profile Sharing",
        "Sharing is still active in another profile",
        false,
        false,
        false,
    )?;
    let stop_intent = build_self_activity_intent(env, ctx, ACTION_REMOTE_SHUTDOWN)?;
    let stop_pi = pending_activity(
        env,
        ctx,
        REMOTE_SHUTDOWN_NOTIFICATION_ID,
        &stop_intent,
        PI_FLAG_IMMUTABLE | PI_FLAG_UPDATE_CURRENT,
    )?;
    add_notification_action(env, &builder, "Stop Sharing", &stop_pi)?;
    notify_builder(env, nm, REMOTE_SHUTDOWN_NOTIFICATION_ID, &builder)
}

fn post_shared_text(
    env: &mut JNIEnv<'_>,
    ctx: &JObject<'_>,
    nm: &JObject<'_>,
    share_id: &str,
    text: &str,
    hide: bool,
) -> Result<(), String> {
    let display = if hide { "(hidden for privacy)" } else { text };
    let notif_id = stable_notif_id(&format!("text:{share_id}"));
    let builder = new_notification_builder(
        env,
        ctx,
        ICON_SHARE,
        "New shared text",
        display,
        true,
        false,
        false,
    )?;
    attach_delete_intent(env, ctx, &builder, notif_id + 2)?;

    let copy_intent = build_self_activity_intent(env, ctx, ACTION_COPY_TEXT)?;
    put_intent_str(env, &copy_intent, EXTRA_TEXT, text)?;
    let copy_pi = pending_activity(
        env,
        ctx,
        notif_id,
        &copy_intent,
        PI_FLAG_IMMUTABLE | PI_FLAG_UPDATE_CURRENT,
    )?;
    add_notification_action(env, &builder, "Copy to Clipboard", &copy_pi)?;

    let send_j = env
        .new_string("android.intent.action.SEND")
        .map_err(|e| e.to_string())?;
    let share_intent = env
        .new_object(
            "android/content/Intent",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&JObject::from(send_j))],
        )
        .map_err(|e| e.to_string())?;
    let mime_j = env.new_string("text/plain").map_err(|e| e.to_string())?;
    let _ = env.call_method(
        &share_intent,
        "setType",
        "(Ljava/lang/String;)Landroid/content/Intent;",
        &[JValue::Object(&JObject::from(mime_j))],
    );
    put_intent_str(env, &share_intent, "android.intent.extra.TEXT", text)?;

    let title_j = env
        .new_string("Share text via")
        .map_err(|e| e.to_string())?;
    let chooser = env
        .call_static_method(
            "android/content/Intent",
            "createChooser",
            "(Landroid/content/Intent;Ljava/lang/CharSequence;)Landroid/content/Intent;",
            &[
                JValue::Object(&share_intent),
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
    let share_pi = pending_activity(
        env,
        ctx,
        notif_id + 1,
        &chooser,
        PI_FLAG_IMMUTABLE | PI_FLAG_UPDATE_CURRENT,
    )?;
    add_notification_action(env, &builder, "Share via…", &share_pi)?;

    notify_builder(env, nm, notif_id, &builder)
}

fn post_shared_file(
    env: &mut JNIEnv<'_>,
    ctx: &JObject<'_>,
    nm: &JObject<'_>,
    share_id: &str,
    display_name: &str,
    mime_type: &str,
    size_bytes: Option<u64>,
) -> Result<(), String> {
    let size_str = size_bytes
        .map(format_human_bytes)
        .unwrap_or_else(|| "unknown size".into());
    let body = format!("{display_name} ({size_str})");
    let notif_id = stable_notif_id(&format!("file:{share_id}"));

    let builder = new_notification_builder(
        env,
        ctx,
        ICON_SHARE,
        "New shared file",
        &body,
        false,
        false,
        false,
    )?;
    attach_delete_intent(env, ctx, &builder, notif_id + 2)?;

    let dl_intent = build_self_activity_intent(env, ctx, ACTION_DOWNLOAD_SINGLE)?;
    put_intent_str(env, &dl_intent, EXTRA_SHARE_ID, share_id)?;
    put_intent_str(env, &dl_intent, EXTRA_FILE_NAME, display_name)?;
    put_intent_str(env, &dl_intent, EXTRA_FILE_MIME, mime_type)?;
    put_intent_int(env, &dl_intent, EXTRA_NOTIFICATION_ID, notif_id)?;
    let dl_pi = pending_activity(
        env,
        ctx,
        notif_id,
        &dl_intent,
        PI_FLAG_ONE_SHOT | PI_FLAG_IMMUTABLE,
    )?;
    add_notification_action(env, &builder, "Add to Downloads", &dl_pi)?;

    let sh_intent = build_self_activity_intent(env, ctx, ACTION_SHARE_SINGLE)?;
    put_intent_str(env, &sh_intent, EXTRA_SHARE_ID, share_id)?;
    put_intent_str(env, &sh_intent, EXTRA_FILE_NAME, display_name)?;
    put_intent_str(env, &sh_intent, EXTRA_FILE_MIME, mime_type)?;
    put_intent_int(env, &sh_intent, EXTRA_NOTIFICATION_ID, notif_id)?;
    let sh_pi = pending_activity(
        env,
        ctx,
        notif_id + 1,
        &sh_intent,
        PI_FLAG_ONE_SHOT | PI_FLAG_IMMUTABLE,
    )?;
    add_notification_action(env, &builder, "Download & Share…", &sh_pi)?;

    notify_builder(env, nm, notif_id, &builder)
}

fn post_shared_group(
    env: &mut JNIEnv<'_>,
    ctx: &JObject<'_>,
    nm: &JObject<'_>,
    mime_type: &str,
    files: &[GroupFileSpec],
    total_size_bytes: u64,
) -> Result<(), String> {
    let joined_ids: String = files
        .iter()
        .map(|f| f.share_id.as_str())
        .collect::<Vec<_>>()
        .join(",");
    let notif_id = stable_notif_id(&format!("group:{joined_ids}"));
    let title = format!("New shared {mime_type} files");
    let body = format!(
        "{} files ({})",
        files.len(),
        format_human_bytes(total_size_bytes)
    );
    let group_json = serde_json::to_string(files).map_err(|e| e.to_string())?;

    let builder =
        new_notification_builder(env, ctx, ICON_SHARE, &title, &body, false, false, false)?;
    attach_delete_intent(env, ctx, &builder, notif_id + 2)?;

    let dl_intent = build_self_activity_intent(env, ctx, ACTION_DOWNLOAD_GROUP)?;
    put_intent_str(env, &dl_intent, EXTRA_GROUP_JSON, &group_json)?;
    put_intent_int(env, &dl_intent, EXTRA_NOTIFICATION_ID, notif_id)?;
    let dl_pi = pending_activity(
        env,
        ctx,
        notif_id,
        &dl_intent,
        PI_FLAG_ONE_SHOT | PI_FLAG_IMMUTABLE,
    )?;
    add_notification_action(env, &builder, "Add all to Downloads", &dl_pi)?;

    let sh_intent = build_self_activity_intent(env, ctx, ACTION_SHARE_GROUP)?;
    put_intent_str(env, &sh_intent, EXTRA_GROUP_JSON, &group_json)?;
    put_intent_int(env, &sh_intent, EXTRA_NOTIFICATION_ID, notif_id)?;
    let sh_pi = pending_activity(
        env,
        ctx,
        notif_id + 1,
        &sh_intent,
        PI_FLAG_ONE_SHOT | PI_FLAG_IMMUTABLE,
    )?;
    add_notification_action(env, &builder, "Download & Share all…", &sh_pi)?;

    notify_builder(env, nm, notif_id, &builder)
}
