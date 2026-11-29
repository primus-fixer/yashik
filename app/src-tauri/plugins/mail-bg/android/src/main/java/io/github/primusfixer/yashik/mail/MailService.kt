package io.github.primusfixer.yashik.mail

import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log

/**
 * Мгновенные уведомления: служба держит связь с почтой (IMAP IDLE в Rust) и показывает уведомление, как
 * только сервер сообщит о новом письме. Работает в процессе «:mail», пока её не выключат в настройках.
 */
class MailService : Service() {
    @Volatile
    private var running = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        Notifier.channels(this)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val notification = Notifier.service(this)
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(Notifier.SERVICE_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(Notifier.SERVICE_ID, notification)
        }
        val dir = intent?.getStringExtra("dataDir") ?: Background.dataDir(this)
        if (dir == null) {
            stopSelf()
            return START_NOT_STICKY
        }
        if (running) {
            // Приложение запустили снова: ящики могли поменяться — наблюдатели заводятся заново.
            try { Native.stop() } catch (e: Throwable) { Log.w(Background.TAG, "остановка: $e") }
            return START_STICKY
        }
        running = true
        Thread({
            while (running) {
                val json = try {
                    Native.waitForMail(applicationContext, dir, 600)
                } catch (e: Throwable) {
                    Log.w(Background.TAG, "ожидание писем: $e")
                    try { Thread.sleep(60_000) } catch (ie: InterruptedException) { Thread.currentThread().interrupt() }
                    ""
                }
                if (running) Notifier.mail(applicationContext, json)
            }
        }, "yashik-mail").start()
        return START_STICKY
    }

    override fun onDestroy() {
        running = false
        try { Native.stop() } catch (e: Throwable) { Log.w(Background.TAG, "остановка: $e") }
        super.onDestroy()
    }
}
