package io.github.primusfixer.yashik.mail

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import org.json.JSONObject

/** Уведомления: о новых письмах и тихое — о самой службе (без него Android службу не держит). */
object Notifier {
    private const val CHANNEL_MAIL = "yashik_mail"
    private const val CHANNEL_SERVICE = "yashik_service"
    const val SERVICE_ID = 4712
    private const val MAIL_ID = 4713

    fun channels(context: Context) {
        if (Build.VERSION.SDK_INT < 26) return
        val manager = context.getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(CHANNEL_MAIL, "Новые письма", NotificationManager.IMPORTANCE_DEFAULT))
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_SERVICE, "Проверка почты в фоне", NotificationManager.IMPORTANCE_MIN).apply {
                description = "Пока включены мгновенные уведомления. Этот значок можно скрыть в настройках Android."
                setShowBadge(false)
            },
        )
    }

    private fun name(context: Context): String = context.applicationInfo.loadLabel(context.packageManager).toString()

    /** Нажатие на уведомление открывает «Ящик». */
    private fun open(context: Context): PendingIntent? {
        val intent = context.packageManager.getLaunchIntentForPackage(context.packageName) ?: return null
        intent.flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
        return PendingIntent.getActivity(context, 0, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    }

    fun service(context: Context): Notification =
        NotificationCompat.Builder(context, CHANNEL_SERVICE)
            .setSmallIcon(R.drawable.yashik_mail_notify)
            .setContentTitle("${name(context)} ждёт новые письма")
            .setContentText("Уведомление о письме придёт сразу")
            .setPriority(NotificationCompat.PRIORITY_MIN)
            .setOngoing(true)
            .setShowWhen(false)
            .setContentIntent(open(context))
            .build()

    /** Новые письма: `json` — {"title", "body"} от Rust; пустая строка — сообщать нечего. */
    fun mail(context: Context, json: String) {
        if (json.isEmpty()) return
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) return
        try {
            val o = JSONObject(json)
            val title = o.optString("title")
            val body = o.optString("body")
            // На заблокированном экране, если в Android так настроено, — без отправителя и темы.
            val public = NotificationCompat.Builder(context, CHANNEL_MAIL)
                .setSmallIcon(R.drawable.yashik_mail_notify)
                .setContentTitle(name(context))
                .setContentText("Новое письмо")
                .build()
            val builder = NotificationCompat.Builder(context, CHANNEL_MAIL)
                .setSmallIcon(R.drawable.yashik_mail_notify)
                .setContentTitle(title)
            // «Ящик» заблокирован PIN-кодом — текста нет: только «Новое письмо».
            if (body.isNotEmpty()) builder.setContentText(body).setStyle(NotificationCompat.BigTextStyle().bigText(body))
            val n = builder
                .setCategory(NotificationCompat.CATEGORY_EMAIL)
                .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
                .setPublicVersion(public)
                .setAutoCancel(true)
                .setContentIntent(open(context))
                .build()
            NotificationManagerCompat.from(context).notify(MAIL_ID, n)
        } catch (e: Exception) {
            Log.w(Background.TAG, "уведомление: $e")
        }
    }
}
