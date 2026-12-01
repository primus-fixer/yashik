//! Письма в базе: свои таблицы в той же зашифрованной базе, рядом с журналом kit. В обмен между
//! устройствами они не попадают — каждое устройство загружает письма с сервера само.
//!
//! - `mail_folder` — папки ящиков: назначение, UIDVALIDITY (сменился — письма папки загружаются заново);
//! - `mail_message` — заголовки писем: от кого, кому, тема, дата, отметки, есть ли вложения, цепочка;
//! - `mail_ref` — цепочки: каждый Message-ID (письма и тех, на которые оно отвечает) → номер цепочки;
//! - `mail_body` — письмо целиком, когда его открыли или загрузили заранее (сколько хранить — настройка);
//! - `mail_job` — очередь действий для сервера ([`crate::queue`]): пока нет связи, они ждут здесь;
//! - `mail_fts` — указатель поиска (FTS5) по ключам из [`crate::search`]: номер строки = номер письма.

use crate::imap::{Folder, Role};
use crate::search::{index_text, other_layout, Query};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

pub type Result<T> = rusqlite::Result<T>;

/// Таблицы писем: создаются при первом открытии, дальше не трогаются.
pub fn migrate(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS mail_folder (
            account TEXT NOT NULL,
            name TEXT NOT NULL,
            title TEXT NOT NULL,
            role TEXT NOT NULL,
            selectable INTEGER NOT NULL DEFAULT 1,
            uidvalidity INTEGER,
            PRIMARY KEY (account, name)
        );
        CREATE TABLE IF NOT EXISTS mail_message (
            id INTEGER PRIMARY KEY,
            account TEXT NOT NULL,
            folder TEXT NOT NULL,
            uid INTEGER NOT NULL,
            date INTEGER NOT NULL DEFAULT 0,
            from_name TEXT NOT NULL DEFAULT '',
            from_addr TEXT NOT NULL DEFAULT '',
            recipients TEXT NOT NULL DEFAULT '',
            subject TEXT NOT NULL DEFAULT '',
            message_id TEXT,
            in_reply_to TEXT,
            seen INTEGER NOT NULL DEFAULT 0,
            flagged INTEGER NOT NULL DEFAULT 0,
            answered INTEGER NOT NULL DEFAULT 0,
            size INTEGER NOT NULL DEFAULT 0,
            attachments INTEGER NOT NULL DEFAULT 0,
            UNIQUE (account, folder, uid)
        );
        CREATE INDEX IF NOT EXISTS mail_message_by_date ON mail_message (account, folder, date DESC);
        CREATE VIRTUAL TABLE IF NOT EXISTS mail_fts USING fts5(terms, tokenize = 'ascii');
        CREATE TABLE IF NOT EXISTS mail_body (
            id INTEGER PRIMARY KEY,
            raw BLOB NOT NULL
        );",
    )?;
    // Добавлено после первой версии таблицы: адреса получателей (подсказки «Кому»), цепочки, начало текста.
    add_column(db, "recipient_addrs", "TEXT NOT NULL DEFAULT ''")?;
    add_column(db, "refs", "TEXT NOT NULL DEFAULT ''")?;
    add_column(db, "thread", "INTEGER")?;
    add_column(db, "snippet", "TEXT NOT NULL DEFAULT ''")?;
    // Скрыто до ответа сервера: удалённое письмо, пока удаление ждёт в очереди.
    add_column(db, "hidden", "INTEGER NOT NULL DEFAULT 0")?;
    // Когда письмо загружено целиком: недавно открытые старые письма остаются на устройстве ещё неделю.
    add_column(db, "body_at", "INTEGER")?;
    // Рассылки: имя рассылки, как отписаться, одним ли запросом.
    add_column(db, "list_id", "TEXT")?;
    add_column(db, "unsub", "TEXT")?;
    add_column(db, "one_click", "INTEGER NOT NULL DEFAULT 0")?;
    // Зашифрованное письмо: Claude его текста не видит, в списке — замок.
    add_column(db, "encrypted", "INTEGER NOT NULL DEFAULT 0")?;
    // Состояние папки после проверки (CONDSTORE): без перемен — папку не перечитывать.
    add_column_to(db, "mail_folder", "modseq", "INTEGER")?;
    add_column_to(db, "mail_folder", "uidnext", "INTEGER")?;
    add_column_to(db, "mail_folder", "total", "INTEGER")?;
    add_column_to(db, "mail_folder", "scanned", "INTEGER")?;
    // Папка скрыта из списков папок по желанию («Скрыть папку» в контекстном меню); письма загружаются как прежде.
    add_column_to(db, "mail_folder", "hidden", "INTEGER NOT NULL DEFAULT 0")?;
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS mail_message_by_thread ON mail_message (thread);
        CREATE TABLE IF NOT EXISTS mail_ref (
            msgid TEXT PRIMARY KEY,
            thread INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS mail_ref_by_thread ON mail_ref (thread);
        CREATE INDEX IF NOT EXISTS mail_message_by_msgid ON mail_message (message_id);
        CREATE TABLE IF NOT EXISTS mail_job (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            account TEXT NOT NULL,
            job TEXT NOT NULL,
            raw BLOB,
            copy BLOB,
            message INTEGER,
            tries INTEGER NOT NULL DEFAULT 0,
            created INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS mail_meta (
            key TEXT PRIMARY KEY,
            value INTEGER NOT NULL
        );",
    )?;
    // Отправить позже: действие ждёт своего времени.
    let has: bool = db.prepare("SELECT 1 FROM pragma_table_info('mail_job') WHERE name = 'not_before'")?.exists([])?;
    if !has {
        db.execute_batch("ALTER TABLE mail_job ADD COLUMN not_before INTEGER NOT NULL DEFAULT 0")?;
    }
    // Версия 2 — цепочки: письмам, загруженным раньше, не хватает References; версия 3 — заголовков рассылок;
    // версия 4 — шифрования: ключей Autocrypt из прежних писем и отметки «зашифровано». Письма на устройстве — копия
    // сервера, поэтому их проще загрузить заново, чем дописывать: заголовки придут со следующей проверкой почты.
    let version: i64 = db.query_row("SELECT value FROM mail_meta WHERE key = 'schema'", [], |r| r.get(0)).optional()?.unwrap_or(1);
    if version < SCHEMA {
        db.execute_batch(
            "DELETE FROM mail_fts; DELETE FROM mail_body; DELETE FROM mail_message; DELETE FROM mail_ref;
             UPDATE mail_folder SET uidvalidity = NULL;",
        )?;
        db.execute("INSERT OR REPLACE INTO mail_meta (key, value) VALUES ('schema', ?1)", [SCHEMA])?;
    }
    Ok(())
}

/// Версия таблиц писем: растёт, когда письма, загруженные раньше, надо загрузить заново.
const SCHEMA: i64 = 4;

fn add_column(db: &Connection, name: &str, decl: &str) -> Result<()> {
    add_column_to(db, "mail_message", name, decl)
}

fn add_column_to(db: &Connection, table: &str, name: &str, decl: &str) -> Result<()> {
    let has: bool = db.prepare(&format!("SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1"))?.exists([name])?;
    if !has {
        db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {name} {decl}"))?;
    }
    Ok(())
}

/// Отметки письма на сервере.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Flags {
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
}

/// Заголовок письма, как он загружен с сервера.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Header {
    pub uid: u32,
    /// Когда письмо пришло на сервер (секунды Unix), если нет — дата из письма.
    pub date: i64,
    pub from_name: String,
    pub from_addr: String,
    /// Кому и копия — имена, а у кого имени нет, адреса: «Юлия, ivan@example.com».
    pub recipients: String,
    /// Адреса получателей через пробел — только для поиска.
    pub recipient_addrs: String,
    pub subject: String,
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    /// References: на какие письма цепочки это отвечает, от первого к последнему.
    pub references: Vec<String>,
    /// Рассылка: её имя (List-Id, а без него — домен отправителя) — `None` у личных писем.
    pub list: Option<String>,
    /// Как отписаться (List-Unsubscribe) и можно ли одним запросом (RFC 8058).
    pub unsubscribe: Option<String>,
    pub one_click: bool,
    /// Заголовок Autocrypt — ключ отправителя для шифрования (в базе писем не хранится: ключи — записи kit).
    pub autocrypt: Option<String>,
    /// Письмо зашифровано (PGP/MIME).
    pub encrypted: bool,
    pub flags: Flags,
    pub size: u32,
    pub attachments: bool,
}

pub fn role_code(role: Role) -> &'static str {
    match role {
        Role::Inbox => "inbox",
        Role::Sent => "sent",
        Role::Drafts => "drafts",
        Role::Junk => "junk",
        Role::Trash => "trash",
        Role::Archive => "archive",
        Role::All => "all",
        Role::Flagged => "flagged",
        Role::Other => "other",
    }
}

/// Назначение по коду из экрана: «inbox», «sent»…
pub fn role_from_code(code: &str) -> Option<Role> {
    [Role::Inbox, Role::Sent, Role::Drafts, Role::Junk, Role::Trash, Role::Archive, Role::All, Role::Flagged, Role::Other].into_iter().find(|r| role_code(*r) == code)
}

/// Папки ящика после LIST: новые добавляются, исчезнувшие на сервере удаляются вместе с письмами.
pub fn save_folders(db: &mut Connection, account: &str, folders: &[Folder]) -> Result<()> {
    let tx = db.transaction()?;
    {
        let mut up = tx.prepare(
            "INSERT INTO mail_folder (account, name, title, role, selectable) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (account, name) DO UPDATE SET title = excluded.title, role = excluded.role, selectable = excluded.selectable",
        )?;
        for f in folders {
            up.execute(params![account, f.name, f.title, role_code(f.role), f.selectable])?;
        }
        let names: Vec<String> = tx.prepare("SELECT name FROM mail_folder WHERE account = ?1")?.query_map([account], |r| r.get(0))?.collect::<Result<_>>()?;
        for gone in names.iter().filter(|n| !folders.iter().any(|f| &f.name == *n)) {
            drop_messages(&tx, account, gone)?;
            tx.execute("DELETE FROM mail_folder WHERE account = ?1 AND name = ?2", params![account, gone])?;
        }
    }
    tx.commit()
}

/// UIDVALIDITY, с которым загружены письма папки.
pub fn uidvalidity(db: &Connection, account: &str, folder: &str) -> Result<Option<u32>> {
    db.query_row("SELECT uidvalidity FROM mail_folder WHERE account = ?1 AND name = ?2", params![account, folder], |r| r.get::<_, Option<u32>>(0))
        .optional()
        .map(Option::flatten)
}

/// Сервер сменил UIDVALIDITY: прежние номера писем ничего не значат — письма папки загружаются заново.
pub fn reset_folder(db: &mut Connection, account: &str, folder: &str, uidvalidity: u32) -> Result<()> {
    let tx = db.transaction()?;
    drop_messages(&tx, account, folder)?;
    tx.execute(
        "UPDATE mail_folder SET uidvalidity = ?3, modseq = NULL, uidnext = NULL, total = NULL, scanned = NULL WHERE account = ?1 AND name = ?2",
        params![account, folder, uidvalidity],
    )?;
    tx.commit()
}

/// Папка на сервере, как её видели при проверке: HIGHESTMODSEQ (CONDSTORE), UIDNEXT, сколько писем и когда
/// её перечитывали целиком.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FolderState {
    pub modseq: Option<u64>,
    pub uidnext: Option<u32>,
    pub total: Option<u32>,
    pub scanned: Option<i64>,
}

pub fn folder_state(db: &Connection, account: &str, folder: &str) -> Result<FolderState> {
    db.query_row("SELECT modseq, uidnext, total, scanned FROM mail_folder WHERE account = ?1 AND name = ?2", params![account, folder], |r| {
        Ok(FolderState { modseq: r.get::<_, Option<i64>>(0)?.map(|v| v as u64), uidnext: r.get(1)?, total: r.get(2)?, scanned: r.get(3)? })
    })
    .optional()
    .map(Option::unwrap_or_default)
}

pub fn set_folder_state(db: &Connection, account: &str, folder: &str, st: &FolderState) -> Result<()> {
    db.execute(
        "UPDATE mail_folder SET modseq = ?3, uidnext = ?4, total = ?5, scanned = ?6 WHERE account = ?1 AND name = ?2",
        params![account, folder, st.modseq.map(|v| v as i64), st.uidnext, st.total, st.scanned],
    )?;
    Ok(())
}

fn drop_messages(tx: &Connection, account: &str, folder: &str) -> Result<()> {
    tx.execute("DELETE FROM mail_fts WHERE rowid IN (SELECT id FROM mail_message WHERE account = ?1 AND folder = ?2)", params![account, folder])?;
    tx.execute("DELETE FROM mail_body WHERE id IN (SELECT id FROM mail_message WHERE account = ?1 AND folder = ?2)", params![account, folder])?;
    tx.execute("DELETE FROM mail_message WHERE account = ?1 AND folder = ?2", params![account, folder])?;
    Ok(())
}

/// Письма папки на устройстве: номер на сервере и отметки.
pub fn known(db: &Connection, account: &str, folder: &str) -> Result<Vec<(u32, Flags)>> {
    let mut st = db.prepare("SELECT uid, seen, flagged, answered FROM mail_message WHERE account = ?1 AND folder = ?2")?;
    let rows = st.query_map(params![account, folder], |r| Ok((r.get(0)?, Flags { seen: r.get(1)?, flagged: r.get(2)?, answered: r.get(3)? })))?;
    rows.collect()
}

/// Новые письма папки — вместе с указателем поиска.
pub fn save_messages(db: &mut Connection, account: &str, folder: &str, headers: &[Header]) -> Result<()> {
    let tx = db.transaction()?;
    {
        let mut ins = tx.prepare(
            "INSERT INTO mail_message (account, folder, uid, date, from_name, from_addr, recipients, subject, message_id, in_reply_to, seen, flagged, answered, size, attachments, recipient_addrs, refs, list_id, unsub, one_click, encrypted)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
             ON CONFLICT (account, folder, uid) DO UPDATE SET seen = excluded.seen, flagged = excluded.flagged, answered = excluded.answered
             RETURNING id",
        )?;
        let mut fts = tx.prepare("INSERT OR REPLACE INTO mail_fts (rowid, terms) VALUES (?1, ?2)")?;
        for h in headers {
            let id: i64 = ins.query_row(
                params![
                    account,
                    folder,
                    h.uid,
                    h.date,
                    h.from_name,
                    h.from_addr,
                    h.recipients,
                    h.subject,
                    h.message_id,
                    h.in_reply_to,
                    h.flags.seen,
                    h.flags.flagged,
                    h.flags.answered,
                    h.size,
                    h.attachments,
                    h.recipient_addrs,
                    h.references.join(" "),
                    h.list,
                    h.unsubscribe,
                    h.one_click,
                    h.encrypted
                ],
                |r| r.get(0),
            )?;
            let ids: Vec<&str> = h.message_id.iter().chain(h.in_reply_to.iter()).chain(h.references.iter()).map(String::as_str).filter(|i| !i.is_empty()).collect();
            join_thread(&tx, id, &ids)?;
            fts.execute(params![id, index_text(&format!("{} {} {} {} {}", h.subject, h.from_name, h.from_addr, h.recipients, h.recipient_addrs))])?;
        }
    }
    tx.commit()
}

/// Письмо — в цепочку: в ту, где уже есть любой из его Message-ID (своё, In-Reply-To, References), а если
/// таких несколько (ответ связал две ветки) — цепочки сливаются в одну. Ни одной — письмо начинает свою.
/// Работает в обе стороны: ответ, пришедший раньше письма, на которое он отвечает, оставил его Message-ID.
fn join_thread(tx: &Connection, id: i64, ids: &[&str]) -> Result<()> {
    let mut threads: Vec<i64> = Vec::new();
    {
        let mut find = tx.prepare_cached("SELECT thread FROM mail_ref WHERE msgid = ?1")?;
        for msgid in ids {
            if let Some(t) = find.query_row([msgid], |r| r.get::<_, i64>(0)).optional()? {
                if !threads.contains(&t) {
                    threads.push(t);
                }
            }
        }
    }
    let own: Option<i64> = tx.query_row("SELECT thread FROM mail_message WHERE id = ?1", [id], |r| r.get(0))?;
    if let Some(t) = own.filter(|t| !threads.contains(t)) {
        threads.push(t);
    }
    let thread = threads.iter().copied().min().unwrap_or(id);
    for other in threads.iter().filter(|t| **t != thread) {
        tx.execute("UPDATE mail_message SET thread = ?1 WHERE thread = ?2", params![thread, other])?;
        tx.execute("UPDATE mail_ref SET thread = ?1 WHERE thread = ?2", params![thread, other])?;
    }
    let mut put = tx.prepare_cached("INSERT INTO mail_ref (msgid, thread) VALUES (?1, ?2) ON CONFLICT (msgid) DO UPDATE SET thread = excluded.thread")?;
    for msgid in ids {
        put.execute(params![msgid, thread])?;
    }
    tx.execute("UPDATE mail_message SET thread = ?1 WHERE id = ?2", params![thread, id])?;
    Ok(())
}

/// Записи цепочек, у которых не осталось писем на устройстве.
pub fn prune_threads(db: &Connection) -> Result<usize> {
    db.execute("DELETE FROM mail_ref WHERE thread NOT IN (SELECT thread FROM mail_message WHERE thread IS NOT NULL)", [])
}

/// Отметки, изменившиеся на сервере.
pub fn set_flags(db: &mut Connection, account: &str, folder: &str, changed: &[(u32, Flags)]) -> Result<()> {
    let tx = db.transaction()?;
    {
        let mut up = tx.prepare("UPDATE mail_message SET seen = ?4, flagged = ?5, answered = ?6 WHERE account = ?1 AND folder = ?2 AND uid = ?3")?;
        for (uid, f) in changed {
            up.execute(params![account, folder, uid, f.seen, f.flagged, f.answered])?;
        }
    }
    tx.commit()
}

/// Письма, которых на сервере больше нет (удалены или перенесены).
pub fn remove(db: &mut Connection, account: &str, folder: &str, uids: &[u32]) -> Result<()> {
    let tx = db.transaction()?;
    {
        let mut fts = tx.prepare("DELETE FROM mail_fts WHERE rowid = (SELECT id FROM mail_message WHERE account = ?1 AND folder = ?2 AND uid = ?3)")?;
        let mut body = tx.prepare("DELETE FROM mail_body WHERE id = (SELECT id FROM mail_message WHERE account = ?1 AND folder = ?2 AND uid = ?3)")?;
        let mut del = tx.prepare("DELETE FROM mail_message WHERE account = ?1 AND folder = ?2 AND uid = ?3")?;
        for uid in uids {
            fts.execute(params![account, folder, uid])?;
            body.execute(params![account, folder, uid])?;
            del.execute(params![account, folder, uid])?;
        }
    }
    tx.commit()
}

/// Строка списка писем: письмо, а без поиска — цепочка (её последнее письмо в этом месте).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    pub id: i64,
    pub account: String,
    pub folder: String,
    pub uid: u32,
    pub date: i64,
    /// Имя отправителя, если нет — адрес (в «Отправленных» и «Черновиках» — кому).
    pub who: String,
    pub subject: String,
    /// Отметки строки: у цепочки «прочитано» — если прочитаны все её письма здесь, «важное» — если хоть одно.
    pub flags: Flags,
    pub attachments: bool,
    /// Начало текста, если письмо уже загружено целиком.
    pub snippet: String,
    /// Сколько писем в цепочке (столько покажет открытая цепочка); у одиночного письма — 1.
    pub count: u32,
    /// Папка письма: назначение (inbox, sent…) и название — для поиска «везде».
    pub role: String,
    pub place: String,
    /// Message-ID — по нему у строки видно, что письмо отложено или запланировано.
    pub message_id: Option<String>,
    /// Рассылка: её имя; у личных писем — `None`.
    pub list: Option<String>,
    /// Письмо зашифровано.
    pub encrypted: bool,
}

/// Что показать: общую папку всех ящиков (по назначению) или папку одного ящика.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Role(Role),
    Folder { account: String, name: String },
    /// Найденные на сервере: номера писем в базе.
    Ids(Vec<i64>),
}

/// Фильтры списка и поиска.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Filter {
    /// По всей почте, а не только в этой папке (кроме «Спама» и «Корзины»).
    #[serde(default)]
    pub everywhere: bool,
    #[serde(default)]
    pub unread: bool,
    #[serde(default)]
    pub flagged: bool,
    #[serde(default)]
    pub attachments: bool,
    /// Только письма новее (секунды Unix).
    #[serde(default)]
    pub since: Option<i64>,
    /// Рассылки: `Some(true)` — только они, `Some(false)` — без них (личные), `None` — все.
    #[serde(default)]
    pub lists: Option<bool>,
    /// Только письма одного ящика (номер ящика) — переключатель ящиков на экране; `None` — все ящики.
    #[serde(default)]
    pub account: Option<String>,
}

/// Найденное: письма и, если по запросу ничего не было, а в другой раскладке нашлось, — каким запросом искали.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Page {
    pub rows: Vec<Row>,
    /// «привет», если искали «ghbdtn» и нашлось только так.
    pub switched: Option<String>,
}

/// Письма места, новые сверху; с запросом — только подходящие ([`crate::search`]). `before` — дата и номер
/// последнего показанного письма: следующая страница начинается после него.
pub fn list(db: &Connection, place: &Place, query: &str, before: Option<(i64, i64)>, limit: u32) -> Result<Page> {
    list_filtered(db, place, query, &Filter::default(), before, limit)
}

/// То же с фильтрами: везде, непрочитанные, важные, с вложениями, за срок.
pub fn list_filtered(db: &Connection, place: &Place, query: &str, filter: &Filter, before: Option<(i64, i64)>, limit: u32) -> Result<Page> {
    let q = Query::parse(query);
    if query.trim().is_empty() || q.is_empty() {
        return Ok(Page { rows: rows(db, place, None, filter, before, limit)?, switched: None });
    }
    let found = rows(db, place, q.fts().as_deref(), filter, before, limit)?;
    if !found.is_empty() || before.is_some() {
        return Ok(Page { rows: found, switched: None });
    }
    // Ничего — может, набрано не в той раскладке: «ghbdtn» = «привет».
    if let Some(other) = other_layout(query) {
        if let Some(expr) = Query::parse(&other).fts() {
            let again = rows(db, place, Some(&expr), filter, None, limit)?;
            if !again.is_empty() {
                return Ok(Page { rows: again, switched: Some(other) });
            }
        }
    }
    Ok(Page { rows: Vec::new(), switched: None })
}

fn rows(db: &Connection, place: &Place, fts: Option<&str>, filter: &Filter, before: Option<(i64, i64)>, limit: u32) -> Result<Vec<Row>> {
    let (from, to) = match place {
        Place::Role(Role::Sent | Role::Drafts) if !filter.everywhere => (false, true),
        _ => (true, false),
    };
    // Без поиска — по цепочкам (кроме «Черновиков»); с поиском — по письмам, но одно письмо, лежащее в
    // нескольких папках (у Gmail — во «Входящих» и «Вся почта»), — одной строкой.
    let by_thread = fts.is_none() && !filter.everywhere && !matches!(place, Place::Role(Role::Drafts) | Place::Ids(_));
    let key = if by_thread { "COALESCE(m.thread, m.id)" } else { "COALESCE(m.message_id, 'id:' || m.id)" };
    let mut sql = format!(
        "WITH p AS (
            SELECT m.id, m.account, m.folder, m.uid, m.date, m.from_name, m.from_addr, m.recipients, m.subject, m.seen, m.flagged,
                   m.answered, m.attachments, m.snippet, f.role, {key} AS grp, COALESCE(m.thread, m.id) AS thread, f.title, m.message_id, m.list_id, m.encrypted
            FROM mail_message m JOIN mail_folder f ON f.account = m.account AND f.name = m.folder"
    );
    if fts.is_some() {
        sql.push_str(" JOIN mail_fts ON mail_fts.rowid = m.id");
    }
    sql.push_str(" WHERE m.hidden = 0 AND ");
    let mut args: Vec<rusqlite::types::Value> = Vec::new();
    match place {
        _ if filter.everywhere => sql.push_str("f.role NOT IN ('junk', 'trash')"),
        Place::Role(role) => {
            sql.push_str("f.role = ?");
            args.push(role_code(*role).to_string().into());
        }
        Place::Folder { account, name } => {
            sql.push_str("m.account = ? AND m.folder = ?");
            args.push(account.clone().into());
            args.push(name.clone().into());
        }
        Place::Ids(ids) => {
            sql.push_str(&format!("m.id IN ({})", vec!["?"; ids.len().max(1)].join(", ")));
            if ids.is_empty() {
                args.push(rusqlite::types::Value::Null);
            }
            args.extend(ids.iter().map(|i| rusqlite::types::Value::from(*i)));
        }
    }
    if filter.unread {
        sql.push_str(" AND m.seen = 0");
    }
    if filter.flagged {
        sql.push_str(" AND m.flagged = 1");
    }
    if filter.attachments {
        sql.push_str(" AND m.attachments = 1");
    }
    if let Some(since) = filter.since {
        sql.push_str(" AND m.date >= ?");
        args.push(since.into());
    }
    match filter.lists {
        Some(true) => sql.push_str(" AND m.list_id IS NOT NULL"),
        Some(false) => sql.push_str(" AND m.list_id IS NULL"),
        None => {}
    }
    if let Some(account) = &filter.account {
        sql.push_str(" AND m.account = ?");
        args.push(account.clone().into());
    }
    if let Some(expr) = fts {
        sql.push_str(" AND mail_fts MATCH ?");
        args.push(expr.to_string().into());
    }
    sql.push_str(
        "), g AS (
            SELECT p.*, ROW_NUMBER() OVER w AS rn, MIN(p.seen) OVER (PARTITION BY p.grp) AS all_seen,
                   MAX(p.flagged) OVER (PARTITION BY p.grp) AS any_flagged, MAX(p.attachments) OVER (PARTITION BY p.grp) AS any_att
            FROM p WINDOW w AS (PARTITION BY p.grp ORDER BY p.date DESC, p.id DESC)
        )
        SELECT id, account, folder, uid, date, from_name, from_addr, recipients, subject, all_seen, any_flagged, answered, any_att, snippet, role, thread, title, message_id, list_id, encrypted
        FROM g WHERE rn = 1",
    );
    if let Some((date, id)) = before {
        sql.push_str(" AND (date < ? OR (date = ? AND id < ?))");
        args.extend([date.into(), date.into(), id.into()]);
    }
    sql.push_str(" ORDER BY date DESC, id DESC LIMIT ?");
    args.push(i64::from(limit).into());
    let mut st = db.prepare(&sql)?;
    let found = st.query_map(rusqlite::params_from_iter(args), |r| {
        let name: String = r.get(5)?;
        let addr: String = r.get(6)?;
        let recipients: String = r.get(7)?;
        let who = if to && !recipients.is_empty() {
            recipients
        } else if from && !name.is_empty() {
            name
        } else {
            addr
        };
        let row = Row {
            id: r.get(0)?,
            account: r.get(1)?,
            folder: r.get(2)?,
            uid: r.get(3)?,
            date: r.get(4)?,
            who,
            subject: r.get(8)?,
            flags: Flags { seen: r.get(9)?, flagged: r.get(10)?, answered: r.get(11)? },
            attachments: r.get(12)?,
            snippet: r.get(13)?,
            count: 1,
            role: r.get(14)?,
            place: r.get(16)?,
            message_id: r.get(17)?,
            list: r.get(18)?,
            encrypted: r.get(19)?,
        };
        Ok((row, r.get::<_, String>(14)?, r.get::<_, i64>(15)?))
    })?;
    let mut out = Vec::new();
    for item in found {
        let (mut row, role, thread) = item?;
        if by_thread {
            row.count = thread_size(db, thread, &role)?;
        }
        out.push(row);
    }
    Ok(out)
}

/// Сколько писем покажет цепочка, открытая из папки с таким назначением: из «Корзины» и «Спама» — только
/// письма оттуда, из других мест — все, кроме них. Одно письмо в нескольких папках считается один раз.
fn thread_size(db: &Connection, thread: i64, role: &str) -> Result<u32> {
    db.prepare_cached(&format!(
        "SELECT COUNT(DISTINCT COALESCE(m.message_id, 'id:' || m.id)) FROM mail_message m JOIN mail_folder f ON f.account = m.account AND f.name = m.folder
         WHERE m.thread = ?1 AND m.hidden = 0 AND {}",
        thread_scope(role)
    ))?
    .query_row([thread], |r| r.get(0))
}

/// Какие папки входят в цепочку, открытую из папки с таким назначением: условие на `f.role`.
fn thread_scope(role: &str) -> &'static str {
    match role {
        "trash" => "f.role = 'trash'",
        "junk" => "f.role = 'junk'",
        _ => "f.role NOT IN ('trash', 'junk')",
    }
}

/// Письмо цепочки — для экрана цепочки.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ThreadItem {
    pub id: i64,
    pub account: String,
    pub role: String,
    pub date: i64,
    pub from_name: String,
    pub from_addr: String,
    pub recipients: String,
    pub subject: String,
    pub flags: Flags,
    pub attachments: bool,
    pub snippet: String,
}

/// Письма цепочки, в которой письмо `id`, от первого к последнему (правила — как у [`thread_size`]).
/// Одно письмо в нескольких папках — один раз: то, что открыли, а иначе — не из «Вся почта».
pub fn thread(db: &Connection, id: i64) -> Result<Vec<ThreadItem>> {
    let Some((thread, role)) = db
        .query_row(
            "SELECT COALESCE(m.thread, m.id), f.role FROM mail_message m JOIN mail_folder f ON f.account = m.account AND f.name = m.folder WHERE m.id = ?1",
            [id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    else {
        return Ok(Vec::new());
    };
    let cond = thread_scope(&role);
    let mut st = db.prepare(&format!(
        "SELECT m.id, m.account, f.role, m.date, m.from_name, m.from_addr, m.recipients, m.subject, m.seen, m.flagged, m.answered,
                m.attachments, m.snippet, COALESCE(m.message_id, 'id:' || m.id)
         FROM mail_message m JOIN mail_folder f ON f.account = m.account AND f.name = m.folder
         WHERE ((m.thread = ?1 AND {cond}) OR m.id = ?2) AND m.hidden = 0
         ORDER BY m.date, m.id"
    ))?;
    let rows = st.query_map(params![thread, id], |r| {
        Ok((
            ThreadItem {
                id: r.get(0)?,
                account: r.get(1)?,
                role: r.get(2)?,
                date: r.get(3)?,
                from_name: r.get(4)?,
                from_addr: r.get(5)?,
                recipients: r.get(6)?,
                subject: r.get(7)?,
                flags: Flags { seen: r.get(8)?, flagged: r.get(9)?, answered: r.get(10)? },
                attachments: r.get(11)?,
                snippet: r.get(12)?,
            },
            r.get::<_, String>(13)?,
        ))
    })?;
    let mut out: Vec<(ThreadItem, String)> = Vec::new();
    for row in rows {
        let (item, key) = row?;
        match out.iter_mut().find(|(_, k)| *k == key) {
            // Та же копия письма в другой папке: оставить открытую, иначе — не из «Вся почта» и «Архива».
            Some((kept, _)) => {
                let rank = |i: &ThreadItem| if i.id == id { 0 } else if i.role == "all" || i.role == "archive" { 2 } else { 1 };
                if rank(&item) < rank(kept) {
                    *kept = item;
                }
            }
            None => out.push((item, key)),
        }
    }
    Ok(out.into_iter().map(|(i, _)| i).collect())
}

/// Номера писем в базе по номерам на сервере — для найденного поиском на сервере.
pub fn ids_by_uids(db: &Connection, account: &str, folder: &str, uids: &[u32]) -> Result<Vec<i64>> {
    let mut st = db.prepare_cached("SELECT id FROM mail_message WHERE account = ?1 AND folder = ?2 AND uid = ?3 AND hidden = 0")?;
    let mut out = Vec::new();
    for uid in uids {
        if let Some(id) = st.query_row(params![account, folder, uid], |r| r.get(0)).optional()? {
            out.push(id);
        }
    }
    Ok(out)
}

/// Папки ящика для поиска на сервере: с назначением, одна по имени или все (кроме «Спама» и «Корзины»).
pub fn search_folders(db: &Connection, account: &str, place: &Place, everywhere: bool) -> Result<Vec<String>> {
    let names: Vec<String> = match place {
        _ if everywhere => db
            .prepare_cached("SELECT name FROM mail_folder WHERE account = ?1 AND selectable = 1 AND role NOT IN ('junk', 'trash') ORDER BY name")?
            .query_map([account], |r| r.get(0))?
            .collect::<Result<_>>()?,
        Place::Role(role) => folder_with_role(db, account, *role)?.into_iter().collect(),
        Place::Folder { account: a, name } if a == account => vec![name.clone()],
        _ => Vec::new(),
    };
    Ok(names)
}

/// Своя папка ящика для экрана «Папки»: имя на сервере и для экрана, сколько писем и непрочитанных.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoxFolder {
    pub account: String,
    pub name: String,
    pub title: String,
    pub role: String,
    pub total: u32,
    pub unread: u32,
    /// Скрыта по желанию: в меню её нет, пока не попросят показать скрытые.
    pub hidden: bool,
}

/// Условие «письмо в этом месте» для запросов: общая папка всех ящиков, папка ящика или номера писем.
fn place_sql(place: &Place) -> (String, Vec<rusqlite::types::Value>) {
    match place {
        Place::Role(role) => ("f.role = ?".into(), vec![role_code(*role).to_string().into()]),
        Place::Folder { account, name } => ("m.account = ? AND m.folder = ?".into(), vec![account.clone().into(), name.clone().into()]),
        Place::Ids(ids) => (format!("m.id IN ({})", vec!["?"; ids.len().max(1)].join(", ")), if ids.is_empty() { vec![rusqlite::types::Value::Null] } else { ids.iter().map(|i| (*i).into()).collect() }),
    }
}

/// Письма строки списка: в списке папки строка — вся цепочка (в этом же месте), действие с ней — со всеми
/// её письмами.
pub fn row_ids(db: &Connection, place: &Place, id: i64) -> Result<Vec<i64>> {
    let (cond, mut args) = place_sql(place);
    args.push(id.into());
    args.push(id.into());
    let sql = format!(
        "SELECT m.id FROM mail_message m JOIN mail_folder f ON f.account = m.account AND f.name = m.folder
         WHERE m.hidden = 0 AND (({cond}) AND COALESCE(m.thread, m.id) = (SELECT COALESCE(thread, id) FROM mail_message WHERE id = ?) OR m.id = ?)"
    );
    let mut st = db.prepare(&sql)?;
    let rows = st.query_map(rusqlite::params_from_iter(args), |r| r.get(0))?;
    rows.collect()
}

/// Непрочитанные письма места — «Отметить все прочитанными». `lists` — как у списка: только рассылки,
/// без них или все; `account` — только этого ящика.
pub fn unread_ids(db: &Connection, place: &Place, lists: Option<bool>, account: Option<&str>) -> Result<Vec<i64>> {
    let (cond, mut args) = place_sql(place);
    let lists = match lists {
        Some(true) => " AND m.list_id IS NOT NULL",
        Some(false) => " AND m.list_id IS NULL",
        None => "",
    };
    let one = if let Some(a) = account {
        args.push(a.to_string().into());
        " AND m.account = ?"
    } else {
        ""
    };
    let sql = format!("SELECT m.id FROM mail_message m JOIN mail_folder f ON f.account = m.account AND f.name = m.folder WHERE m.hidden = 0 AND m.seen = 0 AND {cond}{lists}{one}");
    let mut st = db.prepare(&sql)?;
    let rows = st.query_map(rusqlite::params_from_iter(args), |r| r.get(0))?;
    rows.collect()
}

/// Папки ящика, в которые можно перенести письмо: все, кроме «Черновиков».
pub fn move_targets(db: &Connection, account: &str) -> Result<Vec<(String, String, String)>> {
    // «Помеченные» Gmail — не папка, а звёздочка: её ставит «Важное». «Вся почта» Gmail остаётся — перенос туда и есть архив.
    // Скрытые по желанию папки в «В папку…» тоже не предлагаются.
    let mut st = db.prepare("SELECT name, title, role FROM mail_folder WHERE account = ?1 AND selectable = 1 AND hidden = 0 AND role NOT IN ('drafts', 'flagged') ORDER BY role = 'other', title COLLATE NOCASE")?;
    let rows = st.query_map([account], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    rows.collect()
}

/// Свои папки ящиков — всё, кроме общих («Входящие», «Отправленные», «Черновики», «Спам», «Корзина»).
pub fn box_folders(db: &Connection) -> Result<Vec<BoxFolder>> {
    let mut st = db.prepare(
        "SELECT f.account, f.name, f.title, f.role, COUNT(m.id), COALESCE(SUM(m.seen = 0), 0), f.hidden
         FROM mail_folder f LEFT JOIN mail_message m ON m.account = f.account AND m.folder = f.name AND m.hidden = 0
         WHERE f.selectable = 1 AND f.role NOT IN ('inbox', 'sent', 'drafts', 'junk', 'trash')
         GROUP BY f.account, f.name ORDER BY f.account, f.title COLLATE NOCASE",
    )?;
    let rows = st.query_map([], |r| Ok(BoxFolder { account: r.get(0)?, name: r.get(1)?, title: r.get(2)?, role: r.get(3)?, total: r.get(4)?, unread: r.get(5)?, hidden: r.get(6)? }))?;
    rows.collect()
}

/// Скрыть свою папку ящика из списков папок или вернуть её. Настройка устройства: на сервере ничего не меняется,
/// письма папки загружаются и ищутся как прежде. Папку удалили на сервере — отметка уходит вместе с ней.
/// Возвращает, нашлась ли папка.
pub fn hide_folder(db: &Connection, account: &str, name: &str, hidden: bool) -> Result<bool> {
    Ok(db.execute("UPDATE mail_folder SET hidden = ?3 WHERE account = ?1 AND name = ?2", params![account, name, hidden])? > 0)
}

/// Новое письмо для уведомления.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fresh {
    pub id: i64,
    pub who: String,
    pub subject: String,
    pub date: i64,
}

/// Непрочитанные письма «Входящих», пришедшие на сервер позже `after` (секунды Unix), новые первыми, и сколько
/// их всего. `muted` — ящики, о письмах которых не уведомлять (настройка ящика).
pub fn fresh_inbox(db: &Connection, after: i64, limit: u32, lists: bool, muted: &[String]) -> Result<(Vec<Fresh>, u32)> {
    let mut cond = String::from(
        "FROM mail_message m JOIN mail_folder f ON f.account = m.account AND f.name = m.folder
         WHERE f.role = 'inbox' AND m.seen = 0 AND m.hidden = 0 AND m.date > ?",
    );
    let mut args: Vec<rusqlite::types::Value> = vec![after.into()];
    if !lists {
        cond.push_str(" AND m.list_id IS NULL");
    }
    if !muted.is_empty() {
        cond.push_str(&format!(" AND m.account NOT IN ({})", vec!["?"; muted.len()].join(", ")));
        args.extend(muted.iter().map(|a| rusqlite::types::Value::from(a.clone())));
    }
    let total: u32 = db.query_row(&format!("SELECT COUNT(DISTINCT COALESCE(m.message_id, 'id:' || m.id)) {cond}"), rusqlite::params_from_iter(args.iter()), |r| r.get(0))?;
    let mut st = db.prepare(&format!("SELECT m.id, CASE WHEN m.from_name <> '' THEN m.from_name ELSE m.from_addr END, m.subject, m.date {cond} ORDER BY m.date DESC LIMIT ?"))?;
    args.push(i64::from(limit).into());
    let rows = st.query_map(rusqlite::params_from_iter(args), |r| Ok(Fresh { id: r.get(0)?, who: r.get(1)?, subject: r.get(2)?, date: r.get(3)? }))?;
    Ok((rows.collect::<Result<_>>()?, total))
}

/// Сколько непрочитанных в общих папках — для меню.
pub fn unread(db: &Connection, lists_apart: bool) -> Result<Vec<(String, u32)>> {
    unread_of(db, lists_apart, None)
}

/// То же у одного ящика (`account` — номер ящика) или у всех.
pub fn unread_of(db: &Connection, lists_apart: bool, account: Option<&str>) -> Result<Vec<(String, u32)>> {
    let mut st = db.prepare(
        "SELECT f.role, COUNT(*), SUM(m.list_id IS NOT NULL) FROM mail_message m JOIN mail_folder f ON f.account = m.account AND f.name = m.folder
         WHERE m.seen = 0 AND m.hidden = 0 AND (?1 IS NULL OR m.account = ?1) GROUP BY f.role",
    )?;
    let rows = st.query_map([account], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?, r.get::<_, u32>(2)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (role, all, lists) = row?;
        // Рассылки отдельно: у «Входящих» — только личные, рассылки — своим счётом.
        if role == "inbox" && lists_apart {
            out.push(("newsletters".to_string(), lists));
            out.push((role, all - lists));
        } else {
            out.push((role, all));
        }
    }
    Ok(out)
}

/// Ящик отключили: его папки и письма на устройстве больше не нужны.
pub fn forget_account(db: &mut Connection, account: &str) -> Result<()> {
    let tx = db.transaction()?;
    tx.execute("DELETE FROM mail_fts WHERE rowid IN (SELECT id FROM mail_message WHERE account = ?1)", [account])?;
    tx.execute("DELETE FROM mail_body WHERE id IN (SELECT id FROM mail_message WHERE account = ?1)", [account])?;
    tx.execute("DELETE FROM mail_message WHERE account = ?1", [account])?;
    tx.execute("DELETE FROM mail_folder WHERE account = ?1", [account])?;
    tx.execute("DELETE FROM mail_job WHERE account = ?1", [account])?;
    prune_threads(&tx)?;
    tx.commit()
}

/// Ящики, у которых на устройстве есть письма или папки.
pub fn accounts(db: &Connection) -> Result<Vec<String>> {
    db.prepare("SELECT DISTINCT account FROM mail_folder")?.query_map([], |r| r.get(0))?.collect()
}

/// Письмо в базе: где оно на сервере и что о нём известно из заголовка.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub id: i64,
    pub account: String,
    pub folder: String,
    pub role: Role,
    pub uid: u32,
    pub date: i64,
    pub subject: String,
    pub flags: Flags,
    pub message_id: Option<String>,
    /// Рассылка: имя, как отписаться, одним ли запросом.
    pub list: Option<String>,
    pub unsubscribe: Option<String>,
    pub one_click: bool,
    /// Письмо зашифровано.
    pub encrypted: bool,
}

pub fn stored(db: &Connection, id: i64) -> Result<Option<Stored>> {
    db.query_row(
        "SELECT m.id, m.account, m.folder, f.role, m.uid, m.date, m.subject, m.seen, m.flagged, m.answered, m.message_id, m.list_id, m.unsub, m.one_click, m.encrypted
         FROM mail_message m JOIN mail_folder f ON f.account = m.account AND f.name = m.folder WHERE m.id = ?1",
        [id],
        |r| {
            let role: String = r.get(3)?;
            Ok(Stored {
                id: r.get(0)?,
                account: r.get(1)?,
                folder: r.get(2)?,
                role: role_from_code(&role).unwrap_or(Role::Other),
                uid: r.get(4)?,
                date: r.get(5)?,
                subject: r.get(6)?,
                flags: Flags { seen: r.get(7)?, flagged: r.get(8)?, answered: r.get(9)? },
                message_id: r.get(10)?,
                list: r.get(11)?,
                unsubscribe: r.get(12)?,
                one_click: r.get(13)?,
                encrypted: r.get(14)?,
            })
        },
    )
    .optional()
}

/// Папка ящика по названию для экрана («Отложенные»), если она есть.
pub fn folder_titled(db: &Connection, account: &str, title: &str) -> Result<Option<String>> {
    db.query_row("SELECT name FROM mail_folder WHERE account = ?1 AND title = ?2 AND selectable = 1 LIMIT 1", params![account, title], |r| r.get(0)).optional()
}

/// Папка ящика с таким назначением («Черновики», «Отправленные»), если она есть.
pub fn folder_with_role(db: &Connection, account: &str, role: Role) -> Result<Option<String>> {
    db.query_row("SELECT name FROM mail_folder WHERE account = ?1 AND role = ?2 AND selectable = 1 ORDER BY name LIMIT 1", params![account, role_code(role)], |r| r.get(0))
        .optional()
}

/// Отправленное письмо для подсказок слов: тема, начало текста и письмо целиком, если оно загружено.
pub type SentText = (String, String, Option<Vec<u8>>);

/// Отправленное человеком — для подсказок слов при наборе (зашифрованные — только тема). Последние `limit` писем,
/// новые первыми.
pub fn sent_texts(db: &Connection, limit: u32) -> Result<Vec<SentText>> {
    let mut st = db.prepare(
        "SELECT m.subject, CASE WHEN m.encrypted = 1 THEN '' ELSE m.snippet END, CASE WHEN m.encrypted = 1 THEN NULL ELSE b.raw END
         FROM mail_message m JOIN mail_folder f ON f.account = m.account AND f.name = m.folder LEFT JOIN mail_body b ON b.id = m.id
         WHERE f.role = 'sent' AND m.hidden = 0 ORDER BY m.date DESC LIMIT ?1",
    )?;
    let rows = st.query_map([limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    rows.collect()
}

/// Письмо целиком, если уже загружено — это или его копия в другой папке (тот же Message-ID).
pub fn body(db: &Connection, id: i64) -> Result<Option<Vec<u8>>> {
    if let Some(raw) = db.query_row("SELECT raw FROM mail_body WHERE id = ?1", [id], |r| r.get(0)).optional()? {
        return Ok(Some(raw));
    }
    db.query_row(
        "SELECT b.raw FROM mail_message m JOIN mail_message o ON o.message_id = m.message_id AND o.id <> m.id
         JOIN mail_body b ON b.id = o.id WHERE m.id = ?1 AND m.message_id IS NOT NULL LIMIT 1",
        [id],
        |r| r.get(0),
    )
    .optional()
}

/// Сохранить письмо целиком; его текст добавляется в указатель поиска, начало текста — в список.
pub fn save_body(db: &mut Connection, id: i64, raw: &[u8], text: &str) -> Result<()> {
    save_body_with(db, id, raw, &Indexed { text: text.to_string(), ..Default::default() })
}

/// Что взять из письма целиком для списка и поиска.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Indexed {
    pub text: String,
    /// Письмо зашифровано.
    pub encrypted: bool,
    /// Расшифровано: настоящая тема (снаружи у письма «...») и есть ли вложения внутри.
    pub subject: Option<String>,
    pub attachments: Option<bool>,
}

/// Письмо целиком: текст — в поиск и начало текста; у зашифрованного — ещё тема, вложения и отметка.
pub fn save_body_with(db: &mut Connection, id: i64, raw: &[u8], ix: &Indexed) -> Result<()> {
    let text = ix.text.as_str();
    let tx = db.transaction()?;
    tx.execute("INSERT OR REPLACE INTO mail_body (id, raw) VALUES (?1, ?2)", params![id, raw])?;
    if ix.encrypted {
        tx.execute("UPDATE mail_message SET encrypted = 1 WHERE id = ?1", [id])?;
    }
    if let Some(subject) = ix.subject.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        tx.execute("UPDATE mail_message SET subject = ?2 WHERE id = ?1", params![id, subject])?;
    }
    if let Some(att) = ix.attachments {
        tx.execute("UPDATE mail_message SET attachments = ?2 WHERE id = ?1", params![id, att])?;
    }
    tx.execute("UPDATE mail_message SET snippet = ?2, body_at = CAST(strftime('%s', 'now') AS INTEGER) WHERE id = ?1", params![id, snippet_of(text)])?;
    let head: Option<String> = tx
        .query_row(
            "SELECT subject || ' ' || from_name || ' ' || from_addr || ' ' || recipients || ' ' || recipient_addrs FROM mail_message WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(head) = head {
        tx.execute("INSERT OR REPLACE INTO mail_fts (rowid, terms) VALUES (?1, ?2)", params![id, index_text(&format!("{head} {text}"))])?;
    }
    tx.commit()
}

/// Зашифрованные письма, загруженные целиком, — расшифровать заново, когда появился свой ключ.
pub fn encrypted_bodies(db: &Connection) -> Result<Vec<(i64, Vec<u8>)>> {
    let mut st = db.prepare("SELECT m.id, b.raw FROM mail_message m JOIN mail_body b ON b.id = m.id WHERE m.encrypted = 1")?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}

/// Начало текста для списка и свёрнутых писем цепочки: в одну строку, без цитат, строки «…пишет:» и подписи.
fn snippet_of(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines().map(str::trim) {
        if line == "--" || out.chars().count() >= 200 {
            break;
        }
        if line.is_empty() || line.starts_with('>') || line.ends_with("пишет:") || line.ends_with("wrote:") {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&line.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    out.chars().take(200).collect()
}

/// Отметки письма на устройстве — после того как их поменяли на сервере.
pub fn set_message_flags(db: &Connection, id: i64, flags: Flags) -> Result<()> {
    db.execute("UPDATE mail_message SET seen = ?2, flagged = ?3, answered = ?4 WHERE id = ?1", params![id, flags.seen, flags.flagged, flags.answered])?;
    Ok(())
}

/// Письмо убрали с сервера (удалили, перенесли): на устройстве его тоже больше нет.
pub fn forget_message(db: &mut Connection, id: i64) -> Result<()> {
    let tx = db.transaction()?;
    tx.execute("DELETE FROM mail_fts WHERE rowid = ?1", [id])?;
    tx.execute("DELETE FROM mail_body WHERE id = ?1", [id])?;
    tx.execute("DELETE FROM mail_message WHERE id = ?1", [id])?;
    tx.commit()
}

/// Скрыть письмо, пока его удаление ждёт в очереди, или вернуть, если сервер отказал.
pub fn hide(db: &Connection, id: i64, hidden: bool) -> Result<()> {
    db.execute("UPDATE mail_message SET hidden = ?2 WHERE id = ?1", params![id, hidden])?;
    Ok(())
}

/// Письмо для загрузки заранее: номер в базе, папка, номер на сервере, размер.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub id: i64,
    pub folder: String,
    pub uid: u32,
    pub size: u32,
}

/// Какие письма ящика загрузить целиком заранее: новее `since` (без него — все), не больше `max_size`, новые
/// первыми. Без «Спама», «Корзины» и «Вся почта» (у Gmail там копии) и без писем, чья копия уже загружена.
pub fn wanted_bodies(db: &Connection, account: &str, since: Option<i64>, max_size: u32, limit: u32) -> Result<Vec<Wanted>> {
    let mut st = db.prepare_cached(
        "SELECT m.id, m.folder, m.uid, m.size FROM mail_message m JOIN mail_folder f ON f.account = m.account AND f.name = m.folder
         WHERE m.account = ?1 AND m.hidden = 0 AND f.selectable = 1 AND f.role NOT IN ('junk', 'trash', 'all')
           AND m.date >= ?2 AND m.size <= ?3
           AND NOT EXISTS (SELECT 1 FROM mail_body b WHERE b.id = m.id)
           AND (m.message_id IS NULL OR NOT EXISTS (
               SELECT 1 FROM mail_message o JOIN mail_body ob ON ob.id = o.id WHERE o.message_id = m.message_id))
         ORDER BY m.date DESC, m.id DESC LIMIT ?4",
    )?;
    let rows = st.query_map(params![account, since.unwrap_or(i64::MIN), max_size, limit], |r| Ok(Wanted { id: r.get(0)?, folder: r.get(1)?, uid: r.get(2)?, size: r.get(3)? }))?;
    rows.collect()
}

/// Письма целиком, которые больше не нужно хранить: старше `since`, не «важные» и открытые до `opened_before`.
/// Заголовки и слова для поиска остаются — письмо находится и откроется, загрузившись снова.
pub fn prune_bodies(db: &Connection, since: i64, opened_before: i64) -> Result<usize> {
    db.execute(
        "DELETE FROM mail_body WHERE id IN (
            SELECT m.id FROM mail_message m WHERE m.date < ?1 AND m.flagged = 0 AND COALESCE(m.body_at, 0) < ?2)",
        params![since, opened_before],
    )
}

/// Сколько места занимает почта на устройстве.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Usage {
    /// Писем (заголовков) в базе.
    pub letters: u64,
    /// Из них целиком.
    pub bodies: u64,
    /// Сколько байт занимают письма целиком.
    pub body_bytes: u64,
    /// Размер всей базы (с записями kit и указателем поиска).
    pub db_bytes: u64,
}

pub fn usage(db: &Connection) -> Result<Usage> {
    let (letters, bodies, body_bytes) = db.query_row(
        "SELECT (SELECT COUNT(*) FROM mail_message), (SELECT COUNT(*) FROM mail_body), (SELECT COALESCE(SUM(length(raw)), 0) FROM mail_body)",
        [],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
    )?;
    let pages: i64 = db.query_row("PRAGMA page_count", [], |r| number(r.get_ref(0)?))?;
    // У зашифрованной базы SQLCipher отвечает на `page_size` своим `cipher_page_size` — текстом.
    let page: i64 = db.query_row("PRAGMA page_size", [], |r| number(r.get_ref(0)?))?;
    Ok(Usage { letters: letters as u64, bodies: bodies as u64, body_bytes: body_bytes as u64, db_bytes: (pages.max(0) * page.max(0)) as u64 })
}

/// Число из ответа PRAGMA: целым или текстом.
fn number(v: rusqlite::types::ValueRef<'_>) -> rusqlite::Result<i64> {
    use rusqlite::types::{FromSqlError, ValueRef};
    match v {
        ValueRef::Integer(n) => Ok(n),
        ValueRef::Text(t) => std::str::from_utf8(t).ok().and_then(|s| s.trim().parse().ok()).ok_or_else(|| FromSqlError::InvalidType.into()),
        _ => Err(FromSqlError::InvalidType.into()),
    }
}

/// Подсказка адреса: имя и адрес.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Contact {
    pub name: String,
    pub addr: String,
}

/// Подсказки «Кому» — только из переписки: кто писал вам и кому писали вы. Чаще встречавшиеся — выше.
pub fn contacts(db: &Connection, prefix: &str, limit: u32) -> Result<Vec<Contact>> {
    let p = prefix.trim().to_lowercase();
    if p.is_empty() {
        return Ok(Vec::new());
    }
    let mut counts: std::collections::HashMap<String, (String, u32, i64)> = std::collections::HashMap::new();
    let mut add = |name: &str, addr: &str, date: i64| {
        let addr = addr.trim();
        if !addr.contains('@') {
            return;
        }
        let key = addr.to_lowercase();
        let e = counts.entry(key).or_insert((String::new(), 0, 0));
        if e.0.is_empty() && !name.trim().is_empty() {
            e.0 = name.trim().to_string();
        }
        e.1 += 1;
        e.2 = e.2.max(date);
    };
    let mut st = db.prepare("SELECT from_name, from_addr, date FROM mail_message")?;
    for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))? {
        let (name, addr, date) = row?;
        add(&name, &addr, date);
    }
    let mut st = db.prepare("SELECT m.recipient_addrs, m.date FROM mail_message m JOIN mail_folder f ON f.account = m.account AND f.name = m.folder WHERE f.role = 'sent'")?;
    for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
        let (addrs, date) = row?;
        for a in addrs.split_whitespace() {
            add("", a, date);
        }
    }
    let mut out: Vec<(String, (String, u32, i64))> = counts.into_iter().filter(|(addr, (name, _, _))| addr.contains(&p) || name.to_lowercase().contains(&p)).collect();
    out.sort_by(|a, b| b.1 .1.cmp(&a.1 .1).then(b.1 .2.cmp(&a.1 .2)));
    Ok(out.into_iter().take(limit as usize).map(|(addr, (name, _, _))| Contact { name, addr }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Размер зашифрованной базы: SQLCipher отвечает на `PRAGMA page_size` текстом (`cipher_page_size`).
    #[test]
    fn usage_of_an_encrypted_base() {
        let dir = std::env::temp_dir().join(format!("yashik-usage-{}", crate::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let st = crate::open(&dir.join("yashik.db"), &[7u8; 32], "aaaa").unwrap();
        let u = usage(st.conn()).unwrap();
        assert_eq!((u.letters, u.bodies, u.body_bytes), (0, 0, 0));
        assert!(u.db_bytes >= 4096, "{}", u.db_bytes);
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        migrate(&db).unwrap();
        db
    }

    fn folder(name: &str, role: Role) -> Folder {
        Folder { name: name.into(), title: name.into(), role, selectable: true }
    }

    fn header(uid: u32, date: i64, subject: &str, from: &str) -> Header {
        Header { uid, date, subject: subject.into(), from_name: from.into(), from_addr: "x@example.com".into(), ..Default::default() }
    }

    #[test]
    fn unified_folders_newest_first_and_paging() {
        let mut db = db();
        save_folders(&mut db, "a@ya.ru", &[folder("INBOX", Role::Inbox), folder("Sent", Role::Sent)]).unwrap();
        save_folders(&mut db, "b@gmail.com", &[folder("INBOX", Role::Inbox)]).unwrap();
        save_messages(&mut db, "a@ya.ru", "INBOX", &[header(1, 100, "Отчёт за ноябрь", "Щукин"), header(2, 300, "Привет", "Юлия")]).unwrap();
        save_messages(&mut db, "b@gmail.com", "INBOX", &[header(7, 200, "Invoice", "Shop")]).unwrap();
        let page = list(&db, &Place::Role(Role::Inbox), "", None, 2).unwrap();
        assert_eq!(page.rows.iter().map(|r| r.subject.as_str()).collect::<Vec<_>>(), ["Привет", "Invoice"]);
        let last = page.rows.last().unwrap();
        let next = list(&db, &Place::Role(Role::Inbox), "", Some((last.date, last.id)), 2).unwrap();
        assert_eq!(next.rows.iter().map(|r| r.subject.as_str()).collect::<Vec<_>>(), ["Отчёт за ноябрь"]);
        assert!(list(&db, &Place::Role(Role::Sent), "", None, 10).unwrap().rows.is_empty());
    }

    #[test]
    fn search_forms_translit_and_layout() {
        let mut db = db();
        save_folders(&mut db, "a@ya.ru", &[folder("INBOX", Role::Inbox)]).unwrap();
        save_messages(&mut db, "a@ya.ru", "INBOX", &[header(1, 100, "Отчёт за ноябрь", "Щукин"), header(2, 300, "Привет", "Юлия")]).unwrap();
        let inbox = Place::Role(Role::Inbox);
        let subjects = |q: &str| list(&db, &inbox, q, None, 10).unwrap();
        assert_eq!(subjects("отчёты").rows.len(), 1);
        assert_eq!(subjects("otchet").rows[0].subject, "Отчёт за ноябрь");
        assert_eq!(subjects("Shchukin").rows.len(), 1);
        let p = subjects("ghbdtn");
        assert_eq!((p.rows.len(), p.switched.as_deref()), (1, Some("привет")));
        assert!(subjects("счёт").rows.is_empty());
    }

    #[test]
    fn flags_removals_and_new_uidvalidity() {
        let mut db = db();
        save_folders(&mut db, "a", &[folder("INBOX", Role::Inbox)]).unwrap();
        save_messages(&mut db, "a", "INBOX", &[header(1, 1, "один", "x"), header(2, 2, "два", "y")]).unwrap();
        set_flags(&mut db, "a", "INBOX", &[(1, Flags { seen: true, ..Default::default() })]).unwrap();
        assert_eq!(unread(&db, false).unwrap(), [("inbox".to_string(), 1)]);
        assert_eq!(unread(&db, true).unwrap(), [("newsletters".to_string(), 0), ("inbox".to_string(), 1)]);
        remove(&mut db, "a", "INBOX", &[2]).unwrap();
        assert_eq!(known(&db, "a", "INBOX").unwrap().len(), 1);
        assert!(list(&db, &Place::Role(Role::Inbox), "два", None, 10).unwrap().rows.is_empty());
        reset_folder(&mut db, "a", "INBOX", 77).unwrap();
        assert_eq!(uidvalidity(&db, "a", "INBOX").unwrap(), Some(77));
        assert!(known(&db, "a", "INBOX").unwrap().is_empty());
        // Папки больше нет на сервере — уходит с письмами.
        save_messages(&mut db, "a", "INBOX", &[header(5, 5, "пять", "z")]).unwrap();
        save_folders(&mut db, "a", &[]).unwrap();
        assert_eq!(db.query_row("SELECT COUNT(*) FROM mail_fts", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        forget_account(&mut db, "a").unwrap();
        assert!(accounts(&db).unwrap().is_empty());
    }

    fn letter(uid: u32, date: i64, subject: &str, id: &str, refs: &[&str]) -> Header {
        Header {
            uid,
            date,
            subject: subject.into(),
            from_name: "Щукин".into(),
            from_addr: "x@example.com".into(),
            message_id: Some(id.into()),
            in_reply_to: refs.last().map(|r| r.to_string()),
            references: refs.iter().map(|r| r.to_string()).collect(),
            ..Default::default()
        }
    }

    fn subjects(page: &Page) -> Vec<(&str, u32)> {
        page.rows.iter().map(|r| (r.subject.as_str(), r.count)).collect()
    }

    #[test]
    fn threads_join_both_ways_and_merge() {
        let mut db = db();
        save_folders(&mut db, "a", &[folder("INBOX", Role::Inbox), folder("Sent", Role::Sent)]).unwrap();
        save_messages(&mut db, "a", "INBOX", &[letter(1, 100, "Отчёт", "m1", &[])]).unwrap();
        save_messages(&mut db, "a", "Sent", &[letter(1, 200, "Re: Отчёт", "m2", &["m1"])]).unwrap();
        save_messages(&mut db, "a", "INBOX", &[letter(2, 300, "Re: Отчёт", "m3", &["m1", "m2"])]).unwrap();
        // Ответ пришёл раньше письма, на которое отвечает: цепочка соберётся, когда придёт и оно.
        save_messages(&mut db, "a", "INBOX", &[letter(3, 500, "Re: План", "p2", &["p1"])]).unwrap();
        save_messages(&mut db, "a", "INBOX", &[letter(4, 400, "План", "p1", &[])]).unwrap();
        save_messages(&mut db, "a", "INBOX", &[letter(5, 50, "Другое", "o1", &[])]).unwrap();
        let inbox = list(&db, &Place::Role(Role::Inbox), "", None, 10).unwrap();
        assert_eq!(subjects(&inbox), [("Re: План", 2), ("Re: Отчёт", 3), ("Другое", 1)]);
        // Письмо из «Отправленных» — в той же цепочке и там.
        let sent = list(&db, &Place::Role(Role::Sent), "", None, 10).unwrap();
        assert_eq!(subjects(&sent), [("Re: Отчёт", 3)]);
        let t = thread(&db, inbox.rows[1].id).unwrap();
        assert_eq!(t.iter().map(|i| (i.date, i.role.as_str())).collect::<Vec<_>>(), [(100, "inbox"), (200, "sent"), (300, "inbox")]);
        // Две ветки, которые связал третье письмо, — одна цепочка.
        save_messages(&mut db, "a", "INBOX", &[letter(6, 600, "Сводка", "s1", &["m3", "p2"])]).unwrap();
        let inbox = list(&db, &Place::Role(Role::Inbox), "", None, 10).unwrap();
        assert_eq!(subjects(&inbox), [("Сводка", 6), ("Другое", 1)]);
        // Цепочки без писем на устройстве — забываются.
        remove(&mut db, "a", "INBOX", &[5]).unwrap();
        assert_eq!(prune_threads(&db).unwrap(), 1);
    }

    #[test]
    fn threads_skip_bins_and_copies_and_page_by_latest() {
        let mut db = db();
        save_folders(&mut db, "a", &[folder("INBOX", Role::Inbox), folder("Trash", Role::Trash), folder("All", Role::All)]).unwrap();
        save_messages(&mut db, "a", "INBOX", &[letter(1, 100, "Отчёт", "m1", &[]), letter(2, 300, "Re: Отчёт", "m2", &["m1"])]).unwrap();
        save_messages(&mut db, "a", "Trash", &[letter(1, 200, "Re: Отчёт", "m9", &["m1"])]).unwrap();
        // Та же копия письма во «Вся почта» (как у Gmail).
        save_messages(&mut db, "a", "All", &[letter(1, 100, "Отчёт", "m1", &[]), letter(2, 300, "Re: Отчёт", "m2", &["m1"])]).unwrap();
        let inbox = list(&db, &Place::Role(Role::Inbox), "", None, 10).unwrap();
        assert_eq!(subjects(&inbox), [("Re: Отчёт", 2)]);
        let t = thread(&db, inbox.rows[0].id).unwrap();
        assert_eq!(t.iter().map(|i| i.role.as_str()).collect::<Vec<_>>(), ["inbox", "inbox"]);
        // Из «Корзины» — только письма «Корзины».
        let trash = list(&db, &Place::Role(Role::Trash), "", None, 10).unwrap();
        assert_eq!(subjects(&trash), [("Re: Отчёт", 1)]);
        assert_eq!(thread(&db, trash.rows[0].id).unwrap().len(), 1);
        // Поиск — по письмам, копия во «Вся почта» — одной строкой.
        let found = list(&db, &Place::Role(Role::All), "отчёт", None, 10).unwrap();
        assert_eq!(found.rows.len(), 2);
        // Страницы — по последнему письму цепочки: цепочка не появляется на следующей странице ещё раз.
        save_messages(&mut db, "a", "INBOX", &[letter(3, 250, "Другое", "o1", &[])]).unwrap();
        let first = list(&db, &Place::Role(Role::Inbox), "", None, 1).unwrap();
        assert_eq!(subjects(&first), [("Re: Отчёт", 2)]);
        let last = first.rows.last().unwrap();
        let next = list(&db, &Place::Role(Role::Inbox), "", Some((last.date, last.id)), 10).unwrap();
        assert_eq!(subjects(&next), [("Другое", 1)]);
    }

    #[test]
    fn thread_row_is_unread_while_any_letter_is() {
        let mut db = db();
        save_folders(&mut db, "a", &[folder("INBOX", Role::Inbox)]).unwrap();
        let mut old = letter(1, 100, "Отчёт", "m1", &[]);
        old.flags.flagged = true;
        let mut new = letter(2, 200, "Re: Отчёт", "m2", &["m1"]);
        new.flags.seen = true;
        save_messages(&mut db, "a", "INBOX", &[old, new]).unwrap();
        let row = &list(&db, &Place::Role(Role::Inbox), "", None, 10).unwrap().rows[0];
        assert_eq!((row.flags.seen, row.flags.flagged), (false, true));
    }

    #[test]
    fn snippets_skip_quotes_and_signatures() {
        assert_eq!(snippet_of("Добрый день!\n\nОтчёт   во вложении.\n\n28.11.2026 21:06, Андрей пишет:\n> старое\n-- \nИван"), "Добрый день! Отчёт во вложении.");
        assert_eq!(snippet_of(&"слово ".repeat(100)).chars().count(), 200);
        let mut db = db();
        save_folders(&mut db, "a", &[folder("INBOX", Role::Inbox)]).unwrap();
        save_messages(&mut db, "a", "INBOX", &[header(1, 1, "Тема", "x")]).unwrap();
        let id = list(&db, &Place::Role(Role::Inbox), "", None, 1).unwrap().rows[0].id;
        save_body(&mut db, id, b"raw", "Привет! Как дела?").unwrap();
        assert_eq!(list(&db, &Place::Role(Role::Inbox), "", None, 1).unwrap().rows[0].snippet, "Привет! Как дела?");
    }

    #[test]
    fn letters_from_version_1_are_loaded_again() {
        let db = Connection::open_in_memory().unwrap();
        migrate(&db).unwrap();
        db.execute("DELETE FROM mail_meta", []).unwrap();
        db.execute("INSERT INTO mail_folder (account, name, title, role, uidvalidity) VALUES ('a', 'INBOX', 'INBOX', 'inbox', 7)", []).unwrap();
        db.execute("INSERT INTO mail_message (account, folder, uid) VALUES ('a', 'INBOX', 1)", []).unwrap();
        migrate(&db).unwrap();
        assert_eq!(db.query_row("SELECT COUNT(*) FROM mail_message", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(uidvalidity(&db, "a", "INBOX").unwrap(), None);
        // Дальше миграция ничего не стирает.
        db.execute("INSERT INTO mail_message (account, folder, uid) VALUES ('a', 'INBOX', 1)", []).unwrap();
        migrate(&db).unwrap();
        assert_eq!(db.query_row("SELECT COUNT(*) FROM mail_message", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    }

    #[test]
    fn filters_and_search_everywhere() {
        let mut db = db();
        save_folders(&mut db, "a", &[folder("INBOX", Role::Inbox), folder("Sent", Role::Sent), folder("Spam", Role::Junk)]).unwrap();
        let mut unread = header(1, 300, "Счёт за ноябрь", "Бухгалтерия");
        unread.attachments = true;
        let mut flagged = header(2, 200, "Счёт за октябрь", "Бухгалтерия");
        flagged.flags = Flags { seen: true, flagged: true, answered: false };
        save_messages(&mut db, "a", "INBOX", &[unread, flagged]).unwrap();
        save_messages(&mut db, "a", "Sent", &[Header { flags: Flags { seen: true, ..Default::default() }, ..header(1, 250, "Re: Счёт за ноябрь", "я") }]).unwrap();
        save_messages(&mut db, "a", "Spam", &[header(1, 400, "Счёт выигрыша", "Лотерея")]).unwrap();
        let inbox = Place::Role(Role::Inbox);
        let subjects = |q: &str, f: Filter| list_filtered(&db, &inbox, q, &f, None, 10).unwrap().rows.into_iter().map(|r| (r.subject, r.place)).collect::<Vec<_>>();
        let s = |a: &str| a.to_string();
        assert_eq!(subjects("счёт", Filter::default()).len(), 2);
        // Везде — и «Отправленные», но не «Спам»; у строки видно, из какой она папки.
        assert_eq!(subjects("счёт", Filter { everywhere: true, ..Default::default() }), [(s("Счёт за ноябрь"), s("INBOX")), (s("Re: Счёт за ноябрь"), s("Sent")), (s("Счёт за октябрь"), s("INBOX"))]);
        assert_eq!(subjects("", Filter { unread: true, ..Default::default() }), [(s("Счёт за ноябрь"), s("INBOX"))]);
        assert_eq!(subjects("", Filter { flagged: true, ..Default::default() }), [(s("Счёт за октябрь"), s("INBOX"))]);
        assert_eq!(subjects("счёт", Filter { attachments: true, ..Default::default() }), [(s("Счёт за ноябрь"), s("INBOX"))]);
        assert_eq!(subjects("", Filter { since: Some(250), ..Default::default() }), [(s("Счёт за ноябрь"), s("INBOX"))]);
        // Найденное на сервере — по номерам; пустой список — ничего.
        let ids: Vec<i64> = list(&db, &inbox, "", None, 10).unwrap().rows.iter().map(|r| r.id).collect();
        assert_eq!(list(&db, &Place::Ids(ids.clone()), "", None, 10).unwrap().rows.len(), 2);
        assert!(list(&db, &Place::Ids(Vec::new()), "", None, 10).unwrap().rows.is_empty());
        assert_eq!(ids_by_uids(&db, "a", "INBOX", &[2, 99]).unwrap().len(), 1);
        assert_eq!(search_folders(&db, "a", &inbox, false).unwrap(), ["INBOX"]);
        assert_eq!(search_folders(&db, "a", &inbox, true).unwrap(), ["INBOX", "Sent"]);
    }

    /// Переключатель ящиков: список, «Важное» (звёздочка везде, кроме «Спама» и «Корзины»), счётчики
    /// и «Все прочитаны» — у одного ящика или у всех.
    #[test]
    fn one_box_or_all() {
        let mut db = db();
        for a in ["a", "b"] {
            save_folders(&mut db, a, &[folder("INBOX", Role::Inbox), folder("Archive", Role::Other), folder("Spam", Role::Junk)]).unwrap();
        }
        let star = |mut h: Header| {
            h.flags.flagged = true;
            h
        };
        save_messages(&mut db, "a", "INBOX", &[header(1, 300, "Письмо в a", "Аня"), star(header(2, 200, "Важное в a", "Аня"))]).unwrap();
        save_messages(&mut db, "a", "Spam", &[star(header(1, 100, "Важный спам", "Лотерея"))]).unwrap();
        save_messages(&mut db, "b", "INBOX", &[header(1, 250, "Письмо в b", "Боря")]).unwrap();
        save_messages(&mut db, "b", "Archive", &[star(header(1, 150, "Важное в b", "Боря"))]).unwrap();
        let inbox = Place::Role(Role::Inbox);
        let subjects = |f: Filter| list_filtered(&db, &inbox, "", &f, None, 10).unwrap().rows.into_iter().map(|r| r.subject).collect::<Vec<_>>();
        let only = |a: &str| Some(a.to_string());
        assert_eq!(subjects(Filter::default()), ["Письмо в a", "Письмо в b", "Важное в a"]);
        assert_eq!(subjects(Filter { account: only("b"), ..Default::default() }), ["Письмо в b"]);
        let important = Filter { everywhere: true, flagged: true, ..Default::default() };
        assert_eq!(subjects(important.clone()), ["Важное в a", "Важное в b"]);
        assert_eq!(subjects(Filter { account: only("a"), ..important }), ["Важное в a"]);
        let count = |a: Option<&str>| unread_of(&db, false, a).unwrap().into_iter().collect::<std::collections::HashMap<_, _>>();
        assert_eq!(count(None).get("inbox"), Some(&3));
        assert_eq!(count(Some("b")).get("inbox"), Some(&1));
        assert_eq!(count(Some("b")).get("junk"), None);
        assert_eq!(unread_ids(&db, &inbox, None, Some("a")).unwrap().len(), 2);
        assert_eq!(unread_ids(&db, &inbox, None, None).unwrap().len(), 3);
    }

    #[test]
    fn own_folders_of_each_box() {
        let mut db = db();
        save_folders(&mut db, "a", &[folder("INBOX", Role::Inbox), folder("Work", Role::Other), folder("&BB4EQgQ7BD4ENgQ1BD0EPQRLBDU-", Role::Other)]).unwrap();
        db.execute("UPDATE mail_folder SET title = 'Отложенные' WHERE name LIKE '&%'", []).unwrap();
        save_messages(&mut db, "a", "Work", &[header(1, 1, "один", "x"), Header { flags: Flags { seen: true, ..Default::default() }, ..header(2, 2, "два", "y") }]).unwrap();
        let list = box_folders(&db).unwrap();
        assert_eq!(list.iter().map(|f| (f.title.as_str(), f.total, f.unread)).collect::<Vec<_>>(), [("Work", 2, 1), ("Отложенные", 0, 0)]);
    }

    #[test]
    fn own_sent_texts() {
        let mut db = db();
        save_folders(&mut db, "a", &[folder("INBOX", Role::Inbox), folder("Sent", Role::Sent)]).unwrap();
        save_messages(&mut db, "a", "INBOX", &[header(1, 100, "чужое", "Иван")]).unwrap();
        save_messages(&mut db, "a", "Sent", &[header(1, 200, "старое", "я"), header(2, 300, "новое", "я")]).unwrap();
        let texts = sent_texts(&db, 10).unwrap();
        assert_eq!(texts.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["новое", "старое"]);
        assert!(texts.iter().all(|t| t.2.is_none()));
        assert_eq!(sent_texts(&db, 1).unwrap().len(), 1);
    }

    #[test]
    fn hidden_folders_stay_hidden() {
        let mut db = db();
        let list = [folder("INBOX", Role::Inbox), folder("Outbox", Role::Other), folder("Drafts|template", Role::Other), folder("Work", Role::Other)];
        save_folders(&mut db, "a", &list).unwrap();
        save_messages(&mut db, "a", "Outbox", &[header(1, 5, "на потом", "я")]).unwrap();
        assert!(hide_folder(&db, "a", "Outbox", true).unwrap());
        assert!(hide_folder(&db, "a", "Drafts|template", true).unwrap());
        assert!(!hide_folder(&db, "a", "Нет такой", true).unwrap());
        // Отметка переживает новое чтение списка папок с сервера; письма скрытой папки остаются и ищутся.
        save_folders(&mut db, "a", &list).unwrap();
        let shown = |db: &Connection| box_folders(db).unwrap().into_iter().map(|f| (f.name, f.hidden)).collect::<Vec<_>>();
        assert_eq!(shown(&db), [("Drafts|template".to_string(), true), ("Outbox".into(), true), ("Work".into(), false)]);
        assert_eq!(box_folders(&db).unwrap().iter().find(|f| f.name == "Outbox").unwrap().total, 1);
        assert_eq!(move_targets(&db, "a").unwrap().into_iter().map(|(name, ..)| name).collect::<Vec<_>>(), ["INBOX", "Work"]);
        // Вернули — снова в списке и в «В папку…».
        assert!(hide_folder(&db, "a", "Outbox", false).unwrap());
        assert!(!box_folders(&db).unwrap().iter().find(|f| f.name == "Outbox").unwrap().hidden);
        assert!(move_targets(&db, "a").unwrap().iter().any(|(name, ..)| name == "Outbox"));
        // Папку удалили на сервере и создали заново — она уже не скрыта.
        save_folders(&mut db, "a", &[folder("INBOX", Role::Inbox), folder("Work", Role::Other)]).unwrap();
        save_folders(&mut db, "a", &list).unwrap();
        assert!(!box_folders(&db).unwrap().iter().find(|f| f.name == "Drafts|template").unwrap().hidden);
    }

    #[test]
    fn fresh_letters_for_notifications() {
        let mut db = db();
        save_folders(&mut db, "a", &[folder("INBOX", Role::Inbox), folder("Sent", Role::Sent)]).unwrap();
        let mut read = header(3, 300, "прочитано", "x");
        read.flags.seen = true;
        save_messages(&mut db, "a", "INBOX", &[header(1, 100, "старое", "Юлия"), header(2, 200, "новое", "Андрей"), read]).unwrap();
        save_messages(&mut db, "a", "Sent", &[header(1, 400, "моё", "я")]).unwrap();
        let (list, total) = fresh_inbox(&db, 150, 10, true, &[]).unwrap();
        assert_eq!((list.iter().map(|f| (f.who.as_str(), f.subject.as_str())).collect::<Vec<_>>(), total), (vec![("Андрей", "новое")], 1));
        assert_eq!(fresh_inbox(&db, 0, 1, true, &[]).unwrap().1, 2);
        // Уведомления ящика выключены — о его письмах ни слова, о письмах других ящиков — как обычно.
        save_folders(&mut db, "b", &[folder("INBOX", Role::Inbox)]).unwrap();
        save_messages(&mut db, "b", "INBOX", &[header(1, 500, "из b", "Борис")]).unwrap();
        assert_eq!(fresh_inbox(&db, 0, 10, true, &[]).unwrap().1, 3);
        let (list, total) = fresh_inbox(&db, 0, 10, true, &["a".to_string()]).unwrap();
        assert_eq!((list.iter().map(|f| f.subject.as_str()).collect::<Vec<_>>(), total), (vec!["из b"], 1));
        assert_eq!(fresh_inbox(&db, 0, 10, true, &["a".to_string(), "b".to_string()]).unwrap().1, 0);
    }

    #[test]
    fn rows_and_bulk_helpers() {
        let mut db = db();
        save_folders(&mut db, "a", &[folder("INBOX", Role::Inbox), folder("Sent", Role::Sent), folder("Drafts", Role::Drafts), folder("Work", Role::Other)]).unwrap();
        save_messages(&mut db, "a", "INBOX", &[letter(1, 100, "Вопрос", "q1", &[]), letter(2, 300, "Re: Вопрос", "q3", &["q1", "q2"]), letter(3, 50, "Другое", "x", &[])]).unwrap();
        save_messages(&mut db, "a", "Sent", &[letter(1, 200, "Re: Вопрос", "q2", &["q1"])]).unwrap();
        let inbox = Place::Role(Role::Inbox);
        let top = list(&db, &inbox, "", None, 10).unwrap().rows;
        assert_eq!(top[0].count, 3, "цепочка — со своим ответом из «Отправленных»");
        // Действие со строкой «Входящих» — с письмами цепочки во «Входящих», не в «Отправленных».
        let mut ids = row_ids(&db, &inbox, top[0].id).unwrap();
        ids.sort_unstable();
        let inbox_ids: Vec<i64> = list_filtered(&db, &inbox, "", &Filter { everywhere: false, ..Default::default() }, None, 10).unwrap().rows.iter().map(|r| r.id).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&top[0].id) && inbox_ids.contains(&top[0].id));
        assert_eq!(row_ids(&db, &inbox, top[1].id).unwrap(), [top[1].id]);
        assert_eq!(unread_ids(&db, &inbox, None, None).unwrap().len(), 3);
        assert_eq!(move_targets(&db, "a").unwrap().iter().map(|(n, _, _)| n.as_str()).collect::<Vec<_>>(), ["INBOX", "Sent", "Work"]);
    }

    #[test]
    fn newsletters_apart() {
        let mut db = db();
        save_folders(&mut db, "a", &[folder("INBOX", Role::Inbox)]).unwrap();
        let news = Header { list: Some("Ozon news".into()), unsubscribe: Some("<https://ozon.example/u>".into()), one_click: true, ..header(2, 200, "Скидки", "Ozon") };
        save_messages(&mut db, "a", "INBOX", &[header(1, 100, "Привет", "Юлия"), news]).unwrap();
        let rows = |lists: Option<bool>| list_filtered(&db, &Place::Role(Role::Inbox), "", &Filter { lists, ..Default::default() }, None, 10).unwrap().rows.into_iter().map(|r| (r.subject, r.list)).collect::<Vec<_>>();
        assert_eq!(rows(Some(true)), [("Скидки".to_string(), Some("Ozon news".to_string()))]);
        assert_eq!(rows(Some(false)), [("Привет".to_string(), None)]);
        assert_eq!(rows(None).len(), 2);
        // Уведомления — о личных письмах; рассылки — только если они вместе с личными.
        assert_eq!(fresh_inbox(&db, 0, 10, false, &[]).unwrap().1, 1);
        assert_eq!(fresh_inbox(&db, 0, 10, true, &[]).unwrap().1, 2);
        assert_eq!(unread(&db, true).unwrap(), [("newsletters".to_string(), 1), ("inbox".to_string(), 1)]);
        let id = list(&db, &Place::Role(Role::Inbox), "Скидки", None, 1).unwrap().rows[0].id;
        let s = stored(&db, id).unwrap().unwrap();
        assert_eq!((s.list.as_deref(), s.unsubscribe.as_deref(), s.one_click), (Some("Ozon news"), Some("<https://ozon.example/u>"), true));
    }
}
