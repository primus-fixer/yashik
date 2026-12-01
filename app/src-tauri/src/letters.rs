//! Письма: открыть, вложения, удалить, отметить; новое письмо, ответ, пересылка, черновик, отправка.
//! Сеть — в ядре (`yashik_core::remote`, `compose`); здесь — что взять из базы и куда записать итог.

use crate::mail::Mail;
use crate::{err, AppState, Res};
use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use yashik_core::account::{self, Account};
use yashik_core::compose::{self, Crypt, Draft};
use yashik_core::files::{self, FileRef};
use yashik_core::crypt::{self, Lock, Seal};
use yashik_core::imap::Role;
use yashik_core::letter::{self, Letter};
use yashik_core::lists::{self, Unsubscribe};
use yashik_core::maildb::{self, Flags, Stored};
use yashik_core::queue::{self, After, Spot};
use yashik_core::remote;

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Письмо в базе и его ящик.
fn locate(state: &AppState, id: i64) -> Res<(Stored, Account, Option<Vec<u8>>)> {
    let st = state.store()?;
    let stored = maildb::stored(st.conn(), id).map_err(err)?.ok_or("Письма уже нет — обновите список")?;
    let account: Account = st.get(account::KIND, &stored.account).map_err(err)?.ok_or("Ящик этого письма отключён")?;
    let raw = maildb::body(st.conn(), id).map_err(err)?;
    Ok((stored, account, raw))
}

/// Письмо целиком: из базы, а если ещё не загружено — с сервера (и сразу в базу).
pub(crate) async fn raw_of(state: &AppState, id: i64) -> Res<(Stored, Account, Vec<u8>)> {
    let (stored, account, raw) = locate(state, id)?;
    if let Some(raw) = raw {
        return Ok((stored, account, raw));
    }
    let mut s = remote::session(&account).await.map_err(|e| e.to_string())?;
    let r = remote::fetch(&mut s, &account.imap, &stored.folder, stored.uid).await;
    remote::logout(s).await;
    let raw = r.map_err(|e| e.to_string())?;
    // Зашифрованное — расшифровать для поиска и начала текста (тема снаружи — «...», настоящая внутри).
    let keys = own_secrets(state)?;
    let ix = crypt::index(&raw, &keys);
    maildb::save_body_with(state.store()?.conn_mut(), id, &raw, &ix).map_err(err)?;
    Ok((stored, account, raw))
}

/// Свои закрытые ключи всех ящиков.
fn own_secrets(state: &AppState) -> Res<Vec<crypt::SignedSecretKey>> {
    let st = state.store()?;
    Ok(crypt::own_keys(&st).into_iter().map(|(_, k)| k).collect())
}

/// Письмо для показа: зашифрованное — расшифровать своими ключами, подпись — проверить ключом отправителя.
fn opened(state: &AppState, raw: Vec<u8>) -> Res<crypt::Opened> {
    if !crypt::sealed(&raw) {
        return Ok(crypt::Opened { raw, seal: Seal::default() });
    }
    let st = state.store()?;
    let keys: Vec<_> = crypt::own_keys(&st).into_iter().map(|(_, k)| k).collect();
    let sender = |addr: &str| crypt::peer(&st, addr).map(|(_, k)| k);
    Ok(crypt::open(&raw, &keys, &sender))
}

/// Письмо целиком для показа: из базы или с сервера, расшифрованное.
async fn opened_of(state: &AppState, id: i64) -> Res<(Stored, Account, crypt::Opened)> {
    let (stored, account, raw) = raw_of(state, id).await?;
    let o = opened(state, raw)?;
    Ok((stored, account, o))
}

/// Открытое письмо для экрана.
#[derive(Serialize)]
pub struct LetterView {
    id: i64,
    /// Адрес ящика, в котором письмо.
    account: String,
    /// Назначение папки: inbox, sent, drafts…
    role: String,
    /// Папка на сервере — «В папку…» её не предлагает.
    folder: String,
    flags: Flags,
    /// Письмо рассылки: её имя и как от неё отписаться.
    list: Option<ListView>,
    /// Зашифровано ли, подписано ли и чьим ключом.
    seal: Seal,
    /// Подпись верна, а ключ отправителя подтверждён при встрече (verified) или сменился после проверки (changed).
    trust: Option<crypt::Trust>,
    /// Письмо — перенос своего ключа из другой программы (Autocrypt Setup Message).
    setup: Option<SetupView>,
    #[serde(flatten)]
    letter: Letter,
}

/// Перенос ключа в письме: первые цифры кода и нынешний ключ ящика (его заменит ключ из письма).
#[derive(Serialize)]
pub struct SetupView {
    begin: Option<String>,
    /// Отпечаток нынешнего ключа ящика группами по четыре знака.
    own: Option<String>,
}

/// Рассылка письма для экрана.
#[derive(Serialize)]
pub struct ListView {
    name: String,
    /// Как отписаться: one_click — одним запросом, mail — письмом, web — на странице; `None` — рассылка не сообщила.
    way: Option<&'static str>,
    /// Куда уйдёт письмо с отпиской (для `mail`).
    to: Option<String>,
    /// Когда отписались — на этом или другом устройстве.
    unsubscribed: Option<i64>,
}

/// Запись «отписались от рассылки» — на все устройства.
const UNSUBSCRIBED: &str = "unsubscribed";

#[derive(Serialize, serde::Deserialize)]
struct Unsubscribed {
    account: String,
    list: String,
    at: i64,
}

fn unsub_id(account: &str, list: &str) -> String {
    format!("{account}/{list}")
}

fn list_view(state: &AppState, s: &Stored) -> Res<Option<ListView>> {
    let Some(name) = s.list.clone() else { return Ok(None) };
    let way = s.unsubscribe.as_deref().and_then(|u| lists::way(u, s.one_click));
    let unsubscribed = state.store()?.get::<Unsubscribed>(UNSUBSCRIBED, &unsub_id(&s.account, &name)).map_err(err)?.map(|u| u.at);
    Ok(Some(ListView {
        name,
        way: way.as_ref().map(|w| match w {
            Unsubscribe::OneClick(_) => "one_click",
            Unsubscribe::Mail { .. } => "mail",
            Unsubscribe::Web(_) => "web",
        }),
        to: match way {
            Some(Unsubscribe::Mail { to, .. }) => Some(to),
            _ => None,
        },
        unsubscribed,
    }))
}

/// Открыть письмо. Непрочитанное помечается прочитанным — на устройстве сразу, на сервере очередью.
/// Картинки из интернета: `images` — их попросили показать; `auto` — по настройке они показываются сразу,
/// кроме писем в «Спаме» (там — только по кнопке).
#[tauri::command]
pub async fn letter_open(state: State<'_, AppState>, mail: State<'_, Mail>, id: i64, images: bool, auto: Option<bool>) -> Res<LetterView> {
    let (stored, account, o) = opened_of(&state, id).await?;
    let images = images || (auto.unwrap_or(false) && stored.role != Role::Junk);
    let mut flags = stored.flags;
    if !flags.seen {
        flags = queue::flag(state.store()?.conn(), &stored, "\\Seen", true).map_err(err)?;
        mail.jobs();
    }
    let list = list_view(&state, &stored)?;
    let letter = letter::parse(&o.raw, images);
    let (trust, setup) = {
        let st = state.store()?;
        let trust = match &o.seal.signature {
            Some(crypt::Signature::Valid { fingerprint }) => crypt::trust(&st, &letter.from.addr, fingerprint),
            _ => None,
        };
        // Перенос ключа — только письмо ящика самому себе (так велит Autocrypt).
        let me = account.email.trim().to_lowercase();
        let setup = yashik_core::setup::info(&o.raw).filter(|i| i.from == me && i.to.contains(&me)).map(|i| SetupView {
            begin: i.begin,
            own: st.get::<crypt::OwnKey>(crypt::KEY, &stored.account).ok().flatten().map(|k| crypt::pretty(&k.fingerprint)),
        });
        (trust, setup)
    };
    Ok(LetterView { id, account: account.email.clone(), role: maildb::role_code(stored.role).to_string(), folder: stored.folder.clone(), flags, list, seal: o.seal, trust, setup, letter })
}

/// Письмо цепочки для экрана: кто, когда, начало текста; целиком его открывает `letter_open`.
#[derive(Serialize)]
pub struct ThreadLetter {
    id: i64,
    /// Адрес ящика, в котором письмо.
    account: String,
    role: String,
    date: i64,
    from: letter::Person,
    /// Кому и копия — именами, одной строкой.
    recipients: String,
    subject: String,
    flags: Flags,
    attachments: bool,
    snippet: String,
}

/// Цепочка письма: все её письма от первого к последнему (из «Корзины» и «Спама» — только оттуда).
#[tauri::command]
pub fn thread_open(state: State<'_, AppState>, id: i64) -> Res<Vec<ThreadLetter>> {
    let st = state.store()?;
    let items = maildb::thread(st.conn(), id).map_err(err)?;
    if items.is_empty() {
        return Err("Письма уже нет — обновите список".into());
    }
    let accounts: Vec<Account> = st.list(account::KIND).map_err(err)?;
    let email = |id: &str| accounts.iter().find(|a| account::id_of(&a.email) == id).map_or_else(|| id.to_string(), |a| a.email.clone());
    Ok(items
        .into_iter()
        .map(|i| ThreadLetter {
            id: i.id,
            account: email(&i.account),
            role: i.role,
            date: i.date,
            from: letter::Person { name: i.from_name, addr: i.from_addr },
            recipients: i.recipients,
            subject: i.subject,
            flags: i.flags,
            attachments: i.attachments,
            snippet: i.snippet,
        })
        .collect())
}

/// Ссылка из письма — в браузере; только http, https и mailto.
#[tauri::command]
pub fn letter_link(app: AppHandle, url: String) -> Res<()> {
    let ok = ["https://", "http://", "mailto:"].iter().any(|p| url.to_ascii_lowercase().starts_with(p)) && !url.chars().any(|c| c.is_whitespace());
    if !ok {
        return Err("Такую ссылку «Ящик» не открывает".into());
    }
    use tauri_plugin_opener::OpenerExt;
    app.opener().open_url(url, None::<&str>).map_err(err)
}

/// Имя файла от отправителя — безопасное: без путей и запрещённых знаков, не имя устройства Windows
/// (`CON`, `NUL`…) и не длиннее, чем позволяют файловые системы (255 байт). Возвращает основу и расширение.
fn safe_name(name: &str) -> (String, String) {
    const BIDI: [char; 12] = ['\u{200E}', '\u{200F}', '\u{061C}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}'];
    let cleaned: String = name.chars().filter(|c| !BIDI.contains(c)).map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '_' } else { c }).collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    let (stem, ext) = match trimmed.rsplit_once('.') {
        Some((s, e)) if !s.trim().is_empty() && !e.is_empty() && e.chars().count() <= 16 => (s.trim(), format!(".{e}")),
        _ => (trimmed, String::new()),
    };
    // 100 знаков — с запасом: кириллица занимает два байта, а к имени ещё прибавится « (2)».
    let mut stem: String = stem.chars().take(100).collect::<String>().trim_end().to_string();
    if stem.is_empty() {
        stem = "вложение".into();
    }
    const DEVICES: [&str; 22] = ["CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"];
    if DEVICES.iter().any(|d| stem.split('.').next().is_some_and(|first| first.trim().eq_ignore_ascii_case(d))) {
        stem.insert(0, '_');
    }
    (stem, ext)
}

/// Записать новый файл в папку: имя не перезаписывает существующий файл — «имя (2).pdf» и дальше.
fn save_new(dir: &std::path::Path, name: &str, data: &[u8]) -> Res<std::path::PathBuf> {
    std::fs::create_dir_all(dir).map_err(err)?;
    let (stem, ext) = safe_name(name);
    // Новый файл, а не поверх существующего: create_new не перезапишет, даже если файл появился только что.
    let mut n = 1;
    loop {
        let path = dir.join(if n == 1 { format!("{stem}{ext}") } else { format!("{stem} ({n}){ext}") });
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                use std::io::Write;
                f.write_all(data).map_err(|e| format!("Не удалось сохранить: {e}"))?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(e) => return Err(format!("Не удалось сохранить: {e}")),
        }
    }
}

/// Сохранить в «Загрузки» и показать файл в папке (на компьютере).
fn save_download(app: &AppHandle, name: &str, data: &[u8]) -> Res<String> {
    let dir = app.path().download_dir().map_err(|_| "Не найдена папка «Загрузки»".to_string())?;
    let path = save_new(&dir, name, data)?;
    #[cfg(desktop)]
    {
        use tauri_plugin_opener::OpenerExt;
        let _ = app.opener().reveal_item_in_dir(&path);
    }
    Ok(path.to_string_lossy().into_owned())
}

/// Сохранить вложение в «Загрузки» (имя не перезаписывает существующий файл) и показать его в папке.
#[tauri::command]
pub async fn attachment_save(app: AppHandle, state: State<'_, AppState>, id: i64, index: usize) -> Res<String> {
    let (_, _, o) = opened_of(&state, id).await?;
    let (name, _, data) = letter::attachment(&o.raw, index).ok_or("Вложения нет")?;
    save_download(&app, &name, &data)
}

/// Папка открытых вложений: у каждого вложения своя подпапка, чтобы имя осталось как в письме. Чистится при
/// каждом запуске «Ящика».
#[cfg(desktop)]
fn opened_dir(app: &AppHandle) -> Res<std::path::PathBuf> {
    Ok(app.path().app_cache_dir().map_err(err)?.join("opened"))
}

/// Убрать вложения, открытые при прошлом запуске (файл, который ещё открыт в другой программе, останется).
pub fn clean_opened(app: &AppHandle) {
    #[cfg(desktop)]
    if let Ok(dir) = opened_dir(app) {
        let _ = std::fs::remove_dir_all(dir);
    }
    #[cfg(mobile)]
    let _ = app;
}

/// Открыть вложение программой, которая открывает такие файлы (на компьютере). Файл — только для чтения:
/// правки в нём не потеряются молча, программа предложит сохранить копию. Файлы, которые запускают
/// программу (.exe, .bat, .js…), не открываются — только «Сохранить».
#[tauri::command]
pub async fn attachment_open(app: AppHandle, state: State<'_, AppState>, id: i64, index: usize) -> Res<()> {
    #[cfg(mobile)]
    {
        let _ = (app, state, id, index);
        Err("На телефоне вложение можно сохранить в «Загрузки»".into())
    }
    #[cfg(desktop)]
    {
        use tauri_plugin_opener::OpenerExt;
        let (_, _, o) = opened_of(&state, id).await?;
        let (name, _, data) = letter::attachment(&o.raw, index).ok_or("Вложения нет")?;
        if letter::runs_code(&name) {
            return Err(format!("«{name}» запускает программу — такие файлы «Ящик» не открывает. Если доверяете отправителю, сохраните его и откройте сами"));
        }
        let dir = opened_dir(&app)?.join(yashik_core::new_id().map_err(err)?);
        let path = save_new(&dir, &name, &data)?;
        if let Ok(meta) = std::fs::metadata(&path) {
            let mut perm = meta.permissions();
            perm.set_readonly(true);
            let _ = std::fs::set_permissions(&path, perm);
        }
        app.opener().open_path(path.to_string_lossy(), None::<&str>).map_err(|e| format!("Не удалось открыть: {e}"))
    }
}

/// Сохранить письмо целиком файлом .eml в «Загрузки» — его откроет любая почтовая программа. Зашифрованное
/// сохраняется как пришло, зашифрованным.
#[tauri::command]
pub async fn letter_save(app: AppHandle, state: State<'_, AppState>, id: i64) -> Res<String> {
    let (stored, _, raw) = raw_of(&state, id).await?;
    let subject = if stored.encrypted || stored.subject.trim().is_empty() { "Письмо".to_string() } else { stored.subject.clone() };
    save_download(&app, &format!("{subject}.eml"), &raw)
}

/// Удалить письмо: в «Корзину», а из «Корзины» — насовсем. Из списка оно пропадает сразу, на сервер
/// удаление уходит очередью — и без связи тоже.
#[tauri::command]
pub fn letter_delete(state: State<'_, AppState>, mail: State<'_, Mail>, id: i64) -> Res<Vec<i64>> {
    let (stored, _, _) = locate(&state, id)?;
    // На сервер — через несколько секунд: пока на экране «Отменить», удаление можно отменить.
    let job = queue::delete_at(state.store()?.conn(), &stored, yashik_core::mailsync::now() + queue::UNDO_SECS).map_err(err)?;
    mail.jobs();
    Ok(vec![job])
}

/// «Отменить» удаление или перенос: действия, которые ещё не ушли на сервер, снимаются, письма возвращаются в
/// список. Возвращает, сколько отменено (0 — уже поздно: действие началось).
#[tauri::command]
pub fn letters_undo(state: State<'_, AppState>, jobs: Vec<i64>) -> Res<usize> {
    queue::undo(state.store()?.conn(), &jobs).map_err(err)
}

/// Поставить или снять отметку: `seen` — прочитано, `flagged` — важное.
#[tauri::command]
pub fn letter_flag(state: State<'_, AppState>, mail: State<'_, Mail>, id: i64, flag: String, on: bool) -> Res<Flags> {
    let (stored, _, _) = locate(&state, id)?;
    let imap_flag = match flag.as_str() {
        "seen" => "\\Seen",
        "flagged" => "\\Flagged",
        _ => return Err("неизвестная отметка".into()),
    };
    let flags = queue::flag(state.store()?.conn(), &stored, imap_flag, on).map_err(err)?;
    mail.jobs();
    Ok(flags)
}

/// Новое письмо: от ящика, показанного переключателем ящиков, а без него — от первого (на экране его можно сменить).
#[tauri::command]
pub fn compose_new(state: State<'_, AppState>, account: Option<String>) -> Res<Draft> {
    let st = state.store()?;
    let all = st.list::<Account>(account::KIND).map_err(err)?;
    let chosen = account.and_then(|id| all.iter().position(|a| account::id_of(&a.email) == id)).unwrap_or(0);
    let first = all.into_iter().nth(chosen).ok_or("Сначала подключите ящик: Настройки → Ящики")?;
    let id = account::id_of(&first.email);
    let body = yashik_core::templates::with_signature("", &yashik_core::templates::signature(&st, &id));
    Ok(Draft { account: id, body, ..Default::default() })
}

/// Ответ, ответ всем или пересылка письма: `mode` — reply, all, forward.
#[tauri::command]
pub async fn compose_reply(state: State<'_, AppState>, id: i64, mode: String) -> Res<Draft> {
    let (_, account, o) = opened_of(&state, id).await?;
    let l = letter::parse(&o.raw, false);
    let mut draft = match mode.as_str() {
        "forward" => compose::forward(&l, &account, id),
        "all" => compose::reply(&l, &account, id, true),
        _ => compose::reply(&l, &account, id, false),
    };
    // Пересылка — с вложениями письма: в новом письме их видно, лишние можно убрать.
    if mode == "forward" {
        draft.files = attachments_of(&state, &o.raw)?;
    }
    // Подпись — после текста, перед цитатой.
    let sig = yashik_core::templates::signature(&*state.store()?, &draft.account);
    let body = yashik_core::templates::with_signature(&draft.body, &sig);
    // На зашифрованное письмо — и ответ зашифрованный (если ключи у всех есть: это проверит экран письма).
    Ok(Draft { encrypt: o.seal.encrypted && o.seal.error.is_none(), body, ..draft })
}

/// Продолжить черновик из папки «Черновики».
#[tauri::command]
pub async fn compose_draft(state: State<'_, AppState>, id: i64) -> Res<Draft> {
    let (_, account, o) = opened_of(&state, id).await?;
    if let Some(error) = &o.seal.error {
        return Err(format!("Черновик зашифрован и не открылся: {error}"));
    }
    let files = attachments_of(&state, &o.raw)?;
    Ok(Draft { encrypt: o.seal.encrypted, files, ..compose::from_draft(&letter::parse(&o.raw, false), &account, id) })
}

/// Ящик письма и его вложения (файлы из базы — добавленные, а у пересылки и черновика — их собственные).
async fn prepare(state: &AppState, draft: &Draft) -> Res<(Account, Vec<(String, String, Vec<u8>)>)> {
    let st = state.store()?;
    let account: Account = st.get(account::KIND, &draft.account).map_err(err)?.ok_or("Ящик отправителя отключён — выберите другой")?;
    let files = files::load(st.conn(), &draft.files)?;
    Ok((account, files))
}

/// Вложения письма — файлами нового письма: их видно в письме и можно убрать по одному.
fn attachments_of(state: &AppState, raw: &[u8]) -> Res<Vec<FileRef>> {
    let all = letter::attachments(raw);
    let st = state.store()?;
    all.into_iter().map(|(name, mime, data)| files::add(st.conn(), &name, &mime, &data)).collect()
}

/// Имя из заголовка запроса: в кодировке URL (%D0%BE…), как его передаёт экран.
fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Вложить файл в новое письмо: содержимое — телом запроса (без JSON, так быстрее для больших файлов), имя
/// и тип — в заголовках `x-name` (в кодировке URL) и `x-mime`.
#[tauri::command]
pub fn compose_attach(state: State<'_, AppState>, request: tauri::ipc::Request<'_>) -> Res<FileRef> {
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else {
        return Err("Файл не дошёл — попробуйте ещё раз".into());
    };
    let header = |k: &str| request.headers().get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    files::add(state.store()?.conn(), &url_decode(&header("x-name")), &header("x-mime"), data)
}

/// Вложить файлы с диска (их перетащили в окно письма на компьютере).
#[tauri::command]
pub fn compose_attach_paths(state: State<'_, AppState>, paths: Vec<String>) -> Res<Vec<FileRef>> {
    let mut out = Vec::new();
    for p in paths {
        let path = std::path::Path::new(&p);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.clone());
        let meta = std::fs::metadata(path).map_err(|e| format!("«{name}» не открылся: {e}"))?;
        if meta.is_dir() {
            return Err(format!("«{name}» — папка: вложить можно только файлы (папку можно сжать в ZIP)"));
        }
        if meta.len() > files::MAX_FILE as u64 {
            return Err(format!("«{name}» больше 50 МБ — такие письма почтовые серверы не принимают; лучше дать ссылку на файл"));
        }
        // Файл читается до блокировки базы: большой файл не задерживает остальное.
        let data = std::fs::read(path).map_err(|e| format!("«{name}» не прочитался: {e}"))?;
        out.push(files::add(state.store()?.conn(), &name, "", &data)?);
    }
    Ok(out)
}

/// Убрать вложение из нового письма.
#[tauri::command]
pub fn compose_detach(state: State<'_, AppState>, id: String) -> Res<()> {
    files::remove(state.store()?.conn(), &id).map_err(err)
}

/// Шифрование письма: заголовок Autocrypt своего ключа, а если письмо шифруется — ключи получателей (скрытой
/// копии — отдельно) и свой. `draft_only` — черновик: шифруется только себе.
fn crypt_for(state: &AppState, account: &Account, draft: &Draft, draft_only: bool) -> Res<Crypt> {
    let st = state.store()?;
    let own = crypt::own_key(&st, &draft.account);
    let autocrypt = if draft_only { None } else { own.as_ref().and_then(|(_, k)| crypt::autocrypt(&account.email, k).ok()) };
    if !draft.encrypt {
        return Ok(Crypt { autocrypt, lock: None });
    }
    let (_, signer) = own.ok_or("Чтобы шифровать письма, создайте ключ ящика: Настройки → Шифрование")?;
    if draft_only {
        return Ok(Crypt { autocrypt, lock: Some(Lock { to: vec![], hidden: vec![], signer }) });
    }
    let mut missing = Vec::new();
    let mut keys = |list: &str| -> Res<Vec<crypt::SignedPublicKey>> {
        let mut out = Vec::new();
        for p in compose::parse_addresses(list)? {
            if p.addr.eq_ignore_ascii_case(&account.email) {
                continue;
            }
            match crypt::peer(&st, &p.addr) {
                Some((_, k)) => out.push(k),
                None => missing.push(p.addr.clone()),
            }
        }
        Ok(out)
    };
    let to = [keys(&draft.to)?, keys(&draft.cc)?].concat();
    let hidden = keys(&draft.bcc)?;
    if !missing.is_empty() {
        return Err(format!("Нет ключа шифрования у {}: письмо не зашифровать. Выключите шифрование или дождитесь письма от них из программы с Autocrypt", missing.join(", ")));
    }
    Ok(Crypt { autocrypt, lock: Some(Lock { to, hidden, signer }) })
}

/// Можно ли зашифровать письмо этим получателям: есть ли свой ключ, у кого нет ключа, все ли просят шифровать,
/// у кого ключ сменился после проверки при встрече.
#[derive(Serialize)]
pub struct KeysView {
    own: bool,
    missing: Vec<String>,
    mutual: bool,
    changed: Vec<String>,
}

#[tauri::command]
pub fn compose_keys(state: State<'_, AppState>, account: String, to: String, cc: String, bcc: String) -> Res<KeysView> {
    let st = state.store()?;
    let id = account::id_of(&account);
    let own = crypt::own_key(&st, &id).is_some();
    let email: Option<Account> = st.get(account::KIND, &id).map_err(err)?;
    let mine = email.map(|a| a.email).unwrap_or_default();
    let mut missing = Vec::new();
    let mut changed = Vec::new();
    let mut mutual = true;
    let mut any = false;
    for list in [&to, &cc, &bcc] {
        for p in compose::parse_addresses(list).unwrap_or_default() {
            if p.addr.eq_ignore_ascii_case(&mine) {
                continue;
            }
            any = true;
            match crypt::peer(&st, &p.addr) {
                Some((peer, _)) => {
                    mutual &= peer.mutual;
                    if crypt::trust(&st, &peer.addr, &peer.fingerprint) == Some(crypt::Trust::Changed) {
                        changed.push(p.addr);
                    }
                }
                None => missing.push(p.addr),
            }
        }
    }
    Ok(KeysView { own, missing, mutual: any && mutual, changed })
}

/// Черновик, который заменяет новое письмо, был запланирован «отправить позже» — отменить: иначе другое
/// устройство отправит прежний вариант.
fn cancel_replaced_plan(state: &AppState, draft: &Draft) -> Res<()> {
    let Some(old) = draft.replaces else { return Ok(()) };
    let mut st = state.store()?;
    let mid = maildb::stored(st.conn(), old).map_err(err)?.and_then(|s| s.message_id);
    if let Some(mid) = mid {
        yashik_core::later::cancel_later(&mut st, &draft.account, &mid)?;
    }
    Ok(())
}

/// Где письмо на сервере и в базе — для действий после отправки.
fn spot(state: &AppState, id: Option<i64>) -> Res<Option<Spot>> {
    let Some(id) = id else { return Ok(None) };
    Ok(maildb::stored(state.store()?.conn(), id).map_err(err)?.as_ref().map(Spot::of))
}

/// Итог отправки: `queued` — связи нет, письмо ждёт в очереди и уйдёт, когда она появится.
#[derive(Serialize)]
pub struct Sent {
    queued: bool,
}

/// Отправить письмо. Нет связи — письмо ждёт в очереди. Копия — в «Отправленных» (если сервер не положил
/// её сам), у исходного письма — «отвечено», заменённый черновик стирается.
#[tauri::command]
pub async fn compose_send(state: State<'_, AppState>, mail: State<'_, Mail>, draft: Draft) -> Res<Sent> {
    send_draft(&state, &mail, &draft).await
}

async fn send_draft(state: &AppState, mail: &Mail, draft: &Draft) -> Res<Sent> {
    let (account, files) = prepare(state, draft).await?;
    let crypt = crypt_for(state, &account, draft, false)?;
    cancel_replaced_plan(state, draft)?;
    let (built, copy) = compose::build_both(&account, draft, &files, now(), &crypt)?;
    let after = {
        let st = state.store()?;
        After {
            sent: maildb::folder_with_role(st.conn(), &draft.account, Role::Sent).map_err(err)?,
            drafts: maildb::folder_with_role(st.conn(), &draft.account, Role::Drafts).map_err(err)?,
            ..Default::default()
        }
    };
    let after = After { answered: spot(state, draft.answers)?, replaces: spot(state, draft.replaces)?, ..after };
    let queued = match compose::send(&account, &built).await {
        Ok(()) => {
            queue::after_send(state.store()?.conn(), &draft.account, &built.message_id, &copy, &after).map_err(err)?;
            false
        }
        Err(yashik_core::imap::Error::Network(_)) => {
            queue::queue_send(state.store()?.conn(), &draft.account, draft.subject.trim(), &built, &copy, after).map_err(err)?;
            true
        }
        Err(e) => return Err(e.to_string()),
    };
    mail.jobs();
    crate::spell::heard(&draft.subject, &draft.html.as_deref().map(compose::html_text).unwrap_or_else(|| draft.body.clone()));
    Ok(Sent { queued })
}

/// Итог отписки: done — рассылка приняла запрос; sent — ушло письмо с отпиской (`queued` — уйдёт, когда
/// появится связь); web — открыта страница рассылки, отписка — там.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UnsubscribeResult {
    Done,
    Sent { to: String, queued: bool },
    Web,
}

/// Отписаться от рассылки письма: одним запросом, если рассылка это умеет; не вышло — письмом (от ящика,
/// куда она приходит); и только если иначе нельзя — на её странице.
#[tauri::command]
pub async fn letter_unsubscribe(app: AppHandle, state: State<'_, AppState>, mail: State<'_, Mail>, id: i64) -> Res<UnsubscribeResult> {
    let (stored, _, _) = locate(&state, id)?;
    let name = stored.list.clone().ok_or("Это письмо — не из рассылки")?;
    let ways = stored.unsubscribe.as_deref().map(|u| lists::ways(u, stored.one_click)).unwrap_or_default();
    if ways.is_empty() {
        return Err("Рассылка не сообщила, как от неё отписаться: поищите ссылку «Отписаться» в конце письма".into());
    }
    let mut failed = None;
    let mut result = None;
    for way in ways {
        match way {
            Unsubscribe::OneClick(url) => match tauri::async_runtime::spawn_blocking(move || lists::one_click(&url)).await.map_err(err)? {
                Ok(()) => result = Some(UnsubscribeResult::Done),
                Err(e) => failed = Some(e),
            },
            Unsubscribe::Mail { to, subject, body } => {
                let draft = Draft { account: stored.account.clone(), to: to.clone(), subject, body, ..Default::default() };
                match send_draft(&state, &mail, &draft).await {
                    Ok(sent) => result = Some(UnsubscribeResult::Sent { to, queued: sent.queued }),
                    Err(e) => failed = Some(e),
                }
            }
            Unsubscribe::Web(url) => {
                letter_link(app.clone(), url)?;
                return Ok(UnsubscribeResult::Web);
            }
        }
        if result.is_some() {
            break;
        }
    }
    let Some(result) = result else { return Err(failed.unwrap_or_else(|| "Не получилось отписаться".into())) };
    let rec = Unsubscribed { account: stored.account.clone(), list: name.clone(), at: now() };
    state.store()?.put(UNSUBSCRIBED, &unsub_id(&stored.account, &name), &rec).map_err(err)?;
    Ok(result)
}

/// Отложить письмо до `until` (секунды Unix): вернётся в свою папку непрочитанным — на любом устройстве.
#[tauri::command]
pub fn letter_snooze(state: State<'_, AppState>, mail: State<'_, Mail>, id: i64, until: i64) -> Res<()> {
    let (stored, _, _) = locate(&state, id)?;
    if until <= now() {
        return Err("Выберите время в будущем".into());
    }
    yashik_core::later::snooze(&mut *state.store()?, &stored, until)?;
    mail.jobs();
    Ok(())
}

/// Вернуть отложенное письмо сейчас.
#[tauri::command]
pub fn letter_unsnooze(state: State<'_, AppState>, mail: State<'_, Mail>, account: String, message_id: String) -> Res<()> {
    yashik_core::later::unsnooze(&mut *state.store()?, &account::id_of(&account), &message_id)?;
    mail.wake();
    Ok(())
}

/// Отправить позже — в `at` (секунды Unix). Письмо ждёт в «Черновиках»; отправит это устройство, а если
/// оно будет выключено — любое другое, без двойной отправки.
#[tauri::command]
pub async fn compose_send_later(state: State<'_, AppState>, mail: State<'_, Mail>, draft: Draft, at: i64) -> Res<i64> {
    if at <= now() {
        return Err("Выберите время в будущем".into());
    }
    let (account, files) = prepare(&state, &draft).await?;
    let crypt = crypt_for(&state, &account, &draft, false)?;
    cancel_replaced_plan(&state, &draft)?;
    let (built, copy) = compose::build_both(&account, &draft, &files, at, &crypt)?;
    let after = {
        let st = state.store()?;
        After {
            sent: maildb::folder_with_role(st.conn(), &draft.account, Role::Sent).map_err(err)?,
            drafts: maildb::folder_with_role(st.conn(), &draft.account, Role::Drafts).map_err(err)?,
            ..Default::default()
        }
    };
    let after = After { answered: spot(&state, draft.answers)?, replaces: spot(&state, draft.replaces)?, ..after };
    yashik_core::later::send_later(&mut *state.store()?, &draft.account, draft.subject.trim(), &built, &copy, at, after)?;
    mail.jobs();
    Ok(at)
}

/// Отменить «отправить позже»: письмо остаётся обычным черновиком.
#[tauri::command]
pub fn later_cancel(state: State<'_, AppState>, account: String, message_id: String) -> Res<()> {
    yashik_core::later::cancel_later(&mut *state.store()?, &account::id_of(&account), &message_id)
}

/// Сохранить черновик в «Черновики» ящика (он виден и в других почтовых программах). Без связи — очередью.
#[tauri::command]
pub async fn compose_save(state: State<'_, AppState>, mail: State<'_, Mail>, draft: Draft) -> Res<()> {
    let (account, files) = prepare(&state, &draft).await?;
    // Черновик зашифрованного письма — зашифрован себе: на сервере его текста не прочитать.
    let crypt = crypt_for(&state, &account, &draft, true)?;
    cancel_replaced_plan(&state, &draft)?;
    let built = compose::build(&account, &draft, &files, false, now(), &crypt)?;
    {
        let st = state.store()?;
        let folder = maildb::folder_with_role(st.conn(), &draft.account, Role::Drafts).map_err(err)?.ok_or("У ящика нет папки «Черновики» — обновите почту и попробуйте снова")?;
        let old = match draft.replaces {
            Some(id) => maildb::stored(st.conn(), id).map_err(err)?,
            None => None,
        };
        queue::save_draft(st.conn(), &draft.account, &folder, draft.subject.trim(), &built.raw, old.as_ref()).map_err(err)?;
    }
    mail.jobs();
    Ok(())
}

/// Итог действия с письмами: сколько затронуто и, если его можно отменить (удаление, перенос), — номера
/// действий для «Отменить».
#[derive(Serialize)]
pub struct Acted {
    n: usize,
    undo: Vec<i64>,
}

/// Действие с письмами списка: read, unread, flag, unflag, delete, spam, notspam, move (в папку `folder`).
/// `place` — место списка: строка там — вся цепочка в этом месте, действие — со всеми её письмами; без
/// `place` (поиск по всей почте) — с самими письмами. Удаление и перенос уходят на сервер через несколько
/// секунд — пока их можно отменить.
#[tauri::command]
pub fn letters_act(state: State<'_, AppState>, mail: State<'_, Mail>, ids: Vec<i64>, place: Option<crate::mail::Where>, action: String, folder: Option<String>) -> Res<Acted> {
    let st = state.store()?;
    let db = st.conn();
    let place = place.map(crate::mail::place_of).transpose()?;
    let mut all: Vec<i64> = Vec::new();
    for id in ids {
        match &place {
            Some(p) => all.extend(maildb::row_ids(db, p, id).map_err(err)?),
            None => all.push(id),
        }
    }
    all.sort_unstable();
    all.dedup();
    let letters: Vec<Stored> = all.iter().filter_map(|id| maildb::stored(db, *id).ok().flatten()).collect();
    if letters.is_empty() {
        return Err("Писем уже нет — обновите список".into());
    }
    let to_role = |s: &Stored, role: Role, name: &str| -> Res<String> {
        maildb::folder_with_role(db, &s.account, role).map_err(err)?.ok_or_else(|| format!("У ящика нет папки «{name}»"))
    };
    let later = yashik_core::mailsync::now() + queue::UNDO_SECS;
    let mut undo = Vec::new();
    let n = match action.as_str() {
        "read" => queue::flag_many(db, &letters, "\\Seen", true).map_err(err)?,
        "unread" => queue::flag_many(db, &letters, "\\Seen", false).map_err(err)?,
        "flag" => queue::flag_many(db, &letters, "\\Flagged", true).map_err(err)?,
        "unflag" => queue::flag_many(db, &letters, "\\Flagged", false).map_err(err)?,
        "delete" => {
            for s in &letters {
                undo.push(queue::delete_at(db, s, later).map_err(err)?);
            }
            letters.len()
        }
        "spam" | "notspam" => {
            // Сначала — куда каждое письмо (у каждого ящика своя папка), потом переносы: если у какого-то ящика
            // папки нет, не переносится ничего.
            let (role, name) = if action == "spam" { (Role::Junk, "Спам") } else { (Role::Inbox, "Входящие") };
            let targets = letters.iter().map(|s| to_role(s, role, name)).collect::<Res<Vec<String>>>()?;
            for (s, to) in letters.iter().zip(&targets) {
                undo.extend(queue::move_to_at(db, s, to, later).map_err(err)?);
            }
            letters.len()
        }
        "move" => {
            let to = folder.filter(|f| !f.is_empty()).ok_or("Выберите папку")?;
            if letters.iter().any(|s| s.account != letters[0].account) {
                return Err("В папку переносятся письма одного ящика: у каждого ящика свои папки".into());
            }
            for s in &letters {
                undo.extend(queue::move_to_at(db, s, &to, later).map_err(err)?);
            }
            letters.len()
        }
        _ => return Err("неизвестное действие".into()),
    };
    drop(st);
    mail.jobs();
    Ok(Acted { n, undo })
}

/// Отметить прочитанными все письма места (`lists` — как у списка: только рассылки, без них или все).
#[tauri::command]
pub fn folder_read_all(state: State<'_, AppState>, mail: State<'_, Mail>, place: crate::mail::Where, lists: Option<bool>, account: Option<String>) -> Res<usize> {
    let st = state.store()?;
    let db = st.conn();
    let place = crate::mail::place_of(place)?;
    let ids = maildb::unread_ids(db, &place, lists, account.as_deref()).map_err(err)?;
    let letters: Vec<Stored> = ids.iter().filter_map(|id| maildb::stored(db, *id).ok().flatten()).collect();
    let n = queue::flag_many(db, &letters, "\\Seen", true).map_err(err)?;
    drop(st);
    mail.jobs();
    Ok(n)
}

/// Папка, куда можно перенести письмо.
#[derive(Serialize)]
pub struct Target {
    name: String,
    title: String,
    role: String,
}

/// Папки ящика, куда можно перенести письма (все, кроме «Черновиков»).
#[tauri::command]
pub fn move_targets(state: State<'_, AppState>, account: String) -> Res<Vec<Target>> {
    let id = account::id_of(&account);
    Ok(maildb::move_targets(state.store()?.conn(), &id).map_err(err)?.into_iter().map(|(name, title, role)| Target { name, title, role }).collect())
}

/// Подсказки «Кому» — только из переписки.
#[tauri::command]
pub fn contacts(state: State<'_, AppState>, prefix: String) -> Res<Vec<maildb::Contact>> {
    maildb::contacts(state.store()?.conn(), &prefix, 8).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::{safe_name, url_decode};

    #[test]
    fn names_come_url_encoded() {
        assert_eq!(url_decode("%D0%BE%D1%82%D1%87%D1%91%D1%82%20(1).pdf"), "отчёт (1).pdf");
        assert_eq!(url_decode("plain.txt"), "plain.txt");
        assert_eq!(url_decode("100%25 %ZZ%"), "100% %ZZ%");
    }

    #[test]
    fn names_from_senders_stay_inside_the_folder() {
        let name = |n: &str| {
            let (stem, ext) = safe_name(n);
            format!("{stem}{ext}")
        };
        assert_eq!(safe_name("отчёт.pdf"), ("отчёт".into(), ".pdf".into()));
        assert_eq!(name("../../.bashrc"), "_.._.bashrc");
        assert_eq!(name("C:\\Windows\\evil.exe"), "C__Windows_evil.exe");
        assert_eq!(name("  ..  "), "вложение");
        assert_eq!(name(".pdf"), "pdf");
        assert_eq!(name("CON.txt"), "_CON.txt");
        assert_eq!(name("nul"), "_nul");
        assert_eq!(name("console.txt"), "console.txt");
        // Знак смены направления не прячет настоящее расширение: файл сохранится как «счётfdp.exe».
        assert_eq!(safe_name("счёт\u{202E}fdp.exe"), ("счётfdp".into(), ".exe".into()));
        let (stem, ext) = safe_name(&format!("{}.docx", "я".repeat(300)));
        assert_eq!((stem.chars().count(), ext.as_str()), (100, ".docx"));
        assert!(stem.len() + ext.len() + " (999)".len() <= 255);
    }
}
