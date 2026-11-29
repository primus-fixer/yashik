//! Файлы нового письма: вложения, которые добавили в письмо (выбрали, перетащили, вставили) или которые
//! пришли с пересылаемым письмом и черновиком. Лежат в зашифрованной базе до отправки или сохранения; при
//! запуске приложения таблица очищается: письмо к этому времени уже ушло, ждёт в очереди или лежит в
//! «Черновиках» целиком, вместе с вложениями.

use rusqlite::{params, Connection, OptionalExtension, Result};
use serde::{Deserialize, Serialize};

/// Самый большой файл, который можно вложить: почтовые серверы и такие письма почти никогда не принимают.
pub const MAX_FILE: usize = 50 * 1024 * 1024;

/// Вложение нового письма для экрана: номер в базе, имя, тип и размер.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
}

pub fn migrate(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS compose_file (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            mime TEXT NOT NULL,
            data BLOB NOT NULL,
            created INTEGER NOT NULL
        );",
    )
}

/// Имя файла для письма: без пути (C:\…\отчёт.pdf → отчёт.pdf), без управляющих знаков и знаков смены
/// направления текста; пустое — «вложение».
pub fn file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let clean: String = base.chars().filter(|c| !c.is_control() && !crate::letter::BIDI.contains(c)).collect();
    let clean = clean.trim();
    if clean.is_empty() || clean == "." || clean == ".." {
        "вложение".to_string()
    } else {
        clean.chars().take(200).collect()
    }
}

/// Тип файла по расширению — если программа, откуда файл взяли, его не сообщила.
pub fn guess_mime(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "rtf" => "application/rtf",
        "txt" | "log" => "text/plain",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "xml" => "application/xml",
        "json" => "application/json",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "zip" => "application/zip",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "gz" => "application/gzip",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "eml" => "message/rfc822",
        "dwg" => "image/vnd.dwg",
        _ => "application/octet-stream",
    }
}

/// Положить файл в базу. Тип пустой или неправдоподобный — по расширению.
pub fn add(db: &Connection, name: &str, mime: &str, data: &[u8]) -> std::result::Result<FileRef, String> {
    if data.len() > MAX_FILE {
        return Err(format!("«{}» больше 50 МБ — такие письма почтовые серверы не принимают; лучше дать ссылку на файл", file_name(name)));
    }
    let name = file_name(name);
    let mime = if mime.contains('/') && !mime.contains(['\r', '\n', ';']) { mime.to_string() } else { guess_mime(&name).to_string() };
    let id = crate::new_id()?;
    db.execute("INSERT INTO compose_file (id, name, mime, data, created) VALUES (?1, ?2, ?3, ?4, ?5)", params![id, name, mime, data, crate::mailsync::now()])
        .map_err(|e| e.to_string())?;
    Ok(FileRef { id, name, mime, size: data.len() as u64 })
}

/// Файлы письма по номерам — в том же порядке: имя, тип, содержимое. Файла нет (приложение перезапускали) —
/// ошибка с его именем.
pub fn load(db: &Connection, refs: &[FileRef]) -> std::result::Result<Vec<(String, String, Vec<u8>)>, String> {
    let mut out = Vec::with_capacity(refs.len());
    for f in refs {
        let row: Option<(String, String, Vec<u8>)> = db
            .query_row("SELECT name, mime, data FROM compose_file WHERE id = ?1", [&f.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .map_err(|e| e.to_string())?;
        out.push(row.ok_or_else(|| format!("Вложение «{}» пропало — добавьте его снова", f.name))?);
    }
    Ok(out)
}

/// Убрать файл из письма.
pub fn remove(db: &Connection, id: &str) -> Result<()> {
    db.execute("DELETE FROM compose_file WHERE id = ?1", [id]).map(|_| ())
}

/// Убрать все файлы — при запуске приложения.
pub fn clear(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM compose_file", []).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        migrate(&db).unwrap();
        db
    }

    #[test]
    fn files_wait_in_the_base_until_the_letter_goes() {
        let db = db();
        let a = add(&db, "C:\\Users\\ivan\\Отчёт за ноябрь.pdf", "", b"%PDF-1.7").unwrap();
        assert_eq!((a.name.as_str(), a.mime.as_str(), a.size), ("Отчёт за ноябрь.pdf", "application/pdf", 8));
        let b = add(&db, "фото.jpg", "image/jpeg", &[1, 2, 3]).unwrap();
        let c = add(&db, "../../странный\u{202E}fdp.exe", "text/plain; x=y", b"x").unwrap();
        assert_eq!((c.name.as_str(), c.mime.as_str()), ("странныйfdp.exe", "application/octet-stream"));
        assert_eq!(add(&db, "", "", b"").unwrap().name, "вложение");

        let loaded = load(&db, &[b.clone(), a.clone()]).unwrap();
        assert_eq!(loaded.iter().map(|(n, _, _)| n.as_str()).collect::<Vec<_>>(), ["фото.jpg", "Отчёт за ноябрь.pdf"]);
        assert_eq!(loaded[0].2, vec![1, 2, 3]);

        remove(&db, &b.id).unwrap();
        assert!(load(&db, std::slice::from_ref(&b)).unwrap_err().contains("«фото.jpg» пропало"));
        clear(&db).unwrap();
        assert!(load(&db, &[a]).is_err());

        let big = vec![0u8; MAX_FILE + 1];
        assert!(add(&db, "фильм.mp4", "", &big).unwrap_err().contains("больше 50 МБ"));
    }
}
