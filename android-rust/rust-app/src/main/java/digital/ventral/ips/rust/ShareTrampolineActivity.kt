package digital.ventral.ips.rust

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import java.util.concurrent.Executors

/**
 * Headless trampoline receiving `ACTION_SEND` and `ACTION_SEND_MULTIPLE` share intents
 * from other Android apps without spinning up a GPU/Slint window.
 */
class ShareTrampolineActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val incoming = intent
        if (incoming == null) {
            finish()
            return
        }

        val appCtx = applicationContext
        when (incoming.action) {
            Intent.ACTION_SEND -> {
                val type = incoming.type
                val sharedText = incoming.getStringExtra(Intent.EXTRA_TEXT)
                if (type == "text/plain" && !sharedText.isNullOrBlank()) {
                    Executors.newSingleThreadExecutor().execute {
                        val res = RustBridge.nativeShareText(appCtx, sharedText)
                        postResultToast(appCtx, res, "Text shared with other profiles.")
                    }
                } else {
                    val uri = incoming.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                    if (uri != null) {
                        // Stage synchronously before finish() revokes the Activity's transient URI grant.
                        val resolved = UriHelper.resolveForSharing(appCtx, uri, persistable = false)
                        Executors.newSingleThreadExecutor().execute {
                            val res = RustBridge.nativeShareUri(
                                appCtx,
                                resolved.uriString,
                                resolved.displayName,
                                resolved.mimeType,
                                resolved.sizeBytes
                            )
                            postResultToast(appCtx, res, "Sharing ${resolved.displayName}.")
                        }
                    }
                }
            }

            Intent.ACTION_SEND_MULTIPLE -> {
                val uris = incoming.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
                if (!uris.isNullOrEmpty()) {
                    val resolvedList = uris.map { u ->
                        UriHelper.resolveForSharing(appCtx, u, persistable = false)
                    }
                    Executors.newSingleThreadExecutor().execute {
                        var err: String? = null
                        for (r in resolvedList) {
                            val res = RustBridge.nativeShareUri(
                                appCtx,
                                r.uriString,
                                r.displayName,
                                r.mimeType,
                                r.sizeBytes
                            )
                            if (res.startsWith("ERR:")) err = res.removePrefix("ERR:")
                        }
                        val status = if (err != null) "ERR:$err" else "OK"
                        postResultToast(appCtx, status, "Sharing ${resolvedList.size} files.")
                    }
                }
            }
        }

        finish()
    }

    private fun postResultToast(appCtx: android.content.Context, result: String, okMsg: String) {
        Handler(Looper.getMainLooper()).post {
            if (result.startsWith("ERR:")) {
                Toast.makeText(
                    appCtx,
                    "Share failed: ${result.removePrefix("ERR:")}",
                    Toast.LENGTH_LONG
                ).show()
            } else {
                Toast.makeText(appCtx, okMsg, Toast.LENGTH_SHORT).show()
            }
        }
    }
}
