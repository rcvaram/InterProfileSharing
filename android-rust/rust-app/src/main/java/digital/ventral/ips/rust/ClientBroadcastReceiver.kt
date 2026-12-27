package digital.ventral.ips.rust

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * Starts `ClientActionService` on boot / package update when permitted by Android background rules.
 */
class ClientBroadcastReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            Intent.ACTION_BOOT_COMPLETED,
            Intent.ACTION_LOCKED_BOOT_COMPLETED,
            Intent.ACTION_DREAMING_STOPPED,
            Intent.ACTION_MY_PACKAGE_REPLACED,
            Intent.ACTION_MY_PACKAGE_UNSUSPENDED -> {
                runCatching {
                    context.startService(Intent(context, ClientActionService::class.java))
                }
            }
        }
    }
}
