//! Рассылки. Письмо рассылки узнаётся по заголовкам: List-Id, List-Unsubscribe или Precedence: bulk / list.
//! Такие письма «Ящик» держит отдельно от личных — в папке «Рассылки», без уведомлений (настройка).
//!
//! Отписка — по List-Unsubscribe: одним запросом, если рассылка это умеет (RFC 8058: List-Unsubscribe-Post:
//! List-Unsubscribe=One-Click, и только по https), иначе письмом на её адрес (mailto:) или на её странице.

use mail_parser::Message;
use std::time::Duration;

/// Что известно о рассылке письма.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct List {
    /// Имя рассылки (из List-Id, а без него — домен отправителя); `None` — письмо личное.
    pub name: Option<String>,
    /// Заголовок List-Unsubscribe как есть.
    pub unsubscribe: Option<String>,
    /// Можно отписаться одним запросом (RFC 8058).
    pub one_click: bool,
}

/// Значение заголовка как есть, одной строкой (строки продолжения склеены).
fn raw(m: &Message, name: &str) -> Option<String> {
    m.header_raw(name).map(|v| v.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|v| !v.is_empty())
}

/// Рассылка ли письмо и как от неё отписаться — по разобранным заголовкам; `from` — адрес отправителя.
pub fn of(m: &Message, from: &str) -> List {
    let unsubscribe = raw(m, "List-Unsubscribe");
    let post = raw(m, "List-Unsubscribe-Post").unwrap_or_default().to_ascii_lowercase();
    let bulk = raw(m, "Precedence").is_some_and(|p| {
        let p = p.to_ascii_lowercase();
        p.contains("bulk") || p.contains("list")
    });
    // List-Id: «"Ozon news" <news.ozon.ru>» → «Ozon news» (имя бывает и закодированным); без имени — «news.ozon.ru».
    let id = m.list_id().as_address().and_then(|a| a.first()).and_then(|a| {
        let name = a.name().map(|n| n.trim().trim_matches('"').trim()).filter(|n| !n.is_empty());
        name.or_else(|| a.address().map(str::trim).filter(|n| !n.is_empty())).map(str::to_string)
    });
    let name = match id {
        Some(id) => Some(id.chars().filter(|c| !c.is_control()).take(100).collect()),
        None if unsubscribe.is_some() || bulk => from.rsplit_once('@').map(|(_, d)| d.trim().to_lowercase()).filter(|d| !d.is_empty()),
        None => None,
    };
    let one_click = post.contains("list-unsubscribe=one-click") && unsubscribe.as_deref().is_some_and(|u| links(u).iter().any(|l| public_https(l)));
    List { name, unsubscribe, one_click }
}

/// Сайт ссылки https: имя в нижнем регистре и порт. Ссылки с именем и паролем перед сайтом и с адресом IPv6 —
/// `None`.
fn site(url: &str) -> Option<(String, u16)> {
    let rest = url.get(..8).filter(|p| p.eq_ignore_ascii_case("https://")).map(|_| &url[8..])?;
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or("");
    if authority.contains('@') || authority.starts_with('[') {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (authority, 443),
    };
    Some((host.trim_end_matches('.').to_ascii_lowercase(), port))
}

/// Ссылка https на сайт в интернете: не адрес в локальной сети и не сам компьютер — туда «Ящик» сам запросов
/// не отправляет (ссылку мог подставить кто угодно, приславший письмо).
pub fn public_https(url: &str) -> bool {
    let Some((host, _)) = site(url) else { return false };
    // Адрес числами — в любой записи (127.0.0.1, 0x7f.1, 2130706433) — не сайт.
    let numeric = |l: &str| !l.is_empty() && (l.chars().all(|c| c.is_ascii_digit()) || l.strip_prefix("0x").is_some_and(|h| h.chars().all(|c| c.is_ascii_hexdigit())));
    if !host.contains('.') || host.split('.').all(numeric) {
        return false;
    }
    ![".local", ".localhost", ".internal", ".lan", ".home", ".corp", ".home.arpa"].iter().any(|s| host.ends_with(s))
}

/// Адрес в локальной сети или самого компьютера.
fn local_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified() || v4.is_broadcast() || o[0] == 0 || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            v6.is_loopback() || v6.is_unspecified() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80 || v6.to_ipv4_mapped().is_some_and(|v4| local_ip(IpAddr::V4(v4)))
        }
    }
}

/// Ссылки из List-Unsubscribe: «<mailto:…>, <https://…>».
fn links(unsub: &str) -> Vec<String> {
    unsub.split(',').filter_map(|p| p.trim().strip_prefix('<').and_then(|t| t.strip_suffix('>')).map(|t| t.trim().to_string())).filter(|l| !l.is_empty()).collect()
}

/// Как отписаться.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsubscribe {
    /// Одним запросом POST по этой ссылке.
    OneClick(String),
    /// Письмом: кому, тема, текст.
    Mail { to: String, subject: String, body: String },
    /// На странице рассылки.
    Web(String),
}

/// Способы отписаться — от лучшего: одним запросом (если рассылка это умеет), письмом, на странице.
pub fn ways(unsub: &str, one_click: bool) -> Vec<Unsubscribe> {
    let all = links(unsub);
    let lower = |l: &String| l.to_ascii_lowercase();
    let https = all.iter().find(|l| lower(l).starts_with("https://")).cloned();
    let mut out = Vec::new();
    if one_click {
        if let Some(url) = all.iter().find(|l| public_https(l)) {
            out.push(Unsubscribe::OneClick(url.clone()));
        }
    }
    if let Some(m) = all.iter().find(|l| lower(l).starts_with("mailto:")) {
        let rest = &m[7..];
        let (addr, query) = rest.split_once('?').unwrap_or((rest, ""));
        let mut subject = String::from("unsubscribe");
        let mut body = String::from("unsubscribe");
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                match k.to_ascii_lowercase().as_str() {
                    "subject" if !v.is_empty() => subject = decode(v),
                    "body" if !v.is_empty() => body = decode(v),
                    _ => {}
                }
            }
        }
        let to = decode(addr);
        if to.contains('@') && !to.contains([',', ';', '<', '>']) {
            out.push(Unsubscribe::Mail { to, subject, body });
        }
    }
    if let Some(url) = https.or_else(|| all.iter().find(|l| lower(l).starts_with("http://")).cloned()) {
        out.push(Unsubscribe::Web(url));
    }
    out
}

/// Лучший способ отписаться.
pub fn way(unsub: &str, one_click: bool) -> Option<Unsubscribe> {
    ways(unsub, one_click).into_iter().next()
}

/// %XX и «+» в ссылке mailto: — как текст.
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                match u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 3;
                        continue;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Отписаться одним запросом: POST «List-Unsubscribe=One-Click» (RFC 8058), только по https, без cookies
/// и без переходов по перенаправлениям — ответ без ошибки значит, что запрос принят.
pub fn one_click(url: &str) -> Result<(), String> {
    let refused = || "Отписка одним запросом — только по защищённой ссылке на сайт в интернете".to_string();
    let (host, port) = site(url).filter(|_| public_https(url)).ok_or_else(refused)?;
    // Имя сайта может вести и в локальную сеть — туда тоже нет.
    use std::net::ToSocketAddrs;
    let addrs: Vec<_> = (host.as_str(), port).to_socket_addrs().map_err(|e| format!("Сайт рассылки не найден: {e}"))?.collect();
    if addrs.is_empty() || addrs.iter().any(|a| local_ip(a.ip())) {
        return Err(refused());
    }
    post(url, true)
}

fn post(url: &str, https_only: bool) -> Result<(), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).https_only(https_only).max_redirects(0).user_agent("Yashik").build().into();
    agent
        .post(url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send("List-Unsubscribe=One-Click")
        .map(|_| ())
        .map_err(|e| format!("Рассылка не приняла отписку: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEWS: &[u8] = b"From: Ozon <news@ozon.ru>\r\nList-Id: \"Ozon news\" <news.ozon.ru>\r\nList-Unsubscribe: <mailto:unsub@ozon.ru?subject=stop%20please>,\r\n <https://ozon.ru/unsub?u=1>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\nSubject: Sale\r\n\r\nbody\r\n";

    fn list(raw: &[u8], from: &str) -> List {
        of(&mail_parser::MessageParser::default().parse_headers(raw).unwrap(), from)
    }

    #[test]
    fn newsletters_are_recognised() {
        let l = list(NEWS, "news@ozon.ru");
        assert_eq!(l.name.as_deref(), Some("Ozon news"));
        assert!(l.one_click);
        assert_eq!(l.unsubscribe.as_deref(), Some("<mailto:unsub@ozon.ru?subject=stop%20please>, <https://ozon.ru/unsub?u=1>"));
        // Имя рассылки закодировано (RFC 2047); без имени — сам List-Id.
        let ru = list(b"From: news@ozon.ru\r\nList-Id: =?UTF-8?B?0J7Qt9C+0L0g0L3QvtCy0L7RgdGC0Lg=?= <news.ozon.ru>\r\n\r\n", "news@ozon.ru");
        assert_eq!(ru.name.as_deref(), Some("Озон новости"));
        assert_eq!(list(b"List-Id: <news.ozon.ru>\r\n\r\n", "").name.as_deref(), Some("news.ozon.ru"));
        // Без List-Id — по Precedence: имя — домен отправителя.
        let bulk = list(b"From: x@shop.example\r\nPrecedence: bulk\r\n\r\n", "x@Shop.Example");
        assert_eq!(bulk.name.as_deref(), Some("shop.example"));
        assert!(!bulk.one_click);
        // Личное письмо — не рассылка.
        assert_eq!(list(b"From: julia@example.com\r\nSubject: hi\r\n\r\n", "julia@example.com"), List::default());
        // Одним запросом — только на сайт в интернете.
        let lan = list(b"List-Unsubscribe: <https://192.168.1.1/u>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n\r\n", "x@a.example");
        assert!(!lan.one_click);
    }

    #[test]
    fn only_public_sites_get_requests() {
        assert!(public_https("https://ozon.ru/unsub?u=1"));
        assert!(public_https("HTTPS://News.Example:8443/u"));
        for url in [
            "http://ozon.ru/u",
            "https://127.0.0.1/u",
            "https://192.168.1.1/u",
            "https://0x7f.1/u",
            "https://[::1]/u",
            "https://localhost/u",
            "https://router/u",
            "https://nas.local/u",
            "https://user@ozon.ru/u",
            "https://10.0.0.1:443/u",
            "https://box.home.arpa/u",
            "https://ozon.ru:x/u",
        ] {
            assert!(!public_https(url), "{url}");
        }
        use std::net::IpAddr;
        for ip in ["127.0.0.1", "10.1.2.3", "172.16.0.1", "192.168.0.1", "169.254.1.1", "100.64.0.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "::ffff:192.168.1.1"] {
            assert!(local_ip(ip.parse::<IpAddr>().unwrap()), "{ip}");
        }
        for ip in ["93.184.216.34", "2a00:1450:4010:c05::8b"] {
            assert!(!local_ip(ip.parse::<IpAddr>().unwrap()), "{ip}");
        }
    }

    #[test]
    fn best_way_to_unsubscribe() {
        let unsub = list(NEWS, "news@ozon.ru").unsubscribe.unwrap();
        assert_eq!(way(&unsub, true), Some(Unsubscribe::OneClick("https://ozon.ru/unsub?u=1".into())));
        assert_eq!(way(&unsub, false), Some(Unsubscribe::Mail { to: "unsub@ozon.ru".into(), subject: "stop please".into(), body: "unsubscribe".into() }));
        assert_eq!(way("<https://example.com/u>", false), Some(Unsubscribe::Web("https://example.com/u".into())));
        assert_eq!(way("<javascript:alert(1)>", false), None);
        assert_eq!(decode("%D0%BE%D1%82%D0%BF%D0%B8%D1%81%D0%BA%D0%B0+now"), "отписка now");
        assert!(one_click("http://example.com/u").is_err());
        assert!(one_click("https://127.0.0.1/u").is_err());
        // Только способы, которые есть: без https — без отписки одним запросом.
        assert_eq!(ways("<mailto:a@b.c>", true), vec![Unsubscribe::Mail { to: "a@b.c".into(), subject: "unsubscribe".into(), body: "unsubscribe".into() }]);
        assert_eq!(ways("<mailto:a@b.c,x@y.z>", false), vec![]);
    }

    /// Запрос отписки — такой, как требует RFC 8058: POST с телом «List-Unsubscribe=One-Click».
    #[test]
    fn one_click_request() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut c, _) = listener.accept().unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 1024];
            while !String::from_utf8_lossy(&got).contains("One-Click") {
                let n = c.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&buf[..n]);
            }
            // Перенаправление на страницу «вы отписаны» — не ошибка, но по нему не ходим.
            c.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/done\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            String::from_utf8_lossy(&got).into_owned()
        });
        post(&format!("http://127.0.0.1:{port}/unsub?u=1"), false).unwrap();
        let req = server.join().unwrap();
        assert!(req.starts_with("POST /unsub?u=1 HTTP/1.1"), "{req}");
        assert!(req.to_ascii_lowercase().contains("content-type: application/x-www-form-urlencoded"), "{req}");
        assert!(req.ends_with("List-Unsubscribe=One-Click"), "{req}");
        assert!(!req.to_ascii_lowercase().contains("cookie"));
    }
}
