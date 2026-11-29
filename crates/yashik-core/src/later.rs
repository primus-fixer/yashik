//! «Отложить» и «Отправить позже». Время — записью kit: она уходит на все ваши устройства, и сработает любое,
//! которое работает. Само письмо — на сервере: отложенное — в папке «Отложенные», письмо на потом — в
//! «Черновиках» (его видно и в других почтовых программах).
//!
//! - Срок отложенного наступил — письмо возвращается в свою папку непрочитанным.
//! - Письмо на потом отправляет устройство, где его запланировали: оно лежит в его очереди со своим временем.
//!   Другие ждут ещё 5 минут и отправляют из «Черновиков», только если в «Отправленных» письма с этим
//!   Message-ID ещё нет, — без двойной отправки. Скрытая копия при этом остаётся только в конверте.

use crate::compose::Built;
use crate::imap::{encode_utf7, Role};
use crate::maildb::{self, Stored};
use crate::queue::{self, After, Job};
use crate::Store;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

/// Вид записи kit: отложенное письмо.
pub const SNOOZE: &str = "snooze";
/// Вид записи kit: письмо на потом.
pub const LATER: &str = "later";
/// Папка отложенных на сервере — так она называется и в других почтовых программах.
pub const SNOOZED: &str = "Отложенные";
/// Сколько другие устройства ждут сверх срока, прежде чем отправить письмо на потом сами.
pub const GRACE: i64 = 5 * 60;

/// Отложенное письмо.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snooze {
    pub account: String,
    pub message_id: String,
    /// Папка «Отложенные» на сервере (modified UTF-7).
    pub folder: String,
    /// Куда вернуть — папка, из которой отложили.
    pub back_to: String,
    pub until: i64,
    pub subject: String,
}

/// Письмо на потом.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Later {
    pub account: String,
    pub message_id: String,
    pub at: i64,
    /// Устройство, где письмо запланировали: оно отправляет первым.
    pub device: String,
    pub drafts: String,
    pub sent: Option<String>,
    pub subject: String,
}

/// Номер записи: письмо ящика.
pub fn record_id(account: &str, message_id: &str) -> String {
    format!("{account}/{message_id}")
}

fn e(err: impl std::fmt::Display) -> String {
    err.to_string()
}

/// Отложить письмо до `until`: из папки оно пропадает сразу, на сервере уходит в «Отложенные» (папка
/// создаётся, если её нет), срок — записью на все устройства.
pub fn snooze(st: &mut Store, s: &Stored, until: i64) -> Result<Snooze, String> {
    let message_id = s.message_id.clone().filter(|m| !m.is_empty()).ok_or("У письма нет Message-ID — отложить его нельзя")?;
    if matches!(s.role, Role::Trash | Role::Junk | Role::Drafts) {
        return Err("Письма из «Корзины», «Спама» и «Черновиков» не откладываются".into());
    }
    let rec = {
        let db = st.conn();
        let folder = maildb::folder_titled(db, &s.account, SNOOZED).map_err(e)?.unwrap_or_else(|| encode_utf7(SNOOZED));
        if folder == s.folder {
            return Err("Письмо уже отложено".into());
        }
        maildb::hide(db, s.id, true).map_err(e)?;
        queue::push(db, &s.account, &Job::Move { folder: s.folder.clone(), uid: s.uid, to: folder.clone(), create: true, trash: false }, None, None, Some(s.id)).map_err(e)?;
        Snooze { account: s.account.clone(), message_id: message_id.clone(), folder, back_to: s.folder.clone(), until, subject: s.subject.clone() }
    };
    st.put(SNOOZE, &record_id(&s.account, &message_id), &rec).map_err(e)?;
    Ok(rec)
}

/// Вернуть отложенное письмо сейчас, не дожидаясь срока.
pub fn unsnooze(st: &mut Store, account: &str, message_id: &str) -> Result<(), String> {
    let id = record_id(account, message_id);
    let Some(rec) = st.get::<Snooze>(SNOOZE, &id).map_err(e)? else { return Ok(()) };
    give_back(st.conn(), &rec).map_err(e)?;
    st.delete(SNOOZE, &id).map_err(e)
}

fn give_back(db: &Connection, rec: &Snooze) -> rusqlite::Result<i64> {
    queue::push(db, &rec.account, &Job::Unsnooze { folder: rec.folder.clone(), message_id: rec.message_id.clone(), to: rec.back_to.clone() }, None, None, None)
}

/// Письмо на потом: копия — в «Черновики», отправка — в очередь этого устройства на время `at`, запись —
/// на все устройства. `after` — как у обычной отправки; черновик, который письмо заменило, стирается сразу.
pub fn send_later(st: &mut Store, account: &str, subject: &str, built: &Built, copy: &[u8], at: i64, after: After) -> Result<Later, String> {
    let drafts = after.drafts.clone().ok_or("У ящика нет папки «Черновики» — письмо на потом хранится там")?;
    let id = record_id(account, &built.message_id);
    let rec = Later { account: account.to_string(), message_id: built.message_id.clone(), at, device: st.device().to_string(), drafts: drafts.clone(), sent: after.sent.clone(), subject: subject.to_string() };
    {
        let db = st.conn();
        queue::push(db, account, &Job::Append { folder: drafts.clone(), flags: "(\\Seen \\Draft)".into(), subject: subject.to_string() }, Some(copy), None, None).map_err(e)?;
        if let Some(old) = &after.replaces {
            maildb::hide(db, old.id, true).map_err(e)?;
            queue::push(db, account, &Job::Expunge { folder: old.folder.clone(), uid: old.uid }, None, None, Some(old.id)).map_err(e)?;
        }
        let after = After { replaces: None, purge_draft: Some(drafts), ..after };
        let job = Job::Send { subject: subject.to_string(), recipients: built.recipients.clone(), message_id: built.message_id.clone(), after, later: Some(id.clone()) };
        queue::push_at(db, account, &job, Some(&built.raw), Some(copy), None, at).map_err(e)?;
    }
    st.put(LATER, &id, &rec).map_err(e)?;
    Ok(rec)
}

/// Отменить отправку позже: письмо остаётся в «Черновиках» обычным черновиком.
pub fn cancel_later(st: &mut Store, account: &str, message_id: &str) -> Result<(), String> {
    queue::drop_send(st.conn(), message_id).map_err(e)?;
    st.delete(LATER, &record_id(account, message_id)).map_err(e)
}

/// Есть ли в очереди этого устройства отправка этого письма.
fn queued_send(db: &Connection, message_id: &str) -> rusqlite::Result<bool> {
    db.prepare_cached("SELECT 1 FROM mail_job WHERE json_extract(job, '$.kind') IN ('send', 'senddraft') AND json_extract(job, '$.message_id') = ?1")?.exists([message_id])
}

/// Сроки, которые наступили, — в очередь этого устройства. Возвращает, сколько дел добавлено.
pub fn due(st: &mut Store, now: i64) -> Result<usize, String> {
    let device = st.device().to_string();
    let mut added = 0;
    for rec in st.list::<Snooze>(SNOOZE).map_err(e)? {
        if rec.until <= now {
            give_back(st.conn(), &rec).map_err(e)?;
            st.delete(SNOOZE, &record_id(&rec.account, &rec.message_id)).map_err(e)?;
            added += 1;
        }
    }
    for rec in st.list::<Later>(LATER).map_err(e)? {
        // Своё письмо ждёт в очереди этого устройства; чужое — отправить отсюда, если то устройство не
        // успело (выключено, нет связи). Своё, но очереди нет (приложение ставили заново), — тоже.
        let mine = rec.device == device;
        let late = if mine { rec.at <= now } else { rec.at + GRACE <= now };
        if late && !queued_send(st.conn(), &rec.message_id).map_err(e)? {
            let job = Job::SendDraft { drafts: rec.drafts.clone(), sent: rec.sent.clone(), message_id: rec.message_id.clone(), subject: rec.subject.clone(), later: record_id(&rec.account, &rec.message_id) };
            queue::push(st.conn(), &rec.account, &job, None, None, None).map_err(e)?;
            added += 1;
        }
    }
    Ok(added)
}

/// Когда проснуться к ближайшему сроку: отложенное, письмо на потом (чужое — с запасом), очередь.
pub fn next_wake(st: &Store) -> Option<i64> {
    let device = st.device().to_string();
    let snoozes = st.list::<Snooze>(SNOOZE).unwrap_or_default().into_iter().map(|r| r.until);
    let laters = st.list::<Later>(LATER).unwrap_or_default().into_iter().map(|r| if r.device == device { r.at } else { r.at + GRACE });
    let queued = queue::next_due(st.conn()).ok().flatten();
    snoozes.chain(laters).chain(queued).min()
}

/// Отложенные и письма на потом — для экранов.
pub fn snoozes(st: &Store) -> Vec<Snooze> {
    st.list(SNOOZE).unwrap_or_default()
}

pub fn laters(st: &Store) -> Vec<Later> {
    st.list(LATER).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::{self, Server};
    use crate::compose::{self, Draft};
    use crate::imap::tests::{demo, pymap, rt};
    use crate::imap::Error;
    use crate::maildb::Place;
    use crate::mailsync::{self, now, Options};
    use crate::queue::tests::{delivered, delivered_raw, smtp, store};
    use crate::remote;
    use async_imap::Session;
    use lettre::{AsyncSmtpTransport, Tokio1Executor};
    use std::sync::Mutex;
    use tokio::net::TcpStream;

    #[test]
    fn snooze_comes_back_and_letters_go_out_later_once() {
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
            let transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous("127.0.0.1").port(mail.port).build();
            let send = |b: Built| {
                let (t, a) = (&transport, &account);
                async move { compose::deliver(t, a, &b).await }
            };
            let run = || queue::run(&store, &account, connect, send);
            let sync = || async {
                let mut s: Session<TcpStream> = connect().await.unwrap();
                mailsync::sync_session(&mut s, &store, &account, &Options { since: None, max_size: mailsync::MAX_SIZE }, &|_| ()).await.unwrap();
                remote::logout(s).await;
            };
            let srv = &server;
            let on_server = |folder: &'static str, mid: String| async move {
                let mut s = connect().await.unwrap();
                let uids = remote::find_message_id(&mut s, srv, folder, &mid).await.unwrap();
                remote::logout(s).await;
                uids
            };
            // «Черновики» — у ящика-образца pymap их нет.
            let mut s = connect().await.unwrap();
            s.create("Drafts").await.unwrap();
            // У писем-образцов pymap нет Message-ID — добавим своё.
            let raw = "From: boss@example.com\r\nTo: demouser@example.com\r\nSubject: Отложить до завтра\r\nMessage-ID: <snooze-1@example.com>\r\n\r\nПрочитать утром.\r\n";
            remote::append(&mut s, &server, "INBOX", "(\\Seen)", raw.as_bytes()).await.unwrap();
            remote::logout(s).await;
            sync().await;
            let inbox = || maildb::list(store.lock().unwrap().conn(), &Place::Role(Role::Inbox), "", None, 50).unwrap().rows;

            // Отложить: письмо пропадает из «Входящих», на сервере появляется папка «Отложенные».
            // Письмо без Message-ID отложить нельзя (у образца pymap такое есть) — берём письмо с ним.
            let plain = inbox().into_iter().find(|r| r.message_id.is_none()).unwrap();
            let plain = maildb::stored(store.lock().unwrap().conn(), plain.id).unwrap().unwrap();
            assert!(snooze(&mut store.lock().unwrap(), &plain, now() + 60).unwrap_err().contains("Message-ID"));
            let hello = inbox().into_iter().find(|r| r.message_id.is_some()).unwrap();
            let stored = maildb::stored(store.lock().unwrap().conn(), hello.id).unwrap().unwrap();
            let mid = stored.message_id.clone().unwrap();
            let rec = snooze(&mut store.lock().unwrap(), &stored, now() + 3600).unwrap();
            assert_eq!(rec.folder, encode_utf7(SNOOZED));
            assert!(!inbox().iter().any(|r| r.id == hello.id));
            assert_eq!(run().await.unwrap().done, 1);
            assert_eq!(on_server("&BB4EQgQ7BD4ENgQ1BD0EPQRLBDU-", mid.clone()).await.len(), 1);
            assert!(on_server("INBOX", mid.clone()).await.is_empty());
            // Срок ещё не наступил — ничего; наступил — письмо возвращается непрочитанным, запись снята.
            assert_eq!(due(&mut store.lock().unwrap(), now()).unwrap(), 0);
            assert_eq!(due(&mut store.lock().unwrap(), now() + 7200).unwrap(), 1);
            assert!(snoozes(&store.lock().unwrap()).is_empty());
            assert_eq!(run().await.unwrap().done, 1);
            sync().await;
            let back = inbox().into_iter().find(|r| r.message_id.as_deref() == Some(mid.as_str())).unwrap();
            assert!(!back.flags.seen);

            // Письмо на потом с этого устройства: копия — в «Черновики», отправка — в своё время.
            let after = After { sent: Some("Sent".into()), drafts: Some("Drafts".into()), ..Default::default() };
            let d = Draft { account: id.clone(), to: "julia@example.com".into(), subject: "На потом".into(), body: "Привет".into(), ..Default::default() };
            let (built, copy) = compose::build_both(&account, &d, &[], now(), &Default::default()).unwrap();
            send_later(&mut store.lock().unwrap(), &id, "На потом", &built, &copy, now() + 2, after.clone()).unwrap();
            assert_eq!(laters(&store.lock().unwrap()).len(), 1);
            assert_eq!(run().await.unwrap().done, 1, "только копия в «Черновики»");
            assert!(delivered(&mail).is_empty());
            assert_eq!(on_server("Drafts", built.message_id.clone()).await.len(), 1);
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            let ran = run().await.unwrap();
            assert_eq!(ran.refused, Vec::<String>::new());
            assert_eq!(delivered(&mail).iter().map(|l| l.subject.as_str()).collect::<Vec<_>>(), ["На потом"]);
            assert_eq!(on_server("Sent", built.message_id.clone()).await.len(), 1);
            assert!(on_server("Drafts", built.message_id.clone()).await.is_empty());
            assert!(laters(&store.lock().unwrap()).is_empty());

            // Письмо на потом с другого устройства, которое не успело: отправляется из «Черновиков» без скрытой копии.
            let d = Draft { account: id.clone(), to: "julia@example.com".into(), bcc: "secret@example.com".into(), subject: "С другого".into(), body: "…".into(), ..Default::default() };
            let (built, copy) = compose::build_both(&account, &d, &[], now(), &Default::default()).unwrap();
            let mut s = connect().await.unwrap();
            remote::append(&mut s, &server, "Drafts", "(\\Seen \\Draft)", &copy).await.unwrap();
            remote::logout(s).await;
            let other = Later { account: id.clone(), message_id: built.message_id.clone(), at: now() - GRACE - 1, device: "zzzz".into(), drafts: "Drafts".into(), sent: Some("Sent".into()), subject: "С другого".into() };
            store.lock().unwrap().put(LATER, &record_id(&id, &built.message_id), &other).unwrap();
            assert_eq!(due(&mut store.lock().unwrap(), now()).unwrap(), 1);
            assert_eq!(due(&mut store.lock().unwrap(), now()).unwrap(), 0, "второй раз в очередь не ставится");
            assert_eq!(run().await.unwrap().done, 1);
            let raws = delivered_raw(&mail);
            assert_eq!(raws.len(), 2);
            let last = raws.iter().find(|r| String::from_utf8_lossy(r).contains("С другого") || crate::letter::parse(r, false).subject == "С другого").unwrap();
            // Заголовка «Скрытая копия» в письме нет (aiosmtpd сам дописывает X-RcptTo с конвертом — это не письмо).
            assert!(crate::letter::parse(last, false).bcc.is_empty());
            let text = String::from_utf8_lossy(last).to_lowercase();
            assert!(!text.lines().any(|l| l.starts_with("bcc:")));
            assert!(text.lines().any(|l| l.starts_with("x-rcptto:") && l.contains("secret@example.com")), "скрытая копия — в конверте");
            assert_eq!(on_server("Sent", built.message_id.clone()).await.len(), 1);
            assert!(on_server("Drafts", built.message_id.clone()).await.is_empty());
            assert!(laters(&store.lock().unwrap()).is_empty());

            // Уже отправлено тем устройством (есть в «Отправленных») — второй раз не уходит.
            let again = Later { at: now() - GRACE - 1, ..other };
            store.lock().unwrap().put(LATER, &record_id(&id, &built.message_id), &again).unwrap();
            assert_eq!(due(&mut store.lock().unwrap(), now()).unwrap(), 1);
            assert_eq!(run().await.unwrap().done, 1);
            assert_eq!(delivered_raw(&mail).len(), 2);
            assert!(laters(&store.lock().unwrap()).is_empty());
        });
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
        let _ = Mutex::new(());
    }
}
