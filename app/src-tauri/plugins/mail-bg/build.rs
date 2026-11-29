// Команд для экрана нет: режим ставит само приложение (Rust), Android-часть — в папке android.
const COMMANDS: &[&str] = &[];

fn main() {
    tauri_plugin::Builder::new(COMMANDS).android_path("android").build();
}
