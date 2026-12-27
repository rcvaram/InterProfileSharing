use jni::objects::{JByteArray, JObject, JValue};
use jni::JNIEnv;
use std::path::Path;
use zeroize::Zeroize;

const KEYSTORE_PROVIDER: &str = "AndroidKeyStore";
const KEY_ALIAS: &str = "ips_rust_master_key_wrap_v1";
const TRANSFORMATION: &str = "AES/GCM/NoPadding";
const GCM_IV_LEN: usize = 12;
const GCM_TAG_BITS: i32 = 128;
const WRAPPED_FILE_NAME: &str = "wrapped_master_key_v1.bin";
const ENVELOPE_VERSION: u8 = 1;

// KeyProperties.PURPOSE_ENCRYPT (1) | KeyProperties.PURPOSE_DECRYPT (2)
const PURPOSE_ENCRYPT_DECRYPT: i32 = 3;
const CIPHER_ENCRYPT_MODE: i32 = 1;
const CIPHER_DECRYPT_MODE: i32 = 2;

fn get_or_create_hardware_key<'local>(env: &mut JNIEnv<'local>) -> Result<JObject<'local>, String> {
    let provider_j = env
        .new_string(KEYSTORE_PROVIDER)
        .map_err(|e| e.to_string())?;
    let provider_obj = JObject::from(provider_j);

    let ks = env
        .call_static_method(
            "java/security/KeyStore",
            "getInstance",
            "(Ljava/lang/String;)Ljava/security/KeyStore;",
            &[JValue::Object(&provider_obj)],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;

    env.call_method(
        &ks,
        "load",
        "(Ljava/security/KeyStore$LoadStoreParameter;)V",
        &[JValue::Object(&JObject::null())],
    )
    .map_err(|e| e.to_string())?;

    let alias_j = env.new_string(KEY_ALIAS).map_err(|e| e.to_string())?;
    let alias_obj = JObject::from(alias_j);

    let exists = env
        .call_method(
            &ks,
            "containsAlias",
            "(Ljava/lang/String;)Z",
            &[JValue::Object(&alias_obj)],
        )
        .map_err(|e| e.to_string())?
        .z()
        .map_err(|e| e.to_string())?;

    if exists {
        let key = env
            .call_method(
                &ks,
                "getKey",
                "(Ljava/lang/String;[C)Ljava/security/Key;",
                &[JValue::Object(&alias_obj), JValue::Object(&JObject::null())],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        if !key.is_null() {
            return Ok(key);
        }
    }

    let alg_j = env.new_string("AES").map_err(|e| e.to_string())?;
    let alg_obj = JObject::from(alg_j);
    let key_gen = env
        .call_static_method(
            "javax/crypto/KeyGenerator",
            "getInstance",
            "(Ljava/lang/String;Ljava/lang/String;)Ljavax/crypto/KeyGenerator;",
            &[JValue::Object(&alg_obj), JValue::Object(&provider_obj)],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;

    let builder = env
        .new_object(
            "android/security/keystore/KeyGenParameterSpec$Builder",
            "(Ljava/lang/String;I)V",
            &[
                JValue::Object(&alias_obj),
                JValue::Int(PURPOSE_ENCRYPT_DECRYPT),
            ],
        )
        .map_err(|e| e.to_string())?;

    let gcm_j = env.new_string("GCM").map_err(|e| e.to_string())?;
    let block_modes = env
        .new_object_array(1, "java/lang/String", &gcm_j)
        .map_err(|e| e.to_string())?;
    let block_modes_obj = JObject::from(block_modes);
    env.call_method(
        &builder,
        "setBlockModes",
        "([Ljava/lang/String;)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
        &[JValue::Object(&block_modes_obj)],
    )
    .map_err(|e| e.to_string())?;

    let nopad_j = env.new_string("NoPadding").map_err(|e| e.to_string())?;
    let paddings = env
        .new_object_array(1, "java/lang/String", &nopad_j)
        .map_err(|e| e.to_string())?;
    let paddings_obj = JObject::from(paddings);
    env.call_method(
        &builder,
        "setEncryptionPaddings",
        "([Ljava/lang/String;)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
        &[JValue::Object(&paddings_obj)],
    )
    .map_err(|e| e.to_string())?;

    env.call_method(
        &builder,
        "setKeySize",
        "(I)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
        &[JValue::Int(256)],
    )
    .map_err(|e| e.to_string())?;

    let spec = env
        .call_method(
            &builder,
            "build",
            "()Landroid/security/keystore/KeyGenParameterSpec;",
            &[],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;

    env.call_method(
        &key_gen,
        "init",
        "(Ljava/security/spec/AlgorithmParameterSpec;)V",
        &[JValue::Object(&spec)],
    )
    .map_err(|e| e.to_string())?;

    let generated = env
        .call_method(&key_gen, "generateKey", "()Ljavax/crypto/SecretKey;", &[])
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;

    if generated.is_null() {
        Err("AndroidKeyStore returned null SecretKey".into())
    } else {
        Ok(generated)
    }
}

/// Wraps the 32-byte Argon2id master key using hardware-backed `AndroidKeyStore` AES-256-GCM
/// and writes the sealed envelope atomically to `no_backup_dir/wrapped_master_key_v1.bin`.
pub fn store_master_key(
    env: &mut JNIEnv<'_>,
    no_backup_dir: &Path,
    key: &[u8; 32],
) -> Result<(), String> {
    let hw_key = get_or_create_hardware_key(env)?;
    let trans_j = env.new_string(TRANSFORMATION).map_err(|e| e.to_string())?;
    let trans_obj = JObject::from(trans_j);

    let cipher = env
        .call_static_method(
            "javax/crypto/Cipher",
            "getInstance",
            "(Ljava/lang/String;)Ljavax/crypto/Cipher;",
            &[JValue::Object(&trans_obj)],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;

    env.call_method(
        &cipher,
        "init",
        "(ILjava/security/Key;)V",
        &[JValue::Int(CIPHER_ENCRYPT_MODE), JValue::Object(&hw_key)],
    )
    .map_err(|e| e.to_string())?;

    let iv_obj = env
        .call_method(&cipher, "getIV", "()[B", &[])
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    if iv_obj.is_null() {
        return Err("Cipher.getIV returned null".into());
    }
    let iv = env
        .convert_byte_array(JByteArray::from(iv_obj))
        .map_err(|e| e.to_string())?;
    if iv.len() != GCM_IV_LEN {
        return Err(format!("unexpected GCM IV length {}", iv.len()));
    }

    let plain_jarr = env.byte_array_from_slice(key).map_err(|e| e.to_string())?;
    let plain_obj = JObject::from(plain_jarr);
    let ct_obj = env
        .call_method(&cipher, "doFinal", "([B)[B", &[JValue::Object(&plain_obj)])
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    let ct = env
        .convert_byte_array(JByteArray::from(ct_obj))
        .map_err(|e| e.to_string())?;

    let mut blob = Vec::with_capacity(1 + GCM_IV_LEN + ct.len());
    blob.push(ENVELOPE_VERSION);
    blob.extend_from_slice(&iv);
    blob.extend_from_slice(&ct);

    let target = no_backup_dir.join(WRAPPED_FILE_NAME);
    let tmp = no_backup_dir.join(format!("{WRAPPED_FILE_NAME}.tmp"));
    std::fs::write(&tmp, &blob).map_err(|e| format!("failed writing wrapped key tmp: {e}"))?;
    if let Err(e) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("failed committing wrapped key: {e}"));
    }
    Ok(())
}

/// Loads and unwraps the 32-byte master key from `no_backup_dir/wrapped_master_key_v1.bin`
/// using hardware-backed `AndroidKeyStore` AES-256-GCM.
pub fn load_master_key(
    env: &mut JNIEnv<'_>,
    no_backup_dir: &Path,
) -> Result<Option<[u8; 32]>, String> {
    let target = no_backup_dir.join(WRAPPED_FILE_NAME);
    if !target.exists() {
        return Ok(None);
    }
    let blob = std::fs::read(&target).map_err(|e| format!("failed reading wrapped key: {e}"))?;
    if blob.len() < 1 + GCM_IV_LEN + 32 + 16 || blob[0] != ENVELOPE_VERSION {
        return Ok(None);
    }

    let hw_key = get_or_create_hardware_key(env)?;
    let iv_jarr = env
        .byte_array_from_slice(&blob[1..1 + GCM_IV_LEN])
        .map_err(|e| e.to_string())?;
    let iv_obj = JObject::from(iv_jarr);
    let gcm_spec = env
        .new_object(
            "javax/crypto/spec/GCMParameterSpec",
            "(I[B)V",
            &[JValue::Int(GCM_TAG_BITS), JValue::Object(&iv_obj)],
        )
        .map_err(|e| e.to_string())?;

    let trans_j = env.new_string(TRANSFORMATION).map_err(|e| e.to_string())?;
    let trans_obj = JObject::from(trans_j);
    let cipher = env
        .call_static_method(
            "javax/crypto/Cipher",
            "getInstance",
            "(Ljava/lang/String;)Ljavax/crypto/Cipher;",
            &[JValue::Object(&trans_obj)],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;

    env.call_method(
        &cipher,
        "init",
        "(ILjava/security/Key;Ljava/security/spec/AlgorithmParameterSpec;)V",
        &[
            JValue::Int(CIPHER_DECRYPT_MODE),
            JValue::Object(&hw_key),
            JValue::Object(&gcm_spec),
        ],
    )
    .map_err(|e| e.to_string())?;

    let ct_jarr = env
        .byte_array_from_slice(&blob[1 + GCM_IV_LEN..])
        .map_err(|e| e.to_string())?;
    let ct_obj = JObject::from(ct_jarr);
    let pt_obj = env
        .call_method(&cipher, "doFinal", "([B)[B", &[JValue::Object(&ct_obj)])
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;
    if pt_obj.is_null() {
        return Ok(None);
    }

    let mut pt = env
        .convert_byte_array(JByteArray::from(pt_obj))
        .map_err(|e| e.to_string())?;
    if pt.len() != 32 {
        pt.zeroize();
        return Ok(None);
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&pt);
    pt.zeroize();
    Ok(Some(key))
}
