package io.github.primusfixer.yashik.mail

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** После перезапуска телефона и обновления «Ящика» служба мгновенных уведомлений запускается снова. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED && intent.action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        val dir = Background.dataDir(context) ?: return
        if (Background.mode(context) == "instant") Background.start(context, dir)
    }
}
