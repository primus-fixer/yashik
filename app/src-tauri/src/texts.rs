//! Подписи ящиков и шаблоны писем — записи kit, они сами уходят на другие устройства.

use crate::{err, AppState, Res};
use serde::Serialize;
use tauri::State;
use yashik_core::account::{self, Account};
use yashik_core::templates::{self, Signature, Template};

/// Подпись ящика для экрана настроек.
#[derive(Serialize)]
pub struct SignatureView {
    account: String,
    email: String,
    text: String,
}

#[tauri::command]
pub fn signatures(state: State<'_, AppState>) -> Res<Vec<SignatureView>> {
    let st = state.store()?;
    let accounts: Vec<Account> = st.list(account::KIND).map_err(err)?;
    Ok(accounts
        .iter()
        .map(|a| {
            let id = account::id_of(&a.email);
            SignatureView { text: templates::signature(&st, &id), account: id, email: a.email.clone() }
        })
        .collect())
}

/// Сменить подпись ящика; пустая — без подписи.
#[tauri::command]
pub fn signature_set(state: State<'_, AppState>, account: String, text: String) -> Res<()> {
    let mut st = state.store()?;
    if text.trim().is_empty() {
        return st.delete(templates::SIGNATURE, &account).map_err(err);
    }
    let text: String = text.replace("\r\n", "\n").chars().take(2000).collect();
    st.put(templates::SIGNATURE, &account.clone(), &Signature { account, text }).map_err(err)
}

#[tauri::command]
pub fn template_list(state: State<'_, AppState>) -> Res<Vec<Template>> {
    Ok(templates::templates(&*state.store()?))
}

/// Сохранить шаблон: новый (`id` пустой) или прежний.
#[tauri::command]
pub fn template_save(state: State<'_, AppState>, id: Option<String>, title: String, subject: String, body: String) -> Res<Template> {
    let title = title.trim();
    let title = if title.is_empty() { subject.trim() } else { title };
    if title.is_empty() && body.trim().is_empty() {
        return Err("Шаблон пустой: впишите название или текст".into());
    }
    let id = match id.filter(|i| !i.is_empty()) {
        Some(i) => i,
        None => yashik_core::new_id()?,
    };
    let t = Template {
        id: id.clone(),
        title: if title.is_empty() { body.trim().lines().next().unwrap_or("").chars().take(40).collect() } else { title.chars().take(80).collect() },
        subject: subject.trim().to_string(),
        body: body.replace("\r\n", "\n"),
        updated: yashik_core::mailsync::now(),
    };
    state.store()?.put(templates::TEMPLATE, &id, &t).map_err(err)?;
    Ok(t)
}

#[tauri::command]
pub fn template_delete(state: State<'_, AppState>, id: String) -> Res<()> {
    state.store()?.delete(templates::TEMPLATE, &id).map_err(err)
}
