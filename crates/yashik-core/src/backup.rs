//! Резервная копия «Ящика» — как в «Кармане» и «Полке»: весь журнал записей kit в одном файле,
//! зашифрованном паролем копий. В нём ящики с паролями, ключи шифрования, подписи и шаблоны, сроки
//! «отложить» и «отправить позже», отписки и общие настройки. Писем в копии нет: они на серверах, а целиком —
//! в архиве ящиков (`archive.rs`).
//!
//! Формат файла — общий из kit (`kit_core::backup`, метка `YASHIKBK`, расширение `.yashik`, см. [`BACKUP`]):
//! ключ копий — Argon2id от пароля, содержимое — кусками по 1 МБ (XChaCha20-Poly1305). Восстановление
//! добавляет записи к базе так же, как обмен: повторы пропускаются, при споре побеждает более позднее.
//! Пароль копий нужен и облаку: на компьютере это один пароль.

use crate::{Event, Store, BACKUP};
use kit_core::backup as kit;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::Path;

pub use kit::{BackupKey, Kdf, Made, MadeBy, MIN_PASSWORD};

/// Расширение файла копии.
pub const EXT: &str = BACKUP.ext;

/// Новый пароль копий: не короче восьми символов и не из самых простых (в том числе не «ящик»).
pub fn check_new_password(password: &str) -> Result<(), String> {
    kit::check_new_password(&BACKUP, password).map_err(|e| e.to_string())
}

/// Файл начинается как копия «Ящика».
pub fn is_backup(path: &Path) -> bool {
    kit::is_backup(&BACKUP, path)
}

/// Счётчики «Ящика» в сведениях о копии.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Counts {
    /// Ящиков в копии.
    #[serde(default)]
    pub accounts: u64,
}

/// Сведения о копии — первая запись: по ним видно, что восстанавливается.
pub type Manifest = kit::Manifest<Counts>;

/// Итог проверки: копия прочитана целиком.
#[derive(Clone, Debug, Serialize)]
pub struct Checked {
    pub manifest: Manifest,
    pub events: u64,
    pub blobs: u64,
    /// События этого же устройства, которые расходятся с базой (копия с устройства, база которого была
    /// начата заново под тем же номером).
    pub conflicts: u64,
}

/// Сколько добавилось при восстановлении.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Restored {
    pub events: u64,
    pub blobs: u64,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Что войдёт в копию: сведения о ней и все события журнала. Снимок берётся под замком базы, а файл пишется
/// уже без него ([`write`]) — загрузка почты не ждёт.
pub struct Snapshot {
    pub manifest: Manifest,
    pub events: Vec<Event>,
}

/// Снимок базы для копии. Вложений у записей «Ящика» нет (`BLOBS` — `NO_BLOBS`), поэтому в копии только
/// события; появятся вложения — их нужно дописать сюда и в [`write`], как в «Полке».
pub fn snapshot(store: &Store, by: &MadeBy) -> Result<Snapshot, String> {
    let events = store.events_missing(&Default::default()).map_err(err)?;
    let accounts = store.list::<serde_json::Value>(crate::account::KIND).map_err(err)?.len() as u64;
    let manifest = Manifest::new(by, events.len() as u64, 0, Counts { accounts });
    Ok(Snapshot { manifest, events })
}

/// Пишет копию из снимка; возвращает, что записано, и сам поток (его остаётся сбросить на диск).
pub fn write<W: Write>(snap: &Snapshot, key: &BackupKey, out: W) -> Result<(Made, W), String> {
    let mut w = kit::Writer::new(&BACKUP, out, key, &snap.manifest).map_err(err)?;
    w.events(&snap.events).map_err(err)?;
    w.finish().map_err(err)
}

/// Открыть копию паролем (ключ считается заново — около секунды).
pub fn open<R: Read>(input: R, password: &str) -> Result<kit::Reader<R, Counts>, String> {
    kit::Reader::open(&BACKUP, input, password).map_err(err)
}

/// Открыть копию сохранённым ключом — проверка только что записанной копии.
pub fn open_with_key<R: Read>(input: R, key: &BackupKey) -> Result<kit::Reader<R, Counts>, String> {
    kit::Reader::open_with_key(&BACKUP, input, key).map_err(err)
}

/// Читает копию целиком, ничего не меняя. `conflict` получает события этого устройства и говорит,
/// расходятся ли они с базой.
pub fn verify<R: Read>(mut r: kit::Reader<R, Counts>, device: &str, mut conflict: impl FnMut(&Event) -> Result<bool, String>) -> Result<Checked, String> {
    let mut conflicts = 0;
    while let Some(item) = r.next_item::<Event>().map_err(err)? {
        if let kit::Item::Events(events) = item {
            for ev in events.iter().filter(|e| e.device == device) {
                if conflict(ev)? {
                    conflicts += 1;
                }
            }
        }
    }
    Ok(Checked { manifest: r.manifest.clone(), events: r.events, blobs: r.blobs, conflicts })
}

/// Событие этого устройства расходится с базой: под тем же номером записано другое.
pub fn conflicts_with(store: &Store, ev: &Event) -> Result<bool, String> {
    Ok(store.event_body(&ev.device, ev.seq).map_err(err)?.is_some_and(|b| b != ev.body))
}

/// Добавляет копию к базе: события — как при обмене, вложения — если их нет. Копию нужно сначала проверить
/// целиком ([`verify`]): здесь записи применяются по мере чтения.
pub fn restore_into<R: Read>(mut r: kit::Reader<R, Counts>, store: &mut Store) -> Result<Restored, String> {
    let mut out = Restored::default();
    while let Some(item) = r.next_item::<Event>().map_err(err)? {
        match item {
            kit::Item::Events(events) => out.events += store.apply_remote(&events).map_err(err)? as u64,
            kit::Item::Blob { id, mime, data } => {
                if !store.has_blob(&id).map_err(err)? {
                    store.put_blob_checked(&id, &mime, &data).map_err(err)?;
                    out.blobs += 1;
                }
            }
            kit::Item::Custom { .. } => {}
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::{Account, Provider, Server};
    use crate::templates::Signature;
    use std::io::Cursor;

    const FAST: Kdf = Kdf { m_kib: 8 * 1024, t: 1, p: 1 };

    fn by() -> MadeBy {
        MadeBy { app: "0.1.0".into(), created: 1_764_400_000, device: "Ноутбук".into(), device_id: "dev-a".into() }
    }

    fn store(dir: &Path, name: &str, device: &str) -> Store {
        crate::open(&dir.join(name), &[5u8; 32], device).unwrap()
    }

    fn account(email: &str) -> Account {
        let server = Server::new("imap.example.com", 993);
        Account { email: email.into(), name: String::new(), provider: Provider::Other, imap: server.clone(), smtp: server, login: email.into(), password: "секрет".into() }
    }

    #[test]
    fn mailboxes_and_settings_come_back_on_a_new_device() {
        let dir = std::env::temp_dir().join(format!("yashik-backup-{}", crate::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut src = store(&dir, "a.db", "dev-a");
        src.put(crate::account::KIND, "ivan@example.com", &account("ivan@example.com")).unwrap();
        src.put(crate::account::KIND, "work@example.com", &account("work@example.com")).unwrap();
        let sign = Signature { account: "ivan@example.com".into(), text: "Иван".into() };
        src.put(crate::templates::SIGNATURE, "ivan@example.com", &sign).unwrap();
        let key = BackupKey::new_with("почта на даче", FAST).unwrap();
        let mut file = Vec::new();
        let made = write(&snapshot(&src, &by()).unwrap(), &key, &mut file).unwrap().0;
        assert_eq!(made.bytes as usize, file.len());
        assert_eq!(&file[..8], b"YASHIKBK");

        // Неверный пароль и чужой файл — понятные ошибки.
        assert!(open(Cursor::new(&file), "не тот пароль").is_err());
        let foreign = open(Cursor::new(b"not a backup at all, just text...".to_vec()), "почта на даче").err().unwrap();
        assert!(foreign.contains("не резервная копия «Ящика»"), "{foreign}");

        let checked = verify(open(Cursor::new(&file), "почта на даче").unwrap(), "dev-b", |_| Ok(false)).unwrap();
        assert_eq!((checked.events, checked.conflicts, checked.manifest.counts.accounts), (src.event_count().unwrap(), 0, 2));
        assert_eq!(checked.manifest.device, "Ноутбук");

        let mut dst = store(&dir, "b.db", "dev-b");
        let r = restore_into(open(Cursor::new(&file), "почта на даче").unwrap(), &mut dst).unwrap();
        assert_eq!(r.events, src.event_count().unwrap());
        let got: Vec<Account> = dst.list(crate::account::KIND).unwrap();
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|a| a.password == "секрет"));
        assert_eq!(dst.get::<Signature>(crate::templates::SIGNATURE, "ivan@example.com").unwrap(), Some(sign));

        // Повторное восстановление ничего не добавляет.
        let again = restore_into(open(Cursor::new(&file), "почта на даче").unwrap(), &mut dst).unwrap();
        assert_eq!(again, Restored::default());
        drop((src, dst));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_copy_from_a_restarted_base_of_the_same_device_is_spotted() {
        let dir = std::env::temp_dir().join(format!("yashik-backup-{}", crate::new_id().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut old = store(&dir, "old.db", "dev-a");
        old.put(crate::account::KIND, "ivan@example.com", &account("ivan@example.com")).unwrap();
        let key = BackupKey::new_with("почта на даче", FAST).unwrap();
        let mut file = Vec::new();
        write(&snapshot(&old, &by()).unwrap(), &key, &mut file).unwrap();

        // База того же устройства начата заново: под тем же номером события — другое.
        let mut fresh = store(&dir, "fresh.db", "dev-a");
        fresh.put(crate::account::KIND, "other@example.com", &account("other@example.com")).unwrap();
        let checked = verify(open(Cursor::new(&file), "почта на даче").unwrap(), "dev-a", |ev| conflicts_with(&fresh, ev)).unwrap();
        assert_eq!(checked.conflicts, 1);
        drop((old, fresh));
        let _ = std::fs::remove_dir_all(dir);
    }
}
