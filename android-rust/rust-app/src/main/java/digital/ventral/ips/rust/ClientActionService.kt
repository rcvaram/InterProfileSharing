package digital.ventral.ips.rust

import android.app.DownloadManager
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.Uri
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.provider.MediaStore
import android.text.format.Formatter
import android.util.Log
import android.widget.Toast
import java.util.concurrent.Executors

/**
 * Background listener for user-switch events and executor for notification actions
 * (Copy text, verified streaming download to `MediaStore.Downloads`, Share chooser, Remote Stop).
 */
class ClientActionService : Service() {
    companion object {
        private const val TAG = "IpsClientService"

        const val ACTION_POLL = "digital.ventral.ips.rust.POLL"
        const val ACTION_COPY_TEXT = "digital.ventral.ips.rust.COPY_TEXT"
        const val ACTION_DOWNLOAD_SINGLE = "digital.ventral.ips.rust.DOWNLOAD_SINGLE"
        const val ACTION_SHARE_SINGLE = "digital.ventral.ips.rust.SHARE_SINGLE"
        const val ACTION_DOWNLOAD_GROUP = "digital.ventral.ips.rust.DOWNLOAD_GROUP"
        const val ACTION_SHARE_GROUP = "digital.ventral.ips.rust.SHARE_GROUP"
        const val ACTION_REMOTE_SHUTDOWN = "digital.ventral.ips.rust.REMOTE_SHUTDOWN"
        const val ACTION_NOTIFICATION_DISMISSED = "digital.ventral.ips.rust.NOTIFICATION_DISMISSED"

        const val EXTRA_TEXT = "text"
        const val EXTRA_SHARE_ID = "share_id"
        const val EXTRA_FILE_NAME = "file_name"
        const val EXTRA_FILE_MIME = "file_mime"
        const val EXTRA_SHARE_IDS = "share_ids"
        const val EXTRA_FILE_NAMES = "file_names"
        const val EXTRA_FILE_MIMES = "file_mimes"
        const val EXTRA_FILE_SIZES = "file_sizes"
        const val EXTRA_NOTIFICATION_ID = "notification_id"
    }

    private val executor = Executors.newCachedThreadPool()

    private val userEventsReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            when (intent?.action) {
                Intent.ACTION_USER_PRESENT,
                Intent.ACTION_USER_UNLOCKED,
                "android.intent.action.USER_FOREGROUND" -> {
                    triggerPoll(force = false)
                }
            }
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        PlatformBridge.ensureNotificationChannel(this)
        val filter = IntentFilter().apply {
            addAction(Intent.ACTION_USER_PRESENT)
            addAction(Intent.ACTION_USER_UNLOCKED)
            addAction("android.intent.action.USER_FOREGROUND")
        }
        registerReceiver(userEventsReceiver, filter, RECEIVER_NOT_EXPORTED)
    }

    override fun onDestroy() {
        runCatching { unregisterReceiver(userEventsReceiver) }
        executor.shutdownNow()
        super.onDestroy()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_COPY_TEXT -> {
                val text = intent.getStringExtra(EXTRA_TEXT)
                if (text != null) {
                    val cm = getSystemService(ClipboardManager::class.java)
                    cm?.setPrimaryClip(ClipData.newPlainText("Shared Text", text))
                    Toast.makeText(this, "Text copied to clipboard", Toast.LENGTH_SHORT).show()
                }
            }

            ACTION_DOWNLOAD_SINGLE, ACTION_SHARE_SINGLE -> {
                val shareId = intent.getStringExtra(EXTRA_SHARE_ID)
                val name = intent.getStringExtra(EXTRA_FILE_NAME)
                val mime = intent.getStringExtra(EXTRA_FILE_MIME) ?: "application/octet-stream"
                val notifId = intent.getIntExtra(EXTRA_NOTIFICATION_ID, shareId.hashCode())
                val shareAfter = intent.action == ACTION_SHARE_SINGLE
                if (!shareId.isNullOrBlank() && !name.isNullOrBlank()) {
                    executor.execute {
                        downloadSingle(shareId, name, mime, notifId, shareAfter)
                    }
                }
            }

            ACTION_DOWNLOAD_GROUP, ACTION_SHARE_GROUP -> {
                val ids = intent.getStringArrayExtra(EXTRA_SHARE_IDS)
                val names = intent.getStringArrayExtra(EXTRA_FILE_NAMES)
                val mimes = intent.getStringArrayExtra(EXTRA_FILE_MIMES)
                val sizes = intent.getLongArrayExtra(EXTRA_FILE_SIZES)
                val notifId = intent.getIntExtra(EXTRA_NOTIFICATION_ID, 2200)
                val shareAfter = intent.action == ACTION_SHARE_GROUP
                if (ids != null && names != null && mimes != null && sizes != null) {
                    executor.execute {
                        downloadGroup(ids, names, mimes, sizes, notifId, shareAfter)
                    }
                }
            }

            ACTION_REMOTE_SHUTDOWN -> {
                executor.execute {
                    val res = RustBridge.nativeStopRemoteServer(applicationContext)
                    if (res.startsWith("OK")) {
                        getSystemService(NotificationManager::class.java)
                            ?.cancel(PlatformBridge.REMOTE_SHUTDOWN_NOTIFICATION_ID)
                    } else {
                        Handler(Looper.getMainLooper()).post {
                            Toast.makeText(
                                applicationContext,
                                "Remote stop failed: ${res.removePrefix("ERR:")}",
                                Toast.LENGTH_SHORT
                            ).show()
                        }
                    }
                }
            }

            ACTION_NOTIFICATION_DISMISSED -> {
                executor.execute {
                    RustBridge.nativeOnNotificationDismissed(applicationContext)
                }
            }

            else -> triggerPoll(force = intent?.action == ACTION_POLL)
        }
        return START_STICKY
    }

    private fun triggerPoll(force: Boolean) {
        val appCtx = applicationContext
        executor.execute {
            RustBridge.nativePollRemoteShares(appCtx, force)
        }
    }

    private fun downloadSingle(
        shareId: String,
        rawName: String,
        mime: String,
        notifId: Int,
        shareAfter: Boolean
    ) {
        val safeName = UriHelper.sanitizeSingleComponent(rawName)
        val nm = getSystemService(NotificationManager::class.java) ?: return

        val progressNotif = Notification.Builder(this, PlatformBridge.CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle(if (shareAfter) "Downloading $safeName for sharing" else "Downloading $safeName")
            .setOngoing(true)
            .setProgress(0, 0, true)
            .build()
        nm.notify(notifId, progressNotif)

        val uri = fetchVerifiedToMediaStoreDownloads(shareId, safeName, mime)
        if (uri == null) {
            val fail = Notification.Builder(this, PlatformBridge.CHANNEL_ID)
                .setSmallIcon(android.R.drawable.stat_notify_error)
                .setContentTitle(if (shareAfter) "Share failed" else "Download failed")
                .setContentText("Failed to download or verify $safeName")
                .setAutoCancel(true)
                .build()
            nm.notify(notifId, fail)
            return
        }

        if (!shareAfter) {
            val viewIntent = Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(uri, mime)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            val pi = PendingIntent.getActivity(
                this,
                notifId,
                viewIntent,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
            )
            val done = Notification.Builder(this, PlatformBridge.CHANNEL_ID)
                .setSmallIcon(android.R.drawable.stat_sys_download_done)
                .setContentTitle("Download complete (SHA-256 verified)")
                .setContentText("$safeName saved to Downloads")
                .setContentIntent(pi)
                .setAutoCancel(true)
                .build()
            nm.notify(notifId, done)
        } else {
            val send = Intent(Intent.ACTION_SEND).apply {
                type = mime
                putExtra(Intent.EXTRA_STREAM, uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            val chooser = Intent.createChooser(send, "Share $safeName via").apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
            }
            val pi = PendingIntent.getActivity(
                this,
                notifId + 3,
                chooser,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
            )
            val ready = Notification.Builder(this, PlatformBridge.CHANNEL_ID)
                .setSmallIcon(android.R.drawable.ic_menu_share)
                .setContentTitle("Ready to share $safeName")
                .setContentText("Tap to choose destination app")
                .setContentIntent(pi)
                .setAutoCancel(true)
                .build()
            nm.cancel(notifId)
            nm.notify(notifId + 1, ready)
        }
    }

    private fun downloadGroup(
        ids: Array<String>,
        names: Array<String>,
        mimes: Array<String>,
        sizes: LongArray,
        notifId: Int,
        shareAfter: Boolean
    ) {
        val nm = getSystemService(NotificationManager::class.java) ?: return
        val totalSize = sizes.sum().coerceAtLeast(1L)
        var downloaded = 0L
        val savedUris = ArrayList<Uri>(ids.size)

        for (i in ids.indices) {
            val pct = ((downloaded * 100L) / totalSize).toInt().coerceIn(0, 100)
            val prog = Notification.Builder(this, PlatformBridge.CHANNEL_ID)
                .setSmallIcon(android.R.drawable.stat_sys_download)
                .setContentTitle("Downloading ${ids.size} files…")
                .setContentText("$pct% of ${Formatter.formatShortFileSize(this, totalSize)}")
                .setOngoing(true)
                .setProgress(100, pct, false)
                .build()
            nm.notify(notifId, prog)

            val safeName = UriHelper.sanitizeSingleComponent(names.getOrElse(i) { "file_$i" })
            val mime = mimes.getOrElse(i) { "application/octet-stream" }
            val uri = fetchVerifiedToMediaStoreDownloads(ids[i], safeName, mime)
            if (uri != null) {
                savedUris.add(uri)
                downloaded += sizes.getOrElse(i) { 0L }
            }
        }

        if (savedUris.size != ids.size) {
            val fail = Notification.Builder(this, PlatformBridge.CHANNEL_ID)
                .setSmallIcon(android.R.drawable.stat_notify_error)
                .setContentTitle(if (shareAfter) "Share failed" else "Download incomplete")
                .setContentText("Downloaded ${savedUris.size} of ${ids.size} files")
                .setAutoCancel(true)
                .build()
            nm.notify(notifId, fail)
            return
        }

        if (!shareAfter) {
            val openDl = Intent(DownloadManager.ACTION_VIEW_DOWNLOADS).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            val pi = PendingIntent.getActivity(
                this,
                notifId,
                openDl,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
            )
            val done = Notification.Builder(this, PlatformBridge.CHANNEL_ID)
                .setSmallIcon(android.R.drawable.stat_sys_download_done)
                .setContentTitle("Download complete (SHA-256 verified)")
                .setContentText("${savedUris.size} files saved to Downloads")
                .setContentIntent(pi)
                .setAutoCancel(true)
                .build()
            nm.notify(notifId, done)
        } else {
            val send = Intent(Intent.ACTION_SEND_MULTIPLE).apply {
                type = mimes.firstOrNull() ?: "*/*"
                putParcelableArrayListExtra(Intent.EXTRA_STREAM, savedUris)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            val chooser = Intent.createChooser(send, "Share ${savedUris.size} files via").apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
            }
            val pi = PendingIntent.getActivity(
                this,
                notifId + 3,
                chooser,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
            )
            val ready = Notification.Builder(this, PlatformBridge.CHANNEL_ID)
                .setSmallIcon(android.R.drawable.ic_menu_share)
                .setContentTitle("Ready to share ${savedUris.size} files")
                .setContentText("Tap to choose destination app")
                .setContentIntent(pi)
                .setAutoCancel(true)
                .build()
            nm.cancel(notifId)
            nm.notify(notifId + 1, ready)
        }
    }

    /**
     * Inserts a pending `MediaStore.Downloads` entry (`IS_PENDING = 1`), detaches the write FD to
     * Rust for AEAD-authenticated + SHA-256-verified streaming, and flips `IS_PENDING = 0` ONLY
     * when Rust confirms full cryptographic integrity. Deletes the pending entry on any failure.
     */
    private fun fetchVerifiedToMediaStoreDownloads(
        shareId: String,
        safeName: String,
        mime: String
    ): Uri? {
        var destUri: Uri? = null
        var committed = false
        return try {
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, safeName)
                put(MediaStore.Downloads.MIME_TYPE, mime)
                put(MediaStore.Downloads.IS_PENDING, 1)
            }
            destUri = contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                ?: return null

            val pfd = contentResolver.openFileDescriptor(destUri, "w") ?: return null
            val detachedFd = pfd.detachFd()

            // Ownership of `detachedFd` transfers into Rust `OwnedFd`, which closes it on return.
            val res = RustBridge.nativeDownloadShareToFd(applicationContext, shareId, detachedFd)
            if (!res.startsWith("OK:")) {
                Log.w(TAG, "Rust verified download failed for $shareId: $res")
                return null
            }

            val publishValues = ContentValues().apply {
                put(MediaStore.Downloads.IS_PENDING, 0)
            }
            contentResolver.update(destUri, publishValues, null, null)
            committed = true
            destUri
        } catch (t: Throwable) {
            Log.e(TAG, "Error saving verified download (${t.javaClass.simpleName})")
            null
        } finally {
            if (!committed && destUri != null) {
                runCatching { contentResolver.delete(destUri, null, null) }
            }
        }
    }
}
