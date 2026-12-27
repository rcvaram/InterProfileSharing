package digital.ventral.ips.probe

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log
import java.io.File
import java.util.concurrent.Executors

/**
 * Diagnostic-only BroadcastReceiver enabling deterministic headless ADB execution
 * across foreground and background GrapheneOS user profiles.
 */
class ProbeCommandReceiver : BroadcastReceiver() {
    companion object {
        const val TAG = "IpsProbeCmd"
        const val EXTRA_CMD = "cmd"
        const val EXTRA_TARGET_USER = "target_user"
        const val EXTRA_ENABLE_LAN = "enable_lan"
        const val EXTRA_LAN_IP = "lan_ip"
    }

    override fun onReceive(context: Context, intent: Intent) {
        val cmd = intent.getStringExtra(EXTRA_CMD) ?: "env"
        val pending = goAsync()
        val appCtx = context.applicationContext
        val exec = Executors.newSingleThreadExecutor()
        exec.execute {
            try {
                when (cmd) {
                    "start_server" -> {
                        val enableLan = intent.getBooleanExtra(EXTRA_ENABLE_LAN, false)
                        val svc = Intent(appCtx, ProbeServerService::class.java).apply {
                            action = ProbeServerService.ACTION_START
                            putExtra(ProbeServerService.EXTRA_ENABLE_LAN, enableLan)
                        }
                        appCtx.startForegroundService(svc)
                        Log.i(TAG, "Started ProbeServerService user=${ProbeEnvironment.currentUserId()} enableLan=$enableLan")
                    }
                    "stop_server" -> {
                        val svc = Intent(appCtx, ProbeServerService::class.java).apply {
                            action = ProbeServerService.ACTION_STOP
                        }
                        appCtx.startService(svc)
                        Log.i(TAG, "Stopped ProbeServerService user=${ProbeEnvironment.currentUserId()}")
                    }
                    "run_probe" -> {
                        val target = intent.getIntExtra(
                            EXTRA_TARGET_USER,
                            if (ProbeEnvironment.currentUserId() == 0) 10 else 0
                        )
                        val lanIp = intent.getStringExtra(EXTRA_LAN_IP)
                        val report = ProbeClient.runAll(appCtx, target, lanIp)
                        val compact = report.toString()
                        val pretty = report.toString(2)
                        runCatching {
                            File(appCtx.filesDir, "last_probe_report.json").writeText(pretty)
                        }
                        Log.i(TAG, "PROBE_REPORT_COMPACT $compact")
                    }
                    "env" -> {
                        val env = ProbeEnvironment.collect(appCtx)
                        Log.i(TAG, "PROBE_ENV_COMPACT ${env}")
                    }
                    else -> Log.w(TAG, "Unknown cmd: $cmd")
                }
            } catch (t: Throwable) {
                Log.e(TAG, "Command '$cmd' failed: ${ProbeEnvironment.formatThrowable(t)}")
            } finally {
                pending.finish()
                exec.shutdown()
            }
        }
    }
}
