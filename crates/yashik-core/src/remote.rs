//! Действия с письмами на сервере: открыть целиком, поставить или снять отметку, положить письмо в папку,
//! удалить, найти по Message-ID. Каждое действие — короткий сеанс IMAP.

use crate::account::{Account, Server};
use crate::imap::{self, timed, Error};
use async_imap::Session;
use futures::TryStreamExt;
use std::fmt::Debug;
use tokio::io::{AsyncRead, AsyncWrite};

/// Сеанс с ящиком: соединение по TLS и вход.
pub async fn session(account: &Account) -> Result<Session<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>, Error> {
    let client = imap::connect(&account.imap, imap::mozilla_roots()).await?;
    imap::login(client, account, &account.imap).await
}

/// Закончить сеанс; ответ сервера не важен.
pub async fn logout<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(mut s: Session<S>) {
    let _ = tokio::time::timeout(imap::WAIT, s.logout()).await;
}

/// Ошибка действия: оборвалась связь — `Network` (действие стоит повторить, когда связь будет), сервер
/// ответил отказом — `Other` (повторять бесполезно).
fn failed(server: &Server, what: &str) -> impl FnOnce(async_imap::error::Error) -> Error {
    let text = format!("{}: {what}", server.host);
    move |e| match e {
        async_imap::error::Error::Io(_) | async_imap::error::Error::ConnectionLost => Error::Network(format!("{text} — связь оборвалась ({e})")),
        _ => Error::Other(format!("{text} ({e})")),
    }
}

/// Письмо целиком. Отметку «прочитано» не ставит — это [`set_flag`].
pub async fn fetch<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(s: &mut Session<S>, server: &Server, folder: &str, uid: u32) -> Result<Vec<u8>, Error> {
    timed(server, s.examine(folder), failed(server, "папка не открылась")).await?;
    let fetches = timed(server, async { s.uid_fetch(uid.to_string(), "(UID BODY.PEEK[])").await?.try_collect::<Vec<_>>().await }, failed(server, "письмо не загрузилось")).await?;
    fetches.iter().find_map(|f| f.body().map(<[u8]>::to_vec)).ok_or_else(|| Error::Other("Письма на сервере уже нет — возможно, его удалили или перенесли.".to_string()))
}

/// Поставить или снять отметку: `\Seen`, `\Flagged`, `\Answered`, `\Deleted`.
pub async fn set_flag<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(s: &mut Session<S>, server: &Server, folder: &str, uid: u32, flag: &str, on: bool) -> Result<(), Error> {
    timed(server, s.select(folder), failed(server, "папка не открылась")).await?;
    let query = format!("{}FLAGS.SILENT ({flag})", if on { "+" } else { "-" });
    timed(server, async { s.uid_store(uid.to_string(), &query).await?.try_collect::<Vec<_>>().await }, failed(server, "отметка не поставилась")).await?;
    Ok(())
}

/// Отметка сразу нескольким письмам папки (`uids` — набор номеров IMAP, «1:5,9»).
pub async fn set_flags<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(s: &mut Session<S>, server: &Server, folder: &str, uids: &str, flag: &str, on: bool) -> Result<(), Error> {
    timed(server, s.select(folder), failed(server, "папка не открылась")).await?;
    let query = format!("{}FLAGS.SILENT ({flag})", if on { "+" } else { "-" });
    timed(server, async { s.uid_store(uids, &query).await?.try_collect::<Vec<_>>().await }, failed(server, "отметки не поставились")).await?;
    Ok(())
}

/// Положить письмо в папку (черновик — в «Черновики», копию отправленного — в «Отправленные»).
pub async fn append<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(s: &mut Session<S>, server: &Server, folder: &str, flags: &str, raw: &[u8]) -> Result<(), Error> {
    timed(server, s.append(folder, Some(flags), None, raw), failed(server, "письмо не сохранилось в папке")).await
}

/// Стереть письмо из папки насовсем.
pub async fn expunge<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(s: &mut Session<S>, server: &Server, folder: &str, uid: u32) -> Result<(), Error> {
    set_flag(s, server, folder, uid, "\\Deleted", true).await?;
    let uidplus = timed(server, s.capabilities(), failed(server, "нет ответа")).await?.has_str("UIDPLUS");
    if uidplus {
        timed(server, async { s.uid_expunge(uid.to_string()).await?.try_collect::<Vec<_>>().await }, failed(server, "письмо не удалилось")).await?;
    } else {
        timed(server, async { s.expunge().await?.try_collect::<Vec<_>>().await }, failed(server, "письмо не удалилось")).await?;
    }
    Ok(())
}

/// Перенести письмо в другую папку: MOVE, если сервер умеет, иначе копия и удаление.
pub async fn move_to<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(s: &mut Session<S>, server: &Server, folder: &str, uid: u32, to: &str) -> Result<(), Error> {
    timed(server, s.select(folder), failed(server, "папка не открылась")).await?;
    let can_move = timed(server, s.capabilities(), failed(server, "нет ответа")).await?.has_str("MOVE");
    if can_move {
        timed(server, s.uid_mv(uid.to_string(), to), failed(server, "письмо не перенеслось")).await
    } else {
        timed(server, s.uid_copy(uid.to_string(), to), failed(server, "письмо не скопировалось")).await?;
        expunge(s, server, folder, uid).await
    }
}

/// Есть ли в папке письмо с таким Message-ID (без угловых скобок).
pub async fn has_message_id<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(s: &mut Session<S>, server: &Server, folder: &str, message_id: &str) -> Result<bool, Error> {
    Ok(!find_message_id(s, server, folder, message_id).await?.is_empty())
}

/// Номера писем папки с таким Message-ID (без угловых скобок).
pub async fn find_message_id<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(s: &mut Session<S>, server: &Server, folder: &str, message_id: &str) -> Result<Vec<u32>, Error> {
    timed(server, s.examine(folder), failed(server, "папка не открылась")).await?;
    let id = message_id.replace(['"', '\\', '\r', '\n'], "");
    let found = timed(server, s.uid_search(format!("HEADER Message-ID \"{id}\"")), failed(server, "поиск не удался")).await?;
    let mut uids: Vec<u32> = found.into_iter().collect();
    uids.sort_unstable();
    Ok(uids)
}

/// Создать папку («Отложенные»). Уже есть — не ошибка. `name` — в modified UTF-7.
pub async fn create_folder<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(s: &mut Session<S>, server: &Server, name: &str) -> Result<(), Error> {
    match timed(server, s.create(name), failed(server, "папка не создалась")).await {
        Err(Error::Other(_)) => Ok(()),
        other => other,
    }
}

/// Строка для поиска IMAP: латиница — в кавычках, остальное — литералом без ожидания ответа сервера
/// (LITERAL+ или LITERAL- до 4 КБ). Сервер без них искать по-русски не умеет — `None`.
fn search_string(text: &str, literal: bool) -> Option<String> {
    if text.is_ascii() {
        return Some(format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")));
    }
    let bytes = text.len();
    (literal && bytes <= 4096).then(|| format!("{{{bytes}+}}\r\n{text}"))
}

/// Поиск по тексту писем на сервере: номера писем папки, в которых есть каждое слово (любой из вариантов
/// слова — [`crate::search::server_words`]).
pub async fn search_text<S: AsyncRead + AsyncWrite + Unpin + Debug + Send>(s: &mut Session<S>, server: &Server, folder: &str, words: &[Vec<String>]) -> Result<Vec<u32>, Error> {
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let caps = timed(server, s.capabilities(), failed(server, "нет ответа")).await?;
    let literal = caps.has_str("LITERAL+") || caps.has_str("LITERAL-");
    let mut keys = Vec::new();
    for alts in words {
        let mut texts = Vec::new();
        for a in alts {
            texts.push(format!("TEXT {}", search_string(a, literal).ok_or_else(|| Error::Other(format!("{} не умеет искать по-русски", server.host)))?));
        }
        // Варианты слова — через OR: «OR TEXT a TEXT b».
        let key = texts.into_iter().reduce(|acc, t| format!("OR {acc} {t}")).unwrap_or_default();
        keys.push(key);
    }
    timed(server, s.examine(folder), failed(server, "папка не открылась")).await?;
    let found = timed(server, s.uid_search(format!("CHARSET UTF-8 {}", keys.join(" "))), failed(server, "поиск не удался")).await?;
    let mut uids: Vec<u32> = found.into_iter().collect();
    uids.sort_unstable_by(|a, b| b.cmp(a));
    Ok(uids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imap::tests::{demo, pymap, rt};
    use tokio::net::TcpStream;

    #[test]
    fn open_mark_append_find_move_and_delete() {
        let Some(p) = pymap() else { return };
        let server = Server::new("127.0.0.1", p.port);
        let account = demo("demopass", server.clone());
        rt().block_on(async {
            let tcp = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
            let mut s = imap::login(async_imap::Client::new(tcp), &account, &server).await.unwrap();

            let raw = fetch(&mut s, &server, "INBOX", 103).await.unwrap();
            assert!(String::from_utf8_lossy(&raw).contains("Important notice"));
            assert!(fetch(&mut s, &server, "INBOX", 999).await.is_err());

            set_flag(&mut s, &server, "INBOX", 103, "\\Seen", true).await.unwrap();
            let flags = s.uid_fetch("103", "FLAGS").await.unwrap().try_collect::<Vec<_>>().await.unwrap();
            assert!(flags[0].flags().any(|f| f == async_imap::types::Flag::Seen));

            let draft = b"From: demouser@example.com\r\nSubject: draft\r\nMessage-ID: <d1@example.com>\r\n\r\nhi\r\n";
            append(&mut s, &server, "Sent", "(\\Seen \\Draft)", draft).await.unwrap();
            assert!(has_message_id(&mut s, &server, "Sent", "d1@example.com").await.unwrap());
            assert!(!has_message_id(&mut s, &server, "Sent", "nope@example.com").await.unwrap());

            // Перенести письмо в другую папку и стереть его там («Корзина» у образца pymap только для чтения).
            s.select("Sent").await.unwrap();
            let uid = *s.uid_search("HEADER Message-ID \"d1@example.com\"").await.unwrap().iter().next().unwrap();
            move_to(&mut s, &server, "Sent", uid, "INBOX").await.unwrap();
            assert!(!has_message_id(&mut s, &server, "Sent", "d1@example.com").await.unwrap());
            assert!(has_message_id(&mut s, &server, "INBOX", "d1@example.com").await.unwrap());
            s.select("INBOX").await.unwrap();
            let uid = *s.uid_search("HEADER Message-ID \"d1@example.com\"").await.unwrap().iter().next().unwrap();
            expunge(&mut s, &server, "INBOX", uid).await.unwrap();
            assert!(!has_message_id(&mut s, &server, "INBOX", "d1@example.com").await.unwrap());

            // Поиск по тексту на сервере: латиница — в кавычках, кириллица — литералом (у pymap есть LITERAL+).
            let ru = "From: a@example.com\r\nSubject: test\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nОтчёты за ноябрь во вложении\r\n";
            append(&mut s, &server, "INBOX", "(\\Seen)", ru.as_bytes()).await.unwrap();
            let words = crate::search::server_words;
            assert_eq!(search_text(&mut s, &server, "INBOX", &words("отчётов")).await.unwrap().len(), 1);
            assert_eq!(search_text(&mut s, &server, "INBOX", &words("ноябрь вложение")).await.unwrap().len(), 1);
            assert!(search_text(&mut s, &server, "INBOX", &words("декабрь")).await.unwrap().is_empty());
            assert!(!search_text(&mut s, &server, "INBOX", &words("Important")).await.unwrap().is_empty());
        });
    }
}
