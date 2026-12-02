//! Новые письма сразу (IMAP IDLE, RFC 2177). Пока «Ящик» открыт или работает в трее, у каждого ящика
//! держится соединение с «Входящими»: сервер сам сообщает о новом письме, и «Ящик» тут же загружает почту,
//! а не ждёт очередной проверки раз в 5 минут. Каждые 4 минуты ожидание начинается заново на том же
//! соединении: роутеры и серверы рвут молчащие соединения через несколько минут, а так соединение не молчит
//! и оборванное сразу видно. Раз в 25 минут — новое соединение. Сервер без IDLE — проверка по расписанию.
//!
//! Загрузку будят только новое и удалённое письмо (EXISTS, EXPUNGE). Отметки («прочитано», «важное»),
//! поставленные другой программой или самим «Ящиком», не будят: их принесёт обычная проверка, а каждая
//! лишняя загрузка — ещё одно соединение, и у Яндекса с их числом строго («problems with connection»).

use crate::account::Account;
use crate::imap::{self, Error};
use async_imap::extensions::idle::IdleResponse;
use async_imap::imap_proto::{MailboxDatum, Response};
use async_imap::types::UnsolicitedResponse;
use async_imap::Session;
use std::fmt::Debug;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};

/// Через сколько обновлять соединение.
pub const REFRESH: Duration = Duration::from_secs(25 * 60);

/// Через сколько начинать ожидание заново на том же соединении (DONE и снова IDLE).
pub const BEAT: Duration = Duration::from_secs(4 * 60);

/// Что сообщает наблюдатель, пока соединение живо.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Ожидание началось: о новом письме сервер сообщит сам (пока так — проверять «Входящие» чаще не нужно).
    Ready,
    /// Во «Входящих» новое письмо или письмо удалено.
    Changed,
}

/// Новое или удалённое письмо — а не отметка у письма (FETCH) и не ответ «я здесь».
fn mailbox_changed(r: &Response<'_>) -> bool {
    matches!(r, Response::MailboxData(MailboxDatum::Exists(_) | MailboxDatum::Recent(_)) | Response::Expunge(_) | Response::Vanished { .. })
}

/// Чем кончилось ожидание.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Watch {
    /// Сервер IDLE не умеет — ждать нечего, почта проверяется по расписанию.
    Unsupported,
    /// Пора обновить соединение (или сервер его закрыл): ждать снова.
    Again,
}

/// Ждать новостей во «Входящих» ящика: `on` — ожидание началось ([`Event::Ready`]), пришло или удалено письмо
/// ([`Event::Changed`]).
pub async fn watch(account: &Account, on: &(dyn Fn(Event) + Send + Sync)) -> Result<Watch, Error> {
    let client = imap::connect(&account.imap, imap::mozilla_roots()).await?;
    let session = imap::login(client, account, &account.imap).await?;
    watch_session(session, account, REFRESH, on).await
}

pub(crate) async fn watch_session<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(mut session: Session<S>, account: &Account, refresh: Duration, on: &(dyn Fn(Event) + Send + Sync)) -> Result<Watch, Error> {
    let server = &account.imap;
    let failed = |e: async_imap::error::Error| Error::Network(format!("{}: {e}", server.host));
    let caps = imap::timed(server, session.capabilities(), failed).await?;
    if !caps.has_str("IDLE") {
        let _ = tokio::time::timeout(imap::WAIT, session.logout()).await;
        return Ok(Watch::Unsupported);
    }
    // SELECT, а не EXAMINE: о новом письме во время IDLE так сообщают все серверы (отметки «прочитано» это
    // не меняет).
    imap::timed(server, session.select("INBOX"), failed).await?;
    let until = Instant::now() + refresh;
    let mut ready = false;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            let _ = tokio::time::timeout(imap::WAIT, session.logout()).await;
            return Ok(Watch::Again);
        }
        let beat = left.min(BEAT);
        let mut idle = session.idle();
        imap::timed(server, idle.init(), failed).await?;
        if !ready {
            ready = true;
            on(Event::Ready);
        }
        // Ответ «я здесь» от сервера продлевает ожидание — поэтому ещё и общий срок.
        let response = {
            let (wait, _stop) = idle.wait_with_timeout(beat);
            tokio::time::timeout(beat + Duration::from_secs(5), wait).await
        };
        // Оборванное соединение здесь и видно: DONE остаётся без ответа.
        session = imap::timed(server, idle.done(), failed).await?;
        // Что сервер прислал между ожиданиями (в том числе пока завершался IDLE), — в очереди сеанса.
        let mut changed = false;
        while let Ok(u) = session.unsolicited_responses.try_recv() {
            changed |= matches!(u, UnsolicitedResponse::Exists(_) | UnsolicitedResponse::Recent(_) | UnsolicitedResponse::Expunge(_));
        }
        match response {
            Ok(Ok(IdleResponse::NewData(data))) => changed |= mailbox_changed(data.parsed()),
            // Срок такта вышел — ждать снова на том же соединении (а общий срок — проверка в начале цикла).
            Ok(Ok(IdleResponse::Timeout)) | Err(_) => {}
            Ok(Ok(IdleResponse::ManualInterrupt)) => return Ok(Watch::Again),
            Ok(Err(e)) => return Err(failed(e)),
        }
        if changed {
            on(Event::Changed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::Server;
    use crate::imap::tests::{demo, pymap, rt};
    use futures::StreamExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::net::TcpStream;

    /// Письмо пришло — сервер сообщает сразу, «Ящик» узнаёт об этом, не дожидаясь проверки.
    #[test]
    fn new_letter_is_noticed_at_once() {
        let Some(p) = pymap() else { return };
        let server = Server::new("127.0.0.1", p.port);
        let account = demo("demopass", server.clone());
        rt().block_on(async {
            let count = Arc::new(AtomicUsize::new(0));
            let readies = Arc::new(AtomicUsize::new(0));
            let (seen, up) = (count.clone(), readies.clone());
            let watcher_account = account.clone();
            let watcher = tokio::spawn(async move {
                let tcp = TcpStream::connect(("127.0.0.1", watcher_account.imap.port)).await.unwrap();
                let session = imap::login(async_imap::Client::new(tcp), &watcher_account, &watcher_account.imap).await.unwrap();
                let on = move |e: Event| {
                    match e {
                        Event::Ready => up.fetch_add(1, Ordering::SeqCst),
                        Event::Changed => seen.fetch_add(1, Ordering::SeqCst),
                    };
                };
                watch_session(session, &watcher_account, Duration::from_secs(20), &on).await
            });
            // Дать наблюдателю войти в IDLE, потом из другого соединения отметить письмо прочитанным (это не
            // будит загрузку) и положить новое (будит).
            tokio::time::sleep(Duration::from_millis(700)).await;
            assert_eq!(readies.load(Ordering::SeqCst), 1, "ожидание началось — наблюдатель сказал об этом");
            let tcp = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
            let mut other = imap::login(async_imap::Client::new(tcp), &account, &server).await.unwrap();
            other.select("INBOX").await.unwrap();
            other.store("1:*", "+FLAGS (\\Seen)").await.unwrap().for_each(|_| async {}).await;
            tokio::time::sleep(Duration::from_millis(700)).await;
            assert_eq!(count.load(Ordering::SeqCst), 0, "отметка «прочитано» не будит загрузку");
            other.append("INBOX", None, None, b"From: a@example.com\r\nSubject: hi\r\n\r\nhello\r\n").await.unwrap();
            for _ in 0..50 {
                if count.load(Ordering::SeqCst) > 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert!(count.load(Ordering::SeqCst) > 0, "сервер не сообщил о новом письме");
            assert_eq!(readies.load(Ordering::SeqCst), 1);
            watcher.abort();
        });
    }

    /// Срок вышел — соединение закрывается, наблюдатель отвечает «ждать снова».
    #[test]
    fn connection_is_refreshed() {
        let Some(p) = pymap() else { return };
        let server = Server::new("127.0.0.1", p.port);
        let account = demo("demopass", server.clone());
        rt().block_on(async {
            let tcp = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
            let session = imap::login(async_imap::Client::new(tcp), &account, &server).await.unwrap();
            let started = Instant::now();
            let res = watch_session(session, &account, Duration::from_secs(1), &|_| {}).await.unwrap();
            assert_eq!(res, Watch::Again);
            assert!(started.elapsed() < Duration::from_secs(10));
        });
    }
}
