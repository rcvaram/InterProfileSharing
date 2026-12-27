package digital.ventral.ips.rust

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.text.format.Formatter
import android.util.Log
import android.widget.Toast
import org.json.JSONArray
import org.json.JSONObject
import java.lang.ref.WeakReference
import java.net.Socket

/**
 * Thin Android OS adapter invoked by Rust's `AndroidPlatformCallbacks`.
 * Contains zero business/crypto/protocol logic — only bridges Android system services.
 */
object PlatformBridge {
    private const val TAG = "IpsPlatformBridge"
    const val CHANNEL_ID = "ips_rust_sharing_channel"
    const val REMOTE_SHUTDOWN_NOTIFICATION_ID = 1001
    const val INTERRUPTED_NOTIFICATION_ID = 1002

    @Volatile
    private var activeActivityRef: WeakReference<MainActivity>? = null

    fun attachActivity(activity: MainActivity) {
        activeActivityRef = WeakReference(activity)
    }

    fun detachActivity(activity: MainActivity) {
        if (activeActivityRef?.get() === activity) {
            activeActivityRef = null
        }
    }

    fun ensureNotificationChannel(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        val ch = NotificationChannel(
            CHANNEL_ID,
            "Inter Profile Sharing",
            NotificationManager.IMPORTANCE_LOW
        ).apply {
            description = "Cross-profile sharing status and incoming items"
            setShowBadge(true)
        }
        nm.createNotificationChannel(ch)
    }

    @JvmStatic
    fun queryTransportStatusJson(context: Context): String {
        val hasInternet = context.checkSelfPermission(Manifest.permission.INTERNET) ==
            PackageManager.PERMISSION_GRANTED
        val hasNotif = context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED
        val hasCrossUsers = context.checkSelfPermission("android.permission.INTERACT_ACROSS_USERS") ==
            PackageManager.PERMISSION_GRANTED
        val socketOk = runCatching { Socket().use { true } }.getOrDefault(false)

        val obj = JSONObject()
        obj.put("package_name", context.packageName)
        obj.put("user_id", Process.myUid() / 100_000)
        obj.put("sdk_int", Build.VERSION.SDK_INT)
        obj.put("has_internet_permission", hasInternet)
        obj.put("socket_probe_ok", socketOk)
        obj.put("has_notifications_permission", hasNotif)
        obj.put("has_interact_across_users", hasCrossUsers)
        return obj.toString()
    }

    @JvmStatic
    fun loadMasterKey(context: Context): ByteArray? = KeystoreStorage.loadMasterKey(context)

    @JvmStatic
    fun storeMasterKey(context: Context, key: ByteArray): Boolean =
        KeystoreStorage.storeMasterKey(context, key)

    @JvmStatic
    fun openUriReadFd(context: Context, uriStr: String): Int {
        return try {
            UriHelper.openDetachedReadFd(context, uriStr)
        } catch (t: Throwable) {
            Log.e(TAG, "openUriReadFd failed (${t.javaClass.simpleName})")
            -1
        }
    }

    @JvmStatic
    fun requestPickFiles(context: Context) {
        val act = activeActivityRef?.get()
        if (act != null) {
            act.runOnUiThread { act.launchFilePicker() }
        } else {
            val intent = Intent(context, MainActivity::class.java).apply {
                action = MainActivity.ACTION_SHORTCUT_SHARE_FILE
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            context.startActivity(intent)
        }
    }

    @JvmStatic
    fun requestShareClipboard(context: Context) {
        val act = activeActivityRef?.get()
        if (act != null) {
            act.runOnUiThread { act.shareCurrentClipboard() }
        } else {
            val intent = Intent(context, MainActivity::class.java).apply {
                action = MainActivity.ACTION_SHORTCUT_SHARE_CLIPBOARD
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            context.startActivity(intent)
        }
    }

    @JvmStatic
    fun copyTextToClipboard(context: Context, label: String, text: String) {
        Handler(Looper.getMainLooper()).post {
            val cm = context.getSystemService(ClipboardManager::class.java)
            cm?.setPrimaryClip(ClipData.newPlainText(label, text))
            Toast.makeText(context, "Copied to clipboard", Toast.LENGTH_SHORT).show()
        }
    }

    @JvmStatic
    fun ensureForegroundServerService(context: Context, summary: String) {
        val svc = Intent(context, ServerForegroundService::class.java).apply {
            action = ServerForegroundService.ACTION_UPDATE_SUMMARY
            putExtra(ServerForegroundService.EXTRA_SUMMARY, summary)
        }
        runCatching {
            context.startForegroundService(svc)
        }.onFailure {
            Log.e(TAG, "Failed starting ServerForegroundService", it)
        }
    }

    @JvmStatic
    fun stopForegroundServerService(context: Context) {
        UriHelper.clearStaging(context)
        val svc = Intent(context, ServerForegroundService::class.java).apply {
            action = ServerForegroundService.ACTION_STOP_SERVICE_ONLY
        }
        runCatching { context.startService(svc) }
    }

    @JvmStatic
    fun clearActiveNotifications(context: Context) {
        context.getSystemService(NotificationManager::class.java)?.cancelAll()
    }

    @JvmStatic
    fun hasActiveNotifications(context: Context): Boolean {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return false
        return nm.activeNotifications.any { it.id != INTERRUPTED_NOTIFICATION_ID }
    }

    @JvmStatic
    fun postNotificationsJson(context: Context, jsonStr: String) {
        if (context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        ensureNotificationChannel(context)
        val nm = context.getSystemService(NotificationManager::class.java) ?: return

        try {
            val arr = JSONArray(jsonStr)
            for (i in 0 until arr.length()) {
                val item = arr.getJSONObject(i)
                when (item.getString("kind")) {
                    "interruption_warning" -> postInterruptionWarning(context, nm)
                    "remote_shutdown_prompt" -> postRemoteShutdownPrompt(context, nm)
                    "shared_text" -> postSharedTextNotification(context, nm, item)
                    "shared_file" -> postSharedFileNotification(context, nm, item)
                    "shared_file_group" -> postSharedFileGroupNotification(context, nm, item)
                }
            }
        } catch (t: Throwable) {
            Log.e(TAG, "Failed posting notifications from Rust plan", t)
        }
    }

    private fun postInterruptionWarning(context: Context, nm: NotificationManager) {
        val notif = Notification.Builder(context, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_notify_error)
            .setContentTitle("Inter Profile Sharing")
            .setContentText("Sharing was interrupted. Ensure 'Allow running in background' is enabled for the sending profile.")
            .setStyle(Notification.BigTextStyle().bigText(
                "Sharing was interrupted. Ensure 'Allow running in background' is enabled for the sending GrapheneOS profile."
            ))
            .setAutoCancel(true)
            .build()
        nm.notify(INTERRUPTED_NOTIFICATION_ID, notif)
    }

    private fun postRemoteShutdownPrompt(context: Context, nm: NotificationManager) {
        val stopIntent = Intent(context, ClientActionService::class.java).apply {
            action = ClientActionService.ACTION_REMOTE_SHUTDOWN
        }
        val pi = PendingIntent.getService(
            context,
            REMOTE_SHUTDOWN_NOTIFICATION_ID,
            stopIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        val notif = Notification.Builder(context, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_menu_share)
            .setContentTitle("Inter Profile Sharing")
            .setContentText("Sharing is still active in another profile")
            .addAction(Notification.Action.Builder(null, "Stop Sharing", pi).build())
            .build()
        nm.notify(REMOTE_SHUTDOWN_NOTIFICATION_ID, notif)
    }

    private fun postSharedTextNotification(context: Context, nm: NotificationManager, obj: JSONObject) {
        val shareId = obj.getString("share_id")
        val text = obj.getString("text")
        val hide = obj.optBoolean("hide_in_notification", false)
        val display = if (hide) "(hidden for privacy)" else text
        val notifId = ("text:$shareId").hashCode()

        val copyIntent = Intent(context, ClientActionService::class.java).apply {
            action = ClientActionService.ACTION_COPY_TEXT
            putExtra(ClientActionService.EXTRA_TEXT, text)
        }
        val copyPi = PendingIntent.getService(
            context,
            notifId,
            copyIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )

        val shareIntent = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_TEXT, text)
        }
        val chooser = Intent.createChooser(shareIntent, "Share text via").apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        }
        val sharePi = PendingIntent.getActivity(
            context,
            notifId + 1,
            chooser,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )

        val notif = Notification.Builder(context, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_menu_share)
            .setContentTitle("New shared text")
            .setContentText(display)
            .setStyle(Notification.BigTextStyle().bigText(display))
            .setDeleteIntent(buildDeleteIntent(context, notifId + 2))
            .addAction(Notification.Action.Builder(null, "Copy to Clipboard", copyPi).build())
            .addAction(Notification.Action.Builder(null, "Share via…", sharePi).build())
            .build()
        nm.notify(notifId, notif)
    }

    private fun postSharedFileNotification(context: Context, nm: NotificationManager, obj: JSONObject) {
        val shareId = obj.getString("share_id")
        val name = obj.getString("display_name")
        val mime = obj.optString("mime_type", "application/octet-stream")
        val sizeStr = if (!obj.isNull("size_bytes")) {
            Formatter.formatShortFileSize(context, obj.getLong("size_bytes"))
        } else {
            "unknown size"
        }
        val notifId = ("file:$shareId").hashCode()

        val dlIntent = Intent(context, ClientActionService::class.java).apply {
            action = ClientActionService.ACTION_DOWNLOAD_SINGLE
            putExtra(ClientActionService.EXTRA_SHARE_ID, shareId)
            putExtra(ClientActionService.EXTRA_FILE_NAME, name)
            putExtra(ClientActionService.EXTRA_FILE_MIME, mime)
            putExtra(ClientActionService.EXTRA_NOTIFICATION_ID, notifId)
        }
        val dlPi = PendingIntent.getService(
            context,
            notifId,
            dlIntent,
            PendingIntent.FLAG_ONE_SHOT or PendingIntent.FLAG_IMMUTABLE
        )

        val shIntent = Intent(context, ClientActionService::class.java).apply {
            action = ClientActionService.ACTION_SHARE_SINGLE
            putExtra(ClientActionService.EXTRA_SHARE_ID, shareId)
            putExtra(ClientActionService.EXTRA_FILE_NAME, name)
            putExtra(ClientActionService.EXTRA_FILE_MIME, mime)
            putExtra(ClientActionService.EXTRA_NOTIFICATION_ID, notifId)
        }
        val shPi = PendingIntent.getService(
            context,
            notifId + 1,
            shIntent,
            PendingIntent.FLAG_ONE_SHOT or PendingIntent.FLAG_IMMUTABLE
        )

        val notif = Notification.Builder(context, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_menu_share)
            .setContentTitle("New shared file")
            .setContentText("$name ($sizeStr)")
            .setDeleteIntent(buildDeleteIntent(context, notifId + 2))
            .addAction(Notification.Action.Builder(null, "Add to Downloads", dlPi).build())
            .addAction(Notification.Action.Builder(null, "Download & Share…", shPi).build())
            .build()
        nm.notify(notifId, notif)
    }

    private fun postSharedFileGroupNotification(
        context: Context,
        nm: NotificationManager,
        obj: JSONObject
    ) {
        val mime = obj.getString("mime_type")
        val filesArr = obj.getJSONArray("files")
        val totalSize = obj.optLong("total_size_bytes", 0L)
        val count = filesArr.length()
        val ids = Array(count) { filesArr.getJSONObject(it).getString("share_id") }
        val names = Array(count) { filesArr.getJSONObject(it).getString("display_name") }
        val mimes = Array(count) { filesArr.getJSONObject(it).getString("mime_type") }
        val sizes = LongArray(count) { filesArr.getJSONObject(it).optLong("size_bytes", 0L) }

        val notifId = ("group:${ids.joinToString(",")}").hashCode()
        val sizeStr = Formatter.formatShortFileSize(context, totalSize)

        val dlIntent = Intent(context, ClientActionService::class.java).apply {
            action = ClientActionService.ACTION_DOWNLOAD_GROUP
            putExtra(ClientActionService.EXTRA_SHARE_IDS, ids)
            putExtra(ClientActionService.EXTRA_FILE_NAMES, names)
            putExtra(ClientActionService.EXTRA_FILE_MIMES, mimes)
            putExtra(ClientActionService.EXTRA_FILE_SIZES, sizes)
            putExtra(ClientActionService.EXTRA_NOTIFICATION_ID, notifId)
        }
        val dlPi = PendingIntent.getService(
            context,
            notifId,
            dlIntent,
            PendingIntent.FLAG_ONE_SHOT or PendingIntent.FLAG_IMMUTABLE
        )

        val shIntent = Intent(context, ClientActionService::class.java).apply {
            action = ClientActionService.ACTION_SHARE_GROUP
            putExtra(ClientActionService.EXTRA_SHARE_IDS, ids)
            putExtra(ClientActionService.EXTRA_FILE_NAMES, names)
            putExtra(ClientActionService.EXTRA_FILE_MIMES, mimes)
            putExtra(ClientActionService.EXTRA_FILE_SIZES, sizes)
            putExtra(ClientActionService.EXTRA_NOTIFICATION_ID, notifId)
        }
        val shPi = PendingIntent.getService(
            context,
            notifId + 1,
            shIntent,
            PendingIntent.FLAG_ONE_SHOT or PendingIntent.FLAG_IMMUTABLE
        )

        val notif = Notification.Builder(context, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_menu_share)
            .setContentTitle("New shared $mime files")
            .setContentText("$count files ($sizeStr)")
            .setDeleteIntent(buildDeleteIntent(context, notifId + 2))
            .addAction(Notification.Action.Builder(null, "Add all to Downloads", dlPi).build())
            .addAction(Notification.Action.Builder(null, "Download & Share all…", shPi).build())
            .build()
        nm.notify(notifId, notif)
    }

    private fun buildDeleteIntent(context: Context, reqCode: Int): PendingIntent {
        val del = Intent(context, ClientActionService::class.java).apply {
            action = ClientActionService.ACTION_NOTIFICATION_DISMISSED
        }
        return PendingIntent.getService(
            context,
            reqCode,
            del,
            PendingIntent.FLAG_IMMUTABLE
        )
    }
}
