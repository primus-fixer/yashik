//! «Ящик»: мост между экранами и ядром `yashik-core`.
//!
//! Вход по PIN-коду, отпечатку и Windows Hello (`kit_tauri::guard`), связь по Wi-Fi и облако — общие,
//! из kit. Пока приложение заблокировано, команды с данными отвечают `locked`. Свои команды экранов
//! добавляются сюда и в `generate_handler!` ниже.

use yashik_core::Store;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::{Manager, State};

mod cloud;
mod lan;
mod archive;
mod backup;
mod claude;
#[cfg(target_os = "android")]
mod android_bg;
mod background;
mod keys;
mod texts;
mod letters;
mod mail;
mod names;
mod spell;

use kit_tauri::guard::{self, Lock};

/// Версия приложения — для экрана настроек.
pub(crate) const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

type Res<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

struct AppState {
    /// База — общая с обменом по Wi-Fi и облаком.
    store: Arc<Mutex<Store>>,
    /// Вход по PIN-коду: заблокировано ли приложение.
    guard: Lock,
}

impl AppState {
    /// База для команд с данными: пока приложение заблокировано, ответ — `locked`.
    fn store(&self) -> Res<MutexGuard<'_, Store>> {
        self.guard.check()?;
        self.store.lock().map_err(|_| "база занята — попробуйте ещё раз".to_string())
    }

    /// База для работы в фоне — и пока приложение заблокировано: загрузка почты, очередь действий, сроки
    /// «отложить» и «отправить позже», уведомления (без отправителя и темы, см. `background::after_sync`).
    /// Экранам и Claude — только [`AppState::store`].
    fn store_bg(&self) -> Res<MutexGuard<'_, Store>> {
        self.store.lock().map_err(|_| "база занята — попробуйте ещё раз".to_string())
    }
}

/// Местные значения базы — для входа: там лежат хеш PIN-кода и счётчик ошибок.
struct StoreMeta(Arc<Mutex<Store>>);

impl guard::Meta for StoreMeta {
    fn get(&self, key: &str) -> Res<Option<String>> {
        self.0.lock().map_err(err)?.meta(key).map_err(err)
    }

    fn set(&self, key: &str, value: &str) -> Res<()> {
        self.0.lock().map_err(err)?.set_meta(key, value).map_err(err)
    }
}

// ——— Устройство и ключ базы ———

/// Как называть это устройство при связи: имя компьютера, на телефоне — «Телефон».
fn device_name() -> String {
    if cfg!(mobile) {
        return "Телефон".into();
    }
    let raw = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .unwrap_or_default();
    let name: String = raw.trim().chars().filter(|c| !c.is_control()).take(40).collect();
    if name.is_empty() {
        "Компьютер".into()
    } else {
        name
    }
}

/// Номер этого устройства — в журнале записей и при связи.
#[derive(Serialize, Deserialize)]
struct Identity {
    id: String,
}

/// Открыть базу, которую уже создало приложение, — для работы без окна (службы почты на Android в своём
/// процессе). Ничего не создаёт: нет базы, номера устройства или ключа — ошибка.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn open_existing(dir: &Path) -> Res<Store> {
    let db = dir.join("yashik.db");
    if !db.exists() {
        return Err("базы ещё нет: «Ящик» не открывали".into());
    }
    let me: Identity = serde_json::from_str(&std::fs::read_to_string(dir.join("device.json")).map_err(err)?).map_err(err)?;
    let key = read_secret(dir, "key")?.ok_or("нет ключа базы")?;
    let key = <[u8; 32]>::try_from(key.as_slice()).map_err(|_| "ключ базы повреждён".to_string())?;
    yashik_core::open(&db, &key, &me.id)
}

fn load_identity(dir: &Path) -> Res<Identity> {
    let path = dir.join("device.json");
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(id) = serde_json::from_str::<Identity>(&text) {
            if !id.id.is_empty() {
                return Ok(id);
            }
        }
    }
    let id = Identity { id: yashik_core::new_id()? };
    write_atomic(&path, serde_json::to_string_pretty(&id).map_err(err)?.as_bytes())?;
    Ok(id)
}

fn write_atomic(path: &Path, data: &[u8]) -> Res<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data).map_err(err)?;
    std::fs::rename(&tmp, path).map_err(err)
}

/// Секрет на диске: на Windows и Android — зашифрованный средствами системы (DPAPI, Android Keystore),
/// на Linux (разработка) — как есть.
fn read_secret(dir: &Path, name: &str) -> Res<Option<Vec<u8>>> {
    match std::fs::read(dir.join(format!("{name}.sec"))) {
        Ok(blob) => names::unprotect(&blob).map(Some).map_err(|e| format!("{name}: не достать из хранилища системы: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(err(e)),
    }
}

fn write_secret(dir: &Path, name: &str, data: &[u8]) -> Res<()> {
    let blob = names::protect(data).map_err(err)?;
    write_atomic(&dir.join(format!("{name}.sec")), &blob)
}

/// Ключ базы. Новый создаётся только для новой базы: если база есть, а ключа нет, — это ошибка,
/// а не повод начать с пустой базы.
fn load_key(dir: &Path, db: &Path) -> Res<[u8; 32]> {
    if let Some(k) = read_secret(dir, "key")? {
        return <[u8; 32]>::try_from(k.as_slice()).map_err(|_| "ключ базы повреждён".to_string());
    }
    if db.exists() {
        return Err("база есть, а ключа к ней нет — восстановите файл key.sec или резервную копию".into());
    }
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(err)?;
    write_secret(dir, "key", &key)?;
    Ok(key)
}

// ——— Команды экранов ———

/// О приложении — для экрана настроек: версия, чем защищён ключ базы, номер устройства.
#[derive(Serialize)]
struct About {
    version: &'static str,
    key_method: &'static str,
    device: String,
    records: u64,
}

#[tauri::command]
fn about(state: State<'_, AppState>) -> Res<About> {
    let st = state.store()?;
    Ok(About { version: APP_VERSION, key_method: kit_secure::method(), device: st.device().to_string(), records: st.event_count().map_err(err)? })
}

/// Второй запуск, значок в трее, коннектор Claude: показать уже открытое окно.
#[cfg(desktop)]
pub(crate) fn show_main(app: &tauri::AppHandle) {
    kit_tauri::tray::show_main(app);
}

/// `yashik --mcp` — посредник коннектора для приложения Claude.
#[cfg(desktop)]
pub fn mcp_relay() -> i32 {
    claude::relay()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, Some(vec![kit_tauri::tray::HIDDEN])))
        .plugin(tauri_plugin_dialog::init());
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_biometric::init()).plugin(tauri_plugin_barcode_scanner::init());
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_yashik_mail::init())
        // Обновления из выпусков на GitHub: на компьютере — плагин обновлений Tauri, на Android — установка APK.
        .plugin(tauri_plugin_kit_update::init())
        .setup(|app| {
            letters::clean_opened(app.handle());
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            // Файлы копий, загруженные для восстановления и брошенные на полпути.
            backup::clean_uploads(&dir);
            let db = dir.join("yashik.db");
            let me = load_identity(&dir)?;
            let key = load_key(&dir, &db)?;
            let store = Arc::new(Mutex::new(yashik_core::open(&db, &key, &me.id)?));
            // Вложения новых писем прошлого запуска больше не нужны: письма ушли, ждут в очереди или в «Черновиках».
            if let Ok(st) = store.lock() {
                let _ = yashik_core::files::clear(st.conn());
            }
            let handle = app.handle().clone();
            let hooks = guard::Hooks {
                // Пока приложение заблокировано, по прежнему коду связи не подключиться.
                on_lock: Box::new(move || lan::on_lock(&handle)),
                // Вернулись в приложение — заодно обменяться с облаком, если давно не обменивались.
                on_resume: Box::new(cloud::resumed),
            };
            let guard = Lock::new(names::APP, StoreMeta(store.clone()), hooks);
            app.manage(guard.clone());
            app.manage(cloud::Sky::new(cloud::settings(), store.clone(), None));
            app.manage(lan::Wifi::new(&yashik_core::LAN, &names::KEYS, store.clone(), me.id.clone(), device_name()));
            app.manage(AppState { store, guard });
            app.manage(mail::Mail::new());
            lan::start(app.handle().clone());
            cloud::start(app.handle().clone());
            mail::start(app.handle().clone());
            // Автокопии на компьютере — раз в день или в неделю, как настроили.
            backup::start_auto(app.handle().clone());
            // Коннектор для приложения Claude — после того как база открыта.
            #[cfg(desktop)]
            claude::start(app.handle().clone(), dir.clone());
            // Почта в фоне на телефоне — как настроили (служба могла остановиться: телефон перезапускали,
            // «Ящик» обновили или закрыли из списка недавних).
            #[cfg(mobile)]
            if let Err(e) = background::apply_mode(app.handle()) {
                eprintln!("почта в фоне: {e}");
            }
            // Значок в трее. Не вышло (на компьютере нет области значков, в Linux — библиотеки значков) —
            // «Ящик» работает и без него.
            #[cfg(desktop)]
            if let Err(e) = background::tray(app.handle()) {
                eprintln!("{e}");
            }
            // Запуск вместе с компьютером — сразу в трей, без окна (если значок в трее есть).
            #[cfg(desktop)]
            if kit_tauri::tray::started_hidden() && background::keep_running(app.handle()) {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.hide();
                    background::on_focus(app.handle(), false);
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| match event {
            // Свернули или вернулись: через 5 минут в фоне — блокировка (с PIN-кодом).
            tauri::WindowEvent::Focused(focused) => {
                guard::on_focus(window.app_handle(), *focused);
                background::on_focus(window.app_handle(), *focused);
            }
            // Закрыли окно, а «Ящик» работает в фоне — спрятать в трей: почта проверяется дальше.
            tauri::WindowEvent::CloseRequested { api, .. } if background::keep_running(window.app_handle()) => {
                api.prevent_close();
                let _ = window.hide();
                background::on_focus(window.app_handle(), false);
                background::hidden_to_tray(window.app_handle());
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            guard::lock_status,
            guard::pin_unlock,
            guard::pin_set,
            guard::pin_off,
            guard::bio_unlock,
            guard::bio_set,
            guard::pin_recover,
            guard::lock_now,
            guard::app_visible,
            lan::lan_status,
            lan::lan_scan,
            lan::lan_code_start,
            lan::lan_code_stop,
            lan::lan_pair,
            lan::lan_pair_qr,
            lan::lan_sync_now,
            lan::lan_unpair,
            cloud::cloud_status,
            cloud::cloud_app_passwords,
            cloud::cloud_dav_login,
            cloud::cloud_password,
            cloud::cloud_sync_now,
            cloud::cloud_every,
            cloud::cloud_disconnect,
            mail::accounts,
            mail::account_add,
            mail::account_remove,
            mail::account_update,
            mail::mail_page,
            mail::mail_status,
            mail::mail_sync_now,
            mail::messages,
            mail::messages_server,
            mail::unread,
            mail::folder_create,
            mail::account_avatar,
            background::box_settings,
            background::box_settings_set,
            mail::storage_get,
            mail::storage_set,
            mail::lists_get,
            mail::lists_set,
            letters::letter_open,
            letters::thread_open,
            letters::letter_snooze,
            letters::letter_unsnooze,
            letters::compose_send_later,
            letters::later_cancel,
            mail::plans,
            mail::box_folders,
            mail::folder_hide,
            spell::spell_check,
            spell::spell_suggest,
            spell::word_hints,
            background::background_get,
            archive::archive_make,
            claude::claude_status,
            claude::claude_set,
            claude::claude_bundle,
            archive::archive_pick,
            archive::archive_check,
            archive::archive_info,
            archive::archive_restore,
            archive::archive_reveal,
            backup::backup_status,
            backup::backup_password,
            backup::backup_every,
            backup::backup_dir,
            backup::backup_pick_dir,
            backup::backup_now,
            backup::backup_upload,
            backup::backup_inspect,
            backup::backup_restore,
            backup::backup_discard,
            background::background_set,
            letters::letter_link,
            letters::letter_unsubscribe,
            letters::compose_keys,
            letters::letters_act,
            letters::compose_attach,
            letters::compose_attach_paths,
            letters::compose_detach,
            letters::letters_undo,
            letters::attachment_open,
            letters::letter_save,
            letters::folder_read_all,
            letters::move_targets,
            keys::crypt_status,
            keys::crypt_generate,
            keys::crypt_import,
            keys::crypt_pick,
            keys::crypt_export,
            keys::crypt_delete,
            keys::crypt_forget,
            keys::crypt_qr,
            keys::crypt_verify,
            keys::crypt_unverify,
            keys::crypt_scan,
            keys::crypt_setup_send,
            keys::crypt_setup_import,
            claude::claude_log,
            claude::claude_log_clear,
            texts::signatures,
            texts::signature_set,
            texts::template_list,
            texts::template_save,
            texts::template_delete,
            letters::attachment_save,
            letters::letter_delete,
            letters::letter_flag,
            letters::compose_new,
            letters::compose_reply,
            letters::compose_draft,
            letters::compose_send,
            letters::compose_save,
            letters::contacts,
            about,
        ])
        .run(tauri::generate_context!())
        .expect("«Ящик»: не удалось запустить");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_created_once_and_never_replaced() {
        let dir = std::env::temp_dir().join(format!("yashik-app-{}", yashik_core::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("yashik.db");
        let k1 = load_key(&dir, &db).unwrap();
        assert_ne!(k1, [0u8; 32]);
        assert_eq!(load_key(&dir, &db).unwrap(), k1);
        // База есть, ключа нет — не создаём новый молча.
        std::fs::write(&db, b"x").unwrap();
        std::fs::remove_file(dir.join("key.sec")).unwrap();
        assert!(load_key(&dir, &db).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn device_keeps_its_number() {
        let dir = std::env::temp_dir().join(format!("yashik-id-{}", yashik_core::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = load_identity(&dir).unwrap().id;
        assert_eq!(load_identity(&dir).unwrap().id, a);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
