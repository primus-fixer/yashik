//! Настройки → «Шифрование»: свой ключ у каждого ящика (создать, добавить из другой программы, сохранить
//! открытый или закрытый, удалить) и ключи собеседников, которые пришли в их письмах (Autocrypt).

use crate::{err, AppState, Res};
use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use yashik_core::account::{self, Account};
use yashik_core::crypt::{self, OwnKey, Peer};
use yashik_core::maildb;

fn now() -> i64 {
    yashik_core::mailsync::now()
}

/// Ящик и его ключ.
#[derive(Serialize)]
pub struct KeyBox {
    account: String,
    email: String,
    key: Option<KeyInfo>,
}

#[derive(Serialize)]
pub struct KeyInfo {
    /// Отпечаток группами по четыре знака.
    fingerprint: String,
    created: i64,
}

/// Ключ собеседника.
#[derive(Serialize)]
pub struct PeerView {
    addr: String,
    fingerprint: String,
    /// Просит шифровать.
    mutual: bool,
    at: i64,
}

#[derive(Serialize)]
pub struct CryptStatus {
    boxes: Vec<KeyBox>,
    peers: Vec<PeerView>,
}

#[tauri::command]
pub fn crypt_status(state: State<'_, AppState>) -> Res<CryptStatus> {
    let st = state.store()?;
    let accounts: Vec<Account> = st.list(account::KIND).map_err(err)?;
    let keys: Vec<OwnKey> = st.list(crypt::KEY).map_err(err)?;
    let boxes = accounts
        .iter()
        .map(|a| {
            let id = account::id_of(&a.email);
            let key = keys.iter().find(|k| k.account == id).map(|k| KeyInfo { fingerprint: crypt::pretty(&k.fingerprint), created: k.created });
            KeyBox { account: id, email: a.email.clone(), key }
        })
        .collect();
    let mut peers: Vec<Peer> = st.list(crypt::PEER).map_err(err)?;
    peers.sort_by(|a, b| a.addr.cmp(&b.addr));
    let peers = peers.into_iter().map(|p| PeerView { fingerprint: crypt::pretty(&p.fingerprint), addr: p.addr, mutual: p.mutual, at: p.at }).collect();
    Ok(CryptStatus { boxes, peers })
}

fn account_of(state: &AppState, id: &str) -> Res<Account> {
    state.store()?.get(account::KIND, id).map_err(err)?.ok_or_else(|| "Ящик отключён".to_string())
}

/// Свой ключ готов: расшифровать письма, которые пришли зашифрованными раньше, — для поиска и начала текста.
fn reindex(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let Ok(st) = state.store() else { return };
        let keys: Vec<_> = crypt::own_keys(&st).into_iter().map(|(_, k)| k).collect();
        drop(st);
        let Ok(list) = state.store().and_then(|st| maildb::encrypted_bodies(st.conn()).map_err(err)) else { return };
        for (id, raw) in list {
            let ix = crypt::index(&raw, &keys);
            if ix.subject.is_some() {
                if let Ok(mut st) = state.store() {
                    let _ = maildb::save_body_with(st.conn_mut(), id, &raw, &ix);
                }
            }
        }
    });
}

/// Создать ключ ящика.
#[tauri::command]
pub async fn crypt_generate(app: AppHandle, state: State<'_, AppState>, account: String) -> Res<()> {
    let a = account_of(&state, &account)?;
    if state.store()?.get::<OwnKey>(crypt::KEY, &account).map_err(err)?.is_some() {
        return Err("У ящика уже есть ключ".into());
    }
    let id = account.clone();
    let key = tauri::async_runtime::spawn_blocking(move || crypt::generate(&id, &a.name, &a.email, now())).await.map_err(err)??;
    state.store()?.put(crypt::KEY, &account, &key).map_err(err)?;
    reindex(&app);
    Ok(())
}

/// Добавить свой ключ из другой программы: из файла (`path`) или вставленный текстом (`text`).
#[tauri::command]
pub async fn crypt_import(app: AppHandle, state: State<'_, AppState>, account: String, path: Option<String>, text: Option<String>, password: String) -> Res<()> {
    account_of(&state, &account)?;
    let data = match (path, text) {
        (Some(p), _) if !p.is_empty() => std::fs::read(&p).map_err(|e| format!("Файл не читается: {e}"))?,
        (_, Some(t)) if !t.trim().is_empty() => t.into_bytes(),
        _ => return Err("Выберите файл ключа или вставьте ключ текстом".into()),
    };
    let id = account.clone();
    let key = tauri::async_runtime::spawn_blocking(move || crypt::import(&id, &data, &password, now())).await.map_err(err)??;
    state.store()?.put(crypt::KEY, &account, &key).map_err(err)?;
    reindex(&app);
    Ok(())
}

/// Выбрать файл ключа (на компьютере).
#[tauri::command]
pub async fn crypt_pick(app: AppHandle) -> Res<Option<String>> {
    #[cfg(desktop)]
    {
        use tauri_plugin_dialog::DialogExt;
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.dialog().file().set_title("Закрытый ключ OpenPGP").add_filter("Ключ OpenPGP", &["asc", "gpg", "pgp", "key", "sec"]).pick_file(move |f| {
            let _ = tx.send(f);
        });
        let picked = rx.await.map_err(err)?;
        Ok(picked.and_then(|f| f.into_path().ok()).map(|p| p.to_string_lossy().into_owned()))
    }
    #[cfg(mobile)]
    {
        let _ = app;
        Err("На телефоне ключ вставляется текстом".into())
    }
}

/// Сохранить ключ в «Загрузки»: открытый — чтобы отправить собеседнику; закрытый (только с паролем) — чтобы
/// перенести в другую программу.
#[tauri::command]
pub fn crypt_export(app: AppHandle, state: State<'_, AppState>, account: String, secret: bool, password: String) -> Res<String> {
    let a = account_of(&state, &account)?;
    let key: OwnKey = state.store()?.get(crypt::KEY, &account).map_err(err)?.ok_or("У ящика нет ключа")?;
    let (text, name) = if secret {
        if password.chars().count() < 8 {
            return Err("Закрытый ключ сохраняется только с паролем — не короче 8 знаков".into());
        }
        (crypt::armored_secret(&key, &password)?, format!("{} — закрытый ключ.asc", a.email))
    } else {
        (crypt::armored_public(&key)?, format!("{}.asc", a.email))
    };
    let dir = app.path().download_dir().map_err(|_| "Не найдена папка «Загрузки»".to_string())?;
    std::fs::create_dir_all(&dir).map_err(err)?;
    let (stem, ext) = name.rsplit_once('.').map(|(s, e)| (s.to_string(), format!(".{e}"))).unwrap_or((name.clone(), String::new()));
    let mut n = 1;
    let path = loop {
        let path = dir.join(if n == 1 { format!("{stem}{ext}") } else { format!("{stem} ({n}){ext}") });
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                use std::io::Write;
                f.write_all(text.as_bytes()).map_err(|e| format!("Не удалось сохранить: {e}"))?;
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

/// Удалить ключ ящика — на всех устройствах.
#[tauri::command]
pub fn crypt_delete(state: State<'_, AppState>, account: String) -> Res<()> {
    state.store()?.delete(crypt::KEY, &account).map_err(err)
}

/// Забыть ключ собеседника (например, он сменил программу и прежний ключ потерян).
#[tauri::command]
pub fn crypt_forget(state: State<'_, AppState>, addr: String) -> Res<()> {
    state.store()?.delete(crypt::PEER, &addr.trim().to_lowercase()).map_err(err)
}
