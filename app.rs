use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::api::{self, Api, Card, Fail, Page as Batch, Post, Res, Set, SetId, Shelf, Track, User, link_of};
use crate::field::{self, Field};
use crate::gfx::{FxMap, Gfx, R};
use crate::images::Images;
use crate::hotkeys::{self, Action, Code, Keys, Listener};
use crate::login::{self, Outcome};
use crate::player::{Phase, Player};
use crate::settings::Sheet;
use crate::smtc::{Key, Media};
use crate::store::{self, State};
use crate::ui::{SHIELD, Scroll, Ui, id};
use crate::web::{Deed, What};

pub type Msg = Box<dyn FnOnce(&mut App) + Send>;
type Job = Box<dyn FnOnce(&Api) + Send>;

pub enum WinCmd {
    Minimize,
    Maximize,
    Close,
    Title(String),
    Front,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Route {
    Home,
    Feed,
    Likes,
    Library,
    Following,
    History,
    Find(u8, String),
    Set(SetId),
    User(u64, u8),
    Settings,
}

#[derive(Default, Clone)]
pub enum Head {
    #[default]
    None,
    Set(Arc<Set>),
}

#[derive(Default)]
pub struct Page {
    pub loading: bool,
    pub loaded: Option<Instant>,
    pub err: Option<Fail>,
    pub head: Head,
    pub shelves: Vec<Rc<Shelf>>,
    pub posts: Vec<Post>,
    pub tracks: Vec<Arc<Track>>,
    pub sets: Vec<Arc<Set>>,
    pub users: Vec<Arc<User>>,
    pub next: Option<String>,
    pause: Option<Instant>,
    pub scroll: Scroll,
}

#[derive(Default)]
struct Loaded {
    head: Head,
    shelves: Vec<Shelf>,
    posts: Vec<Post>,
    tracks: Vec<Arc<Track>>,
    sets: Vec<Arc<Set>>,
    users: Vec<Arc<User>>,
    next: Option<String>,
}

impl From<Batch<Arc<Track>>> for Loaded {
    fn from(b: Batch<Arc<Track>>) -> Self {
        Loaded { tracks: b.items, next: b.next, ..Default::default() }
    }
}
impl From<Batch<Post>> for Loaded {
    fn from(b: Batch<Post>) -> Self {
        Loaded { posts: b.items, next: b.next, ..Default::default() }
    }
}
impl From<Batch<Arc<Set>>> for Loaded {
    fn from(b: Batch<Arc<Set>>) -> Self {
        Loaded { sets: b.items, next: b.next, ..Default::default() }
    }
}
impl From<Batch<Arc<User>>> for Loaded {
    fn from(b: Batch<Arc<User>>) -> Self {
        Loaded { users: b.items, next: b.next, ..Default::default() }
    }
}

#[derive(Default)]
pub struct Queue {
    pub items: Vec<Arc<Track>>,
    pub at: usize,
    pub shuffle: bool,
    pub repeat: u8,
    pub more: Option<String>,
    pub fetching: bool,
    order: Vec<u64>,
    born: u32,
}

impl Queue {
    pub fn current(&self) -> Option<&Arc<Track>> {
        self.items.get(self.at)
    }
    fn extend(&mut self, fresh: Vec<Arc<Track>>) {
        if self.shuffle {
            self.order.extend(fresh.iter().map(|t| t.id));
        }
        self.items.extend(fresh);
        if self.shuffle {
            self.mix(self.at + 2);
        }
    }
    fn insert(&mut self, at: usize, t: Arc<Track>) {
        if self.shuffle {
            let after = self.current().filter(|_| at < self.items.len()).and_then(|c| self.order.iter().position(|id| *id == c.id));
            self.order.insert(after.map_or(self.order.len(), |i| i + 1), t.id);
        }
        self.items.insert(at.min(self.items.len()), t);
    }
    fn follow(&self) -> Option<usize> {
        match self.repeat {
            2 => Some(self.at),
            _ if self.at + 1 < self.items.len() => Some(self.at + 1),
            1 if !self.items.is_empty() => Some(0),
            _ => None,
        }
    }
    fn toggle_shuffle(&mut self) {
        self.shuffle = !self.shuffle;
        if self.shuffle {
            self.order = self.items.iter().map(|t| t.id).collect();
            self.mix(self.at + 1);
        } else if let Some(cur) = self.current().map(|t| t.id) {
            let place: HashMap<u64, usize> = self.order.iter().enumerate().map(|(i, id)| (*id, i)).collect();
            self.items.sort_by_key(|t| place.get(&t.id).copied().unwrap_or(usize::MAX));
            self.at = self.items.iter().position(|t| t.id == cur).unwrap_or(0);
        }
    }
    fn mix(&mut self, from: usize) {
        let mut seed = clock();
        let from = from.min(self.items.len());
        let rest = &mut self.items[from..];
        for i in (1..rest.len()).rev() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            rest.swap(i, (seed % (i as u64 + 1)) as usize);
        }
    }
}

pub fn clock() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64 | 1)
}

#[derive(Clone)]
pub enum Act {
    PlayNext(Arc<Track>),
    Enqueue(Arc<Track>),
    Like(Arc<Track>),
    User(u64),
    Copy(String),
    Open(String),
    Unqueue(usize),
    Logout,
}

pub struct Menu {
    pub x: f32,
    pub y: f32,
    pub born: u64,
    pub items: Vec<(&'static crate::icons::Icon, String, Act)>,
}

#[derive(Clone, PartialEq)]
pub enum Login {
    Idle,
    Waiting,
    Loading,
    Failed(String),
}

pub struct App {
    pub hwnd: HWND,
    pub g: Gfx,
    pub ui: Ui,
    pub img: Images,
    pub api: Arc<Api>,
    pub player: Player,
    pub cmds: Vec<WinCmd>,
    pub focused: bool,

    pub login: Login,
    login_window: login::Running,
    renewing: bool,
    pub guest: bool,
    pub me: Option<User>,

    pub nav: Vec<Route>,
    pub nav_at: usize,
    pub pages: HashMap<Route, Page>,
    pub shelf_x: FxMap<u64, f32>,
    pub library: Vec<Arc<Set>>,
    pub side_scroll: Scroll,
    pub queue_scroll: Scroll,
    pub recent: Rc<Shelf>,

    pub find: Field,
    find_due: Option<f64>,
    pub find_kind: u8,
    pub shown_find: Option<Route>,

    pub q: Queue,
    pub likes: HashSet<u64>,
    pub follows: HashSet<u64>,
    pub people: HashMap<u64, Option<Arc<User>>>,
    warmed: (u64, bool),
    sealed: HashSet<u64>,
    account: u32,
    intent: u32,
    pub opening: Option<SetId>,
    heard: Vec<Arc<Track>>,
    listed: Vec<Arc<Track>>,
    retry_at: Option<Instant>,
    retries: u32,
    told: Instant,
    saves: u64,
    pub waves: FxMap<u64, Rc<Vec<f32>>>,
    pub bars: FxMap<(u64, u32), Rc<Vec<f32>>>,
    waves_asked: HashSet<u64>,
    pub volume: f32,
    pub muted: bool,
    pub drag: Option<f32>,
    generation: u32,
    current: u32,
    next: Option<(u32, usize, u64)>,
    cold: Option<f64>,
    failures: u32,
    ended: bool,

    pub keys: Keys,
    pub listener: Listener,
    pub sheet: Option<Sheet>,
    pub wipe: Option<f64>,
    pub pressed: Option<(Action, Instant, bool)>,

    pub now_open: bool,
    pub queue_open: bool,
    pub menu: Option<Menu>,
    pub toast: Option<(String, f64)>,
    pub hud: bool,
    pub frame_ms: f32,
    pub gap: f32,

    start: Instant,
    last: Instant,
    was_busy: bool,
    saved: Instant,
    size: (i32, i32),
    place: Option<(i32, i32)>,
    media: Option<Media>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    jobs: Sender<Job>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl App {
    pub fn new(hwnd: HWND, px: (u32, u32), dpi: f32, state: State, wake: Arc<dyn Fn() + Send + Sync>) -> Result<App> {
        let session = store::load_session();
        let (guest, me, signed) = (session.guest, session.me.clone(), session.token.is_some());
        let api = Arc::new(Api::new(session));
        let (tx, rx) = channel();
        let (jobs, queue) = channel::<Job>();
        let queue = Arc::new(Mutex::new(queue));
        for _ in 0..5 {
            let (queue, api) = (queue.clone(), api.clone());
            let _ = std::thread::Builder::new().name("api".into()).stack_size(1 << 20).spawn(move || {
                loop {
                    let job = queue.lock().unwrap().recv();
                    match job {
                        Ok(job) => job(&api),
                        Err(_) => return,
                    }
                }
            });
        }
        let (keys, keys_wake) = (tx.clone(), wake.clone());
        let media = Media::new(hwnd, move |k| {
            let _ = keys.send(Box::new(move |a: &mut App| a.media_key(k)) as Msg);
            keys_wake();
        })
        .ok();
        let (typed, typed_wake) = (tx.clone(), wake.clone());
        let keys = store::load_keys();
        let listener = Listener::new(&keys, move |news| {
            let _ = typed.send(Box::new(move |a: &mut App| a.news(news)) as Msg);
            typed_wake();
        });
        let now = Instant::now();
        let mut app = App {
            hwnd,
            g: Gfx::new(hwnd, px, dpi)?,
            ui: Ui::default(),
            img: Images::new(wake.clone()),
            player: Player::new(api.clone(), if state.muted { 0.0 } else { state.volume }, wake.clone()),
            api,
            cmds: Vec::new(),
            focused: false,
            login: Login::Idle,
            login_window: Default::default(),
            renewing: false,
            guest: guest || signed,
            me,
            nav: vec![Route::Home],
            nav_at: 0,
            pages: HashMap::new(),
            shelf_x: Default::default(),
            library: Vec::new(),
            side_scroll: Scroll::default(),
            queue_scroll: Scroll::default(),
            recent: Rc::new(Shelf { title: "Недавно играло".into(), cards: Vec::new() }),
            find: Field::default(),
            find_due: None,
            find_kind: 0,
            shown_find: None,
            q: Queue {
                at: state.index.min(state.queue.len().saturating_sub(1)),
                shuffle: state.shuffle,
                repeat: state.repeat,
                items: state.queue,
                ..Default::default()
            },
            likes: HashSet::new(),
            follows: HashSet::new(),
            people: HashMap::new(),
            warmed: (0, false),
            sealed: HashSet::new(),
            account: 0,
            intent: 0,
            opening: None,
            heard: state.recent,
            listed: Vec::new(),
            retry_at: None,
            retries: 0,
            told: now,
            saves: 0,
            place: state.place,
            waves: Default::default(),
            bars: Default::default(),
            waves_asked: HashSet::new(),
            volume: state.volume,
            muted: state.muted,
            drag: None,
            generation: 0,
            current: 0,
            next: None,
            cold: Some(state.position),
            failures: 0,
            ended: false,
            keys,
            listener,
            sheet: None,
            wipe: None,
            pressed: None,
            now_open: false,
            queue_open: false,
            menu: None,
            toast: None,
            hud: false,
            frame_ms: 0.0,
            gap: 0.0,
            start: now,
            last: now,
            was_busy: false,
            saved: now,
            size: (state.width, state.height),
            media,
            tx,
            rx,
            jobs,
            wake,
        };
        if let Some(t) = app.q.current().cloned() {
            app.announce(&t);
        } else {
            app.cold = None;
        }
        app.refresh_recent();
        if signed {
            app.load_account();
        }
        Ok(app)
    }

    pub fn job<X: Send + 'static>(&self, work: impl FnOnce(&Api) -> X + Send + 'static, then: impl FnOnce(&mut App, X) + Send + 'static) {
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        let _ = self.jobs.send(Box::new(move |api| {
            let out = work(api);
            let _ = tx.send(Box::new(move |a: &mut App| then(a, out)));
            wake();
        }));
    }

    pub fn say(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), self.ui.now + 3.2));
        self.ui.busy = true;
    }

    pub fn tick(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            msg(self);
        }
        if self.api.lost.swap(false, Relaxed) && self.me.is_some() {
            self.renew();
        }
        self.follow_player();
        self.prepare_web();
        self.remember();
        if self.retry_at.is_some_and(|t| t <= Instant::now()) {
            let from = self.position();
            self.begin(self.q.at, from, true);
        }
        if self.playing() {
            if self.told.elapsed() > Duration::from_secs(5) {
                self.tell();
            }
            if self.saved.elapsed() > Duration::from_secs(20) {
                self.save(false);
            }
        }
    }

    pub fn chores(&self) -> Option<f64> {
        let retry = self.retry_at.map(|t| t.saturating_duration_since(Instant::now()).as_secs_f64() + 0.01);
        match (retry, self.playing()) {
            (Some(t), _) => Some(t),
            (None, true) => Some(5.0),
            _ => None,
        }
    }

    fn remember(&mut self) {
        let Some(t) = self.q.current() else { return };
        if self.heard.first().is_some_and(|h| h.id == t.id) || !self.playing() || self.position() < 5.0 {
            return;
        }
        let t = t.clone();
        self.heard.retain(|h| h.id != t.id);
        self.heard.insert(0, t);
        self.heard.truncate(store::RECENT);
        self.refresh_recent();
    }

    fn refresh_recent(&mut self) {
        let mut seen = HashSet::new();
        let all = self.heard.iter().chain(&self.listed);
        let cards: Vec<_> = all.filter(|t| seen.insert(t.id)).take(24).cloned().map(Card::Track).collect();
        self.recent = Rc::new(Shelf { title: "Недавно играло".into(), cards });
    }

    pub fn has_history(&self) -> bool {
        !self.heard.is_empty()
    }

    fn tell(&mut self) {
        self.told = Instant::now();
        if let (Some(m), Some(t)) = (&self.media, self.q.current()) {
            m.state(self.playing(), self.position(), t.dur as f64 / 1000.0);
        }
    }

    pub fn draw(&mut self) -> bool {
        let at = Instant::now();
        let real = at.duration_since(self.last).as_secs_f32();
        self.last = at;
        let dt = if self.was_busy { real.min(0.034) } else { 0.004 };
        if self.was_busy && real > 0.0 {
            self.gap += (real - self.gap) * 0.05;
        }
        let now = at.duration_since(self.start).as_secs_f64();
        self.ui.begin(now, dt);
        self.search_due();
        if let Some(t) = self.retry_at {
            self.ui.wake_in(t.saturating_duration_since(at).as_secs_f64() + 0.01);
        }
        self.g.begin();
        let more = self.img.pump(&self.g, now);
        self.paint();
        self.img.trim();
        self.ui.busy |= more;
        self.ui.end();
        self.was_busy = self.ui.busy;
        self.g.end()
    }

    pub fn leave(mut self) {
        login::cancel(&self.login_window);
        self.player.web.finish();
    }

    pub fn note_frame(&mut self, spent: Duration) {
        self.frame_ms += (spent.as_secs_f32() * 1000.0 - self.frame_ms) * 0.1;
    }

    pub fn wake_after(&self) -> Option<f64> {
        self.ui.wake.map(|at| (at - self.start.elapsed().as_secs_f64()).max(0.0))
    }

    pub fn rebuild(&mut self, px: (u32, u32), dpi: f32) {
        self.img.reset();
        self.g.detach();
        if let Ok(g) = Gfx::new(self.hwnd, px, dpi) {
            self.g = g;
        } else {
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    pub fn save(&mut self, now: bool) {
        self.saved = Instant::now();
        let maximized = unsafe { IsZoomed(self.hwnd) }.as_bool();
        if !maximized && !unsafe { IsIconic(self.hwnd) }.as_bool() {
            let mut b = Default::default();
            if unsafe { GetWindowRect(self.hwnd, &mut b) }.is_ok() {
                let k = self.g.scale;
                self.size = (((b.right - b.left) as f32 / k) as i32, ((b.bottom - b.top) as f32 / k) as i32);
                self.place = Some((b.left, b.top));
            }
        }
        let from = self.q.at.saturating_sub(50);
        let bare = |t: &Arc<Track>| Arc::new(Track { auth: String::new(), ..(**t).clone() });
        let queue: Vec<_> = self.q.items.iter().skip(from).take(250).map(bare).collect();
        let state = State {
            volume: self.volume,
            shuffle: self.q.shuffle,
            repeat: self.q.repeat,
            width: self.size.0,
            height: self.size.1,
            maximized,
            place: self.place,
            muted: self.muted,
            recent: self.heard.iter().map(bare).collect(),
            queue,
            index: self.q.at - from.min(self.q.at),
            position: self.position(),
        };
        self.saves += 1;
        let turn = self.saves;
        if now {
            store::save_state(&state, turn);
        } else {
            self.job(move |_| store::save_state(&state, turn), |_, ()| {});
        }
    }

    pub fn in_front(&self) -> bool {
        unsafe { GetForegroundWindow() == self.hwnd }
    }
    pub fn listening(&self) -> bool {
        self.sheet.as_ref().is_some_and(Sheet::listening)
    }
    pub fn claims(&self, code: Option<Code>) -> bool {
        code.is_some_and(|c| self.keys.claims(c, self.find.focus, hotkeys::pressed_here))
    }

    pub fn zone(&self, x: f32, y: f32) -> u32 {
        if self.listening() {
            return HTCLIENT;
        }
        match self.ui.at(x, y) {
            hit if hit == id("win-max") => HTMAXBUTTON,
            0 | SHIELD if y < 52.0 => HTCAPTION,
            _ => HTCLIENT,
        }
    }
    pub fn cursor(&self) -> PCWSTR {
        if self.ui.hot == id("find") { IDC_IBEAM } else { IDC_ARROW }
    }
    pub fn follows_pointer(&self) -> bool {
        self.ui.hot == id("wave") || self.ui.hot == id("wave-big")
    }
    pub fn blur(&mut self) {
        self.find.focus = false;
        self.menu = None;
    }
    pub fn press(&mut self) {
        if self.listening() && !["sheet-cancel", "win-min", "win-max", "win-close"].iter().any(|n| self.ui.hot == id(*n)) {
            return;
        }
        self.ui.press();
        self.find.focus = self.ui.hot == id("find");
    }
    pub fn press_right(&mut self) {
        if self.sheet.is_some() {
            return;
        }
        self.menu = None;
        self.ui.right();
    }

    pub fn typed(&mut self, c: u16) {
        if self.sheet.is_none() && self.find.focus && self.find.typed(c) {
            self.find_changed();
        }
    }
    fn find_changed(&mut self) {
        self.find.touched = self.ui.now;
        let pause = if link_of(&self.find.text).is_some() { 0.9 } else { 0.22 };
        self.find_due = Some(self.start.elapsed().as_secs_f64() + pause);
    }

    pub fn key(&mut self, k: VIRTUAL_KEY, ctrl: bool, shift: bool, alt: bool, again: bool, code: Option<Code>) -> bool {
        if self.on_login() {
            return false;
        }
        if self.sheet.is_some() {
            if !self.listening() && !again {
                match k {
                    VK_RETURN => self.accept(),
                    VK_ESCAPE => self.close_sheet(),
                    _ => {}
                }
            }
            return true;
        }
        if self.claims(code) {
            return true;
        }
        if alt {
            match k {
                VK_LEFT => self.history(-1),
                VK_RIGHT => self.history(1),
                _ => return false,
            }
            return true;
        }
        if ctrl && (k == VK_F || k == VK_K) {
            self.focus_find();
            return true;
        }
        if k == VK_ESCAPE {
            if self.menu.take().is_none() {
                if self.find.focus {
                    self.find.focus = false;
                } else if self.now_open {
                    self.now_open = false;
                } else {
                    self.queue_open = false;
                }
            }
            return true;
        }
        if self.find.focus {
            if k == VK_RETURN {
                self.find_due = Some(0.0);
                return true;
            }
            let (used, changed) = self.find.key(k, ctrl, shift);
            if used {
                self.find.touched = self.ui.now;
            }
            if changed {
                self.find_changed();
            }
            return used;
        }
        if again && !matches!(k, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN) {
            return true;
        }
        match k {
            VK_SPACE => self.toggle(),
            VK_LEFT | VK_RIGHT if ctrl => return false,
            VK_LEFT => self.seek(self.position() - 5.0),
            VK_RIGHT => self.seek(self.position() + 5.0),
            VK_UP => self.set_volume(self.volume + 0.05),
            VK_DOWN => self.set_volume(self.volume - 0.05),
            VK_M => self.mute(),
            VK_L => {
                if let Some(t) = self.q.current().cloned() {
                    self.like(&t);
                }
            }
            VK_Q => self.queue_open = !self.queue_open,
            VK_F => self.now_open = !self.now_open && self.q.current().is_some(),
            VK_F3 => self.hud = !self.hud,
            _ => return false,
        }
        true
    }

    pub fn focus_find(&mut self) {
        self.now_open = false;
        self.find.focus = true;
        self.find.touched = self.ui.now;
        self.find.select_all();
    }

    fn media_key(&mut self, k: Key) {
        match k {
            Key::Play if !self.playing() && self.first_press(Action::Toggle, true) => self.toggle(),
            Key::Pause if self.playing() && self.first_press(Action::Toggle, true) => self.toggle(),
            Key::Next if self.first_press(Action::Next, true) => self.skip(),
            Key::Prev if self.first_press(Action::Prev, true) => self.prev(),
            Key::Seek(to) => self.seek(to),
            _ => {}
        }
    }

    pub fn on_login(&self) -> bool {
        !self.guest
    }

    pub fn sign_in(&mut self) {
        self.guest = false;
        self.login = Login::Waiting;
        self.open_login(false);
    }
    pub fn cancel_login(&mut self) {
        self.login = Login::Idle;
        let running = self.login_window.clone();
        std::thread::spawn(move || login::cancel(&running));
    }
    pub fn stay_guest(&mut self) {
        self.guest = true;
        self.api.session.write().unwrap().guest = true;
        store::edit_session(|s| s.guest = true);
    }

    fn open_login(&self, silent: bool) {
        let (tx, wake, running) = (self.tx.clone(), self.wake.clone(), self.login_window.clone());
        std::thread::spawn(move || {
            let out = login::run(silent, &running);
            let _ = tx.send(Box::new(move |a: &mut App| a.login_done(silent, out)));
            wake();
        });
    }

    fn login_done(&mut self, silent: bool, out: Outcome) {
        self.renewing = false;
        if out == Outcome::Done {
            let fresh = store::load_session();
            {
                let mut s = self.api.session.write().unwrap();
                s.token = fresh.token;
                s.guest = false;
            }
            if !silent {
                self.login = Login::Loading;
                self.cmds.push(WinCmd::Front);
            }
            self.load_account();
            return;
        }
        if silent {
            self.say("Сессия SoundCloud закончилась, войдите ещё раз");
            self.api.session.write().unwrap().token = None;
            store::edit_session(|s| {
                s.token = None;
                s.guest = true;
            });
            self.forget_person();
            return;
        }
        if self.login != Login::Waiting {
            return;
        }
        self.login = match out {
            Outcome::NoWebView => Login::Failed("Не удалось открыть окно входа. Нужен Microsoft Edge WebView2, он входит в Windows 11.".into()),
            Outcome::Failed => Login::Failed("Вход не завершился. Попробуйте ещё раз.".into()),
            _ => Login::Idle,
        };
    }

    fn renew(&mut self) {
        if !self.renewing {
            self.renewing = true;
            self.open_login(true);
        }
    }

    fn load_account(&mut self) {
        self.job(Api::load_me, |a, me| match me {
            Ok(me) => {
                a.me = Some(me);
                a.guest = true;
                a.login = Login::Idle;
                a.pages.clear();
                a.load_personal();
            }
            Err(Fail::Auth) => {
                if a.login == Login::Loading {
                    a.login = Login::Failed("SoundCloud не принял вход. Попробуйте ещё раз.".into());
                }
            }
            Err(e) => {
                if a.login == Login::Loading {
                    a.login = Login::Failed(e.text());
                } else if a.me.is_some() {
                    a.say(e.text());
                }
            }
        });
    }

    fn forget_person(&mut self) {
        self.account += 1;
        self.me = None;
        self.likes.clear();
        self.follows.clear();
        self.library.clear();
        self.listed.clear();
        self.refresh_recent();
        self.pages.clear();
        self.nav = vec![Route::Home];
        self.nav_at = 0;
    }

    fn load_personal(&mut self) {
        self.account += 1;
        let who = self.account;
        self.job(Api::liked_ids, move |a, r| {
            if let Ok(ids) = r
                && a.account == who
            {
                a.likes = ids.into_iter().collect();
            }
        });
        self.job(Api::followed_ids, move |a, r| {
            if let Ok(ids) = r
                && a.account == who
            {
                a.follows = ids.into_iter().collect();
            }
        });
        self.job(Api::library, move |a, r| {
            if let Ok(p) = r
                && a.account == who
            {
                a.library = p.items;
            }
        });
        self.job(Api::history, move |a, r| {
            if let Ok(p) = r
                && a.account == who
            {
                a.listed = p.items;
                a.refresh_recent();
            }
        });
    }

    fn logout(&mut self) {
        {
            let mut session = self.api.session.write().unwrap();
            *session = store::Session { client_id: std::mem::take(&mut session.client_id), ..Default::default() };
        }
        if self.player.on_web() {
            self.cold = Some(self.position());
            self.player.play(false);
        }
        self.player.web.quit();
        std::thread::spawn(|| {
            for _ in 0..20 {
                if store::forget_session() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        self.guest = false;
        self.heard.clear();
        self.forget_person();
        self.save(false);
    }

    pub fn route(&self) -> Route {
        self.nav[self.nav_at].clone()
    }

    pub fn go(&mut self, to: Route) {
        self.now_open = false;
        if self.route() == to {
            return;
        }
        let same = match (&self.nav[self.nav_at], &to) {
            (Route::Find(..), Route::Find(..)) => true,
            (Route::User(a, _), Route::User(b, _)) => a == b,
            _ => false,
        };
        if same {
            self.nav[self.nav_at] = to;
            return;
        }
        self.nav.truncate(self.nav_at + 1);
        self.nav.push(to);
        if self.nav.len() > 60 {
            self.nav.remove(0);
        }
        self.nav_at = self.nav.len() - 1;
        self.page_in();
    }

    pub fn history(&mut self, by: i32) {
        let to = self.nav_at as i32 + by;
        if self.now_open {
            self.now_open = false;
        } else if to >= 0 && to < self.nav.len() as i32 {
            self.nav_at = to as usize;
            self.page_in();
        }
    }

    fn page_in(&mut self) {
        self.ui.set(id("page"), 0.0);
        self.ui.busy = true;
    }

    fn search_due(&mut self) {
        let Some(due) = self.find_due else { return };
        if due > self.ui.now {
            self.ui.wake_in(due - self.ui.now);
            return;
        }
        self.find_due = None;
        let text = self.find.text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        if let Some(link) = link_of(&text) {
            let intent = self.intend();
            self.job(
                move |api| api.resolve(&link),
                move |a, r| match r {
                    _ if a.intent != intent => {}
                    Ok(Card::Track(t)) => a.play_list(vec![t], 0, None),
                    Ok(Card::Set(s)) => a.go(Route::Set(s.id.clone())),
                    Ok(Card::User(u)) => a.go(Route::User(u.id, 0)),
                    Err(e) => a.say(e.text()),
                },
            );
            return;
        }
        self.go(Route::Find(self.find_kind, text));
    }

    fn intend(&mut self) -> u32 {
        self.opening = None;
        self.intent = self.intent.wrapping_add(1);
        self.intent
    }

    pub fn is_sealed(&self, t: &Track) -> bool {
        t.locked() || self.sealed.contains(&t.id)
    }

    pub fn prime(&mut self, t: &Arc<Track>) {
        self.player.prime(t, self.is_sealed(t));
    }

    pub fn ensure(&mut self, route: &Route) {
        if *route == Route::Settings {
            return;
        }
        if let Route::User(who, _) = *route
            && !self.people.contains_key(&who)
        {
            self.people.insert(who, None);
            let key = route.clone();
            self.job(
                move |api| api.user(who),
                move |a, r| match r {
                    Ok(u) => drop(a.people.insert(who, Some(Arc::new(u)))),
                    Err(e) => {
                        a.people.remove(&who);
                        a.pages.entry(key).or_default().err = Some(e);
                    }
                },
            );
        }
        if self.people.len() > 200 {
            self.people.retain(|_, u| u.is_none());
        }
        let p = self.pages.entry(route.clone()).or_default();
        let stale = p.loaded.is_some_and(|at| {
            let keep = if matches!(route, Route::Likes | Route::Feed | Route::History | Route::Library) { 90 } else { 900 };
            p.scroll.pos < 1.0 && at.elapsed() > Duration::from_secs(keep)
        });
        if p.loading || p.err.is_some() || p.loaded.is_some() && !stale {
            return;
        }
        p.loading = true;
        let (r, key, who) = (route.clone(), route.clone(), self.account);
        self.job(
            move |api| load(api, &r),
            move |a, out| {
                if a.account == who {
                    a.page_loaded(key, out);
                } else if let Some(p) = a.pages.get_mut(&key) {
                    p.loading = false;
                }
            },
        );
    }

    pub fn retry(&mut self) {
        let route = self.route();
        if let Some(p) = self.pages.get_mut(&route) {
            p.err = None;
        }
    }

    fn page_loaded(&mut self, key: Route, out: Res<Loaded>) {
        if self.pages.len() > 40 {
            let keep = self.nav.clone();
            self.pages.retain(|r, p| keep.contains(r) || p.loading || *r == key);
        }
        let heard = if key == Route::History { self.heard.clone() } else { Vec::new() };
        let Some(p) = self.pages.get_mut(&key) else { return };
        p.loading = false;
        match out {
            Ok(mut l) => {
                if !heard.is_empty() {
                    let known: HashSet<u64> = heard.iter().map(|t| t.id).collect();
                    let rest = std::mem::take(&mut l.tracks).into_iter().filter(|t| !known.contains(&t.id));
                    l.tracks = heard.into_iter().chain(rest).collect();
                }
                p.loaded = Some(Instant::now());
                p.head = l.head;
                p.shelves = l.shelves.into_iter().map(Rc::new).collect();
                (p.posts, p.tracks, p.sets, p.users, p.next) = (l.posts, l.tracks, l.sets, l.users, l.next);
                if matches!(key, Route::Find(..)) {
                    self.shown_find = Some(key);
                }
            }
            Err(e) => p.err = Some(e),
        }
    }

    pub fn more(&mut self, route: &Route, p: &mut Page) {
        if p.loading || p.pause.is_some_and(|t| t > Instant::now()) {
            return;
        }
        p.pause = None;
        let Some(next) = p.next.take() else { return };
        p.loading = true;
        let again = next.clone();
        let (r, key, who) = (route.clone(), route.clone(), self.account);
        self.job(
            move |api| -> Res<Loaded> {
                Ok(match r {
                    Route::Library | Route::Find(2 | 3, _) | Route::User(_, 3 | 4) => api.sets_page(&next)?.into(),
                    Route::Following | Route::Find(1, _) => api.users_page(&next)?.into(),
                    Route::Feed | Route::User(_, 0 | 5) => api.posts_page(&next)?.into(),
                    _ => api.tracks_page(&next)?.into(),
                })
            },
            move |a, out| {
                let Some(p) = a.pages.get_mut(&key).filter(|_| a.account == who) else { return };
                p.loading = false;
                match out {
                    Ok(l) => {
                        p.posts.extend(l.posts);
                        p.tracks.extend(l.tracks);
                        p.sets.extend(l.sets);
                        p.users.extend(l.users);
                        p.next = l.next;
                    }
                    Err(e) => {
                        p.next = Some(again);
                        p.pause = Some(Instant::now() + Duration::from_secs(5));
                        a.say(e.text());
                    }
                }
            },
        );
    }

    pub fn playing(&self) -> bool {
        self.retry_at.is_some() || self.cold.is_none() && self.player.playing()
    }
    pub fn buffering(&self) -> bool {
        self.retry_at.is_some() || self.playing() && self.player.phase() == Phase::Loading
    }
    pub fn position(&self) -> f64 {
        self.cold.unwrap_or_else(|| self.player.position())
    }

    pub fn play_list(&mut self, items: Vec<Arc<Track>>, at: usize, more: Option<String>) {
        if items.is_empty() {
            return;
        }
        self.intend();
        self.failures = 0;
        self.q.born += 1;
        self.q.fetching = false;
        self.q.items = items;
        self.q.at = at.min(self.q.items.len() - 1);
        self.q.more = more;
        if self.q.shuffle {
            self.q.shuffle = false;
            self.q.toggle_shuffle();
        }
        self.queue_scroll = Scroll::default();
        self.begin(self.q.at, 0.0, true);
    }

    pub fn play_set(&mut self, id: SetId, shuffle: bool) {
        let intent = self.intend();
        self.opening = Some(id.clone());
        self.job(
            move |api| api.set(&id),
            move |a, r| {
                if a.intent != intent {
                    return;
                }
                a.opening = None;
                match r {
                    Ok(s) if s.tracks.is_empty() => a.say("Здесь пока нет треков"),
                    Ok(s) => a.play_tracks(s.tracks.clone(), shuffle, None),
                    Err(e) => a.say(e.text()),
                }
            },
        );
    }

    pub fn play_person(&mut self, who: u64) {
        let intent = self.intend();
        self.job(
            move |api| api.tracks_page(&format!("/users/{who}/toptracks?limit=50")),
            move |a, r| match r {
                _ if a.intent != intent => {}
                Ok(p) if p.items.is_empty() => a.say("Здесь пока нет треков"),
                Ok(p) => a.play_tracks(p.items, false, None),
                Err(e) => a.say(e.text()),
            },
        );
    }

    pub fn play_tracks(&mut self, items: Vec<Arc<Track>>, shuffle: bool, more: Option<String>) {
        self.q.shuffle = shuffle;
        let at = if shuffle && !items.is_empty() { clock() as usize / 97 % items.len() } else { 0 };
        self.play_list(items, at, more);
    }

    fn begin(&mut self, at: usize, from: f64, play: bool) {
        self.q.at = at;
        let Some(t) = self.q.current().cloned() else { return };
        self.cold = None;
        self.ended = false;
        self.retry_at = None;
        self.generation += 1;
        self.current = self.generation;
        self.next = None;
        self.player.next(None);
        let sealed = self.is_sealed(&t);
        self.player.load(self.current, t.clone(), from, play, sealed);
        self.announce(&t);
        self.line_up();
    }

    fn announce(&mut self, t: &Arc<Track>) {
        if let Some(m) = &self.media {
            m.show(t);
        }
        self.tell();
        if self.waves.len() > 300 {
            self.waves.clear();
            self.waves_asked.clear();
        }
        self.cmds.push(WinCmd::Title(format!("{} · {}", t.title, t.user.name)));
        if let Some(url) = t.wave.clone()
            && self.waves_asked.insert(t.id)
        {
            let key = t.id;
            self.job(
                move |api| api.waveform(&url),
                move |a, r| match r {
                    Ok(w) => drop(a.waves.insert(key, Rc::new(w))),
                    Err(_) => drop(a.waves_asked.remove(&key)),
                },
            );
        }
    }

    fn line_up(&mut self) {
        let left = self.q.items.len().saturating_sub(self.q.at + 1);
        let born = self.q.born;
        let enough = if self.q.shuffle && self.q.more.is_some() { 300 } else { 4 };
        if left < enough && (self.q.repeat == 0 || self.q.more.is_some()) && !self.q.fetching {
            if let Some(more) = self.q.more.take() {
                self.q.fetching = true;
                self.job(move |api| api.tracks_page(&more), move |a, r| {
                    if a.q.born != born {
                        return;
                    }
                    a.q.fetching = false;
                    if let Ok(p) = r {
                        a.q.more = p.next;
                        a.q.extend(p.items);
                        a.line_up();
                    }
                });
            } else if left == 0
                && let Some(t) = self.q.current()
            {
                let from = t.id;
                self.q.fetching = true;
                self.job(move |api| api.related(from), move |a, r| {
                    if a.q.born != born {
                        return;
                    }
                    a.q.fetching = false;
                    let Ok(list) = r else { return };
                    let known: HashSet<u64> = a.q.items.iter().map(|t| t.id).collect();
                    let fresh: Vec<_> = list.into_iter().filter(|t| !known.contains(&t.id)).collect();
                    if !fresh.is_empty() {
                        a.q.extend(fresh);
                        a.line_up();
                        if a.ended {
                            a.skip();
                        }
                    }
                });
            }
        }
        let Some(at) = self.q.follow() else {
            self.next = None;
            self.player.next(None);
            return;
        };
        let t = self.q.items[at].clone();
        if self.is_sealed(&t) || self.player.on_web() {
            self.next = None;
            self.player.next(None);
            return;
        }
        if self.next.is_some_and(|n| n.2 == t.id) {
            self.next = self.next.map(|n| (n.0, at, n.2));
            return;
        }
        self.generation += 1;
        self.next = Some((self.generation, at, t.id));
        self.player.next(Some((self.generation, t)));
    }

    fn follow_player(&mut self) {
        for (generation, why) in self.player.take_errors() {
            let upcoming = self.next.filter(|n| n.0 == generation);
            if let Some((_, _, track)) = upcoming.filter(|_| why == Fail::Drm) {
                self.sealed.insert(track);
                self.next = None;
                self.line_up();
            } else if upcoming.is_some() && matches!(why, Fail::Offline | Fail::Limited | Fail::Auth) {
                self.next = None;
            } else if let Some((_, at, track)) = upcoming {
                if self.q.items.get(at).is_some_and(|t| t.id == track) && at != self.q.at {
                    self.q.items.remove(at);
                }
                self.next = None;
                self.line_up();
                self.say(why.text());
            } else if generation == self.current && why == Fail::Device {
                self.cold = Some(self.player.position());
                self.player.play(false);
                self.say(why.text());
                self.tell();
            } else if generation == self.current && matches!(why, Fail::Offline | Fail::Limited) && self.retries < 10 {
                self.cold = Some(self.player.position());
                self.player.play(false);
                if self.retries == 0 {
                    self.say("Связь пропала, продолжу сам");
                }
                self.retries += 1;
                self.retry_at = Some(Instant::now() + Duration::from_secs((self.retries as u64 * 2).min(15)));
                self.tell();
            } else if generation == self.current {
                self.failures += 1;
                self.say(why.text());
                if why != Fail::Offline && self.failures < 6 && self.q.repeat != 2 && self.q.at + 1 < self.q.items.len() {
                    self.begin(self.q.at + 1, 0.0, true);
                } else {
                    self.player.play(false);
                    self.cold = Some(self.player.position());
                }
            }
        }
        if self.player.on_web()
            && let Some(t) = self.q.current()
            && !t.locked()
        {
            self.sealed.insert(t.id);
        }
        let audible = self.player.generation();
        if let Some((generation, at, _)) = self.next
            && audible == generation
        {
            self.current = generation;
            self.q.at = at.min(self.q.items.len().saturating_sub(1));
            self.next = None;
            if let Some(t) = self.q.current().cloned() {
                self.announce(&t);
            }
            self.line_up();
        }
        match self.player.phase() {
            Phase::Playing if audible == self.current => (self.failures, self.retries) = (0, 0),
            Phase::Ended if !self.ended && audible == self.current => {
                self.ended = true;
                match self.q.follow() {
                    Some(at) => self.begin(at, 0.0, true),
                    None => {
                        self.player.play(false);
                        self.tell();
                    }
                }
            }
            _ => {}
        }
    }

    fn prepare_web(&mut self) {
        let Some(t) = self.q.current() else { return };
        if !self.playing() || self.player.phase() != Phase::Playing {
            return;
        }
        let at = self.position();
        let deep = t.dur as f64 / 1000.0 - at < 20.0;
        if !deep && !(at > 4.0 && (self.player.on_web() || self.player.web.is_open())) {
            return;
        }
        if let Some(next) = self.q.follow().map(|at| self.q.items[at].clone())
            && self.is_sealed(&next)
            && next.id != t.id
            && self.warmed != (next.id, deep)
        {
            self.warmed = (next.id, deep);
            self.player.warm(&next, deep);
        }
    }

    pub fn level(&self) -> f32 {
        if !self.player.on_web() {
            return self.player.level();
        }
        let Some(t) = self.q.current() else { return 0.0 };
        let k = self.position() / (t.dur as f64 / 1000.0).max(0.1);
        self.waves.get(&t.id).filter(|w| !w.is_empty()).map_or(0.6, |w| w[((k * w.len() as f64) as usize).min(w.len() - 1)])
    }

    pub fn toggle(&mut self) {
        if self.q.current().is_none() {
            return;
        }
        self.failures = 0;
        if self.retry_at.take().is_some() {
            self.retries = 0;
            return self.tell();
        }
        if let Some(at) = self.cold {
            self.begin(self.q.at, at, true);
        } else if self.ended {
            self.begin(self.q.at, 0.0, true);
        } else {
            let on = !self.player.playing();
            self.player.play(on);
        }
        self.tell();
    }

    pub fn skip(&mut self) {
        let to = match self.q.repeat {
            2 if self.q.at + 1 < self.q.items.len() => Some(self.q.at + 1),
            _ => self.q.follow(),
        };
        if let Some(at) = to {
            self.intend();
            let ready = self.next.filter(|n| n.1 == at && !self.ended);
            if let Some((generation, _, _)) = ready {
                self.q.at = at;
                self.cold = None;
                self.retry_at = None;
                self.current = generation;
                self.next = None;
                let t = self.q.items[at].clone();
                self.player.load(generation, t.clone(), 0.0, true, false);
                self.announce(&t);
                self.line_up();
            } else {
                self.begin(at, 0.0, true);
            }
        }
    }

    pub fn prev(&mut self) {
        if self.position() > 3.0 || self.q.at == 0 {
            self.seek(0.0);
        } else {
            self.intend();
            self.begin(self.q.at - 1, 0.0, true);
        }
    }

    pub fn jump(&mut self, at: usize) {
        if at < self.q.items.len() {
            self.intend();
            self.failures = 0;
            self.begin(at, 0.0, true);
        }
    }

    pub fn seek(&mut self, to: f64) {
        let Some(t) = self.q.current() else { return };
        let to = to.clamp(0.0, (t.dur as f64 / 1000.0 - 0.5).max(0.0));
        if self.cold.is_some() {
            self.cold = Some(to);
        } else if self.ended {
            self.begin(self.q.at, to, true);
        } else {
            self.player.seek(to);
        }
        self.tell();
    }

    pub fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 1.0);
        self.muted = false;
        self.player.set_volume(self.volume);
    }
    pub fn mute(&mut self) {
        self.muted = !self.muted;
        self.player.set_volume(if self.muted { 0.0 } else { self.volume });
    }
    pub fn shuffle(&mut self) {
        self.q.toggle_shuffle();
        self.line_up();
    }
    pub fn repeat(&mut self) {
        self.q.repeat = (self.q.repeat + 1) % 3;
        self.line_up();
    }

    pub fn like(&mut self, t: &Arc<Track>) {
        if self.me.is_none() {
            self.say("Войдите, чтобы сохранять треки");
            return;
        }
        let (key, on) = (t.id, !self.likes.contains(&t.id));
        self.set_like(key, on);
        let then = move |a: &mut App, r: Res<()>| match r {
            Ok(()) => {
                if a.route() != Route::Likes {
                    a.pages.remove(&Route::Likes);
                }
                if on && !a.likes.contains(&key) {
                    a.job(move |api| api.unlike(key), |_, _| {});
                }
            }
            Err(e) => {
                a.set_like(key, !on);
                a.say(if e == Fail::Auth { "SoundCloud забыл вход: выйдите из аккаунта и войдите снова".into() } else { e.text() });
            }
        };
        if on {
            self.site(What::Like(key), true, t.url.clone(), then);
        } else {
            let url = t.url.clone();
            self.job(move |api| api.unlike(key), move |a, r| a.or_site(r, What::Like(key), url, then));
        }
    }

    fn site(&mut self, what: What, on: bool, url: String, then: impl FnOnce(&mut App, Res<()>) + Send + 'static) {
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        let done = Box::new(move |out| {
            let _ = tx.send(Box::new(move |a: &mut App| then(a, out)));
            wake();
        });
        self.player.web.act(Deed { what, on, url, done });
    }

    fn or_site(&mut self, r: Res<()>, what: What, url: String, then: impl FnOnce(&mut App, Res<()>) + Send + 'static) {
        match r {
            Err(Fail::Status(403)) => self.site(what, false, url, then),
            r => then(self, r),
        }
    }

    fn set_like(&mut self, key: u64, on: bool) {
        if on {
            self.likes.insert(key);
        } else {
            self.likes.remove(&key);
        }
    }

    pub fn follow(&mut self, u: &User) {
        let who = u.id;
        if self.me.is_none() {
            self.say("Войдите, чтобы подписываться");
            return;
        }
        let on = !self.follows.contains(&who);
        let set = move |a: &mut App, on: bool| if on { a.follows.insert(who) } else { a.follows.remove(&who) };
        set(self, on);
        let then = move |a: &mut App, r: Res<()>| match r {
            Ok(()) => {
                a.pages.remove(&Route::Following);
                if on && !a.follows.contains(&who) {
                    a.job(move |api| api.unfollow(who), |_, _| {});
                }
            }
            Err(e) => {
                set(a, !on);
                a.say(if e == Fail::Auth { "SoundCloud забыл вход: выйдите из аккаунта и войдите снова".into() } else { e.text() });
            }
        };
        if on {
            self.site(What::Follow(who), true, u.url.clone(), then);
        } else {
            let url = u.url.clone();
            self.job(move |api| api.unfollow(who), move |a, r| a.or_site(r, What::Follow(who), url, then));
        }
    }

    pub fn act(&mut self, act: Act) {
        match act {
            Act::PlayNext(t) => {
                if self.q.items.is_empty() {
                    return self.play_list(vec![t], 0, None);
                }
                self.q.insert(self.q.at + 1, t);
                self.line_up();
                self.say("Сыграет следующим");
            }
            Act::Enqueue(t) => {
                if self.q.items.is_empty() {
                    return self.play_list(vec![t], 0, None);
                }
                self.q.insert(usize::MAX, t);
                self.line_up();
                self.say("Добавлено в очередь");
            }
            Act::Like(t) => self.like(&t),
            Act::User(who) => self.go(Route::User(who, 0)),
            Act::Copy(url) => {
                field::copy(&url);
                self.say("Ссылка скопирована");
            }
            Act::Open(url) => open_web(&url),
            Act::Unqueue(at) => {
                if at != self.q.at && at < self.q.items.len() {
                    self.q.items.remove(at);
                    if at < self.q.at {
                        self.q.at -= 1;
                    }
                    self.line_up();
                }
            }
            Act::Logout => self.logout(),
        }
    }

    pub fn open_menu(&mut self, items: Vec<(&'static crate::icons::Icon, String, Act)>) {
        let born = clock();
        self.menu = Some(Menu { x: self.ui.mx, y: self.ui.my, born, items });
        self.ui.busy = true;
    }
    pub fn window_rect(&self) -> R {
        crate::gfx::r(0.0, 0.0, self.g.w, self.g.h)
    }
}

fn open_web(url: &str) {
    if url.starts_with("https://soundcloud.com/") {
        unsafe {
            ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL);
        }
    }
}

fn load(api: &Api, route: &Route) -> Res<Loaded> {
    Ok(match route {
        Route::Home => Loaded { shelves: api.home()?, ..Default::default() },
        Route::Feed => api.feed()?.into(),
        Route::Settings => Loaded::default(),
        Route::History if api.me().is_none() => Loaded::default(),
        Route::Likes => api.likes()?.into(),
        Route::History => api.history()?.into(),
        Route::Library => api.library()?.into(),
        Route::Following => api.followings()?.into(),
        Route::Find(kind, q) => {
            let q = crate::net::enc(q);
            match kind {
                0 => api.tracks_page(&format!("/search/tracks?q={q}&limit=40"))?.into(),
                1 => api.users_page(&format!("/search/users?q={q}&limit=30"))?.into(),
                2 => api.sets_page(&format!("/search/playlists_without_albums?q={q}&limit=30"))?.into(),
                _ => api.sets_page(&format!("/search/albums?q={q}&limit=30"))?.into(),
            }
        }
        Route::Set(id) => {
            let s = api.set(id)?;
            Loaded { tracks: s.tracks.clone(), head: Head::Set(s), ..Default::default() }
        }
        Route::User(who, tab) => match tab {
            0 => api.posts_page(&format!("/stream/users/{who}?limit=30"))?.into(),
            1 => api.tracks_page(&format!("/users/{who}/toptracks?limit=50"))?.into(),
            2 => api.tracks_page(&format!("/users/{who}/tracks?limit=40"))?.into(),
            3 => api.sets_page(&format!("/users/{who}/albums?limit=30"))?.into(),
            4 => api.sets_page(&format!("/users/{who}/playlists_without_albums?limit=30"))?.into(),
            _ => api.posts_page(&format!("/stream/users/{who}/reposts?limit=30"))?.into(),
        },
    })
}

pub use api::art_url;

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(n: u64) -> Queue {
        Queue { items: (0..n).map(|id| Arc::new(Track { id, ..Default::default() })).collect(), ..Default::default() }
    }

    #[test]
    fn shuffle_keeps_the_current_track_and_restores_the_order() {
        let mut q = queue(40);
        q.at = 7;
        q.toggle_shuffle();
        assert_eq!(q.current().unwrap().id, 7);
        assert_eq!(q.items.len(), 40);
        assert!(q.items[..8].iter().enumerate().all(|(i, t)| t.id == i as u64));
        q.toggle_shuffle();
        assert!(q.items.iter().enumerate().all(|(i, t)| t.id == i as u64));
        assert_eq!(q.at, 7);
    }

    #[test]
    fn late_arrivals_are_shuffled_in_without_touching_the_next_track() {
        let mut q = queue(10);
        q.toggle_shuffle();
        let next = q.items[1].id;
        q.extend((100..160).map(|id| Arc::new(Track { id, ..Default::default() })).collect());
        assert_eq!((q.items.len(), q.items[1].id, q.items[0].id), (70, next, 0));
        assert!(q.items[2..12].iter().any(|t| t.id >= 100));
        q.toggle_shuffle();
        assert!(q.items[..10].iter().enumerate().all(|(i, t)| t.id == i as u64));
        assert!(q.items[10..].windows(2).all(|w| w[0].id < w[1].id));
    }

    #[test]
    fn a_track_put_next_stays_after_the_current_one() {
        let mut q = queue(6);
        q.at = 2;
        q.toggle_shuffle();
        q.insert(3, Arc::new(Track { id: 99, ..Default::default() }));
        assert_eq!(q.items[3].id, 99);
        q.toggle_shuffle();
        assert_eq!(q.items.iter().map(|t| t.id).collect::<Vec<_>>(), [0, 1, 2, 99, 3, 4, 5]);
    }

    #[test]
    fn what_follows_depends_on_repeat() {
        let mut q = queue(2);
        assert_eq!(q.follow(), Some(1));
        q.at = 1;
        assert_eq!(q.follow(), None);
        q.repeat = 1;
        assert_eq!(q.follow(), Some(0));
        q.repeat = 2;
        assert_eq!(q.follow(), Some(1));
    }
}
