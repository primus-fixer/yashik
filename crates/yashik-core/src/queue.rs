//! Очередь действий для сервера. На устройстве действие видно сразу; на сервер оно уходит по порядку, когда
//! есть связь, а без связи ждёт в базе (`mail_job`) и уходит при следующей проверке почты.
//!
//! - отметки (прочитано, важное, отвечено), удалить — в «Корзину», из «Корзины» — насовсем;
//! - черновик — в «Черновики»;
//! - письмо, которое не ушло без связи, ждёт её здесь. После отправки — копия в «Отправленные», если сервер
//!   не положил её сам, отметка «отвечено» у исходного письма, заменённый черновик стирается.
//!
//! Удалённое письмо до ответа сервера скрыто, а не стёрто: проверка почты, которая ещё видит его на сервере,
//! не вернёт его в список. Сервер отказал (письма уже нет, адреса не существует) — действие снимается с
//! очереди: скрытое письмо возвращается, а неотправленное кладётся в «Черновики», чтобы оно не потерялось.

use crate::account::{self, Account};
use crate::compose::{self, Built};
use crate::imap::{Error, Role};
use crate::maildb::{self, Flags, Stored};
use crate::remote;
use crate::Store;
use async_imap::Session;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::fmt::Debug;
use std::future::Future;
use std::sync::Mutex;
use tokio::io::{AsyncRead, AsyncWrite};

/// Действие для сервера.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Job {
    /// Поставить или снять отметку: `\Seen`, `\Flagged`, `\Answered`.
    Flag { folder: String, uid: u32, flag: String, on: bool },
    /// Та же отметка сразу нескольким письмам папки — одной командой.
    Flags { folder: String, uids: Vec<u32>, flag: String, on: bool },
    /// Перенести в другую папку (удалить — в «Корзину», отложить — в «Отложенные»; `create` — создать её).
    Move {
        folder: String,
        uid: u32,
        to: String,
        #[serde(default)]
        create: bool,
        /// Удаление (перенос в «Корзину») — так и сказать, если не вышло.
        #[serde(default)]
        trash: bool,
    },
    /// Стереть из папки насовсем.
    Expunge { folder: String, uid: u32 },
    /// Положить письмо (`raw`) в папку с отметками; черновик — `(\Seen \Draft)`.
    Append { folder: String, flags: String, subject: String },
    /// Копия отправленного (`raw`) — в «Отправленные», если через 2 секунды её не положил туда сервер.
    Copy { folder: String, message_id: String },
    /// Отправить письмо: `raw` — без скрытой копии (так оно уходит), `copy` — со скрытой копией (так хранится).
    /// `later` — запись «отправить позже», которую снять после отправки.
    Send {
        subject: String,
        recipients: Vec<String>,
        message_id: String,
        after: After,
        #[serde(default)]
        later: Option<String>,
    },
    /// Вернуть отложенное письмо из «Отложенных» в папку `to` — непрочитанным.
    Unsnooze { folder: String, message_id: String, to: String },
    /// Стереть письмо с этим Message-ID из папки (письмо на потом, отправленное, — из «Черновиков»).
    Purge { folder: String, message_id: String },
    /// Отправить письмо на потом, запланированное на другом устройстве: взять его из «Черновиков», если в
    /// «Отправленных» его ещё нет; скрытую копию — только в конверт.
    SendDraft { drafts: String, sent: Option<String>, message_id: String, subject: String, later: String },
}

/// Что сделать, когда письмо ушло (или когда сервер его не принял).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct After {
    /// «Отправленные» — для копии.
    pub sent: Option<String>,
    /// «Черновики» — сюда письмо, если сервер его не принял.
    pub drafts: Option<String>,
    /// Исходное письмо ответа — отметка «отвечено».
    pub answered: Option<Spot>,
    /// Черновик, который письмо заменило, — стереть.
    pub replaces: Option<Spot>,
    /// Письмо на потом лежало в «Черновиках» этой папки — после отправки стереть его оттуда.
    #[serde(default)]
    pub purge_draft: Option<String>,
}

/// Письмо на сервере и в базе.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spot {
    pub folder: String,
    pub uid: u32,
    pub id: i64,
}

impl Spot {
    pub fn of(s: &Stored) -> Spot {
        Spot { folder: s.folder.clone(), uid: s.uid, id: s.id }
    }
}

/// Действие в очередь. `message` — письмо в базе, которое оно удаляет (до ответа сервера оно скрыто).
pub fn push(db: &Connection, account: &str, job: &Job, raw: Option<&[u8]>, copy: Option<&[u8]>, message: Option<i64>) -> rusqlite::Result<i64> {
    push_at(db, account, job, raw, copy, message, 0)
}

/// То же, но не раньше `not_before` (секунды Unix) — письмо на потом.
pub fn push_at(db: &Connection, account: &str, job: &Job, raw: Option<&[u8]>, copy: Option<&[u8]>, message: Option<i64>, not_before: i64) -> rusqlite::Result<i64> {
    let text = serde_json::to_string(job).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    db.execute(
        "INSERT INTO mail_job (account, job, raw, copy, message, created, not_before) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![account, text, raw, copy, message, crate::mailsync::now(), not_before],
    )?;
    Ok(db.last_insert_rowid())
}

/// Когда ближайшее действие, которое ждёт своего времени, — чтобы проснуться к нему.
pub fn next_due(db: &Connection) -> rusqlite::Result<Option<i64>> {
    db.query_row("SELECT MIN(not_before) FROM mail_job WHERE not_before > ?1", [crate::mailsync::now()], |r| r.get(0))
}

/// Снять из очереди письмо на потом (отменили или отправили иначе).
pub fn drop_send(db: &Connection, message_id: &str) -> rusqlite::Result<usize> {
    db.execute("DELETE FROM mail_job WHERE json_extract(job, '$.kind') = 'send' AND json_extract(job, '$.message_id') = ?1", [message_id])
}

/// Сколько секунд удаление и перенос ждут «Отменить»: на устройстве письмо пропадает сразу, на сервер действие
/// уходит через это время. Подсказка с «Отменить» на экране короче — отмена не столкнётся с началом действия.
pub const UNDO_SECS: i64 = 7;

/// Удалить письмо: в «Корзину», а из «Корзины» (или если её нет) — насовсем. На устройстве оно скрыто сразу.
pub fn delete(db: &Connection, s: &Stored) -> rusqlite::Result<()> {
    delete_at(db, s, 0).map(|_| ())
}

/// То же, но на сервер — не раньше `not_before` (пока можно отменить, см. [`undo`]). Возвращает номер действия.
pub fn delete_at(db: &Connection, s: &Stored, not_before: i64) -> rusqlite::Result<i64> {
    let trash = maildb::folder_with_role(db, &s.account, Role::Trash)?;
    let job = match trash.filter(|t| s.role != Role::Trash && *t != s.folder) {
        Some(to) => Job::Move { folder: s.folder.clone(), uid: s.uid, to, create: false, trash: true },
        None => Job::Expunge { folder: s.folder.clone(), uid: s.uid },
    };
    maildb::hide(db, s.id, true)?;
    push_at(db, &s.account, &job, None, None, Some(s.id), not_before)
}

/// Отменить действия, которые ещё не начались (их срок не наступил): снять их из очереди и вернуть письма в
/// список. Начатые и сделанные не трогаются. Возвращает, сколько отменено.
pub fn undo(db: &Connection, jobs: &[i64]) -> rusqlite::Result<usize> {
    let now = crate::mailsync::now();
    let mut n = 0;
    for id in jobs {
        let message: Option<Option<i64>> = db.query_row("SELECT message FROM mail_job WHERE id = ?1 AND not_before > ?2", params![id, now], |r| r.get(0)).optional()?;
        let Some(message) = message else { continue };
        db.execute("DELETE FROM mail_job WHERE id = ?1", [id])?;
        if let Some(m) = message {
            maildb::hide(db, m, false)?;
        }
        n += 1;
    }
    Ok(n)
}

/// Отметка письма: `\Seen`, `\Flagged` или `\Answered`. На устройстве — сразу, на сервер — очередью.
pub fn flag(db: &Connection, s: &Stored, flag: &str, on: bool) -> rusqlite::Result<Flags> {
    let mut flags = s.flags;
    match flag {
        "\\Seen" => flags.seen = on,
        "\\Flagged" => flags.flagged = on,
        "\\Answered" => flags.answered = on,
        _ => return Err(rusqlite::Error::InvalidParameterName(flag.to_string())),
    }
    maildb::set_message_flags(db, s.id, flags)?;
    push(db, &s.account, &Job::Flag { folder: s.folder.clone(), uid: s.uid, flag: flag.to_string(), on }, None, None, None)?;
    Ok(flags)
}

/// Сколько писем в одной команде на сервер: длинную строку команды сервер может не принять.
const FLAGS_CHUNK: usize = 500;

/// Отметка сразу нескольким письмам: на устройстве — сразу, на сервер — одной командой на папку
/// (на каждые [`FLAGS_CHUNK`] писем). Возвращает, у скольких писем отметка поменялась.
pub fn flag_many(db: &Connection, letters: &[Stored], flag: &str, on: bool) -> rusqlite::Result<usize> {
    let mut groups: Vec<((String, String), Vec<u32>)> = Vec::new();
    let mut changed = 0;
    for s in letters {
        let mut flags = s.flags;
        let before = flags;
        match flag {
            "\\Seen" => flags.seen = on,
            "\\Flagged" => flags.flagged = on,
            _ => return Err(rusqlite::Error::InvalidParameterName(flag.to_string())),
        }
        if flags == before {
            continue;
        }
        maildb::set_message_flags(db, s.id, flags)?;
        changed += 1;
        let key = (s.account.clone(), s.folder.clone());
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, uids)) => uids.push(s.uid),
            None => groups.push((key, vec![s.uid])),
        }
    }
    for ((account, folder), mut uids) in groups {
        uids.sort_unstable();
        for part in uids.chunks(FLAGS_CHUNK) {
            push(db, &account, &Job::Flags { folder: folder.clone(), uids: part.to_vec(), flag: flag.to_string(), on }, None, None, None)?;
        }
    }
    Ok(changed)
}

/// Перенести письмо в другую папку ящика: из своей оно пропадает сразу, в новой появится после загрузки.
pub fn move_to(db: &Connection, s: &Stored, to: &str) -> rusqlite::Result<()> {
    move_to_at(db, s, to, 0).map(|_| ())
}

/// То же, но на сервер — не раньше `not_before` (пока можно отменить). Возвращает номер действия; письмо уже
/// в этой папке — ничего не делается.
pub fn move_to_at(db: &Connection, s: &Stored, to: &str, not_before: i64) -> rusqlite::Result<Option<i64>> {
    if s.folder == to {
        return Ok(None);
    }
    maildb::hide(db, s.id, true)?;
    let job = Job::Move { folder: s.folder.clone(), uid: s.uid, to: to.to_string(), create: false, trash: false };
    push_at(db, &s.account, &job, None, None, Some(s.id), not_before).map(Some)
}

/// Черновик — в «Черновики»; черновик, который он заменил, стирается (на устройстве сразу скрыт).
pub fn save_draft(db: &Connection, account: &str, folder: &str, subject: &str, raw: &[u8], replaces: Option<&Stored>) -> rusqlite::Result<()> {
    push(db, account, &Job::Append { folder: folder.to_string(), flags: "(\\Seen \\Draft)".into(), subject: subject.to_string() }, Some(raw), None, None)?;
    if let Some(old) = replaces {
        maildb::hide(db, old.id, true)?;
        push(db, account, &Job::Expunge { folder: old.folder.clone(), uid: old.uid }, None, None, Some(old.id))?;
    }
    Ok(())
}

/// Письмо ушло: копия в «Отправленные», «отвечено» у исходного, заменённый черновик — стереть.
pub fn after_send(db: &Connection, account: &str, message_id: &str, copy: &[u8], after: &After) -> rusqlite::Result<()> {
    if let Some(sent) = &after.sent {
        push(db, account, &Job::Copy { folder: sent.clone(), message_id: message_id.to_string() }, Some(copy), None, None)?;
    }
    if let Some(orig) = &after.answered {
        if let Some(s) = maildb::stored(db, orig.id)? {
            flag(db, &s, "\\Answered", true)?;
        } else {
            push(db, account, &Job::Flag { folder: orig.folder.clone(), uid: orig.uid, flag: "\\Answered".into(), on: true }, None, None, None)?;
        }
    }
    if let Some(old) = &after.replaces {
        maildb::hide(db, old.id, true)?;
        push(db, account, &Job::Expunge { folder: old.folder.clone(), uid: old.uid }, None, None, Some(old.id))?;
    }
    if let Some(drafts) = &after.purge_draft {
        push(db, account, &Job::Purge { folder: drafts.clone(), message_id: message_id.to_string() }, None, None, None)?;
    }
    Ok(())
}

/// Письмо не ушло из-за связи — в очередь: уйдёт, когда связь будет. Черновик, из которого его отправили,
/// сразу скрыт: его не отправят второй раз, пока письмо ждёт.
pub fn queue_send(db: &Connection, account: &str, subject: &str, built: &Built, copy: &[u8], after: After) -> rusqlite::Result<()> {
    if let Some(old) = &after.replaces {
        maildb::hide(db, old.id, true)?;
    }
    let job = Job::Send { subject: subject.to_string(), recipients: built.recipients.clone(), message_id: built.message_id.clone(), after, later: None };
    push(db, account, &job, Some(&built.raw), Some(copy), None)?;
    Ok(())
}

/// Сколько ждёт связи: писем к отправке и других действий.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Waiting {
    pub letters: u32,
    pub actions: u32,
}

pub fn waiting(db: &Connection) -> rusqlite::Result<Waiting> {
    db.query_row(
        // Действия, которые ещё можно отменить (срок не наступил), не ждут связи — их не считаем.
        "SELECT COALESCE(SUM(json_extract(job, '$.kind') = 'send'), 0), COALESCE(SUM(json_extract(job, '$.kind') <> 'send' AND not_before <= ?1), 0) FROM mail_job",
        [crate::mailsync::now()],
        |r| Ok(Waiting { letters: r.get(0)?, actions: r.get(1)? }),
    )
}

/// Ящики, у которых есть действия в очереди.
pub fn accounts(db: &Connection) -> rusqlite::Result<Vec<String>> {
    db.prepare("SELECT DISTINCT account FROM mail_job")?.query_map([], |r| r.get(0))?.collect()
}

struct Queued {
    id: i64,
    job: Job,
    raw: Option<Vec<u8>>,
    copy: Option<Vec<u8>>,
    message: Option<i64>,
    tries: i64,
    created: i64,
}

/// Следующее действие после `after`. Номера действий только растут (AUTOINCREMENT): действие, которое
/// добавил уже выполненный шаг (копия после отправки), идёт в том же проходе следом.
fn next(db: &Connection, account: &str, after: i64) -> rusqlite::Result<Option<Queued>> {
    let row = db
        .query_row(
            "SELECT id, job, raw, copy, message, tries, created FROM mail_job WHERE account = ?1 AND id > ?2 AND not_before <= ?3 ORDER BY id LIMIT 1",
            params![account, after, crate::mailsync::now()],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )
        .optional()?;
    let Some((id, text, raw, copy, message, tries, created)) = row else { return Ok(None) };
    match serde_json::from_str::<Job>(&text) {
        Ok(job) => Ok(Some(Queued { id, job, raw, copy, message, tries, created })),
        // Действие из будущей версии, которое эта не понимает, — пропустить, но не стирать.
        Err(_) => next(db, account, id),
    }
}

/// Действие выполнено: снять с очереди и довести дело на устройстве.
fn finished(db: &mut Connection, account: &str, q: &Queued) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    tx.execute("DELETE FROM mail_job WHERE id = ?1", [q.id])?;
    match &q.job {
        Job::Move { .. } | Job::Expunge { .. } => {
            if let Some(id) = q.message {
                forget(&tx, id)?;
            }
        }
        Job::Send { message_id, after, .. } => {
            let copy = q.copy.as_deref().or(q.raw.as_deref()).unwrap_or_default();
            after_send(&tx, account, message_id, copy, after)?;
        }
        _ => {}
    }
    tx.commit()
}

fn forget(tx: &Connection, id: i64) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM mail_fts WHERE rowid = ?1", [id])?;
    tx.execute("DELETE FROM mail_body WHERE id = ?1", [id])?;
    tx.execute("DELETE FROM mail_message WHERE id = ?1", [id])?;
    Ok(())
}

/// Сервер отказал: снять действие с очереди, вернуть скрытое письмо, неотправленное — в «Черновики».
fn refused(db: &mut Connection, account: &str, q: &Queued) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    tx.execute("DELETE FROM mail_job WHERE id = ?1", [q.id])?;
    match &q.job {
        Job::Move { .. } | Job::Expunge { .. } => {
            if let Some(id) = q.message {
                maildb::hide(&tx, id, false)?;
            }
        }
        Job::Send { subject, after, .. } => {
            if let (Some(drafts), Some(raw)) = (&after.drafts, q.copy.as_deref().or(q.raw.as_deref())) {
                push(&tx, account, &Job::Append { folder: drafts.clone(), flags: "(\\Seen \\Draft)".into(), subject: subject.clone() }, Some(raw), None, None)?;
                // Письмо снова в «Черновиках» — прежний черновик, из которого его отправляли, больше не нужен.
                if let Some(old) = &after.replaces {
                    push(&tx, account, &Job::Expunge { folder: old.folder.clone(), uid: old.uid }, None, None, Some(old.id))?;
                }
            } else if let Some(old) = &after.replaces {
                maildb::hide(&tx, old.id, false)?;
            }
        }
        _ => {}
    }
    tx.commit()
}

/// Что не получилось — для экрана.
fn describe(job: &Job, error: &str) -> String {
    match job {
        Job::Send { subject, after, .. } => {
            let kept = if after.drafts.is_some() { " Оно в «Черновиках» — исправьте и отправьте снова." } else { "" };
            format!("Письмо «{}» не отправилось: {error}.{kept}", if subject.is_empty() { "без темы" } else { subject })
        }
        Job::Append { subject, .. } => format!("Черновик «{}» не сохранился: {error}", if subject.is_empty() { "без темы" } else { subject }),
        Job::Move { trash: true, .. } => format!("Письмо не удалилось: {error}"),
        Job::Move { to, .. } => format!("Письмо не перенеслось в «{}»: {error}", crate::imap::decode_utf7(to)),
        Job::Expunge { .. } => format!("Письмо не удалилось: {error}"),
        Job::Flag { .. } | Job::Flags { .. } => format!("Отметка не поставилась: {error}"),
        Job::Copy { .. } => format!("Копия письма не сохранилась в «Отправленных»: {error}"),
        Job::Unsnooze { .. } => format!("Отложенное письмо не вернулось: {error}"),
        Job::Purge { .. } => format!("Черновик отправленного письма не удалился: {error}"),
        Job::SendDraft { subject, .. } => format!("Письмо «{}» не отправилось: {error}. Оно в «Черновиках».", if subject.is_empty() { "без темы" } else { subject }),
    }
}

/// Итог прохода очереди ящика.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ran {
    pub done: usize,
    /// Отказы сервера — что не получилось и почему.
    pub refused: Vec<String>,
    /// Папки, куда действия положили письма (перенос, «Корзина», копия отправленного), — их стоит перечитать
    /// сразу, чтобы письмо было видно там, не дожидаясь проверки почты.
    pub folders: Vec<String>,
    /// Эти папки уже перечитаны тем же соединением.
    pub synced: bool,
}

/// Куда действие кладёт письмо на сервере.
fn lands_in(job: &Job) -> Option<&str> {
    match job {
        Job::Move { to, .. } | Job::Unsnooze { to, .. } => Some(to),
        Job::Append { folder, .. } | Job::Copy { folder, .. } => Some(folder),
        Job::Send { after, .. } => after.sent.as_deref(),
        Job::SendDraft { sent, .. } => sent.as_deref(),
        Job::Flag { .. } | Job::Flags { .. } | Job::Expunge { .. } | Job::Purge { .. } => None,
    }
}

fn with_db<T>(store: &Mutex<Store>, f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> Result<T, Error> {
    let mut st = store.lock().map_err(|_| Error::Other("база занята".to_string()))?;
    f(st.conn_mut()).map_err(|e| Error::Other(format!("очередь действий: {e}")))
}

/// Выполнить очередь ящика: настоящий сервер IMAP и отправка через SMTP.
pub async fn run_account(store: &Mutex<Store>, account: &Account) -> Result<Ran, Error> {
    run(store, account, || remote::session(account), |built: Built| async move { compose::send(account, &built).await }).await
}

/// Выполнить очередь ящика по порядку. Нет связи или не пускает сервер — остановиться: остальное подождёт.
/// `connect` — сеанс IMAP (открывается, только если он нужен), `send` — отправка письма.
pub async fn run<S, C, CF, D, DF>(store: &Mutex<Store>, account: &Account, connect: C, send: D) -> Result<Ran, Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Debug + Send,
    C: Fn() -> CF,
    CF: Future<Output = Result<Session<S>, Error>>,
    D: Fn(Built) -> DF,
    DF: Future<Output = Result<(), Error>>,
{
    let id = account::id_of(&account.email);
    let mut session: Option<Session<S>> = None;
    let mut ran = Ran::default();
    let mut last = 0;
    let result = loop {
        let q = match with_db(store, |db| next(db, &id, last)) {
            Ok(Some(q)) => q,
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
        };
        last = q.id;
        let step = match perform(&q, account, &mut session, &connect, &send).await {
            Ok(()) => with_db(store, |db| finished(db, &id, &q)).map(|()| {
                ran.done += 1;
                if let Some(folder) = lands_in(&q.job) {
                    if !ran.folders.iter().any(|f| f == folder) {
                        ran.folders.push(folder.to_string());
                    }
                }
                // Письмо на потом ушло — запись «отправить позже» больше не нужна ни одному устройству.
                if let Job::Send { later: Some(rec), .. } | Job::SendDraft { later: rec, .. } = &q.job {
                    if let Ok(mut st) = store.lock() {
                        let _ = st.delete(crate::later::LATER, rec);
                    }
                }
            }),
            Err(Error::Other(e)) => with_db(store, |db| refused(db, &id, &q)).map(|()| ran.refused.push(describe(&q.job, &e))),
            Err(e) => {
                let _ = with_db(store, |db| db.execute("UPDATE mail_job SET tries = tries + 1 WHERE id = ?1", [q.id]).map(|_| ()));
                Err(e)
            }
        };
        if let Err(e) = step {
            break Err(e);
        }
    };
    // Папки, куда легли письма, — перечитать тем же соединением: отправленное сразу видно в «Отправленных»,
    // перенесённое — в папке, и лишнего соединения с сервером нет (у Яндекса их число ограничено).
    if let (Ok(()), Some(s)) = (&result, session.as_mut()) {
        if !ran.folders.is_empty() {
            ran.synced = crate::mailsync::folders_session(s, store, account, &ran.folders, &|_| {}).await.is_ok();
        }
    }
    if let Some(s) = session {
        remote::logout(s).await;
    }
    result.map(|()| ran)
}

async fn imap<'a, S, C, CF>(session: &'a mut Option<Session<S>>, connect: &C) -> Result<&'a mut Session<S>, Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Debug + Send,
    C: Fn() -> CF,
    CF: Future<Output = Result<Session<S>, Error>>,
{
    if session.is_none() {
        *session = Some(connect().await?);
    }
    Ok(session.as_mut().expect("сеанс открыт"))
}

async fn perform<S, C, CF, D, DF>(q: &Queued, account: &Account, session: &mut Option<Session<S>>, connect: &C, send: &D) -> Result<(), Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Debug + Send,
    C: Fn() -> CF,
    CF: Future<Output = Result<Session<S>, Error>>,
    D: Fn(Built) -> DF,
    DF: Future<Output = Result<(), Error>>,
{
    let server = &account.imap;
    let raw = || q.raw.as_deref().ok_or_else(|| Error::Other("в очереди нет самого письма".to_string()));
    match &q.job {
        Job::Flag { folder, uid, flag, on } => remote::set_flag(imap(session, connect).await?, server, folder, *uid, flag, *on).await,
        Job::Flags { folder, uids, flag, on } => remote::set_flags(imap(session, connect).await?, server, folder, &crate::mailsync::uid_set(uids), flag, *on).await,
        Job::Move { folder, uid, to, create, .. } => {
            let s = imap(session, connect).await?;
            if *create {
                remote::create_folder(s, server, to).await?;
            }
            remote::move_to(s, server, folder, *uid, to).await
        }
        Job::Unsnooze { folder, message_id, to } => {
            let s = imap(session, connect).await?;
            // Письма в «Отложенных» уже нет — его вернуло другое устройство или перенесли руками.
            let Some(uid) = remote::find_message_id(s, server, folder, message_id).await?.first().copied() else { return Ok(()) };
            remote::move_to(s, server, folder, uid, to).await?;
            for uid in remote::find_message_id(s, server, to, message_id).await? {
                remote::set_flag(s, server, to, uid, "\\Seen", false).await?;
            }
            Ok(())
        }
        Job::Purge { folder, message_id } => {
            let s = imap(session, connect).await?;
            for uid in remote::find_message_id(s, server, folder, message_id).await? {
                remote::expunge(s, server, folder, uid).await?;
            }
            Ok(())
        }
        Job::SendDraft { drafts, sent, message_id, .. } => {
            let s = imap(session, connect).await?;
            // Уже в «Отправленных» — его отправило устройство, где письмо запланировали.
            if let Some(sent) = sent {
                if remote::has_message_id(s, server, sent, message_id).await? {
                    return Ok(());
                }
            }
            let Some(uid) = remote::find_message_id(s, server, drafts, message_id).await?.first().copied() else {
                // В «Черновиках» его нет: отправили или удалили — отправлять нечего.
                return Ok(());
            };
            let copy = remote::fetch(s, server, drafts, uid).await?;
            let l = crate::letter::parse(&copy, false);
            let recipients: Vec<String> = l.to.iter().chain(&l.cc).chain(&l.bcc).map(|p| p.addr.clone()).filter(|a| !a.is_empty()).collect();
            if recipients.is_empty() {
                return Err(Error::Other("в письме нет адресов".into()));
            }
            send(Built { raw: compose::without_bcc(&copy), message_id: message_id.clone(), recipients }).await?;
            // Письмо ушло: копия — в «Отправленные», черновик — стереть. Не вышло — не страшно.
            if let Some(sent) = sent {
                let _ = remote::append(s, server, sent, "(\\Seen)", &copy).await;
            }
            for uid in remote::find_message_id(s, server, drafts, message_id).await.unwrap_or_default() {
                let _ = remote::expunge(s, server, drafts, uid).await;
            }
            Ok(())
        }
        Job::Expunge { folder, uid } => remote::expunge(imap(session, connect).await?, server, folder, *uid).await,
        Job::Append { folder, flags, .. } => remote::append(imap(session, connect).await?, server, folder, flags, raw()?).await,
        Job::Copy { folder, message_id } => {
            // Яндекс и Gmail кладут копию сами — дать им на это пару секунд.
            let wait = q.created + 2 - crate::mailsync::now();
            if wait > 0 {
                tokio::time::sleep(std::time::Duration::from_secs(wait as u64)).await;
            }
            let s = imap(session, connect).await?;
            if remote::has_message_id(s, server, folder, message_id).await? {
                return Ok(());
            }
            remote::append(s, server, folder, "(\\Seen)", raw()?).await
        }
        Job::Send { recipients, message_id, after, .. } => {
            // Письмо уже пытались отправить: если оно в «Отправленных», оно ушло — второй раз не отправлять.
            if q.tries > 0 {
                if let Some(sent) = &after.sent {
                    if remote::has_message_id(imap(session, connect).await?, server, sent, message_id).await? {
                        return Ok(());
                    }
                }
            }
            send(Built { raw: raw()?.to_vec(), message_id: message_id.clone(), recipients: recipients.clone() }).await
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::account::Server;
    use crate::compose::Draft;
    use crate::imap::tests::{demo, pymap, rt};
    use crate::maildb::Place;
    use crate::mailsync::{self, Options};
    use futures::TryStreamExt;
    use lettre::{AsyncSmtpTransport, Tokio1Executor};
    use std::path::PathBuf;
    use std::time::Duration;
    use tokio::net::TcpStream;

    /// Сервер SMTP aiosmtpd: письма — в папку maildir. Нет YASHIK_AIOSMTPD — проверка пропускается.
    pub(crate) struct Smtp {
        pub(crate) port: u16,
        dir: PathBuf,
        child: std::process::Child,
    }

    impl Drop for Smtp {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    pub(crate) fn smtp() -> Option<Smtp> {
        let python = std::env::var("YASHIK_AIOSMTPD").ok()?;
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let dir = std::env::temp_dir().join(format!("yashik-queue-smtp-{}", crate::new_id().unwrap()));
        let child = std::process::Command::new(python)
            .args(["-m", "aiosmtpd", "-n", "-l", &format!("127.0.0.1:{port}"), "-c", "aiosmtpd.handlers.Mailbox", dir.to_str().unwrap()])
            .spawn()
            .ok()?;
        for _ in 0..100 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Some(Smtp { port, dir, child })
    }

    pub(crate) fn delivered_raw(s: &Smtp) -> Vec<Vec<u8>> {
        std::thread::sleep(Duration::from_millis(300));
        let Ok(dir) = std::fs::read_dir(s.dir.join("new")) else { return Vec::new() };
        dir.map(|e| std::fs::read(e.unwrap().path()).unwrap()).collect()
    }

    pub(crate) fn delivered(s: &Smtp) -> Vec<crate::letter::Letter> {
        std::thread::sleep(Duration::from_millis(300));
        let Ok(dir) = std::fs::read_dir(s.dir.join("new")) else { return Vec::new() };
        dir.map(|e| crate::letter::parse(&std::fs::read(e.unwrap().path()).unwrap(), false)).collect()
    }

    pub(crate) fn store() -> (PathBuf, Mutex<Store>) {
        let dir = std::env::temp_dir().join(format!("yashik-queue-{}", crate::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let st = crate::open(&dir.join("yashik.db"), &[5u8; 32], "aaaa").unwrap();
        (dir, Mutex::new(st))
    }

    #[test]
    fn actions_wait_for_the_network_and_refusals_are_undone() {
        let Some(p) = pymap() else { return };
        let Some(mail) = smtp() else { return };
        let (dir, store) = store();
        let server = Server::new("127.0.0.1", p.port);
        let account = demo("demopass", server.clone());
        let id = account::id_of(&account.email);
        rt().block_on(async {
            let connect = || async {
                let tcp = TcpStream::connect(("127.0.0.1", p.port)).await.map_err(|e| Error::Network(e.to_string()))?;
                crate::imap::login(async_imap::Client::new(tcp), &account, &server).await
            };
            let offline = || async { Err::<Session<TcpStream>, _>(Error::Network("нет сети".into())) };
            let transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous("127.0.0.1").port(mail.port).build();
            let send = |b: Built| {
                let (t, a) = (&transport, &account);
                async move { compose::deliver(t, a, &b).await }
            };
            let no_net = |_b: Built| async { Err::<(), _>(Error::Network("нет сети".into())) };
            let refuse = |_b: Built| async { Err::<(), _>(Error::Other("550 нет такого адреса".into())) };
            let waiting = || waiting(store.lock().unwrap().conn()).unwrap();
            let inbox = || maildb::list(store.lock().unwrap().conn(), &Place::Role(Role::Inbox), "", None, 50).unwrap().rows;
            let stored = |mid: i64| maildb::stored(store.lock().unwrap().conn(), mid).unwrap().unwrap();
            let server_flags = |uid: u32| async move {
                let mut s = connect().await.unwrap();
                s.select("INBOX").await.unwrap();
                let f = s.uid_fetch(uid.to_string(), "FLAGS").await.unwrap().try_collect::<Vec<_>>().await.unwrap();
                let flags: Vec<String> = f[0].flags().map(|x| format!("{x:?}")).collect();
                remote::logout(s).await;
                flags
            };

            // Письма на устройстве — как после проверки почты.
            let mut s = connect().await.unwrap();
            mailsync::sync_session(&mut s, &store, &account, &Options { since: None, max_size: mailsync::MAX_SIZE }, &|_| ()).await.unwrap();
            remote::logout(s).await;
            let hello = inbox().iter().find(|r| r.subject == "Hello, World!").unwrap().id;
            let notice = inbox().iter().find(|r| r.subject.starts_with("Important")).unwrap().id;
            assert!(stored(notice).flags.flagged);

            // Без связи: удалённое письмо сразу пропадает из списка, отметка снята — и всё ждёт.
            let (h, n) = (stored(hello), stored(notice));
            {
                let st = store.lock().unwrap();
                delete(st.conn(), &h).unwrap();
                assert!(!flag(st.conn(), &n, "\\Flagged", false).unwrap().flagged);
            }
            assert!(!inbox().iter().any(|r| r.id == hello));
            assert!(matches!(run(&store, &account, offline, no_net).await, Err(Error::Network(_))));
            assert_eq!(waiting(), Waiting { letters: 0, actions: 2 });

            // Связь есть. «Корзина» образца pymap только для чтения: перенос в неё сервер отклоняет — письмо
            // возвращается в список; отметка снимается и на сервере.
            let ran = run(&store, &account, connect, send).await.unwrap();
            assert_eq!(ran.done, 1);
            assert!(ran.folders.is_empty(), "отметка папок не меняет: {:?}", ran.folders);
            assert_eq!(ran.refused.len(), 1, "{:?}", ran.refused);
            assert!(ran.refused[0].starts_with("Письмо не удалилось"));
            assert!(inbox().iter().any(|r| r.id == hello));
            assert!(!server_flags(n.uid).await.iter().any(|f| f == "Flagged"));
            assert_eq!(waiting(), Waiting::default());

            // Письмо без связи ждёт; со связью — уходит, копия ложится в «Отправленные», у исходного — «отвечено».
            let d = Draft { account: id.clone(), to: "julia@example.com".into(), subject: "Отчёт".into(), body: "Привет".into(), answers: Some(notice), ..Default::default() };
            let (built, copy) = compose::build_both(&account, &d, &[], mailsync::now(), &Default::default()).unwrap();
            let after = After { sent: Some("Sent".into()), drafts: Some("Sent".into()), answered: Some(Spot::of(&n)), ..Default::default() };
            queue_send(store.lock().unwrap().conn(), &id, "Отчёт", &built, &copy, after.clone()).unwrap();
            assert_eq!(waiting().letters, 1);
            assert!(matches!(run(&store, &account, connect, no_net).await, Err(Error::Network(_))));
            assert_eq!(waiting().letters, 1);
            let ran = run(&store, &account, connect, send).await.unwrap();
            assert_eq!((ran.done, ran.refused.len()), (3, 0), "отправка, копия, «отвечено»: {:?}", ran.refused);
            // Перечитать стоит «Отправленные» — туда легла копия; отметка «отвечено» папок не меняет. Папка
            // перечитана тем же соединением: копия уже в списке «Отправленных» на устройстве.
            assert_eq!(ran.folders, ["Sent"]);
            assert!(ran.synced);
            let sent_here = maildb::list_filtered(store.lock().unwrap().conn(), &maildb::Place::Role(Role::Sent), "", &Default::default(), None, 50).unwrap();
            assert!(sent_here.rows.iter().any(|r| r.subject == "Отчёт"), "копия отправленного — в «Отправленных» сразу");
            assert_eq!(delivered(&mail).iter().map(|l| l.subject.as_str()).collect::<Vec<_>>(), ["Отчёт"]);
            let mut s = connect().await.unwrap();
            assert!(remote::has_message_id(&mut s, &server, "Sent", &built.message_id).await.unwrap());
            remote::logout(s).await;
            assert!(server_flags(n.uid).await.iter().any(|f| f == "Answered"));
            assert!(stored(notice).flags.answered);
            assert_eq!(waiting(), Waiting::default());

            // Сервер не принял письмо — оно не теряется: ложится в «Черновики» (здесь — «Отправленные»).
            let d = Draft { account: id.clone(), to: "nobody@example.com".into(), subject: "Не дошло".into(), body: "…".into(), ..Default::default() };
            let (built, copy) = compose::build_both(&account, &d, &[], mailsync::now(), &Default::default()).unwrap();
            queue_send(store.lock().unwrap().conn(), &id, "Не дошло", &built, &copy, After { drafts: Some("Sent".into()), ..Default::default() }).unwrap();
            let ran = run(&store, &account, connect, refuse).await.unwrap();
            assert_eq!(ran.refused.len(), 1);
            assert!(ran.refused[0].contains("«Не дошло» не отправилось") && ran.refused[0].contains("в «Черновиках»"), "{}", ran.refused[0]);
            let mut s = connect().await.unwrap();
            assert!(remote::has_message_id(&mut s, &server, "Sent", &built.message_id).await.unwrap());
            remote::logout(s).await;
            assert_eq!(waiting(), Waiting::default());
        });
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn undo_takes_back_only_what_has_not_started() {
        let Some(p) = pymap() else { return };
        let (dir, store) = store();
        let server = Server::new("127.0.0.1", p.port);
        let account = demo("demopass", server.clone());
        rt().block_on(async {
            let tcp = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
            let mut s = crate::imap::login(async_imap::Client::new(tcp), &account, &server).await.unwrap();
            mailsync::sync_session(&mut s, &store, &account, &Options { since: None, max_size: mailsync::MAX_SIZE }, &|_| ()).await.unwrap();
            remote::logout(s).await;
        });
        let st = store.lock().unwrap();
        let db = st.conn();
        let inbox = || maildb::list(db, &Place::Role(Role::Inbox), "", None, 50).unwrap().rows;
        let rows = inbox();
        let (a, b) = (maildb::stored(db, rows[0].id).unwrap().unwrap(), maildb::stored(db, rows[1].id).unwrap().unwrap());
        let later = mailsync::now() + UNDO_SECS;

        // Удалили и перенесли: из списка пропали сразу, действия ждут своего срока и связи не требуют.
        let del = delete_at(db, &a, later).unwrap();
        let mov = move_to_at(db, &b, "Sent", later).unwrap().unwrap();
        assert!(move_to_at(db, &b, &b.folder, later).unwrap().is_none(), "в ту же папку — ничего");
        assert!(!inbox().iter().any(|r| r.id == a.id || r.id == b.id));
        assert_eq!(waiting(db).unwrap(), Waiting::default(), "пока можно отменить — не «ждёт связи»");

        // «Отменить»: оба письма вернулись, действий нет.
        assert_eq!(undo(db, &[del, mov]).unwrap(), 2);
        assert!(inbox().iter().any(|r| r.id == a.id) && inbox().iter().any(|r| r.id == b.id));
        assert_eq!(db.query_row("SELECT COUNT(*) FROM mail_job", [], |r| r.get::<_, i64>(0)).unwrap(), 0);

        // Срок наступил (действие могло начаться) — уже не отменить; повторная отмена — ноль.
        let now = delete_at(db, &a, 0).unwrap();
        assert_eq!(undo(db, &[now, del]).unwrap(), 0);
        assert!(!inbox().iter().any(|r| r.id == a.id));
        assert_eq!(waiting(db).unwrap().actions, 1);
        drop(st);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn many_letters_one_command_per_folder() {
        // Без сервера: отметка на устройстве сразу, команды — по папкам и кусками по FLAGS_CHUNK.
        let (dir, store) = store();
        let st = store.lock().unwrap();
        let letter = |id: i64, account: &str, folder: &str, uid: u32, seen: bool| Stored {
            id,
            account: account.into(),
            folder: folder.into(),
            role: Role::Inbox,
            uid,
            date: 0,
            subject: String::new(),
            flags: Flags { seen, ..Default::default() },
            message_id: None,
            list: None,
            unsubscribe: None,
            one_click: false,
            encrypted: false,
        };
        let mut many: Vec<Stored> = (0..1201).map(|i| letter(i, "a", "INBOX", 10_000 - i as u32, false)).collect();
        many.push(letter(2000, "a", "Work", 7, false));
        many.push(letter(2001, "b", "INBOX", 7, false));
        many.push(letter(2002, "b", "INBOX", 8, true));
        assert_eq!(flag_many(st.conn(), &many, "\\Seen", true).unwrap(), 1203, "уже прочитанное не считается");
        let jobs: Vec<(String, Job)> = st
            .conn()
            .prepare("SELECT account, job FROM mail_job ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get::<_, String>(0)?, serde_json::from_str(&r.get::<_, String>(1)?).unwrap())))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let sizes: Vec<(&str, &str, usize)> = jobs
            .iter()
            .map(|(a, j)| match j {
                Job::Flags { folder, uids, flag, on: true } if flag == "\\Seen" => (a.as_str(), folder.as_str(), uids.len()),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(sizes, [("a", "INBOX", 500), ("a", "INBOX", 500), ("a", "INBOX", 201), ("a", "Work", 1), ("b", "INBOX", 1)]);
        let Job::Flags { uids, .. } = &jobs[0].1 else { unreachable!() };
        assert!(uids.windows(2).all(|w| w[0] < w[1]), "по порядку — сервер сожмёт в диапазоны");
        assert!(flag_many(st.conn(), &many[..1], "\\Answered", true).is_err(), "только «прочитано» и «важное»");
        drop(st);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bulk_flags_and_moves_reach_the_server() {
        let Some(p) = pymap() else { return };
        let (dir, store) = store();
        let server = Server::new("127.0.0.1", p.port);
        let account = demo("demopass", server.clone());
        rt().block_on(async {
            let connect = || async {
                let tcp = TcpStream::connect(("127.0.0.1", p.port)).await.map_err(|e| Error::Network(e.to_string()))?;
                crate::imap::login(async_imap::Client::new(tcp), &account, &server).await
            };
            let no_send = |_b: Built| async { Err::<(), _>(Error::Network("нет сети".into())) };
            let inbox = || maildb::list(store.lock().unwrap().conn(), &Place::Role(Role::Inbox), "", None, 50).unwrap().rows;
            let stored = |mid: i64| maildb::stored(store.lock().unwrap().conn(), mid).unwrap().unwrap();
            let on_server = |folder: &'static str| async move {
                let mut s = connect().await.unwrap();
                s.select(folder).await.unwrap();
                let f = s.uid_fetch("1:*", "FLAGS").await.unwrap().try_collect::<Vec<_>>().await.unwrap();
                let out: Vec<(u32, Vec<String>)> = f.iter().map(|m| (m.uid.unwrap(), m.flags().map(|x| format!("{x:?}")).collect())).collect();
                remote::logout(s).await;
                out
            };

            let mut s = connect().await.unwrap();
            mailsync::sync_session(&mut s, &store, &account, &Options { since: None, max_size: mailsync::MAX_SIZE }, &|_| ()).await.unwrap();
            remote::logout(s).await;
            let letters: Vec<Stored> = inbox().iter().map(|r| stored(r.id)).collect();
            assert!(letters.len() >= 3);
            let already = letters.iter().filter(|s| s.flags.flagged).count();

            // «Важное» всем письмам «Входящих»: на устройстве сразу, на сервер — одна команда.
            let changed = flag_many(store.lock().unwrap().conn(), &letters, "\\Flagged", true).unwrap();
            assert_eq!(changed, letters.len() - already);
            assert_eq!(waiting(store.lock().unwrap().conn()).unwrap().actions, 1);
            assert!(letters.iter().all(|s| stored(s.id).flags.flagged));
            let ran = run(&store, &account, connect, no_send).await.unwrap();
            assert_eq!((ran.done, ran.refused.len()), (1, 0), "{:?}", ran.refused);
            assert!(on_server("INBOX").await.iter().all(|(_, f)| f.iter().any(|x| x == "Flagged")));

            // Снять — тоже одной командой.
            let now: Vec<Stored> = letters.iter().map(|s| stored(s.id)).collect();
            flag_many(store.lock().unwrap().conn(), &now, "\\Flagged", false).unwrap();
            run(&store, &account, connect, no_send).await.unwrap();
            assert!(on_server("INBOX").await.iter().all(|(_, f)| !f.iter().any(|x| x == "Flagged")));

            // В другую папку: из списка пропадает сразу, на сервере — переезжает.
            let hello = letters.iter().find(|s| s.subject == "Hello, World!").unwrap().clone();
            let sent_before = on_server("Sent").await.len();
            move_to(store.lock().unwrap().conn(), &hello, "Sent").unwrap();
            assert!(!inbox().iter().any(|r| r.id == hello.id));
            let ran = run(&store, &account, connect, no_send).await.unwrap();
            assert_eq!((ran.done, ran.refused.len()), (1, 0), "{:?}", ran.refused);
            assert!(!on_server("INBOX").await.iter().any(|(uid, _)| *uid == hello.uid));
            assert_eq!(on_server("Sent").await.len(), sent_before + 1);
            assert_eq!(waiting(store.lock().unwrap().conn()).unwrap(), Waiting::default());
        });
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }
}
