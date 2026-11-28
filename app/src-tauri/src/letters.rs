//! Письма: открыть, вложения, удалить, отметить; новое письмо, ответ, пересылка, черновик, отправка.
//! Сеть — в ядре (`yashik_core::remote`, `compose`); здесь — что взять из базы и куда записать итог.

use crate::mail::Mail;
use crate::{err, AppState, Res};
use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use yashik_core::account::{self, Account};
use yashik_core::compose::{self, Draft};
use yashik_core::imap::Role;
use yashik_core::letter::{self, Letter};
use yashik_core::maildb::{self, Flags, Stored};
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
async fn raw_of(state: &AppState, id: i64) -> Res<(Stored, Account, Vec<u8>)> {
    let (stored, account, raw) = locate(state, id)?;
    if let Some(raw) = raw {
        return Ok((stored, account, raw));
    }
    let mut s = remote::session(&account).await.map_err(|e| e.to_string())?;
    let r = remote::fetch(&mut s, &account.imap, &stored.folder, stored.uid).await;
    remote::logout(s).await;
    let raw = r.map_err(|e| e.to_string())?;
    let text = letter::parse(&raw, false).text;
    maildb::save_body(state.store()?.conn_mut(), id, &raw, &text).map_err(err)?;
    Ok((stored, account, raw))
}

/// Открытое письмо для экрана.
#[derive(Serialize)]
pub struct LetterView {
    id: i64,
    /// Адрес ящика, в котором письмо.
    account: String,
    /// Назначение папки: inbox, sent, drafts…
    role: String,
    flags: Flags,
    #[serde(flatten)]
    letter: Letter,
}

/// Открыть письмо. Непрочитанное помечается прочитанным — на устройстве сразу, на сервере в фоне.
#[tauri::command]
pub async fn letter_open(app: AppHandle, state: State<'_, AppState>, id: i64, images: bool) -> Res<LetterView> {
    let (stored, account, raw) = raw_of(&state, id).await?;
    let mut flags = stored.flags;
    if !flags.seen {
        flags.seen = true;
        maildb::set_message_flags(state.store()?.conn(), id, flags).map_err(err)?;
        let (account, folder, uid) = (account.clone(), stored.folder.clone(), stored.uid);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Ok(mut s) = remote::session(&account).await {
                let _ = remote::set_flag(&mut s, &account.imap, &folder, uid, "\\Seen", true).await;
                remote::logout(s).await;
            }
            app.state::<Mail>().wake();
        });
    }
    Ok(LetterView { id, account: account.email.clone(), role: maildb::role_code(stored.role).to_string(), flags, letter: letter::parse(&raw, images) })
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
    let cleaned: String = name.chars().map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '_' } else { c }).collect();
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

/// Сохранить вложение в «Загрузки» (имя не перезаписывает существующий файл) и показать его в папке.
#[tauri::command]
pub async fn attachment_save(app: AppHandle, state: State<'_, AppState>, id: i64, index: usize) -> Res<String> {
    let (_, _, raw) = raw_of(&state, id).await?;
    let (name, _, data) = letter::attachment(&raw, index).ok_or("Вложения нет")?;
    let dir = app.path().download_dir().map_err(|_| "Не найдена папка «Загрузки»".to_string())?;
    std::fs::create_dir_all(&dir).map_err(err)?;
    let (stem, ext) = safe_name(&name);
    // Новый файл, а не поверх существующего: create_new не перезапишет, даже если файл появился только что.
    let mut n = 1;
    let path = loop {
        let path = dir.join(if n == 1 { format!("{stem}{ext}") } else { format!("{stem} ({n}){ext}") });
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                use std::io::Write;
                f.write_all(&data).map_err(|e| format!("Не удалось сохранить: {e}"))?;
                break path;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(e) => return Err(format!("Не удалось сохранить: {e}")),
        }
    };
    #[cfg(desktop)]
    {
        use tauri_plugin_opener::OpenerExt;
        let _ = app.opener().reveal_item_in_dir(&path);
    }
    Ok(path.to_string_lossy().into_owned())
}

/// Удалить письмо: в «Корзину», а из «Корзины» — насовсем.
#[tauri::command]
pub async fn letter_delete(state: State<'_, AppState>, mail: State<'_, Mail>, id: i64) -> Res<()> {
    let (stored, account, _) = locate(&state, id)?;
    let trash = maildb::folder_with_role(state.store()?.conn(), &stored.account, Role::Trash).map_err(err)?;
    let mut s = remote::session(&account).await.map_err(|e| e.to_string())?;
    let r = match trash.filter(|t| stored.role != Role::Trash && *t != stored.folder) {
        Some(t) => remote::move_to(&mut s, &account.imap, &stored.folder, stored.uid, &t).await,
        None => remote::expunge(&mut s, &account.imap, &stored.folder, stored.uid).await,
    };
    remote::logout(s).await;
    r.map_err(|e| e.to_string())?;
    maildb::forget_message(state.store()?.conn_mut(), id).map_err(err)?;
    mail.wake();
    Ok(())
}

/// Поставить или снять отметку: `seen` — прочитано, `flagged` — важное.
#[tauri::command]
pub async fn letter_flag(state: State<'_, AppState>, id: i64, flag: String, on: bool) -> Res<Flags> {
    let (stored, account, _) = locate(&state, id)?;
    let imap_flag = match flag.as_str() {
        "seen" => "\\Seen",
        "flagged" => "\\Flagged",
        _ => return Err("неизвестная отметка".into()),
    };
    let mut s = remote::session(&account).await.map_err(|e| e.to_string())?;
    let r = remote::set_flag(&mut s, &account.imap, &stored.folder, stored.uid, imap_flag, on).await;
    remote::logout(s).await;
    r.map_err(|e| e.to_string())?;
    let mut flags = stored.flags;
    match flag.as_str() {
        "seen" => flags.seen = on,
        _ => flags.flagged = on,
    }
    maildb::set_message_flags(state.store()?.conn(), id, flags).map_err(err)?;
    Ok(flags)
}

/// Новое письмо: от первого ящика (на экране его можно сменить).
#[tauri::command]
pub fn compose_new(state: State<'_, AppState>) -> Res<Draft> {
    let st = state.store()?;
    let first = st.list::<Account>(account::KIND).map_err(err)?.into_iter().next().ok_or("Сначала подключите ящик: Настройки → Ящики")?;
    Ok(Draft { account: account::id_of(&first.email), ..Default::default() })
}

/// Ответ, ответ всем или пересылка письма: `mode` — reply, all, forward.
#[tauri::command]
pub async fn compose_reply(state: State<'_, AppState>, id: i64, mode: String) -> Res<Draft> {
    let (_, account, raw) = raw_of(&state, id).await?;
    let l = letter::parse(&raw, false);
    Ok(match mode.as_str() {
        "forward" => compose::forward(&l, &account, id),
        "all" => compose::reply(&l, &account, id, true),
        _ => compose::reply(&l, &account, id, false),
    })
}

/// Продолжить черновик из папки «Черновики».
#[tauri::command]
pub async fn compose_draft(state: State<'_, AppState>, id: i64) -> Res<Draft> {
    let (_, account, raw) = raw_of(&state, id).await?;
    Ok(compose::from_draft(&letter::parse(&raw, false), &account, id))
}

/// Ящик письма и вложения, которые с ним пересылаются.
async fn prepare(state: &AppState, draft: &Draft) -> Res<(Account, Vec<(String, String, Vec<u8>)>)> {
    let account: Account = state.store()?.get(account::KIND, &draft.account).map_err(err)?.ok_or("Ящик отправителя отключён — выберите другой")?;
    let files = match draft.forward {
        Some(id) => letter::attachments(&raw_of(state, id).await?.2),
        None => Vec::new(),
    };
    Ok((account, files))
}

/// Стереть черновик, который заменило сохранённое или отправленное письмо.
async fn drop_replaced(state: &AppState, draft: &Draft) {
    let Some(old) = draft.replaces else { return };
    let Ok((stored, account, _)) = locate(state, old) else { return };
    if let Ok(mut s) = remote::session(&account).await {
        if remote::expunge(&mut s, &account.imap, &stored.folder, stored.uid).await.is_ok() {
            if let Ok(mut st) = state.store() {
                let _ = maildb::forget_message(st.conn_mut(), old);
            }
        }
        remote::logout(s).await;
    }
}

/// Отправить письмо. Копия — в «Отправленных»: если сервер не положил её туда сам, её кладёт «Ящик».
#[tauri::command]
pub async fn compose_send(state: State<'_, AppState>, mail: State<'_, Mail>, draft: Draft) -> Res<()> {
    let (account, files) = prepare(&state, &draft).await?;
    let built = compose::build(&account, &draft, &files, true, now())?;
    compose::send(&account, &built).await.map_err(|e| e.to_string())?;
    // Дальше — не страшно, если не получится: письмо уже ушло.
    let sent = maildb::folder_with_role(state.store()?.conn(), &draft.account, Role::Sent).ok().flatten();
    if let Ok(mut s) = remote::session(&account).await {
        if let Some(sent) = sent {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            if let Ok(false) = remote::has_message_id(&mut s, &account.imap, &sent, &built.message_id).await {
                let copy = compose::build(&account, &draft, &files, false, now()).map(|b| b.raw).unwrap_or(built.raw.clone());
                let _ = remote::append(&mut s, &account.imap, &sent, "(\\Seen)", &copy).await;
            }
        }
        if let Some(orig) = draft.answers {
            if let Ok((stored, _, _)) = locate(&state, orig) {
                if remote::set_flag(&mut s, &account.imap, &stored.folder, stored.uid, "\\Answered", true).await.is_ok() {
                    let flags = Flags { answered: true, ..stored.flags };
                    let _ = maildb::set_message_flags(state.store()?.conn(), orig, flags);
                }
            }
        }
        remote::logout(s).await;
    }
    drop_replaced(&state, &draft).await;
    mail.wake();
    Ok(())
}

/// Сохранить черновик в папку «Черновики» ящика: он виден и в других почтовых программах.
#[tauri::command]
pub async fn compose_save(state: State<'_, AppState>, mail: State<'_, Mail>, draft: Draft) -> Res<()> {
    let (account, files) = prepare(&state, &draft).await?;
    let folder = maildb::folder_with_role(state.store()?.conn(), &draft.account, Role::Drafts).map_err(err)?.ok_or("У ящика нет папки «Черновики» — обновите почту и попробуйте снова")?;
    let built = compose::build(&account, &draft, &files, false, now())?;
    let mut s = remote::session(&account).await.map_err(|e| e.to_string())?;
    let r = remote::append(&mut s, &account.imap, &folder, "(\\Seen \\Draft)", &built.raw).await;
    remote::logout(s).await;
    r.map_err(|e| e.to_string())?;
    drop_replaced(&state, &draft).await;
    mail.wake();
    Ok(())
}

/// Подсказки «Кому» — только из переписки.
#[tauri::command]
pub fn contacts(state: State<'_, AppState>, prefix: String) -> Res<Vec<maildb::Contact>> {
    maildb::contacts(state.store()?.conn(), &prefix, 8).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::safe_name;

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
        let (stem, ext) = safe_name(&format!("{}.docx", "я".repeat(300)));
        assert_eq!((stem.chars().count(), ext.as_str()), (100, ".docx"));
        assert!(stem.len() + ext.len() + " (999)".len() <= 255);
    }
}
