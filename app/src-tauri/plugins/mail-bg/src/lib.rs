//! Почта «Ящика» в фоне на Android. Режим — из настроек приложения:
//! - `open` — почта проверяется, только пока «Ящик» открыт;
//! - `every15` — раз в 15 минут (JobScheduler; во сне телефона Android откладывает проверки);
//! - `instant` — служба держит связь с почтой (IMAP IDLE) и уведомляет сразу; Android показывает для неё
//!   значок в шторке. Проверка раз в 15 минут остаётся на случай, если связь молча оборвётся.
//!
//! Проверки идут в отдельном процессе «:mail» без окна: Kotlin-часть (папка `android`) зовёт функции
//! приложения через JNI (класс `io.github.primusfixer.yashik.mail.Native`), уведомления показывает сама.
//! На компьютере модуль ничего не делает.

use serde::Serialize;
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Manager, Runtime};

/// Режимы проверки почты в фоне.
pub const MODES: [&str; 3] = ["open", "every15", "instant"];

#[cfg(target_os = "android")]
pub struct MailBg<R: Runtime>(tauri::plugin::PluginHandle<R>);

#[cfg(not(target_os = "android"))]
pub struct MailBg<R: Runtime>(std::marker::PhantomData<fn() -> R>);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct Apply<'a> {
    mode: &'a str,
    data_dir: &'a str,
}

impl<R: Runtime> MailBg<R> {
    /// Поставить режим: запланировать проверки, запустить или остановить службу. `data_dir` — папка базы
    /// приложения: службе без окна её больше не у кого узнать.
    pub fn apply(&self, mode: &str, data_dir: &str) -> Result<(), String> {
        if !MODES.contains(&mode) {
            return Err(format!("неизвестный режим: {mode}"));
        }
        #[cfg(target_os = "android")]
        {
            self.0.run_mobile_plugin::<serde_json::Value>("apply", Apply { mode, data_dir }).map(|_| ()).map_err(|e| e.to_string())
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = Apply { mode, data_dir };
            Ok(())
        }
    }
}

pub trait MailBgExt<R: Runtime> {
    fn mail_bg(&self) -> &MailBg<R>;
}

impl<R: Runtime, T: Manager<R>> MailBgExt<R> for T {
    fn mail_bg(&self) -> &MailBg<R> {
        self.state::<MailBg<R>>().inner()
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("yashik-mail")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            let bg = MailBg(api.register_android_plugin("io.github.primusfixer.yashik.mail", "MailPlugin")?);
            #[cfg(not(target_os = "android"))]
            let bg = {
                let _ = api;
                MailBg::<R>(std::marker::PhantomData)
            };
            app.manage(bg);
            Ok(())
        })
        .build()
}
