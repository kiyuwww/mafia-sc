use std::time::{Duration, Instant};

use crate::app::App;
use crate::gfx::{Al, R, T, black, r, t};
use crate::hotkeys::{self, ACTIONS, Action, Chord, MOUSE_LEFT, MOUSE_RIGHT, News, SLOTS};
use crate::icons as ic;
use crate::store;
use crate::ui::id;
use crate::tone::{self, ACCENT, FAINT, LINE, SHEET, SOFT, TEXT, milk};
use crate::views::{H2, SMALL, SUB, TITLE};

const WAIT: Duration = Duration::from_secs(8);
const CAP: T = t(12.5, 600);
const BIG_CAP: T = t(17.0, 600);

pub enum Why {
    Taken(Action),
    Click,
    Typing,
    Crosses(Action, Chord),
}

pub enum Stage {
    Listen { held: Chord, until: Instant },
    Ask { chord: Chord, why: Why },
}

pub struct Sheet {
    action: Action,
    slot: Option<usize>,
    born: u64,
    pub stage: Stage,
}

impl Sheet {
    pub fn listening(&self) -> bool {
        matches!(self.stage, Stage::Listen { .. })
    }
}

impl App {
    pub fn news(&mut self, news: News) {
        match news {
            News::Fire(action, chord) => {
                let typing = self.find.focus && self.in_front() && hotkeys::types_text(&chord);
                if self.sheet.is_none() && !self.on_login() && !typing && self.first_press(action, false) {
                    match action {
                        Action::Next => self.skip(),
                        Action::Prev => self.prev(),
                        Action::Toggle => self.toggle(),
                    }
                }
            }
            News::Held(chord) => {
                if let Some(Sheet { stage: Stage::Listen { held, until }, .. }) = &mut self.sheet {
                    (*held, *until) = (chord, Instant::now() + WAIT);
                }
            }
            News::Done(chord) => self.recorded(chord),
        }
        self.ui.busy = true;
    }

    pub fn first_press(&mut self, action: Action, panel: bool) -> bool {
        let echo = self.pressed.is_some_and(|(a, when, from)| a == action && from != panel && when.elapsed() < Duration::from_millis(300));
        if !echo {
            self.pressed = Some((action, Instant::now(), panel));
        }
        !echo
    }

    fn record(&mut self, action: Action, slot: Option<usize>) {
        self.sheet = Some(Sheet { action, slot, born: crate::app::clock(), stage: Stage::Listen { held: Vec::new(), until: Instant::now() + WAIT } });
        self.listener.record(true);
    }

    pub fn close_sheet(&mut self) {
        if self.sheet.take().is_some_and(|s| s.listening()) {
            self.listener.record(false);
        }
        self.ui.busy = true;
    }

    pub fn sheet_left_alone(&mut self) {
        if matches!(&self.sheet, Some(Sheet { stage: Stage::Listen { held, .. }, .. }) if held.is_empty()) {
            self.close_sheet();
        }
    }

    fn recorded(&mut self, chord: Chord) {
        if !self.in_front() && matches!(chord[..], [MOUSE_LEFT | MOUSE_RIGHT]) {
            return self.close_sheet();
        }
        let Some(sheet) = self.sheet.as_mut().filter(|s| s.listening()) else { return };
        let (action, slot) = (sheet.action, sheet.slot);
        let own = slot.map(|i| (action, i));
        self.listener.record(false);
        let why = match self.keys.owner(&chord) {
            Some(place) if Some(place) == own => {
                self.sheet = None;
                return;
            }
            Some((other, _)) if other == action => {
                self.sheet = None;
                return self.say(format!("{} уже назначено на это действие", hotkeys::words(&chord)));
            }
            Some((other, _)) => Some(Why::Taken(other)),
            None if matches!(chord[..], [MOUSE_LEFT | MOUSE_RIGHT]) => Some(Why::Click),
            None if hotkeys::types_text(&chord) => Some(Why::Typing),
            None => self.keys.crossing(&chord, own).map(|(other, c)| Why::Crosses(other, c)),
        };
        match why {
            Some(why) => self.sheet.as_mut().unwrap().stage = Stage::Ask { chord, why },
            None => self.bind(chord),
        }
    }

    pub fn accept(&mut self) {
        if let Some(Sheet { stage: Stage::Ask { chord, .. }, .. }) = &self.sheet {
            let chord = chord.clone();
            self.bind(chord);
        }
    }

    fn bind(&mut self, chord: Chord) {
        if let Some(sheet) = self.sheet.take() {
            self.keys.assign(sheet.action, sheet.slot, chord);
            self.keys_changed();
        }
    }

    fn keys_changed(&mut self) {
        self.listener.set(&self.keys);
        if !store::save_keys(&self.keys) {
            self.say("Не удалось сохранить горячие клавиши");
        }
        self.ui.busy = true;
    }

    fn caps_width(&mut self, chord: &[hotkeys::Code], st: T, pad: f32) -> f32 {
        let plus = st.size * 1.35;
        let keys: f32 = chord.iter().map(|c| self.g.measure(&hotkeys::name(*c), st).max(st.size * 0.7) + pad * 2.0).sum();
        keys + plus * chord.len().saturating_sub(1) as f32
    }

    fn caps(&mut self, chord: &[hotkeys::Code], x: f32, cy: f32, st: T, pad: f32) {
        let (h, plus) = (st.size * 2.0, st.size * 1.35);
        let mut x = x;
        for (i, c) in chord.iter().enumerate() {
            if i > 0 {
                self.g.text("+", r(x, cy - h / 2.0, plus, h), st, FAINT, Al::M);
                x += plus;
            }
            let label = hotkeys::name(*c);
            let w = self.g.measure(&label, st).max(st.size * 0.7) + pad * 2.0;
            let b = r(x, cy - h / 2.0, w, h);
            self.g.rrect(b.shift(0.0, 1.5), h * 0.28, black(0.35));
            self.g.rrect(b, h * 0.28, tone::CAP);
            self.g.stroke(b, h * 0.28, milk(0.13));
            self.g.text(&label, b, st, TEXT, Al::M);
            x += w;
        }
    }

    pub fn settings_page(&mut self, a: R, y: f32) -> f32 {
        self.g.text("Горячие клавиши", r(a.x, y, a.w, 28.0), H2, TEXT, Al::L);
        let note = "Работают в любой программе и в играх, даже когда Onyx свёрнут. Каждому действию можно назначить до трёх комбинаций из клавиш и кнопок мыши.";
        let mut y = y + 34.0 + self.g.para(note, r(a.x, y + 34.0, a.w.min(620.0), 40.0), SMALL, SOFT, Al::L) + 18.0;

        let mut rows = Vec::new();
        for action in ACTIONS {
            let chords = self.keys.of(action).to_vec();
            let mut place = Vec::new();
            let (left, right) = (a.x + 58.0, a.right() - 18.0);
            let (mut x, mut line) = (left, 0);
            for chord in &chords {
                let w = self.caps_width(chord, CAP, 9.0) + 42.0;
                if x > left && x + w > right {
                    (x, line) = (left, line + 1);
                }
                place.push(r(x, 62.0 + line as f32 * 46.0, w, 38.0));
                x += w + 8.0;
            }
            let h = if chords.is_empty() { 72.0 } else { 118.0 + line as f32 * 46.0 };
            rows.push((action, chords, place, h));
        }
        let all = r(a.x, y, a.w, rows.iter().map(|x| x.3).sum());
        self.g.rrect(all, 16.0, milk(0.05));
        self.g.stroke(all, 16.0, milk(0.08));
        for (n, (action, chords, place, h)) in rows.into_iter().enumerate() {
            if n > 0 {
                self.g.rect(r(a.x + 58.0, y, a.w - 58.0, 1.0 / self.g.scale), LINE);
            }
            let icon = match action {
                Action::Next => &ic::NEXT,
                Action::Prev => &ic::PREV,
                Action::Toggle => &ic::PLAY,
            };
            self.g.icon(icon, r(a.x + 20.0, y + 26.0, 20.0, 20.0), tone::IVORY.mix(tone::BAR, 0.2));
            let name_y = if chords.is_empty() { y + 16.0 } else { y + 26.0 };
            self.g.text(action.title(), r(a.x + 58.0, name_y, a.w - 330.0, 20.0), TITLE, TEXT, Al::L);
            if chords.is_empty() {
                self.g.text("Не назначено", r(a.x + 58.0, y + 37.0, 200.0, 18.0), SUB, FAINT, Al::L);
            }
            let mut x = a.right() - 18.0;
            if chords.len() < SLOTS {
                x -= 116.0;
                if self.pill(id(("key-add", n)), "Добавить", Some(&ic::PLUS), r(x, y + 19.0, 116.0, 34.0), false) {
                    self.record(action, None);
                }
                x -= 8.0;
            }
            if !chords.is_empty() {
                x -= 104.0;
                if self.pill(id(("key-reset", n)), "Сбросить", None, r(x, y + 19.0, 104.0, 34.0), false) {
                    self.keys.reset(action);
                    self.keys_changed();
                }
            }
            for (i, (chord, at)) in chords.iter().zip(place).enumerate() {
                let b = at.shift(0.0, y);
                let key = id(("key", n, i));
                let hit = self.ui.hit(key, b);
                let cross = r(b.right() - 32.0, b.cy() - 14.0, 28.0, 28.0);
                let h = self.ui.fade(key ^ 0x100, hit.hover);
                self.g.rrect(b, 11.0, milk(0.06 + 0.06 * h));
                self.caps(chord, b.x + 7.0, b.cy(), CAP, 9.0);
                if self.icon_btn(key ^ 0x10, &ic::CLOSE, cross, 12.0, SOFT) {
                    self.keys.erase(action, i);
                    self.keys_changed();
                } else if hit.click {
                    self.record(action, Some(i));
                }
            }
            y += h;
        }
        y += 18.0;
        if !self.keys.is_empty() {
            let sure = self.wipe.is_some_and(|t| t > self.ui.now);
            if sure {
                self.ui.wake_in(self.wipe.unwrap() - self.ui.now + 0.01);
            }
            let label = if sure { "Точно сбросить всё?" } else { "Сбросить всё" };
            if self.pill(id("keys-wipe"), label, Some(&ic::RETRY), r(a.x, y, if sure { 200.0 } else { 150.0 }, 36.0), sure) {
                if sure {
                    self.wipe = None;
                    self.keys = Default::default();
                    self.keys_changed();
                    self.say("Горячие клавиши сброшены");
                } else {
                    self.wipe = Some(self.ui.now + 3.0);
                    self.ui.busy = true;
                }
            }
            y += 54.0;
        }
        let small = "Чтобы изменить комбинацию, нажмите на неё. Onyx только слушает нажатия: программа, в которой вы работаете, тоже их получит. \
                     Ctrl + Alt + Del и Win + L Windows забирает себе. Пробел внутри окна Onyx по-прежнему ставит музыку на паузу.";
        y + self.g.para(small, r(a.x, y, a.w.min(620.0), 60.0), SUB, FAINT, Al::L)
    }

    pub fn key_sheet(&mut self) {
        let Some(sheet) = &self.sheet else { return };
        let (action, born) = (sheet.action, sheet.born);
        let win = self.window_rect();
        self.ui.shield(win);
        let k = self.ui.anim_from(id(("sheet", born)), 0.0, 1.0, 30.0);
        self.g.alpha = k;
        self.g.rect(win, black(0.5));

        enum Face {
            Listen(Chord, f32),
            Ask(Chord, String, &'static str),
        }
        let face = match &sheet.stage {
            Stage::Listen { held, until } => {
                Face::Listen(held.clone(), until.saturating_duration_since(Instant::now()).as_secs_f32() / WAIT.as_secs_f32())
            }
            Stage::Ask { chord, why } => {
                let (text, yes) = match why {
                    Why::Taken(other) => (format!("Эта комбинация уже назначена на «{}».", other.title()), "Перенести сюда"),
                    Why::Click => ("Она будет срабатывать при каждом щелчке в любой программе.".into(), "Всё равно назначить"),
                    Why::Typing => ("Она будет срабатывать и при наборе текста в любой программе.".into(), "Всё равно назначить"),
                    Why::Crosses(other, c) => (
                        format!("Пересекается с «{}» на «{}»: при нажатии длинной комбинации может сработать и короткая.", hotkeys::words(c), other.title()),
                        "Всё равно назначить",
                    ),
                };
                Face::Ask(chord.clone(), text, yes)
            }
        };
        let (w, h) = (470.0, if matches!(face, Face::Listen(..)) { 262.0 } else { 300.0 });
        let b = r(win.cx() - w / 2.0, win.cy() - h / 2.0 + 14.0 * (1.0 - k), w, h);
        self.g.shadow(b, 22.0, 50.0, 0.7, 18.0);
        self.g.rrect(b, 22.0, SHEET);
        self.g.grain(b, 22.0, 0.6);
        self.g.stroke(b, 22.0, milk(0.11));
        self.g.text(action.title(), r(b.x, b.y + 22.0, b.w, 26.0), t(18.0, 650), TEXT, Al::M);

        let zone = r(b.x + 24.0, b.y + 62.0, b.w - 48.0, 108.0);
        let listening = matches!(face, Face::Listen(..));
        self.g.rrect(zone, 14.0, black(0.28));
        self.g.stroke(zone, 14.0, if listening { ACCENT.a(0.65) } else { milk(0.08) });
        let chord = match &face {
            Face::Listen(c, _) | Face::Ask(c, ..) => c.clone(),
        };
        if chord.is_empty() {
            self.g.text("Нажмите клавишу, кнопку мыши или их сочетание", zone, t(14.0, 500), SOFT, Al::M);
        } else {
            let mut st = BIG_CAP;
            let mut wide = self.caps_width(&chord, st, 14.0);
            if wide > zone.w - 24.0 {
                st = CAP;
                wide = self.caps_width(&chord, st, 8.0);
                self.caps(&chord, zone.cx() - wide / 2.0, zone.cy(), st, 8.0);
            } else {
                self.caps(&chord, zone.cx() - wide / 2.0, zone.cy(), st, 14.0);
            }
        }
        match face {
            Face::Listen(_, left) => {
                self.g.rrect(r(zone.x + 14.0, zone.bottom() - 9.0, (zone.w - 28.0) * left, 3.0), 2.0, ACCENT.a(0.8));
                self.ui.wake_in(1.0 / 30.0);
                if self.pill(id("sheet-cancel"), "Отмена", None, r(b.cx() - 65.0, b.bottom() - 62.0, 130.0, 38.0), false) || left <= 0.0 {
                    self.close_sheet();
                }
            }
            Face::Ask(_, text, yes) => {
                self.g.para(&text, r(zone.x, zone.bottom() + 12.0, zone.w, 38.0), SMALL, SOFT, Al::M);
                if self.pill(id("sheet-yes"), yes, None, r(b.cx() - 161.0, b.bottom() - 60.0, 180.0, 38.0), true) {
                    self.accept();
                } else if self.pill(id("sheet-no"), "Отмена", None, r(b.cx() + 31.0, b.bottom() - 60.0, 130.0, 38.0), false) {
                    self.close_sheet();
                }
            }
        }
        self.g.alpha = 1.0;
    }
}
