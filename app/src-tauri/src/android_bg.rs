//! Android: почта в фоне. Службы модуля `tauri-plugin-yashik-mail` работают в отдельном процессе «:mail» —
//! без окна и без Tauri — и зовут сюда через JNI (класс `io.github.primusfixer.yashik.mail.Native`):
//! - `checkOnce` — проверить «Входящие» всех ящиков один раз (раз в 15 минут, JobScheduler);
//! - `waitForMail` — ждать новых писем: у каждого ящика соединение IMAP IDLE, плюс проверка всех ящиков
//!   раз в 15 минут (связь могла молча оборваться, у сервера может не быть IDLE);
//! - `stop` — закрыть соединения ожидания.
//!
//! База — та же, что у приложения (SQLite в режиме WAL: два процесса ей не мешают), ключ — из Android
//! Keystore, как у приложения. Уведомление — JSON `{"title", "body"}` для Kotlin или пустая строка;
//! какие письма уже показаны, помнит база (`background::notice`), поэтому окно и служба об одном письме
//! дважды не сообщат.

use crate::background;
use jni::objects::{JClass, JObject, JString};
use jni::sys::{jint, jstring};
use jni::JNIEnv;
use std::path::Path;
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::Duration;
use tauri::async_runtime::{self, JoinHandle};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use yashik_core::account::{self, Account};
use yashik_core::idle::{Event, Watch};
use yashik_core::{mailsync, Store};

/// Проверка всех ящиков при ожидании — раз в 15 минут.
const SWEEP: Duration = Duration::from_secs(15 * 60);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Свой ли это процесс «:mail». В процессе приложения контекст Android уже задал Tauri — второй раз нельзя.
fn mail_process() -> bool {
    std::fs::read("/proc/self/cmdline").map(|c| String::from_utf8_lossy(&c).trim_end_matches('\0').ends_with(":mail")).unwrap_or(false)
}

/// Контекст Android для ключа базы из Keystore — один раз на процесс.
fn init(env: &mut JNIEnv, context: &JObject) {
    static INIT: std::sync::Once = std::sync::Once::new();
    if !mail_process() {
        return;
    }
    INIT.call_once(|| {
        let Ok(vm) = env.get_java_vm() else { return };
        let Ok(app) = env.call_method(context, "getApplicationContext", "()Landroid/content/Context;", &[]).and_then(|v| v.l()) else { return };
        let Ok(app) = env.new_global_ref(app) else { return };
        // SAFETY: указатели живут весь процесс: JavaVM — всегда, глобальную ссылку на контекст не отпускаем.
        unsafe { ndk_context::initialize_android_context(vm.get_java_vm_pointer().cast(), app.as_obj().as_raw().cast()) };
        std::mem::forget(app);
    });
}

/// База приложения — одна на процесс; не открылась (приложение ещё не запускали) — попробуем в следующий раз.
fn store(dir: &Path) -> Result<Arc<Mutex<Store>>, String> {
    static OPEN: Mutex<Option<Arc<Mutex<Store>>>> = Mutex::new(None);
    let mut open = lock(&OPEN);
    if let Some(s) = open.as_ref() {
        return Ok(s.clone());
    }
    let s = Arc::new(Mutex::new(crate::open_existing(dir)?));
    *open = Some(s.clone());
    Ok(s)
}

/// Загрузить «Входящие»: всех ящиков или одного (`only` — номер ящика).
async fn check(store: &Mutex<Store>, only: Option<&str>) {
    let (accounts, opts) = {
        let st = lock(store);
        (st.list::<Account>(account::KIND).unwrap_or_default(), crate::mail::sync_options(&st))
    };
    for a in accounts.iter().filter(|a| only.is_none_or(|id| account::id_of(&a.email) == id)) {
        let _ = mailsync::sync_inbox(store, a, &opts, &|_| ()).await;
    }
}

/// Уведомление о новых письмах, если есть что сказать (окно «Ящика» на виду — молчим). С PIN-кодом
/// «Ящик» вне экрана заблокирован — тогда только «Новое письмо», без отправителя и темы.
fn notice(store: &Mutex<Store>) -> String {
    let st = lock(store);
    let quiet = background::front_recent(&st);
    let private = st.meta(kit_core::pin::META_HASH).ok().flatten().is_some_and(|h| !h.is_empty());
    background::notice(&st, quiet, private).map(|(title, body)| serde_json::json!({ "title": title, "body": body }).to_string()).unwrap_or_default()
}

fn check_once(dir: &Path) -> String {
    let Ok(store) = store(dir) else { return String::new() };
    async_runtime::block_on(check(&store, None));
    notice(&store)
}

/// Ожидание новых писем: задачи наблюдателей и куда они складывают уведомления.
struct Watching {
    tasks: Vec<JoinHandle<()>>,
    notices: Arc<Mutex<mpsc::Receiver<String>>>,
}

static WATCHING: Mutex<Option<Watching>> = Mutex::new(None);

fn start(dir: &Path) -> Result<Watching, String> {
    let store = store(dir)?;
    let accounts = lock(&store).list::<Account>(account::KIND).unwrap_or_default();
    let (notices_tx, notices_rx) = mpsc::channel::<String>();
    // Сигнал проверить: Some(ящик) — сервер сообщил о новом письме, None — проверка всех ящиков.
    let (wake, mut woken) = unbounded_channel::<Option<String>>();
    let mut tasks = Vec::new();
    for a in accounts {
        tasks.push(async_runtime::spawn(watch(a, wake.clone())));
    }
    tasks.push(async_runtime::spawn(async move {
        loop {
            if wake.send(None).is_err() {
                return;
            }
            tokio::time::sleep(SWEEP).await;
        }
    }));
    tasks.push(async_runtime::spawn(async move {
        while let Some(which) = woken.recv().await {
            check(&store, which.as_deref()).await;
            let n = notice(&store);
            if !n.is_empty() && notices_tx.send(n).is_err() {
                return;
            }
        }
    }));
    Ok(Watching { tasks, notices: Arc::new(Mutex::new(notices_rx)) })
}

/// IMAP IDLE у одного ящика — как у окна (`mail::idle_watch`): без связи повтор всё реже, сервер без IDLE —
/// остаётся проверка раз в 15 минут.
async fn watch(account: Account, wake: UnboundedSender<Option<String>>) {
    let id = account::id_of(&account.email);
    let mut pause = Duration::from_secs(30);
    loop {
        // Будит проверку только новое или удалённое письмо (отметки — нет, см. `yashik_core::idle`).
        let changed = {
            let wake = wake.clone();
            let id = id.clone();
            move |e: Event| {
                if e == Event::Changed {
                    let _ = wake.send(Some(id.clone()));
                }
            }
        };
        match yashik_core::idle::watch(&account, &changed).await {
            Ok(Watch::Again) => pause = Duration::from_secs(30),
            Ok(Watch::Unsupported) => return,
            Err(yashik_core::imap::Error::Login(_)) => tokio::time::sleep(Duration::from_secs(30 * 60)).await,
            Err(_) => {
                tokio::time::sleep(pause).await;
                pause = (pause * 2).min(Duration::from_secs(600));
            }
        }
    }
}

fn wait(dir: &Path, seconds: u64) -> String {
    let notices = {
        let mut watching = lock(&WATCHING);
        if watching.is_none() {
            match start(dir) {
                Ok(w) => *watching = Some(w),
                Err(_) => {
                    // Базы ещё нет или ключ не достать — не крутиться впустую.
                    drop(watching);
                    std::thread::sleep(Duration::from_secs(seconds.min(60)));
                    return String::new();
                }
            }
        }
        watching.as_ref().map(|w| w.notices.clone())
    };
    // Ждать без общего замка: stop() из другого потока должен суметь всё закрыть.
    let Some(notices) = notices else { return String::new() };
    let rx = lock(&notices);
    match rx.recv_timeout(Duration::from_secs(seconds)) {
        Ok(n) => n,
        Err(mpsc::RecvTimeoutError::Timeout) => String::new(),
        // Ожидание закрыли (stop) или оно оборвалось — следующий вызов заведёт его заново; пауза — чтобы
        // не крутиться, если что-то сломано.
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            drop(rx);
            stop();
            std::thread::sleep(Duration::from_secs(1));
            String::new()
        }
    }
}

fn stop() {
    if let Some(w) = lock(&WATCHING).take() {
        for t in w.tasks {
            t.abort();
        }
    }
}

fn text(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(|v| v.into()).unwrap_or_default()
}

fn jstr(env: &mut JNIEnv, s: &str) -> jstring {
    env.new_string(s).map(|v| v.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// Паника в Rust не должна уронить службу: вместо неё — «сообщать нечего».
fn guarded(f: impl FnOnce() -> String) -> String {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_default()
}

#[no_mangle]
pub extern "system" fn Java_io_github_primusfixer_yashik_mail_Native_checkOnce<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, context: JObject<'l>, dir: JString<'l>) -> jstring {
    init(&mut env, &context);
    let dir = text(&mut env, &dir);
    let out = guarded(|| check_once(Path::new(&dir)));
    jstr(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_io_github_primusfixer_yashik_mail_Native_waitForMail<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, context: JObject<'l>, dir: JString<'l>, seconds: jint) -> jstring {
    init(&mut env, &context);
    let dir = text(&mut env, &dir);
    let out = guarded(|| wait(Path::new(&dir), seconds.max(1) as u64));
    jstr(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_io_github_primusfixer_yashik_mail_Native_stop<'l>(_env: JNIEnv<'l>, _class: JClass<'l>) {
    let _ = std::panic::catch_unwind(stop);
}
