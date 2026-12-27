use crate::engine::AppEngine;
use ips_core::sanitize_filename;
use jni::objects::{GlobalRef, JObject, JString, JValue};
use jni::JNIEnv;
use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};
use std::path::{Path, PathBuf};

const STAGING_DIR_NAME: &str = "share_staging";

#[derive(Debug, Clone)]
pub struct ResolvedShareUri {
    pub staged_uri: String,
    pub display_name: String,
    pub mime_type: String,
    pub size_bytes: u64,
}

fn random_hex_prefix() -> String {
    let mut buf = [0u8; 6];
    let _ = getrandom::getrandom(&mut buf);
    hex::encode(buf)
}

fn get_content_resolver<'local>(
    env: &mut JNIEnv<'local>,
    ctx: &JObject<'_>,
) -> Result<JObject<'local>, String> {
    let cr = env
        .call_method(
            ctx,
            "getContentResolver",
            "()Landroid/content/ContentResolver;",
            &[],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    if cr.is_null() {
        Err("null ContentResolver".into())
    } else {
        Ok(cr)
    }
}

pub fn parse_android_uri<'local>(
    env: &mut JNIEnv<'local>,
    uri_str: &str,
) -> Result<JObject<'local>, String> {
    let j_str = env.new_string(uri_str).map_err(|e| e.to_string())?;
    let j_obj = JObject::from(j_str);
    let uri = env
        .call_static_method(
            "android/net/Uri",
            "parse",
            "(Ljava/lang/String;)Landroid/net/Uri;",
            &[JValue::Object(&j_obj)],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    if uri.is_null() {
        Err("Uri.parse returned null".into())
    } else {
        Ok(uri)
    }
}

pub fn clear_staging(no_backup_dir: &Path) {
    let dir = no_backup_dir.join(STAGING_DIR_NAME);
    if dir.exists() {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Opens a detached read-only file descriptor (`OwnedFd` transferred to caller) for either
/// a staged `file://` path (strictly confined inside `no_backup_dir/share_staging/`) or an
/// Android `content://` URI via `ContentResolver.openFileDescriptor`.
pub fn open_detached_read_fd(
    env: &mut JNIEnv<'_>,
    ctx: &JObject<'_>,
    no_backup_dir: &Path,
    uri_str: &str,
) -> Result<i32, String> {
    if let Some(raw_path) = uri_str.strip_prefix("file://") {
        let staging_root = std::fs::canonicalize(no_backup_dir.join(STAGING_DIR_NAME))
            .map_err(|_| "staging root unavailable".to_string())?;
        let candidate =
            std::fs::canonicalize(PathBuf::from(raw_path)).map_err(|_| "staged file missing")?;
        if !candidate.starts_with(&staging_root) {
            return Err("file URI outside private staging directory rejected".into());
        }
        let f = std::fs::File::open(&candidate).map_err(|_| "failed opening staged file")?;
        return Ok(f.into_raw_fd());
    }

    let uri = parse_android_uri(env, uri_str)?;
    let resolver = get_content_resolver(env, ctx)?;
    let mode_j = env.new_string("r").map_err(|e| e.to_string())?;
    let mode_obj = JObject::from(mode_j);
    let pfd = env
        .call_method(
            &resolver,
            "openFileDescriptor",
            "(Landroid/net/Uri;Ljava/lang/String;)Landroid/os/ParcelFileDescriptor;",
            &[JValue::Object(&uri), JValue::Object(&mode_obj)],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    if pfd.is_null() {
        return Err("openFileDescriptor returned null".into());
    }
    let fd = env
        .call_method(&pfd, "detachFd", "()I", &[])
        .map_err(|e| e.to_string())?
        .i()
        .map_err(|e| e.to_string())?;
    if fd < 0 {
        Err("invalid detached read FD".into())
    } else {
        Ok(fd)
    }
}

/// Resolves `OpenableColumns.DISPLAY_NAME` & MIME type for an incoming `content://` URI and
/// streams a private copy into `no_backup_dir/share_staging/` while the Activity holds the
/// transient read URI grant.
pub fn resolve_and_stage_uri(
    env: &mut JNIEnv<'_>,
    ctx: &JObject<'_>,
    no_backup_dir: &Path,
    uri_obj: &JObject<'_>,
) -> Result<ResolvedShareUri, String> {
    let resolver = get_content_resolver(env, ctx)?;
    let raw_name = query_display_name(env, &resolver, uri_obj);
    let safe_name = sanitize_filename(&raw_name, "shared");
    let mime_type = query_mime_type(env, &resolver, uri_obj, &safe_name);

    let mode_j = env.new_string("r").map_err(|e| e.to_string())?;
    let mode_obj = JObject::from(mode_j);
    let pfd = env
        .call_method(
            &resolver,
            "openFileDescriptor",
            "(Landroid/net/Uri;Ljava/lang/String;)Landroid/os/ParcelFileDescriptor;",
            &[JValue::Object(uri_obj), JValue::Object(&mode_obj)],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    if pfd.is_null() {
        return Err("unable to open shared content URI".into());
    }
    let raw_fd = env
        .call_method(&pfd, "detachFd", "()I", &[])
        .map_err(|e| e.to_string())?
        .i()
        .map_err(|e| e.to_string())?;
    if raw_fd < 0 {
        return Err("invalid FD for shared content URI".into());
    }

    // SAFETY: `detachFd()` transfers exclusive ownership of the open descriptor to Rust.
    let owned_fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    let mut src_file = std::fs::File::from(owned_fd);

    let staging_dir = no_backup_dir.join(STAGING_DIR_NAME);
    std::fs::create_dir_all(&staging_dir)
        .map_err(|e| format!("failed creating staging dir: {e}"))?;
    let staged_path = staging_dir.join(format!("{}_{}", random_hex_prefix(), safe_name));
    let mut dst_file = std::fs::File::create(&staged_path)
        .map_err(|e| format!("failed creating staged file: {e}"))?;

    let copied = std::io::copy(&mut src_file, &mut dst_file).map_err(|e| {
        let _ = std::fs::remove_file(&staged_path);
        format!("failed reading shared content stream: {e}")
    })?;

    Ok(ResolvedShareUri {
        staged_uri: format!("file://{}", staged_path.display()),
        display_name: safe_name,
        mime_type,
        size_bytes: copied,
    })
}

fn query_display_name(env: &mut JNIEnv<'_>, resolver: &JObject<'_>, uri: &JObject<'_>) -> String {
    let queried: Result<Option<String>, String> = (|| {
        let col_j = env.new_string("_display_name").map_err(|e| e.to_string())?;
        let proj = env
            .new_object_array(1, "java/lang/String", &col_j)
            .map_err(|e| e.to_string())?;
        let proj_obj = JObject::from(proj);
        let cursor = env
            .call_method(
                resolver,
                "query",
                "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;",
                &[
                    JValue::Object(uri),
                    JValue::Object(&proj_obj),
                    JValue::Object(&JObject::null()),
                    JValue::Object(&JObject::null()),
                    JValue::Object(&JObject::null()),
                ],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        if cursor.is_null() {
            return Ok(None);
        }

        let res = (|| -> Result<Option<String>, String> {
            let has_first = env
                .call_method(&cursor, "moveToFirst", "()Z", &[])
                .map_err(|e| e.to_string())?
                .z()
                .map_err(|e| e.to_string())?;
            if !has_first {
                return Ok(None);
            }
            let is_null = env
                .call_method(&cursor, "isNull", "(I)Z", &[JValue::Int(0)])
                .map_err(|e| e.to_string())?
                .z()
                .map_err(|e| e.to_string())?;
            if is_null {
                return Ok(None);
            }
            let val_obj = env
                .call_method(
                    &cursor,
                    "getString",
                    "(I)Ljava/lang/String;",
                    &[JValue::Int(0)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            if val_obj.is_null() {
                return Ok(None);
            }
            let s: String = env
                .get_string(&JString::from(val_obj))
                .map_err(|e| e.to_string())?
                .into();
            if s.trim().is_empty() {
                Ok(None)
            } else {
                Ok(Some(s))
            }
        })();

        let _ = env.call_method(&cursor, "close", "()V", &[]);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        res
    })();

    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    if let Ok(Some(name)) = queried {
        return name;
    }

    if let Ok(seg_val) = env.call_method(uri, "getLastPathSegment", "()Ljava/lang/String;", &[]) {
        if let Ok(seg_obj) = seg_val.l() {
            if !seg_obj.is_null() {
                if let Ok(s) = env.get_string(&JString::from(seg_obj)) {
                    let s_rust: String = s.into();
                    if !s_rust.trim().is_empty() {
                        return s_rust;
                    }
                }
            }
        }
    }
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    format!("share_{}", crate::engine::now_unix_ms())
}

fn query_mime_type(
    env: &mut JNIEnv<'_>,
    resolver: &JObject<'_>,
    uri: &JObject<'_>,
    safe_name: &str,
) -> String {
    if let Ok(val) = env.call_method(
        resolver,
        "getType",
        "(Landroid/net/Uri;)Ljava/lang/String;",
        &[JValue::Object(uri)],
    ) {
        if let Ok(obj) = val.l() {
            if !obj.is_null() {
                if let Ok(js) = env.get_string(&JString::from(obj)) {
                    let m: String = js.into();
                    if !m.trim().is_empty() {
                        return m;
                    }
                }
            }
        }
    }
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }

    if let Some((_, ext)) = safe_name.rsplit_once('.') {
        let ext_low = ext.to_ascii_lowercase();
        if !ext_low.is_empty() {
            let guessed: Result<Option<String>, String> = (|| {
                let map = env
                    .call_static_method(
                        "android/webkit/MimeTypeMap",
                        "getSingleton",
                        "()Landroid/webkit/MimeTypeMap;",
                        &[],
                    )
                    .map_err(|e| e.to_string())?
                    .l()
                    .map_err(|e| e.to_string())?;
                if map.is_null() {
                    return Ok(None);
                }
                let ext_j = env.new_string(&ext_low).map_err(|e| e.to_string())?;
                let ext_obj = JObject::from(ext_j);
                let mime_obj = env
                    .call_method(
                        &map,
                        "getMimeTypeFromExtension",
                        "(Ljava/lang/String;)Ljava/lang/String;",
                        &[JValue::Object(&ext_obj)],
                    )
                    .map_err(|e| e.to_string())?
                    .l()
                    .map_err(|e| e.to_string())?;
                if mime_obj.is_null() {
                    return Ok(None);
                }
                let m: String = env
                    .get_string(&JString::from(mime_obj))
                    .map_err(|e| e.to_string())?
                    .into();
                if m.trim().is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(m))
                }
            })();
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            if let Ok(Some(m)) = guessed {
                return m;
            }
        }
    }
    "application/octet-stream".into()
}

fn put_cv_string(
    env: &mut JNIEnv<'_>,
    cv: &JObject<'_>,
    key: &str,
    val: &str,
) -> Result<(), String> {
    let k = env.new_string(key).map_err(|e| e.to_string())?;
    let v = env.new_string(val).map_err(|e| e.to_string())?;
    let k_obj = JObject::from(k);
    let v_obj = JObject::from(v);
    env.call_method(
        cv,
        "put",
        "(Ljava/lang/String;Ljava/lang/String;)V",
        &[JValue::Object(&k_obj), JValue::Object(&v_obj)],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn put_cv_int(env: &mut JNIEnv<'_>, cv: &JObject<'_>, key: &str, val: i32) -> Result<(), String> {
    let k = env.new_string(key).map_err(|e| e.to_string())?;
    let k_obj = JObject::from(k);
    let boxed = env
        .call_static_method(
            "java/lang/Integer",
            "valueOf",
            "(I)Ljava/lang/Integer;",
            &[JValue::Int(val)],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    env.call_method(
        cv,
        "put",
        "(Ljava/lang/String;Ljava/lang/Integer;)V",
        &[JValue::Object(&k_obj), JValue::Object(&boxed)],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Inserts a pending `MediaStore.Downloads` entry (`IS_PENDING = 1`), streams and verifies
/// SHA-256 directly in Rust via a detached write FD, and publishes `IS_PENDING = 0` ONLY on
/// cryptographic success (deleting the pending row on any failure).
pub fn download_verified_to_mediastore(
    env: &mut JNIEnv<'_>,
    ctx: &JObject<'_>,
    engine: &AppEngine,
    share_id: &str,
    raw_name: &str,
    mime: &str,
) -> Result<GlobalRef, String> {
    let safe_name = sanitize_filename(raw_name, "download");
    let resolver = get_content_resolver(env, ctx)?;

    let downloads_uri = env
        .get_static_field(
            "android/provider/MediaStore$Downloads",
            "EXTERNAL_CONTENT_URI",
            "Landroid/net/Uri;",
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    if downloads_uri.is_null() {
        return Err("MediaStore.Downloads.EXTERNAL_CONTENT_URI is null".into());
    }

    let values = env
        .new_object("android/content/ContentValues", "()V", &[])
        .map_err(|e| e.to_string())?;
    put_cv_string(env, &values, "_display_name", &safe_name)?;
    put_cv_string(env, &values, "mime_type", mime)?;
    put_cv_int(env, &values, "is_pending", 1)?;

    let dest_uri = env
        .call_method(
            &resolver,
            "insert",
            "(Landroid/net/Uri;Landroid/content/ContentValues;)Landroid/net/Uri;",
            &[JValue::Object(&downloads_uri), JValue::Object(&values)],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    if dest_uri.is_null() {
        return Err("MediaStore.Downloads.insert returned null".into());
    }

    let cleanup_pending = |env: &mut JNIEnv<'_>, resolver: &JObject<'_>, uri: &JObject<'_>| {
        let _ = env.call_method(
            resolver,
            "delete",
            "(Landroid/net/Uri;Ljava/lang/String;[Ljava/lang/String;)I",
            &[
                JValue::Object(uri),
                JValue::Object(&JObject::null()),
                JValue::Object(&JObject::null()),
            ],
        );
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    };

    let mode_w = match env.new_string("w") {
        Ok(s) => JObject::from(s),
        Err(e) => {
            cleanup_pending(env, &resolver, &dest_uri);
            return Err(e.to_string());
        }
    };

    let pfd = match env
        .call_method(
            &resolver,
            "openFileDescriptor",
            "(Landroid/net/Uri;Ljava/lang/String;)Landroid/os/ParcelFileDescriptor;",
            &[JValue::Object(&dest_uri), JValue::Object(&mode_w)],
        )
        .and_then(|v| v.l())
    {
        Ok(obj) if !obj.is_null() => obj,
        _ => {
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            cleanup_pending(env, &resolver, &dest_uri);
            return Err("failed opening write FD in MediaStore.Downloads".into());
        }
    };

    let detached_fd = match env
        .call_method(&pfd, "detachFd", "()I", &[])
        .and_then(|v| v.i())
    {
        Ok(fd) if fd >= 0 => fd,
        _ => {
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            cleanup_pending(env, &resolver, &dest_uri);
            return Err("failed detaching write FD".into());
        }
    };

    if let Err(err) = engine.download_share_to_detached_fd(share_id, detached_fd) {
        cleanup_pending(env, &resolver, &dest_uri);
        return Err(err);
    }

    let publish_values = match env.new_object("android/content/ContentValues", "()V", &[]) {
        Ok(cv) => cv,
        Err(e) => {
            cleanup_pending(env, &resolver, &dest_uri);
            return Err(e.to_string());
        }
    };
    if let Err(e) = put_cv_int(env, &publish_values, "is_pending", 0) {
        cleanup_pending(env, &resolver, &dest_uri);
        return Err(e);
    }

    if let Err(e) = env.call_method(
        &resolver,
        "update",
        "(Landroid/net/Uri;Landroid/content/ContentValues;Ljava/lang/String;[Ljava/lang/String;)I",
        &[
            JValue::Object(&dest_uri),
            JValue::Object(&publish_values),
            JValue::Object(&JObject::null()),
            JValue::Object(&JObject::null()),
        ],
    ) {
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        cleanup_pending(env, &resolver, &dest_uri);
        return Err(e.to_string());
    }

    env.new_global_ref(&dest_uri).map_err(|e| e.to_string())
}
