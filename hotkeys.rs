use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState};
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

pub type Code = u16;
pub type Chord = Vec<Code>;

pub const SLOTS: usize = 3;
const WIDEST: usize = 5;
const STALE: Duration = Duration::from_secs(2);

pub const MOUSE_LEFT: Code = 1;
pub const MOUSE_RIGHT: Code = 2;
const MOUSE_MIDDLE: Code = 4;
pub const MOUSE_4: Code = 5;
pub const MOUSE_5: Code = 6;

const SHIFT: Code = 0x10;
const CTRL: Code = 0x11;
const ALT: Code = 0x12;
const WIN: Code = 0x100;
const PAD_ENTER: Code = 0x101;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Next,
    Prev,
    Toggle,
}

pub const ACTIONS: [Action; 3] = [Action::Next, Action::Prev, Action::Toggle];

impl Action {
    pub fn title(self) -> &'static str {
        match self {
            Action::Next => "Следующий трек",
            Action::Prev => "Предыдущий трек",
            Action::Toggle => "Пауза и воспроизведение",
        }
    }
}

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Keys {
    next: Vec<Chord>,
    prev: Vec<Chord>,
    toggle: Vec<Chord>,
}

impl Keys {
    pub fn of(&self, a: Action) -> &[Chord] {
        match a {
            Action::Next => &self.next,
            Action::Prev => &self.prev,
            Action::Toggle => &self.toggle,
        }
    }
    fn list(&mut self, a: Action) -> &mut Vec<Chord> {
        match a {
            Action::Next => &mut self.next,
            Action::Prev => &mut self.prev,
            Action::Toggle => &mut self.toggle,
        }
    }
    fn all(&self) -> impl Iterator<Item = (Action, usize, &Chord)> {
        ACTIONS.into_iter().flat_map(|a| self.of(a).iter().enumerate().map(move |(i, c)| (a, i, c)))
    }
    pub fn is_empty(&self) -> bool {
        self.all().next().is_none()
    }
    fn needs_mouse(&self) -> bool {
        self.all().any(|(_, _, c)| c.iter().any(|k| is_mouse(*k)))
    }

    pub fn owner(&self, chord: &[Code]) -> Option<(Action, usize)> {
        self.all().find(|(_, _, c)| same(c, chord)).map(|(a, i, _)| (a, i))
    }
    pub fn crossing(&self, chord: &[Code], skip: Option<(Action, usize)>) -> Option<(Action, Chord)> {
        self.all()
            .filter(|(a, i, _)| Some((*a, *i)) != skip)
            .find(|(_, _, c)| crosses(c, chord) || crosses(chord, c))
            .map(|(a, _, c)| (a, c.clone()))
    }
    pub fn assign(&mut self, a: Action, slot: Option<usize>, chord: Chord) {
        while let Some((other, i)) = self.owner(&chord) {
            if (other, Some(i)) == (a, slot) {
                return;
            }
            self.list(other).remove(i);
            if other == a
                && let Some(slot) = slot
                && i < slot
            {
                return self.assign(a, Some(slot - 1), chord);
            }
        }
        let list = self.list(a);
        match slot.filter(|i| *i < list.len()) {
            Some(i) => list[i] = chord,
            None if list.len() < SLOTS => list.push(chord),
            None => {}
        }
    }
    pub fn erase(&mut self, a: Action, slot: usize) {
        let list = self.list(a);
        if slot < list.len() {
            list.remove(slot);
        }
    }
    pub fn reset(&mut self, a: Action) {
        self.list(a).clear();
    }

    pub fn healed(self) -> Keys {
        let mut out = Keys::default();
        for (a, _, chord) in self.all() {
            let codes: Vec<Code> = chord.iter().copied().filter(|c| known(*c)).collect();
            if codes.len() != chord.len() || codes.is_empty() || codes.len() > WIDEST {
                continue;
            }
            let chord = tidy(&codes);
            if out.owner(&chord).is_none() && out.of(a).len() < SLOTS {
                out.list(a).push(chord);
            }
        }
        out
    }

    pub fn claims(&self, code: Code, typing: bool, down: impl Fn(Code) -> bool) -> bool {
        self.all().filter(|(_, _, c)| !(typing && types_text(c))).any(|(_, _, c)| {
            c.iter().any(|k| covers(*k, code)) && c.iter().all(|k| covers(*k, code) || variants(*k).iter().any(|v| down(*v)))
        })
    }
}

fn known(c: Code) -> bool {
    (1..0xff).contains(&c) && c != 3 || c == WIN || c == PAD_ENTER
}

pub fn is_mouse(c: Code) -> bool {
    matches!(c, 1 | 2 | 4 | 5 | 6)
}

fn family(c: Code) -> Option<Code> {
    match c {
        0xa0 | 0xa1 => Some(SHIFT),
        0xa2 | 0xa3 => Some(CTRL),
        0xa4 | 0xa5 => Some(ALT),
        0x5b | 0x5c => Some(WIN),
        _ => None,
    }
}

fn is_modifier(c: Code) -> bool {
    matches!(c, SHIFT | CTRL | ALT | WIN) || family(c).is_some()
}

fn covers(want: Code, got: Code) -> bool {
    want == got || family(got) == Some(want)
}

fn same(a: &[Code], b: &[Code]) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.iter().any(|y| covers(*x, *y) || covers(*y, *x)))
}

fn crosses(small: &[Code], big: &[Code]) -> bool {
    let inside = |x: Code| big.iter().any(|y| covers(x, *y) || covers(*y, x));
    small.len() < big.len()
        && small.iter().all(|x| inside(*x))
        && big.iter().any(|y| !is_modifier(*y) && !small.iter().any(|x| covers(*x, *y) || covers(*y, *x)))
}

fn rank(c: Code) -> u16 {
    match family(c).unwrap_or(c) {
        CTRL => 0,
        SHIFT => 1,
        ALT => 2,
        WIN => 3,
        c if is_mouse(c) => 2000 + c,
        c => 10 + c,
    }
}

fn tidy(codes: &[Code]) -> Chord {
    let mut out: Chord = match codes {
        [one] => vec![*one],
        many => many.iter().map(|c| family(*c).unwrap_or(*c)).collect(),
    };
    out.sort_by_key(|c| rank(*c));
    out.dedup();
    out
}

pub fn types_text(chord: &[Code]) -> bool {
    let plain = |c: Code| matches!(c, 0x08 | 0x09 | 0x0d | 0x20 | 0x25..=0x28 | 0x2e | 0x30..=0x39 | 0x41..=0x5a | 0x60..=0x6f | 0xba..=0xc0 | 0xdb..=0xe2 | PAD_ENTER);
    let shift = |c: Code| c == SHIFT || family(c) == Some(SHIFT);
    chord.iter().any(|c| plain(*c)) && chord.iter().all(|c| plain(*c) || shift(*c))
}

pub fn name(c: Code) -> String {
    let fixed = match c {
        MOUSE_LEFT => "ЛКМ",
        MOUSE_RIGHT => "ПКМ",
        MOUSE_MIDDLE => "СКМ",
        MOUSE_4 => "Мышь 4",
        MOUSE_5 => "Мышь 5",
        SHIFT => "Shift",
        CTRL => "Ctrl",
        ALT => "Alt",
        WIN => "Win",
        0xa0 => "Левый Shift",
        0xa1 => "Правый Shift",
        0xa2 => "Левый Ctrl",
        0xa3 => "Правый Ctrl",
        0xa4 => "Левый Alt",
        0xa5 => "Правый Alt",
        0x5b => "Левый Win",
        0x5c => "Правый Win",
        0x5d => "Menu",
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0d => "Enter",
        PAD_ENTER => "Num Enter",
        0x13 => "Pause",
        0x14 => "Caps Lock",
        0x1b => "Esc",
        0x20 => "Пробел",
        0x21 => "Page Up",
        0x22 => "Page Down",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "←",
        0x26 => "↑",
        0x27 => "→",
        0x28 => "↓",
        0x2c => "Print Screen",
        0x2d => "Insert",
        0x2e => "Delete",
        0x5f => "Сон",
        0x6a => "Num *",
        0x6b => "Num +",
        0x6d => "Num −",
        0x6e => "Num .",
        0x6f => "Num /",
        0x90 => "Num Lock",
        0x91 => "Scroll Lock",
        0xa6 => "Браузер: назад",
        0xa7 => "Браузер: вперёд",
        0xa8 => "Браузер: обновить",
        0xa9 => "Браузер: стоп",
        0xaa => "Браузер: поиск",
        0xab => "Браузер: избранное",
        0xac => "Браузер: домой",
        0xad => "Без звука",
        0xae => "Тише",
        0xaf => "Громче",
        0xb0 => "Медиа: вперёд",
        0xb1 => "Медиа: назад",
        0xb2 => "Медиа: стоп",
        0xb3 => "Медиа: пауза",
        0xb4 => "Почта",
        0xb5 => "Медиаплеер",
        0xb6 => "Приложение 1",
        0xb7 => "Калькулятор",
        0xba => ";",
        0xbb => "=",
        0xbc => ",",
        0xbd => "-",
        0xbe => ".",
        0xbf => "/",
        0xc0 => "`",
        0xdb => "[",
        0xdc => "\\",
        0xdd => "]",
        0xde => "'",
        0xe2 => "\\ |",
        _ => "",
    };
    match c {
        _ if !fixed.is_empty() => fixed.into(),
        0x30..=0x39 | 0x41..=0x5a => char::from(c as u8).to_string(),
        0x60..=0x69 => format!("Num {}", c - 0x60),
        0x70..=0x87 => format!("F{}", c - 0x6f),
        _ => format!("Клавиша {c}"),
    }
}

pub fn words(chord: &[Code]) -> String {
    chord.iter().map(|c| name(*c)).collect::<Vec<_>>().join(" + ")
}

pub fn code_of(vk: u16, scan: u16, extended: bool) -> Option<Code> {
    Some(match vk {
        0 | 0xe7 | 0xff => return None,
        3 => 0x13,
        0x10 | 0xa0 | 0xa1 if extended && scan == 0x2a => return None,
        0x10 => if scan == 0x36 { 0xa1 } else { 0xa0 },
        0x11 => if extended { 0xa3 } else { 0xa2 },
        0x12 => if extended { 0xa5 } else { 0xa4 },
        0x0d if extended => PAD_ENTER,
        0x2d if !extended => 0x60,
        0x23 if !extended => 0x61,
        0x28 if !extended => 0x62,
        0x22 if !extended => 0x63,
        0x25 if !extended => 0x64,
        0x0c if !extended => 0x65,
        0x27 if !extended => 0x66,
        0x24 if !extended => 0x67,
        0x26 if !extended => 0x68,
        0x21 if !extended => 0x69,
        0x2e if !extended => 0x6e,
        vk => vk,
    })
}

fn variants(c: Code) -> [Code; 2] {
    match c {
        WIN => [0x5b, 0x5c],
        PAD_ENTER => [0x0d, 0x0d],
        0x60 => [c, 0x2d],
        0x61 => [c, 0x23],
        0x62 => [c, 0x28],
        0x63 => [c, 0x22],
        0x64 => [c, 0x25],
        0x65 => [c, 0x0c],
        0x66 => [c, 0x27],
        0x67 => [c, 0x24],
        0x68 => [c, 0x26],
        0x69 => [c, 0x21],
        0x6e => [c, 0x2e],
        _ => [c, c],
    }
}

fn buttons(flags: u16) -> impl Iterator<Item = (Code, bool)> {
    [MOUSE_LEFT, MOUSE_RIGHT, MOUSE_MIDDLE, MOUSE_4, MOUSE_5].into_iter().enumerate().flat_map(move |(i, code)| {
        let down = (flags >> (i * 2) & 1 != 0).then_some((code, true));
        let up = (flags >> (i * 2 + 1) & 1 != 0).then_some((code, false));
        down.into_iter().chain(up)
    })
}

#[derive(Clone, PartialEq, Debug)]
pub enum News {
    Fire(Action, Chord),
    Held(Chord),
    Done(Chord),
}

#[derive(Default)]
struct Board {
    keys: Keys,
    held: Vec<(Code, Option<Instant>)>,
    record: Option<Vec<Code>>,
}

impl Board {
    fn feed(&mut self, code: Code, down: bool, now: Instant, real: impl Fn(Code) -> bool) -> Option<News> {
        if !down {
            self.held.retain(|h| h.0 != code);
            let peak = self.record.take_if(|p| p.contains(&code))?;
            return Some(News::Done(tidy(&peak)));
        }
        if self.held.iter().any(|h| h.0 == code) {
            return None;
        }
        self.held.retain(|h| h.1.is_none_or(|t| now.duration_since(t) < STALE) || variants(h.0).iter().any(|v| real(*v)));
        self.held.push((code, Some(now)));
        if let Some(peak) = &mut self.record {
            if peak.len() < WIDEST {
                peak.push(code);
            }
            return Some(News::Held(tidy(peak)));
        }
        let is_held = |want: Code| self.held.iter().any(|h| covers(want, h.0));
        self.keys
            .all()
            .filter(|(_, _, c)| c.iter().any(|k| covers(*k, code)) && c.iter().all(|k| is_held(*k)))
            .max_by_key(|(_, _, c)| c.len())
            .map(|(a, _, c)| News::Fire(a, c.clone()))
    }
}

enum Cmd {
    Keys(Keys),
    Record(bool),
}

pub struct Listener {
    tx: Sender<Cmd>,
    rest: Option<(Receiver<Cmd>, Box<dyn Fn(News) + Send>)>,
    event: HANDLE,
}

impl Listener {
    pub fn new(keys: &Keys, on: impl Fn(News) + Send + 'static) -> Listener {
        let (tx, rx) = channel();
        let event = unsafe { CreateEventW(None, false, false, None) }.unwrap_or_default();
        let mut me = Listener { tx, rest: Some((rx, Box::new(on))), event };
        if !keys.is_empty() {
            me.set(keys);
        }
        me
    }
    pub fn set(&mut self, keys: &Keys) {
        self.send(Cmd::Keys(keys.clone()));
    }
    pub fn record(&mut self, on: bool) {
        self.send(Cmd::Record(on));
    }
    fn send(&mut self, cmd: Cmd) {
        if let Some((rx, on)) = self.rest.take() {
            let event = self.event.0 as isize;
            let _ = std::thread::Builder::new().name("hotkeys".into()).stack_size(256 * 1024).spawn(move || run(rx, HANDLE(event as _), on));
        }
        let _ = self.tx.send(cmd);
        unsafe {
            let _ = SetEvent(self.event);
        }
    }
}

pub fn pressed_here(c: Code) -> bool {
    unsafe { GetKeyState(c as i32) < 0 }
}

fn pressed_anywhere(c: Code) -> bool {
    unsafe { GetAsyncKeyState(c as i32) < 0 }
}

fn listen(hwnd: HWND, usages: &[u16], on: bool) {
    let list: Vec<_> = usages
        .iter()
        .map(|usage| RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: *usage,
            dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
            hwndTarget: if on { hwnd } else { HWND::default() },
        })
        .collect();
    unsafe {
        let _ = RegisterRawInputDevices(&list, size_of::<RAWINPUTDEVICE>() as u32);
    }
}

fn run(rx: Receiver<Cmd>, event: HANDLE, on: Box<dyn Fn(News) + Send>) {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let Ok(hwnd) = CreateWindowExW(Default::default(), w!("STATIC"), w!(""), Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(instance.into()), None)
        else {
            return;
        };
        let pause = CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0).unwrap_or_default();
        let mut board = Board::default();
        let (mut keyboard, mut mouse) = (false, false);
        let mut buf = vec![0u64; 4096];
        loop {
            MsgWaitForMultipleObjectsEx(Some(&[event]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            loop {
                match rx.try_recv() {
                    Ok(Cmd::Keys(keys)) => board.keys = keys,
                    Ok(Cmd::Record(on)) => {
                        board.record = on.then(Vec::new);
                        board.held.clear();
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                }
            }
            let need_keyboard = board.record.is_some() || !board.keys.is_empty();
            let need_mouse = board.record.is_some() || board.keys.needs_mouse();
            if need_keyboard != std::mem::replace(&mut keyboard, need_keyboard) {
                listen(hwnd, &[6, 7], need_keyboard);
                board.held.clear();
            }
            if need_mouse != std::mem::replace(&mut mouse, need_mouse) {
                listen(hwnd, &[2], need_mouse);
                board.held.clear();
            }
            let (mut moves, mut presses) = (false, false);
            let mut take = |raw: &RAWINPUT| {
                if raw.header.dwType == RIM_TYPEKEYBOARD.0 {
                    presses = true;
                    let k = raw.data.keyboard;
                    let code = code_of(k.VKey, k.MakeCode, k.Flags & 2 != 0);
                    if let Some(news) = code.and_then(|c| board.feed(c, k.Flags & 1 == 0, Instant::now(), pressed_anywhere)) {
                        on(news);
                    }
                } else if raw.header.dwType == RIM_TYPEMOUSE.0 {
                    let flags = raw.data.mouse.Anonymous.Anonymous.usButtonFlags & 0x3ff;
                    moves |= flags == 0;
                    presses |= flags != 0;
                    for (code, down) in buttons(flags) {
                        if let Some(news) = board.feed(code, down, Instant::now(), pressed_anywhere) {
                            on(news);
                        }
                    }
                }
            };
            loop {
                let mut size = (buf.len() * 8) as u32;
                let n = GetRawInputBuffer(Some(buf.as_mut_ptr().cast()), &mut size, size_of::<RAWINPUTHEADER>() as u32);
                if n == 0 || n == u32::MAX {
                    break;
                }
                let mut at = buf.as_ptr().cast::<u8>();
                for _ in 0..n {
                    let raw = &*at.cast::<RAWINPUT>();
                    take(raw);
                    at = at.add((raw.header.dwSize as usize + 7) & !7);
                }
            }
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_INPUT {
                    let mut raw = RAWINPUT::default();
                    let mut size = size_of::<RAWINPUT>() as u32;
                    let got = GetRawInputData(HRAWINPUT(msg.lParam.0 as _), RID_INPUT, Some((&raw mut raw).cast()), &mut size, size_of::<RAWINPUTHEADER>() as u32);
                    if got != 0 && got != u32::MAX {
                        take(&raw);
                    }
                }
                DispatchMessageW(&msg);
            }
            if moves && !presses && !pause.is_invalid() && SetWaitableTimer(pause, &-30_000, 0, None, None, false).is_ok() {
                WaitForSingleObject(pause, 20);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LCTRL: Code = 0xa2;
    const RCTRL: Code = 0xa3;
    const LSHIFT: Code = 0xa0;
    const F9: Code = 0x78;
    const N: Code = 0x4e;
    const W: Code = 0x57;

    fn board(next: &[&[Code]], prev: &[&[Code]]) -> Board {
        let list = |l: &[&[Code]]| l.iter().map(|c| c.to_vec()).collect();
        Board { keys: Keys { next: list(next), prev: list(prev), ..Default::default() }, ..Default::default() }
    }
    fn down(b: &mut Board, c: Code) -> Option<Action> {
        match b.feed(c, true, Instant::now(), |_| true) {
            Some(News::Fire(a, _)) => Some(a),
            _ => None,
        }
    }
    fn up(b: &mut Board, c: Code) {
        b.feed(c, false, Instant::now(), |_| true);
    }

    #[test]
    fn single_keys_fire_once_per_press() {
        let mut b = board(&[&[F9]], &[&[MOUSE_4]]);
        assert_eq!(down(&mut b, F9), Some(Action::Next));
        assert_eq!(down(&mut b, F9), None);
        up(&mut b, F9);
        assert_eq!(down(&mut b, F9), Some(Action::Next));
        assert_eq!(down(&mut b, MOUSE_4), Some(Action::Prev));
    }

    #[test]
    fn combinations_mix_keyboard_and_mouse_in_any_order() {
        let mut b = board(&[&[CTRL, MOUSE_5]], &[&[N, MOUSE_4]]);
        assert_eq!(down(&mut b, RCTRL), None);
        assert_eq!(down(&mut b, MOUSE_5), Some(Action::Next));
        up(&mut b, MOUSE_5);
        assert_eq!(down(&mut b, MOUSE_5), Some(Action::Next));
        up(&mut b, MOUSE_5);
        up(&mut b, RCTRL);
        assert_eq!(down(&mut b, MOUSE_5), None);
        assert_eq!(down(&mut b, MOUSE_4), None);
        assert_eq!(down(&mut b, N), Some(Action::Prev));
    }

    #[test]
    fn the_longest_combination_wins_and_other_held_keys_do_not_matter() {
        let mut b = board(&[&[F9]], &[&[CTRL, F9]]);
        assert_eq!(down(&mut b, W), None);
        assert_eq!(down(&mut b, LSHIFT), None);
        assert_eq!(down(&mut b, F9), Some(Action::Next));
        up(&mut b, F9);
        assert_eq!(down(&mut b, LCTRL), None);
        assert_eq!(down(&mut b, F9), Some(Action::Prev));
    }

    #[test]
    fn a_key_whose_release_was_missed_does_not_stay_pressed() {
        let mut b = board(&[&[CTRL, F9]], &[]);
        let start = Instant::now();
        b.feed(LCTRL, true, start, |_| true);
        assert_eq!(b.feed(F9, true, start + Duration::from_secs(9), |_| false), None);
        b.feed(F9, false, start, |_| true);
        b.feed(LCTRL, true, start, |_| true);
        assert!(b.feed(F9, true, start + Duration::from_secs(9), |c| c == LCTRL).is_some());
    }

    #[test]
    fn recording_collects_everything_held_until_the_first_release() {
        let mut b = board(&[&[F9]], &[]);
        b.record = Some(Vec::new());
        up(&mut b, MOUSE_LEFT);
        let now = Instant::now();
        assert_eq!(b.feed(MOUSE_4, true, now, |_| true), Some(News::Held(vec![MOUSE_4])));
        assert_eq!(b.feed(RCTRL, true, now, |_| true), Some(News::Held(vec![CTRL, MOUSE_4])));
        assert_eq!(b.feed(F9, true, now, |_| true), Some(News::Held(vec![CTRL, F9, MOUSE_4])));
        assert_eq!(b.feed(F9, false, now, |_| true), Some(News::Done(vec![CTRL, F9, MOUSE_4])));
        assert_eq!(b.feed(RCTRL, false, now, |_| true), None);
        b.record = Some(Vec::new());
        b.feed(RCTRL, true, now, |_| true);
        assert_eq!(b.feed(RCTRL, false, now, |_| true), Some(News::Done(vec![RCTRL])));
    }

    #[test]
    fn physical_keys_are_told_apart() {
        assert_eq!(code_of(0x10, 0x36, false), Some(0xa1));
        assert_eq!(code_of(0x10, 0x2a, false), Some(0xa0));
        assert_eq!(code_of(0x10, 0x2a, true), None);
        assert_eq!(code_of(0x11, 0x1d, true), Some(RCTRL));
        assert_eq!(code_of(0x0d, 0x1c, true), Some(PAD_ENTER));
        assert_eq!((code_of(0x24, 0x47, false), code_of(0x24, 0x47, true)), (Some(0x67), Some(0x24)));
        assert_eq!(code_of(0xff, 0x45, false), None);
        assert_eq!(buttons(0x40).collect::<Vec<_>>(), [(MOUSE_4, true)]);
        assert_eq!(buttons(0x200 | 0x1).collect::<Vec<_>>(), [(MOUSE_LEFT, true), (MOUSE_5, false)]);
    }

    #[test]
    fn every_code_has_a_name() {
        for c in (1..0xff).filter(|c| known(*c)).chain([WIN, PAD_ENTER]) {
            assert!(!name(c).is_empty());
        }
        assert_eq!(words(&[CTRL, SHIFT, F9, MOUSE_4]), "Ctrl + Shift + F9 + Мышь 4");
        assert_eq!((name(0x87), name(0x69), name(0x41)), ("F24".into(), "Num 9".into(), "A".into()));
    }

    #[test]
    fn conflicts_are_found() {
        let mut k = Keys::default();
        k.assign(Action::Next, None, vec![CTRL, F9]);
        k.assign(Action::Prev, None, vec![MOUSE_4]);
        assert_eq!(k.owner(&[CTRL, F9]), Some((Action::Next, 0)));
        assert_eq!(k.owner(&[F9]), None);
        assert_eq!(k.crossing(&[F9], None), None);
        assert_eq!(k.crossing(&[CTRL], None), Some((Action::Next, vec![CTRL, F9])));
        assert_eq!(k.crossing(&[N, MOUSE_4], None), Some((Action::Prev, vec![MOUSE_4])));
        assert_eq!(k.crossing(&[N, MOUSE_4], Some((Action::Prev, 0))), None);
        k.assign(Action::Toggle, None, vec![CTRL, F9]);
        assert!(k.of(Action::Next).is_empty());
        assert_eq!(k.owner(&[CTRL, F9]), Some((Action::Toggle, 0)));
    }

    #[test]
    fn an_action_holds_three_combinations() {
        let mut k = Keys::default();
        for c in [0x70, 0x71, 0x72, 0x73] {
            k.assign(Action::Next, None, vec![c]);
        }
        assert_eq!(k.of(Action::Next), [vec![0x70], vec![0x71], vec![0x72]]);
        k.assign(Action::Next, Some(1), vec![0x79]);
        assert_eq!(k.of(Action::Next), [vec![0x70], vec![0x79], vec![0x72]]);
        k.assign(Action::Next, Some(2), vec![0x70]);
        assert_eq!(k.of(Action::Next), [vec![0x79], vec![0x70]]);
        k.erase(Action::Next, 0);
        k.erase(Action::Next, 7);
        assert_eq!(k.of(Action::Next), [vec![0x70]]);
        k.reset(Action::Next);
        assert!(k.is_empty());
    }

    #[test]
    fn saved_keys_survive_and_damaged_ones_are_dropped() {
        let mut k = Keys::default();
        k.assign(Action::Next, None, vec![CTRL, F9, MOUSE_5]);
        k.assign(Action::Prev, None, vec![RCTRL]);
        let text = serde_json::to_string(&k).unwrap();
        assert_eq!(serde_json::from_str::<Keys>(&text).unwrap().healed(), k);
        let bad = r#"{"next":[[],[9999],[120],[120],[121],[122],[123]],"prev":[[120],[1,2,4,5,6,65]],"later":1}"#;
        let healed = serde_json::from_str::<Keys>(bad).unwrap().healed();
        assert_eq!(healed.of(Action::Next), [vec![120], vec![121], vec![122]]);
        assert!(healed.of(Action::Prev).is_empty());
    }

    #[test]
    fn window_shortcuts_give_way_to_assigned_ones() {
        let mut k = Keys::default();
        k.assign(Action::Next, None, vec![CTRL, 0x27]);
        assert!(k.claims(0x27, true, |c| c == CTRL));
        assert!(!k.claims(0x27, false, |_| false));
        assert!(!k.claims(0x25, false, |c| c == CTRL));
        k.assign(Action::Prev, None, vec![N]);
        assert!(k.claims(N, false, |_| false) && !k.claims(N, true, |_| false));
        assert!(types_text(&[N]) && types_text(&[SHIFT, N]));
        assert!(!types_text(&[CTRL, N]) && !types_text(&[F9]) && !types_text(&[N, MOUSE_4]) && !types_text(&[0xa0]));
    }

    fn send(keys: &[(Code, bool)]) {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let list: Vec<_> = keys
            .iter()
            .map(|(vk, down)| {
                let mut i = INPUT { r#type: INPUT_KEYBOARD, ..Default::default() };
                i.Anonymous.ki = KEYBDINPUT { wVk: VIRTUAL_KEY(*vk), dwFlags: if *down { Default::default() } else { KEYEVENTF_KEYUP }, ..Default::default() };
                i
            })
            .collect();
        unsafe { SendInput(&list, size_of::<INPUT>() as i32) };
    }

    fn shake() {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let mut i = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
        i.Anonymous.mi = MOUSEINPUT { dwFlags: MOUSEEVENTF_MOVE, ..Default::default() };
        unsafe { SendInput(&[i], size_of::<INPUT>() as i32) };
    }

    fn busy() -> f64 {
        let (mut a, mut b, mut kernel, mut user) = Default::default();
        unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut kernel, &mut user) }.unwrap();
        [kernel, user].iter().map(|t| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64 / 1e4).sum()
    }

    #[test]
    #[ignore]
    fn live_hotkeys_answer_quickly() {
        const F22: Code = 0x85;
        const F23: Code = 0x86;
        const F24: Code = 0x87;
        let mut keys = Keys::default();
        keys.assign(Action::Next, None, vec![F24]);
        keys.assign(Action::Prev, None, vec![F22, F23]);
        for moving in [false, true] {
            if moving {
                keys.assign(Action::Toggle, None, vec![F22, MOUSE_5]);
            }
            let (tx, rx) = channel();
            let _listener = Listener::new(&keys, move |n| drop(tx.send((n, Instant::now()))));
            std::thread::sleep(Duration::from_millis(300));
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(!moving));
            let flag = stop.clone();
            let hand = std::thread::spawn(move || {
                while !flag.load(std::sync::atomic::Ordering::Relaxed) {
                    shake();
                    let next = Instant::now() + Duration::from_millis(1);
                    while Instant::now() < next {
                        std::hint::spin_loop();
                    }
                }
            });
            let mut spent = Vec::new();
            for i in 0..300 {
                let (press, expected): (&[Code], _) = if i % 5 == 0 { (&[F22, F23], Action::Prev) } else { (&[F24], Action::Next) };
                let begin = Instant::now();
                send(&press.iter().map(|k| (*k, true)).collect::<Vec<_>>());
                let (news, when) = rx.recv_timeout(Duration::from_secs(2)).expect("no answer");
                assert!(matches!(&news, News::Fire(a, _) if *a == expected), "{news:?}");
                spent.push(when.duration_since(begin).as_secs_f64() * 1000.0);
                send(&press.iter().map(|k| (*k, false)).collect::<Vec<_>>());
                std::thread::sleep(Duration::from_micros(1500 + i % 7 * 300));
            }
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            hand.join().unwrap();
            assert!(rx.recv_timeout(Duration::from_millis(100)).is_err(), "extra events");
            let before = busy();
            std::thread::sleep(Duration::from_millis(1000));
            let idle = busy() - before;
            println!("занятость после серии: {idle:.0} мс за секунду");
            assert!(idle < 60.0, "the thread does not sleep");
            spent.sort_by(f64::total_cmp);
            println!("мышь движется: {moving:5}  медиана {:.2} мс  99% {:.2} мс  худшее {:.2} мс", spent[150], spent[296], spent[299]);
        }
    }
}
