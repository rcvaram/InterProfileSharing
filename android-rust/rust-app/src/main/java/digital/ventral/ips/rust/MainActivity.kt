package digital.ventral.ips.rust

import android.Manifest
import android.app.NativeActivity
import android.content.ClipboardManager
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import java.util.concurrent.Executors

/**
 * Hosts Slint's `android_main` (via NativeActivity) while providing Android Framework bridges
 * for runtime permission dialogs, system multi-file picker, clipboard reading, and shortcuts.
 */
class MainActivity : NativeActivity() {
    companion object {
        init {
            // Ensure libips_slint_ui.so is loaded before JNI or NativeActivity hooks run.
            RustBridge
        }

        private const val REQ_NOTIFICATIONS = 2001
        private const val REQ_OPEN_DOCUMENTS = 2002

        const val ACTION_SHORTCUT_SHARE_FILE = "digital.ventral.ips.rust.action.SHARE_FILE"
        const val ACTION_SHORTCUT_SHARE_CLIPBOARD = "digital.ventral.ips.rust.action.SHARE_CLIPBOARD"
    }

    private val ioExecutor = Executors.newSingleThreadExecutor()

    override fun onCreate(savedInstanceState: Bundle?) {
        PlatformBridge.attachActivity(this)
        super.onCreate(savedInstanceState)

        if (checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQ_NOTIFICATIONS)
        }

        // Start background client listener service so user-switch events trigger polls.
        runCatching {
            startService(Intent(applicationContext, ClientActionService::class.java))
        }

        handleShortcutIntent(intent)
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        if (intent != null) {
            handleShortcutIntent(intent)
        }
    }

    override fun onResume() {
        super.onResume()
        PlatformBridge.attachActivity(this)
        RustBridge.nativeOnAppResumed(applicationContext)
    }

    override fun onDestroy() {
        PlatformBridge.detachActivity(this)
        ioExecutor.shutdownNow()
        super.onDestroy()
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        RustBridge.nativeOnAppResumed(applicationContext)
    }

    fun launchFilePicker() {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
            putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
            addFlags(
                Intent.FLAG_GRANT_READ_URI_PERMISSION or
                    Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION
            )
        }
        startActivityForResult(intent, REQ_OPEN_DOCUMENTS)
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != REQ_OPEN_DOCUMENTS) return
        if (resultCode != RESULT_OK || data == null) {
            Toast.makeText(this, "No files selected.", Toast.LENGTH_SHORT).show()
            return
        }

        val uris = mutableListOf<Uri>()
        val clip = data.clipData
        if (clip != null) {
            for (i in 0 until clip.itemCount) {
                clip.getItemAt(i)?.uri?.let { uris.add(it) }
            }
        } else {
            data.data?.let { uris.add(it) }
        }

        if (uris.isEmpty()) {
            Toast.makeText(this, "No files selected.", Toast.LENGTH_SHORT).show()
            return
        }

        shareUrisAsync(uris, persistable = true)
    }

    fun shareCurrentClipboard() {
        val cm = getSystemService(ClipboardManager::class.java)
        val clip = cm?.primaryClip
        if (clip == null || clip.itemCount == 0) {
            Toast.makeText(this, "Clipboard is empty.", Toast.LENGTH_SHORT).show()
            return
        }

        val fileUris = mutableListOf<Uri>()
        val texts = mutableListOf<String>()

        for (i in 0 until clip.itemCount) {
            val item = clip.getItemAt(i)
            val uri = item.uri
            if (uri != null && "content".equals(uri.scheme, ignoreCase = true)) {
                fileUris.add(uri)
                continue
            }
            val coerced = runCatching { item.coerceToText(this)?.toString() }.getOrNull()
            if (!coerced.isNullOrBlank()) {
                texts.add(coerced)
            }
        }

        if (fileUris.isEmpty() && texts.isEmpty()) {
            Toast.makeText(this, "Clipboard item is not shareable.", Toast.LENGTH_SHORT).show()
            return
        }

        val appCtx = applicationContext
        ioExecutor.execute {
            var lastErr: String? = null
            for (txt in texts) {
                val res = RustBridge.nativeShareText(appCtx, txt)
                if (res.startsWith("ERR:")) lastErr = res.removePrefix("ERR:")
            }
            for (u in fileUris) {
                val resolved = UriHelper.resolveForSharing(appCtx, u, persistable = false)
                val res = RustBridge.nativeShareUri(
                    appCtx,
                    resolved.uriString,
                    resolved.displayName,
                    resolved.mimeType,
                    resolved.sizeBytes
                )
                if (res.startsWith("ERR:")) lastErr = res.removePrefix("ERR:")
            }
            runOnUiThread {
                if (lastErr != null) {
                    Toast.makeText(this, "Share failed: $lastErr", Toast.LENGTH_LONG).show()
                } else {
                    Toast.makeText(this, "Clipboard shared with other profiles.", Toast.LENGTH_SHORT).show()
                }
            }
        }
    }

    private fun shareUrisAsync(uris: List<Uri>, persistable: Boolean) {
        val appCtx = applicationContext
        ioExecutor.execute {
            var lastErr: String? = null
            for (u in uris) {
                val resolved = UriHelper.resolveForSharing(appCtx, u, persistable = persistable)
                val res = RustBridge.nativeShareUri(
                    appCtx,
                    resolved.uriString,
                    resolved.displayName,
                    resolved.mimeType,
                    resolved.sizeBytes
                )
                if (res.startsWith("ERR:")) lastErr = res.removePrefix("ERR:")
            }
            runOnUiThread {
                if (lastErr != null) {
                    Toast.makeText(this, "Share failed: $lastErr", Toast.LENGTH_LONG).show()
                } else {
                    Toast.makeText(this, "Sharing ${uris.size} file(s).", Toast.LENGTH_SHORT).show()
                }
            }
        }
    }

    private fun handleShortcutIntent(intent: Intent?) {
        when (intent?.action) {
            ACTION_SHORTCUT_SHARE_FILE -> launchFilePicker()
            ACTION_SHORTCUT_SHARE_CLIPBOARD -> {
                // Android denies clipboard reads until the activity window gains focus.
                Handler(Looper.getMainLooper()).postDelayed({
                    shareCurrentClipboard()
                }, 500)
            }
        }
    }
}
