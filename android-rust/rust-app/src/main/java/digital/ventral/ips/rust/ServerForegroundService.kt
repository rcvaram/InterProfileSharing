package digital.ventral.ips.rust

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.os.IBinder

/**
 * Keeps the process alive as a `dataSync` ForegroundService while Rust's loopback
 * `ShareServer` is actively serving items to other GrapheneOS profiles.
 */
class ServerForegroundService : Service() {
    companion object {
        const val NOTIFICATION_ID = 1
        const val ACTION_UPDATE_SUMMARY = "digital.ventral.ips.rust.UPDATE_SUMMARY"
        const val ACTION_USER_STOP = "digital.ventral.ips.rust.USER_STOP_SERVER"
        const val ACTION_STOP_SERVICE_ONLY = "digital.ventral.ips.rust.STOP_SERVICE_ONLY"
        const val EXTRA_SUMMARY = "summary"
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        PlatformBridge.ensureNotificationChannel(this)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP_SERVICE_ONLY -> {
                stopForeground(STOP_FOREGROUND_REMOVE)
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_USER_STOP -> {
                Thread {
                    RustBridge.nativeStopLocalServer(applicationContext)
                }.start()
                stopForeground(STOP_FOREGROUND_REMOVE)
                stopSelf()
                return START_NOT_STICKY
            }
        }

        val summary = intent?.getStringExtra(EXTRA_SUMMARY) ?: "Sharing active"
        val notif = buildServerNotification(summary)
        startForeground(NOTIFICATION_ID, notif)
        getSystemService(NotificationManager::class.java)?.notify(NOTIFICATION_ID, notif)
        return START_STICKY
    }

    override fun onDestroy() {
        if (RustBridge.nativeIsServerRunning(applicationContext)) {
            RustBridge.nativeStopLocalServer(applicationContext)
        }
        UriHelper.clearStaging(applicationContext)
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }

    private fun buildServerNotification(summary: String): Notification {
        val stopIntent = Intent(this, ServerForegroundService::class.java).apply {
            action = ACTION_USER_STOP
        }
        val stopPi = PendingIntent.getService(
            this,
            0,
            stopIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )

        val openAppIntent = Intent(this, MainActivity::class.java)
        val openPi = PendingIntent.getActivity(
            this,
            1,
            openAppIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )

        return Notification.Builder(this, PlatformBridge.CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_menu_share)
            .setContentTitle("Inter Profile Sharing")
            .setContentText(summary)
            .setStyle(Notification.BigTextStyle().bigText(summary))
            .setContentIntent(openPi)
            .setOngoing(true)
            .setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE)
            .addAction(Notification.Action.Builder(null, "Stop Sharing", stopPi).build())
            .build()
    }
}
