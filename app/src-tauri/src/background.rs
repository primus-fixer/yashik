//! Работа в фоне: уведомления о новых письмах и — на компьютере — значок в трее: закрытое окно не выключает
//! «Ящик», почта проверяется дальше; выйти — из меню значка. Настройки у каждого устройства свои.
//!
//! Значок, его меню и запуск вместе с компьютером — общие, из kit (`kit_tauri::tray`); здесь — что в меню
//! у «Ящика», подсказка с числом непрочитанных и уведомления.

use crate::{err, AppState, Res};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_notification::NotificationExt;
use yashik_core::{maildb, Store};

/// Уведомлять о новых письмах: on / off (по умолчанию — да).
const NOTIFY: &str = "mail.notify";
/// Ящики, о письмах которых на этом устройстве не уведомлять: номера ящиков, по одному в строке.
const MUTED: &str = "mail.notify_off";
/// Закрытое окно остаётся в трее: on / off (по умолчанию — да; только компьютер).
const BACKGROUND: &str = "mail.background";
/// До какого времени прихода письма уже уведомляли (секунды Unix).
const NOTIFIED: &str = "mail.notified";
/// Сказали ли, что «Ящик» остался в трее, — один раз.
const TOLD: &str = "mail.tray_told";
/// Когда окно «Ящика» было на виду (секунды Unix; 0 — ушло с экрана). Служба на Android, которая работает
/// в своём процессе, в это время о письмах не уведомляет: их и так видно.
const FRONT_AT: &str = "mail.front_at";
/// Почта в фоне на Android: open — только пока «Ящик» открыт, every15 — раз в 15 минут, instant — сразу
/// (служба со значком в шторке). У каждого устройства своя.
const MODE: &str = "mail.android";

/// Окно «Ящика» на виду: о письмах, которые и так видно, не уведомлять.
static FRONT: AtomicBool = AtomicBool::new(true);

/// Номер значка «Ящика» в трее.
#[cfg_attr(mobile, allow(dead_code))]
const TRAY: &str = "main";

pub fn on_focus(app: &AppHandle, focused: bool) {
    FRONT.store(focused, Ordering::Relaxed);
    if let Ok(st) = app.state::<AppState>().store.lock() {
        let _ = st.set_meta(FRONT_AT, &if focused { yashik_core::mailsync::now() } else { 0 }.to_string());
    }
}

/// Окно было на виду за последние 6 минут: оно обновляет отметку при каждой проверке почты (раз в 5 минут
/// и по сигналу сервера), а если приложение закрылось, не убрав её, — через 6 минут она уже не считается.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn front_recent(st: &Store) -> bool {
    st.meta(FRONT_AT).ok().flatten().and_then(|v| v.parse::<i64>().ok()).is_some_and(|t| t > 0 && yashik_core::mailsync::now() - t < 6 * 60)
}

/// Что сказать о новых письмах во «Входящих»: заголовок и текст уведомления — или ничего. Уведомлённые
/// запоминаются, о письмах, пришедших до установки, — молчим; рассылки (если они отдельно) — без
/// уведомлений. `quiet` — сейчас не уведомлять (окно на виду), но запомнить; `private` — «Ящик»
/// заблокирован PIN-кодом: только «Новое письмо», без отправителя и темы. Общая для окна и для службы
/// на Android: одна отметка в базе — и одно уведомление на письмо, кто бы его ни заметил первым.
pub(crate) fn notice(st: &Store, quiet: bool, private: bool) -> Option<(String, String)> {
    let now = yashik_core::mailsync::now();
    let apart = crate::mail::lists_apart_in(st);
    let last: Option<i64> = st.meta(NOTIFIED).ok().flatten().and_then(|v| v.parse().ok());
    let Some(last) = last else {
        // Первый раз — только запомнить: о письмах, которые пришли до установки, не уведомлять.
        let _ = st.set_meta(NOTIFIED, &now.to_string());
        return None;
    };
    let (fresh, total) = maildb::fresh_inbox(st.conn(), last, 3, !apart, &muted(st)).unwrap_or_default();
    if let Some(newest) = fresh.first() {
        let _ = st.set_meta(NOTIFIED, &newest.date.max(last).to_string());
    }
    if fresh.is_empty() || quiet || st.meta(NOTIFY).ok().flatten().as_deref() == Some("off") {
        return None;
    }
    if private {
        let title = if total == 1 { "Новое письмо".to_string() } else { format!("{total} {}", letters(total)) };
        return Some((title, String::new()));
    }
    Some(if total == 1 {
        (fresh[0].who.clone(), if fresh[0].subject.is_empty() { "(без темы)".to_string() } else { fresh[0].subject.clone() })
    } else {
        let mut who: Vec<&str> = fresh.iter().map(|f| f.who.as_str()).collect();
        who.dedup();
        (format!("{total} {}", letters(total)), format!("От: {}{}", who.join(", "), if total as usize > fresh.len() { " и других" } else { "" }))
    })
}

/// Ящики, у которых на этом устройстве выключены уведомления о новых письмах.
pub(crate) fn muted(st: &Store) -> Vec<String> {
    st.meta(MUTED).ok().flatten().map(|v| v.lines().filter(|l| !l.is_empty()).map(str::to_string).collect()).unwrap_or_default()
}

/// Ящик отключили — его настройки на этом устройстве больше не нужны.
pub(crate) fn forget_box(st: &Store, account: &str) {
    let list: Vec<String> = muted(st).into_iter().filter(|a| a != account).collect();
    let _ = st.set_meta(MUTED, &list.join("\n"));
}

/// Настройки ящика на этом устройстве.
#[derive(Serialize)]
pub struct BoxSettings {
    /// Уведомлять о новых письмах этого ящика (если уведомления вообще включены).
    notify: bool,
}

#[tauri::command]
pub fn box_settings(state: State<'_, AppState>, account: String) -> Res<BoxSettings> {
    let st = state.store()?;
    Ok(BoxSettings { notify: !muted(&st).contains(&account) })
}

/// Уведомления о письмах одного ящика — включить или выключить на этом устройстве.
#[tauri::command]
pub fn box_settings_set(state: State<'_, AppState>, account: String, notify: bool) -> Res<BoxSettings> {
    let st = state.store()?;
    let mut list = muted(&st);
    list.retain(|a| *a != account);
    if !notify {
        list.push(account);
    }
    st.set_meta(MUTED, &list.join("\n")).map_err(err)?;
    Ok(BoxSettings { notify })
}

fn meta(state: &AppState, key: &str) -> Option<String> {
    state.store().ok().and_then(|st| st.meta(key).ok().flatten())
}

fn on(state: &AppState, key: &str) -> bool {
    meta(state, key).as_deref() != Some("off")
}

/// Закрывать окно в трей, а не выключать «Ящик»: включено и значок в трее есть (без него окно не вернуть).
pub fn keep_running(app: &AppHandle) -> bool {
    #[cfg(desktop)]
    {
        on(&app.state::<AppState>(), BACKGROUND) && kit_tauri::tray::exists(app, TRAY)
    }
    #[cfg(mobile)]
    {
        let _ = app;
        false
    }
}

/// После проверки почты: уведомить о новых непрочитанных во «Входящих» (если окно не на виду) и обновить
/// подсказку значка в трее — сколько непрочитанных.
pub fn after_sync(app: &AppHandle) {
    let state = app.state::<AppState>();
    let front = FRONT.load(Ordering::Relaxed) && visible(app);
    // Заблокировано PIN-кодом — почта проверяется, но в уведомлении ни отправителя, ни темы.
    let private = state.guard.locked();
    let (notice, unread) = {
        let Ok(st) = state.store_bg() else { return };
        if front {
            let _ = st.set_meta(FRONT_AT, &yashik_core::mailsync::now().to_string());
        }
        // Рассылки отдельно — о них не уведомлять и в непрочитанных не считать.
        let apart = crate::mail::lists_apart_in(&st);
        let unread = maildb::unread(st.conn(), apart).unwrap_or_default().into_iter().find(|(r, _)| r == "inbox").map_or(0, |(_, n)| n);
        (notice(&st, front, private), unread)
    };
    tooltip(app, unread);
    if let Some((title, body)) = notice {
        let n = app.notification().builder().title(title);
        let _ = if body.is_empty() { n.show() } else { n.body(body).show() };
    }
}

/// «1 новое письмо», «3 новых письма», «5 новых писем».
fn letters(n: u32) -> &'static str {
    let (d, h) = (n % 10, n % 100);
    if d == 1 && h != 11 {
        "новое письмо"
    } else if (2..=4).contains(&d) && !(12..=14).contains(&h) {
        "новых письма"
    } else {
        "новых писем"
    }
}

/// Окно «Ящика» на виду и в фокусе: на него смотрят — «Входящие» проверяются чаще.
pub fn watched(app: &AppHandle) -> bool {
    FRONT.load(Ordering::Relaxed) && visible(app)
}

fn visible(app: &AppHandle) -> bool {
    app.get_webview_window("main").is_some_and(|w| w.is_visible().unwrap_or(true) && !w.is_minimized().unwrap_or(false))
}

/// Подсказка значка в трее: «Ящик — непрочитанных: 3».
#[allow(unused_variables)]
fn tooltip(app: &AppHandle, unread: u32) {
    #[cfg(desktop)]
    kit_tauri::tray::tooltip(app, TRAY, &if unread == 0 { "Ящик".to_string() } else { format!("Ящик — непрочитанных: {unread}") });
}

/// Значок в трее: открыть «Ящик», проверить почту, выйти. Нажатие на значок — открыть окно.
#[cfg(desktop)]
pub fn tray(app: &AppHandle) -> Res<()> {
    let tray = kit_tauri::tray::Tray { id: TRAY, tooltip: "Ящик", open: "Открыть «Ящик»", items: &[("check", "Проверить почту")], quit: "Выйти" };
    kit_tauri::tray::show(app, &tray, |app, item| {
        if item == "check" {
            app.state::<crate::mail::Mail>().wake();
        }
    })
}

/// Окно закрыли, а «Ящик» работает в фоне: один раз сказать, где он теперь.
pub fn hidden_to_tray(app: &AppHandle) {
    let state = app.state::<AppState>();
    if meta(&state, TOLD).is_some() {
        return;
    }
    if let Ok(st) = state.store() {
        let _ = st.set_meta(TOLD, "1");
    }
    let _ = app.notification().builder().title("«Ящик» работает в фоне").body("Почта проверяется дальше. Открыть или выйти — значок «Ящика» рядом с часами.").show();
}

/// Настройки фона для экрана.
#[derive(Serialize)]
pub struct Background {
    notify: bool,
    /// Только компьютер: закрытое окно остаётся в трее.
    tray: Option<bool>,
    /// Только компьютер: запускаться вместе с ним — сразу в трей.
    autostart: Option<bool>,
    /// Только телефон: проверка почты, когда «Ящик» закрыт, — open, every15, instant.
    mode: Option<String>,
}

/// Режим почты в фоне на Android. Читается мимо блокировки PIN-кодом: при запуске «Ящик» ещё заблокирован,
/// а службу нужно оставить, как настроили.
fn mode(state: &AppState) -> String {
    state
        .store
        .lock()
        .ok()
        .and_then(|st| st.meta(MODE).ok().flatten())
        .filter(|m| tauri_plugin_yashik_mail::MODES.contains(&m.as_str()))
        .unwrap_or_else(|| "open".into())
}

/// Поставить режим почты в фоне — при запуске (служба могла остановиться: телефон выключали, «Ящик»
/// обновили) и из настроек. На компьютере ничего не делает.
pub fn apply_mode(app: &AppHandle) -> Res<()> {
    #[cfg(mobile)]
    {
        use tauri_plugin_yashik_mail::MailBgExt;
        let dir = app.path().app_data_dir().map_err(err)?;
        app.mail_bg().apply(&mode(&app.state::<AppState>()), &dir.to_string_lossy())?;
    }
    #[cfg(desktop)]
    let _ = app;
    Ok(())
}

#[allow(unused_variables)]
fn autostart_on(app: &AppHandle) -> Option<bool> {
    #[cfg(desktop)]
    {
        Some(kit_tauri::tray::autostart_on(app))
    }
    #[cfg(mobile)]
    None
}

#[tauri::command]
pub fn background_get(app: AppHandle, state: State<'_, AppState>) -> Background {
    Background { notify: on(&state, NOTIFY), tray: cfg!(desktop).then(|| on(&state, BACKGROUND)), autostart: autostart_on(&app), mode: cfg!(mobile).then(|| mode(&state)) }
}

/// Включить или выключить уведомления (на телефоне — спросить разрешение), работу в трее и запуск вместе
/// с компьютером (без работы в трее он бессмыслен — выключается вместе с ней).
#[tauri::command]
pub fn background_set(app: AppHandle, state: State<'_, AppState>, notify: Option<bool>, tray: Option<bool>, autostart: Option<bool>, mode: Option<String>) -> Res<Background> {
    // Уведомления на телефоне — с разрешения: без него ни окно, ни служба показать их не смогут.
    let allowed = || -> Res<()> {
        #[cfg(mobile)]
        {
            use tauri_plugin_notification::PermissionState;
            if app.notification().permission_state().map_err(err)? != PermissionState::Granted && app.notification().request_permission().map_err(err)? != PermissionState::Granted {
                return Err("Уведомления запрещены в настройках телефона — разрешите их «Ящику»".into());
            }
        }
        Ok(())
    };
    if let Some(n) = notify {
        if n {
            allowed()?;
        }
        state.store()?.set_meta(NOTIFY, if n { "on" } else { "off" }).map_err(err)?;
    }
    if let Some(m) = mode {
        if !tauri_plugin_yashik_mail::MODES.contains(&m.as_str()) {
            return Err("неизвестный режим".into());
        }
        if m != "open" {
            allowed()?;
        }
        state.store()?.set_meta(MODE, &m).map_err(err)?;
        apply_mode(&app)?;
    }
    if let Some(t) = tray {
        state.store()?.set_meta(BACKGROUND, if t { "on" } else { "off" }).map_err(err)?;
    }
    #[cfg(desktop)]
    if tray == Some(false) || autostart == Some(false) {
        kit_tauri::tray::set_autostart(&app, false)?;
    } else if autostart == Some(true) {
        kit_tauri::tray::set_autostart(&app, true)?;
    }
    #[cfg(mobile)]
    let _ = autostart;
    Ok(background_get(app, state))
}

#[cfg(test)]
mod tests {
    use super::{letters, notice, MUTED, NOTIFIED, NOTIFY};
    use yashik_core::imap::{Folder, Role};
    use yashik_core::maildb::{self, Header};

    #[test]
    fn notices_once_privately_when_locked_and_quietly_in_front() {
        let dir = std::env::temp_dir().join(format!("yashik-notice-{}", yashik_core::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut st = yashik_core::open(&dir.join("t.db"), &[7u8; 32], "aaaa").unwrap();
        maildb::save_folders(st.conn_mut(), "a", &[Folder { name: "INBOX".into(), title: "Входящие".into(), role: Role::Inbox, selectable: true }]).unwrap();
        let letter = |uid: u32, date: i64, subject: &str, from: &str| Header { uid, date, subject: subject.into(), from_name: from.into(), from_addr: "x@example.com".into(), ..Default::default() };

        // Первый раз — только запомнить: о письмах до установки не уведомлять.
        assert_eq!(notice(&st, false, false), None);
        st.set_meta(NOTIFIED, "100").unwrap();

        // Заблокировано PIN-кодом — без отправителя и темы; второй раз о том же письме — ничего.
        maildb::save_messages(st.conn_mut(), "a", "INBOX", &[letter(1, 200, "Отчёт", "Андрей")]).unwrap();
        assert_eq!(notice(&st, false, true), Some(("Новое письмо".to_string(), String::new())));
        assert_eq!(notice(&st, false, false), None);

        // Открыто — от кого и тема; несколько писем — сколько и от кого.
        maildb::save_messages(st.conn_mut(), "a", "INBOX", &[letter(2, 300, "Встреча", "Юлия")]).unwrap();
        assert_eq!(notice(&st, false, false), Some(("Юлия".to_string(), "Встреча".to_string())));
        maildb::save_messages(st.conn_mut(), "a", "INBOX", &[letter(3, 400, "а", "Борис"), letter(4, 500, "б", "Сергей")]).unwrap();
        assert_eq!(notice(&st, false, true), Some(("2 новых письма".to_string(), String::new())));

        // Окно на виду — молчим, но запоминаем; уведомления выключены — тоже молчим.
        maildb::save_messages(st.conn_mut(), "a", "INBOX", &[letter(5, 600, "в", "Ольга")]).unwrap();
        assert_eq!(notice(&st, true, false), None);
        assert_eq!(notice(&st, false, false), None, "уже запомнено");
        // У ящика «a» уведомления выключены — о его письмах молчим, о письмах ящика «b» — как обычно.
        st.set_meta(MUTED, "a").unwrap();
        maildb::save_folders(st.conn_mut(), "b", &[Folder { name: "INBOX".into(), title: "Входящие".into(), role: Role::Inbox, selectable: true }]).unwrap();
        maildb::save_messages(st.conn_mut(), "a", "INBOX", &[letter(7, 650, "д", "Аня")]).unwrap();
        assert_eq!(notice(&st, false, false), None);
        maildb::save_messages(st.conn_mut(), "b", "INBOX", &[letter(1, 660, "е", "Вера")]).unwrap();
        assert_eq!(notice(&st, false, false), Some(("Вера".to_string(), "е".to_string())));
        st.set_meta(NOTIFY, "off").unwrap();
        maildb::save_messages(st.conn_mut(), "b", "INBOX", &[letter(6, 700, "г", "Пётр")]).unwrap();
        assert_eq!(notice(&st, false, false), None);
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn how_many_new_letters() {
        assert_eq!(letters(1), "новое письмо");
        assert_eq!(letters(3), "новых письма");
        assert_eq!(letters(5), "новых писем");
        assert_eq!(letters(11), "новых писем");
        assert_eq!(letters(21), "новое письмо");
        assert_eq!(letters(112), "новых писем");
    }
}
