//! Журнал обращений Claude: что искал, что прочитал, какие черновики подготовил. Хранится на этом устройстве
//! (коннектор работает только на компьютере), последние 500 записей; очистить — в настройках.

use rusqlite::{params, Connection, Result};
use serde::Serialize;

/// Сколько записей хранить.
const KEEP: i64 = 500;

pub fn migrate(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS claude_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            at INTEGER NOT NULL,
            tool TEXT NOT NULL,
            text TEXT NOT NULL
        );",
    )
}

/// Обращение Claude.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub id: i64,
    pub at: i64,
    pub tool: String,
    pub text: String,
}

/// Записать обращение; старше последних 500 — стереть.
pub fn add(db: &Connection, at: i64, tool: &str, text: &str) -> Result<Entry> {
    db.execute("INSERT INTO claude_log (at, tool, text) VALUES (?1, ?2, ?3)", params![at, tool, text])?;
    let id = db.last_insert_rowid();
    db.execute("DELETE FROM claude_log WHERE id <= ?1", [id - KEEP])?;
    Ok(Entry { id, at, tool: tool.to_string(), text: text.to_string() })
}

/// Последние обращения, новые первыми; `before` — для «Показать ещё».
pub fn recent(db: &Connection, before: Option<i64>, limit: u32) -> Result<Vec<Entry>> {
    let mut st = db.prepare("SELECT id, at, tool, text FROM claude_log WHERE id < ?1 ORDER BY id DESC LIMIT ?2")?;
    let rows = st.query_map(params![before.unwrap_or(i64::MAX), limit], |r| Ok(Entry { id: r.get(0)?, at: r.get(1)?, tool: r.get(2)?, text: r.get(3)? }))?;
    rows.collect()
}

pub fn clear(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM claude_log", []).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_last_entries() {
        let db = Connection::open_in_memory().unwrap();
        migrate(&db).unwrap();
        for i in 0..510 {
            add(&db, i, "mail_search", &format!("искал «{i}»")).unwrap();
        }
        let page = recent(&db, None, 3).unwrap();
        assert_eq!(page.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(), ["искал «509»", "искал «508»", "искал «507»"]);
        let next = recent(&db, Some(page[2].id), 2).unwrap();
        assert_eq!(next[0].text, "искал «506»");
        assert_eq!(recent(&db, None, 1000).unwrap().len(), 500);
        clear(&db).unwrap();
        assert!(recent(&db, None, 10).unwrap().is_empty());
    }
}
