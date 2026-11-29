package io.github.primusfixer.yashik.mail

import android.content.Context

/**
 * Функции «Ящика» на Rust (библиотека приложения): проверить «Входящие» и ждать новых писем. Возвращают
 * уведомление — JSON {"title", "body"} — или пустую строку, если сообщать нечего.
 */
object Native {
    init {
        System.loadLibrary("yashik_app_lib")
    }

    /** Проверить «Входящие» всех ящиков один раз. */
    @JvmStatic
    external fun checkOnce(context: Context, dataDir: String): String

    /** Ждать новых писем до `seconds` секунд (IMAP IDLE у всех ящиков, плюс проверка раз в 15 минут). */
    @JvmStatic
    external fun waitForMail(context: Context, dataDir: String, seconds: Int): String

    /** Закрыть соединения ожидания. */
    @JvmStatic
    external fun stop()
}
