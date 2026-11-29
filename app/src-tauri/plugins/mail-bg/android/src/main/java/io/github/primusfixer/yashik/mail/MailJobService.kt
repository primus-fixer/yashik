package io.github.primusfixer.yashik.mail

import android.app.job.JobParameters
import android.app.job.JobService
import android.util.Log

/** Проверка «Входящих» раз в 15 минут — в процессе «:mail»; новые письма — уведомлением. */
class MailJobService : JobService() {
    override fun onStartJob(params: JobParameters): Boolean {
        val dir = Background.dataDir(this) ?: return false
        Notifier.channels(this)
        Thread({
            try {
                Notifier.mail(applicationContext, Native.checkOnce(applicationContext, dir))
            } catch (e: Throwable) {
                Log.w(Background.TAG, "проверка почты: $e")
            }
            jobFinished(params, false)
        }, "yashik-mail-check").start()
        return true
    }

    // Android прервал проверку (пропала сеть) — повторить позже.
    override fun onStopJob(params: JobParameters): Boolean = true
}
