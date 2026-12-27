package digital.ventral.ips.rust

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Log
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Hardware-backed AndroidKeyStore AES-256-GCM wrapper for the 32-byte Argon2id master key.
 * Replaces deprecated androidx.security:security-crypto with direct AndroidKeyStore primitives.
 */
object KeystoreStorage {
    private const val TAG = "IpsKeystore"
    private const val KEYSTORE_PROVIDER = "AndroidKeyStore"
    private const val KEY_ALIAS = "ips_rust_master_key_wrap_v1"
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private const val GCM_IV_LEN = 12
    private const val GCM_TAG_BITS = 128
    private const val WRAPPED_FILE_NAME = "wrapped_master_key_v1.bin"

    private fun getOrCreateHardwareKey(): SecretKey {
        val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
        val existing = ks.getEntry(KEY_ALIAS, null) as? KeyStore.SecretKeyEntry
        if (existing != null) {
            return existing.secretKey
        }
        val keyGen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE_PROVIDER)
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        keyGen.init(spec)
        return keyGen.generateKey()
    }

    fun storeMasterKey(context: Context, keyBytes: ByteArray): Boolean {
        if (keyBytes.size != 32) return false
        return try {
            val hwKey = getOrCreateHardwareKey()
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, hwKey)
            val iv = cipher.iv
            if (iv == null || iv.size != GCM_IV_LEN) {
                throw IllegalStateException("Unexpected GCM IV length")
            }
            val ciphertext = cipher.doFinal(keyBytes)
            val blob = ByteArray(1 + GCM_IV_LEN + ciphertext.size)
            blob[0] = 1 // envelope version 1
            System.arraycopy(iv, 0, blob, 1, GCM_IV_LEN)
            System.arraycopy(ciphertext, 0, blob, 1 + GCM_IV_LEN, ciphertext.size)

            val dir = context.noBackupFilesDir
            val target = File(dir, WRAPPED_FILE_NAME)
            val tmp = File(dir, "$WRAPPED_FILE_NAME.tmp")
            tmp.writeBytes(blob)
            if (!tmp.renameTo(target)) {
                target.writeBytes(blob)
                tmp.delete()
            }
            true
        } catch (t: Throwable) {
            Log.e(TAG, "Failed wrapping master key in AndroidKeyStore", t)
            false
        }
    }

    fun loadMasterKey(context: Context): ByteArray? {
        val file = File(context.noBackupFilesDir, WRAPPED_FILE_NAME)
        if (!file.exists()) return null
        return try {
            val blob = file.readBytes()
            if (blob.size < 1 + GCM_IV_LEN + 32 + 16 || blob[0] != 1.toByte()) {
                return null
            }
            val iv = blob.copyOfRange(1, 1 + GCM_IV_LEN)
            val ciphertext = blob.copyOfRange(1 + GCM_IV_LEN, blob.size)
            val hwKey = getOrCreateHardwareKey()
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, hwKey, GCMParameterSpec(GCM_TAG_BITS, iv))
            val plain = cipher.doFinal(ciphertext)
            if (plain.size == 32) {
                plain
            } else {
                plain.fill(0)
                null
            }
        } catch (t: Throwable) {
            Log.e(TAG, "Failed unwrapping master key from AndroidKeyStore (${t.javaClass.simpleName})")
            null
        }
    }
}
