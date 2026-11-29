//! Новое письмо, ответ, пересылка, черновик: сборка письма (mail-builder) и отправка через SMTP (lettre).
//!
//! Отправка — только шифрованная: TLS сразу (порт 465), сертификат по корням Mozilla. Скрытая копия
//! уходит только в конверт SMTP — в заголовках отправленного письма её нет; в черновике она остаётся.

use crate::account::{self, Account};
use crate::imap::Error;
use crate::letter::{Letter, Person};
use lettre::address::Envelope;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Письмо в работе — так его видит экран.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// Номер ящика, от которого письмо (адрес в нижнем регистре).
    pub account: String,
    /// Адреса через запятую: «Юлия <julia@example.com>, ivan@example.com».
    pub to: String,
    #[serde(default)]
    pub cc: String,
    #[serde(default)]
    pub bcc: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub body: String,
    /// Ответ на письмо — его Message-ID (без угловых скобок) и цепочка.
    #[serde(default)]
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub references: Vec<String>,
    /// Письмо, вложения которого пересылаются (номер в базе).
    #[serde(default)]
    pub forward: Option<i64>,
    /// Ответ на письмо (номер в базе) — после отправки ему ставится отметка «отвечено».
    #[serde(default)]
    pub answers: Option<i64>,
    /// Черновик (номер в базе), который заменяет это письмо: после сохранения или отправки он стирается.
    #[serde(default)]
    pub replaces: Option<i64>,
    /// Зашифровать письмо: у всех получателей должны быть ключи.
    #[serde(default)]
    pub encrypt: bool,
    /// Оформленный текст (HTML из редактора): письмо уходит и с ним, и простым текстом (`body` при этом не
    /// нужен — текст получается из HTML).
    #[serde(default)]
    pub html: Option<String>,
    /// Вложения: файлы в базе (`files.rs`) — добавленные, а у пересылки и черновика — их собственные.
    #[serde(default)]
    pub files: Vec<crate::files::FileRef>,
}

/// HTML нового письма — только оформление текста: абзацы, выделение, списки, цитаты, ссылки. Остальное
/// (скрипты, стили, картинки из сети) убирается.
pub fn clean_html(html: &str) -> String {
    let mut b = ammonia::Builder::empty();
    b.add_tags(["p", "br", "div", "b", "strong", "i", "em", "u", "s", "strike", "ul", "ol", "li", "a", "blockquote", "pre", "code", "h1", "h2", "h3", "hr"])
        .add_tag_attributes("a", ["href"])
        .url_schemes(["http", "https", "mailto"].into_iter().collect())
        .link_rel(Some("noopener noreferrer"));
    b.clean(html).to_string()
}

/// Текст из HTML нового письма: абзацы — строками, список — «• » и «1. », цитата — «> », ссылка — «текст
/// (адрес)».
pub fn html_text(html: &str) -> String {
    struct Lines {
        done: Vec<(usize, String)>,
        cur: String,
        cur_quote: usize,
        quote: usize,
    }
    impl Lines {
        fn push(&mut self, text: &str) {
            if self.cur.is_empty() {
                self.cur_quote = self.quote;
            }
            self.cur.push_str(text);
        }
        /// Перевод строки (<br>): строка заканчивается, даже пустая.
        fn br(&mut self) {
            let q = if self.cur.is_empty() { self.quote } else { self.cur_quote };
            self.done.push((q, std::mem::take(&mut self.cur).trim_end().to_string()));
        }
        /// Граница блока: начатая строка заканчивается.
        fn block(&mut self) {
            if !self.cur.trim().is_empty() {
                self.br();
            } else {
                self.cur.clear();
            }
        }
        fn blank(&mut self) {
            self.block();
            self.done.push((self.quote, String::new()));
        }
    }
    let clean = clean_html(html);
    let mut l = Lines { done: Vec::new(), cur: String::new(), cur_quote: 0, quote: 0 };
    let mut lists: Vec<(bool, usize)> = Vec::new();
    let mut href: Vec<Option<String>> = Vec::new();
    let mut link_text = String::new();
    let mut rest = clean.as_str();
    while !rest.is_empty() {
        if let Some(stripped) = rest.strip_prefix('<') {
            let end = stripped.find('>').map_or(stripped.len(), |p| p + 1);
            let tag = &stripped[..end.saturating_sub(1)];
            rest = &stripped[end.min(stripped.len())..];
            let closing = tag.starts_with('/');
            let name = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
            match (name.as_str(), closing) {
                ("br", _) => l.br(),
                ("p" | "h1" | "h2" | "h3", true) => l.blank(),
                ("p" | "div" | "h1" | "h2" | "h3" | "pre" | "li", _) => l.block(),
                ("hr", _) => {
                    l.block();
                    l.push("----------");
                    l.block();
                }
                ("blockquote", false) => {
                    l.block();
                    l.quote += 1;
                }
                ("blockquote", true) => {
                    l.block();
                    l.quote = l.quote.saturating_sub(1);
                }
                ("ul" | "ol", false) => {
                    l.block();
                    lists.push((name == "ol", 0));
                }
                ("ul" | "ol", true) => {
                    l.block();
                    lists.pop();
                }
                _ => {}
            }
            if name == "li" && !closing {
                let depth = lists.len().saturating_sub(1);
                let mark = match lists.last_mut() {
                    Some((true, n)) => {
                        *n += 1;
                        format!("{n}. ")
                    }
                    _ => "• ".to_string(),
                };
                l.push(&format!("{}{mark}", "  ".repeat(depth)));
            }
            if name == "a" && !closing {
                href.push(tag.split("href=\"").nth(1).and_then(|r| r.split('"').next()).map(entities));
                link_text.clear();
            }
            if name == "a" && closing {
                if let Some(Some(h)) = href.pop() {
                    let shown = link_text.trim();
                    let bare = h.strip_prefix("mailto:").unwrap_or(&h);
                    if !shown.is_empty() && shown != bare && shown != h {
                        l.push(&format!(" ({bare})"));
                    }
                }
            }
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            // Переводы строк в HTML — просто пробелы.
            let text = entities(&rest[..end]).replace(['\n', '\r'], " ");
            rest = &rest[end..];
            if !href.is_empty() {
                link_text.push_str(&text);
            }
            if !(l.cur.is_empty() && text.trim().is_empty()) {
                l.push(&text);
            }
        }
    }
    l.block();
    // Строки с «> » по уровню цитаты; не больше одной пустой строки подряд.
    let mut out: Vec<String> = Vec::new();
    for (q, text) in l.done {
        let mut line = format!("{}{}", "> ".repeat(q), text.trim_start()).trim_end().to_string();
        // Разделитель подписи — «-- » с пробелом (RFC 3676).
        if line == "--" {
            line.push(' ');
        }
        if line.is_empty() && out.last().is_none_or(|p| p.is_empty()) {
            continue;
        }
        out.push(line);
    }
    while out.last().is_some_and(|x| x.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

/// Сущности HTML, которые оставляет ammonia.
fn entities(s: &str) -> String {
    s.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

/// HTML письма: оформление — и в почтовых программах без стилей письма читается так же.
fn html_document(body: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head><body><div style=\"font-family: Arial, sans-serif; font-size: 15px; line-height: 1.5\">{body}</div></body></html>"
    )
}

/// Адреса из строки «Имя <адрес>, адрес; …». Пустая строка — пустой список.
pub fn parse_addresses(s: &str) -> Result<Vec<Person>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut angle = false;
    let mut flush = |cur: &mut String| -> Result<(), String> {
        let item = cur.trim().to_string();
        cur.clear();
        if item.is_empty() {
            return Ok(());
        }
        let (name, addr) = match (item.rfind('<'), item.rfind('>')) {
            (Some(a), Some(b)) if a < b => (item[..a].trim().trim_matches('"').trim().to_string(), item[a + 1..b].trim().to_string()),
            _ => (String::new(), item.trim_matches('"').to_string()),
        };
        if !account::looks_like_email(&addr) {
            return Err(format!("Не похоже на адрес: «{item}»"));
        }
        out.push(Person { name, addr });
        Ok(())
    };
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            '<' => {
                angle = true;
                cur.push(c);
            }
            '>' => {
                angle = false;
                cur.push(c);
            }
            ',' | ';' | '\n' if !quoted && !angle => flush(&mut cur)?,
            _ => cur.push(c),
        }
    }
    flush(&mut cur)?;
    Ok(out)
}

/// Номер нового письма: случайный, с доменом ящика.
pub fn new_message_id(account: &Account) -> String {
    let domain = account.email.rsplit_once('@').map(|(_, d)| d.to_string()).unwrap_or_else(|| "yashik.local".into());
    format!("{}@{}", crate::new_id().unwrap_or_else(|_| "0".repeat(16)), domain)
}

/// Готовое письмо: байты для отправки или для папки и кому оно уходит.
pub struct Built {
    pub raw: Vec<u8>,
    pub message_id: String,
    /// Все получатели, включая скрытую копию, — для конверта SMTP.
    pub recipients: Vec<String>,
}

/// Шифрование письма и заголовок Autocrypt.
#[derive(Default)]
pub struct Crypt {
    /// Заголовок Autocrypt своего ключа: по нему собеседник сможет писать зашифрованно.
    pub autocrypt: Option<String>,
    /// Зашифровать: кому и чьим ключом подписать.
    pub lock: Option<crate::crypt::Lock>,
}

/// Собрать письмо. `for_send` — для отправки: без заголовка «Скрытая копия» и только с получателями.
pub fn build(account: &Account, d: &Draft, files: &[(String, String, Vec<u8>)], for_send: bool, date: i64, crypt: &Crypt) -> Result<Built, String> {
    build_with(account, d, files, for_send, date, new_message_id(account), crypt)
}

/// Письмо для отправки и его копия для «Отправленных» (со скрытой копией) — с одним Message-ID и датой:
/// ответы на письмо найдут копию, а проверка «положил ли сервер копию сам» узнает её.
pub fn build_both(account: &Account, d: &Draft, files: &[(String, String, Vec<u8>)], date: i64, crypt: &Crypt) -> Result<(Built, Vec<u8>), String> {
    let id = new_message_id(account);
    let send = build_with(account, d, files, true, date, id.clone(), crypt)?;
    let copy = build_with(account, d, files, false, date, id, crypt)?.raw;
    Ok((send, copy))
}

/// Тема зашифрованного письма снаружи: настоящая — внутри (защищённые заголовки).
pub const HIDDEN_SUBJECT: &str = "...";

fn build_with(account: &Account, d: &Draft, files: &[(String, String, Vec<u8>)], for_send: bool, date: i64, message_id: String, crypt: &Crypt) -> Result<Built, String> {
    use mail_builder::headers::{content_type::ContentType, raw::Raw};
    use mail_builder::mime::MimePart;
    let to = parse_addresses(&d.to)?;
    let cc = parse_addresses(&d.cc)?;
    let bcc = parse_addresses(&d.bcc)?;
    if for_send && to.is_empty() && cc.is_empty() && bcc.is_empty() {
        return Err("Кому отправить? Впишите адрес".into());
    }
    let list = |people: &[Person]| -> Vec<(String, String)> { people.iter().map(|p| (p.name.clone(), p.addr.clone())).collect() };
    // Адреса, тема, дата и цепочка: у зашифрованного письма — и снаружи (с темой «...»), и внутри.
    let heads = |subject: String, with_bcc: bool| {
        let mut m = mail_builder::MessageBuilder::new().from((account.name.clone(), account.email.clone())).subject(subject).date(date).message_id(message_id.clone());
        if !to.is_empty() {
            m = m.to(list(&to));
        }
        if !cc.is_empty() {
            m = m.cc(list(&cc));
        }
        if with_bcc && !bcc.is_empty() {
            m = m.bcc(list(&bcc));
        }
        if let Some(id) = d.in_reply_to.as_ref().filter(|s| !s.is_empty()) {
            m = m.in_reply_to(id.clone());
        }
        if !d.references.is_empty() {
            m = m.references(d.references.clone());
        }
        m
    };
    // Оформленное письмо — HTML и текст из него (для программ без HTML и для поиска); простое — только текст.
    let html = d.html.as_deref().map(clean_html).filter(|h| !html_text(h).is_empty() || h.contains("<a"));
    let text = match &html {
        Some(h) => html_text(h),
        None => d.body.replace("\r\n", "\n"),
    };
    let html = html.map(|h| html_document(&h));
    let mut m = match &crypt.lock {
        None => {
            let mut m = heads(d.subject.trim().to_string(), !for_send).text_body(text);
            if let Some(h) = html {
                m = m.html_body(h);
            }
            for (name, mime, data) in files {
                m = m.attachment(mime.clone(), name.clone(), data.clone());
            }
            m
        }
        Some(lock) => {
            // Внутри — всё письмо; protected-headers="v1": тема и адреса внутри — настоящие.
            let protected = |ct: &'static str| ContentType::new(ct).attribute("protected-headers", "v1");
            let content = |text: String, html: Option<String>, top: bool| match html {
                Some(h) => {
                    let ct = if top { protected("multipart/alternative") } else { ContentType::new("multipart/alternative") };
                    MimePart::new(ct, vec![MimePart::new("text/plain", text), MimePart::new("text/html", h)])
                }
                None if top => MimePart::new(ContentType::new("text/plain").attribute("charset", "utf-8").attribute("protected-headers", "v1"), text),
                None => MimePart::new("text/plain", text),
            };
            let body = if files.is_empty() {
                content(text, html, true)
            } else {
                let mut parts = vec![content(text, html, false)];
                for (name, mime, data) in files {
                    parts.push(MimePart::new(mime.clone(), data.clone()).attachment(name.clone()));
                }
                MimePart::new(protected("multipart/mixed"), parts)
            };
            let inner = heads(d.subject.trim().to_string(), false).body(body).write_to_vec().map_err(|e| format!("письмо не собралось: {e}"))?;
            let armored = crate::crypt::encrypt(&inner, lock)?.replace("\r\n", "\n").replace('\n', "\r\n");
            let version = MimePart::new("application/pgp-encrypted", b"Version: 1\r\n".to_vec()).header("Content-Description", Raw::new("PGP/MIME version identification")).transfer_encoding("7bit");
            let data = MimePart::new(ContentType::new("application/octet-stream").attribute("name", "encrypted.asc"), armored)
                .header("Content-Description", Raw::new("OpenPGP encrypted message"))
                .header("Content-Disposition", ContentType::new("inline").attribute("filename", "encrypted.asc"))
                .transfer_encoding("7bit");
            heads(HIDDEN_SUBJECT.to_string(), !for_send).body(MimePart::new(ContentType::new("multipart/encrypted").attribute("protocol", "application/pgp-encrypted"), vec![version, data]))
        }
    };
    if let Some(value) = &crypt.autocrypt {
        m = m.header("Autocrypt", Raw::new(value.clone()));
    }
    let raw = m.write_to_vec().map_err(|e| format!("письмо не собралось: {e}"))?;
    let recipients = to.iter().chain(&cc).chain(&bcc).map(|p| p.addr.clone()).collect();
    Ok(Built { raw, message_id, recipients })
}

fn me(account: &Account, p: &Person) -> bool {
    p.addr.eq_ignore_ascii_case(&account.email)
}

fn lines(people: &[Person]) -> String {
    people.iter().map(Person::line).collect::<Vec<_>>().join(", ")
}

fn with_prefix(prefix: &str, subject: &str) -> String {
    let s = subject.trim();
    let lower = s.to_lowercase();
    let has = match prefix {
        "Re" => lower.starts_with("re:") || lower.starts_with("ответ:"),
        _ => lower.starts_with("fwd:") || lower.starts_with("fw:"),
    };
    if has {
        s.to_string()
    } else {
        format!("{prefix}: {s}")
    }
}

/// Цитата: строки исходного письма с «> » и строка, кто и когда писал.
fn quote(letter: &Letter) -> String {
    let who = if letter.from.name.is_empty() { letter.from.addr.clone() } else { format!("{} <{}>", letter.from.name, letter.from.addr) };
    let when = if letter.date_text.is_empty() { String::new() } else { format!("{}, ", letter.date_text) };
    let body: Vec<String> = letter.text.lines().map(|l| if l.starts_with('>') { format!(">{l}") } else { format!("> {l}") }).collect();
    format!("\n\n{when}{who} пишет:\n{}\n", body.join("\n"))
}

/// Ответ на письмо `id`: кому — Reply-To или отправителю; всем — ещё получателям и копии, кроме себя.
pub fn reply(letter: &Letter, account: &Account, id: i64, all: bool) -> Draft {
    let target: Vec<Person> = if letter.reply_to.is_empty() { vec![letter.from.clone()] } else { letter.reply_to.clone() };
    let mut cc = Vec::new();
    if all {
        for p in letter.to.iter().chain(&letter.cc) {
            if !me(account, p) && !target.iter().chain(&cc).any(|q: &Person| q.addr.eq_ignore_ascii_case(&p.addr)) {
                cc.push(p.clone());
            }
        }
    }
    let mut references = letter.references.clone();
    if let Some(m) = &letter.message_id {
        references.push(m.clone());
    }
    Draft {
        account: account::id_of(&account.email),
        to: lines(&target),
        cc: lines(&cc),
        subject: with_prefix("Re", &letter.subject),
        body: quote(letter),
        in_reply_to: letter.message_id.clone(),
        references,
        answers: Some(id),
        ..Default::default()
    }
}

/// Пересылка письма `id`: тема «Fwd:», кто, кому и когда писал, текст; вложения письма пересылаются.
pub fn forward(letter: &Letter, account: &Account, id: i64) -> Draft {
    let mut head = vec!["---------- Пересланное письмо ----------".to_string(), format!("От: {}", letter.from.line())];
    if !letter.date_text.is_empty() {
        head.push(format!("Дата: {}", letter.date_text));
    }
    head.push(format!("Тема: {}", letter.subject));
    if !letter.to.is_empty() {
        head.push(format!("Кому: {}", lines(&letter.to)));
    }
    if !letter.cc.is_empty() {
        head.push(format!("Копия: {}", lines(&letter.cc)));
    }
    Draft {
        account: account::id_of(&account.email),
        subject: with_prefix("Fwd", &letter.subject),
        body: format!("\n\n{}\n\n{}\n", head.join("\n"), letter.text),
        forward: Some(id),
        ..Default::default()
    }
}

/// Черновик из письма папки «Черновики»: поля письма — в поля экрана; сохранённый черновик потом заменяется.
pub fn from_draft(letter: &Letter, account: &Account, id: i64) -> Draft {
    Draft {
        account: account::id_of(&account.email),
        to: lines(&letter.to),
        cc: lines(&letter.cc),
        bcc: lines(&letter.bcc),
        subject: letter.subject.clone(),
        body: letter.text.clone(),
        in_reply_to: None,
        references: letter.references.clone(),
        forward: (!letter.attachments.is_empty()).then_some(id),
        replaces: Some(id),
        // Оформленный черновик — с оформлением (свой HTML: «Ящик» его и написал).
        html: letter.html.as_deref().map(clean_html),
        ..Default::default()
    }
}

/// Письмо без заголовка «Скрытая копия» — так его можно отправлять из черновика, не раскрывая скрытых
/// получателей. Строки продолжения заголовка (с пробела) уходят вместе с ним.
pub fn without_bcc(raw: &[u8]) -> Vec<u8> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 2).or_else(|| raw.windows(2).position(|w| w == b"\n\n").map(|p| p + 1)).unwrap_or(raw.len());
    let mut out = Vec::with_capacity(raw.len());
    let mut skipping = false;
    for line in raw[..end].split_inclusive(|b| *b == b'\n') {
        let continuation = line.first().is_some_and(|b| *b == b' ' || *b == b'\t');
        if !continuation {
            skipping = line.len() >= 4 && line[..4].eq_ignore_ascii_case(b"bcc:");
        }
        if !skipping {
            out.extend_from_slice(line);
        }
    }
    out.extend_from_slice(&raw[end..]);
    out
}

/// Отправить через SMTP: TLS сразу, вход по паролю приложения.
pub async fn send(account: &Account, built: &Built) -> Result<(), Error> {
    let transport = AsyncSmtpTransport::<Tokio1Executor>::relay(&account.smtp.host)
        .map_err(|e| Error::Other(format!("сервер отправки {}: {e}", account.smtp.host)))?
        .port(account.smtp.port)
        .credentials(Credentials::new(account.login.clone(), account.password.clone()))
        .timeout(Some(Duration::from_secs(60)))
        .build();
    deliver(&transport, account, built).await
}

/// Отправить через готовый транспорт (в проверках — без шифрования, на свой компьютер).
pub async fn deliver<T: AsyncTransport<Error = lettre::transport::smtp::Error>>(transport: &T, account: &Account, built: &Built) -> Result<(), Error> {
    let from = account.email.parse().map_err(|e| Error::Other(format!("адрес отправителя: {e}")))?;
    let to = built.recipients.iter().map(|r| r.parse()).collect::<Result<Vec<_>, _>>().map_err(|e| Error::Other(format!("адрес получателя: {e}")))?;
    let envelope = Envelope::new(Some(from), to).map_err(|e| Error::Other(format!("конверт письма: {e}")))?;
    transport.send_raw(&envelope, &built.raw).await.map(|_| ()).map_err(|e| smtp_error(account, &e))
}

/// Ошибка отправки: не пустил — `Login`; отказ сервера (5xx: нет такого адреса, письмо слишком большое) —
/// `Other`, повторять бесполезно; остальное (нет связи, сервер занят, 4xx) — `Network`: письмо подождёт связи.
fn smtp_error(account: &Account, e: &lettre::transport::smtp::Error) -> Error {
    let text = e.to_string();
    let code = e.status().map(|c| c.to_string()).unwrap_or_default();
    let host = &account.smtp.host;
    if code.starts_with("535") || code.starts_with("534") || code.starts_with("530") || text.to_lowercase().contains("authentication") {
        Error::Login(format!("Сервер отправки {host} не пустил: {text}. {}", account.provider.login_hint()))
    } else if e.is_permanent() || e.is_client() || e.is_response() {
        Error::Other(format!("Сервер {host} не принял письмо: {text}"))
    } else {
        Error::Network(format!("Письмо не ушло через {host}: {text}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::{Provider, Server};
    use crate::letter;

    fn me() -> Account {
        Account {
            email: "ivan@example.com".into(),
            name: "Иван Петров".into(),
            provider: Provider::Yandex,
            imap: Server::new("imap.example.com", 993),
            smtp: Server::new("smtp.example.com", 465),
            login: "ivan@example.com".into(),
            password: "x".into(),
        }
    }

    #[test]
    fn addresses() {
        let list = parse_addresses("Юлия <julia@example.com>, \"Петров, Иван\" <ivan@example.com>; boss@example.com").unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[1], Person { name: "Петров, Иван".into(), addr: "ivan@example.com".into() });
        assert_eq!(list[2].addr, "boss@example.com");
        assert!(parse_addresses("").unwrap().is_empty());
        assert!(parse_addresses("julia@").is_err());
    }

    #[test]
    fn built_letter_reads_back() {
        let d = Draft {
            account: "ivan@example.com".into(),
            to: "Юлия <julia@example.com>".into(),
            cc: "boss@example.com".into(),
            bcc: "secret@example.com".into(),
            subject: "Отчёт за ноябрь".into(),
            body: "Привет!\nСм. вложение.".into(),
            in_reply_to: Some("m1@example.com".into()),
            references: vec!["m0@example.com".into(), "m1@example.com".into()],
            ..Default::default()
        };
        let files = vec![("отчёт.pdf".to_string(), "application/pdf".to_string(), b"%PDF-1.4\n".to_vec())];
        let sent = build(&me(), &d, &files, true, 1_763_442_000, &Crypt::default()).unwrap();
        assert_eq!(sent.recipients, ["julia@example.com", "boss@example.com", "secret@example.com"]);
        let l = letter::parse(&sent.raw, false);
        assert_eq!(l.subject, "Отчёт за ноябрь");
        assert_eq!(l.from, Person { name: "Иван Петров".into(), addr: "ivan@example.com".into() });
        assert_eq!(l.to[0].name, "Юлия");
        assert!(!String::from_utf8_lossy(&sent.raw).to_lowercase().contains("bcc:"), "скрытая копия не должна попасть в заголовки");
        assert!(l.text.contains("Привет!"));
        assert_eq!(l.attachments[0].name, "отчёт.pdf");
        assert_eq!(l.message_id.as_deref(), Some(sent.message_id.as_str()));
        assert!(sent.message_id.ends_with("@example.com"));
        // Черновик хранит скрытую копию и может быть без получателей.
        let draft = build(&me(), &d, &[], false, 0, &Crypt::default()).unwrap();
        assert!(String::from_utf8_lossy(&draft.raw).to_lowercase().contains("bcc:"));
        assert!(build(&me(), &Draft { subject: "x".into(), ..Default::default() }, &[], false, 0, &Crypt::default()).is_ok());
        assert!(build(&me(), &Draft { subject: "x".into(), ..Default::default() }, &[], true, 0, &Crypt::default()).is_err());
    }

    #[test]
    fn reply_all_and_forward() {
        let raw = b"From: =?UTF-8?B?0K7Qu9C40Y8=?= <julia@example.com>\r\nTo: ivan@example.com, team@example.com\r\nCc: boss@example.com, Ivan@Example.com\r\nSubject: Re: Plan\r\nDate: Wed, 18 Nov 2026 10:00:00 +0500\r\nMessage-ID: <m1@example.com>\r\nReferences: <m0@example.com>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nLine one\r\n> old\r\n";
        let l = letter::parse(raw, false);
        let r = reply(&l, &me(), 7, false);
        assert_eq!((r.to.as_str(), r.cc.as_str(), r.subject.as_str()), ("Юлия <julia@example.com>", "", "Re: Plan"));
        assert_eq!(r.references, ["m0@example.com", "m1@example.com"]);
        assert_eq!(r.in_reply_to.as_deref(), Some("m1@example.com"));
        assert_eq!(r.answers, Some(7));
        assert!(r.body.contains("18.11.2026 10:00, Юлия <julia@example.com> пишет:\n> Line one\n>> old"), "{}", r.body);
        let all = reply(&l, &me(), 7, true);
        assert_eq!(all.cc, "team@example.com, boss@example.com");
        let f = forward(&l, &me(), 7);
        assert_eq!(f.subject, "Fwd: Re: Plan");
        assert!(f.to.is_empty() && f.forward == Some(7));
        assert!(f.body.contains("От: Юлия <julia@example.com>") && f.body.contains("Line one"));
    }

    #[test]
    fn formatted_letter_goes_with_html_and_text() {
        let html = "<div>Привет, Юля!</div><div><br></div><div>Вот <b>план</b>:</div><ul><li>первое</li><li>второе</li></ul><ol><li>раз</li><li>два</li></ol>\
<blockquote>цитата<br>вторая строка</blockquote><div><a href=\"https://example.com\">сайт</a> и <a href=\"mailto:a@b.c\">a@b.c</a></div>\
<script>alert(1)</script><img src=\"https://track.example/x.png\"><p style=\"color:red\" onclick=\"x()\">Абзац</p><p>Ещё</p>";
        assert_eq!(html_text(html), "Привет, Юля!\n\nВот план:\n• первое\n• второе\n1. раз\n2. два\n> цитата\n> вторая строка\nсайт (https://example.com) и a@b.c\nАбзац\n\nЕщё");
        assert_eq!(html_text("<div>Текст</div><div><br></div><div>-- </div><div>Иван</div>"), "Текст\n\n-- \nИван");
        let clean = clean_html(html);
        assert!(!clean.contains("script") && !clean.contains("img") && !clean.contains("onclick") && !clean.contains("style"));
        assert!(clean.contains("<b>план</b>") && clean.contains("<blockquote>"));
        let d = Draft { to: "julia@example.com".into(), subject: "План".into(), html: Some(html.into()), ..Default::default() };
        let sent = build(&me(), &d, &[], true, 1_763_442_000, &Crypt::default()).unwrap();
        let l = letter::parse(&sent.raw, false);
        assert!(l.html.as_deref().is_some_and(|h| h.contains("<b>план</b>")), "{:?}", l.html);
        assert!(l.text.contains("• первое") && l.text.contains("> цитата"));
        assert!(String::from_utf8_lossy(&sent.raw).contains("multipart/alternative"));
        // Черновик с оформлением открывается с ним же.
        let draft = from_draft(&l, &me(), 5);
        assert!(draft.html.as_deref().is_some_and(|h| h.contains("<b>план</b>")));
        // Пустой HTML — простое письмо.
        let plain = build(&me(), &Draft { to: "a@b.c".into(), body: "текст".into(), html: Some("<div><br></div>".into()), ..Default::default() }, &[], true, 0, &Crypt::default()).unwrap();
        assert!(!String::from_utf8_lossy(&plain.raw).contains("text/html"));
    }

    #[test]
    fn bcc_is_removed_before_sending_a_draft() {
        let d = Draft { to: "julia@example.com".into(), bcc: "Тайный Получатель <secret@example.com>, other@example.com".into(), subject: "Тема".into(), body: "текст".into(), ..Default::default() };
        let (_, copy) = build_both(&me(), &d, &[], 1_763_442_000, &Crypt::default()).unwrap();
        assert_eq!(letter::parse(&copy, false).bcc.len(), 2);
        let clean = without_bcc(&copy);
        let l = letter::parse(&clean, false);
        assert!(l.bcc.is_empty());
        assert_eq!((l.subject.as_str(), l.to.len(), l.text.as_str()), ("Тема", 1, "текст"));
        assert!(!String::from_utf8_lossy(&clean).contains("secret@example.com"));
    }

    #[test]
    fn sent_letter_and_its_copy_share_the_message_id() {
        let d = Draft { to: "julia@example.com".into(), bcc: "secret@example.com".into(), subject: "Копия".into(), body: "текст".into(), ..Default::default() };
        let (send, copy) = build_both(&me(), &d, &[], 1_763_442_000, &Crypt::default()).unwrap();
        let copy = letter::parse(&copy, false);
        assert_eq!(copy.message_id.as_deref(), Some(send.message_id.as_str()));
        // Скрытая копия — только в копии для «Отправленных», в письме, которое уходит, её нет.
        assert_eq!(copy.bcc.len(), 1);
        assert!(letter::parse(&send.raw, false).bcc.is_empty());
    }

    /// Отправка на настоящий SMTP-сервер: aiosmtpd (`pip install aiosmtpd`), письма — в папку maildir.
    /// Путь к python с aiosmtpd — в YASHIK_AIOSMTPD; нет — проверка пропускается.
    #[test]
    fn sends_to_a_real_smtp_server() {
        let Ok(python) = std::env::var("YASHIK_AIOSMTPD") else {
            eprintln!("YASHIK_AIOSMTPD не задан — проверка отправки пропущена");
            return;
        };
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let dir = std::env::temp_dir().join(format!("yashik-smtp-{}", crate::new_id().unwrap()));
        let mut child = std::process::Command::new(python)
            .args(["-m", "aiosmtpd", "-n", "-l", &format!("127.0.0.1:{port}"), "-c", "aiosmtpd.handlers.Mailbox", dir.to_str().unwrap()])
            .spawn()
            .expect("aiosmtpd не запустился");
        for _ in 0..100 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let d = Draft { to: "julia@example.com".into(), bcc: "secret@example.com".into(), subject: "Тест отправки".into(), body: "Привет".into(), ..Default::default() };
        let built = build(&me(), &d, &[], true, 1_763_442_000, &Crypt::default()).unwrap();
        let transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous("127.0.0.1").port(port).build();
        let result = crate::imap::tests::rt().block_on(deliver(&transport, &me(), &built));
        std::thread::sleep(Duration::from_millis(300));
        let _ = child.kill();
        let _ = child.wait();
        result.unwrap();
        let new = std::fs::read_dir(dir.join("new")).unwrap().next().unwrap().unwrap().path();
        let got = letter::parse(&std::fs::read(new).unwrap(), false);
        assert_eq!(got.subject, "Тест отправки");
        let _ = std::fs::remove_dir_all(dir);
    }
}
