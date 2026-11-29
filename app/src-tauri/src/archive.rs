//! Архив ящиков: сделать (в «Загрузки»), проверить, посмотреть, что в нём, и восстановить письма в ящик.
//! Сам архив — в ядре (`yashik_core::archive`); здесь — файлы, выбор архива и ход работы для экрана.
//! Архив делается на компьютере: там ему место и хватает памяти на ящик в несколько гигабайт.

use crate::{err, AppState, Res};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager, State};
use yashik_core::account::{self, Account};
use yashik_core::archive::{self, Checked, Restored};
use yashik_core::mailsync::Progress;
use yashik_core::remote;

/// Архив делается или восстанавливается — второй раз одновременно не начать.
static BUSY: AtomicBool = AtomicBool::new(false);

struct Busy;

impl Busy {
    fn take() -> Res<Busy> {
        if BUSY.swap(true, Ordering::SeqCst) {
            return Err("Архив уже делается или восстанавливается — дождитесь конца".into());
        }
        Ok(Busy)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

fn account_of(state: &AppState, id: &str) -> Res<Account> {
    state.store()?.get(account::KIND, &account::id_of(id)).map_err(err)?.ok_or_else(|| "Этот ящик отключён".to_string())
}

/// Ход работы — событием `archive` для экрана.
fn progress(app: &AppHandle) -> impl Fn(Progress) + Send + Sync {
    let app = app.clone();
    move |p: Progress| {
        let _ = app.emit("archive", p);
    }
}

fn pass(p: Option<String>) -> Option<String> {
    p.filter(|p| !p.is_empty())
}

/// Готовый архив: где он и что в нём.
#[derive(Serialize)]
pub struct Done {
    path: String,
    letters: usize,
    folders: usize,
    bytes: u64,
}

/// Сделать архив ящика в «Загрузки»: «Ящик — ivan@yandex.ru — 2026-11-29.zip».
#[tauri::command]
pub async fn archive_make(app: AppHandle, state: State<'_, AppState>, account: String, password: Option<String>) -> Res<Done> {
    if cfg!(mobile) {
        return Err("Архив делается на компьютере".into());
    }
    let _busy = Busy::take()?;
    let a = account_of(&state, &account)?;
    let dir = app.path().download_dir().map_err(|_| "Не найдена папка «Загрузки»".to_string())?;
    std::fs::create_dir_all(&dir).map_err(err)?;
    let day = archive::imap_date(yashik_core::mailsync::now());
    // "29-Nov-2026 …" → 2026-11-29 для имени файла.
    let stamp = {
        let d: Vec<&str> = day.trim_matches('"').split(['-', ' ']).collect();
        let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"].iter().position(|m| *m == d[1]).map_or(1, |i| i + 1);
        format!("{}-{month:02}-{}", d[2], d[0])
    };
    let mut path = dir.join(format!("Ящик — {} — {stamp}.zip", a.email));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("Ящик — {} — {stamp} ({n}).zip", a.email));
        n += 1;
    }
    let mut s = remote::session(&a).await.map_err(|e| e.to_string())?;
    let report = progress(&app);
    let made = archive::make(&mut s, &state.store, &a, &path, pass(password).as_deref(), &report).await;
    remote::logout(s).await;
    let made = made.map_err(|e| {
        let _ = std::fs::remove_file(path.with_extension("zip.part"));
        e.to_string()
    })?;
    Ok(Done { path: path.to_string_lossy().into_owned(), letters: made.letters, folders: made.folders, bytes: made.bytes })
}

/// Выбрать архив (.zip) на компьютере.
#[tauri::command]
pub async fn archive_pick(app: AppHandle) -> Res<Option<String>> {
    #[cfg(desktop)]
    {
        use tauri_plugin_dialog::DialogExt;
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.dialog().file().set_title("Архив «Ящика»").add_filter("Архив ZIP", &["zip"]).pick_file(move |f| {
            let _ = tx.send(f);
        });
        let picked = rx.await.map_err(err)?;
        Ok(picked.and_then(|f| f.into_path().ok()).map(|p| p.to_string_lossy().into_owned()))
    }
    #[cfg(mobile)]
    {
        let _ = app;
        Err("Архив проверяется и восстанавливается на компьютере".into())
    }
}

/// Проверить архив: все письма на месте и совпадают с описью.
#[tauri::command]
pub async fn archive_check(path: String, password: Option<String>) -> Res<Checked> {
    tauri::async_runtime::spawn_blocking(move || archive::check(&PathBuf::from(path), pass(password).as_deref())).await.map_err(err)?
}

/// Что в архиве: чей ящик, когда сделан, сколько писем и папок.
#[derive(Serialize)]
pub struct Info {
    account: String,
    made: i64,
    letters: usize,
    folders: usize,
}

#[tauri::command]
pub async fn archive_info(path: String, password: Option<String>) -> Res<Info> {
    let m = tauri::async_runtime::spawn_blocking(move || archive::manifest(&PathBuf::from(path), pass(password).as_deref())).await.map_err(err)??;
    Ok(Info { account: m.account, made: m.made, letters: m.letters.len(), folders: m.folders.len() })
}

/// Восстановить письма из архива в ящик (в их папки; те, что уже есть, пропускаются).
#[tauri::command]
pub async fn archive_restore(app: AppHandle, state: State<'_, AppState>, account: String, path: String, password: Option<String>) -> Res<Restored> {
    let _busy = Busy::take()?;
    let a = account_of(&state, &account)?;
    let mut s = remote::session(&a).await.map_err(|e| e.to_string())?;
    let report = progress(&app);
    let r = archive::restore(&mut s, &a, &PathBuf::from(path), pass(password).as_deref(), &report).await;
    remote::logout(s).await;
    let r = r.map_err(|e| e.to_string())?;
    // Вернувшиеся письма — в списки.
    app.state::<crate::mail::Mail>().wake();
    Ok(r)
}

/// Показать архив в папке.
#[tauri::command]
pub fn archive_reveal(app: AppHandle, path: String) -> Res<()> {
    #[cfg(desktop)]
    {
        use tauri_plugin_opener::OpenerExt;
        app.opener().reveal_item_in_dir(PathBuf::from(path)).map_err(err)
    }
    #[cfg(mobile)]
    {
        let _ = (app, path);
        Ok(())
    }
}
