//! Ящики: подключить, показать, отключить. Вход проверяет ядро (`yashik_core::imap`); ящик с паролем
//! приложения — запись хранилища kit, она сама уходит на другие устройства.

use crate::{err, AppState, Res};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use yashik_core::account::{self, Account, Provider};
use yashik_core::mailsync::Options;
use yashik_core::{later, maildb, mailsync, queue};

/// Ящик для экрана — без пароля.
#[derive(Serialize)]
pub struct AccountView {
    id: String,
    email: String,
    name: String,
    provider: Provider,
    title: &'static str,
    /// Сервер, к которому подключились: у Яндекса это может быть imap.ya.ru.
    imap: String,
}

fn view(a: &Account) -> AccountView {
    AccountView { id: account::id_of(&a.email), email: a.email.clone(), name: a.name.clone(), provider: a.provider, title: a.provider.title(), imap: a.imap.host.clone() }
}

#[tauri::command]
pub fn accounts(state: State<'_, AppState>) -> Res<Vec<AccountView>> {
    let st = state.store()?;
    Ok(st.list::<Account>(account::KIND).map_err(err)?.iter().map(view).collect())
}

/// Новый ящик с экрана. Серверы для «Другой почты» — как ввели: «imap.example.ru» или с портом.
#[derive(Deserialize)]
pub struct NewAccount {
    email: String,
    password: String,
    #[serde(default)]
    name: String,
    provider: Provider,
    #[serde(default)]
    imap: String,
    #[serde(default)]
    smtp: String,
}

#[derive(Serialize)]
pub struct Added {
    account: AccountView,
    /// Сколько папок нашлось — вход проверен.
    folders: usize,
}

/// Подключить ящик: проверяет вход (и читает папки), только потом записывает.
#[tauri::command]
pub async fn account_add(state: State<'_, AppState>, mail: State<'_, Mail>, input: NewAccount) -> Res<Added> {
    let email = input.email.trim().to_string();
    if !account::looks_like_email(&email) {
        return Err("Похоже, в адресе ошибка: нужен вид имя@домен.ru".into());
    }
    let password = input.provider.clean_password(&input.password);
    if password.is_empty() {
        return Err("Введите пароль приложения".into());
    }
    let id = account::id_of(&email);
    if state.store()?.get::<Account>(account::KIND, &id).map_err(err)?.is_some() {
        return Err(format!("{email} уже подключён"));
    }
    let (servers, smtp, login) = match input.provider {
        // «Другая почта» без серверов — найти их по адресу (настройки службы, база Thunderbird, догадка).
        Provider::Other if input.imap.trim().is_empty() && input.smtp.trim().is_empty() => {
            let found = yashik_core::autoconfig::find(&email).await?;
            (vec![found.imap], found.smtp, found.login)
        }
        Provider::Other => (
            vec![account::parse_server(&input.imap, 993).ok_or("Укажите сервер IMAP, например imap.example.ru")?],
            account::parse_server(&input.smtp, 465).ok_or("Укажите сервер SMTP, например smtp.example.ru")?,
            email.clone(),
        ),
        p => (p.imap(), p.smtp().ok_or("нет сервера отправки")?, email.clone()),
    };
    let draft = Account { email: email.clone(), name: input.name.trim().to_string(), provider: input.provider, imap: servers[0].clone(), smtp, login, password };
    let (imap, folders) = yashik_core::imap::check(&draft, &servers).await.map_err(|e| e.to_string())?;
    let account = Account { imap, ..draft };
    state.store()?.put(account::KIND, &id, &account).map_err(err)?;
    // Сразу загрузить письма нового ящика — и ждать его новых писем.
    mail.wake.notify_one();
    mail.accounts_changed();
    Ok(Added { account: view(&account), folders: folders.len() })
}

/// Изменения ящика с экрана: имя в письмах и, если ввели, новый пароль приложения.
#[derive(Deserialize)]
pub struct AccountChange {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    password: String,
}

/// Изменить ящик: имя в письмах и пароль приложения (например, старый отозвали). Новый пароль сначала
/// проверяется входом. Изменения уходят на другие устройства вместе с записью ящика.
#[tauri::command]
pub async fn account_update(state: State<'_, AppState>, mail: State<'_, Mail>, change: AccountChange) -> Res<AccountView> {
    let mut a: Account = state.store()?.get(account::KIND, &change.id).map_err(err)?.ok_or("Этот ящик уже отключён")?;
    a.name = change.name.trim().to_string();
    let password = a.provider.clean_password(&change.password);
    if !password.is_empty() {
        let servers = match a.provider {
            Provider::Other => vec![a.imap.clone()],
            p => p.imap(),
        };
        let candidate = Account { password, ..a.clone() };
        let (imap, _) = yashik_core::imap::check(&candidate, &servers).await.map_err(|e| e.to_string())?;
        a = Account { imap, ..candidate };
    }
    state.store()?.put(account::KIND, &change.id, &a).map_err(err)?;
    mail.wake();
    mail.accounts_changed();
    Ok(view(&a))
}

/// Отключить ящик на всех устройствах. Письма на сервере остаются; на этом устройстве — стираются.
#[tauri::command]
pub fn account_remove(state: State<'_, AppState>, mail: State<'_, Mail>, id: String) -> Res<()> {
    let mut st = state.store()?;
    st.delete(account::KIND, &id).map_err(err)?;
    maildb::forget_account(st.conn_mut(), &id).map_err(err)?;
    // Настройки ящика на этом устройстве и его значок — тоже: подключат снова — всё как у нового.
    crate::background::forget_box(&st, &id);
    let _ = st.set_meta(&format!("avatar:{id}"), "");
    mail.accounts_changed();
    Ok(())
}

/// Страница почтовой службы: `password` — где создать пароль приложения, `settings` — доступ почтовых
/// программ (Яндекс). Открываются только адреса из ядра, не присланные экраном.
#[tauri::command]
pub fn mail_page(app: tauri::AppHandle, provider: Provider, page: String) -> Res<()> {
    let url = match page.as_str() {
        "password" => provider.app_password_url(),
        "settings" => provider.settings_url(),
        _ => None,
    }
    .ok_or("Для этой почты такой страницы нет")?;
    use tauri_plugin_opener::OpenerExt;
    app.opener().open_url(url, None::<&str>).map_err(err)
}

// ——— Загрузка писем в фоне ———

/// Как часто загружать письма, пока приложение открыто. О новых письмах во «Входящих» серверы с IMAP IDLE
/// сообщают сразу — тогда загружаются «Входящие» этого ящика, не дожидаясь проверки.
const EVERY: Duration = Duration::from_secs(300);
/// Пока на окно смотрят, «Входящие» ящика без живого IDLE (сервер его не умеет, соединение оборвалось и ещё
/// не восстановлено) проверяются ещё и так часто. С живым IDLE — нет: о новом письме сервер сообщает сам, а
/// каждая проверка — ещё одно соединение (у Яндекса их число ограничено: «problems with connection»).
const WATCHED_EVERY: i64 = 120;

/// Загрузка писем: при запуске, раз в 5 минут, после подключения ящика и по кнопке. Действия с письмами
/// (отметки, удаление, черновики, отправка без связи) уходят на сервер отдельным быстрым проходом очереди.
pub struct Mail {
    wake: tokio::sync::Notify,
    jobs: tokio::sync::Notify,
    /// Сервер сообщил о новом во «Входящих» (IDLE): каких ящиков.
    inbox: Mutex<Vec<String>>,
    inbox_wake: tokio::sync::Notify,
    /// Ящики подключили, отключили или изменили — наблюдателям IDLE пересчитаться.
    accounts: tokio::sync::Notify,
    /// Ящики, у которых IDLE сейчас ждёт новостей: их «Входящие» чаще проверять не нужно.
    idling: Mutex<HashSet<String>>,
    status: Mutex<Status>,
}

/// Состояние загрузки для экрана — оно же приходит событием `mail`.
#[derive(Clone, Default, Serialize)]
pub struct Status {
    running: bool,
    progress: Option<mailsync::Progress>,
    /// Когда загрузка закончилась последний раз (секунды Unix).
    last: Option<i64>,
    /// Сколько новых писем пришло за последнюю загрузку.
    new: usize,
    /// Ящики, которые не загрузились: адрес и что сказать.
    errors: Vec<(String, String)>,
    /// Ждёт связи: письма к отправке и другие действия.
    waiting: queue::Waiting,
    /// Что сервер не принял: письмо не отправилось, письмо не удалилось…
    refused: Vec<String>,
}

impl Mail {
    pub fn new() -> Mail {
        Mail {
            wake: tokio::sync::Notify::new(),
            jobs: tokio::sync::Notify::new(),
            inbox: Mutex::new(Vec::new()),
            inbox_wake: tokio::sync::Notify::new(),
            accounts: tokio::sync::Notify::new(),
            idling: Mutex::new(HashSet::new()),
            status: Mutex::new(Status::default()),
        }
    }

    /// IDLE ящика начал ждать новостей (`true`) или его соединения больше нет.
    fn idle_state(&self, account: &str, up: bool) {
        let mut set = self.idling.lock().unwrap_or_else(|e| e.into_inner());
        if up {
            set.insert(account.to_string());
        } else {
            set.remove(account);
        }
    }

    fn idling(&self, account: &str) -> bool {
        self.idling.lock().unwrap_or_else(|e| e.into_inner()).contains(account)
    }

    /// Проверить «Входящие» ящиков без живого IDLE (на окно смотрят — проверка чаще). Возвращает, есть ли такие.
    fn quiet_inboxes(&self, accounts: &[String]) -> bool {
        let mut list = self.inbox.lock().unwrap_or_else(|e| e.into_inner());
        let mut any = false;
        for a in accounts.iter().filter(|a| !self.idling(a)) {
            any = true;
            if !list.contains(a) {
                list.push(a.clone());
            }
        }
        any
    }

    /// Во «Входящих» ящика новое (сообщил сервер) — загрузить их.
    pub fn inbox(&self, account: &str) {
        let mut list = self.inbox.lock().unwrap_or_else(|e| e.into_inner());
        if !list.iter().any(|a| a == account) {
            list.push(account.to_string());
        }
        drop(list);
        self.inbox_wake.notify_one();
    }

    /// Ящики изменились — наблюдатели IDLE заводятся заново.
    pub fn accounts_changed(&self) {
        self.accounts.notify_one();
    }

    /// Проверить почту сейчас — после подключения ящика, смены настройки хранения.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Отправить на сервер действия из очереди — сразу после того, как их сделали на устройстве.
    pub fn jobs(&self) {
        self.jobs.notify_one();
    }

    fn update(&self, app: &AppHandle, f: impl FnOnce(&mut Status)) {
        let now = {
            let mut st = self.status.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut st);
            st.clone()
        };
        let _ = app.emit("mail", now);
    }
}

/// Что делать дальше: проверить всю почту, отправить очередь или загрузить «Входящие» (сообщил сервер).
enum Next {
    Full,
    Jobs,
    Inbox,
}

pub fn start(app: AppHandle) {
    idle_start(app.clone());
    tauri::async_runtime::spawn(async move {
        let mut next = Next::Full;
        let mut last_full = 0;
        let mut last_inbox = 0;
        loop {
            match next {
                Next::Inbox => {
                    run_inbox(&app).await;
                    last_inbox = now();
                }
                Next::Full | Next::Jobs => {
                    if run(&app, matches!(next, Next::Full)).await {
                        last_full = now();
                        last_inbox = now();
                    }
                }
            }
            let mail = app.state::<Mail>();
            // Проснуться к ближайшему сроку («отложить», «отправить позже»), но не реже, чем раз в 5 минут,
            // а пока на окно смотрят, — раз в 2 минуты: проверить «Входящие» ящиков без живого IDLE.
            let soon = app.state::<AppState>().store_bg().ok().and_then(|st| later::next_wake(&st));
            let every = EVERY.as_secs() as i64;
            let watched = crate::background::watched(&app);
            let tick = if watched { WATCHED_EVERY } else { every };
            let wait = soon.map_or(tick, |t| (t - now()).clamp(1, tick));
            next = tokio::select! {
                _ = mail.wake.notified() => Next::Full,
                _ = mail.jobs.notified() => Next::Jobs,
                _ = mail.inbox_wake.notified() => Next::Inbox,
                _ = tokio::time::sleep(Duration::from_secs(wait as u64)) => {
                    if now() - last_full >= every {
                        Next::Full
                    } else if crate::background::watched(&app) && now() - last_inbox >= WATCHED_EVERY {
                        let ids: Vec<String> = app.state::<AppState>().store_bg().map(|st| st.list::<Account>(account::KIND).unwrap_or_default().iter().map(|a| account::id_of(&a.email)).collect()).unwrap_or_default();
                        if mail.quiet_inboxes(&ids) {
                            Next::Inbox
                        } else {
                            Next::Jobs
                        }
                    } else {
                        Next::Jobs
                    }
                }
            };
        }
    });
}

/// Загрузить «Входящие» ящиков, о которых сообщил сервер, — и уведомить о новых письмах. Сначала короткая
/// пауза: новости приходят пачкой (письмо и тут же его отметки) — загрузка одна.
async fn run_inbox(app: &AppHandle) {
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mail = app.state::<Mail>();
    let ids: Vec<String> = std::mem::take(&mut *mail.inbox.lock().unwrap_or_else(|e| e.into_inner()));
    let state = app.state::<AppState>();
    let Ok(accounts) = state.store_bg().map(|st| st.list::<Account>(account::KIND).unwrap_or_default()) else { return };
    let opts = options(&keep(&state));
    let store = state.store.clone();
    let mut new = 0;
    for a in accounts.iter().filter(|a| ids.contains(&account::id_of(&a.email))) {
        let handle = app.clone();
        let progress = move |p: mailsync::Progress| handle.state::<Mail>().update(&handle, |s| s.progress = Some(p));
        if let Ok(stats) = mailsync::sync_inbox(&store, a, &opts, &progress).await {
            new += stats.new;
        }
    }
    mail.update(app, |s| {
        s.progress = None;
        s.last = Some(now());
        s.new = new;
    });
    crate::background::after_sync(app);
}

/// Наблюдатели IDLE: у каждого ящика свой; ящики изменились — наблюдатели заводятся заново.
fn idle_start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut running: HashMap<String, (Account, tauri::async_runtime::JoinHandle<()>)> = HashMap::new();
        loop {
            let accounts: Option<Vec<Account>> = app.state::<AppState>().store_bg().ok().map(|st| st.list(account::KIND).unwrap_or_default());
            if let Some(accounts) = accounts {
                running.retain(|id, (was, handle)| {
                    let keep = accounts.iter().any(|a| account::id_of(&a.email) == *id && a == was);
                    if !keep {
                        handle.abort();
                        app.state::<Mail>().idle_state(id, false);
                    }
                    keep
                });
                for a in accounts {
                    if let std::collections::hash_map::Entry::Vacant(slot) = running.entry(account::id_of(&a.email)) {
                        let handle = tauri::async_runtime::spawn(idle_watch(app.clone(), a.clone()));
                        slot.insert((a, handle));
                    }
                }
            }
            let mail = app.state::<Mail>();
            tokio::select! {
                _ = mail.accounts.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(120)) => {}
            }
        }
    });
}

/// Наблюдатель ящика: держит соединение с «Входящими» и будит загрузку, когда сервер сообщает о новом
/// письме. Соединение оборвалось после долгой работы (роутер, сон компьютера, сервер) — снова через
/// 30 секунд; не соединяется вовсе — всё реже, до 10 минут; сервер не пустил — ждёт полчаса (ошибку покажет
/// обычная проверка почты); сервер без IDLE — наблюдателя нет. Пока соединения нет, «Входящие» проверяются
/// по расписанию, а то, что пришло за время обрыва, загружается, как только ожидание началось снова.
async fn idle_watch(app: AppHandle, account: Account) {
    use yashik_core::idle::{self, Event, Watch};
    let id = account::id_of(&account.email);
    let mut pause = Duration::from_secs(30);
    let broken = Arc::new(std::sync::atomic::AtomicBool::new(false));
    loop {
        let on = {
            let app = app.clone();
            let id = id.clone();
            let broken = broken.clone();
            move |e: Event| {
                let mail = app.state::<Mail>();
                match e {
                    Event::Ready => {
                        mail.idle_state(&id, true);
                        if broken.swap(false, std::sync::atomic::Ordering::SeqCst) {
                            mail.inbox(&id);
                        }
                    }
                    Event::Changed => mail.inbox(&id),
                }
            }
        };
        let started = std::time::Instant::now();
        let result = idle::watch(&account, &on).await;
        app.state::<Mail>().idle_state(&id, false);
        match result {
            Ok(Watch::Again) => pause = Duration::from_secs(30),
            Ok(Watch::Unsupported) => return,
            Err(yashik_core::imap::Error::Login(_)) => tokio::time::sleep(Duration::from_secs(30 * 60)).await,
            Err(_) => {
                broken.store(true, std::sync::atomic::Ordering::SeqCst);
                if started.elapsed() >= Duration::from_secs(120) {
                    pause = Duration::from_secs(30);
                    tokio::time::sleep(pause).await;
                } else {
                    tokio::time::sleep(pause).await;
                    pause = (pause * 2).min(Duration::from_secs(600));
                }
            }
        }
    }
}

/// Настройка «Письма целиком на устройстве» — у каждого устройства своя (не уходит на другие).
const KEEP: &str = "mail.keep";

/// Сколько хранить: month, half, year, all. По умолчанию — месяц.
fn keep(state: &AppState) -> String {
    state.store_bg().map(|st| keep_in(&st)).unwrap_or_else(|_| "month".into())
}

fn keep_in(st: &yashik_core::Store) -> String {
    st.meta(KEEP).ok().flatten().filter(|k| ["month", "half", "year", "all"].contains(&k.as_str())).unwrap_or_else(|| "month".into())
}

/// Как загружать письма — по настройке этого устройства; для проверки почты без окна (служба на Android).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn sync_options(st: &yashik_core::Store) -> Options {
    options(&keep_in(st))
}

fn options(keep: &str) -> Options {
    let days = match keep {
        "all" => return Options { since: None, max_size: mailsync::MAX_SIZE },
        "year" => 366,
        "half" => 183,
        _ => 31,
    };
    Options { since: Some(mailsync::now() - days * 24 * 3600), max_size: mailsync::MAX_SIZE }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Проход по ящикам: наступившие сроки «отложить» и «отправить позже», очередь действий, потом (`full`)
/// загрузка писем. Пока приложение заблокировано, ничего не делается. Возвращает, была ли загрузка писем.
async fn run(app: &AppHandle, full: bool) -> bool {
    let state = app.state::<AppState>();
    let accounts: Vec<Account> = {
        // Почта проверяется и пока «Ящик» заблокирован PIN-кодом: уведомления тогда без отправителя и темы.
        let Ok(mut st) = state.store_bg() else { return false };
        let accounts: Vec<Account> = st.list(account::KIND).unwrap_or_default();
        // Ящик отключили на другом устройстве — его письма здесь больше не нужны.
        let keep: Vec<String> = accounts.iter().map(|a| account::id_of(&a.email)).collect();
        for gone in maildb::accounts(st.conn()).unwrap_or_default().into_iter().filter(|a| !keep.contains(a)) {
            let _ = maildb::forget_account(st.conn_mut(), &gone);
        }
        accounts
    };
    if accounts.is_empty() {
        return false;
    }
    let mail = app.state::<Mail>();
    let store = state.store.clone();
    // Срок наступил — дела в очередь; вернувшееся письмо сразу видно: загрузка писем после очереди.
    let due = state.store_bg().ok().map(|mut st| later::due(&mut st, now()).unwrap_or(0)).unwrap_or(0);
    let full = full || due > 0;
    let waiting = || state.store_bg().ok().and_then(|st| queue::waiting(st.conn()).ok()).unwrap_or_default();
    // Очередь — у ящиков, где в ней что-то есть.
    let busy: Vec<String> = state.store_bg().ok().and_then(|st| queue::accounts(st.conn()).ok()).unwrap_or_default();
    let mut refused = Vec::new();
    let mut touched: Vec<(&Account, Vec<String>, bool)> = Vec::new();
    for a in accounts.iter().filter(|a| busy.contains(&account::id_of(&a.email))) {
        if let Ok(ran) = queue::run_account(&store, a).await {
            refused.extend(ran.refused);
            if !ran.folders.is_empty() {
                touched.push((a, ran.folders, ran.synced));
            }
        }
    }
    if !full {
        // Действия дошли до сервера — папки, куда легли письма, перечитаны тем же соединением (отправленное
        // сразу видно в «Отправленных», перенесённое — в папке, удалённое — в «Корзине»); не вышло — отдельно.
        let quiet = |_p: mailsync::Progress| {};
        for (a, folders, _) in touched.iter().filter(|t| !t.2) {
            let _ = mailsync::sync_folders(&store, a, folders, &quiet).await;
        }
        let w = waiting();
        mail.update(app, |s| {
            s.waiting = w;
            s.refused.extend(refused);
        });
        if !touched.is_empty() {
            crate::background::after_sync(app);
        }
        return false;
    }
    mail.update(app, |s| {
        s.running = true;
        s.progress = None;
        s.waiting = waiting();
        s.refused = refused;
    });
    let opts = options(&keep(&state));
    let mut errors = Vec::new();
    let mut new = 0;
    for a in &accounts {
        let handle = app.clone();
        let progress = move |p: mailsync::Progress| handle.state::<Mail>().update(&handle, |s| s.progress = Some(p));
        match mailsync::sync_account(&store, a, &opts, &progress).await {
            Ok(stats) => new += stats.new,
            Err(e) => errors.push((a.email.clone(), e.to_string())),
        }
    }
    let w = waiting();
    mail.update(app, |s| {
        s.running = false;
        s.progress = None;
        s.last = Some(now());
        s.new = new;
        s.errors = errors;
        s.waiting = w;
    });
    crate::background::after_sync(app);
    true
}

/// Отложенные письма и письма на потом — экраны отмечают их в списках.
#[derive(Serialize)]
pub struct Plans {
    snoozes: Vec<later::Snooze>,
    laters: Vec<later::Later>,
}

#[tauri::command]
pub fn plans(state: State<'_, AppState>) -> Res<Plans> {
    let st = state.store()?;
    Ok(Plans { snoozes: later::snoozes(&st), laters: later::laters(&st) })
}

/// Хранение на устройстве: сколько писем целиком и сколько места занимает почта.
#[derive(Serialize)]
pub struct Storage {
    keep: String,
    #[serde(flatten)]
    usage: maildb::Usage,
}

#[tauri::command]
pub fn storage_get(state: State<'_, AppState>) -> Res<Storage> {
    let k = keep(&state);
    let st = state.store()?;
    Ok(Storage { keep: k, usage: maildb::usage(st.conn()).map_err(err)? })
}

/// Сменить, сколько писем хранить целиком: month, half, year, all. Загрузка или чистка — сразу.
#[tauri::command]
pub fn storage_set(state: State<'_, AppState>, mail: State<'_, Mail>, keep: String) -> Res<()> {
    if !["month", "half", "year", "all"].contains(&keep.as_str()) {
        return Err("неизвестная настройка хранения".into());
    }
    state.store()?.set_meta(KEEP, &keep).map_err(err)?;
    mail.wake();
    Ok(())
}

#[tauri::command]
pub fn mail_status(mail: State<'_, Mail>) -> Status {
    mail.status.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Загрузить письма сейчас (кнопка, вход в приложение, возврат в него).
#[tauri::command]
pub fn mail_sync_now(mail: State<'_, Mail>) {
    mail.wake.notify_one();
}

/// Какие письма показать: общая папка всех ящиков или папка одного ящика.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Where {
    Role { role: String },
    Folder { account: String, name: String },
}

pub(crate) fn place_of(w: Where) -> Res<maildb::Place> {
    Ok(match w {
        Where::Role { role } => maildb::Place::Role(maildb::role_from_code(&role).ok_or("неизвестная папка")?),
        Where::Folder { account, name } => maildb::Place::Folder { account, name },
    })
}

/// Письма места, новые сверху, по 50; с запросом — найденные; с фильтрами — подходящие.
#[tauri::command]
pub fn messages(state: State<'_, AppState>, place: Where, query: String, before: Option<(i64, i64)>, filter: Option<maildb::Filter>) -> Res<maildb::Page> {
    let place = place_of(place)?;
    let st = state.store()?;
    maildb::list_filtered(st.conn(), &place, &query, &filter.unwrap_or_default(), before, 50).map_err(err)
}

/// Найденное поиском на сервере и ящики, где искать не получилось (нет связи, сервер не умеет).
#[derive(Serialize)]
pub struct ServerFound {
    rows: Vec<maildb::Row>,
    failed: Vec<(String, String)>,
}

/// Поиск по тексту писем на серверах ящиков — находит и письма, которых целиком на устройстве нет.
#[tauri::command]
pub async fn messages_server(state: State<'_, AppState>, place: Where, query: String, filter: Option<maildb::Filter>) -> Res<ServerFound> {
    let place = place_of(place)?;
    let filter = filter.unwrap_or_default();
    let accounts: Vec<Account> = state.store()?.list(account::KIND).map_err(err)?;
    let store = state.store.clone();
    let mut ids = Vec::new();
    let mut failed = Vec::new();
    for a in &accounts {
        if let maildb::Place::Folder { account, .. } = &place {
            if *account != account::id_of(&a.email) {
                continue;
            }
        }
        // Переключатель ящиков: показан один ящик — искать только в нём.
        if filter.account.as_ref().is_some_and(|only| *only != account::id_of(&a.email)) {
            continue;
        }
        match mailsync::search_server(&store, a, &place, filter.everywhere, &query).await {
            Ok(found) => ids.extend(found),
            Err(e) => failed.push((a.email.clone(), e.to_string())),
        }
    }
    let st = state.store()?;
    let rows = maildb::list_filtered(st.conn(), &maildb::Place::Ids(ids), "", &maildb::Filter { everywhere: false, ..filter }, None, 200).map_err(err)?.rows;
    Ok(ServerFound { rows, failed })
}

/// Свои папки ящиков для экрана «Папки»: адрес ящика вместо его номера.
#[derive(Serialize)]
pub struct BoxView {
    email: String,
    #[serde(flatten)]
    folder: maildb::BoxFolder,
}

#[tauri::command]
pub fn box_folders(state: State<'_, AppState>) -> Res<Vec<BoxView>> {
    let st = state.store()?;
    let accounts: Vec<Account> = st.list(account::KIND).map_err(err)?;
    let email = |id: &str| accounts.iter().find(|a| account::id_of(&a.email) == id).map_or_else(|| id.to_string(), |a| a.email.clone());
    Ok(maildb::box_folders(st.conn()).map_err(err)?.into_iter().map(|f| BoxView { email: email(&f.account), folder: f }).collect())
}

/// Непрочитанные по общим папкам — для меню. Рассылки отдельно — у «Входящих» без них, у «Рассылок» свои.
/// `account` — показан один ящик (переключатель ящиков): только его письма.
#[tauri::command]
pub fn unread(state: State<'_, AppState>, account: Option<String>) -> Res<HashMap<String, u32>> {
    let apart = lists_apart(&state);
    let st = state.store()?;
    Ok(maildb::unread_of(st.conn(), apart, account.as_deref()).map_err(err)?.into_iter().collect())
}

/// Новая своя папка ящика — на сервере (нужна связь) и сразу в списке папок. Возвращает её имя на сервере.
#[tauri::command]
pub async fn folder_create(state: State<'_, AppState>, account: String, title: String) -> Res<String> {
    let a = state.store()?.list::<Account>(account::KIND).map_err(err)?.into_iter().find(|a| account::id_of(&a.email) == account).ok_or("Этот ящик уже отключён")?;
    mailsync::create_folder(&state.store, &a, &title).await.map_err(|e| e.to_string())
}

/// Скрыть свою папку ящика из меню и списка «Папки» или вернуть её (настройка устройства, на сервере ничего не меняется).
#[tauri::command]
pub fn folder_hide(state: State<'_, AppState>, account: String, folder: String, hidden: bool) -> Res<()> {
    if maildb::hide_folder(state.store()?.conn(), &account, &folder, hidden).map_err(err)? {
        Ok(())
    } else {
        Err("Этой папки уже нет: её удалили на сервере или отключили ящик".into())
    }
}

/// Сколько хранится значок ящика: снимок профиля иногда меняют.
const AVATAR_DAYS: i64 = 7;

/// Значок ящика — снимок профиля, если служба отдаёт его по адресу без входа (Mail.ru); у остальных — `None`,
/// экран рисует букву. Снимок запоминается на устройстве на неделю; не загрузился — остаётся прежний.
#[tauri::command]
pub async fn account_avatar(state: State<'_, AppState>, id: String) -> Res<Option<String>> {
    if yashik_core::avatar::url(&id).is_none() {
        return Ok(None);
    }
    let key = format!("avatar:{id}");
    let cached = state.store()?.meta(&key).map_err(err)?;
    let kept = cached.as_deref().and_then(|v| v.split_once('|')).map(|(at, data)| (at.parse::<i64>().unwrap_or(0), data.to_string()));
    let now = mailsync::now();
    if let Some((at, data)) = &kept {
        if now - at < AVATAR_DAYS * 86_400 {
            return Ok((!data.is_empty()).then(|| data.clone()));
        }
    }
    let email = id.clone();
    match tokio::task::spawn_blocking(move || yashik_core::avatar::fetch(&email)).await.ok().flatten() {
        Some(data) => {
            state.store()?.set_meta(&key, &format!("{now}|{data}")).map_err(err)?;
            Ok(Some(data))
        }
        None => Ok(kept.map(|(_, data)| data).filter(|d| !d.is_empty())),
    }
}

/// Настройка «Рассылки отдельно» — у каждого устройства своя.
const LISTS: &str = "mail.lists";

/// Рассылки — в своей папке и без уведомлений (так по умолчанию) или вместе с личными письмами во «Входящих».
pub fn lists_apart(state: &AppState) -> bool {
    state.store().map(|st| lists_apart_in(&st)).unwrap_or(true)
}

/// То же по самой базе — для проверки почты без окна (служба на Android).
pub(crate) fn lists_apart_in(st: &yashik_core::Store) -> bool {
    st.meta(LISTS).ok().flatten().is_none_or(|v| v != "inbox")
}

#[tauri::command]
pub fn lists_get(state: State<'_, AppState>) -> bool {
    lists_apart(&state)
}

#[tauri::command]
pub fn lists_set(app: AppHandle, state: State<'_, AppState>, apart: bool) -> Res<()> {
    state.store()?.set_meta(LISTS, if apart { "apart" } else { "inbox" }).map_err(err)?;
    // Подсказка значка в трее считает непрочитанные по-новому.
    crate::background::after_sync(&app);
    Ok(())
}
