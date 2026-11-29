//! Autocrypt Setup Message — перенос своего ключа шифрования между почтовыми программами письмом себе
//! (Autocrypt Level 1, «Autocrypt Setup Message»). Между устройствами с «Ящиком» ключ и так переходит сам
//! (запись kit); письмо — для других программ с Autocrypt: Delta Chat, K-9 Mail и других.
//!
//! - Письмо себе (From и To — адрес ящика) с заголовком `Autocrypt-Setup-Message: v1`: первая часть — что это
//!   за письмо, вторая (`application/autocrypt-setup`, файл `autocrypt-setup-message.html`) — закрытый ключ,
//!   зашифрованный кодом установки (AES-128, S2K iterated+salted SHA-256).
//! - Код установки — 36 цифр, девять групп по четыре через дефис (`numeric9x4`), около 119 бит случайности.
//!   В письмо он не попадает — его показывают человеку; первые две цифры — в заголовке `Passphrase-Begin`,
//!   по ним видно, к какому письму код.
//! - Пришедшее письмо открывается кодом: внутри — закрытый ключ, он становится ключом ящика (`crypt::import`).

use crate::account::Account;
use crate::compose::Built;
use crate::crypt::{self, OwnKey};
use mail_parser::MimeHeaders;
use pgp::composed::{ArmorOptions, Message, MessageBuilder};
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::types::{Password, StringToKey};

/// Заголовок письма с переносом ключа; значение — `v1`.
pub const HEADER: &str = "Autocrypt-Setup-Message";
pub const SUBJECT: &str = "Autocrypt Setup Message";
const CONTENT_TYPE: &str = "application/autocrypt-setup";
const FILE: &str = "autocrypt-setup-message.html";
const BEGIN: &str = "-----BEGIN PGP MESSAGE-----";
const END: &str = "-----END PGP MESSAGE-----";

/// Первая часть письма — для человека, который откроет его в любой программе.
const TEXT: &str = "Это письмо — перенос ключа шифрования вашего ящика в другую почтовую программу (Autocrypt Setup Message).\r\n\
\r\n\
Откройте его в программе, куда переносите ключ (Delta Chat, K-9 Mail и другие программы с Autocrypt), и введите код установки, \
который показал «Ящик». Кода в письме нет: без него ключ не открыть.\r\n\
\r\n\
Письмо можно хранить как запасную копию ключа — вместе с записанным кодом.\r\n\
\r\n\
This message contains your Autocrypt setup with your secret key, encrypted with a Setup Code shown on the device that \
created it. Open it in your other mail program and enter the Setup Code.\r\n";

fn e(err: impl std::fmt::Display) -> String {
    err.to_string()
}

fn grouped(digits: &str) -> String {
    digits.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join("-")
}

/// Новый код установки: 36 цифр группами по четыре через дефис.
pub fn new_code() -> Result<String, String> {
    let mut digits = String::with_capacity(36);
    while digits.len() < 36 {
        let mut buf = [0u8; 64];
        getrandom::fill(&mut buf).map_err(|err| format!("генератор случайных чисел: {err}"))?;
        // Только байты меньше 250 (25 полных десятков): так все цифры равновероятны.
        for b in buf.into_iter().filter(|b| *b < 250) {
            if digits.len() < 36 {
                digits.push(char::from(b'0' + b % 10));
            }
        }
    }
    Ok(grouped(&digits))
}

/// Код, как его ввели (с пробелами, дефисами или без), — в виде `1742-0185-…`; не 36 цифр — `None`.
pub fn normalize(input: &str) -> Option<String> {
    let digits: String = input.chars().filter(|c| c.is_ascii_digit()).collect();
    (digits.len() == 36).then(|| grouped(&digits))
}

/// Закрытый ключ ящика, зашифрованный кодом: сообщение OpenPGP в текстовом виде с заголовками
/// `Passphrase-Format` и `Passphrase-Begin`; внутри — ключ в текстовом виде с `Autocrypt-Prefer-Encrypt`.
pub fn seal(key: &OwnKey, code: &str) -> Result<String, String> {
    let secret = crypt::secret_of(key)?;
    let mut inner = pgp::armor::Headers::new();
    inner.insert("Autocrypt-Prefer-Encrypt".into(), vec!["mutual".into()]);
    let armored_key = secret.to_armored_string(ArmorOptions { headers: Some(&inner), include_checksum: true }).map_err(e)?;
    let mut rng = rand::thread_rng();
    let mut builder = MessageBuilder::from_bytes("", armored_key.into_bytes()).seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES128);
    // SHA-256, 16 МБ на перебор одного кода — как у Delta Chat.
    builder.encrypt_with_password(StringToKey::new_default(&mut rng), &Password::from(code)).map_err(e)?;
    let mut outer = pgp::armor::Headers::new();
    outer.insert("Passphrase-Format".into(), vec!["numeric9x4".into()]);
    outer.insert("Passphrase-Begin".into(), vec![code.chars().take(2).collect()]);
    builder.to_armored_string(&mut rng, ArmorOptions { headers: Some(&outer), include_checksum: true }).map_err(|err| format!("ключ не зашифровался: {err}"))
}

/// Страница во вложении: ключ — внутри `<pre>`. Только ASCII: её откроет любая программа.
fn page(armored: &str) -> String {
    format!(
        "<!DOCTYPE html>\r\n<html><head><meta charset=\"utf-8\"><title>Autocrypt Setup Message</title></head><body>\r\n\
<h1>Autocrypt Setup Message</h1>\r\n\
<p>This is the Autocrypt setup file used to transfer settings and keys between clients. You can decrypt it using the \
Setup Code presented on your old device, and then import the contained key into your keyring.</p>\r\n\
<pre>\r\n{armored}\r\n</pre>\r\n</body></html>\r\n"
    )
}

/// Письмо себе с ключом ящика, зашифрованным кодом `code` (его покажут человеку).
pub fn message(account: &Account, key: &OwnKey, code: &str, date: i64) -> Result<Built, String> {
    use mail_builder::headers::{content_type::ContentType, raw::Raw};
    use mail_builder::mime::MimePart;
    let armored = seal(key, code)?.replace("\r\n", "\n").replace('\n', "\r\n");
    let message_id = crate::compose::new_message_id(account);
    let me = (account.name.clone(), account.email.clone());
    let text = MimePart::new(ContentType::new("text/plain").attribute("charset", "utf-8"), TEXT);
    // Страница — только ASCII, строки короткие: 7bit, как в примере Autocrypt, — её прочитает любая программа.
    let file = MimePart::new(ContentType::new(CONTENT_TYPE), page(armored.trim_end())).attachment(FILE).transfer_encoding("7bit");
    let raw = mail_builder::MessageBuilder::new()
        .from(me.clone())
        .to(me)
        .subject(SUBJECT)
        .date(date)
        .message_id(message_id.clone())
        .header(HEADER, Raw::new("v1"))
        .body(MimePart::new("multipart/mixed", vec![text, file]))
        .write_to_vec()
        .map_err(|err| format!("письмо не собралось: {err}"))?;
    Ok(Built { raw, message_id, recipients: vec![account.email.clone()] })
}

/// Письмо с переносом ключа: от кого, кому и первые цифры кода.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    /// Адрес отправителя в нижнем регистре.
    pub from: String,
    /// Адреса получателей в нижнем регистре.
    pub to: Vec<String>,
    /// Первые цифры кода (`Passphrase-Begin`), если программа их сообщила.
    pub begin: Option<String>,
}

fn parsed(raw: &[u8]) -> Option<mail_parser::Message<'_>> {
    mail_parser::MessageParser::default().parse(raw)
}

/// Зашифрованный ключ из письма: часть `application/autocrypt-setup` — от начала блока до первого его конца
/// (текст вокруг не нужен).
fn armored(msg: &mail_parser::Message) -> Option<String> {
    msg.parts
        .iter()
        .filter(|p| p.content_type().is_some_and(|ct| ct.ctype().eq_ignore_ascii_case("application") && ct.subtype().is_some_and(|s| s.eq_ignore_ascii_case("autocrypt-setup"))))
        .find_map(|p| {
            let text = String::from_utf8_lossy(p.contents());
            let start = text.find(BEGIN)?;
            let end = start + text[start..].find(END)? + END.len();
            Some(text[start..end].to_string())
        })
}

/// Есть ли заголовок `Autocrypt-Setup-Message` — быстро, без разбора письма (его проверяют у каждого
/// открытого письма).
fn has_header(raw: &[u8]) -> bool {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").or_else(|| raw.windows(2).position(|w| w == b"\n\n")).unwrap_or(raw.len());
    let name = HEADER.as_bytes();
    raw[..end].split(|b| *b == b'\n').any(|line| line.len() > name.len() && line[..name.len()].eq_ignore_ascii_case(name) && line[name.len()] == b':')
}

/// Письмо — перенос ключа (заголовок `Autocrypt-Setup-Message: v1` и зашифрованный ключ внутри); иначе `None`.
/// Другой версии заголовка — тоже `None`: такое письмо Autocrypt велит не трогать.
pub fn info(raw: &[u8]) -> Option<Info> {
    if !has_header(raw) {
        return None;
    }
    let msg = parsed(raw)?;
    if !msg.header_raw(HEADER)?.trim().eq_ignore_ascii_case("v1") {
        return None;
    }
    let block = armored(&msg)?;
    let lower = |a: Option<&str>| a.map(|a| a.trim().to_lowercase());
    let from = lower(msg.from().and_then(|l| l.first()).and_then(|a| a.address()))?;
    let to = msg.to().map(|l| l.iter().filter_map(|a| lower(a.address())).collect()).unwrap_or_default();
    // Заголовки блока — строки «Имя: значение» до первой пустой.
    let begin = block
        .lines()
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("Passphrase-Begin")).map(|(_, v)| v.trim().to_string()))
        .filter(|v| !v.is_empty() && v.len() <= 8 && v.bytes().all(|b| b.is_ascii_digit()));
    Some(Info { from, to, begin })
}

/// Открыть письмо кодом: закрытый ключ в текстовом виде (всё после конца блока ключа отброшено).
pub fn open(raw: &[u8], code: &str) -> Result<Vec<u8>, String> {
    let bad = || "Код установки не подошёл — проверьте цифры".to_string();
    let block = parsed(raw).as_ref().and_then(armored).ok_or_else(|| "В письме нет ключа: оно повреждено или это не перенос ключа".to_string())?;
    let (msg, _) = Message::from_armor(block.as_bytes()).map_err(|_| "Ключ в письме повреждён".to_string())?;
    if !msg.is_encrypted() {
        return Err("Ключ в письме не зашифрован кодом — такое письмо не принимается".into());
    }
    let mut msg = msg.decrypt_with_password(&Password::from(code)).map_err(|_| bad())?;
    while msg.is_compressed() {
        msg = msg.decompress().map_err(|_| bad())?;
    }
    let plain = msg.as_data_vec().map_err(|_| bad())?;
    let end = b"-----END PGP PRIVATE KEY BLOCK-----";
    let cut = plain.windows(end.len()).position(|w| w == end).map_or(plain.len(), |p| p + end.len());
    Ok(plain[..cut].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::{Provider, Server};

    const EXAMPLE: &[u8] = include_bytes!("../testdata/autocrypt-setup-message.eml");
    const EXAMPLE_CODE: &str = "1742-0185-6197-1303-7016-8412-3581-4441-0597";
    const EXAMPLE_FPR: &str = "EB85BB5FA33A75E15E944E63F231550C4F47E38E";

    fn account(email: &str) -> Account {
        Account { email: email.into(), name: "Иван".into(), login: email.into(), password: "x".into(), provider: Provider::Other, imap: Server::new("127.0.0.1", 1), smtp: Server::new("127.0.0.1", 1) }
    }

    #[test]
    fn codes_are_nine_groups_of_four_digits() {
        let a = new_code().unwrap();
        let b = new_code().unwrap();
        assert_ne!(a, b);
        assert_eq!(a.len(), 44);
        assert!(a.split('-').all(|g| g.len() == 4 && g.bytes().all(|c| c.is_ascii_digit())), "{a}");
        assert_eq!(a.split('-').count(), 9);
        assert_eq!(normalize(&a.replace('-', " ")).as_deref(), Some(a.as_str()));
        assert_eq!(normalize(&a.replace('-', "")).as_deref(), Some(a.as_str()));
        assert_eq!(normalize(" 1742 0185-6197130370168412 3581 4441 0597\n").as_deref(), Some(EXAMPLE_CODE));
        assert_eq!(normalize("1742-0185"), None);
        assert_eq!(normalize(&format!("{a}1")), None);
    }

    #[test]
    fn the_spec_example_opens_with_its_code() {
        let i = info(EXAMPLE).unwrap();
        assert_eq!(i, Info { from: "alice@autocrypt.example".into(), to: vec!["alice@autocrypt.example".into()], begin: Some("17".into()) });
        assert!(open(EXAMPLE, "1742-0185-6197-1303-7016-8412-3581-4441-0598").unwrap_err().contains("не подошёл"));
        let key = open(EXAMPLE, EXAMPLE_CODE).unwrap();
        assert!(key.starts_with(b"-----BEGIN PGP PRIVATE KEY BLOCK-----"), "{}", String::from_utf8_lossy(&key));
        let own = crypt::import("alice@autocrypt.example", &key, "", 1).unwrap();
        assert_eq!(own.fingerprint, EXAMPLE_FPR);
        // Другая версия заголовка, письмо без заголовка или без ключа — не перенос ключа.
        let text = String::from_utf8_lossy(EXAMPLE);
        assert!(has_header(EXAMPLE));
        assert!(has_header(text.replace("Autocrypt-Setup-Message: v1", "autocrypt-setup-message: v1").as_bytes()));
        assert!(info(text.replace("Autocrypt-Setup-Message: v1", "X-Note: v1").as_bytes()).is_none());
        assert!(!has_header(b"Subject: hi\r\n\r\nAutocrypt-Setup-Message: v1 in the body\r\n"));
        assert!(info(text.replace("Autocrypt-Setup-Message: v1", "Autocrypt-Setup-Message: v2").as_bytes()).is_none());
        assert!(info(text.replace("application/autocrypt-setup", "text/html").as_bytes()).is_none());
    }

    #[test]
    fn own_key_goes_out_and_comes_back() {
        let a = account("Ivan@Example.com");
        let key = crypt::generate("ivan@example.com", "Иван", "Ivan@Example.com", 1).unwrap();
        let code = new_code().unwrap();
        let built = message(&a, &key, &code, 1_764_400_000).unwrap();
        assert_eq!(built.recipients, ["Ivan@Example.com"]);
        let raw = String::from_utf8(built.raw.clone()).unwrap();
        assert!(raw.contains("Autocrypt-Setup-Message: v1\r\n"), "{raw}");
        assert!(raw.contains("Subject: Autocrypt Setup Message\r\n"));
        assert!(raw.contains("Passphrase-Format: numeric9x4"));
        assert!(raw.contains(&format!("Passphrase-Begin: {}", &code[..2])));
        assert!(!raw.contains(&code), "кода в письме нет");
        assert!(!raw.contains("PRIVATE KEY"), "ключ — только зашифрованным");
        let i = info(&built.raw).unwrap();
        assert_eq!((i.from.as_str(), i.to.as_slice(), i.begin.as_deref()), ("ivan@example.com", &["ivan@example.com".to_string()][..], Some(&code[..2])));
        let back = open(&built.raw, &code).unwrap();
        assert!(String::from_utf8_lossy(&back).contains("Autocrypt-Prefer-Encrypt: mutual"));
        assert_eq!(crypt::import("ivan@example.com", &back, "", 2).unwrap().fingerprint, key.fingerprint);
        let mut wrong = code.clone().into_bytes();
        wrong[0] = if wrong[0] == b'9' { b'0' } else { wrong[0] + 1 };
        assert!(open(&built.raw, std::str::from_utf8(&wrong).unwrap()).is_err());
    }

    #[test]
    fn works_with_gnupg() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        if Command::new("gpg").arg("--version").output().is_err() {
            return;
        }
        let home = std::env::temp_dir().join(format!("ys-{}", &crate::new_id().unwrap()[..8]));
        std::fs::create_dir_all(&home).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let gpg = |args: &[&str], input: &[u8]| -> (Vec<u8>, String) {
            let mut child = Command::new("gpg")
                .env("GNUPGHOME", &home)
                .args(["--batch", "--yes", "--no-tty", "--pinentry-mode", "loopback"])
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(input).unwrap();
            let out = child.wait_with_output().unwrap();
            (out.stdout, String::from_utf8_lossy(&out.stderr).into_owned())
        };
        // «Ящик» → GnuPG: зашифрованное кодом открывается в GnuPG тем же кодом.
        let key = crypt::generate("ivan@example.com", "Иван", "ivan@example.com", 1).unwrap();
        let code = new_code().unwrap();
        let sealed = seal(&key, &code).unwrap();
        let (plain, err) = gpg(&["--passphrase", &code, "--decrypt"], sealed.as_bytes());
        assert!(String::from_utf8_lossy(&plain).contains("BEGIN PGP PRIVATE KEY BLOCK"), "{err}");
        // GnuPG → «Ящик»: ключ, зашифрованный в GnuPG (AES-128, SHA-256), — в письме себе.
        let (enc, err) = gpg(&["--passphrase", EXAMPLE_CODE, "--symmetric", "--armor", "--cipher-algo", "AES128", "--s2k-digest-algo", "SHA256"], &plain);
        assert!(!enc.is_empty(), "{err}");
        let letter = String::from_utf8_lossy(EXAMPLE);
        let start = letter.find(BEGIN).unwrap();
        let end = letter.find(END).unwrap() + END.len();
        let swapped = format!("{}{}{}", &letter[..start], String::from_utf8_lossy(&enc).trim(), &letter[end..]);
        let back = open(swapped.as_bytes(), EXAMPLE_CODE).unwrap();
        assert_eq!(crypt::import("ivan@example.com", &back, "", 2).unwrap().fingerprint, key.fingerprint);
        let _ = std::fs::remove_dir_all(home);
    }
}
