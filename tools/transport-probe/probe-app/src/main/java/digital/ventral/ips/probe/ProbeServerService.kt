package digital.ventral.ips.probe

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.os.IBinder
import android.util.Log
import java.io.BufferedReader
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.nio.charset.StandardCharsets
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Foreground diagnostic listener for M2 GrapheneOS cross-profile transport experiments.
 * Implements a bounded ping/pong probe protocol only — zero file or text sharing.
 */
class ProbeServerService : Service() {

    companion object {
        const val TAG = "IpsProbeServer"
        const val CHANNEL_ID = "ips_probe_channel"
        const val NOTIFICATION_ID = 4101

        const val ACTION_START = "digital.ventral.ips.probe.START_SERVER"
        const val ACTION_STOP = "digital.ventral.ips.probe.STOP_SERVER"
        const val EXTRA_ENABLE_LAN = "enable_lan"

        const val PORT_LOOPBACK_V4 = 2419
        const val PORT_LOOPBACK_V6 = 2420
        const val PORT_LAN_V4 = 2421
        const val UNIX_ABSTRACT_NAME = "digital.ventral.ips.probe.unix"

        private const val IO_TIMEOUT_MS = 2_000
        private const val MAX_LINE_LEN = 256

        @Volatile
        var isRunning: Boolean = false
            private set

        @Volatile
        var activeListenersSummary: String = "Stopped"
            private set
    }

    private val running = AtomicBoolean(false)
    private val serverSockets = CopyOnWriteArrayList<ServerSocket>()
    @Volatile
    private var localServerSocket: LocalServerSocket? = null
    private var executor: ExecutorService? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        ensureChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            shutdownListeners()
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
            return START_NOT_STICKY
        }

        val enableLan = intent?.getBooleanExtra(EXTRA_ENABLE_LAN, false) ?: false
        startForeground(NOTIFICATION_ID, buildNotification("Starting probe listeners..."))

        shutdownListeners()
        running.set(true)
        isRunning = true
        executor = Executors.newCachedThreadPool()

        val statuses = CopyOnWriteArrayList<String>()
        executor?.execute {
            statuses.add(startTcpListener("lo-v4", InetAddress.getByName("127.0.0.1"), PORT_LOOPBACK_V4))
            statuses.add(startTcpListener("lo-v6", InetAddress.getByName("::1"), PORT_LOOPBACK_V6))
            if (enableLan) {
                val lanIp = ProbeEnvironment.findPrimaryLanIpv4()
                if (lanIp != null) {
                    statuses.add(startTcpListener("lan-v4", InetAddress.getByName(lanIp), PORT_LAN_V4))
                } else {
                    statuses.add("lan-v4: SKIPPED (no non-loopback IPv4)")
                }
            } else {
                statuses.add("lan-v4: DISABLED")
            }
            statuses.add(startUnixListener())

            val summary = "user=${ProbeEnvironment.currentUserId()} | " + statuses.joinToString("; ")
            activeListenersSummary = summary
            Log.i(TAG, "PROBE_SERVER_READY $summary")
            updateNotification(summary)
        }

        return START_STICKY
    }

    override fun onDestroy() {
        shutdownListeners()
        isRunning = false
        activeListenersSummary = "Stopped"
        super.onDestroy()
    }

    private fun startTcpListener(label: String, addr: InetAddress, port: Int): String {
        return try {
            val server = ServerSocket()
            server.reuseAddress = true
            server.bind(InetSocketAddress(addr, port))
            serverSockets.add(server)
            val bound = "${addr.hostAddress}:$port"
            executor?.execute { acceptTcpLoop(label, bound, server) }
            "$label=$bound OK"
        } catch (t: Throwable) {
            val err = ProbeEnvironment.formatThrowable(t)
            Log.w(TAG, "Listener $label bind failed: $err")
            "$label=ERR($err)"
        }
    }

    private fun acceptTcpLoop(label: String, bound: String, server: ServerSocket) {
        while (running.get() && !server.isClosed) {
            try {
                val client = server.accept()
                executor?.execute { handleTcpClient(label, bound, client) }
            } catch (t: Throwable) {
                if (running.get()) {
                    Log.w(TAG, "Accept error on $label: ${ProbeEnvironment.formatThrowable(t)}")
                }
                break
            }
        }
    }

    private fun handleTcpClient(label: String, bound: String, client: Socket) {
        client.use { s ->
            try {
                s.soTimeout = IO_TIMEOUT_MS
                val reader = BufferedReader(InputStreamReader(s.getInputStream(), StandardCharsets.UTF_8))
                val line = readBoundedLine(reader) ?: return
                val nonce = line.removePrefix("IPS_PROBE_PING ").trim().take(64)
                val remote = s.remoteSocketAddress?.toString() ?: "unknown"
                val reply = "IPS_PROBE_PONG user=${ProbeEnvironment.currentUserId()} label=$label local=$bound remote=$remote nonce=$nonce\n"
                val writer = OutputStreamWriter(s.getOutputStream(), StandardCharsets.UTF_8)
                writer.write(reply)
                writer.flush()
                Log.i(TAG, "Handled $label ping from $remote nonce=$nonce")
            } catch (t: Throwable) {
                Log.w(TAG, "Client error on $label: ${ProbeEnvironment.formatThrowable(t)}")
            }
        }
    }

    private fun startUnixListener(): String {
        return try {
            val server = LocalServerSocket(UNIX_ABSTRACT_NAME)
            localServerSocket = server
            executor?.execute { acceptUnixLoop(server) }
            "unix=@$UNIX_ABSTRACT_NAME OK"
        } catch (t: Throwable) {
            val err = ProbeEnvironment.formatThrowable(t)
            Log.w(TAG, "Unix listener bind failed: $err")
            "unix=ERR($err)"
        }
    }

    private fun acceptUnixLoop(server: LocalServerSocket) {
        while (running.get()) {
            try {
                val client = server.accept()
                executor?.execute { handleUnixClient(client) }
            } catch (t: Throwable) {
                if (running.get()) {
                    Log.w(TAG, "Unix accept error: ${ProbeEnvironment.formatThrowable(t)}")
                }
                break
            }
        }
    }

    private fun handleUnixClient(client: LocalSocket) {
        client.use { s ->
            try {
                s.soTimeout = IO_TIMEOUT_MS
                val peerCred = runCatching {
                    val c = s.peerCredentials
                    "peerUid=${c.uid}/peerPid=${c.pid}"
                }.getOrElse { "peerCred=unavailable" }
                val reader = BufferedReader(InputStreamReader(s.inputStream, StandardCharsets.UTF_8))
                val line = readBoundedLine(reader) ?: return
                val nonce = line.removePrefix("IPS_PROBE_PING ").trim().take(64)
                val reply = "IPS_PROBE_PONG user=${ProbeEnvironment.currentUserId()} label=unix $peerCred nonce=$nonce\n"
                val writer = OutputStreamWriter(s.outputStream, StandardCharsets.UTF_8)
                writer.write(reply)
                writer.flush()
                Log.i(TAG, "Handled unix ping $peerCred nonce=$nonce")
            } catch (t: Throwable) {
                Log.w(TAG, "Unix client error: ${ProbeEnvironment.formatThrowable(t)}")
            }
        }
    }

    private fun readBoundedLine(reader: BufferedReader): String? {
        val sb = StringBuilder()
        while (sb.length < MAX_LINE_LEN) {
            val ch = reader.read()
            if (ch == -1) return if (sb.isEmpty()) null else sb.toString()
            if (ch == '\n'.code) return sb.toString()
            if (ch != '\r'.code) sb.append(ch.toChar())
        }
        return sb.toString()
    }

    private fun shutdownListeners() {
        running.set(false)
        for (s in serverSockets) {
            runCatching { s.close() }
        }
        serverSockets.clear()
        runCatching { localServerSocket?.close() }
        localServerSocket = null
        executor?.shutdownNow()
        executor = null
    }

    private fun ensureChannel() {
        val nm = getSystemService(NotificationManager::class.java)
        val channel = NotificationChannel(
            CHANNEL_ID,
            "IPS Transport Probe",
            NotificationManager.IMPORTANCE_LOW
        )
        nm.createNotificationChannel(channel)
    }

    private fun updateNotification(text: String) {
        val nm = getSystemService(NotificationManager::class.java)
        nm.notify(NOTIFICATION_ID, buildNotification(text))
    }

    private fun buildNotification(text: String): Notification {
        val stopIntent = Intent(this, ProbeServerService::class.java).apply {
            action = ACTION_STOP
        }
        val stopPending = PendingIntent.getService(
            this,
            1,
            stopIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        return Notification.Builder(this, CHANNEL_ID)
            .setContentTitle("IPS Transport Probe Server (User ${ProbeEnvironment.currentUserId()})")
            .setContentText(text)
            .setStyle(Notification.BigTextStyle().bigText(text))
            .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .setOngoing(true)
            .addAction(
                Notification.Action.Builder(
                    null,
                    "Stop Probe Server",
                    stopPending
                ).build()
            )
            .build()
    }
}
