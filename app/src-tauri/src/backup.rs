//! Резервная копия — как в «Кармане» и «Полке»: пароль копий, папка, автокопии по расписанию и «Сделать копию» —
//! на компьютере; восстановление из файла — на компьютере и на телефоне. Что в копии и её формат — в ядре
//! (`yashik_core::backup`): ящики с паролями приложений, ключи шифрования, подписи и шаблоны, сроки, отписки.
//! Писем в копии нет: они на серверах, а целиком — в «Архиве ящиков».
//!
//! Телефон копии не делает: после обмена по Wi-Fi или через облако его записи попадают в копии компьютера,
//! а новый телефон получает всё обратно от компьютера, из облака или из файла копии.

use crate::{err, AppState, Res, APP_VERSION};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use yashik_core::account;
use yashik_core::backup::{self as copy, BackupKey, Checked, MadeBy};
use yashik_core::Store;

/// Ключ копий на устройстве (Argon2id от пароля копий; не обменивается). Его же знает облако: на компьютере
/// пароль облака и пароль копий — один (`cloud::settings`).
pub(crate) const META_KEY: &str = "backup.key";
/// На устройстве: папка, как часто, последняя копия, почему не получилась автокопия.
const META_DIR: &str = "backup.dir";
const META_EVERY: &str = "backup.every";
const META_LOCAL: &str = "backup.local";
const META_ERROR: &str = "backup.error";
/// Общая запись: когда и где сделана последняя копия («секунды|устройство») — видна и на телефоне.
const SETTING: &str = "setting";
const SETTING_LAST: &str = "backup.last";

/// Файл копии при загрузке для восстановления — не больше 256 МБ: писем в копии нет, она маленькая.
const MAX_UPLOAD: u64 = 256 << 20;
const DESKTOP_ONLY: &str = "Копии делает «Ящик» на компьютере";
const CONFLICT: &str = "Копия сделана на этом же устройстве до того, как его база началась заново, и записи в ней расходятся с нынешними. Восстановите её на чистой установке «Ящика»: удалите данные приложения или поставьте его на другое устройство";

static RUNNING: AtomicBool = AtomicBool::new(false);

/// Сбрасывает «копия делается», что бы ни случилось.
struct Running;

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// Последняя копия этого компьютера.
#[derive(Clone, Serialize, Deserialize)]
pub struct Last {
    /// Когда: секунды Unix.
    pub at: i64,
    pub path: String,
    pub auto: bool,
    pub bytes: u64,
    pub events: u64,
    /// Ящиков в копии.
    #[serde(default)]
    pub accounts: u64,
}

#[derive(Serialize)]
pub struct Status {
    /// Копии делает это устройство (компьютер).
    pub desktop: bool,
    pub password: bool,
    pub dir: String,
    /// Папку выбрали (а не папка по умолчанию).
    pub chosen: bool,
    /// day, week или off.
    pub every: String,
    /// Сколько автокопий хранится.
    pub keep: usize,
    pub last: Option<Last>,
    /// Последняя копия с любого устройства: «секунды|устройство».
    pub shared: Option<String>,
    /// Почему не получилась последняя автокопия.
    pub error: Option<String>,
    pub running: bool,
    /// Подключено облако: оно зашифровано тем же паролем.
    pub cloud: bool,
}

fn every(st: &Store) -> String {
    match st.meta(META_EVERY).ok().flatten().as_deref() {
        Some("week") => "week".into(),
        Some("off") => "off".into(),
        _ => "day".into(),
    }
}

fn keep(every: &str) -> usize {
    if every == "week" {
        8
    } else {
        14
    }
}

/// Папка по умолчанию: «Документы/Ящик — копии».
fn default_dir(app: &AppHandle) -> PathBuf {
    app.path()
        .document_dir()
        .or_else(|_| app.path().home_dir().map(|h| h.join("Documents")))
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("Ящик — копии")
}

fn dir_of(app: &AppHandle, st: &Store) -> (PathBuf, bool) {
    match st.meta(META_DIR).ok().flatten().filter(|d| !d.is_empty()) {
        Some(d) => (PathBuf::from(d), true),
        None => (default_dir(app), false),
    }
}

fn status_of(app: &AppHandle, st: &Store) -> Status {
    let (dir, chosen) = dir_of(app, st);
    let every = every(st);
    Status {
        desktop: cfg!(desktop),
        password: st.meta(META_KEY).ok().flatten().is_some(),
        dir: dir.display().to_string(),
        chosen,
        keep: keep(&every),
        every,
        last: st.meta(META_LOCAL).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
        shared: st.get::<String>(SETTING, SETTING_LAST).ok().flatten(),
        error: st.meta(META_ERROR).ok().flatten().filter(|e| !e.is_empty()),
        running: RUNNING.load(Ordering::SeqCst),
        cloud: kit_tauri::cloud::key_meta(st).is_some(),
    }
}

#[tauri::command]
pub fn backup_status(app: AppHandle, state: State<AppState>) -> Res<Status> {
    let st = state.store()?;
    Ok(status_of(&app, &st))
}

/// Пароль копий: из него считается ключ копий (около секунды) и хранится в базе. Прежние копии открываются
/// прежним паролем. Облако зашифровано тем же паролем: его ключ перешифровывается и уходит туда при обмене.
#[tauri::command]
pub async fn backup_password(app: AppHandle, password: String) -> Res<Status> {
    if !cfg!(desktop) {
        return Err(DESKTOP_ONLY.into());
    }
    let cloud_key = kit_tauri::cloud::key_meta(&*app.state::<AppState>().store()?);
    let mut bytes = password.into_bytes();
    let (key, cloud_file) = tauri::async_runtime::spawn_blocking(move || {
        let made = std::str::from_utf8(&bytes).map_err(err).and_then(|p| {
            // Новый пароль — не из самых простых: им шифруются и копии, и облако.
            copy::check_new_password(p)?;
            let key = BackupKey::new(p).map_err(err)?;
            let cloud_file = cloud_key.as_deref().map(|ck| kit_tauri::cloud::rewrap(&yashik_core::CLOUD, ck, p)).transpose()?;
            Ok((key, cloud_file))
        });
        bytes.fill(0);
        std::hint::black_box(&bytes);
        made
    })
    .await
    .map_err(err)??;
    let state = app.state::<AppState>();
    let st = state.store()?;
    st.set_meta(META_KEY, &key.to_meta()).map_err(err)?;
    if let Some(kf) = cloud_file {
        kit_tauri::cloud::save_keyfile(&*st, &kf)?;
    }
    Ok(status_of(&app, &st))
}

#[tauri::command]
pub fn backup_every(app: AppHandle, state: State<AppState>, every: String) -> Res<Status> {
    if !["day", "week", "off"].contains(&every.as_str()) {
        return Err("Как часто: каждый день, раз в неделю или выключено".into());
    }
    let st = state.store()?;
    st.set_meta(META_EVERY, &every).map_err(err)?;
    Ok(status_of(&app, &st))
}

/// В папку можно писать: создаём её и пробуем записать и удалить маленький файл.
fn check_writable(dir: &Path) -> Res<()> {
    let bad = |e: std::io::Error| format!("В папку «{}» не записать: {e}", dir.display());
    std::fs::create_dir_all(dir).map_err(bad)?;
    let probe = dir.join(".yashik-probe");
    std::fs::write(&probe, b"ok").map_err(bad)?;
    std::fs::remove_file(&probe).map_err(bad)
}

/// Папка копий: путь или `None` — папка по умолчанию.
#[tauri::command]
pub fn backup_dir(app: AppHandle, state: State<AppState>, path: Option<String>) -> Res<Status> {
    let st = state.store()?;
    match path.filter(|p| !p.trim().is_empty()) {
        Some(p) => {
            let dir = PathBuf::from(p.trim());
            if !dir.is_absolute() {
                return Err("Нужен полный путь к папке".into());
            }
            check_writable(&dir)?;
            st.set_meta(META_DIR, &dir.display().to_string()).map_err(err)?;
        }
        None => st.set_meta(META_DIR, "").map_err(err)?,
    }
    Ok(status_of(&app, &st))
}

/// Папка копий в окне системы.
#[tauri::command]
pub async fn backup_pick_dir(app: AppHandle) -> Res<Status> {
    #[cfg(desktop)]
    {
        use tauri_plugin_dialog::DialogExt;
        let current = dir_of(&app, &*app.state::<AppState>().store()?).0;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut dialog = app.dialog().file().set_title("Папка для резервных копий").set_can_create_directories(true);
        if current.is_dir() {
            dialog = dialog.set_directory(&current);
        }
        dialog.pick_folder(move |p| {
            let _ = tx.send(p);
        });
        if let Some(p) = rx.await.map_err(err)? {
            let dir = p.into_path().map_err(err)?;
            check_writable(&dir)?;
            app.state::<AppState>().store()?.set_meta(META_DIR, &dir.display().to_string()).map_err(err)?;
        }
    }
    let state = app.state::<AppState>();
    let st = state.store()?;
    Ok(status_of(&app, &st))
}

/// Копия сейчас, в папку копий.
#[tauri::command]
pub async fn backup_now(app: AppHandle) -> Res<Last> {
    app.state::<AppState>().guard.check()?;
    tauri::async_runtime::spawn_blocking(move || make(&app, false)).await.map_err(err)?
}

/// «2026-11-29 1830» — время в поясе `zone`.
fn stamp_in<Z: chrono::TimeZone>(zone: &Z, at: i64) -> String
where
    Z::Offset: std::fmt::Display,
{
    zone.timestamp_opt(at, 0).single().map_or_else(|| at.to_string(), |t| t.format("%Y-%m-%d %H%M").to_string())
}

/// «2026-11-29 1830» по местному времени компьютера.
fn stamp(at: i64) -> String {
    stamp_in(&chrono::Local, at)
}

/// Имя без повторов: «… (2).yashik».
fn unique(dir: &Path, base: &str) -> PathBuf {
    let mut path = dir.join(format!("{base}.{}", copy::EXT));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{base} ({n}).{}", copy::EXT));
        n += 1;
    }
    path
}

/// Делает копию: снимок записей — под замком базы, файл пишется уже без него. Пишется во временный файл,
/// читается обратно целиком и только потом получает своё имя. Автокопия делается и пока «Ящик» заблокирован
/// PIN-кодом: она зашифрована паролем копий, а на экран ничего не выходит.
fn make(app: &AppHandle, auto: bool) -> Res<Last> {
    if !cfg!(desktop) {
        return Err(DESKTOP_ONLY.into());
    }
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("Копия уже делается — подождите немного".into());
    }
    let _running = Running;
    let state = app.state::<AppState>();
    let at = yashik_core::mailsync::now();
    let device = crate::device_name();
    let (key, dir, snap) = {
        let st = state.store_bg()?;
        let key = st.meta(META_KEY).map_err(err)?.ok_or_else(|| "Сначала задайте пароль копий".to_string())?;
        let key = BackupKey::from_meta(&key).map_err(err)?;
        let by = MadeBy { app: APP_VERSION.into(), created: at, device: device.clone(), device_id: st.device().to_string() };
        (key, dir_of(app, &st).0, copy::snapshot(&st, &by)?)
    };
    check_writable(&dir)?;
    let path = unique(&dir, &format!("Ящик {} {}", if auto { "автокопия" } else { "копия" }, stamp(at)));
    let tmp = path.with_file_name(format!("{}.tmp", path.file_name().and_then(|n| n.to_str()).unwrap_or("копия")));
    let written = (|| -> Res<copy::Made> {
        let file = File::create(&tmp).map_err(err)?;
        let (made, out) = copy::write(&snap, &key, BufWriter::new(file))?;
        out.into_inner().map_err(|e| err(e.error()))?.sync_all().map_err(err)?;
        // Проверка: копия читается целиком сохранённым ключом и сходится по числу записей.
        let r = copy::open_with_key(BufReader::new(File::open(&tmp).map_err(err)?), &key)?;
        let checked = copy::verify(r, "", |_| Ok(false))?;
        if (checked.events, checked.blobs) != (made.events, made.blobs) {
            return Err("копия не сошлась при проверке".into());
        }
        std::fs::rename(&tmp, &path).map_err(err)?;
        Ok(made)
    })();
    let made = match written {
        Ok(m) => m,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("Копия не сделана: {e}"));
        }
    };
    let last = Last { at, path: path.display().to_string(), auto, bytes: made.bytes, events: made.events, accounts: snap.manifest.counts.accounts };
    {
        let mut st = state.store_bg()?;
        st.set_meta(META_LOCAL, &serde_json::to_string(&last).map_err(err)?).map_err(err)?;
        st.set_meta(META_ERROR, "").map_err(err)?;
        // Когда и где была копия — общая запись: её увидит и телефон.
        st.put(SETTING, SETTING_LAST, &format!("{at}|{device}")).map_err(err)?;
    }
    if auto {
        let every = state.store_bg().map(|st| every(&st)).unwrap_or_else(|_| "day".into());
        prune(&dir, keep(&every));
    }
    let _ = app.emit("backup", &last);
    Ok(last)
}

/// Оставляет последние автокопии. Трогает только свои файлы: по имени и по началу файла.
fn prune(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut autos: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.starts_with("Ящик автокопия ") && name.ends_with(&format!(".{}", copy::EXT)) && copy::is_backup(p)
        })
        .collect();
    // Имена со временем «ГГГГ-ММ-ДД ЧЧММ» сортируются по времени.
    autos.sort();
    while autos.len() > keep {
        let _ = std::fs::remove_file(autos.remove(0));
    }
}

/// Пора делать автокопию: задан пароль, подключён хоть один ящик, прошло больше суток (или недели) с прошлой копии.
fn due(st: &Store) -> Res<bool> {
    let hours = match every(st).as_str() {
        "day" => 20,
        "week" => 6 * 24 + 12,
        _ => return Ok(false),
    };
    if st.meta(META_KEY).map_err(err)?.is_none() || st.list::<serde_json::Value>(account::KIND).map_err(err)?.is_empty() {
        return Ok(false);
    }
    let last = st.meta(META_LOCAL).map_err(err)?.and_then(|s| serde_json::from_str::<Last>(&s).ok()).map(|l| l.at).unwrap_or(0);
    Ok(yashik_core::mailsync::now() - last >= hours * 3600)
}

/// Автокопии на компьютере: через полминуты после запуска и потом каждые четверть часа проверяем, не пора ли.
pub fn start_auto(app: AppHandle) {
    if !cfg!(desktop) {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(30));
        loop {
            let state = app.state::<AppState>();
            let is_due = state.store_bg().ok().map(|st| due(&st).unwrap_or(false)).unwrap_or(false);
            if is_due {
                if let Err(e) = make(&app, true) {
                    if let Ok(st) = state.store_bg() {
                        let _ = st.set_meta(META_ERROR, &e);
                    }
                    let _ = app.emit("backup", ());
                }
            }
            std::thread::sleep(Duration::from_secs(15 * 60));
        }
    });
}

// ——— Восстановление ———

fn uploads(app: &AppHandle) -> Res<PathBuf> {
    Ok(app.path().app_data_dir().map_err(err)?.join("restore"))
}

/// Загрузки, брошенные на полпути, убираем при запуске.
pub fn clean_uploads(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir.join("restore"));
}

fn upload_path(app: &AppHandle, id: &str) -> Res<PathBuf> {
    if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("неверный номер загрузки".into());
    }
    Ok(uploads(app)?.join(format!("{id}.part")))
}

#[derive(Serialize)]
pub struct Upload {
    pub id: String,
    pub size: u64,
}

/// Файл копии приходит с экрана кусками (на телефоне его иначе не прочитать): заголовки `x-upload`
/// (номер или `new`) и `x-offset`.
#[tauri::command]
pub fn backup_upload(app: AppHandle, state: State<AppState>, request: tauri::ipc::Request<'_>) -> Res<Upload> {
    state.guard.check()?;
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else {
        return Err("ожидались байты файла".into());
    };
    let head = |name: &str| request.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string).ok_or_else(|| format!("нет заголовка {name}"));
    let offset: u64 = head("x-offset")?.parse().map_err(|_| "неверное смещение".to_string())?;
    let given = head("x-upload")?;
    let id = if given == "new" { yashik_core::new_id()? } else { given };
    let path = upload_path(&app, &id)?;
    std::fs::create_dir_all(uploads(&app)?).map_err(err)?;
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if offset != size {
        return Err("Файл пришёл не по порядку — выберите его снова".into());
    }
    if size + data.len() as u64 > MAX_UPLOAD {
        let _ = std::fs::remove_file(&path);
        return Err("Файл слишком большой для копии «Ящика»".into());
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path).map_err(err)?;
    f.write_all(data).map_err(err)?;
    Ok(Upload { id, size: size + data.len() as u64 })
}

/// Проверка копии целиком; события этого же устройства сверяются с базой.
fn check_file(state: &AppState, path: &Path, password: &str) -> Res<Checked> {
    let device = state.store()?.device().to_string();
    let r = copy::open(BufReader::new(File::open(path).map_err(err)?), password)?;
    let checked = copy::verify(r, &device, |ev| copy::conflicts_with(&*state.store_bg()?, ev))?;
    if checked.conflicts > 0 {
        return Err(CONFLICT.into());
    }
    Ok(checked)
}

#[derive(Serialize)]
pub struct Info {
    pub created: i64,
    pub device: String,
    pub app: String,
    pub accounts: u64,
    pub events: u64,
    pub bytes: u64,
}

/// Что в копии: проверяет пароль и файл целиком, базу не меняет.
#[tauri::command]
pub async fn backup_inspect(app: AppHandle, id: String, password: String) -> Res<Info> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = upload_path(&app, &id)?;
        let bytes = std::fs::metadata(&path).map_err(|_| "Файл копии не загружен — выберите его снова".to_string())?.len();
        let c = check_file(&app.state::<AppState>(), &path, &password)?;
        let m = c.manifest;
        Ok(Info { created: m.created, device: m.device, app: m.app, accounts: m.counts.accounts, events: c.events, bytes })
    })
    .await
    .map_err(err)?
}

#[derive(Serialize)]
pub struct Restored {
    pub events: u64,
    /// Сколько ящиков прибавилось.
    pub accounts: u64,
}

/// Добавляет копию к записям: сначала проверяет файл целиком, потом применяет — как обмен: повторы
/// пропускаются, более позднее изменение побеждает. Вернувшиеся ящики сразу начинают загружать почту.
#[tauri::command]
pub async fn backup_restore(app: AppHandle, id: String, password: String) -> Res<Restored> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let path = upload_path(&app, &id)?;
        check_file(&state, &path, &password)?;
        let r = copy::open(BufReader::new(File::open(&path).map_err(err)?), &password)?;
        let (added, before, after) = {
            let mut st = state.store()?;
            let count = |st: &Store| st.list::<serde_json::Value>(account::KIND).map(|l| l.len()).map_err(err);
            let before = count(&st)?;
            let added = copy::restore_into(r, &mut st)?;
            (added, before, count(&st)?)
        };
        let _ = std::fs::remove_file(&path);
        let mail = app.state::<crate::mail::Mail>();
        mail.wake();
        mail.accounts_changed();
        Ok(Restored { events: added.events, accounts: after.saturating_sub(before) as u64 })
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub fn backup_discard(app: AppHandle, id: String) -> Res<()> {
    let _ = std::fs::remove_file(upload_path(&app, &id)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_keeps_the_latest_autocopies_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("yashik-prune-{}", yashik_core::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let real = |name: &str| std::fs::write(dir.join(name), [yashik_core::BACKUP.magic.as_slice(), b"rest"].concat()).unwrap();
        for d in 1..=5 {
            real(&format!("Ящик автокопия 2026-11-0{d} 1000.yashik"));
        }
        real("Ящик копия 2026-11-01 0900.yashik");
        // Похожее имя, но не копия «Ящика» — не трогаем.
        std::fs::write(dir.join("Ящик автокопия 2026-10-01 1000.yashik"), b"my notes").unwrap();
        std::fs::write(dir.join("список.txt"), b"x").unwrap();
        prune(&dir, 3);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(
            left,
            [
                "Ящик автокопия 2026-10-01 1000.yashik",
                "Ящик автокопия 2026-11-03 1000.yashik",
                "Ящик автокопия 2026-11-04 1000.yashik",
                "Ящик автокопия 2026-11-05 1000.yashik",
                "Ящик копия 2026-11-01 0900.yashik",
                "список.txt",
            ]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stamps_and_unique_names() {
        // 14.11.2026 13:20 по UTC — это 18:20 в Алматы (UTC+5).
        let almaty = chrono::FixedOffset::east_opt(5 * 3600).unwrap();
        assert_eq!(stamp_in(&almaty, 1_794_662_400), "2026-11-14 1820");
        assert_eq!(stamp_in(&chrono::Utc, 1_794_662_400), "2026-11-14 1320");
        let dir = std::env::temp_dir().join(format!("yashik-names-{}", yashik_core::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = unique(&dir, "Ящик копия 2026-11-14 1820");
        std::fs::write(&a, b"x").unwrap();
        let b = unique(&dir, "Ящик копия 2026-11-14 1820");
        assert!(b.to_string_lossy().ends_with("Ящик копия 2026-11-14 1820 (2).yashik"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
