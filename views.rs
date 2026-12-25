use std::rc::Rc;
use std::sync::Arc;

use crate::api::{Card, Post, Set, Shelf, Track, User};
use crate::app::{Act, App, Head, Login, Page, Route, WinCmd, art_url};
use crate::gfx::{Al, C, R, T, black, lerp, r, t};
use crate::icons::{self as ic, Icon};
use crate::images::Kind;
use crate::tone::*;
use crate::ui::{Scroll, id};

const SIDE: f32 = 232.0;
const TOP: f32 = 58.0;
const PAD: f32 = 30.0;
const ROW: f32 = 58.0;
const CARD: f32 = 172.0;
const BAR_H: f32 = 74.0;

const BODY: T = t(13.5, 500);
pub const SMALL: T = t(12.5, 400);
const TINY: T = t(11.0, 500);
pub const TITLE: T = t(14.0, 550);
const TITLE_ON: T = t(14.0, 700);
const ROW_T: T = t(13.0, 550);
const ROW_ON: T = t(13.0, 700);
pub const SUB: T = t(12.0, 400);
const TAG: T = t(10.0, 600);
pub const H2: T = t(20.0, 650).track(-0.2);

fn short(n: u64) -> String {
    let f = |v: f64, unit: &str| {
        let s = if v < 100.0 { format!("{v:.1}") } else { format!("{v:.0}") };
        format!("{} {unit}", s.trim_end_matches(".0").replace('.', ","))
    };
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => f((n as f64 / 1e3 * 10.0).floor() / 10.0, "тыс."),
        1_000_000..=999_999_999 => f((n as f64 / 1e6 * 10.0).floor() / 10.0, "млн"),
        _ => f(n as f64 / 1e9, "млрд"),
    }
}

fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

fn plural(n: u64, forms: [&str; 3]) -> String {
    let form = match (n % 10, n % 100) {
        (_, 11..=14) => 2,
        (1, _) => 0,
        (2..=4, _) => 1,
        _ => 2,
    };
    format!("{} {}", short(n), forms[if n >= 1000 { 2 } else { form }])
}

fn length(ms: u64) -> String {
    let min = ms / 60_000;
    if min >= 60 { format!("{} ч {} мин", min / 60, min % 60) } else { format!("{} мин", min.max(1)) }
}

impl App {
    pub fn paint(&mut self) {
        let win = self.window_rect();
        self.g.ground(win);
        if self.on_login() {
            self.login_screen();
        } else {
            let open = self.ui.anim(id("now"), if self.now_open { 1.0 } else { 0.0 }, 15.0);
            if open < 0.999 {
                let rest = (1.0 - open * 1.7).max(0.0);
                self.g.alpha = rest;
                self.content();
                self.topbar();
                self.sidebar();
                self.queue_panel();
                self.player_bar();
                self.g.alpha = 1.0;
            }
            if open > 0.001 {
                self.now_playing(open);
            }
        }
        self.key_sheet();
        self.window_buttons();
        self.menu_popup();
        self.toast_pill();
        if self.hud {
            let s = format!("{:.0} fps · кадр {:.2} мс", 1.0 / self.gap.max(1e-4), self.frame_ms);
            self.g.text(&s, r(win.w - 460.0, 14.0, 300.0, 20.0), TINY, ACCENT, Al::R);
            self.ui.busy = true;
        }
    }

    pub fn icon_btn(&mut self, key: u64, icon: &'static Icon, b: R, size: f32, c: C) -> bool {
        let hit = self.ui.hit(key, b);
        let h = self.ui.fade(key ^ 0x100, hit.hover);
        let k = self.ui.anim(key ^ 0x200, if hit.down { 0.86 } else { 1.0 }, 38.0);
        self.g.rrect(b.center(b.w.min(b.h)), 99.0, milk(0.1 * h));
        self.g.icon(icon, b.center(size * k), c.mix(milk(c.3.max(0.95)), h));
        hit.click
    }

    fn switch(&mut self, key: u64, icon: &'static Icon, b: R, size: f32, on: bool) -> bool {
        let k = self.ui.fade(key ^ 0x600, on);
        self.g.rrect(b.center(b.w.min(b.h)), 99.0, milk(0.17 * k));
        self.icon_btn(key, icon, b, size, SOFT.mix(ACCENT, k))
    }

    pub fn pill(&mut self, key: u64, label: &str, icon: Option<&'static Icon>, b: R, primary: bool) -> bool {
        let hit = self.ui.hit(key, b);
        let h = self.ui.fade(key ^ 0x100, hit.hover);
        let k = self.ui.anim(key ^ 0x200, if hit.down { 0.965 } else { 1.0 }, 38.0);
        let b = b.scale(k);
        let (fill, ink) = if primary { (IVORY.mix(milk(1.0), h), INK) } else { (milk(0.09 + 0.06 * h), TEXT) };
        self.g.rrect(b, 99.0, fill);
        if !primary {
            self.g.stroke(b, 99.0, milk(0.07 + 0.05 * h));
        }
        let st = t(13.5, 600);
        let w = self.g.measure(label, st);
        let iw = if icon.is_some() { 22.0 } else { 0.0 };
        let x = b.cx() - (w + iw) / 2.0;
        if let Some(icon) = icon {
            self.g.icon(icon, r(x - 1.0, b.cy() - 8.0, 16.0, 16.0), ink);
        }
        self.g.text(label, r(x + iw, b.y, w + 4.0, b.h), st, ink, Al::L);
        hit.click
    }

    fn cover(&mut self, url: Option<&str>, b: R, rad: f32) {
        let px = (b.w * self.g.scale).round().max(1.0);
        let got = url.and_then(|u| self.img.get(&art_url(u, px), px as u32, Kind::Cover, self.ui.now));
        let shown = got.as_ref().map_or(0.0, |g| g.1);
        if shown < 1.0 {
            self.g.rrect(b, rad, TILE);
            if url.is_none() {
                self.g.icon(&ic::MUSIC, b.center(b.w * 0.36), milk(0.22));
            }
        }
        if let Some((bmp, a)) = got {
            self.ui.busy |= a < 1.0;
            self.g.image(&bmp, b, rad, a);
        }
        self.g.stroke(b, rad, milk(0.07));
    }

    fn eq(&mut self, b: R, c: C) {
        let on = self.playing() && !self.buffering();
        let live = self.ui.fade(id("eq"), on);
        let level = (self.level() * 1.3).clamp(0.25, 1.0);
        let now = self.ui.now as f32;
        for i in 0..3 {
            let wave = 0.55 + 0.45 * (now * (7.3 + i as f32 * 2.1) + i as f32 * 1.7).sin();
            let h = lerp(0.18, 0.2 + 0.8 * wave * level, live) * b.h;
            let x = b.x + i as f32 * (b.w - 3.0) / 2.0;
            self.g.rrect(r(x, b.bottom() - h, 3.0, h), 1.5, c);
        }
        if on && self.focused {
            self.ui.wake_in(1.0 / 25.0);
        }
    }

    fn spinner(&mut self, x: f32, y: f32, rad: f32, c: C) {
        let turn = (self.ui.now * 1.15).fract() as f32;
        self.g.arc(x, y, rad, turn, 0.28, 2.0, c);
        self.ui.wake_in(1.0 / 90.0);
    }

    fn scrollbar(&mut self, s: &mut Scroll, key: u64, view: R, content: f32) {
        let track = r(view.right() - 9.0, view.y + 6.0, 5.0, view.h - 12.0);
        if let Some((b, a)) = self.ui.scrollbar(s, key, track, view.h, content) {
            self.g.rrect(b, 4.0, milk(0.28 * a));
        }
    }

    fn sidebar(&mut self) {
        let h = self.g.h;
        self.g.icon(&ic::MARK, r(22.0, 18.0, 22.0, 22.0), TEXT);
        self.g.text("Onyx", r(52.0, 16.0, 120.0, 26.0), t(16.0, 650).track(-0.1), TEXT, Al::L);

        let here = self.route();
        let signed = self.me.is_some();
        let mut items: Vec<(&'static Icon, &str, Route)> = vec![(&ic::HOME, "Главная", Route::Home)];
        if signed {
            items.push((&ic::FEED, "Лента", Route::Feed));
        }
        let first = if signed { items.len() } else { usize::MAX };
        if !signed && self.has_history() {
            items.push((&ic::CLOCK, "История", Route::History));
        }
        if signed {
            items.push((&ic::HEART, "Любимые", Route::Likes));
            items.push((&ic::LIST, "Плейлисты", Route::Library));
            items.push((&ic::USERS, "Подписки", Route::Following));
            items.push((&ic::CLOCK, "История", Route::History));
        }
        let place = |i: usize| 66.0 + i as f32 * 38.0 + if i >= first { 38.0 } else { 0.0 };
        let active = items.iter().position(|x| x.2 == here);
        let a = self.ui.fade(id("nav-a"), active.is_some());
        if let Some(i) = active {
            if a < 0.05 {
                self.ui.set(id("nav-y"), place(i));
            }
            self.ui.anim(id("nav-y"), place(i), 26.0);
        }
        let y = self.ui.anim_from(id("nav-y2"), 66.0, active.map_or(66.0, place), 26.0);
        self.g.rrect(r(12.0, y, SIDE - 24.0, 36.0), 10.0, milk(0.15 * a));
        if signed {
            self.g.text("МЕДИАТЕКА", r(24.0, place(first) - 26.0, 160.0, 18.0), t(10.5, 600).track(0.7), FAINT, Al::L);
        }
        for (i, (icon, label, route)) in items.iter().enumerate() {
            let b = r(12.0, place(i), SIDE - 24.0, 36.0);
            let key = id(("nav", i));
            let hit = self.ui.hit(key, b);
            let hov = self.ui.fade(key ^ 0x100, hit.hover && active != Some(i));
            self.g.rrect(b, 10.0, milk(0.06 * hov));
            let c = if active == Some(i) { milk(1.0) } else { milk(0.72 + 0.2 * hov) };
            self.g.icon(icon, r(b.x + 11.0, b.cy() - 9.0, 18.0, 18.0), c);
            self.g.text(label, r(b.x + 40.0, b.y, b.w - 48.0, b.h), t(13.5, 550), c, Al::L);
            if hit.click {
                self.go(route.clone());
            }
        }

        let foot = 64.0;
        let from = place(items.len()) + 14.0;
        let sets = self.library.clone();
        if !sets.is_empty() && h - foot - from > 60.0 {
            let view = r(0.0, from, SIDE, h - foot - from);
            self.g.rect(r(24.0, from, SIDE - 48.0, 1.0 / self.g.scale), LINE);
            self.g.clip(view);
            self.ui.push_clip(view);
            let total = sets.len() as f32 * 46.0 + 20.0;
            let mut sc = self.side_scroll;
            let off = self.ui.scroll(&mut sc, id("side"), view, total);
            for (i, s) in sets.iter().enumerate() {
                let b = r(12.0, from + 10.0 + i as f32 * 46.0 - off, SIDE - 24.0, 44.0);
                if !b.hits(&view) {
                    continue;
                }
                let route = Route::Set(s.id.clone());
                let key = id(("side", &s.id));
                let hit = self.ui.hit(key, b);
                let on = here == route;
                let hov = self.ui.fade(key ^ 0x100, hit.hover || on);
                self.g.rrect(b, 10.0, milk(0.075 * hov));
                self.cover(s.art.as_deref(), r(b.x + 6.0, b.y + 6.0, 32.0, 32.0), 6.0);
                self.g.text(&s.title, r(b.x + 48.0, b.y + 5.0, b.w - 56.0, 18.0), t(13.0, 500), milk(0.78 + 0.18 * hov), Al::L);
                self.g.text(&s.user.name, r(b.x + 48.0, b.y + 22.0, b.w - 56.0, 16.0), t(11.5, 400), FAINT, Al::L);
                if hit.click {
                    self.go(route);
                }
            }
            self.scrollbar(&mut sc, id("side-bar"), view, total);
            self.side_scroll = sc;
            self.ui.pop_clip();
            self.g.unclip();
        }

        let b = r(12.0, h - foot + 6.0, SIDE - 24.0, 48.0);
        match self.me.clone() {
            Some(me) => {
                let hit = self.ui.hit(id("me"), b);
                let hov = self.ui.fade(id("me-h"), hit.hover);
                self.g.rrect(b, 12.0, milk(0.07 * hov));
                self.cover(me.avatar.as_deref(), r(b.x + 8.0, b.y + 8.0, 32.0, 32.0), 16.0);
                self.g.text(&me.name, r(b.x + 50.0, b.y, b.w - 96.0, b.h), BODY, TEXT, Al::L);
                if hit.click || hit.right {
                    self.open_menu(vec![
                        (&ic::USER, "Мой профиль".into(), Act::User(me.id)),
                        (&ic::OPEN, "Открыть на сайте".into(), Act::Open(me.url.clone())),
                        (&ic::LOGOUT, "Выйти".into(), Act::Logout),
                    ]);
                }
            }
            None => {
                let busy = matches!(self.login, Login::Waiting | Login::Loading);
                let label = if busy { "Входим…" } else { "Войти в SoundCloud" };
                if self.pill(id("side-login"), label, None, r(16.0, h - foot + 10.0, SIDE - 76.0, 38.0), true) && !busy {
                    self.sign_in();
                }
            }
        }
        let tint = if here == Route::Settings { milk(0.96) } else { SOFT };
        if self.icon_btn(id("gear"), &ic::GEAR, r(SIDE - 52.0, h - foot + 12.0, 36.0, 36.0), 19.0, tint) {
            self.go(Route::Settings);
        }
    }

    fn topbar(&mut self) {
        let w = self.g.w;
        self.g.veil(r(SIDE, TOP - 10.0, w - SIDE, 18.0), 1.0, 0.0, false);
        let back = if self.nav_at > 0 { SOFT } else { milk(0.24) };
        let ahead = if self.nav_at + 1 < self.nav.len() { SOFT } else { milk(0.24) };
        if self.icon_btn(id("back"), &ic::LEFT, r(SIDE + 22.0, 12.0, 32.0, 32.0), 18.0, back) {
            self.history(-1);
        }
        if self.icon_btn(id("ahead"), &ic::RIGHT, r(SIDE + 54.0, 12.0, 32.0, 32.0), 18.0, ahead) {
            self.history(1);
        }
        let b = r(SIDE + 98.0, 11.0, (w - SIDE - 300.0).clamp(220.0, 360.0), 34.0);
        self.search_field(b);
    }

    fn search_field(&mut self, b: R) {
        let key = id("find");
        let hit = self.ui.hit(key, b);
        let on = self.ui.fade(key ^ 0x100, self.find.focus);
        let hov = self.ui.fade(key ^ 0x200, hit.hover);
        self.g.rrect(b, 11.0, milk(0.075 + 0.025 * hov + 0.03 * on));
        self.g.stroke(b, 11.0, milk(0.07 + 0.15 * on));
        self.g.icon(&ic::SEARCH, r(b.x + 11.0, b.cy() - 8.0, 16.0, 16.0), milk(0.58 + 0.3 * on));
        let area = r(b.x + 35.0, b.y, b.w - 66.0, b.h);
        let st = t(13.5, 450);
        let text = self.find.text.clone();
        if text.is_empty() {
            self.g.text("Поиск треков, артистов, плейлистов", area, st, FAINT, Al::L);
        }
        if hit.held {
            let at = self.g.caret_at(&text, st, self.ui.mx - area.x + self.find.shift);
            let extend = self.ui.anim(key ^ 0x300, 1.0, 1000.0) > 0.5;
            self.find.place(at, extend);
            self.find.touched = self.ui.now;
        } else {
            self.ui.set(key ^ 0x300, 0.0);
        }
        if hit.double {
            self.find.select_all();
        }
        let caret = self.g.caret_x(&text, st, self.find.caret as u32);
        let shift = &mut self.find.shift;
        *shift = shift.clamp((caret - area.w + 2.0).max(0.0), caret.max(0.0));
        let shift = *shift;
        self.g.clip(area);
        if self.find.focus {
            let (a, z) = self.find.selection();
            if a != z {
                let (x0, x1) = (self.g.caret_x(&text, st, a as u32), self.g.caret_x(&text, st, z as u32));
                self.g.rrect(r(area.x + x0 - shift, b.y + 7.0, x1 - x0, b.h - 14.0), 3.0, ACCENT.a(0.26));
            }
        }
        let tw = self.g.measure(&text, st) + 8.0;
        self.g.text(&text, r(area.x - shift, area.y, tw.max(area.w), area.h), st, TEXT, Al::L);
        self.g.unclip();
        if self.find.focus {
            let blink = (self.ui.now - self.find.touched) % 1.1;
            if blink < 0.6 {
                self.g.rect(r(area.x + caret - shift, b.y + 9.0, 1.4, b.h - 18.0), ACCENT);
            }
            self.ui.wake_in(if blink < 0.6 { 0.6 - blink } else { 1.1 - blink } + 0.005);
        }
        if !text.is_empty() && self.icon_btn(id("find-x"), &ic::CLOSE, r(b.right() - 30.0, b.y + 4.0, 26.0, 26.0), 13.0, SOFT) {
            self.find.set("");
            self.find.focus = true;
        }
        if hit.click && !text.is_empty() && !matches!(self.route(), Route::Find(..)) && self.find.selection() == (0, text.encode_utf16().count()) {
            self.go(Route::Find(self.find_kind, text.trim().to_owned()));
        }
    }

    fn window_buttons(&mut self) {
        let w = self.g.w;
        let zoomed = unsafe { windows::Win32::UI::WindowsAndMessaging::IsZoomed(self.hwnd) }.as_bool();
        let list: [(&str, &'static Icon); 3] =
            [("win-min", &ic::WIN_MIN), ("win-max", if zoomed { &ic::WIN_RESTORE } else { &ic::WIN_MAX }), ("win-close", &ic::CLOSE)];
        for (i, (name, icon)) in list.into_iter().enumerate() {
            let b = r(w - 134.0 + i as f32 * 42.0, 8.0, 38.0, 30.0);
            let key = id(name);
            let hit = self.ui.hit(key, b);
            let h = self.ui.fade(key ^ 0x100, hit.hover);
            let fill = if i == 2 { CLOSE.a(0.95 * h) } else { milk(0.11 * h) };
            self.g.rrect(b, 9.0, fill);
            self.g.icon(icon, b.center(if i == 2 { 14.0 } else { 16.0 }), milk(0.7 + 0.3 * h));
            if hit.click {
                self.cmds.push([WinCmd::Minimize, WinCmd::Maximize, WinCmd::Close].into_iter().nth(i).unwrap());
            }
        }
    }

    fn content(&mut self) {
        let route = self.route();
        self.ensure(&route);
        let view = r(SIDE, TOP - 10.0, self.g.w - SIDE, self.g.h - TOP + 10.0);
        let show = self.ui.anim_from(id("page"), 1.0, 1.0, 16.0);
        let was = self.g.alpha;
        self.g.clip(view);
        self.ui.push_clip(view);
        let mut page = self.pages.remove(&route).unwrap_or_default();
        self.g.alpha = was * show;
        let lift = (1.0 - show) * 16.0;

        let key = id(("scroll", &route));
        let height = id(("height", &route));
        let total = self.shelf_x.get(&height).copied().unwrap_or(0.0);
        let mut sc = page.scroll;
        let off = self.ui.scroll(&mut sc, key, view, total);
        let area = r(view.x + PAD, view.y + 14.0 - off + lift, view.w - PAD * 2.0, view.h);
        let end = self.page(&route, &mut page, area, view);
        let content = end - area.y + 14.0 + BAR_H + 50.0;
        if (content - total).abs() > 0.5 {
            self.shelf_x.insert(height, content);
            self.ui.busy = true;
        }
        if page.next.is_some() && page.err.is_none() && content - off - view.h < 1600.0 {
            self.more(&route, &mut page);
        }
        self.scrollbar(&mut sc, key ^ 0x1000, r(view.x, view.y + 10.0, view.w, view.h - BAR_H - 30.0), content);
        page.scroll = sc;
        self.pages.insert(route, page);
        self.g.alpha = was;
        if self.q.current().is_some() {
            let bar = self.g.h - BAR_H - 14.0;
            self.g.veil(r(view.x, bar - 56.0, view.w, 64.0), 0.0, 1.0, false);
            self.g.ground(r(view.x, bar + 8.0, view.w, BAR_H + 6.0));
        }
        self.ui.pop_clip();
        self.g.unclip();
    }

    fn page(&mut self, route: &Route, p: &mut Page, a: R, view: R) -> f32 {
        let mut y = a.y;
        let title = match route {
            Route::Home => Some(self.greeting()),
            Route::Feed => Some("Лента".into()),
            Route::Likes => Some("Любимые".into()),
            Route::Library => Some("Плейлисты".into()),
            Route::Following => Some("Подписки".into()),
            Route::History => Some("История".into()),
            Route::Find(_, q) => Some(format!("«{q}»")),
            Route::Settings => Some("Настройки".into()),
            _ => None,
        };
        if let Some(title) = title {
            self.g.text(&title, r(a.x, y, a.w - 200.0, 46.0), t(32.0, 700).track(-0.6), TEXT, Al::L);
            if matches!(route, Route::Likes | Route::History | Route::Feed) && !(p.tracks.is_empty() && p.posts.is_empty()) {
                let b = r(a.right() - 268.0, y + 5.0, 126.0, 36.0);
                if p.posts.is_empty() {
                    self.play_buttons(b, &p.tracks, p.next.clone());
                } else {
                    self.play_buttons(b, &tracks_of(&p.posts), p.next.clone());
                }
            }
            y += 62.0;
        }
        if *route == Route::Settings {
            return self.settings_page(a, y);
        }
        if let Route::Find(kind, q) = route {
            y = self.find_tabs(*kind, q, a.x, y);
        }
        if let Route::User(who, tab) = *route {
            if let Some(u) = self.people.get(&who).cloned().flatten() {
                y = self.user_header(&u, a, view, p);
                const TABS: [&str; 6] = ["Все", "Популярные", "Треки", "Альбомы", "Плейлисты", "Репосты"];
                if let Some(k) = self.tabs("person", &TABS, tab as usize, a.x, y) {
                    self.go(Route::User(who, k as u8));
                }
                y += 54.0;
            } else if p.err.is_none() {
                return self.skeleton(route, a, y + 20.0);
            }
        }
        if let Some(e) = p.err {
            let mid = r(a.x, y + 90.0, a.w, 24.0);
            self.g.text(&e.text(), mid, t(15.0, 500), SOFT, Al::M);
            if self.pill(id("retry"), "Повторить", Some(&ic::RETRY), r(a.cx() - 68.0, y + 130.0, 136.0, 38.0), false) {
                p.err = None;
                self.retry();
                self.ui.busy = true;
            }
            return y + 200.0;
        }
        if p.loaded.is_none() {
            if let (Route::Find(kind, _), Some(old)) = (route, self.shown_find.clone())
                && matches!(&old, Route::Find(k, _) if k == kind)
                && let Some(mut prev) = self.pages.remove(&old)
            {
                let was = self.g.alpha;
                self.g.alpha *= 0.45;
                let end = self.lists(&old, &mut prev, a, y, view);
                self.g.alpha = was;
                self.pages.insert(old, prev);
                return end;
            }
            return self.skeleton(route, a, y);
        }
        match p.head.clone() {
            Head::Set(s) => y = self.set_header(&s, a, view),
            Head::None => {}
        }
        if *route == Route::Home && !self.recent.cards.is_empty() {
            let recent = self.recent.clone();
            y = self.shelf(&recent, a, y, view) + 30.0;
        }
        self.lists(route, p, a, y, view)
    }

    fn greeting(&self) -> String {
        let hour = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }.wHour;
        let hello = match hour {
            5..=11 => "Доброе утро",
            12..=17 => "Добрый день",
            18..=22 => "Добрый вечер",
            _ => "Доброй ночи",
        };
        hello.into()
    }

    fn lists(&mut self, route: &Route, p: &mut Page, a: R, mut y: f32, view: R) -> f32 {
        if !p.posts.is_empty() {
            y = self.posts(&p.posts, a, y, view, p.next.clone(), matches!(route, Route::Feed | Route::User(_, 0)));
        }
        for shelf in &p.shelves {
            y = self.shelf(shelf, a, y, view) + 30.0;
        }
        if !p.tracks.is_empty() {
            y = self.tracks(&p.tracks, a, y, view, p.next.clone(), "row");
        }
        if !p.sets.is_empty() {
            let cards = p.sets.iter().map(|s| Card::Set(s.clone())).collect::<Vec<_>>();
            y = self.grid(&cards, a, y, view);
        }
        if !p.users.is_empty() {
            let cards = p.users.iter().map(|u| Card::User(u.clone())).collect::<Vec<_>>();
            y = self.grid(&cards, a, y, view);
        }
        if p.loading && p.loaded.is_some() && p.next.is_none() && !(p.tracks.is_empty() && p.posts.is_empty()) {
            self.spinner(a.cx(), y + 26.0, 9.0, SOFT);
            y += 52.0;
        }
        let empty = p.posts.is_empty() && p.shelves.is_empty() && p.tracks.is_empty() && p.sets.is_empty() && p.users.is_empty();
        if empty && !p.loading {
            let note = match route {
                Route::Find(..) => "Ничего не нашлось",
                Route::User(_, 1 | 2) => "Здесь пока нет треков",
                Route::User(_, 3) => "Здесь пока нет альбомов",
                Route::User(_, 4) => "Здесь пока нет плейлистов",
                Route::User(_, 5) => "Здесь пока нет репостов",
                Route::Likes => "Здесь появятся треки, которые вы отметите сердцем",
                _ => "Пока пусто",
            };
            self.g.text(note, r(a.x, y + 90.0, a.w, 24.0), t(15.0, 500), SOFT, Al::M);
            y += 160.0;
        }
        y
    }

    fn find_tabs(&mut self, kind: u8, q: &str, x: f32, y: f32) -> f32 {
        if let Some(k) = self.tabs("find", &["Треки", "Артисты", "Плейлисты", "Альбомы"], kind as usize, x, y) {
            self.find_kind = k as u8;
            self.go(Route::Find(k as u8, q.to_owned()));
        }
        y + 52.0
    }

    fn tabs(&mut self, name: &str, labels: &[&str], kind: usize, x: f32, y: f32) -> Option<usize> {
        let mut chosen = None;
        let st = t(13.0, 550);
        let mut at = x;
        let mut boxes = Vec::new();
        for l in labels {
            let w = self.g.measure(l, st) + 30.0;
            boxes.push(r(at, y, w, 32.0));
            at += w + 4.0;
        }
        let on = boxes[kind];
        let bx = self.ui.anim(id((name, "x")), on.x - x, 26.0);
        let bw = self.ui.anim(id((name, "w")), on.w, 26.0);
        self.g.rrect(r(x + bx, y, bw, 32.0), 16.0, IVORY);
        for (i, (b, l)) in boxes.iter().zip(labels).enumerate() {
            let key = id((name, "tab", i));
            let hit = self.ui.hit(key, *b);
            let h = self.ui.fade(key ^ 0x100, hit.hover && i != kind);
            let sel = self.ui.fade(key ^ 0x200, i == kind);
            self.g.rrect(*b, 16.0, milk(0.08 * h));
            self.g.text(l, *b, st, SOFT.mix(INK, sel), Al::M);
            if hit.click && i != kind {
                chosen = Some(i);
            }
        }
        chosen
    }

    fn skeleton(&mut self, route: &Route, a: R, y: f32) -> f32 {
        let pulse = 0.5 + 0.5 * (self.ui.now * 3.0).sin() as f32;
        let c = milk(0.045 + 0.03 * pulse);
        self.ui.wake_in(1.0 / 30.0);
        match route {
            Route::Home | Route::Library | Route::Following | Route::Find(1..=3, _) | Route::User(_, 3 | 4) => {
                for row in 0..2 {
                    let y = y + row as f32 * (CARD + 110.0);
                    self.g.rrect(r(a.x, y, 190.0, 20.0), 6.0, c);
                    for i in 0..(a.w / (CARD + 20.0)) as i32 {
                        let x = a.x + i as f32 * (CARD + 20.0);
                        self.g.rrect(r(x, y + 38.0, CARD, CARD), 12.0, c);
                        self.g.rrect(r(x, y + CARD + 50.0, 120.0, 12.0), 4.0, c);
                    }
                }
            }
            _ => {
                for i in 0..9 {
                    let y = y + i as f32 * ROW;
                    self.g.rrect(r(a.x + 10.0, y + 8.0, 42.0, 42.0), 8.0, c);
                    self.g.rrect(r(a.x + 66.0, y + 13.0, 220.0, 12.0), 4.0, c);
                    self.g.rrect(r(a.x + 66.0, y + 33.0, 130.0, 10.0), 4.0, c);
                }
            }
        }
        y + 500.0
    }

    fn play_buttons(&mut self, b: R, tracks: &[Arc<Track>], more: Option<String>) {
        if self.pill(id("play-all"), "Слушать", Some(&ic::PLAY), b, true) {
            self.q.shuffle = false;
            self.play_list(tracks.to_vec(), 0, more.clone());
        }
        if self.pill(id("mix-all"), "Вперемешку", Some(&ic::SHUFFLE), r(b.right() + 10.0, b.y, 132.0, b.h), false) {
            self.play_tracks(tracks.to_vec(), true, more);
        }
    }

    fn ambient(&mut self, art: Option<&str>, b: R, view: R, strength: f32) {
        let Some(url) = art else { return };
        if let Some((bmp, a)) = self.img.get(&art_url(url, 200.0), 40, Kind::Blur, self.ui.now) {
            self.ui.busy |= a < 1.0;
            self.g.image(&bmp, b, 0.0, strength * a);
            self.g.veil(b, 0.1, 1.0, false);
            self.g.veil(r(view.x, b.y, 200.0, b.h), 1.0, 0.0, true);
            self.g.veil(r(view.x, view.y, view.w, 90.0), 1.0, 0.0, false);
        }
    }

    fn set_header(&mut self, s: &Arc<Set>, a: R, view: R) -> f32 {
        self.ambient(s.art.as_deref(), r(view.x, a.y - 60.0, view.w, 400.0), view, 0.55);
        let art = r(a.x, a.y + 14.0, 212.0, 212.0);
        self.g.shadow(art, 16.0, 40.0, 0.55, 18.0);
        self.cover(s.art.as_deref(), art, 16.0);
        let x = art.right() + 28.0;
        let w = a.right() - x;
        let kind = if s.album { "АЛЬБОМ" } else { "ПЛЕЙЛИСТ" };
        self.g.text(kind, r(x, art.y + 14.0, w, 16.0), t(10.5, 600).track(0.9), SOFT, Al::L);
        let st = t(if s.title.chars().count() > 34 { 26.0 } else { 34.0 }, 700).track(-0.6);
        let h = self.g.para(&s.title, r(x, art.y + 34.0, w, 84.0), st, TEXT, Al::L);
        let mut y = art.y + 34.0 + h + 8.0;
        if !s.user.name.is_empty() {
            let nw = self.g.measure(&s.user.name, t(14.0, 550)).min(w);
            let b = r(x, y, nw + 2.0, 22.0);
            let hit = self.ui.hit(id("set-owner"), b);
            let hov = self.ui.fade(id("set-owner-h"), hit.hover);
            self.g.text(&s.user.name, r(x, y, w, 22.0), t(14.0, 550), milk(0.78 + 0.2 * hov), Al::L);
            if hit.click && s.user.id != 0 {
                self.go(Route::User(s.user.id, 0));
            }
            y += 24.0;
        }
        let total = if s.dur > 0 { s.dur } else { s.tracks.iter().map(|t| t.dur).sum() };
        let info = format!("{} · {}", plural(s.tracks.len() as u64, ["трек", "трека", "треков"]), length(total));
        self.g.text(&info, r(x, y, w, 20.0), SMALL, SOFT, Al::L);
        if !s.tracks.is_empty() {
            self.play_buttons(r(x, art.bottom() - 38.0, 126.0, 38.0), &s.tracks, None);
        }
        art.bottom() + 30.0
    }

    fn user_header(&mut self, u: &Arc<User>, a: R, view: R, p: &Page) -> f32 {
        self.ambient(u.avatar.as_deref(), r(view.x, a.y - 60.0, view.w, 340.0), view, 0.55);
        let art = r(a.x, a.y + 14.0, 152.0, 152.0);
        self.g.shadow(art, 76.0, 36.0, 0.5, 14.0);
        self.cover(u.avatar.as_deref(), art, 76.0);
        let x = art.right() + 28.0;
        let w = a.right() - x;
        let nw = self.g.text(&u.name, r(x, art.y + 14.0, w - 30.0, 46.0), t(34.0, 700).track(-0.6), TEXT, Al::L);
        if u.verified {
            self.g.circle(x + nw + 19.0, art.y + 38.0, 9.0, IVORY);
            self.g.icon(&ic::CHECK, r(x + nw + 13.0, art.y + 32.0, 12.0, 12.0), INK);
        }
        let mut info = plural(u.followers, ["подписчик", "подписчика", "подписчиков"]);
        info += &format!(" · {}", plural(u.tracks, ["трек", "трека", "треков"]));
        if !u.city.is_empty() {
            info += &format!(" · {}", u.city);
        }
        self.g.text(&info, r(x, art.y + 62.0, w, 20.0), t(13.5, 450), SOFT, Al::L);
        let by = art.bottom() - 46.0;
        if self.pill(id("user-play"), "Слушать", Some(&ic::PLAY), r(x, by, 126.0, 38.0), true) {
            let list = if p.posts.is_empty() { p.tracks.clone() } else { tracks_of(&p.posts) };
            if list.is_empty() {
                self.play_person(u.id);
            } else {
                self.q.shuffle = false;
                self.play_list(list, 0, p.next.clone());
            }
        }
        if self.me.as_ref().is_none_or(|m| m.id != u.id) {
            let on = self.follows.contains(&u.id);
            let (label, icon) = if on { ("Вы подписаны", &ic::CHECK) } else { ("Подписаться", &ic::PLUS) };
            if self.pill(id("follow"), label, Some(icon), r(x + 136.0, by, 150.0, 38.0), false) {
                self.follow(u);
            }
        }
        if self.icon_btn(id("user-open"), &ic::OPEN, r(x + 294.0, by, 38.0, 38.0), 17.0, SOFT) {
            self.act(Act::Open(u.url.clone()));
        }
        art.bottom() + 34.0
    }

    fn track_menu(&mut self, t: &Arc<Track>, queued: Option<usize>) {
        let liked = self.likes.contains(&t.id);
        let mut list: Vec<(&'static Icon, String, Act)> = vec![
            (&ic::NEXT_UP, "Играть следующим".into(), Act::PlayNext(t.clone())),
            (&ic::QUEUE, "В конец очереди".into(), Act::Enqueue(t.clone())),
            (if liked { &ic::HEART_ON } else { &ic::HEART }, if liked { "Убрать из любимых" } else { "В любимые" }.into(), Act::Like(t.clone())),
        ];
        if let Some(at) = queued {
            list = vec![list.remove(2), (&ic::CLOSE, "Убрать из очереди".into(), Act::Unqueue(at))];
        }
        list.push((&ic::USER, "К артисту".into(), Act::User(t.user.id)));
        list.push((&ic::LINK, "Скопировать ссылку".into(), Act::Copy(t.url.clone())));
        list.push((&ic::OPEN, "Открыть на сайте".into(), Act::Open(t.url.clone())));
        self.open_menu(list);
    }

    fn is_current(&self, t: &Track) -> bool {
        self.q.current().is_some_and(|c| c.id == t.id)
    }

    fn tracks(&mut self, list: &[Arc<Track>], a: R, y: f32, view: R, more: Option<String>, name: &str) -> f32 {
        let first = ((view.y - y) / ROW).floor().max(0.0) as usize;
        let last = (((view.bottom() - y) / ROW).ceil().max(0.0) as usize).min(list.len());
        for (i, t) in list.iter().enumerate().take(last).skip(first) {
            let b = r(a.x - 10.0, y + i as f32 * ROW, a.w + 20.0, ROW - 2.0);
            if self.track_row(t, b, id((name, i, t.id)), false) {
                if self.is_current(t) {
                    self.toggle();
                } else {
                    self.play_list(list.to_vec(), i, more.clone());
                }
            }
        }
        y + list.len() as f32 * ROW
    }

    fn posts(&mut self, list: &[Post], a: R, y: f32, view: R, more: Option<String>, marks: bool) -> f32 {
        let first = ((view.y - y) / ROW).floor().max(0.0) as usize;
        let last = (((view.bottom() - y) / ROW).ceil().max(0.0) as usize).min(list.len());
        for (i, p) in list.iter().enumerate().take(last).skip(first) {
            let b = r(a.x - 10.0, y + i as f32 * ROW, a.w + 20.0, ROW - 2.0);
            let mark = marks && p.repost;
            match &p.card {
                Card::Track(t) => {
                    if self.track_row(t, b, id(("post", i, t.id)), mark) {
                        if self.is_current(t) {
                            self.toggle();
                        } else {
                            let at = list[..i].iter().filter(|p| matches!(p.card, Card::Track(_))).count();
                            self.play_list(tracks_of(list), at, more.clone());
                        }
                    }
                }
                Card::Set(s) => self.set_row(s, b, id(("post", i, &s.id)), mark),
                Card::User(_) => {}
            }
        }
        y + list.len() as f32 * ROW
    }

    fn set_row(&mut self, s: &Arc<Set>, b: R, key: u64, repost: bool) {
        let hit = self.ui.hit(key, b);
        let art = r(b.x + 10.0, b.y + 7.0, 42.0, 42.0);
        let on_art = self.ui.hit(key ^ 0x10, art);
        let h = self.ui.fade(key ^ 0x100, hit.hover || on_art.hover);
        self.g.rrect(b, 12.0, milk(0.07 * h));
        self.g.rrect(r(art.x + 5.0, art.y - 4.0, 32.0, 10.0), 4.0, milk(0.1));
        self.cover(s.art.as_deref(), art, 8.0);
        if h > 0.01 {
            let k = self.ui.anim(key ^ 0x300, if on_art.down { 0.84 } else { 1.0 }, 38.0);
            self.g.rrect(art, 8.0, black(0.5 * h));
            self.g.icon(&ic::PLAY, art.center(18.0 * k), milk(h));
        }
        let x = art.right() + 14.0;
        let w = b.right() - x - 160.0;
        self.g.text(&s.title, r(x, b.y + 9.0, w, 20.0), TITLE, TEXT, Al::L);
        let mut sx = x;
        if repost {
            self.g.icon(&ic::REPEAT, r(x, b.y + 32.0, 12.0, 12.0), FAINT);
            sx += 17.0;
        }
        let sub = format!("{} · {}", if s.album { "Альбом" } else { "Плейлист" }, s.user.name);
        self.g.text(&sub, r(sx, b.y + 29.0, w - (sx - x), 18.0), SMALL, SOFT, Al::L);
        let count = plural(s.count, ["трек", "трека", "треков"]);
        self.g.text(&count, r(b.right() - 136.0, b.y, 120.0, b.h), SMALL, FAINT, Al::R);
        if on_art.click {
            self.play_set(s.id.clone(), false);
        } else if hit.click {
            self.go(Route::Set(s.id.clone()));
        }
        if hit.right || on_art.right {
            let url = s.url.clone();
            self.open_menu(vec![(&ic::LINK, "Скопировать ссылку".into(), Act::Copy(url.clone())), (&ic::OPEN, "Открыть на сайте".into(), Act::Open(url))]);
        }
    }

    fn track_row(&mut self, t: &Arc<Track>, b: R, key: u64, repost: bool) -> bool {
        let hit = self.ui.hit(key, b);
        let art = r(b.x + 10.0, b.y + 7.0, 42.0, 42.0);
        let on_art = self.ui.hit(key ^ 0x10, art);
        let like_b = r(b.right() - 146.0, b.cy() - 16.0, 32.0, 32.0);
        let more_b = r(b.right() - 112.0, b.cy() - 16.0, 32.0, 32.0);
        if hit.down || on_art.down {
            self.prime(t);
        }
        let over = hit.hover || on_art.hover || [key ^ 0x20, key ^ 0x30, key ^ 0x40].contains(&self.ui.hot);
        let h = self.ui.fade(key ^ 0x100, over);
        let current = self.is_current(t);
        self.g.rrect(b, 12.0, milk(0.07 * h + if current { 0.09 } else { 0.0 }));
        self.cover(t.cover(), art, 8.0);
        let veil = if current { 1.0 } else { h };
        if veil > 0.01 {
            self.g.rrect(art, 8.0, black(0.5 * veil));
            if current && h < 0.5 {
                self.eq(art.center(16.0), milk(0.95));
            } else {
                let k = self.ui.anim(key ^ 0x300, if on_art.down { 0.84 } else { 1.0 }, 38.0);
                let icon = if current && self.playing() { &ic::PAUSE } else { &ic::PLAY };
                self.g.icon(icon, art.center(18.0 * k), milk(veil));
            }
        }
        let x = art.right() + 14.0;
        let wide = b.w > 700.0;
        let w = b.right() - x - if wide { 270.0 } else { 160.0 };
        let (title, face) = if current { (ACCENT, TITLE_ON) } else { (TEXT, TITLE) };
        let badge = t.preview.then_some(("отрывок", 54.0));
        let room = w - badge.map_or(0.0, |x| x.1 + 8.0);
        let tw = self.g.text(&t.title, r(x, b.y + 9.0, room, 20.0), face, title, Al::L).min(room);
        if let Some((label, tag_w)) = badge {
            let tag = r(x + tw + 8.0, b.y + 11.0, tag_w, 16.0);
            self.g.rrect(tag, 5.0, milk(0.09));
            self.g.text(label, tag, TAG, SOFT, Al::M);
        }
        let mut nx = x;
        if repost {
            self.g.icon(&ic::REPEAT, r(x, b.y + 32.0, 12.0, 12.0), FAINT);
            nx += 17.0;
        }
        let name_w = self.g.measure(&t.user.name, SMALL).min(w - (nx - x));
        let name_b = r(nx, b.y + 29.0, name_w + 2.0, 18.0);
        let name = self.ui.hit(key ^ 0x20, name_b);
        let nh = self.ui.fade(key ^ 0x400, name.hover);
        self.g.text(&t.user.name, r(nx, b.y + 29.0, w - (nx - x), 18.0), SMALL, milk(0.66 + 0.3 * nh), Al::L);
        if name.click && t.user.id != 0 {
            self.go(Route::User(t.user.id, 0));
        }
        if wide && t.plays > 0 {
            self.g.icon(&ic::PLAY, r(b.right() - 256.0, b.cy() - 5.5, 11.0, 11.0), milk(0.42));
            self.g.text(&short(t.plays), r(b.right() - 240.0, b.y, 86.0, b.h), SMALL, FAINT, Al::L);
        }
        let liked = self.likes.contains(&t.id);
        let was = self.g.alpha;
        if liked || h > 0.01 {
            self.g.alpha = was * if liked { 1.0 } else { h };
            if self.icon_btn(key ^ 0x30, if liked { &ic::HEART_ON } else { &ic::HEART }, like_b, 17.0, if liked { ACCENT } else { SOFT }) {
                self.like(t);
            }
        }
        if h > 0.01 {
            self.g.alpha = was * h;
            if self.icon_btn(key ^ 0x40, &ic::MORE, more_b, 17.0, SOFT) {
                self.track_menu(t, None);
            }
        }
        self.g.alpha = was;
        self.g.text(&clock(t.dur as f64 / 1000.0), r(b.right() - 76.0, b.y, 60.0, b.h), SMALL, FAINT, Al::R);
        if hit.right || on_art.right {
            self.track_menu(t, None);
        }
        on_art.click || hit.double
    }

    fn grid(&mut self, cards: &[Card], a: R, y: f32, view: R) -> f32 {
        let cols = ((a.w + 20.0) / (CARD + 20.0)).floor().max(1.0);
        let step = (a.w + 20.0) / cols;
        let size = step - 20.0;
        let row = size + 66.0;
        for (i, c) in cards.iter().enumerate() {
            let (cx, cy) = ((i % cols as usize) as f32, (i / cols as usize) as f32);
            let b = r(a.x + cx * step, y + cy * row, size, row - 14.0);
            if b.hits(&view) {
                self.card(c, b, id(("grid", i)));
            }
        }
        y + (cards.len() as f32 / cols).ceil() * row
    }

    fn shelf(&mut self, s: &Rc<Shelf>, a: R, y: f32, view: R) -> f32 {
        let h = 40.0 + CARD + 52.0;
        let end = y + h;
        if y > view.bottom() || end < view.y {
            return end;
        }
        let key = id(("shelf", &s.title));
        self.g.text(&s.title, r(a.x, y, a.w - 90.0, 28.0), H2, TEXT, Al::L);
        let step = CARD + 20.0;
        let row = r(view.x, y + 40.0, view.w, CARD + 52.0);
        let max = (s.cards.len() as f32 * step - 20.0 - a.w).max(0.0);
        let mut to = self.shelf_x.get(&key).copied().unwrap_or(0.0);
        if self.ui.wheel_x != 0.0 && row.has(self.ui.mx, self.ui.my) {
            to += self.ui.wheel_x;
        }
        let page = ((a.w + 20.0) / step).floor().max(1.0) * step;
        if max > 0.0 {
            let (l, g) = (r(a.right() - 70.0, y - 2.0, 32.0, 32.0), r(a.right() - 34.0, y - 2.0, 32.0, 32.0));
            let tint = |on: bool| if on { SOFT } else { milk(0.24) };
            if self.icon_btn(key ^ 0x10, &ic::LEFT, l, 18.0, tint(to > 1.0)) {
                to -= page;
            }
            if self.icon_btn(key ^ 0x20, &ic::RIGHT, g, 18.0, tint(to < max - 1.0)) {
                to += page;
            }
        }
        to = to.clamp(0.0, max);
        self.shelf_x.insert(key, to);
        let off = self.ui.anim(key ^ 0x30, to, 13.0);
        self.g.clip(row);
        self.ui.push_clip(row);
        for (i, c) in s.cards.iter().enumerate() {
            let b = r(a.x + i as f32 * step - off, row.y, CARD, row.h);
            if b.hits(&row) {
                self.card(c, b, id(("card", key, i)));
            }
        }
        self.g.veil(r(view.x, row.y, PAD, row.h), 1.0, 0.0, true);
        self.g.veil(r(view.right() - PAD, row.y, PAD, row.h), 0.0, 1.0, true);
        self.ui.pop_clip();
        self.g.unclip();
        end
    }

    fn card(&mut self, c: &Card, b: R, key: u64) {
        let (art_src, title, sub, round) = match c {
            Card::Track(t) => (t.cover(), t.title.as_str(), t.user.name.clone(), false),
            Card::Set(s) => {
                let sub = if s.user.name.is_empty() { plural(s.count, ["трек", "трека", "треков"]) } else { s.user.name.clone() };
                (s.art.as_deref(), s.title.as_str(), sub, false)
            }
            Card::User(u) => (u.avatar.as_deref(), u.name.as_str(), plural(u.followers, ["подписчик", "подписчика", "подписчиков"]), true),
        };
        let hit = self.ui.hit(key, b);
        if hit.down
            && let Card::Track(t) = c
        {
            self.prime(t);
        }
        let play_b = r(b.x + b.w - 50.0, b.y + b.w - 50.0, 40.0, 40.0);
        let over = hit.hover || self.ui.hot == key ^ 0x10;
        let h = self.ui.fade(key ^ 0x100, over);
        let press = self.ui.anim(key ^ 0x200, if hit.down { 0.975 } else { 1.0 }, 34.0);
        let art = r(b.x, b.y, b.w, b.w).scale(press);
        let rad = if round { art.w / 2.0 } else { 13.0 };
        self.cover(art_src, art, rad);
        self.g.rrect(art, rad, black(0.24 * h));
        let al = if round { Al::M } else { Al::L };
        self.g.text(title, r(b.x, b.y + b.w + 9.0, b.w, 20.0), t(13.5, 550), TEXT, al);
        self.g.text(&sub, r(b.x, b.y + b.w + 28.0, b.w, 18.0), SMALL, SOFT, al);
        if !round {
            let play = self.ui.hit(key ^ 0x10, play_b);
            if play.down
                && let Card::Track(t) = c
            {
                self.prime(t);
            }
            let opening = matches!(c, Card::Set(s) if self.opening.as_ref() == Some(&s.id));
            let h = if opening { 1.0 } else { h };
            if h > 0.01 {
                let current = match c {
                    Card::Track(t) => self.is_current(t) && self.playing(),
                    _ => false,
                };
                let k = self.ui.anim(key ^ 0x300, if play.down { 0.9 } else if play.hover { 1.06 } else { 1.0 }, 34.0);
                let was = self.g.alpha;
                self.g.alpha *= h;
                let pb = play_b.shift(0.0, 7.0 * (1.0 - h)).scale(k);
                self.g.shadow(pb, 20.0, 12.0, 0.45, 4.0);
                self.g.rrect(pb, 99.0, IVORY);
                if opening {
                    self.spinner(pb.cx(), pb.cy(), 8.0, INK);
                } else {
                    self.g.icon(if current { &ic::PAUSE } else { &ic::PLAY }, pb.center(18.0), INK);
                }
                self.g.alpha = was;
            }
            if play.click {
                match c {
                    Card::Track(t) if self.is_current(t) => self.toggle(),
                    Card::Track(t) => self.play_list(vec![t.clone()], 0, None),
                    Card::Set(s) => self.play_set(s.id.clone(), false),
                    Card::User(_) => {}
                }
            }
        }
        if hit.click {
            match c {
                Card::Track(t) if self.is_current(t) => self.now_open = true,
                Card::Track(t) => self.play_list(vec![t.clone()], 0, None),
                Card::Set(s) => self.go(Route::Set(s.id.clone())),
                Card::User(u) => self.go(Route::User(u.id, 0)),
            }
        }
        if hit.right {
            match c {
                Card::Track(t) => self.track_menu(t, None),
                Card::Set(s) => {
                    let url = s.url.clone();
                    self.open_menu(vec![(&ic::LINK, "Скопировать ссылку".into(), Act::Copy(url.clone())), (&ic::OPEN, "Открыть на сайте".into(), Act::Open(url))]);
                }
                Card::User(u) => {
                    let url = u.url.clone();
                    self.open_menu(vec![(&ic::LINK, "Скопировать ссылку".into(), Act::Copy(url.clone())), (&ic::OPEN, "Открыть на сайте".into(), Act::Open(url))]);
                }
            }
        }
    }

    fn bar_rect(&self) -> R {
        let w = self.g.w - SIDE - 32.0;
        r(SIDE + 16.0, self.g.h - BAR_H - 14.0, w, BAR_H)
    }

    fn player_bar(&mut self) {
        let Some(track) = self.q.current().cloned() else { return };
        let show = self.ui.anim_from(id("bar"), 0.0, 1.0, 11.0);
        let b = self.bar_rect().shift(0.0, (1.0 - show) * 110.0);
        self.g.shadow(b, 22.0, 34.0, 0.42, 10.0);
        self.g.rrect(b, 22.0, BAR);
        self.g.grain(b, 22.0, 0.6);
        self.g.stroke(b, 22.0, milk(0.1));
        self.ui.shield(b);

        self.transport(b.x + 20.0, b.cy(), 1.0, b.w > 860.0);
        let x = b.x + if b.w > 860.0 { 222.0 } else { 150.0 };

        let art = r(x, b.y + 13.0, 48.0, 48.0);
        let tw = ((b.w - 640.0) * 0.42).clamp(120.0, 250.0);
        let info = r(x, b.y + 6.0, 60.0 + tw, b.h - 12.0);
        let hit = self.ui.hit(id("open-now"), info);
        let h = self.ui.fade(id("open-now-h"), hit.hover);
        self.cover(track.cover(), art, 9.0);
        self.g.rrect(art, 9.0, black(0.4 * h));
        self.g.icon(&ic::DOWN, art.center(18.0), milk(0.0));
        if h > 0.01 {
            let (cx, cy) = (art.cx(), art.cy() + 2.5 - 2.0 * h);
            self.g.line((cx - 6.0, cy + 3.0), (cx, cy - 3.0), 2.0, milk(h));
            self.g.line((cx, cy - 3.0), (cx + 6.0, cy + 3.0), 2.0, milk(h));
        }
        self.g.text(&track.title, r(art.right() + 12.0, b.y + 18.0, tw, 20.0), t(13.5, 600), TEXT, Al::L);
        let nw = self.g.measure(&track.user.name, SMALL).min(tw);
        let name = self.ui.hit(id("bar-artist"), r(art.right() + 12.0, b.y + 38.0, nw + 2.0, 18.0));
        let nh = self.ui.fade(id("bar-artist-h"), name.hover);
        self.g.text(&track.user.name, r(art.right() + 12.0, b.y + 38.0, tw, 18.0), SMALL, milk(0.66 + 0.3 * nh), Al::L);
        if hit.click {
            self.now_open = true;
        }
        if name.click && track.user.id != 0 {
            self.go(Route::User(track.user.id, 0));
        }
        if hit.right {
            self.track_menu(&track, None);
        }

        let slider = b.w > 760.0;
        let mut rx = b.right() - 20.0;
        if slider {
            rx -= 82.0;
            self.volume_slider(r(rx, b.cy() - 12.0, 82.0, 24.0));
            rx -= 4.0;
        }
        rx -= 34.0;
        let icon = if self.muted || self.volume < 0.005 { &ic::VOL_OFF } else if self.volume < 0.5 { &ic::VOL_LO } else { &ic::VOL_HI };
        if self.icon_btn(id("mute"), icon, r(rx, b.cy() - 17.0, 34.0, 34.0), 18.0, SOFT) {
            self.mute();
        }
        rx -= 36.0;
        if self.switch(id("queue"), &ic::QUEUE, r(rx, b.cy() - 17.0, 34.0, 34.0), 18.0, self.queue_open) {
            self.queue_open = !self.queue_open;
        }
        rx -= 36.0;
        self.like_btn(&track, r(rx, b.cy() - 17.0, 34.0, 34.0), 18.0, "bar-like");

        let wx = info.right() + 14.0;
        let wave = r(wx + 44.0, b.cy() - 17.0, rx - 12.0 - 44.0 - wx - 44.0, 34.0);
        if wave.w > 60.0 {
            self.wave(&track, wave, id("wave"), 2.0, 1.6);
            self.times(&track, r(wx, b.y, 38.0, b.h), r(wave.right() + 6.0, b.y, 40.0, b.h));
        }
    }

    fn times(&mut self, t: &Track, l: R, g: R) {
        let total = t.dur as f64 / 1000.0;
        let at = self.drag.map_or_else(|| self.position(), |k| k as f64 * total);
        self.g.text(&clock(at), l, TINY, SOFT, Al::R);
        self.g.text(&clock(total), g, TINY, FAINT, Al::L);
    }

    fn like_btn(&mut self, t: &Arc<Track>, b: R, size: f32, name: &str) {
        let on = self.likes.contains(&t.id);
        let key = id(name);
        let was = self.ui.anim(key ^ 0x500, if on { 1.0 } else { 0.0 }, 16.0);
        let pop = 1.0 + 0.55 * (was * (1.0 - was));
        if self.icon_btn(key, if on { &ic::HEART_ON } else { &ic::HEART }, b, size * pop, if on { ACCENT } else { SOFT }) {
            self.like(t);
        }
    }

    fn transport(&mut self, x: f32, cy: f32, k: f32, full: bool) {
        let mut x = x;
        let s = 34.0 * k;
        if full {
            if self.switch(id(("sh", k as u32)), &ic::SHUFFLE, r(x, cy - s / 2.0, s, s), 16.5 * k, self.q.shuffle) {
                self.shuffle();
            }
            x += 36.0 * k;
        }
        if self.icon_btn(id(("pv", k as u32)), &ic::PREV, r(x, cy - s / 2.0, s, s), 20.0 * k, milk(0.86)) {
            self.prev();
        }
        x += 38.0 * k;
        let b = r(x, cy - 20.0 * k, 40.0 * k, 40.0 * k);
        let key = id(("pp", k as u32));
        let hit = self.ui.hit(key, b);
        let h = self.ui.anim(key ^ 0x100, if hit.down { 0.92 } else if hit.hover { 1.05 } else { 1.0 }, 34.0);
        let pb = b.scale(h);
        self.g.rrect(pb, 99.0, IVORY.mix(milk(1.0), ((h - 1.0) * 20.0).clamp(0.0, 1.0)));
        if self.buffering() {
            self.spinner(pb.cx(), pb.cy(), 8.5 * k, INK);
        } else {
            let icon = if self.playing() { &ic::PAUSE } else { &ic::PLAY };
            self.g.icon(icon, pb.center(20.0 * k), INK);
        }
        if hit.click {
            self.toggle();
        }
        x += 44.0 * k;
        if self.icon_btn(id(("nx", k as u32)), &ic::NEXT, r(x, cy - s / 2.0, s, s), 20.0 * k, milk(0.86)) {
            self.skip();
        }
        x += 36.0 * k;
        if full {
            let icon = if self.q.repeat == 2 { &ic::REPEAT_ONE } else { &ic::REPEAT };
            if self.switch(id(("rp", k as u32)), icon, r(x, cy - s / 2.0, s, s), 16.5 * k, self.q.repeat > 0) {
                self.repeat();
            }
        }
    }

    fn volume_slider(&mut self, b: R) {
        let key = id("vol");
        let hit = self.ui.hit(key, r(b.x - 4.0, b.y, b.w + 8.0, b.h));
        if hit.held {
            self.set_volume((self.ui.mx - b.x) / b.w);
        }
        if hit.hover && self.ui.wheel != 0.0 {
            self.set_volume(self.volume + self.ui.wheel.signum() * 0.04);
        }
        let h = self.ui.fade(key ^ 0x100, hit.hover || hit.held);
        let v = if self.muted { 0.0 } else { self.volume };
        let v = if hit.held { v } else { self.ui.anim(key ^ 0x200, v, 40.0) };
        self.ui.set(key ^ 0x200, v);
        let th = 4.0 + h;
        let bar = r(b.x, b.cy() - th / 2.0, b.w, th);
        self.g.rrect(bar, 3.0, milk(0.18));
        self.g.rrect(r(bar.x, bar.y, (b.w * v).max(th), th), 3.0, milk(0.8 + 0.2 * h));
        if h > 0.01 {
            self.g.circle(b.x + (b.w * v).clamp(5.0, b.w - 5.0), b.cy(), 6.0 * h, milk(1.0));
        }
    }

    fn bars_of(&mut self, t: &Track, n: u32) -> Option<Rc<Vec<f32>>> {
        if let Some(b) = self.bars.get(&(t.id, n)) {
            return Some(b.clone());
        }
        let wave = self.waves.get(&t.id)?.clone();
        if wave.is_empty() || n == 0 {
            return None;
        }
        let per = wave.len() as f32 / n as f32;
        let mut out: Vec<f32> = (0..n)
            .map(|i| {
                let (from, to) = ((i as f32 * per) as usize, (((i + 1) as f32 * per) as usize).min(wave.len()));
                let part = &wave[from.min(wave.len() - 1)..to.max(from + 1).min(wave.len())];
                part.iter().sum::<f32>() / part.len() as f32
            })
            .collect();
        let top = out.iter().fold(0.05f32, |a, b| a.max(*b));
        out.iter_mut().for_each(|v| *v = (*v / top).powf(1.35));
        let out = Rc::new(out);
        if self.bars.len() > 24 {
            self.bars.clear();
        }
        self.bars.insert((t.id, n), out.clone());
        Some(out)
    }

    fn wave(&mut self, t: &Arc<Track>, b: R, key: u64, bw: f32, gap: f32) {
        let total = (t.dur as f64 / 1000.0).max(0.1);
        let hit = self.ui.hit(key, r(b.x, b.y - 4.0, b.w, b.h + 8.0));
        let under = ((self.ui.mx - b.x) / b.w).clamp(0.0, 1.0);
        if hit.held {
            self.drag = Some(under);
        } else if let Some(k) = self.drag
            && self.ui.active == 0
        {
            self.drag = None;
            self.seek(k as f64 * total);
        }
        let live = (self.position() / total) as f32;
        let at = self.drag.unwrap_or(live).clamp(0.0, 1.0);
        let h = self.ui.fade(key ^ 0x100, hit.hover || hit.held);
        let n = ((b.w + gap) / (bw + gap)).floor() as u32;
        let bars = self.bars_of(t, n);
        let grow = self.ui.anim_from(id(("wave-in", key, t.id)), 0.0, if bars.is_some() { 1.0 } else { 0.0 }, 10.0);
        let step = (b.w + gap) / n as f32;
        for i in 0..n {
            let amp = bars.as_ref().map_or(0.0, |v| v[i as usize]) * grow;
            let bh = lerp(bw, b.h, amp).max(bw);
            let x = b.x + i as f32 * step;
            let k = (at * n as f32 - i as f32).clamp(0.0, 1.0);
            let hover = h * f32::from((i as f32 / n as f32) < under && k < 1.0);
            let c = milk(0.24 + 0.2 * hover).mix(IVORY, k);
            self.g.rrect(r(x, b.cy() - bh / 2.0, bw, bh), bw / 2.0, c);
        }
        if h > 0.01 && self.drag.is_none() {
            let label = clock(under as f64 * total);
            let w = self.g.measure(&label, TINY) + 14.0;
            let tip = r((self.ui.mx - w / 2.0).clamp(b.x, b.right() - w), b.y - 28.0 + 4.0 * (1.0 - h), w, 20.0);
            self.g.rrect(tip, 7.0, TOAST.a(h));
            self.g.text(&label, tip, TINY, milk(0.9 * h), Al::M);
        }
        if self.playing() && !self.buffering() {
            self.ui.wake_in((total / (b.w as f64 * 2.0)).clamp(1.0 / 60.0, 0.5));
        }
    }

    fn queue_panel(&mut self) {
        let k = self.ui.anim(id("queue-k"), if self.queue_open && self.q.current().is_some() { 1.0 } else { 0.0 }, 19.0);
        if k < 0.002 {
            return;
        }
        let w = 340.0;
        let b = r(self.g.w - 16.0 - w + (1.0 - k) * 60.0, TOP, w, self.g.h - TOP - BAR_H - 28.0);
        let was = self.g.alpha;
        self.g.alpha *= k;
        self.g.shadow(b, 20.0, 34.0, 0.45, 10.0);
        self.g.rrect(b, 20.0, PANEL);
        self.g.grain(b, 20.0, 0.6);
        self.g.stroke(b, 20.0, LINE);
        self.ui.shield(b);
        self.g.text("Далее", r(b.x + 20.0, b.y + 14.0, 200.0, 26.0), t(16.0, 650), TEXT, Al::L);
        if self.icon_btn(id("queue-x"), &ic::CLOSE, r(b.right() - 44.0, b.y + 12.0, 30.0, 30.0), 15.0, SOFT) {
            self.queue_open = false;
        }
        self.queue_list(r(b.x, b.y + 50.0, b.w, b.h - 56.0), "q");
        self.g.alpha = was;
    }

    fn queue_list(&mut self, view: R, name: &str) {
        const H: f32 = 54.0;
        let items: Vec<_> = self.q.items.iter().cloned().enumerate().skip(self.q.at).collect();
        self.g.clip(view);
        self.ui.push_clip(view);
        let total = items.len() as f32 * H + 16.0;
        let mut sc = self.queue_scroll;
        let off = self.ui.scroll(&mut sc, id((name, "scroll")), view, total);
        let first = (off / H) as usize;
        for (n, (i, t)) in items.iter().enumerate().skip(first).take((view.h / H) as usize + 2) {
            let b = r(view.x + 10.0, view.y + n as f32 * H - off, view.w - 20.0, H - 2.0);
            let key = id((name, i, t.id));
            let hit = self.ui.hit(key, b);
            if hit.down && n > 0 {
                self.prime(t);
            }
            let h = self.ui.fade(key ^ 0x100, hit.hover || self.ui.hot == key ^ 0x10);
            self.g.rrect(b, 11.0, milk(0.08 * h + if n == 0 { 0.1 } else { 0.0 }));
            let art = r(b.x + 8.0, b.y + 7.0, 38.0, 38.0);
            self.cover(t.cover(), art, 7.0);
            if n == 0 {
                self.g.rrect(art, 7.0, black(0.5));
                self.eq(art.center(14.0), milk(0.95));
            }
            let tw = b.w - 72.0 - 30.0 * h;
            self.g.text(&t.title, r(art.right() + 12.0, b.y + 8.0, tw, 19.0), if n == 0 { ROW_ON } else { ROW_T }, if n == 0 { ACCENT } else { TEXT }, Al::L);
            self.g.text(&t.user.name, r(art.right() + 12.0, b.y + 26.0, tw, 17.0), SUB, SOFT, Al::L);
            if n > 0 && h > 0.01 {
                let was = self.g.alpha;
                self.g.alpha *= h;
                if self.icon_btn(key ^ 0x10, &ic::CLOSE, r(b.right() - 36.0, b.cy() - 14.0, 28.0, 28.0), 13.0, SOFT) {
                    self.act(Act::Unqueue(*i));
                }
                self.g.alpha = was;
            }
            if hit.click && n > 0 {
                self.jump(*i);
            }
            if hit.right {
                self.track_menu(t, (n > 0).then_some(*i));
            }
        }
        self.scrollbar(&mut sc, id((name, "bar")), view, total);
        self.queue_scroll = sc;
        self.ui.pop_clip();
        self.g.unclip();
    }

    fn now_playing(&mut self, k: f32) {
        let Some(track) = self.q.current().cloned() else {
            self.now_open = false;
            return;
        };
        let win = self.window_rect();
        self.ui.shield(win);
        self.g.alpha = k;
        self.g.ground(win);
        if let Some(url) = track.cover()
            && let Some((bmp, a)) = self.img.get(&art_url(url, 200.0), 40, Kind::Blur, self.ui.now)
        {
            self.ui.busy |= a < 1.0;
            self.g.image(&bmp, win.scale(1.15), 0.0, 0.55 * a);
        }
        self.g.rect(win, black(0.34));
        self.g.grad(win, black(0.05), black(0.5), false);
        self.g.grain(win, 0.0, 0.7);

        let list_w = if win.w > 1120.0 { 360.0 } else { 0.0 };
        let left = r(0.0, 0.0, win.w - list_w - if list_w > 0.0 { 40.0 } else { 0.0 }, win.h);
        let size = (win.h - 330.0).min(left.w - 160.0).clamp(200.0, 560.0);
        let block = size + 250.0;
        let top = ((win.h - block) / 2.0).max(56.0);
        let big = r(left.cx() - size / 2.0, top, size, size);
        let bar = self.bar_rect();
        let small = r(bar.x + if bar.w > 860.0 { 222.0 } else { 150.0 }, bar.y + 13.0, 48.0, 48.0);
        let rest = self.ui.anim(id("now-rest"), if self.playing() { 1.0 } else { 0.93 }, 11.0);
        let art = small.lerp(&big.scale(rest), k);
        self.g.shadow(art, 20.0, 60.0, 0.6 * k, 26.0 * k);
        self.g.alpha = 1.0;
        self.big_cover(&track, art, lerp(9.0, 20.0, k), size);
        self.g.alpha = k;

        let w = size.max(420.0).min(left.w - 80.0);
        let (x, mut y) = (left.cx() - w / 2.0, big.bottom() + 30.0 + (1.0 - k) * 40.0);
        self.g.text(&track.title, r(x, y, w - 90.0, 32.0), t(24.0, 700).track(-0.4), TEXT, Al::L);
        let nw = self.g.measure(&track.user.name, t(15.5, 500)).min(w - 90.0);
        let name = self.ui.hit(id("now-artist"), r(x, y + 33.0, nw + 2.0, 24.0));
        let nh = self.ui.fade(id("now-artist-h"), name.hover);
        self.g.text(&track.user.name, r(x, y + 33.0, w - 90.0, 24.0), t(15.5, 500), milk(0.62 + 0.33 * nh), Al::L);
        if name.click && track.user.id != 0 {
            self.go(Route::User(track.user.id, 0));
        }
        if self.player.on_web() {
            let label = "плеер SoundCloud";
            let tw = self.g.measure(label, TAG) + 16.0;
            let tag = r((x + nw + 12.0).min(x + w - 96.0 - tw), y + 36.0, tw, 18.0);
            self.g.rrect(tag, 6.0, milk(0.1));
            self.g.text(label, tag, TAG, SOFT, Al::M);
        }
        self.like_btn(&track, r(x + w - 84.0, y + 10.0, 40.0, 40.0), 22.0, "now-like");
        if self.icon_btn(id("now-more"), &ic::MORE, r(x + w - 42.0, y + 10.0, 40.0, 40.0), 20.0, SOFT) {
            self.track_menu(&track, None);
        }
        y += 74.0;
        self.wave(&track, r(x, y, w, 54.0), id("wave-big"), 3.0, 2.0);
        let total = track.dur as f64 / 1000.0;
        let at = self.drag.map_or_else(|| self.position(), |k| k as f64 * total);
        self.g.text(&clock(at), r(x, y + 60.0, 80.0, 16.0), TINY, SOFT, Al::L);
        self.g.text(&format!("−{}", clock(total - at)), r(x + w - 80.0, y + 60.0, 80.0, 16.0), TINY, FAINT, Al::R);
        y += 108.0;
        let k2 = 1.25;
        self.transport(left.cx() - 94.0 * k2, y, k2, true);

        if list_w > 0.0 {
            let x = win.w - list_w - 24.0 + (1.0 - k) * 60.0;
            self.g.text("Далее", r(x + 18.0, 66.0, 200.0, 28.0), t(18.0, 650), TEXT, Al::L);
            self.queue_list(r(x, 104.0, list_w, win.h - 104.0), "nq");
        }
        if self.icon_btn(id("now-x"), &ic::DOWN, r(20.0, 12.0, 38.0, 38.0), 20.0, milk(0.75)) {
            self.now_open = false;
        }
        self.g.alpha = 1.0;
    }

    fn big_cover(&mut self, t: &Track, b: R, rad: f32, full: f32) {
        self.g.rrect(b, rad, TILE);
        let now = self.ui.now;
        for px in [48.0, full] {
            let px = (px * self.g.scale).round();
            let Some(url) = t.cover() else { break };
            if let Some((bmp, a)) = self.img.get(&art_url(url, px), px as u32, Kind::Cover, now) {
                self.ui.busy |= a < 1.0;
                self.g.image(&bmp, b, rad, a);
            }
        }
        self.g.stroke(b, rad, milk(0.07));
    }

    fn menu_popup(&mut self) {
        let Some(m) = &self.menu else { return };
        let (mx, my, born) = (m.x, m.y, m.born);
        let items = m.items.clone();
        let win = self.window_rect();
        let away = self.ui.hit(id("menu-away"), win);
        self.ui.shield(r(0.0, 0.0, 0.0, 0.0));
        let k = self.ui.anim_from(id(("menu", born)), 0.0, 1.0, 34.0);
        let (w, h) = (226.0, items.len() as f32 * 36.0 + 12.0);
        let b = r(mx.min(win.w - w - 12.0), if my + h > win.h - 12.0 { (my - h).max(12.0) } else { my }, w, h);
        self.g.alpha = k;
        self.g.zoom(0.95 + 0.05 * k, mx, my);
        self.g.shadow(b, 14.0, 30.0, 0.6, 10.0);
        self.g.rrect(b, 14.0, MENU);
        self.g.grain(b, 14.0, 0.5);
        self.g.stroke(b, 14.0, milk(0.1));
        let mut chosen = None;
        for (i, (icon, label, act)) in items.into_iter().enumerate() {
            let row = r(b.x + 6.0, b.y + 6.0 + i as f32 * 36.0, w - 12.0, 36.0);
            let key = id(("menu", born, i));
            let hit = self.ui.hit(key, row);
            let hov = self.ui.anim(key ^ 0x100, if hit.hover { 1.0 } else { 0.0 }, 45.0);
            self.g.rrect(row, 9.0, milk(0.11 * hov));
            self.g.icon(icon, r(row.x + 10.0, row.cy() - 8.0, 16.0, 16.0), milk(0.7 + 0.28 * hov));
            self.g.text(&label, r(row.x + 36.0, row.y, row.w - 42.0, row.h), t(13.0, 500), milk(0.88), Al::L);
            if hit.click {
                chosen = Some(act);
            }
        }
        self.g.untransform();
        self.g.alpha = 1.0;
        if away.click || away.right || chosen.is_some() {
            self.menu = None;
            self.ui.busy = true;
        }
        if let Some(act) = chosen {
            self.act(act);
        }
    }

    fn toast_pill(&mut self) {
        let live = self.toast.as_ref().is_some_and(|x| x.1 > self.ui.now);
        let k = self.ui.anim(id("toast"), if live { 1.0 } else { 0.0 }, 20.0);
        let Some((text, until)) = self.toast.clone() else { return };
        if live {
            self.ui.wake_in(until - self.ui.now + 0.01);
        } else if k < 0.004 {
            self.toast = None;
            return;
        }
        let st = t(13.0, 550);
        let w = (self.g.measure(&text, st) + 40.0).min(self.g.w - 80.0);
        let cx = if self.on_login() || self.now_open { self.g.w / 2.0 } else { SIDE + (self.g.w - SIDE) / 2.0 };
        let b = r(cx - w / 2.0, self.g.h - BAR_H - 66.0 + 18.0 * (1.0 - k), w, 38.0);
        self.g.alpha = k;
        self.g.shadow(b, 19.0, 22.0, 0.55, 8.0);
        self.g.rrect(b, 19.0, TOAST);
        self.g.stroke(b, 19.0, milk(0.1));
        self.g.text(&text, b.inset(12.0).shift(0.0, 0.0), st, TEXT, Al::M);
        self.g.alpha = 1.0;
    }

    fn login_screen(&mut self) {
        let win = self.window_rect();
        let show = self.ui.anim_from(id("login-in"), 0.0, 1.0, 5.0);
        let glow = r(win.cx() - 420.0, win.cy() - 470.0, 840.0, 560.0);
        self.g.alpha = show;
        self.g.shadow(r(glow.cx() - 150.0, glow.cy() - 60.0, 300.0, 120.0), 60.0, 120.0, 0.0, 0.0);
        let y0 = win.cy() - 190.0 + (1.0 - show) * 24.0;
        let tile = r(win.cx() - 46.0, y0, 92.0, 92.0);
        self.g.shadow(tile, 26.0, 50.0, 0.8, 18.0);
        self.g.rrect(tile, 26.0, BAR);
        self.g.grain(tile, 26.0, 0.7);
        self.g.stroke(tile, 26.0, milk(0.13));
        let busy = matches!(self.login, Login::Waiting | Login::Loading);
        for (i, base) in [12.0, 27.0, 46.0, 24.0, 12.0f32].into_iter().enumerate() {
            let phase = (self.ui.now * 5.2 + i as f64 * 0.75).sin() as f32;
            let live = self.ui.fade(id("login-live"), busy);
            let h = (base * (1.0 + 0.5 * phase * live)).max(7.0) * lerp(0.2, 1.0, show);
            let c = if i == 2 { ACCENT } else { IVORY.mix(BAR, 0.38) };
            self.g.rrect(r(tile.cx() + (i as f32 - 2.0) * 11.0 - 3.0, tile.cy() - h / 2.0, 6.0, h), 3.0, c);
        }
        if busy {
            self.ui.wake_in(1.0 / 90.0);
        }
        self.g.text("Onyx", r(0.0, y0 + 114.0, win.w, 48.0), t(38.0, 700).track(-0.9), TEXT, Al::M);
        self.g.text("Вся ваша музыка из SoundCloud. Тихо, быстро, красиво.", r(0.0, y0 + 164.0, win.w, 24.0), t(15.0, 400), SOFT, Al::M);

        let b = r(win.cx() - 150.0, y0 + 226.0, 300.0, 48.0);
        match self.login.clone() {
            Login::Waiting => {
                self.g.text("Войдите в открывшемся окне SoundCloud", r(0.0, b.y, win.w, 24.0), t(14.0, 550), TEXT, Al::M);
                self.g.text("Пароль видит только SoundCloud, Onyx его не получает", r(0.0, b.y + 24.0, win.w, 22.0), SMALL, FAINT, Al::M);
                if self.pill(id("login-stop"), "Отменить", None, r(win.cx() - 60.0, b.y + 66.0, 120.0, 38.0), false) {
                    self.cancel_login();
                }
            }
            Login::Loading => {
                self.g.text("Загружаем вашу медиатеку…", r(0.0, b.y, win.w, 24.0), t(14.0, 550), TEXT, Al::M);
            }
            state => {
                let mut y = b.y;
                if let Login::Failed(why) = &state {
                    let h = self.g.para(why, r(win.cx() - 220.0, y - 14.0, 440.0, 60.0), t(13.5, 600), TEXT, Al::M);
                    y += h + 4.0;
                }
                let label = if matches!(state, Login::Failed(_)) { "Попробовать снова" } else { "Войти через SoundCloud" };
                if self.pill(id("login-go"), label, None, r(b.x, y, b.w, b.h), true) {
                    self.sign_in();
                }
                if self.pill(id("login-guest"), "Продолжить без входа", None, r(b.x, y + 58.0, b.w, b.h), false) {
                    self.stay_guest();
                }
            }
        }
        self.g.text("Неофициальный клиент. Токен хранится только на этом компьютере.", r(0.0, win.h - 46.0, win.w, 18.0), t(11.5, 400), FAINT, Al::M);
        self.g.alpha = 1.0;
    }
}

fn tracks_of(list: &[Post]) -> Vec<Arc<Track>> {
    list.iter().filter_map(|p| if let Card::Track(t) = &p.card { Some(t.clone()) } else { None }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_like_russian() {
        assert_eq!(short(999), "999");
        assert_eq!(short(12_480), "12,4 тыс.");
        assert_eq!(short(1_000_000), "1 млн");
        assert_eq!(plural(1, ["трек", "трека", "треков"]), "1 трек");
        assert_eq!(plural(22, ["трек", "трека", "треков"]), "22 трека");
        assert_eq!(plural(112, ["трек", "трека", "треков"]), "112 треков");
        assert_eq!((clock(65.2), clock(3725.0)), ("1:05".into(), "1:02:05".into()));
    }
}
