use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::IDXGIOutput;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

use crate::app::{App, WinCmd};
use crate::hotkeys::{MOUSE_4, MOUSE_5, code_of};
use crate::store;

const WM_WAKE: u32 = WM_APP + 1;
const CLASS: PCWSTR = w!("OnyxMain");

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static DIRTY: Cell<bool> = const { Cell::new(true) };
    static READY: Cell<bool> = const { Cell::new(false) };
    static SHOWN: Cell<Option<Instant>> = const { Cell::new(None) };
    static PERIOD: Cell<Duration> = const { Cell::new(Duration::from_millis(10)) };
    static OUTPUT: RefCell<Option<IDXGIOutput>> = const { RefCell::new(None) };
    static DRAGGED: Cell<bool> = const { Cell::new(false) };
    static TRACKED: Cell<bool> = const { Cell::new(false) };
}

fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn app_icon() -> HICON {
    unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        LoadIconW(Some(module.into()), PCWSTR(1 as _)).unwrap_or_default()
    }
}

pub fn dark_frame(hwnd: HWND) {
    unsafe {
        let set = |attr: DWMWINDOWATTRIBUTE, v: u32| {
            let _ = DwmSetWindowAttribute(hwnd, attr, (&raw const v).cast(), 4);
        };
        set(DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
        set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32);
        set(DWMWA_BORDER_COLOR, 0x0039_3b3b);
        set(DWMWA_CAPTION_COLOR, 0x001e_1f1f);
    }
}

pub fn run() -> Result<()> {
    unsafe {
        let one = CreateMutexW(None, false, &HSTRING::from(store::mark("Main")))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(other) = FindWindowW(CLASS, None) {
                let _ = ShowWindow(other, if IsIconic(other).as_bool() { SW_RESTORE } else { SW_SHOW });
                let _ = SetForegroundWindow(other);
            }
            return Ok(());
        }
        let only = Owned::new(one);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: app_icon(),
            hIconSm: app_icon(),
            lpszClassName: CLASS,
            ..Default::default()
        });
        let state = store::load_state();
        let place = state.place.map(|(x, y)| POINT { x: x + 60, y: y + 20 });
        let monitor = match place {
            Some(p) => MonitorFromPoint(p, MONITOR_DEFAULTTONULL),
            None => HMONITOR::default(),
        };
        let known = !monitor.is_invalid();
        let monitor = if known { monitor } else { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let area = info.rcWork;
        let (mut dpi, mut same) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
        let k = dpi as f32 / 96.0;
        let (aw, ah) = (area.right - area.left, area.bottom - area.top);
        let w = ((state.width as f32 * k) as i32).clamp(400, aw.max(400));
        let h = ((state.height as f32 * k) as i32).clamp(300, ah.max(300));
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            w!("Onyx"),
            WS_OVERLAPPEDWINDOW,
            state.place.filter(|_| known).map_or(area.left + (aw - w) / 2, |p| p.0),
            state.place.filter(|_| known).map_or(area.top + (ah - h) / 2, |p| p.1),
            w,
            h,
            None,
            None,
            Some(instance),
            None,
        )?;
        dark_frame(hwnd);

        let raw = hwnd.0 as isize;
        let pending = Arc::new(AtomicBool::new(false));
        let flag = pending.clone();
        let wake = Arc::new(move || {
            if !flag.swap(true, AcqRel) {
                let _ = PostMessageW(Some(HWND(raw as _)), WM_WAKE, WPARAM(0), LPARAM(0));
            }
        });
        let maximized = state.maximized;
        let app = App::new(hwnd, size_px(hwnd), GetDpiForWindow(hwnd) as f32, state, wake)?;
        APP.set(Some(app));
        find_display();
        frame(hwnd);
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        let _ = ShowWindow(hwnd, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOWDEFAULT });

        loop {
            let hidden = IsIconic(hwnd).as_bool();
            if DIRTY.get() && !hidden && !READY.get() {
                if let Some(h) = with(|a| a.g.waitable) {
                    WaitForSingleObjectEx(h, 100, false);
                }
                if SHOWN.get().is_some_and(|t| t.elapsed() < PERIOD.get()) {
                    let beat = OUTPUT.with_borrow(|o| o.as_ref().is_some_and(|o| o.WaitForVBlank().is_ok()));
                    if !beat {
                        let _ = DwmFlush();
                    }
                }
                SHOWN.set(Some(Instant::now()));
                READY.set(true);
            }
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    OUTPUT.set(None);
                    if let Some(mut app) = APP.with(|a| a.take()) {
                        app.save(true);
                        app.player.hush();
                        let _ = DestroyWindow(hwnd);
                        drop(only);
                        app.leave();
                    }
                    return Ok(());
                }
                if msg.message == WM_WAKE {
                    pending.store(false, Release);
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if DIRTY.get() {
                if hidden {
                    DIRTY.set(false);
                    let cmds = with(|a| {
                        a.tick();
                        std::mem::take(&mut a.cmds)
                    });
                    obey(hwnd, cmds.into_iter().flatten());
                } else {
                    frame(hwnd);
                }
                continue;
            }
            let wait = with(|a| if hidden { a.chores() } else { a.wake_after() }).flatten();
            let ms = wait.map_or(INFINITE, |s| (s * 1000.0).ceil().max(1.0) as u32);
            if MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE) == WAIT_TIMEOUT {
                DIRTY.set(true);
            }
        }
    }
}

fn find_display() {
    let output = with(|a| a.g.output()).flatten();
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    if let Some(desc) = output.as_ref().and_then(|o| unsafe { o.GetDesc() }.ok()) {
        let _ = unsafe { EnumDisplaySettingsW(PCWSTR(desc.DeviceName.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode) };
    }
    let hz = if mode.dmDisplayFrequency > 1 { mode.dmDisplayFrequency } else { 60 };
    PERIOD.set(Duration::from_secs_f64(0.85 / hz as f64));
    OUTPUT.set(output);
}

fn size_px(hwnd: HWND) -> (u32, u32) {
    let mut b = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut b);
    }
    (b.right.max(1) as u32, b.bottom.max(1) as u32)
}

fn frame(hwnd: HWND) {
    let begin = Instant::now();
    DIRTY.set(false);
    READY.set(false);
    let cmds = with(|a| {
        a.tick();
        let (px, dpi) = (size_px(hwnd), unsafe { GetDpiForWindow(hwnd) } as f32);
        if a.g.resize(px, dpi).is_err() || !a.draw() {
            OUTPUT.set(None);
            a.rebuild(px, dpi);
            DIRTY.set(true);
        }
        if a.ui.busy {
            DIRTY.set(true);
        }
        a.note_frame(begin.elapsed());
        std::mem::take(&mut a.cmds)
    });
    if OUTPUT.with_borrow(|o| o.is_none()) {
        find_display();
    }
    obey(hwnd, cmds.into_iter().flatten());
}

fn obey(hwnd: HWND, cmds: impl Iterator<Item = WinCmd>) {
    for cmd in cmds {
        unsafe {
            match cmd {
                WinCmd::Minimize => drop(ShowWindow(hwnd, SW_MINIMIZE)),
                WinCmd::Maximize => drop(ShowWindow(hwnd, if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE })),
                WinCmd::Close => drop(PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0))),
                WinCmd::Title(t) => drop(SetWindowTextW(hwnd, &HSTRING::from(t))),
                WinCmd::Front => drop(SetForegroundWindow(hwnd)),
            }
        }
    }
}

fn point(hwnd: HWND, lp: LPARAM, screen: bool) -> (f32, f32) {
    let mut p = POINT { x: (lp.0 & 0xffff) as i16 as i32, y: (lp.0 >> 16 & 0xffff) as i16 as i32 };
    unsafe {
        if screen {
            let _ = ScreenToClient(hwnd, &mut p);
        }
        let k = GetDpiForWindow(hwnd) as f32 / 96.0;
        (p.x as f32 / k, p.y as f32 / k)
    }
}

fn moved(at: Option<(f32, f32)>) {
    with(|a| {
        a.ui.inside = at.is_some();
        if let Some((x, y)) = at {
            (a.ui.mx, a.ui.my) = (x, y);
        }
        if a.ui.retarget() || a.ui.active != 0 || a.follows_pointer() {
            DIRTY.set(true);
        }
    });
}

fn pressed(down: bool) {
    with(|a| {
        if down {
            a.press();
        } else {
            a.ui.release();
        }
    });
    DIRTY.set(true);
}

fn flush(hwnd: HWND) {
    frame(hwnd);
}

extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let done = LRESULT(0);
        match msg {
            WM_WAKE => {
                with(|a| a.tick());
                DIRTY.set(true);
                done
            }
            WM_NCCALCSIZE if wp.0 == 1 => {
                let p = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
                let top = p.rgrc[0].top;
                let hr = DefWindowProcW(hwnd, msg, wp, lp);
                if hr.0 != 0 {
                    return hr;
                }
                p.rgrc[0].top = top;
                if IsZoomed(hwnd).as_bool() {
                    let dpi = GetDpiForWindow(hwnd);
                    p.rgrc[0].top += GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                }
                done
            }
            WM_NCHITTEST => {
                let base = DefWindowProcW(hwnd, msg, wp, lp);
                if base.0 != HTCLIENT as isize {
                    return base;
                }
                let (x, y) = point(hwnd, lp, true);
                if y < 5.0 && !IsZoomed(hwnd).as_bool() {
                    return LRESULT(HTTOP as isize);
                }
                LRESULT(with(|a| a.zone(x, y)).unwrap_or(HTCLIENT) as isize)
            }
            WM_DISPLAYCHANGE => {
                find_display();
                DIRTY.set(true);
                done
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let _ = ValidateRect(Some(hwnd), None);
                DIRTY.set(true);
                done
            }
            WM_SIZE => {
                if wp.0 as u32 != SIZE_MINIMIZED {
                    frame(hwnd);
                    if !DRAGGED.get() {
                        find_display();
                    }
                } else {
                    with(|a| a.g.trim());
                }
                done
            }
            WM_ENTERSIZEMOVE => {
                DRAGGED.set(true);
                SetTimer(Some(hwnd), 1, 8, None);
                done
            }
            WM_EXITSIZEMOVE => {
                DRAGGED.set(false);
                let _ = KillTimer(Some(hwnd), 1);
                find_display();
                done
            }
            WM_TIMER => {
                if DIRTY.get() {
                    frame(hwnd);
                }
                done
            }
            WM_DPICHANGED => {
                let b = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, b.left, b.top, b.right - b.left, b.bottom - b.top, SWP_NOZORDER | SWP_NOACTIVATE);
                DIRTY.set(true);
                done
            }
            WM_GETMINMAXINFO => {
                let k = GetDpiForWindow(hwnd) as f32 / 96.0;
                let info = &mut *(lp.0 as *mut MINMAXINFO);
                info.ptMinTrackSize = POINT { x: (940.0 * k) as i32, y: (600.0 * k) as i32 };
                done
            }
            WM_ACTIVATE => {
                with(|a| {
                    a.focused = wp.0 & 0xffff != 0;
                    if !a.focused {
                        a.sheet_left_alone();
                    }
                });
                DIRTY.set(true);
                done
            }
            WM_MOUSEMOVE => {
                if !TRACKED.replace(true) {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut t);
                }
                moved(Some(point(hwnd, lp, false)));
                done
            }
            WM_MOUSELEAVE => {
                TRACKED.set(false);
                moved(None);
                done
            }
            WM_NCMOUSEMOVE => {
                moved((wp.0 as u32 == HTMAXBUTTON).then(|| point(hwnd, lp, true)));
                let mut t = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_NONCLIENT,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut t);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_NCMOUSELEAVE => {
                moved(None);
                done
            }
            WM_NCLBUTTONDOWN if wp.0 as u32 == HTMAXBUTTON => {
                pressed(true);
                done
            }
            WM_NCLBUTTONUP if wp.0 as u32 == HTMAXBUTTON => {
                pressed(false);
                flush(hwnd);
                done
            }
            WM_NCLBUTTONDOWN => {
                with(|a| a.blur());
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                SetCapture(hwnd);
                moved(Some(point(hwnd, lp, false)));
                if msg == WM_LBUTTONDBLCLK {
                    with(|a| a.ui.double());
                }
                pressed(true);
                flush(hwnd);
                done
            }
            WM_LBUTTONUP => {
                pressed(false);
                let _ = ReleaseCapture();
                flush(hwnd);
                done
            }
            WM_CAPTURECHANGED => {
                if lp.0 != hwnd.0 as isize {
                    with(|a| a.ui.active = 0);
                    DIRTY.set(true);
                }
                done
            }
            WM_ENDSESSION => {
                if wp.0 != 0 {
                    with(|a| a.save(true));
                }
                done
            }
            WM_RBUTTONUP => {
                moved(Some(point(hwnd, lp, false)));
                with(|a| {
                    a.press_right();
                });
                flush(hwnd);
                done
            }
            WM_XBUTTONUP => {
                let back = wp.0 >> 16 & 1 != 0;
                with(|a| {
                    if a.sheet.is_none() && !a.claims(Some(if back { MOUSE_4 } else { MOUSE_5 })) {
                        a.history(if back { -1 } else { 1 });
                    }
                });
                DIRTY.set(true);
                LRESULT(1)
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let step = (wp.0 >> 16) as u16 as i16 as f32 / 120.0 * 110.0;
                let side = msg == WM_MOUSEHWHEEL || GetKeyState(VK_SHIFT.0 as i32) < 0;
                with(|a| {
                    if side {
                        a.ui.wheel_x += if msg == WM_MOUSEHWHEEL { step } else { -step };
                    } else {
                        a.ui.wheel += step;
                    }
                });
                DIRTY.set(true);
                done
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let down = |k: VIRTUAL_KEY| GetKeyState(k.0 as i32) < 0;
                let code = code_of(wp.0 as u16, (lp.0 >> 16 & 0xff) as u16, lp.0 >> 24 & 1 != 0);
                let used = with(|a| a.key(VIRTUAL_KEY(wp.0 as u16), down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU), lp.0 >> 30 & 1 != 0, code)).unwrap_or(false);
                DIRTY.set(true);
                if used { done } else { DefWindowProcW(hwnd, msg, wp, lp) }
            }
            WM_SYSCHAR | WM_SYSKEYUP | WM_KEYUP if with(|a| a.sheet.is_some()).unwrap_or(false) => done,
            WM_CHAR => {
                with(|a| a.typed(wp.0 as u16));
                DIRTY.set(true);
                done
            }
            WM_SETCURSOR if lp.0 as u32 & 0xffff == HTCLIENT => {
                let kind = with(|a| a.cursor()).unwrap_or(IDC_ARROW);
                SetCursor(LoadCursorW(None, kind).ok());
                LRESULT(1)
            }
            WM_CLOSE => {
                let _ = ShowWindow(hwnd, SW_HIDE);
                PostQuitMessage(0);
                done
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
