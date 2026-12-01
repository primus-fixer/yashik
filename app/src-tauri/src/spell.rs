//! Правописание в новом письме: проверка слов и варианты исправления — словарями ядра ([`yashik_core::spell`]),
//! подсказки при наборе — из слов отправленных писем. Слова писем читаются из базы не чаще раза в 10 минут,
//! а слова только что отправленного письма добавляются сразу.

use crate::{err, AppState, Res};
use std::sync::{Arc, Mutex};
use tauri::State;
use yashik_core::{maildb, mailsync, spell};

/// Слова отправленных писем и когда их прочитали из базы.
static VOCAB: Mutex<Option<(i64, Arc<spell::Vocab>)>> = Mutex::new(None);

/// Через сколько секунд слова писем перечитываются: пришли отправленные с других устройств.
const FRESH: i64 = 600;

async fn vocab(state: &AppState) -> Res<Arc<spell::Vocab>> {
    if let Some((at, v)) = VOCAB.lock().map_err(err)?.as_ref() {
        if mailsync::now() - at < FRESH {
            return Ok(v.clone());
        }
    }
    let sent = maildb::sent_texts(state.store()?.conn(), spell::SENT_LETTERS).map_err(err)?;
    let v = Arc::new(tokio::task::spawn_blocking(move || spell::vocab_of(&sent)).await.map_err(err)?);
    *VOCAB.lock().map_err(err)? = Some((mailsync::now(), v.clone()));
    Ok(v)
}

/// Какие из слов написаны с ошибкой (первый вызов загружает словари — в фоне).
#[tauri::command]
pub async fn spell_check(words: Vec<String>) -> Res<Vec<String>> {
    tokio::task::spawn_blocking(move || {
        let s = spell::speller();
        words.into_iter().filter(|w| !s.check(w)).collect()
    })
    .await
    .map_err(err)
}

/// Варианты исправления слова; слова, которые человек уже писал в письмах, — первыми.
#[tauri::command]
pub async fn spell_suggest(state: State<'_, AppState>, word: String) -> Res<Vec<String>> {
    let v = vocab(&state).await?;
    tokio::task::spawn_blocking(move || spell::speller().suggest(&word, &|w| v.count(w), 6)).await.map_err(err)
}

/// Подсказки к началу слова — слова отправленных писем, частые первыми.
#[tauri::command]
pub async fn word_hints(state: State<'_, AppState>, prefix: String) -> Res<Vec<String>> {
    let v = vocab(&state).await?;
    tokio::task::spawn_blocking(move || {
        let s = spell::speller();
        v.hints(&prefix, &|w| s.check(w), 3)
    })
    .await
    .map_err(err)
}

/// Письмо отправлено: его слова (без цитаты) — сразу в подсказках.
pub fn heard(subject: &str, text: &str) {
    if let Ok(mut guard) = VOCAB.lock() {
        if let Some((_, v)) = guard.as_mut() {
            let v = Arc::make_mut(v);
            v.add(subject, 1);
            v.add(spell::own_part(text), 1);
        }
    }
}
