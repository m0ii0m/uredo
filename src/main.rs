//! uredo — a free and open source graphical Git client.

// Do not open a console window next to the app on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod askpass;
mod git;
mod graph;
mod i18n;
mod loader;
mod picker;
mod ssh;
mod tabs;
mod ui;

rust_i18n::i18n!("locales", fallback = "en");

use std::path::PathBuf;

use eframe::egui;

fn main() -> eframe::Result {
    // Started by ssh or git to ask for a passphrase or a password.
    if askpass::requested() {
        askpass::run();
    }

    // Before an update can replace the file.
    ssh::askpass_program();

    // `uredo [path]` opens the given repository directly.
    let cli_path = std::env::args_os().nth(1).map(PathBuf::from);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("uredo")
            .with_app_id("uredo")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([800.0, 500.0]),
        ..Default::default()
    };
    eframe::run_native(
        "uredo",
        options,
        Box::new(|cc| Ok(Box::new(app::UredoApp::new(cc, cli_path)))),
    )
}
