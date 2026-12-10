//! EasyTranslate 应用入口（Tauri）。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if std::env::args().any(|arg| arg == "--selftest") {
        easytranslate_lib::selftest::run_blocking();
    }
    easytranslate_lib::run();
}
