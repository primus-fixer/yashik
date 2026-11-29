//! Подписи и шаблоны писем — записи kit: они сами уходят на другие устройства.
//!
//! - Подпись у каждого ящика своя: в новом письме, ответе и пересылке она идёт после текста, перед цитатой,
//!   за строкой «-- » — по ней почтовые программы узнают подпись (и не цитируют её в ответах).
//! - Шаблон — готовое письмо: название, тема и текст; в новом письме вставляется одним нажатием.

use crate::Store;
use serde::{Deserialize, Serialize};

pub const SIGNATURE: &str = "signature";
pub const TEMPLATE: &str = "template";

/// Подпись ящика.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    pub account: String,
    pub text: String,
}

/// Шаблон письма.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Template {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub subject: String,
    pub body: String,
    pub updated: i64,
}

/// Разделитель подписи: «-- » и перевод строки (RFC 3676).
pub const DELIMITER: &str = "-- \n";

/// Блок подписи для текста письма: пустая подпись — ничего.
pub fn block(signature: &str) -> String {
    let text = signature.trim_end();
    if text.trim().is_empty() {
        return String::new();
    }
    format!("\n\n{DELIMITER}{text}")
}

/// Подпись ящика.
pub fn signature(st: &Store, account: &str) -> String {
    st.get::<Signature>(SIGNATURE, account).ok().flatten().map(|s| s.text).unwrap_or_default()
}

/// Текст письма с подписью: новое — подпись после пустых строк; ответ и пересылка — подпись перед цитатой
/// (`rest` — цитата или пересланное письмо, начинается с пустых строк).
pub fn with_signature(rest: &str, signature: &str) -> String {
    let sig = block(signature);
    if sig.is_empty() {
        return rest.to_string();
    }
    if rest.trim().is_empty() {
        return sig;
    }
    format!("{sig}{rest}")
}

/// Сменили ящик в новом письме — сменить и подпись в тексте (если прежняя там на месте: подпись, которую
/// поправили руками, не трогается).
pub fn swap(body: &str, old: &str, new: &str) -> String {
    let (old_block, new_block) = (block(old), block(new));
    if !old_block.is_empty() {
        return match body.find(&old_block) {
            Some(pos) => format!("{}{}{}", &body[..pos], new_block, &body[pos + old_block.len()..]),
            None => body.to_string(),
        };
    }
    if new_block.is_empty() {
        return body.to_string();
    }
    if body.trim().is_empty() {
        return new_block;
    }
    // Прежней подписи не было: новая — перед цитатой, если она есть, иначе в конце.
    match quote_start(body) {
        Some(pos) => format!("{}{}{}", body[..pos].trim_end(), new_block, &body[pos..]),
        None => format!("{}{}", body.trim_end(), new_block),
    }
}

/// Где начинается цитата или пересланное письмо: строка «… пишет:» или «---------- Пересланное письмо».
fn quote_start(body: &str) -> Option<usize> {
    let mut pos = 0;
    for line in body.split_inclusive('\n') {
        let t = line.trim();
        if t.ends_with("пишет:") || t.starts_with("---------- Пересланное") {
            // Цитата начинается с пустых строк перед ней.
            let before = body[..pos].trim_end_matches('\n');
            return Some(before.len());
        }
        pos += line.len();
    }
    None
}

/// Шаблоны по названию.
pub fn templates(st: &Store) -> Vec<Template> {
    let mut list: Vec<Template> = st.list(TEMPLATE).unwrap_or_default();
    list.sort_by_key(|t| t.title.to_lowercase());
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_goes_after_text_and_before_quote() {
        assert_eq!(block("  "), "");
        assert_eq!(block("Иван\n+7 900\n\n"), "\n\n-- \nИван\n+7 900");
        // Новое письмо — только подпись; ответ — подпись перед цитатой.
        assert_eq!(with_signature("", "Иван"), "\n\n-- \nИван");
        let quote = "\n\n12.11.2026 10:00, Юлия пишет:\n> привет\n";
        assert_eq!(with_signature(quote, "Иван"), format!("\n\n-- \nИван{quote}"));
        assert_eq!(with_signature(quote, ""), quote);
    }

    #[test]
    fn signature_follows_the_account() {
        let body = "Текст письма\n\n-- \nИван, Ящик\n\n12.11.2026, Юлия пишет:\n> привет\n";
        assert_eq!(swap(body, "Иван, Ящик", "Иван Петров\nООО «Ромашка»"), "Текст письма\n\n-- \nИван Петров\nООО «Ромашка»\n\n12.11.2026, Юлия пишет:\n> привет\n");
        assert_eq!(swap(body, "Иван, Ящик", ""), "Текст письма\n\n12.11.2026, Юлия пишет:\n> привет\n");
        // Подпись в тексте поменяли руками — не трогаем.
        assert_eq!(swap("Текст\n\n-- \nДругая", "Иван, Ящик", "Новая"), "Текст\n\n-- \nДругая");
        // Подписи не было: новая — перед цитатой, а без цитаты — в конце.
        assert_eq!(swap("Ответ\n\n12.11.2026, Юлия пишет:\n> привет\n", "", "Иван"), "Ответ\n\n-- \nИван\n\n12.11.2026, Юлия пишет:\n> привет\n");
        assert_eq!(swap("Текст", "", "Иван"), "Текст\n\n-- \nИван");
        assert_eq!(swap("", "", "Иван"), "\n\n-- \nИван");
    }
}
