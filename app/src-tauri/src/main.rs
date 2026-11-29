// Без окна консоли в выпускной сборке Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Приложение Claude запускает «Ящик» с `--mcp`: это посредник коннектора, без окна.
    #[cfg(desktop)]
    if std::env::args().nth(1).as_deref() == Some("--mcp") {
        std::process::exit(yashik_app_lib::mcp_relay());
    }
    yashik_app_lib::run()
}
