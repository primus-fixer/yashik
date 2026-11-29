//! Открытое письмо: кто, кому, текст, безопасный HTML и вложения.
//!
//! HTML письма чистится до показа ([`ammonia`]): без скриптов, форм, фреймов и обработчиков событий.
//! Внешние картинки и фоны по умолчанию убраны — по ним отправитель узнаёт, что письмо открыто; картинки,
//! вложенные в само письмо (`cid:`), показываются сразу. Экран показывает HTML в изолированной рамке
//! с запретом любых загрузок, кроме разрешённых картинок.

use base64::Engine;
use mail_parser::{Address, MessageParser, MimeHeaders};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Человек в письме.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Person {
    pub name: String,
    pub addr: String,
}

impl Person {
    /// «Имя <адрес>» или просто адрес — для полей «Кому».
    pub fn line(&self) -> String {
        if self.name.is_empty() {
            self.addr.clone()
        } else {
            format!("{} <{}>", self.name, self.addr)
        }
    }
}

/// Вложение: номер — по порядку вложений письма.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Attachment {
    pub index: usize,
    pub name: String,
    pub mime: String,
    pub size: usize,
}

/// Письмо для показа и для ответа.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Letter {
    pub subject: String,
    pub from: Person,
    pub to: Vec<Person>,
    pub cc: Vec<Person>,
    /// Скрытая копия — бывает только в черновиках и своих отправленных.
    pub bcc: Vec<Person>,
    pub reply_to: Vec<Person>,
    /// Дата из письма (секунды Unix), 0 — не указана.
    pub date: i64,
    /// Та же дата словами отправителя — в его часовом поясе: «18.11.2026 10:00».
    pub date_text: String,
    pub message_id: Option<String>,
    pub references: Vec<String>,
    /// Текст письма; у писем только с HTML — переведённый из него.
    pub text: String,
    /// Очищенный HTML, если в письме он есть.
    pub html: Option<String>,
    /// Из HTML убраны внешние картинки или фоны.
    pub images_blocked: bool,
    pub attachments: Vec<Attachment>,
}

fn people(list: Option<&Address>) -> Vec<Person> {
    list.map(|l| {
        l.iter()
            .map(|a| Person { name: clean(a.name().unwrap_or("")), addr: a.address().unwrap_or("").trim().to_string() })
            .filter(|p| !p.addr.is_empty() || !p.name.is_empty())
            .collect()
    })
    .unwrap_or_default()
}

/// Имя человека или файла для показа: пробелы — по одному, без знаков, меняющих направление текста. Ими
/// подделывают имена: «счёт\u{202E}fdp.exe» выглядит как «счётexe.pdf».
fn clean(s: &str) -> String {
    let plain: String = s.chars().filter(|c| !BIDI.contains(c)).collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) const BIDI: [char; 12] = ['\u{200E}', '\u{200F}', '\u{061C}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}'];

/// Расширения файлов, которые при открытии запускают программу (или сценарий): такие вложения «Ящик» только
/// сохраняет — открыть их можно самому, если доверяете отправителю.
const RUNS_CODE: [&str; 52] = [
    "exe", "com", "scr", "pif", "bat", "cmd", "msi", "msp", "mst", "msix", "msixbundle", "appx", "appxbundle", "ps1", "psm1", "psd1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "wsc",
    "hta", "cpl", "lnk", "url", "scf", "inf", "reg", "chm", "msc", "jar", "dll", "sys", "ocx", "gadget", "application", "appref-ms", "iso", "img", "vhd", "vhdx", "xll", "sh",
    "bash", "run", "bin", "command", "desktop", "appimage", "apk",
];

/// Запускает ли файл программу при открытии — по последнему расширению («отчёт.pdf.exe» — да).
pub fn runs_code(name: &str) -> bool {
    let name = clean(name);
    let name = name.trim().trim_end_matches(['.', ' ']);
    name.rsplit_once('.').is_some_and(|(_, ext)| RUNS_CODE.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Разобрать письмо целиком. `images` — показывать ли внешние картинки.
pub fn parse(raw: &[u8], images: bool) -> Letter {
    let raw = &*fix_headers(raw);
    let Some(m) = MessageParser::default().parse(raw) else {
        return Letter { text: String::from_utf8_lossy(raw).into_owned(), ..Default::default() };
    };
    let text_list = |v: &mail_parser::HeaderValue| -> Vec<String> {
        v.as_text().map(|t| vec![t.to_string()]).or_else(|| v.as_text_list().map(|l| l.iter().map(|c| c.to_string()).collect())).unwrap_or_default()
    };
    // Картинки внутри письма: cid → data:.
    let mut inline: HashMap<String, String> = HashMap::new();
    for part in &m.parts {
        if let (Some(cid), Some(ct)) = (part.content_id(), part.content_type()) {
            if ct.ctype().eq_ignore_ascii_case("image") {
                let mime = format!("image/{}", ct.subtype().unwrap_or("png"));
                let data = base64::engine::general_purpose::STANDARD.encode(part.contents());
                inline.insert(cid.trim_matches(['<', '>']).to_string(), format!("data:{mime};base64,{data}"));
            }
        }
    }
    // HTML показывается, только если он в письме есть: у писем-текстов mail-parser сделал бы его из текста.
    let has_html = m.html_body.first().and_then(|id| m.part(*id)).is_some_and(|p| p.is_text_html());
    let (html, images_blocked) = match m.body_html(0) {
        Some(h) if has_html => {
            let (h, blocked) = safe_html(&h, &inline, images);
            (Some(h), blocked)
        }
        _ => (None, false),
    };
    let attachments = m
        .attachments()
        .enumerate()
        .filter(|(_, p)| !(p.content_id().is_some_and(|cid| inline.contains_key(cid.trim_matches(['<', '>']))) && p.attachment_name().is_none()))
        .filter(|(_, p)| !service(p))
        .map(|(index, p)| Attachment {
            index,
            name: p.attachment_name().map(clean).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("вложение-{}", index + 1)),
            mime: p.content_type().map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream"))).unwrap_or_else(|| "application/octet-stream".into()),
            size: p.contents().len(),
        })
        .collect();
    Letter {
        subject: clean(m.subject().unwrap_or("")),
        from: people(m.from()).into_iter().next().unwrap_or_default(),
        to: people(m.to()),
        cc: people(m.cc()),
        bcc: people(m.bcc()),
        reply_to: people(m.reply_to()),
        date: m.date().map(|d| d.to_timestamp()).unwrap_or(0),
        date_text: m.date().map(|d| format!("{:02}.{:02}.{} {:02}:{:02}", d.day, d.month, d.year, d.hour, d.minute)).unwrap_or_default(),
        message_id: m.message_id().map(str::to_string),
        references: text_list(m.references()),
        text: m.body_text(0).map(|t| t.trim_end().to_string()).unwrap_or_default(),
        html,
        images_blocked,
        attachments,
    }
}

/// Заголовки старых писем без кодирования: тема и имена прямо байтами windows-1251 или KOI8-R. mail-parser
/// читает их как UTF-8 и получает «�». Строки заголовка, которые не UTF-8, перекодируются: кодировкой из
/// Content-Type, если она кириллическая, иначе — windows-1251 или KOI8-R, смотря где больше строчных букв
/// (в этих кодировках строчные и прописные лежат в противоположных половинах верхней таблицы).
pub fn fix_headers(raw: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4).or_else(|| raw.windows(2).position(|w| w == b"\n\n").map(|p| p + 2)).unwrap_or(raw.len());
    let head = &raw[..end];
    if std::str::from_utf8(head).is_ok() {
        return std::borrow::Cow::Borrowed(raw);
    }
    let lines: Vec<&[u8]> = head.split_inclusive(|b| *b == b'\n').collect();
    let bad: Vec<u8> = lines.iter().filter(|l| std::str::from_utf8(l).is_err()).flat_map(|l| l.iter().copied()).collect();
    let declared = String::from_utf8_lossy(head).to_lowercase();
    let declared = declared.split("charset=").nth(1).map(|c| c.trim_start_matches('"').split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')).next().unwrap_or("").to_string());
    let encoding = match declared.as_deref() {
        Some("koi8-r") => encoding_rs::KOI8_R,
        Some("koi8-u") => encoding_rs::KOI8_U,
        Some("windows-1251" | "cp1251") => encoding_rs::WINDOWS_1251,
        Some("ibm866" | "cp866") => encoding_rs::IBM866,
        Some("iso-8859-5") => encoding_rs::ISO_8859_5,
        _ => {
            let upper_half = bad.iter().filter(|b| **b >= 0xE0).count();
            let lower_half = bad.iter().filter(|b| (0xC0..0xE0).contains(*b)).count();
            if upper_half >= lower_half {
                encoding_rs::WINDOWS_1251
            } else {
                encoding_rs::KOI8_R
            }
        }
    };
    let mut out = Vec::with_capacity(raw.len() + raw.len() / 4);
    for line in lines {
        if std::str::from_utf8(line).is_ok() {
            out.extend_from_slice(line);
        } else {
            out.extend_from_slice(encoding.decode_without_bom_handling(line).0.as_bytes());
        }
    }
    out.extend_from_slice(&raw[end..]);
    std::borrow::Cow::Owned(out)
}

/// Только текст письма — для поиска и начала текста в списке (без разбора HTML на показ, быстрее [`parse`]).
pub fn text_of(raw: &[u8]) -> String {
    match MessageParser::default().parse(&*fix_headers(raw)) {
        Some(m) => m.body_text(0).map(|t| t.trim_end().to_string()).unwrap_or_default(),
        None => String::from_utf8_lossy(raw).into_owned(),
    }
}

/// Служебная часть OpenPGP — подпись письма или «Version: 1» зашифрованного: не вложение для человека.
fn service(p: &mail_parser::MessagePart) -> bool {
    p.content_type().is_some_and(|c| c.ctype().eq_ignore_ascii_case("application") && c.subtype().is_some_and(|s| s.eq_ignore_ascii_case("pgp-signature") || s.eq_ignore_ascii_case("pgp-encrypted")))
}

/// Вложение по номеру: имя, тип и содержимое.
pub fn attachment(raw: &[u8], index: usize) -> Option<(String, String, Vec<u8>)> {
    let raw = &*fix_headers(raw);
    let m = MessageParser::default().parse(raw)?;
    let p = m.attachments().nth(index)?;
    let name = p.attachment_name().map(clean).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("вложение-{}", index + 1));
    let mime = p.content_type().map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream"))).unwrap_or_else(|| "application/octet-stream".into());
    Some((name, mime, p.contents().to_vec()))
}

/// Все вложения письма — для пересылки.
pub fn attachments(raw: &[u8]) -> Vec<(String, String, Vec<u8>)> {
    let fixed = fix_headers(raw);
    let keep: Vec<usize> = MessageParser::default().parse(&*fixed).map(|m| m.attachments().enumerate().filter(|(_, p)| !service(p)).map(|(i, _)| i).collect()).unwrap_or_default();
    keep.into_iter().filter_map(|i| attachment(raw, i)).collect()
}

/// Чистый HTML: только разметка и оформление. Возвращает и то, убрано ли что-то внешнее.
pub fn safe_html(html: &str, inline: &HashMap<String, String>, images: bool) -> (String, bool) {
    let blocked = Arc::new(AtomicBool::new(false));
    let flag = blocked.clone();
    let inline = Arc::new(inline.clone());
    let mut b = ammonia::Builder::default();
    b.add_tags(["font", "center", "span", "div", "table", "thead", "tbody", "tfoot", "tr", "td", "th", "caption", "colgroup", "col"])
        .add_generic_attributes(["style", "align", "valign", "bgcolor", "width", "height", "color", "dir", "border", "cellpadding", "cellspacing", "face", "size"])
        .add_tag_attributes("img", ["src", "alt", "width", "height"])
        .url_schemes(["http", "https", "mailto", "data", "cid"].into_iter().collect())
        .link_rel(Some("noopener noreferrer"))
        .attribute_filter(move |element, attribute, value| {
            if element == "img" && attribute == "src" {
                if let Some(cid) = value.strip_prefix("cid:") {
                    return inline.get(cid.trim_matches(['<', '>'])).map(|d| d.clone().into());
                }
                if value.starts_with("data:image/") {
                    return Some(value.into());
                }
                if images && (value.starts_with("https://") || value.starts_with("http://")) {
                    return Some(value.into());
                }
                flag.store(true, Ordering::Relaxed);
                return None;
            }
            if attribute == "style" && value.to_ascii_lowercase().contains("url(") && !images {
                flag.store(true, Ordering::Relaxed);
                return None;
            }
            if attribute == "background" {
                flag.store(true, Ordering::Relaxed);
                return None;
            }
            Some(value.into())
        });
    let out = b.clean(html).to_string();
    (out, blocked.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTML_LETTER: &[u8] = b"From: =?UTF-8?B?0K7Qu9C40Y8=?= <julia@example.com>\r\n\
To: Ivan <ivan@example.com>, team@example.com\r\n\
Cc: boss@example.com\r\n\
Subject: =?UTF-8?B?0J7RgtGH0ZHRgg==?=\r\n\
Date: Wed, 18 Nov 2026 10:00:00 +0500\r\n\
Message-ID: <m1@example.com>\r\n\
References: <m0@example.com>\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=b1\r\n\
\r\n\
--b1\r\n\
Content-Type: multipart/related; boundary=b2\r\n\
\r\n\
--b2\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<html><body onload=\"steal()\"><p style=\"color:red\">Hello <b>team</b></p>\
<script>alert(1)</script><img src=\"https://tracker.example/pixel.gif\"><img src=\"cid:logo@x\">\
<a href=\"https://example.com\" onclick=\"x()\">link</a><form action=\"https://evil\"><input></form>\
<div style=\"background:url(https://tracker.example/bg.png)\">bg</div></body></html>\r\n\
--b2\r\n\
Content-Type: image/png\r\n\
Content-ID: <logo@x>\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
iVBORw0KGgo=\r\n\
--b2--\r\n\
--b1\r\n\
Content-Type: application/pdf; name=report.pdf\r\n\
Content-Disposition: attachment; filename=report.pdf\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
JVBERi0xLjQK\r\n\
--b1--\r\n";

    #[test]
    fn html_is_cleaned_and_images_wait() {
        let l = parse(HTML_LETTER, false);
        assert_eq!(l.subject, "Отчёт");
        assert_eq!(l.from, Person { name: "Юлия".into(), addr: "julia@example.com".into() });
        assert_eq!(l.to.len(), 2);
        assert_eq!(l.cc[0].addr, "boss@example.com");
        assert_eq!(l.message_id.as_deref(), Some("m1@example.com"));
        assert_eq!(l.references, ["m0@example.com"]);
        assert_eq!(l.date_text, "18.11.2026 10:00");
        let html = l.html.as_deref().unwrap();
        for bad in ["<script", "onload", "onclick", "<form", "<input", "tracker.example"] {
            assert!(!html.contains(bad), "осталось {bad}: {html}");
        }
        assert!(html.contains("style=\"color:red\"") && html.contains("<b>team</b>"));
        assert!(html.contains("src=\"data:image/png;base64,"), "картинка из письма должна остаться: {html}");
        assert!(html.contains("rel=\"noopener noreferrer\""));
        assert!(l.images_blocked);
        assert_eq!(l.attachments, [Attachment { index: 1, name: "report.pdf".into(), mime: "application/pdf".into(), size: 9 }]);
        assert!(l.text.contains("Hello"));
        // Разрешили картинки — внешняя появляется.
        let shown = parse(HTML_LETTER, true);
        assert!(shown.html.unwrap().contains("https://tracker.example/pixel.gif"));
        let (name, mime, data) = attachment(HTML_LETTER, 1).unwrap();
        assert_eq!((name.as_str(), mime.as_str(), data.as_slice()), ("report.pdf", "application/pdf", b"%PDF-1.4\n".as_slice()));
    }

    #[test]
    fn plain_text_letter() {
        let raw = b"From: a@example.com\r\nTo: b@example.com\r\nSubject: =?KOI8-R?B?79Teo9Q=?=\r\nContent-Type: text/plain; charset=koi8-r\r\n\r\n\xf0\xd2\xc9\xd7\xc5\xd4!\r\n";
        let l = parse(raw, false);
        assert_eq!(l.subject, "Отчёт");
        assert_eq!(l.text, "Привет!");
        assert!(l.html.is_none() && !l.images_blocked && l.attachments.is_empty());
    }

    #[test]
    fn names_lose_direction_marks_and_programs_are_spotted() {
        assert_eq!(clean("счёт\u{202E}fdp.exe"), "счётfdp.exe");
        assert_eq!(clean("  Юлия \u{200F} Петрова "), "Юлия Петрова");
        for name in ["setup.exe", "Отчёт.pdf.EXE", "run.bat", "a.js", "x.lnk", "счёт\u{202E}fdp.exe", "trailing.exe.", "disk.iso", "script.PS1"] {
            assert!(runs_code(name), "{name}");
        }
        for name in ["отчёт.pdf", "таблица.xlsx", "фото.jpg", "архив.zip", "письмо.eml", "exe", "без расширения", "notes.txt", "macro.docm"] {
            assert!(!runs_code(name), "{name}");
        }
    }

    fn raw_with(subject: &[u8], from_name: &[u8], content_type: &str) -> Vec<u8> {
        let mut raw = Vec::new();
        raw.extend_from_slice(b"From: ");
        raw.extend_from_slice(from_name);
        raw.extend_from_slice(b" <ivan@example.com>\r\nSubject: ");
        raw.extend_from_slice(subject);
        raw.extend_from_slice(format!("\r\nContent-Type: {content_type}\r\n\r\n").as_bytes());
        raw.extend_from_slice(&encoding_rs::WINDOWS_1251.encode("Привет, это текст.").0);
        raw
    }

    #[test]
    fn old_letters_with_raw_8bit_headers() {
        let cp = |s: &str| encoding_rs::WINDOWS_1251.encode(s).0.into_owned();
        let koi = |s: &str| encoding_rs::KOI8_R.encode(s).0.into_owned();
        // Кодировка объявлена в Content-Type.
        let l = parse(&raw_with(&cp("Отчёт за квартал"), &cp("Иван Петров"), "text/plain; charset=windows-1251"), false);
        assert_eq!((l.subject.as_str(), l.from.name.as_str(), l.text.as_str()), ("Отчёт за квартал", "Иван Петров", "Привет, это текст."));
        // Не объявлена — угадывается по строчным буквам: KOI8-R и windows-1251.
        let l = parse(&raw_with(&koi("Счёт на оплату"), &koi("Ольга"), "text/plain"), false);
        assert_eq!((l.subject.as_str(), l.from.name.as_str()), ("Счёт на оплату", "Ольга"));
        let l = parse(&raw_with(&cp("Встреча в пятницу"), b"Olga", "text/plain"), false);
        assert_eq!(l.subject, "Встреча в пятницу");
        // Письмо в UTF-8 не трогается.
        let utf = raw_with("Привет".as_bytes(), "Юлия".as_bytes(), "text/plain; charset=utf-8");
        assert!(matches!(fix_headers(&utf), std::borrow::Cow::Borrowed(_)));
    }
}
