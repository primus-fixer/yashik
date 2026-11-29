//! Шифрование писем OpenPGP.
//!
//! - **Свой ключ** у ящика — запись kit «pgp_key»: закрытый ключ лежит в зашифрованной базе и сам уходит на
//!   другие устройства, как пароли ящиков. Ключ без пароля — его защищает база.
//! - **Ключи собеседников** «Ящик» берёт из заголовка Autocrypt их писем (запись «pgp_peer», тоже на всех
//!   устройствах), а свой открытый ключ кладёт в этот заголовок каждого своего письма. Так шифрование
//!   становится доступным само, без обмена ключами вручную.
//! - **Письмо шифруется по PGP/MIME** (RFC 3156) с защищёнными заголовками: всё письмо, и тема тоже, — внутри,
//!   снаружи — адреса, дата, цепочка и тема «...». Шифруется всем получателям и себе (копия в «Отправленных»
//!   читается), подписывается своим ключом. Скрытая копия — анонимным получателем: остальные не увидят,
//!   что письмо зашифровано и для него.
//! - **Входящее** расшифровывается своими ключами (PGP/MIME и текст «-----BEGIN PGP MESSAGE-----»), подпись
//!   проверяется ключом отправителя, если он известен; подписанное без шифрования (multipart/signed) — тоже.

use crate::Store;
use pgp::composed::{ArmorOptions, DetachedSignature, Deserializable, EncryptionCaps, KeyType, Message, MessageBuilder, SecretKeyParamsBuilder, SignedPublicSubKey, SubkeyParamsBuilder};
pub use pgp::composed::{SignedPublicKey, SignedSecretKey};
use pgp::crypto::{ecc_curve::ECCCurve, hash::HashAlgorithm, sym::SymmetricKeyAlgorithm};
use pgp::ser::Serialize as _;
use pgp::types::{CompressionAlgorithm, KeyDetails, Password};
use serde::{Deserialize, Serialize};
use smallvec::smallvec;

/// Свой ключ ящика: номер записи — номер ящика.
pub const KEY: &str = "pgp_key";
/// Ключ собеседника: номер записи — его адрес в нижнем регистре.
pub const PEER: &str = "pgp_peer";
/// Подтверждённый при встрече ключ собеседника: номер записи — его адрес в нижнем регистре.
pub const VERIFIED: &str = "pgp_verified";

/// Свой ключ ящика.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnKey {
    /// Номер ящика (адрес в нижнем регистре).
    pub account: String,
    /// Закрытый ключ в текстовом виде, без пароля.
    pub secret: String,
    /// Отпечаток — шестнадцатеричный, без пробелов.
    pub fingerprint: String,
    /// Когда ключ создан или добавлен (секунды Unix).
    pub created: i64,
}

/// Ключ собеседника.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    /// Адрес в нижнем регистре.
    pub addr: String,
    /// Открытый ключ — двоичный, в base64 (как в заголовке Autocrypt).
    pub key: String,
    pub fingerprint: String,
    /// Собеседник просит шифровать (prefer-encrypt=mutual).
    pub mutual: bool,
    /// Дата письма, из которого взят ключ: ключ из более старого письма прежний не заменяет.
    pub at: i64,
}

/// Ключ собеседника подтверждён: отпечаток сверили при встрече, по телефону или по QR-коду. Это отдельная запись,
/// а не поле ключа: ключ обновляется из писем, а подтверждение остаётся за отпечатком — пришёл другой ключ, и
/// видно, что он сменился после проверки.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verified {
    /// Адрес в нижнем регистре.
    pub addr: String,
    /// Отпечаток, который сверили, — шестнадцатеричный, без пробелов.
    pub fingerprint: String,
    /// Когда подтвердили (секунды Unix).
    pub at: i64,
}

/// Доверие к ключу собеседника.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Trust {
    /// Отпечаток сверен — это тот самый ключ.
    Verified,
    /// Сверяли другой ключ: ключ собеседника сменился после проверки.
    Changed,
}

fn e(err: impl std::fmt::Display) -> String {
    err.to_string()
}

fn rng() -> rand::rngs::ThreadRng {
    rand::thread_rng()
}

fn b64(s: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(s.trim()).ok()
}

fn b64e(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Отпечаток для людей: группы по четыре знака.
pub fn pretty(fingerprint: &str) -> String {
    fingerprint.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).to_uppercase()).collect::<Vec<_>>().join(" ")
}

fn hex(key: &impl KeyDetails) -> String {
    format!("{:X}", key.fingerprint())
}

/// Новый ключ ящика: Ed25519 (подпись) и Curve25519 (шифрование) — их понимают GnuPG, Thunderbird, Delta Chat
/// и почтовые программы на телефонах.
pub fn generate(account: &str, name: &str, email: &str, now: i64) -> Result<OwnKey, String> {
    let uid = if name.trim().is_empty() { format!("<{email}>") } else { format!("{} <{email}>", name.trim()) };
    let subkey = SubkeyParamsBuilder::default()
        .key_type(KeyType::ECDH(ECCCurve::Curve25519Legacy))
        .can_encrypt(EncryptionCaps::All)
        .passphrase(None)
        .build()
        .map_err(e)?;
    let params = SecretKeyParamsBuilder::default()
        .key_type(KeyType::Ed25519Legacy)
        .can_certify(true)
        .can_sign(true)
        .primary_user_id(uid)
        .passphrase(None)
        .preferred_symmetric_algorithms(smallvec![SymmetricKeyAlgorithm::AES256, SymmetricKeyAlgorithm::AES192, SymmetricKeyAlgorithm::AES128])
        .preferred_hash_algorithms(smallvec![HashAlgorithm::Sha256, HashAlgorithm::Sha384, HashAlgorithm::Sha512, HashAlgorithm::Sha224])
        .preferred_compression_algorithms(smallvec![CompressionAlgorithm::ZLIB, CompressionAlgorithm::ZIP])
        .subkey(subkey)
        .build()
        .map_err(e)?;
    let key = params.generate(rng()).map_err(|err| format!("ключ не создался: {err}"))?;
    own(account, &key, now)
}

fn own(account: &str, key: &SignedSecretKey, now: i64) -> Result<OwnKey, String> {
    let secret = key.to_armored_string(ArmorOptions::default()).map_err(e)?;
    Ok(OwnKey { account: account.to_string(), secret, fingerprint: hex(&key.primary_key), created: now })
}

/// Свой ключ из файла другой программы (GnuPG, Thunderbird): закрытый ключ в текстовом или двоичном виде;
/// пароль ключа снимается — дальше ключ защищает база.
pub fn import(account: &str, data: &[u8], password: &str, now: i64) -> Result<OwnKey, String> {
    let (mut key, _) = SignedSecretKey::from_reader_single(data).map_err(|_| "В файле нет закрытого ключа OpenPGP".to_string())?;
    key.verify_bindings().map_err(|err| format!("Ключ повреждён: {err}"))?;
    let pw: Password = password.into();
    let locked = key.primary_key.secret_params().is_encrypted() || key.secret_subkeys.iter().any(|k| k.key.secret_params().is_encrypted());
    if locked {
        if password.is_empty() {
            return Err("Ключ защищён паролем — впишите его".into());
        }
        if key.primary_key.secret_params().is_encrypted() {
            key.primary_key.remove_password(&pw).map_err(|_| "Пароль ключа не подошёл".to_string())?;
        }
        for sub in key.secret_subkeys.iter_mut() {
            if sub.key.secret_params().is_encrypted() {
                sub.key.remove_password(&pw).map_err(|_| "Пароль ключа не подошёл".to_string())?;
            }
        }
    }
    let public = key.to_public_key();
    if encryption_keys(&public).is_empty() {
        return Err("Этим ключом нельзя расшифровывать письма: у него нет ключа для шифрования".into());
    }
    own(account, &key, now)
}

/// Закрытый ключ из записи.
pub fn secret_of(k: &OwnKey) -> Result<SignedSecretKey, String> {
    SignedSecretKey::from_string(&k.secret).map(|(key, _)| key).map_err(|err| format!("ключ ящика не читается: {err}"))
}

/// Открытый ключ в текстовом виде — его можно отправить собеседнику или выложить на сайт.
pub fn armored_public(k: &OwnKey) -> Result<String, String> {
    secret_of(k)?.to_public_key().to_armored_string(ArmorOptions::default()).map_err(e)
}

/// Закрытый ключ с паролем в текстовом виде — для другой программы (GnuPG, Thunderbird).
pub fn armored_secret(k: &OwnKey, password: &str) -> Result<String, String> {
    let mut key = secret_of(k)?;
    let pw: Password = password.into();
    key.primary_key.set_password(rng(), &pw).map_err(e)?;
    for sub in key.secret_subkeys.iter_mut() {
        sub.key.set_password(rng(), &pw).map_err(e)?;
    }
    key.to_armored_string(ArmorOptions::default()).map_err(e)
}

/// Свои ключи всех ящиков — ими расшифровываются письма.
pub fn own_keys(st: &Store) -> Vec<(OwnKey, SignedSecretKey)> {
    st.list::<OwnKey>(KEY).unwrap_or_default().into_iter().filter_map(|k| secret_of(&k).ok().map(|s| (k, s))).collect()
}

/// Свой ключ ящика `account`.
pub fn own_key(st: &Store, account: &str) -> Option<(OwnKey, SignedSecretKey)> {
    let k: OwnKey = st.get(KEY, account).ok().flatten()?;
    secret_of(&k).ok().map(|s| (k, s))
}

/// Ключ собеседника по адресу.
pub fn peer(st: &Store, addr: &str) -> Option<(Peer, SignedPublicKey)> {
    let p: Peer = st.get(PEER, &addr.trim().to_lowercase()).ok().flatten()?;
    peer_key(&p).map(|k| (p, k))
}

pub fn peer_key(p: &Peer) -> Option<SignedPublicKey> {
    let bytes = b64(&p.key)?;
    SignedPublicKey::from_bytes(&bytes[..]).ok()
}

/// Ключи для шифрования сертификата: подключи, которым это разрешено (и сам ключ, если подключей нет), не
/// просроченные.
pub fn encryption_keys(cert: &SignedPublicKey) -> Vec<&SignedPublicSubKey> {
    let now = std::time::SystemTime::now();
    cert.public_subkeys
        .iter()
        .filter(|sub| {
            sub.key.algorithm().can_encrypt()
                && sub.signatures.iter().any(|sig| {
                    let flags = sig.key_flags();
                    let allowed = flags.encrypt_comms() || flags.encrypt_storage();
                    let created: std::time::SystemTime = sub.key.created_at().into();
                    let alive = sig.key_expiration_time().is_none_or(|d| created + std::time::Duration::from(d) > now);
                    allowed && alive
                })
        })
        .collect()
}

// ---------------------------------------------------------------- подтверждение ключа

/// Отпечаток без пробелов и двоеточий, заглавными буквами.
pub fn clean_fingerprint(text: &str) -> String {
    text.chars().filter(|c| c.is_ascii_hexdigit()).collect::<String>().to_uppercase()
}

/// Подтверждён ли ключ собеседника `addr` с отпечатком `fingerprint`: `None` — не проверяли.
pub fn trust(st: &Store, addr: &str, fingerprint: &str) -> Option<Trust> {
    let v: Verified = st.get(VERIFIED, &addr.trim().to_lowercase()).ok().flatten()?;
    Some(if v.fingerprint == clean_fingerprint(fingerprint) { Trust::Verified } else { Trust::Changed })
}

/// Подтвердить ключ собеседника: отпечатки сверены. Подтверждается только тот ключ, что сейчас известен
/// по письмам: `fingerprint` — тот, что видел человек, — должен с ним совпасть.
pub fn confirm(st: &mut Store, addr: &str, fingerprint: &str, now: i64) -> Result<(), String> {
    let addr = addr.trim().to_lowercase();
    let (p, _) = peer(st, &addr).ok_or_else(|| format!("Ключа {addr} нет — он появится, когда придёт письмо от собеседника"))?;
    if p.fingerprint != clean_fingerprint(fingerprint) {
        return Err(format!("Ключ {addr} сменился, пока его проверяли, — сверьте отпечатки снова"));
    }
    st.put(VERIFIED, &addr.clone(), &Verified { addr, fingerprint: p.fingerprint, at: now }).map_err(e)
}

/// Отпечаток своего ключа для QR-кода: `OPENPGP4FPR:<отпечаток>#a=<адрес>` — так его понимают OpenKeychain и
/// Delta Chat (и «Ящик» на телефоне собеседника).
pub fn fingerprint_uri(fingerprint: &str, addr: &str) -> String {
    let mut a = String::new();
    for b in addr.trim().to_lowercase().bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            a.push(char::from(b));
        } else {
            a.push_str(&format!("%{b:02X}"));
        }
    }
    format!("OPENPGP4FPR:{}#a={a}", clean_fingerprint(fingerprint))
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = s.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Что в QR-коде ключа: отпечаток (40 знаков у ключей v4, 64 — у v6) и адрес, если он есть
/// (`OPENPGP4FPR:…#a=…`, у Delta Chat — ещё `&n=…&i=…&s=…`, их не трогаем). Не QR ключа — `None`.
pub fn parse_fingerprint_uri(text: &str) -> Option<(String, Option<String>)> {
    let t = text.trim();
    let rest = t.get(..12).filter(|p| p.eq_ignore_ascii_case("openpgp4fpr:")).and(t.get(12..))?;
    let (fpr, frag) = rest.split_once('#').unwrap_or((rest, ""));
    let fpr: String = fpr.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_uppercase();
    if !(fpr.len() == 40 || fpr.len() == 64) || !fpr.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let addr = frag.split('&').find_map(|kv| kv.strip_prefix("a=")).and_then(percent_decode).map(|a| a.trim().to_lowercase()).filter(|a| a.contains('@'));
    Some((fpr, addr))
}

// ---------------------------------------------------------------- Autocrypt

/// Заголовок Autocrypt своего письма: адрес, «шифруйте мне» и открытый ключ (строками по 76 знаков: длинный
/// заголовок переносится по пробелам).
pub fn autocrypt(email: &str, key: &SignedSecretKey) -> Result<String, String> {
    let bytes = key.to_public_key().to_bytes().map_err(e)?;
    let data = b64e(&bytes);
    let folded = data.as_bytes().chunks(76).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join(" ");
    Ok(format!("addr={email}; prefer-encrypt=mutual; keydata={folded}"))
}

/// Ключ собеседника из заголовка Autocrypt его письма: адрес в заголовке — адрес отправителя, ключ цел и
/// годится для шифрования. Незнакомый обязательный параметр — заголовок не учитывается (так велит Autocrypt).
pub fn peer_from(value: &str, from: &str, date: i64) -> Option<Peer> {
    let mut addr = None;
    let mut mutual = false;
    let mut keydata = None;
    for part in value.split(';') {
        let (name, val) = part.split_once('=')?;
        let name = name.trim().to_ascii_lowercase();
        let val = val.trim();
        match name.as_str() {
            "addr" => addr = Some(val.trim_matches(['<', '>']).trim().to_lowercase()),
            "prefer-encrypt" => mutual = val.eq_ignore_ascii_case("mutual"),
            "keydata" => keydata = Some(val.split_whitespace().collect::<String>()),
            n if n.starts_with('_') => {}
            _ => return None,
        }
    }
    let addr = addr?;
    if addr.is_empty() || !addr.eq_ignore_ascii_case(from.trim()) {
        return None;
    }
    let bytes = b64(&keydata?)?;
    let key = SignedPublicKey::from_bytes(&bytes[..]).ok()?;
    key.verify_bindings().ok()?;
    if encryption_keys(&key).is_empty() {
        return None;
    }
    Some(Peer { addr, key: b64e(&bytes), fingerprint: hex(&key.primary_key), mutual, at: date })
}

/// Запомнить ключ собеседника: новый — сразу, известный — если письмо новее и что-то поменялось. Запись
/// уходит на другие устройства — поэтому без изменений её не трогаем.
pub fn note(st: &mut Store, peer: Peer) -> Result<bool, String> {
    let old: Option<Peer> = st.get(PEER, &peer.addr).map_err(e)?;
    if let Some(old) = &old {
        if old.at >= peer.at || (old.key == peer.key && old.mutual == peer.mutual) {
            return Ok(false);
        }
    }
    st.put(PEER, &peer.addr.clone(), &peer).map_err(e)?;
    Ok(true)
}

// ---------------------------------------------------------------- шифрование

/// Кому шифровать: получатели (видят друг друга), скрытая копия (анонимно) и свой ключ — им и подписать.
pub struct Lock {
    pub to: Vec<SignedPublicKey>,
    pub hidden: Vec<SignedPublicKey>,
    pub signer: SignedSecretKey,
}

/// Зашифровать и подписать данные: сообщение OpenPGP в текстовом виде (SEIPDv1 — его читают все программы).
pub fn encrypt(data: &[u8], lock: &Lock) -> Result<String, String> {
    let mut builder = MessageBuilder::from_bytes("", data.to_vec()).seipd_v1(rng(), SymmetricKeyAlgorithm::AES256);
    let me = lock.signer.to_public_key();
    for cert in lock.to.iter().chain(std::iter::once(&me)) {
        let keys = encryption_keys(cert);
        let key = keys.last().ok_or_else(|| format!("ключ {} не годится для шифрования", pretty(&hex(&cert.primary_key))))?;
        builder.encrypt_to_key(rng(), *key).map_err(e)?;
    }
    for cert in &lock.hidden {
        let keys = encryption_keys(cert);
        let key = keys.last().ok_or_else(|| format!("ключ {} не годится для шифрования", pretty(&hex(&cert.primary_key))))?;
        builder.encrypt_to_key_anonymous(rng(), *key).map_err(e)?;
    }
    builder.sign(&lock.signer.primary_key, Password::empty(), HashAlgorithm::Sha256);
    builder.to_armored_string(rng(), ArmorOptions::default()).map_err(|err| format!("письмо не зашифровалось: {err}"))
}

/// Подпись письма.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Signature {
    /// Подпись верна — ключом собеседника с этим отпечатком.
    Valid { fingerprint: String },
    /// Подпись есть, но ключа отправителя нет — проверить нечем.
    Unknown,
    /// Подпись не сходится: письмо изменено или подписано не тем ключом.
    Bad,
}

/// Расшифровать сообщение OpenPGP своими ключами; подпись — проверить ключом отправителя.
pub fn decrypt(data: &[u8], keys: &[SignedSecretKey], sender: Option<&SignedPublicKey>) -> Result<(Vec<u8>, Option<Signature>), String> {
    let (msg, _) = Message::from_reader(std::io::BufReader::new(data)).map_err(|_| "это не сообщение OpenPGP".to_string())?;
    if !msg.is_encrypted() {
        return Err("сообщение не зашифровано".into());
    }
    let pws: Vec<Password> = keys.iter().map(|_| Password::empty()).collect();
    // GnuPG 2.3 и новее шифрует своим вариантом AEAD (OCB, пакет 20) — такие письма тоже читаются.
    let ring = pgp::composed::TheRing { secret_keys: keys.iter().collect(), key_passwords: pws.iter().collect(), decrypt_options: pgp::composed::DecryptionOptions::new().enable_gnupg_aead(), ..Default::default() };
    let (mut msg, _) = msg.decrypt_the_ring(ring, true).map_err(|err| match err {
        pgp::errors::Error::MissingKey => "нет ключа: письмо зашифровано не для ваших ящиков".to_string(),
        other => format!("не расшифровалось: {other}"),
    })?;
    while msg.is_compressed() {
        msg = msg.decompress().map_err(e)?;
    }
    let plain = msg.as_data_vec().map_err(e)?;
    let signature = msg.is_signed().then(|| check(sender, |key| msg.verify(key).map(|_| ())));
    Ok((plain, signature))
}

/// Проверка подписи ключом отправителя: сам ключ или любой его подключ.
fn check(sender: Option<&SignedPublicKey>, verify: impl Fn(&dyn pgp::types::VerifyingKey) -> pgp::errors::Result<()>) -> Signature {
    let Some(cert) = sender else { return Signature::Unknown };
    if verify(cert).is_ok() || cert.public_subkeys.iter().any(|sub| verify(sub).is_ok()) {
        Signature::Valid { fingerprint: hex(&cert.primary_key) }
    } else {
        Signature::Bad
    }
}

/// Отдельная подпись (multipart/signed): данные — как в письме, строки — с CRLF.
pub fn verify_detached(data: &[u8], signature: &[u8], sender: Option<&SignedPublicKey>) -> Signature {
    let Ok((sig, _)) = DetachedSignature::from_reader_single(signature) else { return Signature::Bad };
    let Some(cert) = sender else { return Signature::Unknown };
    let data = crlf(data);
    if sig.signature.verify(cert, &data[..]).is_ok() || cert.public_subkeys.iter().any(|sub| sig.signature.verify(sub, &data[..]).is_ok()) {
        Signature::Valid { fingerprint: hex(&cert.primary_key) }
    } else {
        Signature::Bad
    }
}

fn crlf(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 32);
    for (i, b) in data.iter().enumerate() {
        if *b == b'\n' && (i == 0 || data[i - 1] != b'\r') {
            out.push(b'\r');
        }
        out.push(*b);
    }
    out
}

// ---------------------------------------------------------------- письмо

/// Как письмо зашифровано и подписано — для экрана.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Seal {
    /// Письмо было зашифровано (и расшифровано, если нет `error`).
    pub encrypted: bool,
    pub signature: Option<Signature>,
    /// Не расшифровалось — почему.
    pub error: Option<String>,
}

/// Письмо для показа: расшифрованное (или как есть) и что с шифрованием и подписью.
pub struct Opened {
    pub raw: Vec<u8>,
    pub seal: Seal,
}

/// Заголовки и тело письма: границы — по первой пустой строке.
fn split(raw: &[u8]) -> (&[u8], &[u8]) {
    if let Some(p) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
        return (&raw[..p + 2], &raw[p + 4..]);
    }
    if let Some(p) = raw.windows(2).position(|w| w == b"\n\n") {
        return (&raw[..p + 1], &raw[p + 2..]);
    }
    (raw, &[])
}

/// Заголовки по одному: имя и строки целиком (с продолжениями).
fn fields(head: &[u8]) -> Vec<(String, &[u8])> {
    let mut starts: Vec<usize> = Vec::new();
    let mut pos = 0;
    for line in head.split_inclusive(|b| *b == b'\n') {
        let continuation = line.first().is_some_and(|b| *b == b' ' || *b == b'\t');
        if !continuation || starts.is_empty() {
            starts.push(pos);
        }
        pos += line.len();
    }
    starts
        .iter()
        .enumerate()
        .map(|(i, &s)| {
            let raw = &head[s..starts.get(i + 1).copied().unwrap_or(head.len())];
            let name = raw.iter().position(|b| *b == b':').map(|p| String::from_utf8_lossy(&raw[..p]).trim().to_ascii_lowercase()).unwrap_or_default();
            (name, raw)
        })
        .collect()
}

/// Параметр заголовка Content-Type (`boundary`, `protocol`, `protected-headers`).
fn param(value: &str, name: &str) -> Option<String> {
    value.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim().trim_matches('"').to_string())
    })
}

fn header_value(head: &[u8], name: &str) -> Option<String> {
    fields(head).into_iter().find(|(n, _)| n == name).map(|(_, raw)| {
        let text = String::from_utf8_lossy(raw);
        let value = text.split_once(':').map_or("", |(_, v)| v);
        value.split_whitespace().collect::<Vec<_>>().join(" ")
    })
}

/// Части письма multipart — байты как в письме: CRLF перед разделителем принадлежит разделителю.
fn parts<'a>(body: &'a [u8], boundary: &str) -> Vec<&'a [u8]> {
    let delim = format!("--{boundary}");
    let d = delim.as_bytes();
    // Начала строк-разделителей: (начало строки, конец строки с переводом, закрывающий ли).
    let mut marks: Vec<(usize, usize, bool)> = Vec::new();
    let mut i = 0;
    while i + d.len() <= body.len() {
        let at_line = i == 0 || body[i - 1] == b'\n';
        if at_line && &body[i..i + d.len()] == d {
            let close = body.get(i + d.len()..i + d.len() + 2) == Some(b"--");
            let end = body[i..].iter().position(|b| *b == b'\n').map_or(body.len(), |p| i + p + 1);
            marks.push((i, end, close));
            if close {
                break;
            }
            i = end;
            continue;
        }
        i += 1;
    }
    let mut out = Vec::new();
    for w in marks.windows(2) {
        let (start, end) = (w[0].1, w[1].0);
        let mut stop = end;
        if stop > start && body[stop - 1] == b'\n' {
            stop -= 1;
            if stop > start && body[stop - 1] == b'\r' {
                stop -= 1;
            }
        }
        out.push(&body[start..stop.max(start)]);
    }
    out
}

/// Тело части без заголовков, с раскодированием base64 и quoted-printable (через mail-parser).
fn decoded(part: &[u8]) -> Vec<u8> {
    match mail_parser::MessageParser::default().parse(part) {
        Some(m) => m.root_part().contents().to_vec(),
        None => split(part).1.to_vec(),
    }
}

/// Зашифровано ли письмо (PGP/MIME или текстом).
pub fn is_encrypted(raw: &[u8]) -> bool {
    let (head, body) = split(raw);
    let ct = header_value(head, "content-type").unwrap_or_default().to_ascii_lowercase();
    if ct.starts_with("multipart/encrypted") {
        return true;
    }
    body.windows(27).any(|w| w == b"-----BEGIN PGP MESSAGE-----")
}

/// Есть ли у письма что открывать или проверять: зашифровано или подписано (multipart/signed).
pub fn sealed(raw: &[u8]) -> bool {
    if is_encrypted(raw) {
        return true;
    }
    let ct = header_value(split(raw).0, "content-type").unwrap_or_default();
    ct.to_ascii_lowercase().starts_with("multipart/signed") && param(&ct, "protocol").is_some_and(|p| p.eq_ignore_ascii_case("application/pgp-signature"))
}

/// Письмо для показа: расшифровать (PGP/MIME, текст), проверить подпись. `sender` — ключ отправителя по адресу.
pub fn open(raw: &[u8], keys: &[SignedSecretKey], sender: &dyn Fn(&str) -> Option<SignedPublicKey>) -> Opened {
    let (head, body) = split(raw);
    let ct = header_value(head, "content-type").unwrap_or_default();
    let lower = ct.to_ascii_lowercase();
    let from = mail_parser::MessageParser::default().parse_headers(head).and_then(|m| m.from().and_then(|l| l.first()).and_then(|a| a.address()).map(str::to_lowercase)).unwrap_or_default();
    let sender_key = || if from.is_empty() { None } else { sender(&from) };
    let plain = || Opened { raw: raw.to_vec(), seal: Seal::default() };

    if lower.starts_with("multipart/encrypted") {
        let Some(boundary) = param(&ct, "boundary") else { return plain() };
        let data = parts(body, &boundary).into_iter().map(decoded).find(|d| d.windows(27).any(|w| w == b"-----BEGIN PGP MESSAGE-----"));
        let Some(data) = data else { return plain() };
        return match decrypt(&data, keys, sender_key().as_ref()) {
            Ok((inner, signature)) => Opened { raw: merge(head, &inner), seal: Seal { encrypted: true, signature, error: None } },
            Err(err) => Opened { raw: raw.to_vec(), seal: Seal { encrypted: true, signature: None, error: Some(err) } },
        };
    }
    if lower.starts_with("multipart/signed") && param(&ct, "protocol").is_some_and(|p| p.eq_ignore_ascii_case("application/pgp-signature")) {
        let Some(boundary) = param(&ct, "boundary") else { return plain() };
        let list = parts(body, &boundary);
        if list.len() >= 2 {
            let signature = verify_detached(list[0], &decoded(list[1]), sender_key().as_ref());
            return Opened { raw: raw.to_vec(), seal: Seal { encrypted: false, signature: Some(signature), error: None } };
        }
        return plain();
    }
    // Текстом: блок «-----BEGIN PGP MESSAGE-----» в простом письме.
    if lower.is_empty() || lower.starts_with("text/plain") {
        let text = decoded(raw);
        let Some(start) = text.windows(27).position(|w| w == b"-----BEGIN PGP MESSAGE-----") else { return plain() };
        let end_mark = b"-----END PGP MESSAGE-----";
        let end = text[start..].windows(end_mark.len()).position(|w| w == end_mark).map_or(text.len(), |p| start + p + end_mark.len());
        return match decrypt(&text[start..end], keys, sender_key().as_ref()) {
            Ok((inner, signature)) => {
                let mut out = Vec::new();
                for (name, raw_field) in fields(head) {
                    if !name.starts_with("content-") && name != "mime-version" {
                        out.extend_from_slice(raw_field);
                    }
                }
                out.extend_from_slice(b"MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n");
                out.extend_from_slice(&text[..start]);
                out.extend_from_slice(String::from_utf8_lossy(&inner).as_bytes());
                out.extend_from_slice(&text[end..]);
                Opened { raw: out, seal: Seal { encrypted: true, signature, error: None } }
            }
            Err(err) => Opened { raw: raw.to_vec(), seal: Seal { encrypted: true, signature: None, error: Some(err) } },
        };
    }
    plain()
}

/// Внешние заголовки письма и расшифрованная часть: заголовки, которые есть внутри (защищённые: тема, адреса,
/// дата), берутся оттуда; Content-* — только изнутри.
fn merge(outer_head: &[u8], inner: &[u8]) -> Vec<u8> {
    let (inner_head, _) = split(inner);
    let inside: Vec<String> = fields(inner_head).into_iter().map(|(n, _)| n).collect();
    let mut out = Vec::with_capacity(outer_head.len() + inner.len());
    for (name, raw_field) in fields(outer_head) {
        if name.starts_with("content-") || name == "mime-version" || inside.contains(&name) {
            continue;
        }
        out.extend_from_slice(raw_field);
    }
    out.extend_from_slice(b"MIME-Version: 1.0\r\n");
    out.extend_from_slice(inner);
    out
}

/// Текст письма для поиска и начала текста в списке; зашифрованное — расшифровать своими ключами (тема,
/// вложения — изнутри).
pub fn index(raw: &[u8], keys: &[SignedSecretKey]) -> crate::maildb::Indexed {
    use crate::maildb::Indexed;
    if !is_encrypted(raw) {
        return Indexed { text: crate::letter::text_of(raw), ..Default::default() };
    }
    let opened = open(raw, keys, &|_| None);
    if opened.seal.error.is_some() || !opened.seal.encrypted || keys.is_empty() {
        // Не расшифровать: в начале текста — не служебные строки, а пусто.
        return Indexed { text: String::new(), encrypted: true, ..Default::default() };
    }
    let subject = mail_parser::MessageParser::default().parse_headers(&opened.raw).and_then(|m| m.subject().map(str::to_string));
    let attachments = !crate::letter::attachments(&opened.raw).is_empty();
    Indexed { text: crate::letter::text_of(&opened.raw), encrypted: true, subject, attachments: Some(attachments) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::{Account, Provider, Server};
    use crate::compose::{self, Crypt, Draft};

    fn account(email: &str) -> Account {
        Account { email: email.into(), name: "Тест".into(), login: email.into(), password: "x".into(), provider: Provider::Other, imap: Server::new("127.0.0.1", 1), smtp: Server::new("127.0.0.1", 1) }
    }

    fn key(email: &str) -> (OwnKey, SignedSecretKey) {
        let k = generate(email, "Тест", email, 100).unwrap();
        let s = secret_of(&k).unwrap();
        (k, s)
    }

    #[test]
    fn keys_autocrypt_and_round_trip() {
        let (alice_rec, alice) = key("alice@example.com");
        let (_, bob) = key("bob@example.com");
        let (_, carol) = key("carol@example.com");
        assert_eq!(alice_rec.fingerprint.len(), 40);
        assert_eq!(pretty("abcd1234ef"), "ABCD 1234 EF");
        // Заголовок Autocrypt: адрес, «шифруйте мне», ключ — строками; из него — ключ собеседника.
        let header = autocrypt("bob@example.com", &bob).unwrap();
        assert!(header.starts_with("addr=bob@example.com; prefer-encrypt=mutual; keydata="), "{header}");
        assert!(header.split(' ').all(|w| w.len() <= 90));
        let peer = peer_from(&header, "Bob@Example.com", 500).unwrap();
        assert!(peer.mutual);
        assert_eq!(peer.fingerprint, format!("{:X}", bob.primary_key.fingerprint()));
        assert!(peer_from(&header, "mallory@example.com", 500).is_none(), "адрес не отправителя");
        assert!(peer_from(&format!("{header}; critical=1"), "bob@example.com", 500).is_none(), "незнакомый обязательный параметр");
        assert!(peer_from(&format!("{header}; _note=1"), "bob@example.com", 500).is_some());
        assert!(peer_from("addr=bob@example.com; keydata=AAAA", "bob@example.com", 500).is_none());
        let bob_cert = peer_key(&peer).unwrap();
        // Алиса пишет Бобу: Боб читает, Алиса — тоже (своя копия), Кэрол — нет; подпись Алисы верна.
        let lock = Lock { to: vec![bob_cert], hidden: vec![], signer: alice.clone() };
        let armored = encrypt("Секретная встреча в пятницу".as_bytes(), &lock).unwrap();
        assert!(armored.contains("-----BEGIN PGP MESSAGE-----"));
        let alice_cert = alice.to_public_key();
        let (plain, sig) = decrypt(armored.as_bytes(), std::slice::from_ref(&bob), Some(&alice_cert)).unwrap();
        assert_eq!(String::from_utf8(plain).unwrap(), "Секретная встреча в пятницу");
        assert_eq!(sig, Some(Signature::Valid { fingerprint: alice_rec.fingerprint.clone() }));
        assert!(decrypt(armored.as_bytes(), std::slice::from_ref(&alice), None).is_ok());
        assert_eq!(decrypt(armored.as_bytes(), std::slice::from_ref(&bob), None).unwrap().1, Some(Signature::Unknown));
        assert_eq!(decrypt(armored.as_bytes(), std::slice::from_ref(&bob), Some(&carol.to_public_key())).unwrap().1, Some(Signature::Bad));
        assert!(decrypt(armored.as_bytes(), std::slice::from_ref(&carol), None).unwrap_err().contains("нет ключа"));
        // Скрытая копия — анонимный получатель: Кэрол читает, номера её ключа в письме нет.
        let hidden = encrypt(b"bcc", &Lock { to: vec![], hidden: vec![carol.to_public_key()], signer: alice.clone() }).unwrap();
        assert_eq!(decrypt(hidden.as_bytes(), &[carol], None).unwrap().0, b"bcc");
    }

    #[test]
    fn imported_key_loses_its_password() {
        let (_, mut key) = key("dave@example.com");
        let pw: Password = "пароль-ключа".into();
        key.primary_key.set_password(rng(), &pw).unwrap();
        for sub in key.secret_subkeys.iter_mut() {
            sub.key.set_password(rng(), &pw).unwrap();
        }
        let armored = key.to_armored_string(ArmorOptions::default()).unwrap();
        assert!(import("dave@example.com", armored.as_bytes(), "", 1).unwrap_err().contains("паролем"));
        assert!(import("dave@example.com", armored.as_bytes(), "не тот", 1).unwrap_err().contains("не подошёл"));
        let rec = import("dave@example.com", armored.as_bytes(), "пароль-ключа", 1).unwrap();
        let open_key = secret_of(&rec).unwrap();
        assert!(!open_key.primary_key.secret_params().is_encrypted());
        // Ключом без пароля расшифровывается письмо, зашифрованное прежнему.
        let lock = Lock { to: vec![], hidden: vec![], signer: open_key.clone() };
        let armored_msg = encrypt(b"hi", &lock).unwrap();
        assert_eq!(decrypt(armored_msg.as_bytes(), &[open_key], None).unwrap().0, b"hi");
        assert!(import("dave@example.com", b"not a key", "", 1).is_err());
        // Сохранённый с паролем закрытый ключ добавляется обратно — с тем же отпечатком.
        let saved = armored_secret(&rec, "новый-пароль").unwrap();
        assert!(import("dave@example.com", saved.as_bytes(), "", 1).is_err());
        assert_eq!(import("dave@example.com", saved.as_bytes(), "новый-пароль", 1).unwrap().fingerprint, rec.fingerprint);
    }

    #[test]
    fn peers_update_only_when_newer_and_changed() {
        let dir = std::env::temp_dir().join(format!("yashik-crypt-{}", crate::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut st = crate::open(&dir.join("yashik.db"), &[5u8; 32], "aaaa").unwrap();
        let (_, k1) = key("eve@example.com");
        let (_, k2) = key("eve@example.com");
        let p1 = peer_from(&autocrypt("eve@example.com", &k1).unwrap(), "eve@example.com", 100).unwrap();
        let p2 = peer_from(&autocrypt("eve@example.com", &k2).unwrap(), "eve@example.com", 200).unwrap();
        assert!(note(&mut st, p1.clone()).unwrap());
        assert!(!note(&mut st, Peer { at: 150, ..p1.clone() }).unwrap(), "тот же ключ — запись не трогается");
        assert!(note(&mut st, p2.clone()).unwrap(), "новый ключ из нового письма");
        assert!(!note(&mut st, Peer { at: 120, ..p1 }).unwrap(), "старое письмо не возвращает старый ключ");
        assert_eq!(peer(&st, "EVE@example.com").unwrap().0.fingerprint, p2.fingerprint);
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn peer_key_is_confirmed_by_fingerprint_and_qr() {
        let dir = std::env::temp_dir().join(format!("yashik-crypt-{}", crate::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut st = crate::open(&dir.join("yashik.db"), &[5u8; 32], "aaaa").unwrap();
        let (_, k1) = key("eve@example.com");
        let (_, k2) = key("eve@example.com");
        let p1 = peer_from(&autocrypt("eve@example.com", &k1).unwrap(), "eve@example.com", 100).unwrap();
        note(&mut st, p1.clone()).unwrap();
        assert_eq!(trust(&st, "eve@example.com", &p1.fingerprint), None);
        assert!(confirm(&mut st, "Eve@example.com", "ABCD", 1).unwrap_err().contains("сменился"));
        assert!(confirm(&mut st, "nobody@example.com", &p1.fingerprint, 1).unwrap_err().contains("нет"));
        // Отпечаток — как его видел человек: группами, строчными буквами.
        confirm(&mut st, "Eve@Example.com", &pretty(&p1.fingerprint).to_lowercase(), 1).unwrap();
        assert_eq!(trust(&st, "EVE@example.com", &p1.fingerprint), Some(Trust::Verified));
        // Новый ключ из письма: подтверждение — за прежним отпечатком, видно, что ключ сменился.
        let p2 = peer_from(&autocrypt("eve@example.com", &k2).unwrap(), "eve@example.com", 200).unwrap();
        note(&mut st, p2.clone()).unwrap();
        assert_eq!(trust(&st, "eve@example.com", &p2.fingerprint), Some(Trust::Changed));
        // QR-код: отпечаток и адрес; у Delta Chat — ещё имя и приглашение, они не мешают.
        let uri = fingerprint_uri(&pretty(&p2.fingerprint), "Eve@Example.com");
        assert_eq!(uri, format!("OPENPGP4FPR:{}#a=eve%40example.com", p2.fingerprint));
        assert_eq!(parse_fingerprint_uri(&uri), Some((p2.fingerprint.clone(), Some("eve@example.com".into()))));
        let delta = format!("openpgp4fpr:{}#a=eve%40example.com&n=Eve&i=abc&s=def", p2.fingerprint.to_lowercase());
        assert_eq!(parse_fingerprint_uri(&delta), Some((p2.fingerprint.clone(), Some("eve@example.com".into()))));
        assert_eq!(parse_fingerprint_uri(&format!("OPENPGP4FPR:{}", p2.fingerprint)), Some((p2.fingerprint.clone(), None)));
        assert!(parse_fingerprint_uri("OPENPGP4FPR:1234ABCD").is_none());
        assert!(parse_fingerprint_uri("https://example.com/").is_none());
        assert!(parse_fingerprint_uri("ключ ключ ключ").is_none());
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn encrypted_letter_with_protected_headers() {
        let (_, alice) = key("alice@example.com");
        let (_, bob) = key("bob@example.com");
        let a = account("alice@example.com");
        let d = Draft { account: "alice@example.com".into(), to: "Боб <bob@example.com>".into(), bcc: "carol@example.com".into(), subject: "Тайный план".into(), body: "Встречаемся у фонтана.\n".into(), ..Default::default() };
        let crypt = Crypt { autocrypt: Some(autocrypt("alice@example.com", &alice).unwrap()), lock: Some(Lock { to: vec![bob.to_public_key()], hidden: vec![], signer: alice.clone() }) };
        let files = vec![("план.txt".to_string(), "text/plain".to_string(), "шаг 1".as_bytes().to_vec())];
        let (sent, copy) = compose::build_both(&a, &d, &files, 1_763_442_000, &crypt).unwrap();
        let outer = String::from_utf8_lossy(&sent.raw).into_owned();
        assert!(outer.contains("Content-Type: multipart/encrypted"), "{outer}");
        assert!(outer.contains("Subject: ...\r\n"));
        assert!(!outer.contains("Тайный") && !outer.contains("фонтана") && !outer.to_lowercase().contains("bcc:"));
        assert!(outer.contains("Autocrypt: addr=alice@example.com; prefer-encrypt=mutual; keydata="));
        assert!(outer.lines().all(|l| l.len() <= 998));
        assert!(is_encrypted(&sent.raw));
        // Боб открывает: тема и вложение — изнутри, подпись Алисы проверена.
        let alice_cert = alice.to_public_key();
        let opened = open(&sent.raw, std::slice::from_ref(&bob), &|addr| (addr == "alice@example.com").then(|| alice_cert.clone()));
        assert_eq!(opened.seal, Seal { encrypted: true, signature: Some(Signature::Valid { fingerprint: format!("{:X}", alice.primary_key.fingerprint()) }), error: None });
        let letter = crate::letter::parse(&opened.raw, false);
        assert_eq!(letter.subject, "Тайный план");
        assert_eq!(letter.from.addr, "alice@example.com");
        assert!(letter.text.contains("у фонтана"));
        assert_eq!(letter.attachments.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["план.txt"]);
        // Своя копия (со скрытой копией снаружи) — читается своим ключом; поиск видит текст и тему.
        assert_eq!(crate::letter::parse(&copy, false).bcc.iter().map(|p| p.addr.as_str()).collect::<Vec<_>>(), ["carol@example.com"]);
        let ix = index(&copy, std::slice::from_ref(&alice));
        assert!(ix.text.contains("фонтана") && ix.encrypted);
        assert_eq!((ix.subject.as_deref(), ix.attachments), (Some("Тайный план"), Some(true)));
        assert_eq!(index(&copy, &[]), crate::maildb::Indexed { encrypted: true, ..Default::default() });
        // Без ключа — видно, что письмо зашифровано и почему не открылось.
        let (_, stranger) = key("x@example.com");
        let failed = open(&sent.raw, &[stranger], &|_| None);
        assert!(failed.seal.encrypted && failed.seal.error.as_deref().is_some_and(|e| e.contains("нет ключа")));
        // Незашифрованное письмо с Autocrypt — как обычно, заголовок на месте.
        let plain = compose::build(&a, &d, &[], true, 0, &Crypt { autocrypt: crypt.autocrypt.clone(), lock: None }).unwrap();
        assert!(!is_encrypted(&plain.raw));
        assert!(String::from_utf8_lossy(&plain.raw).contains("Autocrypt: addr=alice@example.com"));
        assert_eq!(open(&plain.raw, &[bob], &|_| None).seal, Seal::default());
    }

    /// Оформленное зашифрованное письмо: HTML и текст — внутри, тема — тоже.
    #[test]
    fn encrypted_formatted_letter() {
        let (_, alice) = key("alice@example.com");
        let a = account("alice@example.com");
        let d = Draft { to: "alice@example.com".into(), subject: "Оформление".into(), html: Some("<div>Очень <b>важно</b></div>".into()), ..Default::default() };
        let crypt = Crypt { autocrypt: None, lock: Some(Lock { to: vec![], hidden: vec![], signer: alice.clone() }) };
        for files in [vec![], vec![("a.txt".to_string(), "text/plain".to_string(), b"x".to_vec())]] {
            let sent = compose::build(&a, &d, &files, true, 0, &crypt).unwrap();
            assert!(!String::from_utf8_lossy(&sent.raw).contains("важно"));
            let opened = open(&sent.raw, std::slice::from_ref(&alice), &|_| None);
            let l = crate::letter::parse(&opened.raw, false);
            assert_eq!(l.subject, "Оформление");
            assert!(l.html.as_deref().is_some_and(|h| h.contains("<b>важно</b>")), "{:?}", l.html);
            assert_eq!(l.text, "Очень важно");
            assert_eq!(l.attachments.len(), files.len());
        }
    }

    /// GnuPG — самая распространённая программа OpenPGP: письма должны читаться в обе стороны.
    #[test]
    fn works_with_gnupg() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        if Command::new("gpg").arg("--version").output().is_err() {
            return;
        }
        let home = std::env::temp_dir().join(format!("yg-{}", &crate::new_id().unwrap()[..8]));
        std::fs::create_dir_all(&home).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let gpg = |args: &[&str], input: &[u8]| -> (Vec<u8>, String) {
            let mut child = Command::new("gpg")
                .env("GNUPGHOME", &home)
                .args(["--batch", "--yes", "--no-tty", "--pinentry-mode", "loopback", "--trust-model", "always"])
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
        // Ключ в GnuPG — с паролем; его закрытую часть «Ящик» добавит как свой ключ.
        let (_, err) = gpg(&["--passphrase", "gpg-pass", "--quick-gen-key", "Gpg User <gpg@example.com>", "future-default", "default", "never"], b"");
        assert!(err.contains("marked as ultimately trusted") || err.contains("key"), "{err}");
        let (gpg_pub, _) = gpg(&["--armor", "--export", "gpg@example.com"], b"");
        let (gpg_sec, _) = gpg(&["--passphrase", "gpg-pass", "--armor", "--export-secret-keys", "gpg@example.com"], b"");
        let (gpg_cert, _) = SignedPublicKey::from_reader_single(&gpg_pub[..]).unwrap();

        // «Ящик» → GnuPG: зашифровано ключу GnuPG и подписано своим; GnuPG расшифровывает и проверяет подпись.
        let (mine_rec, mine) = key("yashik@example.com");
        let (_, err) = gpg(&["--import"], armored_public(&mine_rec).unwrap().as_bytes());
        assert!(err.contains("imported"), "{err}");
        let msg = encrypt("Привет из «Ящика»".as_bytes(), &Lock { to: vec![gpg_cert.clone()], hidden: vec![], signer: mine.clone() }).unwrap();
        let (plain, status) = gpg(&["--passphrase", "gpg-pass", "--decrypt"], msg.as_bytes());
        assert_eq!(String::from_utf8_lossy(&plain), "Привет из «Ящика»", "{status}");
        assert!(status.contains("Good signature"), "{status}");

        // GnuPG → «Ящик»: зашифровано и подписано в GnuPG, расшифровано ключом «Ящика», подпись верна.
        let (msg, err) = gpg(&["--passphrase", "gpg-pass", "--armor", "--encrypt", "--sign", "-r", "yashik@example.com", "-u", "gpg@example.com"], "Ответ из GnuPG".as_bytes());
        assert!(!msg.is_empty(), "{err}");
        let (plain, sig) = decrypt(&msg, &[mine], Some(&gpg_cert)).unwrap();
        assert_eq!(String::from_utf8(plain).unwrap(), "Ответ из GnuPG");
        assert!(matches!(sig, Some(Signature::Valid { .. })), "{sig:?}");

        // Ключ из GnuPG (с паролем) — свой ключ «Ящика»: письмо, зашифрованное в GnuPG ему, читается.
        let imported = import("gpg@example.com", &gpg_sec, "gpg-pass", 1).unwrap();
        let (msg, _) = gpg(&["--armor", "--encrypt", "-r", "gpg@example.com"], "Себе".as_bytes());
        assert_eq!(decrypt(&msg, &[secret_of(&imported).unwrap()], None).unwrap().0, "Себе".as_bytes());

        // Подписанное письмо (multipart/signed, как у Thunderbird и Enigmail): подпись верна; текст изменён — нет.
        // Подписана часть без CRLF перед разделителем (RFC 3156: он принадлежит разделителю).
        let part = "Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\nПодписанный текст\r\n";
        let (sig, _) = gpg(&["--passphrase", "gpg-pass", "--armor", "--detach-sign", "-u", "gpg@example.com"], part.trim_end_matches("\r\n").as_bytes());
        let signed = |text: &str| {
            format!(
                "From: Gpg User <gpg@example.com>\r\nTo: yashik@example.com\r\nSubject: Подпись\r\nMIME-Version: 1.0\r\nContent-Type: multipart/signed; micalg=pgp-sha512;\r\n protocol=\"application/pgp-signature\"; boundary=\"sig-b\"\r\n\r\n--sig-b\r\n{text}\r\n--sig-b\r\nContent-Type: application/pgp-signature; name=\"signature.asc\"\r\n\r\n{}\r\n--sig-b--\r\n",
                String::from_utf8_lossy(&sig)
            )
        };
        let by_gpg = |addr: &str| (addr == "gpg@example.com").then(|| gpg_cert.clone());
        let ok = open(signed(part.trim_end_matches("\r\n")).as_bytes(), &[], &by_gpg);
        assert!(matches!(ok.seal.signature, Some(Signature::Valid { .. })), "{:?}", ok.seal);
        assert!(!ok.seal.encrypted);
        let bad = open(signed(&part.trim_end_matches("\r\n").replace("Подписанный", "Изменённый")).as_bytes(), &[], &by_gpg);
        assert_eq!(bad.seal.signature, Some(Signature::Bad));
        assert_eq!(open(signed(part.trim_end_matches("\r\n")).as_bytes(), &[], &|_| None).seal.signature, Some(Signature::Unknown));

        // Зашифровано текстом (без PGP/MIME): блок в теле простого письма.
        let (block, _) = gpg(&["--passphrase", "gpg-pass", "--armor", "--encrypt", "--sign", "-r", "yashik@example.com", "-u", "gpg@example.com"], "Текстом".as_bytes());
        let inline = format!("From: gpg@example.com\r\nTo: yashik@example.com\r\nSubject: Текстом\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nПривет!\r\n{}\r\n", String::from_utf8_lossy(&block));
        let (_, mine) = (mine_rec.clone(), secret_of(&mine_rec).unwrap());
        let opened = open(inline.as_bytes(), &[mine], &by_gpg);
        assert!(opened.seal.encrypted && opened.seal.error.is_none(), "{:?}", opened.seal);
        assert!(matches!(opened.seal.signature, Some(Signature::Valid { .. })));
        let text = crate::letter::parse(&opened.raw, false).text;
        assert!(text.contains("Привет!") && text.contains("Текстом") && !text.contains("BEGIN PGP"), "{text}");

        let _ = Command::new("gpgconf").env("GNUPGHOME", &home).args(["--kill", "gpg-agent"]).output();
        let _ = std::fs::remove_dir_all(&home);
    }
}
