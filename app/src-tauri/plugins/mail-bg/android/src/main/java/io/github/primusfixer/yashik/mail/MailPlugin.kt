package io.github.primusfixer.yashik.mail

import android.app.Activity
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin

@InvokeArg
class ApplyArgs {
    lateinit var mode: String
    lateinit var dataDir: String
}

/** Режим проверки почты в фоне — его ставит приложение при запуске и из настроек. */
@TauriPlugin
class MailPlugin(private val activity: Activity) : Plugin(activity) {
    @Command
    fun apply(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(ApplyArgs::class.java)
            Background.apply(activity.applicationContext, args.mode, args.dataDir)
            invoke.resolve()
        } catch (e: Exception) {
            invoke.reject(e.message ?: e.toString())
        }
    }
}
