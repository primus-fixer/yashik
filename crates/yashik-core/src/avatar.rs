//! Значок ящика — снимок профиля, если почтовая служба отдаёт его по адресу без входа. Так умеет Mail.ru
//! (filin.mail.ru, для mail.ru, inbox.ru, list.ru, bk.ru…). Яндекс и Gmail отдают снимок только после входа
//! через их OAuth, а «Ящик» входит паролем приложения — у таких ящиков значок рисует экран (буква адреса).
//! Чужим службам (Gravatar и подобным) адрес ящика не отправляется.

use crate::account::Provider;
use base64::Engine;
use std::time::Duration;

/// Самый большой снимок, который берём: значок маленький, больше не нужно.
const MAX_BYTES: u64 = 256 * 1024;

/// Откуда взять снимок профиля ящика; `None` — служба его так не отдаёт.
pub fn url(email: &str) -> Option<String> {
    let email = email.trim().to_lowercase();
    (Provider::of(&email) == Provider::Mailru).then(|| format!("https://filin.mail.ru/pic?email={}&width=96&height=96", query_value(&email)))
}

/// Загрузить снимок профиля: картинку (JPEG, PNG, GIF, WebP) не больше 256 КБ — `data:`-адресом для экрана.
/// Служба снимков не отдаёт, нет связи или пришла не картинка — `None`. Ждёт до 10 секунд.
pub fn fetch(email: &str) -> Option<String> {
    let url = url(email)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .https_only(true)
        .user_agent("Yashik")
        .build()
        .into();
    let mut response = agent.get(&url).call().ok()?;
    let mime = response.headers().get("content-type")?.to_str().ok()?.split(';').next()?.trim().to_ascii_lowercase();
    let bytes = response.body_mut().with_config().limit(MAX_BYTES).read_to_vec().ok()?;
    data_url(&mime, &bytes)
}

/// Картинка — `data:`-адресом; только растровые форматы (SVG может нести сценарии) и не пустая.
pub fn data_url(mime: &str, bytes: &[u8]) -> Option<String> {
    let ok = matches!(mime, "image/jpeg" | "image/png" | "image/gif" | "image/webp") && !bytes.is_empty() && bytes.len() as u64 <= MAX_BYTES;
    ok.then(|| format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// Значение для строки запроса: буквы, цифры и «-._~» как есть, остальное — %XX.
fn query_value(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mailru_gives_a_picture_by_address() {
        assert_eq!(url(" Ivan.Petrov+work@Mail.ru ").as_deref(), Some("https://filin.mail.ru/pic?email=ivan.petrov%2Bwork%40mail.ru&width=96&height=96"));
        assert!(url("anna@bk.ru").is_some());
        assert!(url("anna@inbox.ru").is_some());
        // Яндекс и Gmail — только после входа через OAuth; свой домен — неизвестно чей.
        assert_eq!(url("ivan@yandex.ru"), None);
        assert_eq!(url("ivan@gmail.com"), None);
        assert_eq!(url("ivan@i-mt.net"), None);
    }

    #[test]
    fn only_raster_pictures() {
        assert_eq!(data_url("image/png", b"\x89PNG").as_deref(), Some("data:image/png;base64,iVBORw=="));
        assert_eq!(data_url("image/svg+xml", b"<svg/>"), None);
        assert_eq!(data_url("text/html", b"<html>"), None);
        assert_eq!(data_url("image/jpeg", b""), None);
        assert_eq!(data_url("image/jpeg", &vec![0; MAX_BYTES as usize + 1]), None);
    }
}
