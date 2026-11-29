//! Архив ящика: все письма всех папок — в обычный ZIP, письмо — файл .eml (их открывает любая почтовая
//! программа). По желанию — с паролем (AES-256: архив откроет 7-Zip, «Ящик», но не «Проводник» Windows).
//!
//! В `manifest.json` — папки ящика и письма: в каких папках письмо, его Message-ID, дата, отметки, размер и
//! SHA-256 — по ним архив проверяется. Одно письмо в нескольких папках (у Gmail ярлыки — это папки) хранится
//! один раз, с перечнем папок. Письма, уже загруженные на устройство, второй раз с сервера не скачиваются.
//!
//! Восстановление кладёт письма обратно в их папки на сервере (папки нет — создаётся) с прежними датой и
//! отметками и пропускает те, что там уже есть (по Message-ID, а без него — по дате и размеру): его можно
//! повторять, дублей не будет.

use crate::account::{self, Account, Server};
use crate::imap::{self, timed, Error};
use crate::maildb;
use crate::mailsync::{self, Progress};
use crate::Store;
use async_imap::types::{Fetch, Flag};
use async_imap::Session;
use futures::TryStreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fmt::Debug;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Mutex;
use tokio::io::{AsyncRead, AsyncWrite};

pub const MANIFEST: &str = "manifest.json";
const VERSION: u32 = 1;

/// Опись архива.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    /// Чем сделан: «Ящик».
    pub app: String,
    /// Адрес ящика.
    pub account: String,
    /// Когда сделан (секунды Unix).
    pub made: i64,
    pub folders: Vec<ArchFolder>,
    pub letters: Vec<Entry>,
}

/// Папка ящика: имя на сервере (modified UTF-7), название и назначение.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchFolder {
    pub name: String,
    pub title: String,
    pub role: String,
}

/// Письмо в архиве.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Файл в архиве: «Входящие/000123.eml».
    pub file: String,
    /// Папки на сервере, в которых письмо было.
    pub folders: Vec<String>,
    pub message_id: Option<String>,
    /// Когда пришло на сервер (секунды Unix).
    pub date: i64,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub size: u64,
    pub sha256: String,
}

/// Итог: сколько писем и папок, размер файла.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Made {
    pub letters: usize,
    pub folders: usize,
    pub bytes: u64,
}

/// Итог проверки: что в архиве и какие файлы не сходятся с описью.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Checked {
    pub account: String,
    pub made: i64,
    pub letters: usize,
    pub folders: usize,
    /// Файлы, которых нет или которые не совпали с описью.
    pub bad: Vec<String>,
}

/// Итог восстановления.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Restored {
    pub added: usize,
    /// Уже были на сервере.
    pub skipped: usize,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// Часть пути в архиве из названия папки: без знаков, запрещённых в именах файлов.
fn segment(s: &str) -> String {
    let cleaned: String = s.chars().map(|c| if c.is_control() || r#"\:*?"<>|"#.contains(c) { '_' } else { c }).collect();
    let t = cleaned.trim().trim_matches('.').trim().to_string();
    if t.is_empty() {
        "Папка".into()
    } else {
        t
    }
}

/// Каталог папки в архиве: «Работа/Проекты» → «Работа/Проекты» (вложенность сохраняется).
fn dir_of(title: &str) -> String {
    title.split('/').map(segment).collect::<Vec<_>>().join("/")
}

/// Год, месяц, день и секунды от начала дня (UTC) для времени Unix.
pub(crate) fn civil(ts: i64) -> (i64, i64, i64, i64) {
    let days = ts.div_euclid(86_400);
    let secs = ts.rem_euclid(86_400);
    // Гражданская дата из числа дней (алгоритм Г. Хиннанта).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day, secs)
}

/// Дата для APPEND (RFC 3501): "28-Nov-2026 16:06:00 +0000".
pub fn imap_date(ts: i64) -> String {
    let (year, month, day, secs) = civil(ts);
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("\"{day:02}-{}-{year:04} {:02}:{:02}:{:02} +0000\"", MONTHS[(month - 1) as usize], secs / 3600, secs % 3600 / 60, secs % 60)
}

/// Время в ISO 8601 (UTC): 2026-11-28T16:06:00Z.
pub fn iso(ts: i64) -> String {
    let (year, month, day, secs) = civil(ts);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", secs / 3600, secs % 3600 / 60, secs % 60)
}

fn failed(server: &Server, what: String) -> impl FnOnce(async_imap::error::Error) -> Error {
    let host = server.host.clone();
    move |e| match e {
        async_imap::error::Error::Io(_) | async_imap::error::Error::ConnectionLost => Error::Network(format!("{host}: {what} — связь оборвалась ({e})")),
        _ => Error::Other(format!("{host}: {what} ({e})")),
    }
}

/// Что известно о письме папки до загрузки: номер, отметки, дата, размер, Message-ID.
struct Head {
    uid: u32,
    seen: bool,
    flagged: bool,
    answered: bool,
    date: i64,
    size: u64,
    message_id: Option<String>,
}

fn head_of(f: &Fetch) -> Option<Head> {
    let uid = f.uid?;
    let (mut seen, mut flagged, mut answered, mut deleted) = (false, false, false, false);
    for flag in f.flags() {
        match flag {
            Flag::Seen => seen = true,
            Flag::Flagged => flagged = true,
            Flag::Answered => answered = true,
            Flag::Deleted => deleted = true,
            _ => {}
        }
    }
    if deleted {
        return None;
    }
    let message_id = f.header().and_then(|raw| mail_parser::MessageParser::default().parse_headers(raw)).and_then(|m| m.message_id().map(str::to_string)).filter(|m| !m.is_empty());
    Some(Head { uid, seen, flagged, answered, date: f.internal_date().map(|d| d.timestamp()).unwrap_or(0), size: u64::from(f.size.unwrap_or(0)), message_id })
}

async fn heads<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(s: &mut Session<S>, server: &Server, folder: &str, title: &str) -> Result<Vec<Head>, Error> {
    let mailbox = timed(server, s.examine(folder), failed(server, format!("папка «{title}» не открылась"))).await?;
    if mailbox.exists == 0 {
        return Ok(Vec::new());
    }
    let fetches = timed(server, async { s.uid_fetch("1:*", "(UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])").await?.try_collect::<Vec<_>>().await }, failed(server, format!("папка «{title}» не прочиталась"))).await?;
    Ok(fetches.iter().filter_map(head_of).collect())
}

fn zip_err(e: impl std::fmt::Display) -> Error {
    Error::Other(format!("архив: {e}"))
}

/// Сделать архив ящика в файл `out` (сначала пишется `out.part`, готовый — переименовывается).
pub async fn make<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(
    s: &mut Session<S>,
    store: &Mutex<Store>,
    account: &Account,
    out: &Path,
    password: Option<&str>,
    progress: &(dyn Fn(Progress) + Send + Sync),
) -> Result<Made, Error> {
    let server = &account.imap;
    let id = account::id_of(&account.email);
    let folders = imap::list_folders(s, server).await?;
    let part = out.with_extension("zip.part");
    let file = std::fs::File::create(&part).map_err(|e| Error::Other(format!("не удалось создать файл {}: {e}", part.display())))?;
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(file));
    let options = {
        let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
        match password {
            Some(p) if !p.is_empty() => o.with_aes_encryption(zip::AesMode::Aes256, p),
            _ => o,
        }
    };
    let mut manifest = Manifest { version: VERSION, app: "Ящик".into(), account: account.email.clone(), made: mailsync::now(), folders: Vec::new(), letters: Vec::new() };
    // Message-ID → номер письма в описи: одно письмо в нескольких папках хранится один раз.
    let mut by_id: HashMap<String, usize> = HashMap::new();
    let total_folders = folders.iter().filter(|f| f.selectable).count();
    for (n, f) in folders.iter().filter(|f| f.selectable).enumerate() {
        manifest.folders.push(ArchFolder { name: f.name.clone(), title: f.title.clone(), role: maildb::role_code(f.role).into() });
        let list = heads(s, server, &f.name, &f.title).await?;
        let mut todo: Vec<Head> = Vec::new();
        for h in list {
            match h.message_id.as_ref().and_then(|m| by_id.get(m)) {
                Some(&i) => manifest.letters[i].folders.push(f.name.clone()),
                None => todo.push(h),
            }
        }
        let dir = dir_of(&f.title);
        let total = todo.len();
        let mut done = 0;
        let mut i = 0;
        while i < todo.len() {
            // Пачка: до 50 писем и до 16 МБ.
            let mut bytes = 0u64;
            let mut end = i;
            while end < todo.len() && end - i < 50 && (end == i || bytes + todo[end].size <= 16 << 20) {
                bytes += todo[end].size;
                end += 1;
            }
            let chunk = &todo[i..end];
            i = end;
            // Уже загруженные на устройство — из базы, остальные — с сервера.
            let mut bodies: HashMap<u32, Vec<u8>> = HashMap::new();
            {
                let st = store.lock().map_err(|_| Error::Other("база занята".into()))?;
                for h in chunk {
                    if let Some(local) = maildb::ids_by_uids(st.conn(), &id, &f.name, &[h.uid]).ok().and_then(|v| v.first().copied()) {
                        if let Ok(Some(raw)) = maildb::body(st.conn(), local) {
                            bodies.insert(h.uid, raw);
                        }
                    }
                }
            }
            let missing: Vec<u32> = chunk.iter().map(|h| h.uid).filter(|u| !bodies.contains_key(u)).collect();
            if !missing.is_empty() {
                let set = missing.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
                let fetches = timed(server, async { s.uid_fetch(&set, "(UID BODY.PEEK[])").await?.try_collect::<Vec<_>>().await }, failed(server, format!("письма папки «{}» не загрузились", f.title))).await?;
                for fe in &fetches {
                    if let (Some(uid), Some(body)) = (fe.uid, fe.body()) {
                        bodies.insert(uid, body.to_vec());
                    }
                }
            }
            for h in chunk {
                // Письмо удалили, пока делался архив, — его и нет.
                let Some(raw) = bodies.remove(&h.uid) else { continue };
                let file = format!("{dir}/{:06}.eml", manifest.letters.len() + 1);
                zip.start_file(file.as_str(), options).map_err(zip_err)?;
                zip.write_all(&raw).map_err(zip_err)?;
                let entry = Entry { file, folders: vec![f.name.clone()], message_id: h.message_id.clone(), date: h.date, seen: h.seen, flagged: h.flagged, answered: h.answered, size: raw.len() as u64, sha256: sha256(&raw) };
                if let Some(m) = &h.message_id {
                    by_id.insert(m.clone(), manifest.letters.len());
                }
                manifest.letters.push(entry);
            }
            done += chunk.len();
            progress(Progress { account: account.email.clone(), folder: format!("{} ({} из {})", f.title, n + 1, total_folders), done, total, bodies: true });
        }
    }
    let json = serde_json::to_vec_pretty(&manifest).map_err(zip_err)?;
    zip.start_file(MANIFEST, options).map_err(zip_err)?;
    zip.write_all(&json).map_err(zip_err)?;
    let mut w = zip.finish().map_err(zip_err)?;
    w.flush().map_err(zip_err)?;
    drop(w);
    std::fs::rename(&part, out).map_err(|e| Error::Other(format!("архив не сохранился: {e}")))?;
    let bytes = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
    Ok(Made { letters: manifest.letters.len(), folders: manifest.folders.len(), bytes })
}

/// Открыть архив и прочитать опись. Архив с паролем без пароля или с неверным — понятная ошибка.
fn open(path: &Path, password: Option<&str>) -> Result<(zip::ZipArchive<std::fs::File>, Manifest), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("Не открылся файл {}: {e}", path.display()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|_| "Это не архив «Ящика» (не ZIP)".to_string())?;
    let text = read(&mut zip, MANIFEST, password)?;
    let manifest: Manifest = serde_json::from_slice(&text).map_err(|_| "Это не архив «Ящика»: опись не читается".to_string())?;
    if manifest.version > VERSION {
        return Err("Архив сделан более новой версией «Ящика» — обновите приложение".into());
    }
    Ok((zip, manifest))
}

fn read(zip: &mut zip::ZipArchive<std::fs::File>, name: &str, password: Option<&str>) -> Result<Vec<u8>, String> {
    let file = match password.filter(|p| !p.is_empty()) {
        Some(p) => zip.by_name_decrypt(name, p.as_bytes()),
        None => zip.by_name(name),
    };
    let mut f = match file {
        Ok(f) => f,
        Err(zip::result::ZipError::FileNotFound) if name == MANIFEST => return Err("Это не архив «Ящика»: нет описи".into()),
        Err(zip::result::ZipError::FileNotFound) => return Err(format!("нет файла {name}")),
        Err(zip::result::ZipError::InvalidPassword) => return Err("Неверный пароль архива".into()),
        Err(zip::result::ZipError::UnsupportedArchive(why)) if why.contains("assword") => return Err("Архив с паролем — введите пароль".into()),
        Err(e) => return Err(format!("архив повреждён: {e}")),
    };
    let mut out = Vec::new();
    f.read_to_end(&mut out).map_err(|e| if password.is_some() { "Неверный пароль архива или архив повреждён".to_string() } else { format!("архив повреждён: {e}") })?;
    Ok(out)
}

/// Проверить архив: все письма на месте и совпадают с описью (SHA-256).
pub fn check(path: &Path, password: Option<&str>) -> Result<Checked, String> {
    let (mut zip, m) = open(path, password)?;
    let mut bad = Vec::new();
    for e in &m.letters {
        match read(&mut zip, &e.file, password) {
            Ok(raw) if raw.len() as u64 == e.size && sha256(&raw) == e.sha256 => {}
            _ => bad.push(e.file.clone()),
        }
    }
    Ok(Checked { account: m.account, made: m.made, letters: m.letters.len(), folders: m.folders.len(), bad })
}

/// Опись архива — без проверки писем (что за ящик, когда сделан).
pub fn manifest(path: &Path, password: Option<&str>) -> Result<Manifest, String> {
    open(path, password).map(|(_, m)| m)
}

/// Восстановить письма из архива в ящик: в их папки (нет — создаётся), с прежними датой и отметками;
/// письма, которые уже есть в папке, пропускаются.
pub async fn restore<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(s: &mut Session<S>, account: &Account, path: &Path, password: Option<&str>, progress: &(dyn Fn(Progress) + Send + Sync)) -> Result<Restored, Error> {
    let server = &account.imap;
    let (mut zip, m) = open(path, password).map_err(Error::Other)?;
    let on_server: HashSet<String> = imap::list_folders(s, server).await?.into_iter().map(|f| f.name).collect();
    let mut out = Restored::default();
    let total = m.letters.iter().map(|e| e.folders.len()).sum::<usize>();
    let mut done = 0;
    for folder in &m.folders {
        let mine: Vec<&Entry> = m.letters.iter().filter(|e| e.folders.contains(&folder.name)).collect();
        if mine.is_empty() {
            continue;
        }
        // Папку «Входящие» не создают: у неё другое имя на этом сервере не бывает (INBOX).
        if !on_server.contains(&folder.name) && folder.role != "inbox" {
            crate::remote::create_folder(s, server, &folder.name).await?;
        }
        let target = if folder.role == "inbox" { "INBOX".to_string() } else { folder.name.clone() };
        // Что уже есть в папке: Message-ID и (для писем без него) дата с размером.
        let present = heads(s, server, &target, &folder.title).await?;
        let mut ids: HashSet<String> = present.iter().filter_map(|h| h.message_id.clone()).collect();
        let mut stamps: HashSet<(i64, u64)> = present.iter().map(|h| (h.date, h.size)).collect();
        for e in mine {
            done += 1;
            let there = match &e.message_id {
                Some(mid) => ids.contains(mid),
                None => stamps.contains(&(e.date, e.size)),
            };
            if there {
                out.skipped += 1;
                continue;
            }
            let raw = read(&mut zip, &e.file, password).map_err(Error::Other)?;
            let flags: Vec<&str> = [(e.seen, "\\Seen"), (e.flagged, "\\Flagged"), (e.answered, "\\Answered")].into_iter().filter(|(on, _)| *on).map(|(_, f)| f).collect();
            let flags = format!("({})", flags.join(" "));
            let date = imap_date(e.date);
            timed(server, s.append(&target, Some(&flags), Some(&date), &raw), failed(server, format!("письмо не вернулось в «{}»", folder.title))).await?;
            out.added += 1;
            if let Some(mid) = &e.message_id {
                ids.insert(mid.clone());
            }
            stamps.insert((e.date, e.size));
            if done % 20 == 0 || done == total {
                progress(Progress { account: account.email.clone(), folder: folder.title.clone(), done, total, bodies: true });
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_for_append() {
        assert_eq!(imap_date(0), "\"01-Jan-1970 00:00:00 +0000\"");
        assert_eq!(imap_date(1_764_345_960), "\"28-Nov-2025 16:06:00 +0000\"");
        assert_eq!(imap_date(951_782_400), "\"29-Feb-2000 00:00:00 +0000\"");
        assert_eq!(iso(1_764_345_960), "2025-11-28T16:06:00Z");
    }

    #[test]
    fn folder_paths_in_the_archive() {
        assert_eq!(dir_of("Работа/Проекты"), "Работа/Проекты");
        assert_eq!(dir_of("Счета: 2026?"), "Счета_ 2026_");
        assert_eq!(dir_of(".."), "Папка");
    }
}

#[cfg(test)]
mod server_tests {
    use super::*;
    use crate::account::Server;
    use crate::imap::tests::{demo, pymap, rt};
    use crate::mailsync::Options;
    use crate::queue::tests::store;
    use crate::remote;
    use tokio::net::TcpStream;

    #[test]
    fn archive_check_and_restore_with_a_real_server() {
        let Some(p) = pymap() else { return };
        let (dir, store) = store();
        let server = Server::new("127.0.0.1", p.port);
        let account = demo("demopass", server.clone());
        let quiet = |_: Progress| ();
        rt().block_on(async {
            let connect = || async {
                let tcp = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
                crate::imap::login(async_imap::Client::new(tcp), &account, &server).await.unwrap()
            };
            let mut s = connect().await;
            // Своя папка по-русски и письмо, лежащее в двух папках (как ярлыки Gmail).
            let work = crate::imap::encode_utf7("Работа");
            s.create(&work).await.unwrap();
            let letter = "From: boss@example.com\r\nSubject: =?UTF-8?B?0J/Qu9Cw0L0=?=\r\nMessage-ID: <plan-1@example.com>\r\n\r\nПлан на неделю\r\n";
            remote::append(&mut s, &server, &work, "(\\Seen \\Flagged)", letter.as_bytes()).await.unwrap();
            remote::append(&mut s, &server, "INBOX", "(\\Seen \\Flagged)", letter.as_bytes()).await.unwrap();

            // Архив без писем на устройстве — всё с сервера.
            let a = dir.join("first.zip");
            let made = make(&mut s, &store, &account, &a, None, &quiet).await.unwrap();
            assert!(made.letters >= 6 && made.folders >= 4, "{made:?}");
            assert!(!dir.join("first.zip.part").exists());
            let m = manifest(&a, None).unwrap();
            let plan: Vec<&Entry> = m.letters.iter().filter(|e| e.message_id.as_deref() == Some("plan-1@example.com")).collect();
            assert_eq!(plan.len(), 1, "письмо в двух папках — один раз");
            assert_eq!(plan[0].folders.len(), 2);
            assert!(plan[0].seen && plan[0].flagged);
            let checked = check(&a, None).unwrap();
            assert_eq!((checked.letters, checked.bad.len()), (made.letters, 0));

            // Те же письма из базы (загружены заранее) — тот же архив по содержимому.
            mailsync::sync_session(&mut s, &store, &account, &Options { since: None, max_size: mailsync::MAX_SIZE }, &quiet).await.unwrap();
            let b = dir.join("second.zip");
            make(&mut s, &store, &account, &b, Some("тайна 2026"), &quiet).await.unwrap();
            let sums = |m: &Manifest| m.letters.iter().map(|e| e.sha256.clone()).collect::<HashSet<_>>();
            assert_eq!(sums(&manifest(&b, Some("тайна 2026")).unwrap()), sums(&m));
            // С паролем: без него и с неверным — не открыть.
            assert!(check(&b, None).unwrap_err().contains("пароль"));
            assert!(check(&b, Some("не тот")).unwrap_err().contains("пароль"));
            assert!(check(&b, Some("тайна 2026")).unwrap().bad.is_empty());

            // Беда: письмо из «Входящих» и вся папка «Работа» пропали на сервере.
            s.select("INBOX").await.unwrap();
            let uids = remote::find_message_id(&mut s, &server, "INBOX", "plan-1@example.com").await.unwrap();
            for uid in uids {
                remote::expunge(&mut s, &server, "INBOX", uid).await.unwrap();
            }
            s.delete(&work).await.unwrap();
            let r = restore(&mut s, &account, &b, Some("тайна 2026"), &quiet).await.unwrap();
            assert_eq!(r.added, 2, "в обе папки, папка «Работа» создана заново");
            assert_eq!(r.skipped, made.letters + 1 - 2);
            // Дата и отметки — как были.
            let back = heads(&mut s, &server, &work, "Работа").await.unwrap();
            assert_eq!(back.len(), 1);
            assert!(back[0].seen && back[0].flagged);
            assert_eq!(back[0].date, plan[0].date);
            // Ещё раз — ничего нового: дублей нет.
            let again = restore(&mut s, &account, &b, Some("тайна 2026"), &quiet).await.unwrap();
            assert_eq!(again.added, 0);
            remote::logout(s).await;
        });
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }
}
