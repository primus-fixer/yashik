//! Настройки → «Шифрование»: свой ключ у каждого ящика (создать, добавить из другой программы, сохранить
//! открытый или закрытый, перенести письмом в другую программу, удалить) и ключи собеседников, которые пришли
//! в их письмах (Autocrypt), — с подтверждением при встрече: сравнить отпечатки или отсканировать QR-код.

use crate::mail::Mail;
use crate::{err, AppState, Res};
use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use yashik_core::account::{self, Account};
use yashik_core::crypt::{self, OwnKey, Peer, Trust};
use yashik_core::queue::{self, After};
use yashik_core::{compose, maildb, setup};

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
    /// Отпечаток сверен при встрече (или по QR-коду).
    verified: bool,
    /// Сверяли другой ключ: ключ сменился после проверки.
    changed: bool,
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
    let peers = peers
        .into_iter()
        .map(|p| {
            let trust = crypt::trust(&st, &p.addr, &p.fingerprint);
            PeerView { fingerprint: crypt::pretty(&p.fingerprint), addr: p.addr, mutual: p.mutual, at: p.at, verified: trust == Some(Trust::Verified), changed: trust == Some(Trust::Changed) }
        })
        .collect();
    Ok(CryptStatus { boxes, peers })
}

fn account_of(state: &AppState, id: &str) -> Res<Account> {
    state.store()?.get(account::KIND, id).map_err(err)?.ok_or_else(|| "Ящик отключён".to_string())
}

/// Свой ключ готов: расшифровать письма, которые пришли зашифрованными раньше, — для поиска и начала текста.
pub(crate) fn reindex(app: &AppHandle) {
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

/// Забыть ключ собеседника (например, он сменил программу и прежний ключ потерян) — и его подтверждение.
#[tauri::command]
pub fn crypt_forget(state: State<'_, AppState>, addr: String) -> Res<()> {
    let addr = addr.trim().to_lowercase();
    let mut st = state.store()?;
    st.delete(crypt::PEER, &addr).map_err(err)?;
    st.delete(crypt::VERIFIED, &addr).map_err(err)
}

// ——— Подтверждение ключа собеседника ———

/// Свой отпечаток и QR-код для собеседника.
#[derive(Serialize)]
pub struct OwnQr {
    email: String,
    /// Отпечаток группами по четыре знака.
    fingerprint: String,
    /// QR-код `OPENPGP4FPR:…#a=…` картинкой SVG.
    svg: String,
}

/// Отпечаток своего ключа и QR-код: собеседник сверит отпечаток или отсканирует код телефоном.
#[tauri::command]
pub fn crypt_qr(state: State<'_, AppState>, account: String) -> Res<OwnQr> {
    let a = account_of(&state, &account)?;
    let key: OwnKey = state.store()?.get(crypt::KEY, &account).map_err(err)?.ok_or("У ящика нет ключа")?;
    let svg = kit_tauri::wifi::qr_svg(&crypt::fingerprint_uri(&key.fingerprint, &a.email))?;
    Ok(OwnQr { email: a.email, fingerprint: crypt::pretty(&key.fingerprint), svg })
}

/// Отпечатки сверены: ключ собеседника подтверждён. `fingerprint` — тот, что был на экране.
#[tauri::command]
pub fn crypt_verify(state: State<'_, AppState>, addr: String, fingerprint: String) -> Res<()> {
    crypt::confirm(&mut *state.store()?, &addr, &fingerprint, now())
}

/// Снять подтверждение ключа собеседника.
#[tauri::command]
pub fn crypt_unverify(state: State<'_, AppState>, addr: String) -> Res<()> {
    state.store()?.delete(crypt::VERIFIED, &addr.trim().to_lowercase()).map_err(err)
}

/// Что вышло из QR-кода собеседника.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Scanned {
    /// Отпечаток совпал с ключом из писем — ключ подтверждён.
    Verified { addr: String },
    /// Этот ключ уже был подтверждён.
    Already { addr: String },
    /// Отпечаток не совпал с ключом из писем.
    Mismatch { addr: String },
    /// Ключа собеседника ещё нет (адрес — если он был в коде).
    NoKey { addr: Option<String> },
    /// Это QR-код своего ключа.
    Own { email: String },
}

/// QR-код ключа собеседника, отсканированный камерой телефона: сверить отпечаток с ключом из его писем.
#[tauri::command]
pub fn crypt_scan(state: State<'_, AppState>, text: String) -> Res<Scanned> {
    let (fpr, addr) = crypt::parse_fingerprint_uri(&text).ok_or("Это не QR-код ключа OpenPGP")?;
    let mut st = state.store()?;
    if let Some((own, _)) = crypt::own_keys(&st).into_iter().find(|(k, _)| k.fingerprint == fpr) {
        let email = st.get::<Account>(account::KIND, &own.account).ok().flatten().map(|a| a.email).unwrap_or(own.account);
        return Ok(Scanned::Own { email });
    }
    let peer = match &addr {
        Some(a) => crypt::peer(&st, a).map(|(p, _)| p),
        None => st.list::<Peer>(crypt::PEER).map_err(err)?.into_iter().find(|p| p.fingerprint == fpr),
    };
    let Some(peer) = peer else { return Ok(Scanned::NoKey { addr }) };
    if peer.fingerprint != fpr {
        return Ok(Scanned::Mismatch { addr: peer.addr });
    }
    if crypt::trust(&st, &peer.addr, &fpr) == Some(Trust::Verified) {
        return Ok(Scanned::Already { addr: peer.addr });
    }
    crypt::confirm(&mut st, &peer.addr, &fpr, now())?;
    Ok(Scanned::Verified { addr: peer.addr })
}

// ——— Перенос ключа письмом (Autocrypt Setup Message) ———

/// Письмо с ключом ушло (или ждёт связи); код установки — показать человеку.
#[derive(Serialize)]
pub struct SetupSent {
    code: String,
    queued: bool,
}

/// Перенести ключ ящика в другую программу: письмо себе с ключом, зашифрованным кодом установки. Код — в ответе
/// (на экран), в письме его нет.
#[tauri::command]
pub async fn crypt_setup_send(state: State<'_, AppState>, mail: State<'_, Mail>, account: String) -> Res<SetupSent> {
    let a = account_of(&state, &account)?;
    let key: OwnKey = state.store()?.get(crypt::KEY, &account).map_err(err)?.ok_or("У ящика нет ключа")?;
    let code = setup::new_code()?;
    let (who, secret) = (a.clone(), code.clone());
    let built = tauri::async_runtime::spawn_blocking(move || setup::message(&who, &key, &secret, now())).await.map_err(err)??;
    let queued = match compose::send(&a, &built).await {
        Ok(()) => false,
        Err(yashik_core::imap::Error::Network(_)) => {
            queue::queue_send(state.store()?.conn(), &account, setup::SUBJECT, &built, &built.raw, After::default()).map_err(err)?;
            true
        }
        Err(e) => return Err(e.to_string()),
    };
    mail.jobs();
    Ok(SetupSent { code, queued })
}

/// Ключ из письма-переноса добавлен: его отпечаток; `same` — у ящика уже был этот ключ.
#[derive(Serialize)]
pub struct SetupImported {
    fingerprint: String,
    same: bool,
}

/// Открыть письмо-перенос ключа кодом установки и сделать ключ ключом ящика. Другой ключ у ящика заменяется
/// только с `replace`: письма, зашифрованные прежнему, перестанут открываться.
#[tauri::command]
pub async fn crypt_setup_import(app: AppHandle, state: State<'_, AppState>, id: i64, code: String, replace: bool) -> Res<SetupImported> {
    let (stored, a, raw) = crate::letters::raw_of(&state, id).await?;
    let info = setup::info(&raw).ok_or("Это письмо — не перенос ключа")?;
    let me = a.email.trim().to_lowercase();
    if info.from != me || !info.to.contains(&me) {
        return Err("Перенос ключа — письмо ящика самому себе, а это письмо пришло с другого адреса: его ключ не принимается".into());
    }
    let code = setup::normalize(&code).ok_or("Код установки — 36 цифр: девять групп по четыре")?;
    let account = stored.account.clone();
    let id_of = account.clone();
    let key = tauri::async_runtime::spawn_blocking(move || setup::open(&raw, &code).and_then(|data| crypt::import(&id_of, &data, "", now()))).await.map_err(err)??;
    let fingerprint = crypt::pretty(&key.fingerprint);
    {
        let mut st = state.store()?;
        if let Some(old) = st.get::<OwnKey>(crypt::KEY, &account).map_err(err)? {
            if old.fingerprint == key.fingerprint {
                return Ok(SetupImported { fingerprint, same: true });
            }
            if !replace {
                return Err("У ящика уже есть другой ключ — подтвердите замену".into());
            }
        }
        st.put(crypt::KEY, &account, &key).map_err(err)?;
    }
    reindex(&app);
    Ok(SetupImported { fingerprint, same: false })
}
