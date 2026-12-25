use std::cell::RefCell;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    GetCookiesCompletedHandler, SourceChangedEventHandler,
};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use crate::{store, web, window};

const START: &str = "https://soundcloud.com/signin";
const HOME: &str = "https://soundcloud.com/discover";

const DONE: i32 = 0;
const CLOSED: i32 = 2;
const NO_WEBVIEW: i32 = 3;
const TIMEOUT: i32 = 4;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Outcome {
    Done,
    Cancelled,
    NoWebView,
    Failed,
}

pub type Running = Arc<Mutex<Option<Child>>>;

pub fn run(silent: bool, running: &Running) -> Outcome {
    let Ok(exe) = std::env::current_exe() else { return Outcome::Failed };
    let Ok(child) = Command::new(exe).arg(if silent { "--renew" } else { "--login" }).spawn() else {
        return Outcome::Failed;
    };
    *running.lock().unwrap() = Some(child);
    loop {
        std::thread::sleep(Duration::from_millis(80));
        let mut slot = running.lock().unwrap();
        let Some(child) = slot.as_mut() else { return Outcome::Cancelled };
        match child.try_wait() {
            Ok(None) => continue,
            Ok(Some(code)) => {
                *slot = None;
                return match code.code() {
                    Some(DONE) => Outcome::Done,
                    Some(CLOSED) => Outcome::Cancelled,
                    Some(NO_WEBVIEW) => Outcome::NoWebView,
                    _ => Outcome::Failed,
                };
            }
            Err(_) => {
                *slot = None;
                return Outcome::Failed;
            }
        }
    }
}

pub fn cancel(running: &Running) {
    if let Some(mut child) = running.lock().unwrap().take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

struct Page {
    controller: ICoreWebView2Controller,
    view: ICoreWebView2,
}

thread_local! {
    static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
    static OLD: RefCell<Option<String>> = const { RefCell::new(None) };
}

extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_SIZE => {
                let mut b = RECT::default();
                let _ = GetClientRect(hwnd, &mut b);
                PAGE.with_borrow(|p| {
                    if let Some(p) = p {
                        let _ = p.controller.SetBounds(b);
                    }
                });
                LRESULT(0)
            }
            WM_TIMER => {
                look_for_token();
                LRESULT(0)
            }
            WM_CLOSE => {
                PostQuitMessage(CLOSED);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

pub fn main(silent: bool) -> i32 {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let session = store::load_session();
        OLD.set(session.token.filter(|_| silent));

        let instance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = w!("OnyxLogin");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            lpszClassName: class,
            hbrBackground: windows::Win32::Graphics::Gdi::CreateSolidBrush(COLORREF(0x001e1f1f)),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: window::app_icon(),
            ..Default::default()
        });
        let k = GetDpiForSystem() as f32 / 96.0;
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let (w, h) = (((1080.0 * k) as i32).min(sw * 9 / 10), ((800.0 * k) as i32).min(sh * 9 / 10));
        let (x, y) = ((sw - w) / 2, (sh - h) / 2);
        let Ok(hwnd) = CreateWindowExW(
            Default::default(),
            class,
            w!("Вход в SoundCloud"),
            WS_OVERLAPPEDWINDOW,
            x,
            y.max(0),
            w,
            h,
            None,
            None,
            Some(instance),
            None,
        ) else {
            return NO_WEBVIEW;
        };
        window::dark_frame(hwnd);
        if !silent {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
        }
        if open_page(hwnd, if silent { HOME } else { START }).is_err() {
            return NO_WEBVIEW;
        }
        SetTimer(Some(hwnd), 1, 500, None);
        let begin = Instant::now();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if silent && begin.elapsed() > Duration::from_secs(25) {
                PostQuitMessage(TIMEOUT);
            }
        }
        if let Some(p) = PAGE.take() {
            let _ = p.controller.Close();
        }
        msg.wParam.0 as i32
    }
}

fn open_page(hwnd: HWND, url: &'static str) -> Result<()> {
    unsafe {
        let folder = web::profile();
        let made = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |hr, env| {
            hr?;
            let env = env.ok_or(E_FAIL)?;
            let ready = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |hr, controller| {
                if hr.is_err() {
                    PostQuitMessage(NO_WEBVIEW);
                }
                hr?;
                let controller = controller.ok_or(E_FAIL)?;
                let view = controller.CoreWebView2()?;
                let mut b = RECT::default();
                let _ = GetClientRect(hwnd, &mut b);
                controller.SetBounds(b)?;
                if let Ok(c) = controller.cast::<ICoreWebView2Controller2>() {
                    let _ = c.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: 31, G: 31, B: 30 });
                }
                if let Ok(v) = view.cast::<ICoreWebView2_13>()
                    && let Ok(profile) = v.Profile()
                {
                    let _ = profile.SetPreferredColorScheme(COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK);
                }
                let settings = view.Settings()?;
                let _ = settings.SetAreDevToolsEnabled(false);
                let _ = settings.SetIsStatusBarEnabled(false);
                let source = SourceChangedEventHandler::create(Box::new(move |view, _| {
                    if let Some(view) = view {
                        let mut uri = PWSTR::null();
                        view.Source(&mut uri)?;
                        let uri = webview2_com::take_pwstr(uri);
                        let host = uri.split('/').nth(2).unwrap_or("").to_owned();
                        let _ = SetWindowTextW(hwnd, &HSTRING::from(format!("{host} · Вход в SoundCloud")));
                    }
                    Ok(())
                }));
                let mut token = 0;
                view.add_SourceChanged(&source, &mut token)?;
                view.Navigate(&HSTRING::from(url))?;
                PAGE.set(Some(Page { controller, view }));
                Ok(())
            }));
            env.CreateCoreWebView2Controller(hwnd, &ready)
        }));
        CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), *folder.as_ref().as_pcwstr(), &web::options(), &made)
    }
}

fn look_for_token() {
    PAGE.with_borrow(|page| {
        let Some(page) = page else { return };
        let look = || -> Result<()> {
            unsafe {
                let jar = page.view.cast::<ICoreWebView2_2>()?.CookieManager()?;
                let found = GetCookiesCompletedHandler::create(Box::new(|hr, list| {
                    hr?;
                    let Some(list) = list else { return Ok(()) };
                    let mut count = 0;
                    list.Count(&mut count)?;
                    for i in 0..count {
                        let cookie = list.GetValueAtIndex(i)?;
                        let (mut name, mut value) = (PWSTR::null(), PWSTR::null());
                        cookie.Name(&mut name)?;
                        cookie.Value(&mut value)?;
                        let (name, value) = (webview2_com::take_pwstr(name), webview2_com::take_pwstr(value));
                        let same = OLD.with_borrow(|old| old.as_deref() == Some(value.as_str()));
                        if name == "oauth_token" && !value.is_empty() && !same {
                            let saved = store::edit_session(|s| {
                                s.token = Some(value.clone());
                                s.guest = false;
                            });
                            PostQuitMessage(if saved { DONE } else { NO_WEBVIEW });
                        }
                    }
                    Ok(())
                }));
                jar.GetCookies(w!("https://soundcloud.com"), &found)
            }
        };
        let _ = look();
    });
}
