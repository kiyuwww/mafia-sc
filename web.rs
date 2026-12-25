use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::*};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CoTaskMemPWSTR, CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, DOMContentLoadedEventHandler, GetCookiesCompletedHandler,
    NewWindowRequestedEventHandler, ProcessFailedEventHandler, WebMessageReceivedEventHandler,
    WebResourceResponseReceivedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, Result, w};

use crate::api::{Api, Fail, Track};
use crate::player::Phase;
use crate::{store, window};

const PAGE: &str = include_str!("player.html");
const PRESS: &str = include_str!("press.js");
const PAGE_URL: &str = "https://onyx.example/player.html";

const PLAYER_REST: Duration = Duration::from_secs(45);
const PAUSED_REST: Duration = Duration::from_secs(600);
const SITE_REST: Duration = Duration::from_secs(25);
const LAPSE: f64 = 3.5;

type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
    Like(u64),
    Follow(u64),
}

impl What {
    fn is(self, on: bool, method: &str, uri: &str) -> bool {
        let path = uri.split('?').next().unwrap_or("");
        match self {
            What::Like(id) => method == if on { "PUT" } else { "DELETE" } && path.ends_with(&format!("/track_likes/{id}")),
            What::Follow(id) => method == if on { "POST" } else { "DELETE" } && path.ends_with(&format!("/me/followings/{id}")),
        }
    }
}

pub struct Deed {
    pub what: What,
    pub on: bool,
    pub url: String,
    pub done: Box<dyn FnOnce(std::result::Result<(), Fail>) + Send>,
}

enum Cmd {
    Load { generation: u32, track: u64, at: f64, dur: f64 },
    Warm(u64, bool),
    Play,
    Seek(f64),
    Volume,
    Stop,
    Do(Deed),
    Quit,
}

struct Clock {
    at: f64,
    dur: f64,
    seen: Instant,
}

struct Shared {
    generation: AtomicU32,
    phase: AtomicU8,
    want: AtomicBool,
    volume: AtomicU32,
    clock: Mutex<Clock>,
    errors: Mutex<Vec<(u32, Fail)>>,
    pending: AtomicU32,
    open: AtomicBool,
    event: HANDLE,
    wake: Wake,
}
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Shared {
    fn set_phase(&self, p: Phase) {
        if self.phase.swap(p as u8, Relaxed) != p as u8 {
            (self.wake)();
        }
    }
    fn phase(&self) -> Phase {
        Phase::from(self.phase.load(Relaxed))
    }
}

pub struct Web {
    s: Arc<Shared>,
    tx: Sender<Cmd>,
    api: Arc<Api>,
    rest: Option<Receiver<Cmd>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Web {
    pub fn new(api: Arc<Api>, volume: f32, wake: Wake) -> Web {
        let (tx, rx) = channel();
        let s = Arc::new(Shared {
            generation: AtomicU32::new(0),
            phase: AtomicU8::new(Phase::Idle as u8),
            want: AtomicBool::new(false),
            volume: AtomicU32::new(volume.to_bits()),
            clock: Mutex::new(Clock { at: 0.0, dur: 0.0, seen: Instant::now() }),
            errors: Mutex::new(Vec::new()),
            pending: AtomicU32::new(0),
            open: AtomicBool::new(false),
            event: unsafe { CreateEventW(None, false, false, None) }.unwrap_or_default(),
            wake,
        });
        Web { s, tx, api, rest: Some(rx), thread: None }
    }

    fn send(&mut self, cmd: Cmd) {
        if let Some(rx) = self.rest.take() {
            let (s, api) = (self.s.clone(), self.api.clone());
            self.thread = std::thread::Builder::new().name("web".into()).spawn(move || run(s, rx, api)).ok();
        }
        let _ = self.tx.send(cmd);
        unsafe {
            let _ = SetEvent(self.s.event);
        }
    }

    pub fn load(&mut self, generation: u32, t: &Track, at: f64, play: bool) {
        let dur = t.dur as f64 / 1000.0;
        self.s.want.store(play, Relaxed);
        self.s.generation.store(generation, Relaxed);
        *self.s.clock.lock().unwrap() = Clock { at, dur, seen: Instant::now() };
        self.s.set_phase(Phase::Loading);
        self.send(Cmd::Load { generation, track: t.id, at, dur });
    }
    pub fn warm(&mut self, track: u64, deep: bool) {
        self.send(Cmd::Warm(track, deep));
    }
    pub fn is_open(&self) -> bool {
        self.s.open.load(Relaxed)
    }
    pub fn stop(&mut self) {
        self.s.want.store(false, Relaxed);
        self.s.phase.store(Phase::Idle as u8, Relaxed);
        self.send(Cmd::Stop);
    }
    pub fn play(&mut self, on: bool) {
        let at = self.position();
        let mut clock = self.s.clock.lock().unwrap();
        (clock.at, clock.seen) = (at, Instant::now());
        drop(clock);
        self.s.want.store(on, Relaxed);
        self.send(Cmd::Play);
    }
    pub fn seek(&mut self, at: f64) {
        let mut clock = self.s.clock.lock().unwrap();
        (clock.at, clock.seen) = (at, Instant::now());
        drop(clock);
        self.send(Cmd::Seek(at));
    }
    pub fn set_volume(&mut self, v: f32) {
        self.s.volume.store(v.to_bits(), Relaxed);
        if self.rest.is_none() {
            self.send(Cmd::Volume);
        }
    }
    pub fn act(&mut self, mut deed: Deed) {
        self.s.pending.fetch_add(1, AcqRel);
        let (s, done) = (self.s.clone(), deed.done);
        deed.done = Box::new(move |out| {
            done(out);
            s.pending.fetch_sub(1, AcqRel);
        });
        self.send(Cmd::Do(deed));
    }

    pub fn playing(&self) -> bool {
        self.s.want.load(Relaxed)
    }
    pub fn phase(&self) -> Phase {
        self.s.phase()
    }
    pub fn generation(&self) -> u32 {
        self.s.generation.load(Relaxed)
    }
    pub fn position(&self) -> f64 {
        let clock = self.s.clock.lock().unwrap();
        let run = self.playing() && self.phase() == Phase::Playing;
        let ahead = if run { clock.seen.elapsed().as_secs_f64().min(LAPSE) } else { 0.0 };
        (clock.at + ahead).clamp(0.0, clock.dur.max(0.0))
    }
    pub fn take_errors(&self) -> Vec<(u32, Fail)> {
        std::mem::take(&mut self.s.errors.lock().unwrap())
    }

    pub fn finish(&mut self) {
        let begin = Instant::now();
        while self.s.pending.load(Acquire) > 0 && begin.elapsed() < Duration::from_secs(12) {
            std::thread::sleep(Duration::from_millis(50));
        }
        self.quit();
    }

    pub fn quit(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.send(Cmd::Quit);
            let begin = Instant::now();
            while !thread.is_finished() && begin.elapsed() < Duration::from_millis(1500) {
                std::thread::sleep(Duration::from_millis(10));
            }
            let (tx, rx) = channel();
            (self.tx, self.rest) = (tx, Some(rx));
        }
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        self.quit();
    }
}

pub fn options() -> ICoreWebView2EnvironmentOptions {
    let o = CoreWebView2EnvironmentOptions::default();
    unsafe {
        o.set_additional_browser_arguments(
            "--autoplay-policy=no-user-gesture-required --disable-features=HardwareMediaKeyHandling".into(),
        );
    }
    o.into()
}

pub fn profile() -> CoTaskMemPWSTR<'static> {
    CoTaskMemPWSTR::from(store::dir().join("login").to_string_lossy().as_ref())
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Slot {
    Player,
    Site,
}

enum Note {
    Env(Result<ICoreWebView2Environment>),
    View(Slot, Result<ICoreWebView2Controller>),
    Said(Slot, Value),
    Known(bool),
    SiteLoaded,
    Response(String, String, i32),
    Closed,
    Crashed,
}

thread_local! {
    static NOTES: RefCell<Vec<Note>> = const { RefCell::new(Vec::new()) };
}

fn note(n: Note) {
    NOTES.with_borrow_mut(|v| v.push(n));
}

struct View {
    hwnd: HWND,
    controller: ICoreWebView2Controller,
    view: ICoreWebView2,
}

impl View {
    fn run(&self, js: &str) {
        unsafe {
            let _ = self.view.ExecuteScript(&HSTRING::from(js), None);
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        unsafe {
            let _ = self.controller.Close();
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

struct Current {
    generation: u32,
    track: u64,
    dur: f64,
    since: Instant,
}

struct Running {
    deed: Deed,
    begin: Instant,
    pressed: bool,
    shown: bool,
}

struct Engine {
    s: Arc<Shared>,
    api: Arc<Api>,
    env: Option<ICoreWebView2Environment>,
    asked: bool,
    making: Vec<Slot>,
    player: Option<View>,
    listening: bool,
    site: Option<View>,
    site_known: bool,
    current: Option<Current>,
    warm: Option<(u64, bool)>,
    warming: Option<Instant>,
    kept: bool,
    deeds: VecDeque<Deed>,
    running: Option<Running>,
    player_used: Instant,
    site_used: Instant,
    crashed: Option<Instant>,
}

fn run(s: Arc<Shared>, rx: Receiver<Cmd>, api: Arc<Api>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let instance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            lpszClassName: w!("OnyxWeb"),
            hIcon: window::app_icon(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        });
    }
    let now = Instant::now();
    let mut e = Engine {
        s,
        api,
        env: None,
        asked: false,
        making: Vec::new(),
        player: None,
        listening: false,
        site: None,
        site_known: false,
        current: None,
        warm: None,
        warming: None,
        kept: false,
        deeds: VecDeque::new(),
        running: None,
        player_used: now,
        site_used: now,
        crashed: None,
    };
    loop {
        while let Ok(cmd) = rx.try_recv() {
            if matches!(cmd, Cmd::Quit) {
                return;
            }
            e.obey(cmd);
        }
        for n in NOTES.take() {
            e.hear(n);
        }
        e.keep_time();
        let busy = e.env.is_some() || e.asked;
        unsafe {
            let pause = if busy { 200 } else { INFINITE };
            MsgWaitForMultipleObjectsEx(Some(&[e.s.event]), pause, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => {
            note(Note::Closed);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn hide_aside(hwnd: HWND, size: (i32, i32)) {
    unsafe {
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN) - size.0 - 300, GetSystemMetrics(SM_YVIRTUALSCREEN) - size.1 - 300);
        let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), x, y, size.0, size.1, SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED);
    }
}

fn size_of_slot(slot: Slot) -> (i32, i32) {
    match slot {
        Slot::Player => (300, 20),
        Slot::Site => (1200, 900),
    }
}

impl Engine {
    fn obey(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Load { generation, track, at, dur } => {
                self.current = Some(Current { generation, track, dur, since: Instant::now() });
                self.warm = None;
                self.kept = false;
                self.need(Slot::Player);
                self.show_player(true);
                if self.listening {
                    self.start(at);
                }
            }
            Cmd::Warm(track, deep) => {
                self.warm = Some((track, deep));
                self.need(Slot::Player);
                if self.listening {
                    self.start_warming();
                }
            }
            Cmd::Play => {
                let on = self.s.want.load(Relaxed);
                let Some(c) = &mut self.current else { return };
                c.since = Instant::now();
                if self.player.is_none() && on {
                    self.s.set_phase(Phase::Loading);
                    self.need(Slot::Player);
                } else {
                    self.order(if on { "play()" } else { "pause()" });
                }
            }
            Cmd::Seek(at) => {
                if let Some(c) = &mut self.current {
                    c.since = Instant::now();
                }
                self.order(&format!("seek({})", (at * 1000.0) as u64));
            }
            Cmd::Volume => self.order(&format!("volume({})", self.volume())),
            Cmd::Stop => {
                self.current = None;
                self.order("pause()");
            }
            Cmd::Do(deed) => {
                self.deeds.push_back(deed);
                self.next_deed();
            }
            Cmd::Quit => {}
        }
        self.player_used = Instant::now();
    }

    fn show_player(&self, on: bool) {
        if let Some(p) = &self.player {
            let mut now = Default::default();
            unsafe {
                if p.controller.IsVisible(&mut now).is_ok() && now.as_bool() != on {
                    let _ = p.controller.SetIsVisible(on);
                }
            }
        }
    }

    fn order(&self, js: &str) {
        if let Some(p) = self.player.as_ref().filter(|_| self.listening) {
            p.run(js);
        }
    }
    fn volume(&self) -> f32 {
        let v = f32::from_bits(self.s.volume.load(Relaxed)).clamp(0.0, 1.0);
        v * v * 100.0
    }
    fn start_warming(&mut self) {
        if let Some((track, deep)) = self.warm.take() {
            self.warming = Some(Instant::now());
            self.kept = true;
            self.show_player(true);
            self.order(&format!("warm({track},{deep})"));
        }
    }
    fn start(&self, at: f64) {
        if let Some(c) = &self.current {
            let play = self.s.want.load(Relaxed);
            self.order(&format!("load({},{},{},{play},{})", c.generation, c.track, (at * 1000.0) as u64, self.volume()));
        }
    }

    fn need(&mut self, slot: Slot) {
        let there = match slot {
            Slot::Player => self.player.is_some(),
            Slot::Site => self.site.is_some(),
        };
        if there || self.making.contains(&slot) {
            return;
        }
        self.making.push(slot);
        if let Some(env) = self.env.clone() {
            self.make(&env, slot);
        } else if !self.asked {
            self.asked = true;
            let made = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(|hr, env| {
                note(Note::Env(hr.and_then(|()| env.ok_or(E_FAIL.into()))));
                Ok(())
            }));
            let r = unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), *profile().as_ref().as_pcwstr(), &options(), &made) };
            if let Err(e) = r {
                note(Note::Env(Err(e)));
            }
        }
    }

    fn make(&mut self, env: &ICoreWebView2Environment, slot: Slot) {
        let size = size_of_slot(slot);
        let r = (|| -> Result<()> {
            unsafe {
                let instance: HINSTANCE = GetModuleHandleW(None)?.into();
                let style = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
                let hwnd = CreateWindowExW(style, w!("OnyxWeb"), w!("SoundCloud"), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)?;
                hide_aside(hwnd, size);
                let made = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |hr, c| {
                    note(Note::View(slot, hr.and_then(|()| c.ok_or(E_FAIL.into()))));
                    Ok(())
                }));
                env.CreateCoreWebView2Controller(hwnd, &made)
            }
        })();
        if let Err(e) = r {
            note(Note::View(slot, Err(e)));
        }
    }

    fn dress(&mut self, slot: Slot, controller: ICoreWebView2Controller) -> Result<()> {
        unsafe {
            let mut hwnd = HWND::default();
            controller.ParentWindow(&mut hwnd)?;
            let view = controller.CoreWebView2()?;
            let page = View { hwnd, controller, view: view.clone() };
            let (w, h) = size_of_slot(slot);
            page.controller.SetBounds(RECT { left: 0, top: 0, right: w, bottom: h })?;
            let mut token = 0;
            let popup = NewWindowRequestedEventHandler::create(Box::new(|_, a| a.map_or(Ok(()), |a| a.SetHandled(true))));
            view.add_NewWindowRequested(&popup, &mut token)?;
            let failed = ProcessFailedEventHandler::create(Box::new(|_, a| {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                if let Some(a) = a {
                    a.ProcessFailedKind(&mut kind)?;
                }
                if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
                    note(Note::Crashed);
                }
                Ok(())
            }));
            view.add_ProcessFailed(&failed, &mut token)?;
            let said = WebMessageReceivedEventHandler::create(Box::new(move |_, a| {
                if let Some(a) = a {
                    let mut text = PWSTR::null();
                    a.WebMessageAsJson(&mut text)?;
                    if let Ok(v) = serde_json::from_str(&take_pwstr(text)) {
                        note(Note::Said(slot, v));
                    }
                }
                Ok(())
            }));
            view.add_WebMessageReceived(&said, &mut token)?;

            match slot {
                Slot::Player => {
                    let folder = store::dir().join("web");
                    let _ = std::fs::create_dir_all(&folder);
                    let _ = std::fs::write(folder.join("player.html"), PAGE);
                    view.cast::<ICoreWebView2_3>()?.SetVirtualHostNameToFolderMapping(
                        w!("onyx.example"),
                        &HSTRING::from(folder.as_os_str()),
                        COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY_CORS,
                    )?;
                    self.listening = false;
                    view.Navigate(&HSTRING::from(PAGE_URL))?;
                    self.player = Some(page);
                }
                Slot::Site => {
                    view.cast::<ICoreWebView2_8>()?.SetIsMuted(true)?;
                    let answered = WebResourceResponseReceivedEventHandler::create(Box::new(|_, a| {
                        let Some(a) = a else { return Ok(()) };
                        let (mut uri, mut method, mut code) = (PWSTR::null(), PWSTR::null(), 0);
                        let request = a.Request()?;
                        request.Method(&mut method)?;
                        let method = take_pwstr(method);
                        if method == "PUT" || method == "POST" || method == "DELETE" {
                            request.Uri(&mut uri)?;
                            a.Response()?.StatusCode(&mut code)?;
                            note(Note::Response(method, take_pwstr(uri), code));
                        }
                        Ok(())
                    }));
                    let second = view.cast::<ICoreWebView2_2>()?;
                    second.add_WebResourceResponseReceived(&answered, &mut token)?;
                    let loaded = DOMContentLoadedEventHandler::create(Box::new(|_, _| {
                        note(Note::SiteLoaded);
                        Ok(())
                    }));
                    second.add_DOMContentLoaded(&loaded, &mut token)?;
                    #[cfg(test)]
                    tests::intercept(self.env.as_ref().unwrap(), &view)?;
                    let found = GetCookiesCompletedHandler::create(Box::new(|hr, list| {
                        let mut known = false;
                        if let (Ok(()), Some(list)) = (hr, list) {
                            let mut count = 0;
                            list.Count(&mut count)?;
                            for i in 0..count {
                                let mut name = PWSTR::null();
                                list.GetValueAtIndex(i)?.Name(&mut name)?;
                                known |= take_pwstr(name) == "oauth_token";
                            }
                        }
                        note(Note::Known(known));
                        Ok(())
                    }));
                    second.CookieManager()?.GetCookies(w!("https://soundcloud.com"), &found)?;
                    self.site_known = false;
                    self.site = Some(page);
                }
            }
        }
        Ok(())
    }

    fn restore_session(&self) -> Result<()> {
        let token = self.api.session.read().unwrap().token.clone();
        let (Some(site), Some(token)) = (&self.site, token) else { return Ok(()) };
        unsafe {
            let jar = site.view.cast::<ICoreWebView2_2>()?.CookieManager()?;
            let cookie = jar.CreateCookie(w!("oauth_token"), &HSTRING::from(token), w!(".soundcloud.com"), w!("/"))?;
            cookie.SetIsSecure(true)?;
            jar.AddOrUpdateCookie(&cookie)
        }
    }

    fn hear(&mut self, n: Note) {
        match n {
            Note::Env(Ok(env)) => {
                self.asked = false;
                self.env = Some(env.clone());
                for slot in self.making.clone() {
                    self.make(&env, slot);
                }
            }
            Note::Env(Err(_)) => {
                self.asked = false;
                self.making.clear();
                self.no_browser();
            }
            Note::View(slot, made) => {
                self.making.retain(|s| *s != slot);
                if made.and_then(|c| self.dress(slot, c)).is_err() {
                    self.no_browser();
                }
            }
            Note::Said(Slot::Player, v) => self.player_said(&v),
            Note::Said(Slot::Site, v) => self.site_said(&v),
            Note::Known(known) => {
                if !known {
                    let _ = self.restore_session();
                }
                self.site_known = true;
                self.open_deed();
            }
            Note::SiteLoaded => {
                if let (Some(r), Some(site)) = (&self.running, &self.site) {
                    let kind = if matches!(r.deed.what, What::Like(_)) { "like" } else { "follow" };
                    site.run(&format!("{}('{kind}',{})", PRESS.trim_end(), r.deed.on));
                }
            }
            Note::Response(method, uri, code) => self.answered(&method, &uri, code),
            Note::Closed => {
                if self.running.as_ref().is_some_and(|r| r.shown) {
                    self.finish(Err(Fail::Check));
                }
            }
            Note::Crashed => {
                let again = self.crashed.is_none_or(|t| t.elapsed() > Duration::from_secs(60));
                self.crashed = Some(Instant::now());
                self.player = None;
                self.listening = false;
                self.site = None;
                self.env = None;
                if self.running.is_some() {
                    self.finish(Err(Fail::Bad));
                }
                if self.current.is_some() {
                    if again {
                        self.s.set_phase(Phase::Loading);
                        self.need(Slot::Player);
                    } else {
                        self.failed(Fail::Drm);
                    }
                }
            }
        }
    }

    fn no_browser(&mut self) {
        if self.current.is_some() {
            self.failed(Fail::NoBrowser);
        }
        if let Some(r) = self.running.take() {
            (r.deed.done)(Err(Fail::NoBrowser));
        }
        for d in self.deeds.drain(..) {
            (d.done)(Err(Fail::NoBrowser));
        }
    }

    fn failed(&mut self, why: Fail) {
        if let Some(c) = self.current.take() {
            self.order("pause()");
            self.s.phase.store(Phase::Idle as u8, Relaxed);
            self.s.errors.lock().unwrap().push((c.generation, why));
            (self.s.wake)();
        }
    }

    fn player_said(&mut self, v: &Value) {
        let word = v.get(0).and_then(Value::as_str).unwrap_or("");
        if word == "up" {
            self.listening = true;
            if self.current.is_some() {
                let at = self.s.clock.lock().unwrap().at;
                self.start(at);
            }
            self.start_warming();
            return;
        }
        if word == "warmed" {
            self.warming = None;
            if self.current.is_none() {
                self.show_player(false);
            }
            return;
        }
        let Some(c) = &mut self.current else { return };
        if v.get(1).and_then(Value::as_u64) != Some(c.generation as u64) || self.s.generation.load(Relaxed) != c.generation {
            return;
        }
        match word {
            "at" => {
                let at = v.get(2).and_then(Value::as_f64).unwrap_or(0.0) / 1000.0;
                c.since = Instant::now();
                let mut clock = self.s.clock.lock().unwrap();
                let shown = clock.at + clock.seen.elapsed().as_secs_f64().min(LAPSE);
                let first = self.s.phase() != Phase::Playing;
                *clock = Clock { at: if first || (shown - at).abs() > 0.15 { at } else { shown }, dur: c.dur, seen: Instant::now() };
                drop(clock);
                self.s.set_phase(Phase::Playing);
                if self.warming.is_none_or(|t| t.elapsed() > Duration::from_secs(12)) {
                    self.show_player(false);
                }
            }
            "end" => {
                self.current = None;
                self.s.set_phase(Phase::Ended);
            }
            "error" => self.failed(Fail::Drm),
            _ => {}
        }
    }

    fn next_deed(&mut self) {
        while self.running.is_none()
            && let Some(deed) = self.deeds.pop_front()
        {
            if !deed.url.starts_with("https://soundcloud.com/") {
                (deed.done)(Err(Fail::Bad));
                continue;
            }
            self.running = Some(Running { deed, begin: Instant::now(), pressed: false, shown: false });
            self.need(Slot::Site);
            self.open_deed();
        }
    }

    fn open_deed(&mut self) {
        if let (Some(r), Some(site), true) = (&mut self.running, &self.site, self.site_known) {
            r.begin = Instant::now();
            unsafe {
                let _ = site.view.Navigate(&HSTRING::from(r.deed.url.as_str()));
            }
        }
    }

    fn site_said(&mut self, v: &Value) {
        let Some(r) = &mut self.running else { return };
        match v.get(0).and_then(Value::as_str) {
            Some("pressed") => r.pressed = true,
            Some("already") => self.finish(Ok(())),
            Some("kept") if !r.shown || v.get(1).and_then(Value::as_str) == Some("new") => self.finish(Ok(())),
            Some("signed-out") if !r.shown => self.finish(Err(Fail::Auth)),
            Some(word @ ("missing" | "refused")) if !r.shown => {
                log(&format!("{word} {:?} {}", r.deed.what, v.get(1).unwrap_or(&Value::Null)));
                let title = match r.deed.what {
                    What::Like(_) if r.deed.on => w!("Отметьте трек сердечком на этой странице"),
                    What::Follow(_) if r.deed.on => w!("Нажмите Follow на этой странице"),
                    _ => w!("Снимите отметку на этой странице"),
                };
                self.show_site(title);
            }
            _ => {}
        }
    }

    fn answered(&mut self, method: &str, uri: &str, code: i32) {
        let Some(r) = &mut self.running else { return };
        let fresh = r.pressed && code == 403 && uri.starts_with("https://graph.soundcloud.com/");
        if !fresh && !r.deed.what.is(r.deed.on, method, uri) {
            return;
        }
        match code {
            200..=299 => self.finish(Ok(())),
            401 => self.finish(Err(Fail::Auth)),
            403 if !r.shown => self.show_site(w!("SoundCloud просит подтвердить, что вы не робот")),
            403 => {}
            _ => self.finish(Err(Fail::Status(code as u16))),
        }
    }

    fn show_site(&mut self, title: PCWSTR) {
        let (Some(site), Some(r)) = (&self.site, &mut self.running) else { return };
        r.shown = true;
        r.begin = Instant::now();
        unsafe {
            let (w, h) = (1200.min(GetSystemMetrics(SM_CXSCREEN) * 9 / 10), 900.min(GetSystemMetrics(SM_CYSCREEN) * 9 / 10));
            SetWindowLongPtrW(site.hwnd, GWL_STYLE, (WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN).0 as isize);
            SetWindowLongPtrW(site.hwnd, GWL_EXSTYLE, 0);
            let _ = SetWindowTextW(site.hwnd, title);
            window::dark_frame(site.hwnd);
            let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - w) / 2, (GetSystemMetrics(SM_CYSCREEN) - h) / 2);
            let _ = SetWindowPos(site.hwnd, Some(HWND_TOP), x, y, w, h, SWP_FRAMECHANGED | SWP_SHOWWINDOW);
            let mut b = RECT::default();
            let _ = GetClientRect(site.hwnd, &mut b);
            let _ = site.controller.SetBounds(b);
            let _ = site.controller.NotifyParentWindowPositionChanged();
            let _ = SetForegroundWindow(site.hwnd);
        }
    }

    fn finish(&mut self, out: std::result::Result<(), Fail>) {
        let Some(r) = self.running.take() else { return };
        if r.shown {
            self.site = None;
        }
        self.site_used = Instant::now();
        (r.deed.done)(out);
        self.next_deed();
    }

    fn keep_time(&mut self) {
        let playing = self.s.want.load(Relaxed);
        if let Some(c) = &self.current {
            let quiet = c.since.elapsed();
            if playing && self.s.phase() == Phase::Loading && quiet > Duration::from_secs(20) {
                self.failed(Fail::Drm);
            } else if playing && self.s.phase() == Phase::Playing && quiet.as_secs_f64() > LAPSE {
                let mut clock = self.s.clock.lock().unwrap();
                clock.at += LAPSE;
                clock.seen = Instant::now();
                drop(clock);
                self.s.set_phase(Phase::Loading);
                self.show_player(true);
                self.order("nudge()");
            }
        }
        if let Some(r) = &self.running {
            let patience = if r.shown { 240 } else { 25 };
            if r.begin.elapsed() > Duration::from_secs(patience) {
                self.finish(Err(if r.shown { Fail::Check } else { Fail::Offline }));
            }
        }
        if self.current.is_some() && playing {
            self.player_used = Instant::now();
        }
        let rest = if self.current.is_some() || self.kept { PAUSED_REST } else { PLAYER_REST };
        if self.player.is_some() && self.player_used.elapsed() > rest {
            self.player = None;
            self.listening = false;
            self.kept = false;
            self.warm = None;
        }
        if self.site.is_some() && self.running.is_none() && self.site_used.elapsed() > SITE_REST {
            self.site = None;
        }
        self.s.open.store(self.player.is_some(), Relaxed);
        if self.player.is_none() && self.site.is_none() && self.making.is_empty() {
            self.env = None;
        }
    }
}

fn log(line: &str) {
    use std::io::Write;
    let path = store::dir().join("web.log");
    let grown = std::fs::metadata(&path).is_ok_and(|m| m.len() > 64 * 1024);
    let file = std::fs::OpenOptions::new().create(true).append(!grown).write(true).truncate(grown).open(path);
    if let Ok(mut file) = file {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let _ = writeln!(file, "{secs} {line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait<T>(secs: u64, mut f: impl FnMut() -> Option<T>) -> Option<T> {
        let begin = Instant::now();
        while begin.elapsed() < Duration::from_secs(secs) {
            if let Some(x) = f() {
                return Some(x);
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        None
    }

    pub fn intercept(env: &ICoreWebView2Environment, view: &ICoreWebView2) -> Result<()> {
        use webview2_com::WebResourceRequestedEventHandler;
        use windows::Win32::UI::Shell::SHCreateMemStream;
        let Ok(mode) = std::env::var("ONYX_FAKE") else { return Ok(()) };
        let env = env.clone();
        unsafe {
            view.AddWebResourceRequestedFilter(w!("https://graph.soundcloud.com/*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
            let asked = WebResourceRequestedEventHandler::create(Box::new(move |_, a| {
                let a = a.unwrap();
                let mut body = Vec::new();
                if let Ok(content) = a.Request()?.Content() {
                    let mut part = [0u8; 4096];
                    loop {
                        let mut got = 0;
                        let _ = content.Read(part.as_mut_ptr().cast(), part.len() as u32, Some(&mut got));
                        if got == 0 {
                            break;
                        }
                        body.extend_from_slice(&part[..got as usize]);
                    }
                    let _ = content.Seek(0, STREAM_SEEK_SET, None);
                }
                if String::from_utf8_lossy(&body).contains("ToggleTrackLike") {
                    println!("intercepted a like, mode {mode}");
                    let (code, text) = match mode.as_str() {
                        "refuse" => (500, r#"{"errors":[{"message":"no"}]}"#),
                        _ => (200, r#"{"data":{"__typename":"Mutation","likeTrack":{"__typename":"Like"}}}"#),
                    };
                    let stream = SHCreateMemStream(Some(text.as_bytes()));
                    let head = w!("content-type: application/json\r\naccess-control-allow-origin: https://soundcloud.com\r\naccess-control-allow-credentials: true");
                    let reply = env.CreateWebResourceResponse(stream.as_ref(), code, w!("Test"), head)?;
                    a.SetResponse(&reply)?;
                }
                Ok(())
            }));
            let mut token = 0;
            view.add_WebResourceRequested(&asked, &mut token)
        }
    }

    #[test]
    #[ignore]
    fn signed_in_like_is_pressed_and_kept() {
        let mode = std::env::var("ONYX_FAKE").unwrap_or_default();
        assert!(mode == "accept" || mode == "refuse", "not touching a real account");
        let expected = if mode == "accept" { Ok(()) } else { Err(Fail::Check) };
        let (id, url) = (std::env::var("TRACK").unwrap().parse().unwrap(), std::env::var("URL").unwrap());
        let mut web = Web::new(Arc::new(Api::new(Default::default())), 0.0, Arc::new(|| {}));
        let (tx, rx) = channel();
        for round in 0..if mode == "accept" { 2 } else { 1 } {
            let (tx, begin) = (tx.clone(), Instant::now());
            web.act(Deed { what: What::Like(id), on: true, url: url.clone(), done: Box::new(move |r| tx.send(r).unwrap()) });
            let out = rx.recv_timeout(Duration::from_secs(40)).unwrap();
            println!("round {round}: {out:?} after {:?}", begin.elapsed());
            assert_eq!(out, expected);
        }
    }

    #[test]
    fn only_the_right_request_counts() {
        let like = What::Like(12);
        assert!(like.is(true, "PUT", "https://api-v2.soundcloud.com/users/5/track_likes/12?client_id=x"));
        assert!(!like.is(true, "PUT", "https://api-v2.soundcloud.com/users/5/track_likes/123?client_id=x"));
        assert!(!like.is(true, "POST", "https://api-v2.soundcloud.com/users/5/track_likes/12"));
        assert!(What::Follow(7).is(true, "POST", "https://api-v2.soundcloud.com/me/followings/7?app_version=1"));
        assert!(like.is(false, "DELETE", "https://api-v2.soundcloud.com/users/5/track_likes/12"));
    }

    #[test]
    #[ignore]
    fn live_protected_track_plays() {
        let api = Arc::new(Api::new(Default::default()));
        let track = api.track(2436052794).unwrap();
        assert!(track.locked());
        let mut web = Web::new(api, 0.0, Arc::new(|| {}));
        let begin = Instant::now();
        web.load(1, &track, 60.0, true);
        wait(20, || (web.phase() == Phase::Playing).then_some(())).expect("no sound");
        println!("cold start at 60 s: {:?}, position {:.2}", begin.elapsed(), web.position());
        assert!((59.0..64.0).contains(&web.position()));
        std::thread::sleep(Duration::from_millis(1500));
        assert!((60.5..66.0).contains(&web.position()), "{}", web.position());

        web.seek(200.0);
        std::thread::sleep(Duration::from_millis(1800));
        assert!((200.3..203.0).contains(&web.position()), "{}", web.position());

        web.play(false);
        std::thread::sleep(Duration::from_millis(300));
        let held = web.position();
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(held, web.position());
        web.play(true);
        std::thread::sleep(Duration::from_millis(1200));
        assert!(web.position() > held + 0.5);

        web.seek(track.dur as f64 / 1000.0 - 2.0);
        wait(8, || (web.phase() == Phase::Ended).then_some(())).expect("no end");
        let begin = Instant::now();
        web.load(2, &track, 0.0, true);
        wait(10, || (web.phase() == Phase::Playing).then_some(())).expect("no second start");
        println!("warm start: {:?}, position {:.2}", begin.elapsed(), web.position());
        assert!(web.position() < 2.0 && web.take_errors().is_empty());
    }

    #[test]
    #[ignore]
    fn live_like_needs_an_account() {
        let mut web = Web::new(Arc::new(Api::new(Default::default())), 0.0, Arc::new(|| {}));
        let (tx, rx) = channel();
        for (what, url) in [(What::Like(2436052794), "https://soundcloud.com/bonobo/vakata-1"), (What::Follow(8962073), "https://soundcloud.com/bonobo")] {
            let tx = tx.clone();
            web.act(Deed { what, on: true, url: url.into(), done: Box::new(move |r| tx.send((what, r)).unwrap()) });
        }
        for _ in 0..2 {
            let begin = Instant::now();
            let (what, out) = rx.recv_timeout(Duration::from_secs(30)).unwrap();
            println!("{what:?}: {out:?} after {:?}", begin.elapsed());
            assert_eq!(out, Err(Fail::Auth));
        }
    }

    #[test]
    #[ignore]
    fn live_protected_album() {
        let api = Arc::new(Api::new(Default::default()));
        let list: Vec<_> = api.tracks_page("/users/8962073/toptracks?limit=50").unwrap().items.into_iter().filter(|t| t.locked()).take(6).collect();
        let mut web = Web::new(api, 0.0, Arc::new(|| {}));
        for (i, t) in list.iter().enumerate() {
            let begin = Instant::now();
            web.load(i as u32 + 1, t, 0.0, true);
            wait(20, || (web.phase() == Phase::Playing).then_some(())).expect("no sound");
            println!("{} {:?}", t.title, begin.elapsed());
            if let Some(next) = list.get(i + 1) {
                web.warm(next.id, true);
            }
            std::thread::sleep(Duration::from_millis(4500));
        }
    }

    #[test]
    #[ignore]
    fn live_impatient_skipping_still_plays() {
        let api = Arc::new(Api::new(Default::default()));
        let list: Vec<_> = api.tracks_page("/users/8962073/toptracks?limit=50").unwrap().items.into_iter().filter(|t| t.locked()).take(4).collect();
        let mut web = Web::new(api, 0.0, Arc::new(|| {}));
        web.load(1, &list[0], 0.0, true);
        wait(20, || (web.phase() == Phase::Playing).then_some(())).expect("no sound");
        std::thread::sleep(Duration::from_millis(3000));
        let gap = || std::thread::sleep(Duration::from_millis(90));
        web.stop();
        gap();
        web.load(2, &list[1], 0.0, true);
        gap();
        web.stop();
        gap();
        web.load(3, &list[2], 0.0, true);
        gap();
        web.stop();
        std::thread::sleep(Duration::from_millis(350));
        web.load(4, &list[2], 0.0, true);
        let begin = Instant::now();
        let mut line = String::new();
        while begin.elapsed() < Duration::from_secs(14) {
            std::thread::sleep(Duration::from_millis(1000));
            line += &format!("{:.1}{} ", web.position(), if web.phase() == Phase::Playing { "" } else { "?" });
        }
        println!("{line}");
        assert!(web.phase() == Phase::Playing && web.position() > 8.0);
    }
}
