//! Серверы «другой» почты — по адресу, без ручного ввода. По порядку:
//!
//! 1. у самой почтовой службы: `autoconfig.домен` и `домен/.well-known/autoconfig` (формат Thunderbird);
//! 2. в базе почтовых служб Thunderbird (ISPDB, autoconfig.thunderbird.net) — она узнаёт только домен;
//! 3. догадка: `imap.домен` и `mail.домен` (порт 993), `smtp.домен` и `mail.домен` (порт 465) — тот, что
//!    ответил по TLS с верным сертификатом.
//!
//! «Ящик» подключается только по TLS сразу (993, 465): шифрование не должно зависеть от того, что ответит
//! сервер. Если настройки предлагают только STARTTLS (143, 587), пробуется тот же сервер на порте с TLS.

use crate::account::Server;
use crate::imap;
use quick_xml::events::Event;
use std::time::Duration;

/// Что нашлось: серверы и имя для входа.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub imap: Server,
    pub smtp: Server,
    /// Имя для входа: обычно адрес, у некоторых служб — часть до «@».
    pub login: String,
    /// Откуда настройки — для подсказки на экране.
    pub source: Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Настройки опубликовала сама почтовая служба.
    Provider,
    /// Из базы Thunderbird.
    Ispdb,
    /// Догадка по имени домена, проверенная соединением.
    Guess,
}

fn domain(email: &str) -> Option<String> {
    let d = email.trim().rsplit_once('@')?.1.trim().trim_end_matches('.').to_lowercase();
    (!d.is_empty() && d.contains('.') && d.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')).then_some(d)
}

/// Где искать настройки — по порядку.
pub fn urls(email: &str) -> Vec<(String, Source)> {
    let Some(d) = domain(email) else { return Vec::new() };
    let e = email.trim().replace('+', "%2B").replace('@', "%40");
    vec![
        (format!("https://autoconfig.{d}/mail/config-v1.1.xml?emailaddress={e}"), Source::Provider),
        (format!("https://{d}/.well-known/autoconfig/mail/config-v1.1.xml?emailaddress={e}"), Source::Provider),
        (format!("https://autoconfig.thunderbird.net/v1.1/{d}"), Source::Ispdb),
    ]
}

#[derive(Debug, Default, Clone)]
struct Entry {
    kind: String,
    host: String,
    port: u16,
    socket: String,
    user: String,
}

/// Настройки из XML (формат Thunderbird clientConfig). Подходящий IMAP и SMTP — с TLS сразу, а если
/// есть только STARTTLS — тот же сервер на порте 993 / 465.
pub fn parse(xml: &str, email: &str, source: Source) -> Option<Found> {
    let mut reader = quick_xml::Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut entries: Vec<Entry> = Vec::new();
    let mut current: Option<Entry> = None;
    let mut field = String::new();
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) => {
                let name = e.local_name().as_ref().to_string();
                if name == "incomingServer" || name == "outgoingServer" {
                    let kind = e.attributes().flatten().find(|a| a.key.as_ref() == "type").map(|a| a.value.to_lowercase()).unwrap_or_default();
                    current = Some(Entry { kind, ..Default::default() });
                } else {
                    field = name;
                }
            }
            Event::Text(t) => {
                if let Some(c) = current.as_mut() {
                    let raw = t.xml10_content();
                    let text = quick_xml::escape::unescape(&raw).map(|c| c.trim().to_string()).unwrap_or_else(|_| raw.trim().to_string());
                    match field.as_str() {
                        "hostname" => c.host = text.to_lowercase(),
                        "port" => c.port = text.parse().unwrap_or(0),
                        "socketType" => c.socket = text.to_uppercase(),
                        "username" => c.user = text,
                        _ => {}
                    }
                }
            }
            Event::End(e) => {
                let name = e.local_name();
                if name.as_ref() == "incomingServer" || name.as_ref() == "outgoingServer" {
                    entries.extend(current.take());
                }
                field.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let pick = |kind: &str, tls_port: u16| -> Option<(Server, String)> {
        let list: Vec<&Entry> = entries.iter().filter(|e| e.kind == kind && !e.host.is_empty() && valid_host(&e.host)).collect();
        let e = list.iter().find(|e| e.socket == "SSL").or_else(|| list.first())?;
        let port = if e.socket == "SSL" && e.port != 0 { e.port } else { tls_port };
        Some((Server::new(&e.host, port), e.user.clone()))
    };
    let (imap, user) = pick("imap", 993)?;
    let (smtp, _) = pick("smtp", 465)?;
    let local = email.trim().split('@').next().unwrap_or_default();
    let d = domain(email).unwrap_or_default();
    let login = if user.is_empty() { email.trim().to_string() } else { user.replace("%EMAILADDRESS%", email.trim()).replace("%EMAILLOCALPART%", local).replace("%EMAILDOMAIN%", &d) };
    Some(Found { imap, smtp, login, source })
}

/// Имя сервера без схемы, пути и пробелов — то, что можно подставить в соединение.
fn valid_host(host: &str) -> bool {
    host.contains('.') && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// Загрузить настройки по адресу (HTTPS, без перехода на HTTP). Не нашлось или нет связи — `None`.
fn fetch(url: &str) -> Option<String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .https_only(true)
        .user_agent("Yashik")
        .build()
        .into();
    let mut response = agent.get(url).call().ok()?;
    response.body_mut().with_config().limit(256 * 1024).read_to_string().ok()
}

/// Найти серверы для адреса. Ошибка — что сказать человеку.
pub async fn find(email: &str) -> Result<Found, String> {
    let Some(d) = domain(email) else { return Err("Похоже, в адресе ошибка: нужен вид имя@домен.ru".into()) };
    for (url, source) in urls(email) {
        let text = tokio::task::spawn_blocking(move || fetch(&url)).await.ok().flatten();
        if let Some(found) = text.and_then(|xml| parse(&xml, email, source)) {
            return Ok(found);
        }
    }
    // Догадка: сервер, который ответил по TLS с верным сертификатом.
    let imap = first_alive(&[Server::new(&format!("imap.{d}"), 993), Server::new(&format!("mail.{d}"), 993)]).await;
    let smtp = first_alive(&[Server::new(&format!("smtp.{d}"), 465), Server::new(&format!("mail.{d}"), 465)]).await;
    match (imap, smtp) {
        (Some(imap), Some(smtp)) => Ok(Found { imap, smtp, login: email.trim().to_string(), source: Source::Guess }),
        _ => Err(format!(
            "Не нашёл настройки почты для {d}. Если она на Яндекс 360 — выберите «Яндекс», на Google Workspace — «Gmail», \
             на VK WorkSpace — «Mail.ru»; иначе впишите серверы IMAP и SMTP из инструкции вашей почты."
        )),
    }
}

async fn first_alive(servers: &[Server]) -> Option<Server> {
    for s in servers {
        if let Ok(Ok(_)) = tokio::time::timeout(Duration::from_secs(8), imap::connect(s, imap::mozilla_roots())).await {
            return Some(s.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Как у настоящих служб: IMAP с TLS и со STARTTLS, SMTP только со STARTTLS, вход — частью адреса.
    const XML: &str = r#"<?xml version="1.0"?>
<clientConfig version="1.1">
  <emailProvider id="example.org">
    <domain>example.org</domain>
    <incomingServer type="pop3"><hostname>pop.example.org</hostname><port>995</port><socketType>SSL</socketType></incomingServer>
    <incomingServer type="imap"><hostname>imap.example.org</hostname><port>143</port><socketType>STARTTLS</socketType><username>%EMAILLOCALPART%</username></incomingServer>
    <incomingServer type="imap"><hostname>IMAP.Example.org</hostname><port>993</port><socketType>SSL</socketType><username>%EMAILLOCALPART%</username></incomingServer>
    <outgoingServer type="smtp"><hostname>smtp.example.org</hostname><port>587</port><socketType>STARTTLS</socketType><username>%EMAILADDRESS%</username></outgoingServer>
  </emailProvider>
</clientConfig>"#;

    #[test]
    fn settings_from_xml_prefer_tls() {
        let f = parse(XML, "ivan.petrov@example.org", Source::Ispdb).unwrap();
        assert_eq!(f.imap, Server::new("imap.example.org", 993));
        // Только STARTTLS (587) — тот же сервер, порт с TLS сразу.
        assert_eq!(f.smtp, Server::new("smtp.example.org", 465));
        assert_eq!(f.login, "ivan.petrov");
        assert_eq!(f.source, Source::Ispdb);
        // Без IMAP или SMTP — не подходит; мусор — тоже.
        assert!(parse(&XML.replace("type=\"smtp\"", "type=\"x\""), "a@example.org", Source::Ispdb).is_none());
        assert!(parse("<html>404</html>", "a@example.org", Source::Ispdb).is_none());
        assert!(parse(&XML.replace("smtp.example.org", "https://evil/x"), "a@example.org", Source::Ispdb).is_none());
    }

    #[test]
    fn where_to_look() {
        let u = urls("Ivan+mail@Example.ORG");
        assert_eq!(u[0].0, "https://autoconfig.example.org/mail/config-v1.1.xml?emailaddress=Ivan%2Bmail%40Example.ORG");
        assert_eq!(u[2], ("https://autoconfig.thunderbird.net/v1.1/example.org".to_string(), Source::Ispdb));
        assert!(urls("не адрес").is_empty());
        assert!(urls("a@exa mple.org").is_empty());
    }
}
