// No console window for the GUI on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod jobs;
mod theme;

use eframe::egui;
use std::ffi::OsString;

pub const ICON_PNG: &[u8] = include_bytes!("../../../assets/savesync-256.png");

fn main() -> eframe::Result {
    let args: Vec<OsString> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == "--cli") {
        #[cfg(windows)]
        attach_console();
        let mut cli_args = vec![OsString::from("savesync")];
        cli_args.extend(args[2..].iter().cloned());
        std::process::exit(savesync_cli::run(cli_args));
    }
    if args.get(1).is_some_and(|a| a == "--version" || a == "-V") {
        println!("savesync {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("SaveSync")
        .with_app_id("savesync")
        .with_inner_size([1060.0, 700.0])
        .with_min_inner_size([780.0, 520.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON_PNG) {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        // OpenGL works everywhere an AppImage can run, including older GPUs and VMs.
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native("SaveSync", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}

/// Lets `savesync.exe --cli ...` print to the terminal it was started from.
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}
