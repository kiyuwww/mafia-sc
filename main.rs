#![windows_subsystem = "windows"]

mod api;
mod app;
mod field;
mod gfx;
mod hotkeys;
mod icons;
mod images;
mod login;
mod net;
mod player;
mod settings;
mod smtc;
mod store;
mod tone;
mod ui;
mod views;
mod web;
mod window;

use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
use windows::core::{HSTRING, w};

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    match std::env::args().nth(1).as_deref() {
        Some("--login") => std::process::exit(login::main(false)),
        Some("--renew") => std::process::exit(login::main(true)),
        _ => {}
    }
    if let Err(e) = window::run() {
        let text = HSTRING::from(format!("Не удалось запустить Onyx.\n\n{}", e.message()));
        unsafe {
            MessageBoxW(None, &text, w!("Onyx"), MB_ICONERROR);
        }
    }
}
