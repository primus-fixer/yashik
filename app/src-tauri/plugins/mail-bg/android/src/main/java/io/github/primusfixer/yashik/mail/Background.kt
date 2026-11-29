package io.github.primusfixer.yashik.mail

import android.app.job.JobInfo
import android.app.job.JobScheduler
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.util.Log
import androidx.core.content.ContextCompat

/**
 * Режимы проверки почты в фоне:
 * - open — только пока «Ящик» открыт: ничего не запланировано;
 * - every15 — раз в 15 минут (JobScheduler переживает и перезапуск телефона);
 * - instant — служба с IMAP IDLE (значок в шторке требует Android) и проверка раз в 15 минут как запас.
 *
 * Режим и папка базы хранятся и здесь: службе после перезапуска телефона их больше не у кого узнать.
 */
object Background {
    private const val PREFS = "yashik_mail"
    private const val JOB_ID = 4711
    const val TAG = "YashikMail"

    fun apply(context: Context, mode: String, dataDir: String) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
            .putString("mode", mode)
            .putString("dataDir", dataDir)
            .apply()
        val jobs = context.getSystemService(JobScheduler::class.java)
        if (mode == "every15" || mode == "instant") schedule(context, jobs) else jobs.cancel(JOB_ID)
        if (mode == "instant") start(context, dataDir) else context.stopService(Intent(context, MailService::class.java))
    }

    fun mode(context: Context): String =
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString("mode", "open") ?: "open"

    fun dataDir(context: Context): String? =
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString("dataDir", null)

    private fun schedule(context: Context, jobs: JobScheduler) {
        if (jobs.getPendingJob(JOB_ID) != null) return
        val job = JobInfo.Builder(JOB_ID, ComponentName(context, MailJobService::class.java))
            .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
            .setPeriodic(15 * 60 * 1000L)
            .setPersisted(true)
            .build()
        jobs.schedule(job)
    }

    /** Запустить службу. Android может не дать (приложение не на экране) — тогда при следующем запуске «Ящика». */
    fun start(context: Context, dataDir: String) {
        try {
            ContextCompat.startForegroundService(context, Intent(context, MailService::class.java).putExtra("dataDir", dataDir))
        } catch (e: Exception) {
            Log.w(TAG, "служба не запустилась: $e")
        }
    }
}
