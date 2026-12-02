//! Загрузка ящика с сервера: папки, заголовки новых писем (новые — первыми), отметки и письма,
//! которых на сервере больше нет. Тексты писем загружаются отдельно, когда письмо открывают.
//!
//! Сеть и база не держат друг друга: письма приходят пачками, и каждая пачка записывается в базу
//! короткой транзакцией — экраны тем временем читают базу.

use crate::account::{self, Account};
use crate::imap::{self, timed, Error, Folder};
use crate::letter;
use crate::maildb::{self, Flags, Header};
use crate::Store;
use async_imap::imap_proto::BodyStructure;
use async_imap::types::{Fetch, Flag};
use async_imap::Session;
use futures::TryStreamExt;
use serde::Serialize;
use std::collections::HashMap;
use std::fmt::Debug;
use std::sync::Mutex;
use tokio::io::{AsyncRead, AsyncWrite};

/// Сколько заголовков просить за один запрос.
const BATCH: usize = 200;

/// Какие поля заголовка нужны для списка и цепочек.
const FIELDS: &str = "(UID FLAGS INTERNALDATE RFC822.SIZE BODYSTRUCTURE BODY.PEEK[HEADER.FIELDS (DATE FROM TO CC SUBJECT MESSAGE-ID IN-REPLY-TO REFERENCES LIST-ID LIST-UNSUBSCRIBE LIST-UNSUBSCRIBE-POST PRECEDENCE AUTOCRYPT)])";

/// Как идёт загрузка — для экрана.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub account: String,
    pub folder: String,
    pub done: usize,
    pub total: usize,
    /// Загружаются письма целиком (для чтения без сети), а не заголовки.
    pub bodies: bool,
}

/// Что загружать, кроме заголовков (их — всегда все).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// Письма целиком — новее этого времени (секунды Unix); `None` — все.
    pub since: Option<i64>,
    /// Письма больше — только когда их откроют.
    pub max_size: u32,
}

impl Default for Options {
    fn default() -> Self {
        Options { since: Some(now() - 31 * DAY), max_size: MAX_SIZE }
    }
}

/// Письма больше 10 МБ (обычно с большими вложениями) заранее не загружаются.
pub const MAX_SIZE: u32 = 10 * 1024 * 1024;

const DAY: i64 = 24 * 3600;

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Сколько писем загружать целиком за один запрос: не больше 50 и не больше 16 МБ.
const BODY_BATCH: usize = 50;
const BODY_BYTES: u64 = 16 * 1024 * 1024;

/// Итог загрузки ящика.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Stats {
    pub new: usize,
    pub changed: usize,
    pub removed: usize,
    /// Загружено целиком заранее.
    pub bodies: usize,
    /// Папок перечитано целиком и пропущено (на сервере в них ничего не изменилось — CONDSTORE).
    #[serde(skip)]
    pub scanned: usize,
    #[serde(skip)]
    pub skipped: usize,
}

/// Через сколько повторить загрузку, если сервер оборвал соединение посреди неё.
const AGAIN: std::time::Duration = std::time::Duration::from_secs(8);

/// Загрузить ящик: вход, папки, заголовки писем каждой папки, потом письма целиком — по настройке. Сервер
/// оборвал соединение посреди загрузки (Яндекс так делает, когда соединений с ящиком много) — ещё раз новым
/// соединением через несколько секунд: загруженные папки при этом проходят быстро (CONDSTORE — пропускаются).
pub async fn sync_account(store: &Mutex<Store>, account: &Account, opts: &Options, progress: &(dyn Fn(Progress) + Send + Sync)) -> Result<Stats, Error> {
    let mut again = true;
    loop {
        let client = imap::connect(&account.imap, imap::mozilla_roots()).await?;
        let mut session = imap::login(client, account, &account.imap).await?;
        let result = sync_session(&mut session, store, account, opts, progress).await;
        let _ = tokio::time::timeout(imap::WAIT, session.logout()).await;
        match result {
            Err(Error::Network(_)) if again => {
                again = false;
                tokio::time::sleep(AGAIN).await;
            }
            r => return r,
        }
    }
}

pub(crate) async fn sync_session<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(
    session: &mut Session<S>,
    store: &Mutex<Store>,
    account: &Account,
    opts: &Options,
    progress: &(dyn Fn(Progress) + Send + Sync),
) -> Result<Stats, Error> {
    let id = account::id_of(&account.email);
    let condstore = enable_condstore(session, &account.imap).await;
    let folders = imap::list_folders(session, &account.imap).await?;
    with_db(store, |db| maildb::save_folders(db, &id, &folders))?;
    let mut stats = Stats::default();
    // Папки уже по порядку: «Входящие», «Отправленные», «Черновики», «Спам», «Корзина», потом остальные.
    for f in folders.iter().filter(|f| f.selectable) {
        sync_folder(session, store, account, &id, f, condstore, &mut stats, progress).await?;
    }
    with_db(store, |db| maildb::prune_threads(db).map(|_| ()))?;
    stats.bodies = prefetch(session, store, account, &id, opts, progress).await?;
    if let Some(since) = opts.since {
        // Недавно открытые старые письма остаются ещё неделю: их могли открыть, чтобы прочитать в дороге.
        with_db(store, |db| maildb::prune_bodies(db, since, now() - 7 * DAY).map(|_| ()))?;
    }
    Ok(stats)
}

/// Перечитать только эти папки ящика (имена на сервере) — после действий на сервере: письмо сразу видно там,
/// куда оно попало (в «Отправленных», «Корзине», другой папке), не дожидаясь проверки всей почты.
pub async fn sync_folders(store: &Mutex<Store>, account: &Account, names: &[String], progress: &(dyn Fn(Progress) + Send + Sync)) -> Result<Stats, Error> {
    if names.is_empty() {
        return Ok(Stats::default());
    }
    let client = imap::connect(&account.imap, imap::mozilla_roots()).await?;
    let mut session = imap::login(client, account, &account.imap).await?;
    let result = folders_session(&mut session, store, account, names, progress).await;
    let _ = tokio::time::timeout(imap::WAIT, session.logout()).await;
    result
}

pub(crate) async fn folders_session<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(
    session: &mut Session<S>,
    store: &Mutex<Store>,
    account: &Account,
    names: &[String],
    progress: &(dyn Fn(Progress) + Send + Sync),
) -> Result<Stats, Error> {
    let id = account::id_of(&account.email);
    let condstore = enable_condstore(session, &account.imap).await;
    let folders = imap::list_folders(session, &account.imap).await?;
    with_db(store, |db| maildb::save_folders(db, &id, &folders))?;
    let mut stats = Stats::default();
    for f in folders.iter().filter(|f| f.selectable && names.contains(&f.name)) {
        sync_folder(session, store, account, &id, f, condstore, &mut stats, progress).await?;
    }
    with_db(store, |db| maildb::prune_threads(db).map(|_| ()))?;
    Ok(stats)
}

/// Загрузить только «Входящие» ящика — когда сервер сообщил о новом письме (IMAP IDLE): быстрее, чем весь
/// ящик. Ящик, который ещё ни разу не загружался, ждёт полной загрузки.
pub async fn sync_inbox(store: &Mutex<Store>, account: &Account, opts: &Options, progress: &(dyn Fn(Progress) + Send + Sync)) -> Result<Stats, Error> {
    let id = account::id_of(&account.email);
    let Some(name) = with_db(store, |db| maildb::folder_with_role(db, &id, imap::Role::Inbox))? else {
        return Ok(Stats::default());
    };
    let folder = Folder { name, title: "Входящие".into(), role: imap::Role::Inbox, selectable: true };
    let client = imap::connect(&account.imap, imap::mozilla_roots()).await?;
    let mut session = imap::login(client, account, &account.imap).await?;
    let result = inbox_session(&mut session, store, account, &folder, opts, progress).await;
    let _ = tokio::time::timeout(imap::WAIT, session.logout()).await;
    result
}

pub(crate) async fn inbox_session<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(
    session: &mut Session<S>,
    store: &Mutex<Store>,
    account: &Account,
    folder: &Folder,
    opts: &Options,
    progress: &(dyn Fn(Progress) + Send + Sync),
) -> Result<Stats, Error> {
    let id = account::id_of(&account.email);
    let condstore = enable_condstore(session, &account.imap).await;
    let mut stats = Stats::default();
    sync_folder(session, store, account, &id, folder, condstore, &mut stats, progress).await?;
    with_db(store, |db| maildb::prune_threads(db).map(|_| ()))?;
    stats.bodies = prefetch(session, store, account, &id, opts, progress).await?;
    Ok(stats)
}

/// Загрузить заранее письма целиком — чтобы читать без сети и искать по тексту. Новые первыми, пачками.
async fn prefetch<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(
    session: &mut Session<S>,
    store: &Mutex<Store>,
    account: &Account,
    id: &str,
    opts: &Options,
    progress: &(dyn Fn(Progress) + Send + Sync),
) -> Result<usize, Error> {
    let server = &account.imap;
    let mut tried: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let mut done = 0;
    // Свои ключи: зашифрованные письма расшифровываются для поиска и начала текста (база и так зашифрована).
    let keys: Vec<crate::crypt::SignedSecretKey> = store.lock().map(|st| crate::crypt::own_keys(&st).into_iter().map(|(_, k)| k).collect()).unwrap_or_default();
    loop {
        let wanted: Vec<maildb::Wanted> = with_db(store, |db| maildb::wanted_bodies(db, id, opts.since, opts.max_size, 500))?.into_iter().filter(|w| !tried.contains(&w.id)).collect();
        if wanted.is_empty() {
            return Ok(done);
        }
        let total = done + wanted.len();
        let mut folders: Vec<&str> = wanted.iter().map(|w| w.folder.as_str()).collect();
        folders.sort_unstable();
        folders.dedup();
        for folder in folders {
            let items: Vec<&maildb::Wanted> = wanted.iter().filter(|w| w.folder == folder).collect();
            timed(server, session.examine(folder), imap::step_failed(server, format!("папка «{folder}» не открылась"))).await?;
            let mut i = 0;
            while i < items.len() {
                // Пачка: до 50 писем и до 16 МБ (одно большое письмо — отдельной пачкой).
                let mut bytes = 0u64;
                let mut end = i;
                while end < items.len() && end - i < BODY_BATCH && (end == i || bytes + u64::from(items[end].size) <= BODY_BYTES) {
                    bytes += u64::from(items[end].size);
                    end += 1;
                }
                let chunk = &items[i..end];
                i = end;
                for w in chunk {
                    tried.insert(w.id);
                }
                let set = uid_set(&chunk.iter().map(|w| w.uid).collect::<Vec<_>>());
                let fetches = timed(server, async { session.uid_fetch(&set, "(UID BODY.PEEK[])").await?.try_collect::<Vec<_>>().await }, imap::step_failed(server, format!("письма папки «{folder}» не загрузились"))).await?;
                let bodies: Vec<(i64, Vec<u8>)> = fetches
                    .iter()
                    .filter_map(|f| {
                        let uid = f.uid?;
                        let body = f.body()?;
                        chunk.iter().find(|w| w.uid == uid).map(|w| (w.id, body.to_vec()))
                    })
                    .collect();
                // Разбор текста — вне блокировки базы: экраны в это время читают письма.
                let texts: Vec<maildb::Indexed> = bodies.iter().map(|(_, raw)| crate::crypt::index(raw, &keys)).collect();
                with_db(store, |db| {
                    for ((mid, raw), ix) in bodies.iter().zip(&texts) {
                        maildb::save_body_with(db, *mid, raw, ix)?;
                    }
                    Ok(())
                })?;
                done += bodies.len();
                progress(Progress { account: account.email.clone(), folder: folder.to_string(), done, total, bodies: true });
            }
        }
    }
}

/// Новая своя папка ящика на сервере: CREATE и SUBSCRIBE (её увидят и другие почтовые программы), потом
/// список папок ящика в базе — заново. `title` — название по-человечески; возвращается имя папки на сервере.
/// Папка — на верхнем уровне, а если все папки сервера живут внутри «INBOX» (так у некоторых серверов), — там же.
pub async fn create_folder(store: &Mutex<Store>, account: &Account, title: &str) -> Result<String, Error> {
    let client = imap::connect(&account.imap, imap::mozilla_roots()).await?;
    let mut session = imap::login(client, account, &account.imap).await?;
    let result = create_folder_in(&mut session, store, account, title).await;
    let _ = tokio::time::timeout(imap::WAIT, session.logout()).await;
    result
}

pub(crate) async fn create_folder_in<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(session: &mut Session<S>, store: &Mutex<Store>, account: &Account, title: &str) -> Result<String, Error> {
    let title = title.trim();
    if title.is_empty() {
        return Err(Error::Other("Впишите название папки.".into()));
    }
    let server = &account.imap;
    let names = timed(server, async { session.list(Some(""), Some("*")).await?.try_collect::<Vec<_>>().await }, |e| Error::Other(format!("{} не отдал список папок: {e}", server.host))).await?;
    let delimiter = names.iter().find_map(|n| n.delimiter().map(str::to_string));
    if let Some(d) = delimiter.as_deref().filter(|d| title.contains(d)) {
        return Err(Error::Other(format!("Знак «{d}» в названии папки нельзя: им сервер отделяет вложенные папки.")));
    }
    let name = format!("{}{}", personal_prefix(&names.iter().map(|n| n.name()).collect::<Vec<_>>(), delimiter.as_deref()), imap::encode_utf7(title));
    let same = imap::decode_utf7(&name).to_lowercase();
    if names.iter().any(|n| imap::decode_utf7(n.name()).to_lowercase() == same) {
        return Err(Error::Other(format!("Папка «{title}» уже есть.")));
    }
    timed(server, session.create(&name), |e| match e {
        async_imap::error::Error::No(text) | async_imap::error::Error::Bad(text) => Error::Other(format!("{} не создал папку «{title}»: {}", server.host, text.trim())),
        async_imap::error::Error::Io(_) | async_imap::error::Error::ConnectionLost => Error::Network(format!("{}: связь оборвалась — папка не создана.", server.host)),
        other => Error::Other(format!("{} не создал папку «{title}» ({other}).", server.host)),
    })
    .await?;
    // Подписка — чтобы папку показывали и программы, которые видят только подписанные; не вышло — не беда.
    let _ = timed(server, session.subscribe(&name), |e| Error::Other(e.to_string())).await;
    let folders = imap::list_folders(session, server).await?;
    with_db(store, |db| maildb::save_folders(db, &account::id_of(&account.email), &folders))?;
    Ok(name)
}

/// Где на сервере живут свои папки: на верхнем уровне (`""`) или внутри «INBOX» («INBOX.»), если там
/// все папки, кроме самих «Входящих».
fn personal_prefix(names: &[&str], delimiter: Option<&str>) -> String {
    let Some(d) = delimiter else { return String::new() };
    let inner = format!("INBOX{d}");
    let others: Vec<&&str> = names.iter().filter(|n| !n.eq_ignore_ascii_case("INBOX")).collect();
    let all_inside = !others.is_empty() && others.iter().all(|n| n.len() > inner.len() && n.get(..inner.len()).is_some_and(|p| p.eq_ignore_ascii_case(&inner)));
    // Так, как пишет сам сервер: «INBOX.» или «inbox.».
    match others.first().and_then(|n| n.get(..inner.len())) {
        Some(p) if all_inside => p.to_string(),
        _ => String::new(),
    }
}

fn with_db<T>(store: &Mutex<Store>, f: impl FnOnce(&mut rusqlite::Connection) -> maildb::Result<T>) -> Result<T, Error> {
    let mut st = store.lock().map_err(|_| Error::Other("база занята".to_string()))?;
    f(st.conn_mut()).map_err(|e| Error::Other(format!("база писем: {e}")))
}

/// Включить CONDSTORE (RFC 7162), если сервер умеет: тогда у папки есть HIGHESTMODSEQ — по нему видно, что в
/// папке ничего не изменилось (её можно не перечитывать) или какие отметки изменились с прошлой проверки.
async fn enable_condstore<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(session: &mut Session<S>, server: &account::Server) -> bool {
    let failed = |e: async_imap::error::Error| Error::Other(e.to_string());
    let Ok(caps) = timed(server, session.capabilities(), failed).await else { return false };
    if !(caps.has_str("CONDSTORE") && caps.has_str("ENABLE")) {
        return false;
    }
    timed(server, session.run_command_and_check_ok("ENABLE CONDSTORE"), failed).await.is_ok()
}

/// Как перечитать папку: не трогать (на сервере в ней ничего не изменилось), взять только отметки,
/// изменившиеся с прошлой проверки, или целиком.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scan {
    Skip,
    Flags(u64),
    Full,
}

/// Папка перечитывается целиком хотя бы раз в 6 часов — на случай, если сервер о чём-то не сообщил.
const FULL_EVERY: i64 = 6 * 3600;

fn plan(before: &maildb::FolderState, now_state: &maildb::FolderState, now: i64) -> Scan {
    let (Some(old), Some(new)) = (before.modseq, now_state.modseq) else { return Scan::Full };
    if before.scanned.is_none_or(|t| now - t >= FULL_EVERY) || before.uidnext != now_state.uidnext || before.total != now_state.total {
        return Scan::Full;
    }
    match new.cmp(&old) {
        std::cmp::Ordering::Equal => Scan::Skip,
        std::cmp::Ordering::Greater => Scan::Flags(old),
        std::cmp::Ordering::Less => Scan::Full,
    }
}

#[allow(clippy::too_many_arguments)]
async fn sync_folder<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(
    session: &mut Session<S>,
    store: &Mutex<Store>,
    account: &Account,
    id: &str,
    folder: &Folder,
    condstore: bool,
    stats: &mut Stats,
    progress: &(dyn Fn(Progress) + Send + Sync),
) -> Result<(), Error> {
    let server = &account.imap;
    let mailbox = timed(server, session.examine(&folder.name), imap::step_failed(server, format!("папка «{}» не открылась", folder.title))).await?;
    let validity = mailbox.uid_validity.unwrap_or(0);
    if with_db(store, |db| maildb::uidvalidity(db, id, &folder.name))? != Some(validity) {
        with_db(store, |db| maildb::reset_folder(db, id, &folder.name, validity))?;
    }
    let before = with_db(store, |db| maildb::folder_state(db, id, &folder.name))?;
    let mut after = maildb::FolderState { modseq: mailbox.highest_modseq.filter(|_| condstore), uidnext: mailbox.uid_next, total: Some(mailbox.exists), scanned: before.scanned };
    match plan(&before, &after, now()) {
        Scan::Skip => {
            stats.skipped += 1;
            return Ok(());
        }
        Scan::Flags(since) => {
            // Только письма, у которых что-то изменилось с прошлой проверки (CHANGEDSINCE).
            let fetches = timed(
                server,
                async { session.uid_fetch("1:*", format!("(UID FLAGS) (CHANGEDSINCE {since})")).await?.try_collect::<Vec<_>>().await },
                imap::step_failed(server, format!("не удалось прочитать папку «{}»", folder.title)),
            )
            .await?;
            let mut changed = Vec::new();
            let mut gone = Vec::new();
            for f in &fetches {
                let Some(uid) = f.uid else { continue };
                let (flags, deleted) = flags_of(f.flags());
                if deleted {
                    gone.push(uid);
                } else {
                    changed.push((uid, flags));
                }
            }
            if !gone.is_empty() {
                with_db(store, |db| maildb::remove(db, id, &folder.name, &gone))?;
            }
            if !changed.is_empty() {
                with_db(store, |db| maildb::set_flags(db, id, &folder.name, &changed))?;
            }
            stats.removed += gone.len();
            stats.changed += changed.len();
            with_db(store, |db| maildb::set_folder_state(db, id, &folder.name, &after))?;
            return Ok(());
        }
        Scan::Full => {}
    }
    stats.scanned += 1;

    // Что на сервере сейчас: номера писем и отметки (удалённые, но ещё не стёртые — как будто их нет).
    let on_server: HashMap<u32, Flags> = if mailbox.exists == 0 {
        HashMap::new()
    } else {
        let fetches = timed(server, async { session.uid_fetch("1:*", "(UID FLAGS)").await?.try_collect::<Vec<_>>().await }, imap::step_failed(server, format!("не удалось прочитать папку «{}»", folder.title))).await?;
        fetches
            .iter()
            .filter_map(|f| {
                let (flags, deleted) = flags_of(f.flags());
                let uid = f.uid?;
                (!deleted).then_some((uid, flags))
            })
            .collect()
    };
    let local: HashMap<u32, Flags> = with_db(store, |db| maildb::known(db, id, &folder.name))?.into_iter().collect();

    let gone: Vec<u32> = local.keys().filter(|uid| !on_server.contains_key(uid)).copied().collect();
    let changed: Vec<(u32, Flags)> = on_server.iter().filter(|(uid, f)| local.get(uid).is_some_and(|l| l != *f)).map(|(u, f)| (*u, *f)).collect();
    let mut new: Vec<u32> = on_server.keys().filter(|uid| !local.contains_key(uid)).copied().collect();
    new.sort_unstable_by(|a, b| b.cmp(a));
    if !gone.is_empty() {
        with_db(store, |db| maildb::remove(db, id, &folder.name, &gone))?;
    }
    if !changed.is_empty() {
        with_db(store, |db| maildb::set_flags(db, id, &folder.name, &changed))?;
    }
    stats.removed += gone.len();
    stats.changed += changed.len();

    let total = new.len();
    let mut done = 0;
    for chunk in new.chunks(BATCH) {
        let set = uid_set(chunk);
        let fetches = timed(server, async { session.uid_fetch(&set, FIELDS).await?.try_collect::<Vec<_>>().await }, imap::step_failed(server, format!("письма папки «{}» не загрузились", folder.title))).await?;
        let headers: Vec<Header> = fetches.iter().filter_map(header_of).filter(|h| !h.deleted).map(|h| h.header).collect();
        with_db(store, |db| maildb::save_messages(db, id, &folder.name, &headers))?;
        note_keys(store, account, folder, &headers);
        done += chunk.len();
        stats.new += headers.len();
        progress(Progress { account: account.email.clone(), folder: folder.title.clone(), done, total, bodies: false });
    }
    // Как папка выглядела в начале проверки: письма, пришедшие за это время, следующая проверка увидит.
    after.scanned = Some(now());
    with_db(store, |db| maildb::set_folder_state(db, id, &folder.name, &after))?;
    Ok(())
}

/// Ключи собеседников из заголовков Autocrypt новых писем — записями kit на все устройства. Свои письма,
/// «Спам» и «Корзина» не в счёт: в спаме чужой ключ под чужим адресом подсунуть проще всего.
fn note_keys(store: &Mutex<Store>, account: &Account, folder: &Folder, headers: &[Header]) {
    if matches!(folder.role, imap::Role::Junk | imap::Role::Trash | imap::Role::Sent | imap::Role::Drafts) {
        return;
    }
    let peers: Vec<crate::crypt::Peer> = headers
        .iter()
        .filter(|h| !h.from_addr.eq_ignore_ascii_case(&account.email))
        .filter_map(|h| crate::crypt::peer_from(h.autocrypt.as_deref()?, &h.from_addr, h.date.min(now())))
        .collect();
    if peers.is_empty() {
        return;
    }
    if let Ok(mut st) = store.lock() {
        for p in peers {
            let _ = crate::crypt::note(&mut st, p);
        }
    }
}

/// Поиск по тексту писем на сервере ящика — в папках места (или везде, кроме «Спама» и «Корзины»).
/// Находит и письма, которых целиком на устройстве нет. Возвращает номера писем в базе.
pub async fn search_server(store: &Mutex<Store>, account: &Account, place: &maildb::Place, everywhere: bool, query: &str) -> Result<Vec<i64>, Error> {
    let id = account::id_of(&account.email);
    let folders = with_db(store, |db| maildb::search_folders(db, &id, place, everywhere))?;
    let words = crate::search::server_words(query);
    if folders.is_empty() || words.is_empty() {
        return Ok(Vec::new());
    }
    let mut session = crate::remote::session(account).await?;
    let mut ids = Vec::new();
    let mut result = Ok(());
    for folder in &folders {
        match crate::remote::search_text(&mut session, &account.imap, folder, &words).await {
            Ok(uids) => ids.extend(with_db(store, |db| maildb::ids_by_uids(db, &id, folder, &uids))?),
            Err(e) => {
                result = Err(e);
                break;
            }
        }
    }
    crate::remote::logout(session).await;
    result.map(|()| ids)
}

/// Номера писем для запроса: подряд идущие — диапазоном, «101:104,200».
pub(crate) fn uid_set(uids: &[u32]) -> String {
    let mut sorted = uids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let start = sorted[i];
        let mut end = start;
        while i + 1 < sorted.len() && sorted[i + 1] == end + 1 {
            i += 1;
            end = sorted[i];
        }
        out.push(if start == end { start.to_string() } else { format!("{start}:{end}") });
        i += 1;
    }
    out.join(",")
}

fn flags_of<'a>(flags: impl Iterator<Item = Flag<'a>>) -> (Flags, bool) {
    let mut out = Flags::default();
    let mut deleted = false;
    for f in flags {
        match f {
            Flag::Seen => out.seen = true,
            Flag::Flagged => out.flagged = true,
            Flag::Answered => out.answered = true,
            Flag::Deleted => deleted = true,
            _ => {}
        }
    }
    (out, deleted)
}

struct Parsed {
    header: Header,
    deleted: bool,
}

/// Заголовок из ответа сервера: поля письма — через mail-parser (RFC 2047, старые кодировки).
fn header_of(f: &Fetch) -> Option<Parsed> {
    let uid = f.uid?;
    let (flags, deleted) = flags_of(f.flags());
    let encrypted = f.bodystructure().is_some_and(|b| matches!(b, BodyStructure::Multipart { common, .. } if common.ty.subtype.eq_ignore_ascii_case("encrypted")));
    // У зашифрованного вложения внутри — видно только после расшифровки.
    let attachments = !encrypted && f.bodystructure().is_some_and(has_attachment);
    let mut h = Header { uid, flags, size: f.size.unwrap_or(0), attachments, encrypted, ..Default::default() };
    let mut sent = None;
    let fixed = f.header().map(letter::fix_headers);
    if let Some(m) = fixed.as_deref().and_then(|raw| mail_parser::MessageParser::default().parse_headers(raw)) {
        h.subject = clean(m.subject().unwrap_or(""));
        if let Some(from) = m.from().and_then(|l| l.first()) {
            h.from_name = clean(from.name().unwrap_or(""));
            h.from_addr = from.address().unwrap_or("").to_string();
        }
        let mut people = Vec::new();
        let mut addrs = Vec::new();
        for list in [m.to(), m.cc()].into_iter().flatten() {
            for p in list.iter() {
                let addr = p.address().unwrap_or("");
                people.push(clean(p.name().filter(|n| !n.trim().is_empty()).unwrap_or(addr)));
                addrs.push(addr.to_string());
            }
        }
        h.recipients = people.join(", ");
        h.recipient_addrs = addrs.join(" ");
        h.message_id = m.message_id().map(str::to_string);
        h.in_reply_to = ids(m.in_reply_to()).into_iter().next();
        h.references = ids(m.references());
        let list = crate::lists::of(&m, &h.from_addr);
        h.list = list.name;
        h.unsubscribe = list.unsubscribe;
        h.one_click = list.one_click;
        // Autocrypt — только у письма с одним отправителем (так велит Autocrypt).
        if m.from().and_then(|a| a.as_list()).is_some_and(|l| l.len() == 1) {
            h.autocrypt = m.header_raw("Autocrypt").map(|v| v.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        sent = m.date().map(|d| d.to_timestamp());
    }
    h.date = f.internal_date().map(|d| d.timestamp()).or(sent).unwrap_or(0);
    Some(Parsed { header: h, deleted })
}

/// Message-ID из In-Reply-To и References (без угловых скобок — так их хранит и mail-parser).
fn ids(v: &mail_parser::HeaderValue) -> Vec<String> {
    match v {
        mail_parser::HeaderValue::Text(t) => vec![t.trim().to_string()],
        mail_parser::HeaderValue::TextList(l) => l.iter().map(|t| t.trim().to_string()).collect(),
        _ => Vec::new(),
    }
    .into_iter()
    .filter(|i| !i.is_empty())
    .collect()
}

/// Без переводов строк и лишних пробелов: тема и имена — в одну строку.
fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Есть ли вложения: часть с disposition «attachment» или файл (не текст и не картинка в тексте).
fn has_attachment(b: &BodyStructure<'_>) -> bool {
    match b {
        BodyStructure::Multipart { bodies, .. } => bodies.iter().any(has_attachment),
        // Подпись письма OpenPGP — не вложение.
        BodyStructure::Basic { common, .. } if common.ty.ty.eq_ignore_ascii_case("application") && common.ty.subtype.eq_ignore_ascii_case("pgp-signature") => false,
        BodyStructure::Basic { common, .. } | BodyStructure::Text { common, .. } | BodyStructure::Message { common, .. } => {
            match common.disposition.as_ref().map(|d| d.ty.to_ascii_lowercase()) {
                Some(d) if d == "attachment" => true,
                Some(d) if d == "inline" => false,
                _ => matches!(b, BodyStructure::Message { .. }) || matches!(common.ty.ty.to_ascii_lowercase().as_str(), "application" | "audio" | "video"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::Server;
    use crate::imap::tests::{demo, pymap, rt};
    use crate::imap::Role;
    use crate::maildb::Place;
    use tokio::net::TcpStream;

    /// CONDSTORE: папку без перемен не перечитывать, изменившиеся отметки — брать одни, а новое письмо или
    /// удаление — перечитать папку целиком.
    #[test]
    fn condstore_reads_only_what_changed() {
        let Some(d) = crate::imap::tests::dovecot() else { return };
        let (dir, store) = store();
        let server = Server::new("127.0.0.1", d.port);
        let account = Account { email: "test@example.com".into(), login: "test".into(), ..demo("pass", server.clone()) };
        rt().block_on(async {
            let tcp = TcpStream::connect(("127.0.0.1", d.port)).await.unwrap();
            let mut session = imap::login(async_imap::Client::new(tcp), &account, &server).await.unwrap();
            let letter = |i: u32| format!("From: a@example.com\r\nSubject: Письмо {i}\r\nMessage-ID: <c{i}@example.com>\r\n\r\nтекст {i}\r\n").into_bytes();
            for i in 1..=3 {
                session.append("INBOX", None, None, &letter(i)).await.unwrap();
            }
            let all = Options { since: None, max_size: MAX_SIZE };
            let quiet = |_p: Progress| {};
            let first = sync_session(&mut session, &store, &account, &all, &quiet).await.unwrap();
            assert_eq!((first.new, first.scanned, first.skipped), (3, 1, 0));
            // Ничего не изменилось — папка не перечитывается.
            let idle = sync_session(&mut session, &store, &account, &all, &quiet).await.unwrap();
            assert_eq!((idle.new, idle.scanned, idle.skipped), (0, 0, 1));
            // Письмо прочитали в другой программе — берётся только оно.
            session.select("INBOX").await.unwrap();
            let _: Vec<_> = session.uid_store("2", "+FLAGS (\\Seen)").await.unwrap().try_collect().await.unwrap();
            let flags = sync_session(&mut session, &store, &account, &all, &quiet).await.unwrap();
            assert_eq!((flags.changed, flags.scanned, flags.skipped), (1, 0, 0));
            let seen = |subject: &str| maildb::list(store.lock().unwrap().conn(), &Place::Role(Role::Inbox), "", None, 10).unwrap().rows.into_iter().find(|r| r.subject == subject).unwrap().flags.seen;
            assert!(seen("Письмо 2") && !seen("Письмо 1"));
            // Помечено удалённым — пропадает без перечитывания; новое письмо — папка перечитывается целиком.
            session.select("INBOX").await.unwrap();
            let _: Vec<_> = session.uid_store("1", "+FLAGS (\\Deleted)").await.unwrap().try_collect().await.unwrap();
            let deleted = sync_session(&mut session, &store, &account, &all, &quiet).await.unwrap();
            assert_eq!((deleted.removed, deleted.scanned), (1, 0));
            session.append("INBOX", None, None, &letter(4)).await.unwrap();
            let fresh = sync_session(&mut session, &store, &account, &all, &quiet).await.unwrap();
            assert_eq!((fresh.new, fresh.scanned), (1, 1));
            let subjects: Vec<String> = maildb::list(store.lock().unwrap().conn(), &Place::Role(Role::Inbox), "", None, 10).unwrap().rows.into_iter().map(|r| r.subject).collect();
            assert_eq!(subjects, ["Письмо 4", "Письмо 3", "Письмо 2"]);
            // Удалённое стёрли совсем — число писем другое, папка перечитывается.
            session.select("INBOX").await.unwrap();
            let _: Vec<_> = session.expunge().await.unwrap().try_collect().await.unwrap();
            let expunged = sync_session(&mut session, &store, &account, &all, &quiet).await.unwrap();
            assert_eq!((expunged.scanned, expunged.removed), (1, 0));
        });
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scan_plan() {
        let st = |modseq: Option<u64>, uidnext: u32, total: u32, scanned: i64| maildb::FolderState { modseq, uidnext: Some(uidnext), total: Some(total), scanned: Some(scanned) };
        let now = 10_000;
        assert_eq!(plan(&st(Some(5), 10, 3, now - 60), &st(Some(5), 10, 3, now - 60), now), Scan::Skip);
        assert_eq!(plan(&st(Some(5), 10, 3, now - 60), &st(Some(7), 10, 3, now - 60), now), Scan::Flags(5));
        assert_eq!(plan(&st(Some(5), 10, 3, now - 60), &st(Some(7), 11, 4, now - 60), now), Scan::Full, "новое письмо");
        assert_eq!(plan(&st(Some(5), 10, 3, now - 60), &st(Some(7), 10, 2, now - 60), now), Scan::Full, "стёрли");
        assert_eq!(plan(&st(None, 10, 3, now - 60), &st(Some(5), 10, 3, now - 60), now), Scan::Full, "первая проверка");
        assert_eq!(plan(&st(Some(5), 10, 3, now - 60), &st(None, 10, 3, now - 60), now), Scan::Full, "сервер без CONDSTORE");
        assert_eq!(plan(&st(Some(5), 10, 3, now - FULL_EVERY), &st(Some(5), 10, 3, now), now), Scan::Full, "давно не перечитывали");
        assert_eq!(plan(&st(Some(9), 10, 3, now - 60), &st(Some(5), 10, 3, now - 60), now), Scan::Full, "сервер сбросил счётчик");
    }

    #[test]
    fn uid_sets() {
        assert_eq!(uid_set(&[104, 103, 101, 102, 200]), "101:104,200");
        assert_eq!(uid_set(&[7]), "7");
        assert_eq!(uid_set(&[3, 1]), "1,3");
    }

    fn store() -> (std::path::PathBuf, Mutex<Store>) {
        let dir = std::env::temp_dir().join(format!("yashik-sync-{}", crate::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let st = crate::open(&dir.join("yashik.db"), &[3u8; 32], "aaaa").unwrap();
        (dir, Mutex::new(st))
    }

    const CYRILLIC: &[u8] = b"From: =?UTF-8?B?0KnRg9C60LjQvSDQkNC90LTRgNC10Lk=?= <shchukin@example.com>\r\n\
To: =?windows-1251?B?3uvo/w==?= <me@example.com>\r\n\
Subject: =?KOI8-R?B?79Teo9Qg2sEg0M/Mx8/EwQ==?=\r\n\
Date: Wed, 18 Nov 2026 10:00:00 +0500\r\n\
Message-ID: <otchet-1@example.com>\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=b1\r\n\
\r\n\
--b1\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
See the attachment.\r\n\
--b1\r\n\
Content-Type: application/pdf; name=otchet.pdf\r\n\
Content-Disposition: attachment; filename=otchet.pdf\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
JVBERi0xLjQK\r\n\
--b1--\r\n";

    const NEWSLETTER: &[u8] = b"From: Ozon <news@news.example>\r\n\
To: me@example.com\r\n\
Subject: =?UTF-8?B?0KHQutC40LTQutC4INC90LXQtNC10LvQuA==?=\r\n\
Date: Thu, 19 Nov 2026 09:00:00 +0300\r\n\
Message-ID: <sale-42@news.example>\r\n\
List-Id: Ozon news <news.example>\r\n\
List-Unsubscribe: <mailto:unsub@news.example?subject=unsubscribe>, <https://news.example/u?id=42>\r\n\
List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n\
Precedence: bulk\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
Sale!\r\n";

    #[test]
    fn sync_with_a_real_server() {
        let Some(p) = pymap() else { return };
        let (dir, store) = store();
        let server = Server::new("127.0.0.1", p.port);
        let account = demo("demopass", server.clone());
        let id = account::id_of(&account.email);
        rt().block_on(async {
            let tcp = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
            let mut session = imap::login(async_imap::Client::new(tcp), &account, &server).await.unwrap();
            let seen = Mutex::new(Vec::new());
            let progress = |pr: Progress| seen.lock().unwrap().push(pr);

            // Первая загрузка: 4 во «Входящих», 2 в «Отправленных», в «Корзине» одно — помеченное удалённым, его не видно.
            let all = Options { since: None, max_size: MAX_SIZE };
            let first = sync_session(&mut session, &store, &account, &all, &progress).await.unwrap();
            assert_eq!((first.new, first.changed, first.removed, first.bodies), (6, 0, 0, 6));
            let inbox = |q: &str| maildb::list(store.lock().unwrap().conn(), &Place::Role(Role::Inbox), q, None, 50).unwrap().rows;
            let subjects: Vec<String> = inbox("").iter().map(|r| r.subject.clone()).collect();
            assert_eq!(subjects, ["Hello, World!", "Important notice regarding your account", "Random question", "Re: Re: Random question"]);
            assert!(inbox("")[1].flags.flagged && !inbox("")[1].flags.seen);
            assert_eq!(seen.lock().unwrap().first().map(|p| p.folder.as_str()), Some("Входящие"));

            // Новое письмо по-русски: тема в KOI8-R, имя получателя в windows-1251, вложение.
            session.append("INBOX", None, None, CYRILLIC).await.unwrap();
            // Письмо «Hello, World!» прочитали, «Random question» удалили на сервере.
            session.select("INBOX").await.unwrap();
            let _: Vec<_> = session.uid_store("104", "+FLAGS (\\Seen)").await.unwrap().try_collect().await.unwrap();
            let _: Vec<_> = session.uid_store("102", "+FLAGS (\\Deleted)").await.unwrap().try_collect().await.unwrap();
            let _: Vec<_> = session.expunge().await.unwrap().try_collect().await.unwrap();

            let second = sync_session(&mut session, &store, &account, &all, &progress).await.unwrap();
            assert_eq!((second.new, second.changed, second.removed, second.bodies), (1, 1, 1, 1));
            let rows = inbox("");
            let top = &rows[0];
            assert_eq!((top.subject.as_str(), top.who.as_str(), top.attachments), ("Отчёт за полгода", "Щукин Андрей", true));
            // Письмо загружено целиком заранее: начало текста в списке, поиск — и по тексту.
            assert_eq!(top.snippet, "See the attachment.");
            assert_eq!(inbox("attachment").len(), 1);
            assert!(seen.lock().unwrap().iter().any(|p| p.bodies));
            assert!(rows.iter().find(|r| r.subject == "Hello, World!").unwrap().flags.seen);
            assert!(!rows.iter().any(|r| r.subject == "Random question"));
            // Ищется по словоформам и транслиту — в теме, отправителе и получателях.
            assert_eq!(inbox("отчёты").len(), 1);
            assert_eq!(inbox("Юлии").len(), 1);
            assert_eq!(inbox("Shchukin").len(), 1);
            assert_eq!(inbox("ghbdtn").len(), 0);
            let sent = maildb::list(store.lock().unwrap().conn(), &Place::Role(Role::Sent), "", None, 50).unwrap().rows;
            assert_eq!(sent.len(), 2);
            assert_eq!(sent[0].who, "colleague@example.com");

            // Рассылка: List-Id, List-Unsubscribe и отписка одним запросом. (Заголовок в несколько строк pymap
            // отдаёт обрезанным до первой — такой разбор проверяет `lists::tests`.)
            session.append("INBOX", None, None, NEWSLETTER).await.unwrap();
            let third = sync_session(&mut session, &store, &account, &all, &progress).await.unwrap();
            assert_eq!(third.new, 1);
            {
                let st = store.lock().unwrap();
                let lists = |only: Option<bool>| {
                    let f = maildb::Filter { lists: only, ..Default::default() };
                    maildb::list_filtered(st.conn(), &Place::Role(Role::Inbox), "", &f, None, 50).unwrap().rows
                };
                let news = lists(Some(true));
                assert_eq!(news.iter().map(|r| (r.subject.as_str(), r.list.as_deref())).collect::<Vec<_>>(), [("Скидки недели", Some("Ozon news"))]);
                assert!(lists(Some(false)).iter().all(|r| r.list.is_none() && r.subject != "Скидки недели"));
                assert_eq!(lists(None).len(), lists(Some(false)).len() + 1);
                let stored = maildb::stored(st.conn(), news[0].id).unwrap().unwrap();
                assert_eq!(stored.unsubscribe.as_deref(), Some("<mailto:unsub@news.example?subject=unsubscribe>, <https://news.example/u?id=42>"));
                assert!(stored.one_click);
                let unread = |apart: bool| maildb::unread(st.conn(), apart).unwrap().into_iter().collect::<std::collections::HashMap<String, u32>>();
                assert_eq!(unread(true).get("newsletters"), Some(&1));
                assert_eq!(unread(true)["inbox"] + 1, unread(false)["inbox"]);
                assert_eq!(unread(false).get("newsletters"), None);
            }

            // Шифрование: у ящика свой ключ; Боб присылает письмо с Autocrypt — его ключ запоминается; его
            // зашифрованное письмо загружается целиком и расшифровывается для поиска: тема — настоящая.
            let mine = crate::crypt::generate(&id, "", &account.email, 1).unwrap();
            store.lock().unwrap().put(crate::crypt::KEY, &id, &mine).unwrap();
            let bob = crate::crypt::secret_of(&crate::crypt::generate("bob@example.com", "Боб", "bob@example.com", 1).unwrap()).unwrap();
            let bob_account = account::Account { email: "bob@example.com".into(), name: "Боб".into(), ..account.clone() };
            let draft = crate::compose::Draft { to: account.email.clone(), subject: "Пароль от сейфа".into(), body: "Код: тюльпан".into(), ..Default::default() };
            let lock = crate::crypt::Lock { to: vec![crate::crypt::secret_of(&mine).unwrap().to_public_key()], hidden: vec![], signer: bob.clone() };
            let crypt = crate::compose::Crypt { autocrypt: Some(crate::crypt::autocrypt("bob@example.com", &bob).unwrap()), lock: Some(lock) };
            let letter = crate::compose::build(&bob_account, &draft, &[], true, now(), &crypt).unwrap();
            session.append("INBOX", None, None, &letter.raw).await.unwrap();
            let fourth = sync_session(&mut session, &store, &account, &all, &progress).await.unwrap();
            assert_eq!((fourth.new, fourth.bodies), (1, 1));
            {
                let st = store.lock().unwrap();
                let bob_peer = crate::crypt::peer(&st, "bob@example.com").unwrap().0;
                assert!(bob_peer.mutual);
                let found = maildb::list(st.conn(), &Place::Role(Role::Inbox), "тюльпан", None, 10).unwrap().rows;
                assert_eq!(found.iter().map(|r| (r.subject.as_str(), r.snippet.as_str())).collect::<Vec<_>>(), [("Пароль от сейфа", "Код: тюльпан")]);
            }

            // Сервер сообщил о новом письме (IDLE) — загружаются только «Входящие».
            session.append("INBOX", None, None, b"From: x@example.com\r\nSubject: IDLE\r\nMessage-ID: <idle-1@example.com>\r\n\r\nnew\r\n").await.unwrap();
            let inbox_folder = Folder { name: "INBOX".into(), title: "Входящие".into(), role: Role::Inbox, selectable: true };
            let quick = inbox_session(&mut session, &store, &account, &inbox_folder, &all, &progress).await.unwrap();
            assert_eq!((quick.new, quick.bodies), (1, 1));
            let st = store.lock().unwrap();
            assert_eq!(maildb::list(st.conn(), &Place::Role(Role::Inbox), "", None, 1).unwrap().rows[0].subject, "IDLE");
            let _ = id;
        });
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Свои папки — на верхнем уровне, а у серверов, где всё внутри «INBOX», — там же.
    #[test]
    fn where_own_folders_live() {
        assert_eq!(personal_prefix(&["INBOX", "Sent", "Работа"], Some("/")), "");
        assert_eq!(personal_prefix(&["INBOX", "INBOX.Sent", "INBOX.Trash"], Some(".")), "INBOX.");
        assert_eq!(personal_prefix(&["INBOX", "inbox.Drafts"], Some(".")), "inbox.");
        assert_eq!(personal_prefix(&["INBOX"], Some(".")), "");
        assert_eq!(personal_prefix(&["INBOX", "INBOX.Sent", "Archive"], Some(".")), "");
        assert_eq!(personal_prefix(&["INBOX", "Sent"], None), "");
    }

    /// Новая папка — на сервере (по-русски — в modified UTF-7) и сразу в базе; та же ещё раз, пустое
    /// название и знак-разделитель — понятная ошибка, на сервере ничего не создаётся.
    #[test]
    fn new_own_folder() {
        let Some(d) = crate::imap::tests::dovecot() else { return };
        let (dir, store) = store();
        let server = Server::new("127.0.0.1", d.port);
        let account = Account { email: "test@example.com".into(), login: "test".into(), ..demo("pass", server.clone()) };
        rt().block_on(async {
            let tcp = TcpStream::connect(("127.0.0.1", d.port)).await.unwrap();
            let mut session = imap::login(async_imap::Client::new(tcp), &account, &server).await.unwrap();
            let name = create_folder_in(&mut session, &store, &account, "  Счета 2026 ").await.unwrap();
            assert_eq!(imap::decode_utf7(&name), "Счета 2026");
            let listed: Vec<String> = session.list(Some(""), Some("*")).await.unwrap().try_collect::<Vec<_>>().await.unwrap().iter().map(|n| n.name().to_string()).collect();
            assert!(listed.contains(&name), "{listed:?}");
            let boxes = maildb::box_folders(store.lock().unwrap().conn()).unwrap();
            assert!(boxes.iter().any(|b| b.title == "Счета 2026" && b.name == name), "{boxes:?}");
            let again = create_folder_in(&mut session, &store, &account, "счета 2026").await.unwrap_err();
            assert!(again.to_string().contains("уже есть"), "{again}");
            let empty = create_folder_in(&mut session, &store, &account, "   ").await.unwrap_err();
            assert!(empty.to_string().contains("название"), "{empty}");
            let delimiter = session.list(Some(""), Some("*")).await.unwrap().try_collect::<Vec<_>>().await.unwrap().iter().find_map(|n| n.delimiter().map(str::to_string)).unwrap();
            let nested = create_folder_in(&mut session, &store, &account, &format!("Работа{delimiter}Проекты")).await.unwrap_err();
            assert!(nested.to_string().contains("нельзя"), "{nested}");
        });
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// После действий на сервере перечитываются только папки, куда легли письма: письмо сразу видно там,
    /// а другие папки не трогаются.
    #[test]
    fn only_touched_folders_are_read_again() {
        let Some(d) = crate::imap::tests::dovecot() else { return };
        let (dir, store) = store();
        let server = Server::new("127.0.0.1", d.port);
        let account = Account { email: "test@example.com".into(), login: "test".into(), ..demo("pass", server.clone()) };
        rt().block_on(async {
            let tcp = TcpStream::connect(("127.0.0.1", d.port)).await.unwrap();
            let mut session = imap::login(async_imap::Client::new(tcp), &account, &server).await.unwrap();
            session.create("Archive").await.unwrap();
            let all = Options { since: None, max_size: MAX_SIZE };
            let quiet = |_p: Progress| {};
            sync_session(&mut session, &store, &account, &all, &quiet).await.unwrap();
            let letter = |s: &str| format!("From: a@example.com\r\nSubject: {s}\r\nMessage-ID: <{s}@example.com>\r\n\r\nтекст\r\n").into_bytes();
            session.append("Archive", None, None, &letter("archived")).await.unwrap();
            session.append("INBOX", None, None, &letter("inbox")).await.unwrap();
            let stats = folders_session(&mut session, &store, &account, &["Archive".to_string()], &quiet).await.unwrap();
            assert_eq!(stats.new, 1, "только в перечитанной папке");
            let subjects = |place: Place| maildb::list(store.lock().unwrap().conn(), &place, "", None, 10).unwrap().rows.into_iter().map(|r| r.subject).collect::<Vec<_>>();
            assert_eq!(subjects(Place::Folder { account: "test@example.com".into(), name: "Archive".into() }), ["archived"]);
            assert!(subjects(Place::Role(Role::Inbox)).is_empty(), "«Входящие» не перечитывались");
        });
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }
}
