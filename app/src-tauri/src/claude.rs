//! Коннектор для приложения Claude на компьютере.
//!
//! Приложение Claude запускает `yashik --mcp` (расширение `.mcpb`) и говорит с ним по протоколу MCP через
//! stdio. Посредник сам отвечает на `initialize` и `tools/list`, а вызовы инструментов передаёт запущенному
//! «Ящику» по 127.0.0.1 — запросы из сети «Ящик» не принимает. Ключ связи новый при каждом запуске и лежит в
//! папке данных; по сети он не ходит: стороны доказывают друг другу, что знают его. Посредник и приём
//! запросов — общие из kit (`kit_core::link`), как у «Кармана»; здесь — инструменты «Ящика».
//!
//! Чтение — когда подключение включено в настройках и только тех ящиков, которые Claude видит. Черновики —
//! только если они отдельно разрешены. Отправлять и удалять Claude не может. Каждое обращение видно в
//! настройках («Что делал Claude»).

// На телефоне коннектора нет: там остаются только команды экрана.
#![cfg_attr(not(desktop), allow(unused_imports, dead_code))]

use crate::mail::Mail;
use crate::{err, AppState, Res};
use kit_core::link::{self, Connector};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::OnceLock;
use tauri::{AppHandle, Emitter, Manager, State};
use yashik_core::account::{self, Account};
use yashik_core::compose::{self, Draft};
use yashik_core::imap::Role;
use yashik_core::{journal, letter, maildb, mcp, queue, remote, templates};

const META_ON: &str = "claude.on";
const META_WRITE: &str = "claude.write";
/// Какие ящики видит Claude: номера через запятую; пусто — все.
const META_ACCOUNTS: &str = "claude.accounts";

/// Коннектор «Ящика». Идентификатор — имя папки данных (`identifier` в `tauri.conf.json`); его, как и строку
/// ключа связи, менять нельзя.
pub const CONNECTOR: Connector = Connector { server: mcp::SERVER, extension: mcp::EXTENSION, names: crate::names::APP, identifier: "io.github.primusfixer.yashik" };

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Обращение Claude — в журнал «Что делал Claude» (он хранится на этом компьютере) и на экран настроек.
fn note(app: &AppHandle, tool: &str, text: String) {
    let state = app.state::<AppState>();
    let entry = match state.store() {
        Ok(st) => journal::add(st.conn(), yashik_core::mailsync::now(), tool, &text).ok(),
        Err(_) => None,
    };
    if let Some(e) = entry {
        let _ = app.emit("claude", e);
    }
}

fn flag(state: &AppState, key: &str) -> bool {
    state.store().ok().and_then(|st| st.meta(key).ok().flatten()).is_some_and(|v| v == "1")
}

fn allowed(state: &AppState) -> Vec<String> {
    state.store().ok().and_then(|st| st.meta(META_ACCOUNTS).ok().flatten()).map(|v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()).unwrap_or_default()
}

/// Выполнить инструмент в запущенном «Ящике» по запросу посредника.
fn execute(app: &AppHandle, tool: &str, args: &Value) -> Result<Value, String> {
    let state = app.state::<AppState>();
    let accounts: Vec<Account> = match state.store() {
        Ok(st) => st.list(account::KIND).map_err(err)?,
        Err(e) if e == kit_tauri::guard::LOCKED => {
            #[cfg(desktop)]
            crate::show_main(app);
            return Err("«Ящик» заблокирован: его окно открыто — войдите по PIN-коду (или Windows Hello) и повторите запрос.".into());
        }
        Err(e) => return Err(e),
    };
    if !flag(&state, META_ON) {
        return Err("Подключение для Claude выключено: включите его в «Ящике» — Настройки → Claude.".into());
    }
    let ids: Vec<String> = accounts.iter().map(|a| account::id_of(&a.email)).collect();
    let visible = mcp::visible(&ids, &allowed(&state));
    let email = |id: &str| accounts.iter().find(|a| account::id_of(&a.email) == id).map_or_else(|| id.to_string(), |a| a.email.clone());
    match tool {
        "mail_read" => {
            let (s, raw) = {
                let st = state.store()?;
                let s = mcp::letter_id(&st, &visible, args)?;
                let raw = maildb::body(st.conn(), s.id).map_err(err)?;
                (s, raw)
            };
            // Письма целиком нет на устройстве — загрузить с сервера (прочитанным не помечается).
            let raw = match raw {
                Some(r) => r,
                None => {
                    let a = accounts.iter().find(|a| account::id_of(&a.email) == s.account).ok_or("Ящик этого письма отключён")?;
                    let fetched = tauri::async_runtime::block_on(async {
                        let mut sess = remote::session(a).await?;
                        let r = remote::fetch(&mut sess, &a.imap, &s.folder, s.uid).await;
                        remote::logout(sess).await;
                        r
                    })
                    .map_err(|e| e.to_string())?;
                    let text = letter::text_of(&fetched);
                    let _ = maildb::save_body(state.store()?.conn_mut(), s.id, &fetched, &text);
                    fetched
                }
            };
            note(app, tool, format!("Claude прочитал письмо «{}»", if s.subject.is_empty() { "без темы" } else { &s.subject }));
            Ok(mcp::letter_json(&s, &email(&s.account), &raw))
        }
        "mail_draft" => {
            if !flag(&state, META_WRITE) {
                return Err("Черновики для Claude выключены: разрешите их в «Ящике» — Настройки → Claude → «Разрешить черновики». Искать и читать письма можно и так.".into());
            }
            draft(app, &state, &accounts, &visible, args)
        }
        _ => {
            let st = state.store()?;
            let out = mcp::read(&st, &visible, &email, tool, args)?;
            drop(st);
            let what = match tool {
                "mail_search" => match args.get("query").and_then(Value::as_str).filter(|q| !q.trim().is_empty()) {
                    Some(q) => format!("Claude искал «{q}»"),
                    None => "Claude смотрел последние письма".into(),
                },
                "mail_thread" => "Claude прочитал переписку".into(),
                _ => "Claude посмотрел список ящиков".into(),
            };
            note(app, tool, what);
            Ok(out)
        }
    }
}

/// Черновик от Claude — в «Черновики» ящика; отправит его человек.
fn draft(app: &AppHandle, state: &AppState, accounts: &[Account], visible: &[String], args: &Value) -> Result<Value, String> {
    let text = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let body = text("body");
    if body.trim().is_empty() {
        return Err("Нужен текст письма (body)".into());
    }
    // Ответ на письмо — как кнопка «Ответить»: тема, цитата, цепочка.
    let mut d: Draft = match args.get("reply_to").and_then(Value::as_i64) {
        Some(_) => {
            let (s, raw) = {
                let st = state.store()?;
                let s = mcp::letter_id(&st, visible, args)?;
                let raw = maildb::body(st.conn(), s.id).map_err(err)?.ok_or("Письма, на которое отвечаем, ещё нет на устройстве целиком — сначала прочитайте его (mail_read)")?;
                (s, raw)
            };
            if s.encrypted || yashik_core::crypt::is_encrypted(&raw) {
                return Err("Письмо зашифровано — отвечать на него человек будет сам, в «Ящике»".into());
            }
            let a = accounts.iter().find(|a| account::id_of(&a.email) == s.account).ok_or("Ящик этого письма отключён")?;
            let mut d = compose::reply(&letter::parse(&raw, false), a, s.id, false);
            let sig = templates::signature(&*state.store()?, &d.account);
            d.body = format!("{body}{}", templates::with_signature(&d.body, &sig));
            d
        }
        None => {
            let want = args.get("account").and_then(Value::as_str).map(account::id_of);
            let id = match want {
                Some(w) if visible.contains(&w) => w,
                Some(_) => return Err("Этот ящик Claude не видит".into()),
                None => visible.first().cloned().ok_or("Claude не видит ни одного ящика")?,
            };
            let sig = templates::signature(&*state.store()?, &id);
            Draft { body: format!("{body}{}", templates::block(&sig)), account: id, ..Default::default() }
        }
    };
    if let Some(to) = args.get("to").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
        d.to = to.to_string();
    }
    if let Some(cc) = args.get("cc").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
        d.cc = cc.to_string();
    }
    if let Some(subject) = args.get("subject").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
        d.subject = subject.to_string();
    }
    // Ответ, не ответ: адреса проверяет сборка письма.
    compose::parse_addresses(&d.to)?;
    let a = accounts.iter().find(|a| account::id_of(&a.email) == d.account).ok_or("Ящик отключён")?;
    let built = compose::build(a, &d, &[], false, yashik_core::mailsync::now(), &Default::default())?;
    {
        let st = state.store()?;
        let folder = maildb::folder_with_role(st.conn(), &d.account, Role::Drafts).map_err(err)?.ok_or("У ящика нет папки «Черновики»")?;
        queue::save_draft(st.conn(), &d.account, &folder, d.subject.trim(), &built.raw, None).map_err(err)?;
    }
    app.state::<Mail>().jobs();
    note(app, "mail_draft", format!("Claude подготовил черновик «{}»", if d.subject.trim().is_empty() { "без темы" } else { d.subject.trim() }));
    Ok(json!({ "saved": true, "account": a.email, "to": d.to, "subject": d.subject, "note": "Черновик в «Черновиках». Отправит его человек в «Ящике» — Claude отправлять не может." }))
}

/// При запуске на компьютере — после того как база открыта: ждём посредника на 127.0.0.1 и записываем,
/// где нас искать.
#[cfg(desktop)]
pub fn start(app: AppHandle, data_dir: PathBuf) {
    let _ = DATA_DIR.set(data_dir.clone());
    if let Err(e) = link::listen(&CONNECTOR, &data_dir, env!("CARGO_PKG_VERSION"), move |tool, args| execute(&app, tool, args)) {
        eprintln!("коннектор для Claude: {e}");
    }
}

/// `yashik --mcp`: MCP по stdio для приложения Claude. Код выхода — 0, когда приложение Claude закрыло поток.
#[cfg(desktop)]
pub fn relay() -> i32 {
    link::relay(&CONNECTOR, &mcp::tools(), env!("CARGO_PKG_VERSION"))
}

// ——— Команды экрана ———

#[derive(Serialize)]
pub struct BoxView {
    account: String,
    email: String,
    visible: bool,
}

#[derive(Serialize)]
pub struct ClaudeStatus {
    /// Коннектор есть только на компьютере.
    desktop: bool,
    on: bool,
    write: bool,
    /// Ящики и видит ли их Claude.
    boxes: Vec<BoxView>,
    /// Последние обращения Claude, новые сверху.
    actions: Vec<journal::Entry>,
}

fn status(state: &AppState) -> Res<ClaudeStatus> {
    let accounts: Vec<Account> = state.store()?.list(account::KIND).map_err(err)?;
    let ids: Vec<String> = accounts.iter().map(|a| account::id_of(&a.email)).collect();
    let visible = mcp::visible(&ids, &allowed(state));
    let actions = journal::recent(state.store()?.conn(), None, 30).map_err(err)?;
    Ok(ClaudeStatus {
        desktop: cfg!(desktop),
        on: flag(state, META_ON),
        write: flag(state, META_WRITE),
        boxes: accounts.iter().map(|a| BoxView { account: account::id_of(&a.email), email: a.email.clone(), visible: visible.contains(&account::id_of(&a.email)) }).collect(),
        actions,
    })
}

#[tauri::command]
pub fn claude_status(state: State<'_, AppState>) -> Res<ClaudeStatus> {
    status(&state)
}

/// Журнал обращений дальше — раньше записи `before`.
#[tauri::command]
pub fn claude_log(state: State<'_, AppState>, before: i64) -> Res<Vec<journal::Entry>> {
    journal::recent(state.store()?.conn(), Some(before), 50).map_err(err)
}

/// Очистить журнал обращений.
#[tauri::command]
pub fn claude_log_clear(state: State<'_, AppState>) -> Res<()> {
    journal::clear(state.store()?.conn()).map_err(err)
}

/// Включить подключение, разрешить черновики, выбрать ящики, которые видит Claude.
#[tauri::command]
pub fn claude_set(state: State<'_, AppState>, on: bool, write: bool, boxes: Vec<String>) -> Res<ClaudeStatus> {
    if !cfg!(desktop) {
        return Err("Коннектор для Claude — на компьютере".into());
    }
    {
        let st = state.store()?;
        st.set_meta(META_ON, if on { "1" } else { "0" }).map_err(err)?;
        st.set_meta(META_WRITE, if on && write { "1" } else { "0" }).map_err(err)?;
        let all: Vec<String> = st.list::<Account>(account::KIND).map_err(err)?.iter().map(|a| account::id_of(&a.email)).collect();
        // Видны все — хранится пустой список: новый ящик тоже будет виден, пока его не скроют.
        let list = if all.iter().all(|a| boxes.contains(a)) { String::new() } else { boxes.join(",") };
        st.set_meta(META_ACCOUNTS, &list).map_err(err)?;
    }
    status(&state)
}

/// Расширение для приложения Claude: `manifest.json` и значок в одном файле `.mcpb`.
pub fn bundle(command: &str, dir: &str) -> Res<Vec<u8>> {
    let platform = if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let manifest = kit_core::mcp::manifest(&mcp::SERVER, &mcp::EXTENSION, &mcp::tools(), env!("CARGO_PKG_VERSION"), command, dir, platform);
    mcp::bundle(&manifest, include_bytes!("../icons/icon.png"))
}

/// Сохранить расширение в «Загрузки»: его открывают двойным щелчком — приложение Claude установит его.
#[tauri::command]
pub fn claude_bundle(app: AppHandle) -> Res<String> {
    if !cfg!(desktop) {
        return Err("Коннектор для Claude — на компьютере".into());
    }
    let command = std::env::current_exe().map(|p| p.display().to_string()).map_err(err)?;
    let dir = DATA_DIR.get().cloned().or_else(|| app.path().app_data_dir().ok()).ok_or("нет папки данных")?;
    let data = bundle(&command, &dir.display().to_string())?;
    let downloads = app.path().download_dir().map_err(|_| "Не найдена папка «Загрузки»".to_string())?;
    std::fs::create_dir_all(&downloads).map_err(err)?;
    let mut path = downloads.join("Ящик для Claude.mcpb");
    let mut n = 2;
    while path.exists() {
        path = downloads.join(format!("Ящик для Claude ({n}).mcpb"));
        n += 1;
    }
    std::fs::write(&path, data).map_err(err)?;
    #[cfg(desktop)]
    {
        use tauri_plugin_opener::OpenerExt;
        let _ = app.opener().reveal_item_in_dir(&path);
    }
    Ok(path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_is_a_zip_with_a_valid_manifest() {
        let data = bundle(r"C:\Users\Пётр\AppData\Local\Yashik\yashik.exe", r"C:\Users\Пётр\AppData\Roaming\io.github.primusfixer.yashik").unwrap();
        assert_eq!(&data[..4], b"PK\x03\x04");
        let text = String::from_utf8_lossy(&data);
        assert!(text.contains("manifest.json") && text.contains("icon.png"));
        assert!(data.windows(8).any(|w| w == b"\x89PNG\r\n\x1a\n"), "значок лежит в архиве как есть");
    }

    /// Строки связи менять нельзя: посредник прежней версии не найдёт папку данных и не узнает «Ящик».
    #[test]
    fn link_strings_are_kept() {
        assert_eq!(CONNECTOR.identifier, "io.github.primusfixer.yashik");
        assert_eq!(CONNECTOR.server.link_personal, b"yashik-link");
        assert_eq!(CONNECTOR.extension.dir_env, "YASHIK_DIR");
    }
}
