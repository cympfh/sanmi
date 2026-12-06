//! sanmi-settings.exe: the settings screen of the sanmi IME.
//!
//! Opened from the sanmi icon in the taskbar (right click > 設定...). Edits
//! `%APPDATA%\sanmi\config.toml`; only the settings changed here are written,
//! comments in the file are kept and the previous file is saved as
//! `config.toml.bak`. The IME picks up the new file when the next input
//! starts.
//!
//! Usage: sanmi-settings [-c PATH]

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod kbd_ui;

#[cfg(windows)]
fn main() {
    app::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("sanmi-settings: the settings screen runs on Windows only");
    std::process::exit(1);
}
