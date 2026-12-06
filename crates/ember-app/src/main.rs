// Hide the console window in release builds on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    let paths = std::env::args_os().skip(1).map(std::path::PathBuf::from).collect();
    ember_ui::run(paths);
}
