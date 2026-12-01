//! Правописание: проверка слов, варианты исправления и подсказки при наборе.
//!
//! Словари Hunspell — внутри приложения, поэтому проверка одинакова на Windows и Android и не зависит от языка
//! системы (WebView2 проверяет только на языке Windows). Русский — словарь А. И. Лебедева (BSD), английский —
//! en_US из SCOWL (MIT и BSD); лицензии — в `dict/`. Словари загружаются один раз, при первой проверке
//! (около десятой доли секунды), и разбираются библиотекой spellbook.
//!
//! Подсказки при наборе — из слов самого человека: темы и тексты его отправленных писем (без цитат), частые
//! слова первыми. Они же поднимают наверх знакомые варианты исправления.

use flate2::read::GzDecoder;
use spellbook::Dictionary;
use std::collections::HashMap;
use std::io::Read;
use std::sync::OnceLock;

static RU_AFF: &[u8] = include_bytes!("../dict/ru.aff.gz");
static RU_DIC: &[u8] = include_bytes!("../dict/ru.dic.gz");
static EN_AFF: &[u8] = include_bytes!("../dict/en.aff.gz");
static EN_DIC: &[u8] = include_bytes!("../dict/en.dic.gz");

/// Словари русского и английского.
pub struct Speller {
    ru: Dictionary,
    en: Dictionary,
}

static SPELLER: OnceLock<Speller> = OnceLock::new();

fn gunzip(data: &[u8]) -> String {
    let mut out = String::new();
    GzDecoder::new(data).read_to_string(&mut out).expect("словарь внутри приложения");
    out
}

/// Словари — одни на всё приложение; первый вызов загружает их.
pub fn speller() -> &'static Speller {
    SPELLER.get_or_init(|| Speller {
        ru: Dictionary::new(&gunzip(RU_AFF), &gunzip(RU_DIC)).expect("русский словарь"),
        en: Dictionary::new(&gunzip(EN_AFF), &gunzip(EN_DIC)).expect("английский словарь"),
    })
}

fn cyrillic(c: char) -> bool {
    matches!(c, '\u{0400}'..='\u{04FF}')
}

/// Слово, которое имеет смысл проверять: буквы одной письменности (кириллица или латиница), внутри — дефис или
/// апостроф; не сокращение заглавными (РЗА, IMAP) и не СловоСЗаглавнойВнутри; не короче двух букв.
pub fn checkable(word: &str) -> bool {
    let letters: Vec<char> = word.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() < 2 || word.chars().any(|c| !(c.is_alphabetic() || c == '-' || c == '\'' || c == '’')) {
        return false;
    }
    let ru = letters.iter().filter(|c| cyrillic(**c)).count();
    if ru != 0 && ru != letters.len() || ru == 0 && !letters.iter().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    !letters.iter().skip(1).any(|c| c.is_uppercase())
}

impl Speller {
    /// Правильно ли написано слово. Непроверяемые (сокращения, слова с цифрами, смесь письменностей) — правильные.
    /// Слово через дефис — правильное, если словарь знает его целиком или каждую часть.
    pub fn check(&self, word: &str) -> bool {
        let word = word.replace('’', "'");
        if !checkable(&word) {
            return true;
        }
        let dict = if word.chars().any(cyrillic) { &self.ru } else { &self.en };
        dict.check(&word) || word.contains('-') && word.split('-').all(|p| p.is_empty() || !checkable(p) || dict.check(p))
    }

    /// Варианты исправления — из словаря письменности слова; знакомые человеку слова (`known` — сколько раз он их
    /// писал) — первыми, составные «из двух слов» — последними. Не больше `limit`.
    pub fn suggest(&self, word: &str, known: &dyn Fn(&str) -> u32, limit: usize) -> Vec<String> {
        let word = word.replace('’', "'");
        if !checkable(&word) {
            return Vec::new();
        }
        let dict = if word.chars().any(cyrillic) { &self.ru } else { &self.en };
        let mut out = Vec::new();
        dict.suggest(&word, &mut out);
        let mut ranked: Vec<(usize, String)> = out.into_iter().enumerate().collect();
        ranked.sort_by_key(|(i, s)| (s.contains(' '), std::cmp::Reverse(known(&s.to_lowercase())), *i));
        ranked.into_iter().map(|(_, s)| s).take(limit).collect()
    }
}

/// Слова текста — буквы, внутри дефис или апостроф, — и начинает ли слово предложение (начало текста или строки,
/// после точки, «!», «?», «…», двоеточия).
pub fn words(text: &str) -> Vec<(&str, bool)> {
    let part = |c: char| c.is_alphabetic() || c == '-' || c == '\'' || c == '’';
    let mut out = Vec::new();
    let mut at = None;
    let mut push = |from: usize, to: usize| {
        let w = text[from..to].trim_matches(|c: char| !c.is_alphabetic());
        if w.is_empty() {
            return;
        }
        let first = from + text[from..to].find(w).unwrap_or(0);
        let before = text[..first].chars().rev().find(|c| !matches!(c, ' ' | '\t' | '"' | '«' | '„' | '(' | '\u{a0}'));
        out.push((w, matches!(before, None | Some('.' | '!' | '?' | '…' | ':' | '\n' | '\r'))));
    };
    for (i, c) in text.char_indices() {
        match (part(c), at) {
            (true, None) => at = Some(i),
            (false, Some(from)) => {
                push(from, i);
                at = None;
            }
            _ => {}
        }
    }
    if let Some(from) = at {
        push(from, text.len());
    }
    out
}

/// Свой текст письма — до цитаты: строки «> …», черта «-----» или «--» (подпись и пересылка), «… пишет:»,
/// «… wrote:», заголовки пересылки «От:» / «From:».
pub fn own_part(text: &str) -> &str {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let t = line.trim();
        let lower = t.to_lowercase();
        let quote = t.starts_with('>')
            || t.starts_with("--")
            || lower.starts_with("от:")
            || lower.starts_with("from:")
            || (lower.ends_with(':') && ["пишет:", "написал:", "написала:", "написал(а):", "wrote:"].iter().any(|w| lower.ends_with(w)));
        if quote {
            break;
        }
        at += line.len();
    }
    &text[..at]
}

#[derive(Debug, Clone)]
struct Entry {
    n: u32,
    /// Как слово написано (первый раз).
    form: String,
    /// Встречалось со строчной буквы.
    lower: bool,
    /// Встречалось с заглавной посреди предложения.
    mid: bool,
}

impl Entry {
    /// Имя собственное или название (Иван, Алтей): с заглавной посреди предложения и ни разу со строчной.
    fn proper(&self) -> bool {
        self.mid && !self.lower
    }
}

/// Слова человека и сколько раз он их писал.
#[derive(Debug, Default, Clone)]
pub struct Vocab {
    words: HashMap<String, Entry>,
}

impl Vocab {
    /// Добавить слова текста (`weight` — сколько раз считать каждое). Короче четырёх букв — не подсказываются.
    pub fn add(&mut self, text: &str, weight: u32) {
        for (w, start) in words(text) {
            if w.chars().count() < 4 || !checkable(w) {
                continue;
            }
            let lower = w.chars().next().is_some_and(|c| c.is_lowercase());
            let e = self.words.entry(w.to_lowercase()).or_insert_with(|| Entry { n: 0, form: w.to_string(), lower: false, mid: false });
            e.n += weight;
            e.lower |= lower;
            e.mid |= !lower && !start;
        }
    }

    /// Сколько раз человек писал слово (в любом регистре).
    pub fn count(&self, word: &str) -> u32 {
        self.words.get(&word.to_lowercase()).map_or(0, |e| e.n)
    }

    pub fn len(&self) -> usize {
        self.words.len()
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Подсказки к началу слова: слова человека, которые начинаются так и длиннее хотя бы на две буквы, — частые
    /// первыми. Подсказывается слово из словаря или написанное не меньше трёх раз (опечатки не подсказываются).
    /// Регистр — как начали печатать; имена собственные остаются с заглавной.
    pub fn hints(&self, prefix: &str, correct: &dyn Fn(&str) -> bool, limit: usize) -> Vec<String> {
        let p = prefix.to_lowercase();
        let plen = p.chars().count();
        if plen < 2 || !checkable(prefix) {
            return Vec::new();
        }
        let mut found: Vec<(&String, &Entry)> = self.words.iter().filter(|(k, e)| k.starts_with(&p) && k.chars().count() >= plen + 2 && (e.n >= 3 || e.n >= 1 && correct(&e.form))).collect();
        found.sort_by(|a, b| b.1.n.cmp(&a.1.n).then(a.0.chars().count().cmp(&b.0.chars().count())).then(a.0.cmp(b.0)));
        let upper = prefix.chars().next().is_some_and(|c| c.is_uppercase());
        found
            .into_iter()
            .take(limit)
            .map(|(k, e)| {
                if e.proper() {
                    e.form.clone()
                } else if upper {
                    let mut c = k.chars();
                    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
                } else {
                    k.clone()
                }
            })
            .collect()
    }
}

/// Сколько последних отправленных писем читать для подсказок.
pub const SENT_LETTERS: u32 = 400;

/// Слова человека из его отправленных писем: тема, свой текст письма (без цитаты), а если письмо не загружено
/// целиком — начало текста из списка.
pub fn vocab_of(sent: &[crate::maildb::SentText]) -> Vocab {
    let mut v = Vocab::default();
    for (subject, snippet, raw) in sent {
        v.add(subject, 1);
        match raw {
            Some(raw) => v.add(own_part(&crate::letter::text_of(raw)), 1),
            None => v.add(own_part(snippet), 1),
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_checked() {
        assert!(checkable("привет") && checkable("кто-то") && checkable("don't") && checkable("Москва"));
        assert!(!checkable("РЗА") && !checkable("IMAP") && !checkable("iPhone") && !checkable("Wi-Fi2") && !checkable("а"));
        assert!(!checkable("pрuвет"), "смесь кириллицы и латиницы — нарочно или подмена, не проверяется");
        assert!(!checkable("café"), "латиница не из английского — не наш словарь");
    }

    #[test]
    fn russian_and_english() {
        let s = speller();
        for w in ["Здравствуйте", "отчёт", "отчет", "релейной", "защиты", "микропроцессорные", "письма", "Ящике", "кто-то", "hello", "world", "e-mail", "РЗА", "БЗП-04"] {
            assert!(s.check(w), "{w}");
        }
        for w in ["превет", "здраствуйте", "пасибо", "москва", "wrold", "helo"] {
            assert!(!s.check(w), "{w}");
        }
        let none = |_: &str| 0;
        assert_eq!(s.suggest("здраствуйте", &none, 5).first().map(String::as_str), Some("здравствуйте"));
        assert!(s.suggest("пасибо", &none, 5).contains(&"спасибо".to_string()));
        assert_eq!(s.suggest("wrold", &none, 5).first().map(String::as_str), Some("world"));
        // Знакомое человеку слово — первым, хотя словарь ставит его ниже.
        let known = |w: &str| if w == "привет" { 7 } else { 0 };
        assert_eq!(s.suggest("превет", &known, 5).first().map(String::as_str), Some("привет"));
    }

    #[test]
    fn own_text_without_quote() {
        let text = "Добрый день!\nОтчёт во вложении.\n\n12.03.2026, 10:15, Иван пишет:\n> Пришлите отчёт\n";
        assert_eq!(own_part(text), "Добрый день!\nОтчёт во вложении.\n\n");
        assert_eq!(own_part("Спасибо\n-----Original Message-----\nFrom: x"), "Спасибо\n");
        assert_eq!(own_part("Без цитаты"), "Без цитаты");
    }

    #[test]
    fn hints_from_own_words() {
        let mut v = Vocab::default();
        v.add("Здравствуйте, Иван! Отправляю отчёт по Михайловскому. Михайловскому проекту нужен отчёт.", 1);
        v.add("Здравствуйте! Отчёт по терминалам Алтей готов, Алтей проверен. Про Алтей и Михайловскому — завтра.", 1);
        v.add("Опечатка: здраствуйте", 1);
        let s = speller();
        let ok = |w: &str| s.check(w);
        assert_eq!(v.hints("здр", &ok, 3), ["здравствуйте"], "опечатка, написанная один раз, не подсказывается");
        assert_eq!(v.hints("Здр", &ok, 3), ["Здравствуйте"]);
        assert_eq!(v.hints("отч", &ok, 3), ["отчёт"]);
        // Имя собственное — с заглавной, даже если начали со строчной.
        assert_eq!(v.hints("алт", &ok, 3), ["Алтей"]);
        assert_eq!(v.hints("михайловск", &ok, 3), ["Михайловскому"]);
        assert!(v.hints("о", &ok, 3).is_empty(), "одной буквы мало");
        assert!(v.hints("отчёт", &ok, 3).is_empty(), "слово уже набрано");
        assert_eq!(v.count("ОТЧЁТ"), 3);
    }

    #[test]
    fn vocab_from_sent_letters() {
        let raw = b"From: me@x.ru\r\nTo: ivan@x.ru\r\nSubject: =?utf-8?b?0J7RgtGH0ZHRgg==?=\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n\xd0\x9f\xd1\x80\xd0\xb8\xd1\x81\xd1\x8b\xd0\xbb\xd0\xb0\xd1\x8e\r\n> \xd1\x87\xd1\x83\xd0\xb6\xd0\xbe\xd0\xb5\r\n".to_vec();
        let v = vocab_of(&[("Отчёт".into(), String::new(), Some(raw)), ("Терминалы".into(), "Терминалы готовы\n> чужая цитата".into(), None)]);
        assert_eq!(v.count("присылаю"), 1);
        assert_eq!(v.count("чужое"), 0, "цитата — не слова человека");
        assert_eq!(v.count("терминалы"), 2);
        assert_eq!(v.count("чужая"), 0);
        assert_eq!(v.count("отчёт"), 1);
    }

    #[test]
    fn sentence_starts() {
        let w = words("Привет! Как дела?\nХорошо: «Алтей» готов, кто-то звонил.");
        assert_eq!(w, [("Привет", true), ("Как", true), ("дела", false), ("Хорошо", true), ("Алтей", true), ("готов", false), ("кто-то", false), ("звонил", false)]);
    }
}
