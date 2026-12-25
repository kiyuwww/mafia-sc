use std::hash::Hash;

use crate::gfx::{FxMap, R, hash_of, r};

#[derive(Clone, Copy, Default)]
pub struct Spring {
    pub x: f32,
    pub v: f32,
}

impl Spring {
    pub fn at(x: f32) -> Spring {
        Spring { x, v: 0.0 }
    }
    pub fn step(&mut self, to: f32, w: f32, dt: f32, eps: f32) -> bool {
        let d = self.x - to;
        let k = (-w * dt).exp();
        let tmp = (self.v + w * d) * dt;
        self.v = (self.v - w * tmp) * k;
        self.x = to + (d + tmp) * k;
        if (self.x - to).abs() < eps && self.v.abs() < eps * 30.0 {
            *self = Spring::at(to);
            return false;
        }
        true
    }
}

#[derive(Clone, Copy, Default)]
pub struct Resp {
    pub hover: bool,
    pub down: bool,
    pub held: bool,
    pub click: bool,
    pub double: bool,
    pub right: bool,
}

#[derive(Default, Clone, Copy)]
pub struct Scroll {
    pub pos: f32,
    pub to: f32,
    v: f32,
    seen: f32,
    grab: Option<f32>,
}

#[derive(Default)]
pub struct Ui {
    pub mx: f32,
    pub my: f32,
    pub dt: f32,
    pub now: f64,
    pub hot: u64,
    pub active: u64,
    clicked: u64,
    doubled: u64,
    righted: u64,
    hits: Vec<(u64, R)>,
    zones: Vec<(u64, R)>,
    wheel_zone: u64,
    pub wheel: f32,
    pub wheel_x: f32,
    springs: FxMap<u64, (Spring, u32)>,
    frame: u32,
    clips: Vec<R>,
    pub busy: bool,
    pub wake: Option<f64>,
    pub inside: bool,
}

pub fn id(v: impl Hash) -> u64 {
    hash_of(v) | 1
}

impl Ui {
    pub fn begin(&mut self, now: f64, dt: f32) {
        self.now = now;
        self.dt = dt;
        self.frame = self.frame.wrapping_add(1);
        self.busy = false;
        self.wake = None;
        self.hits.clear();
        self.zones.clear();
        self.clips.clear();
    }

    pub fn end(&mut self) {
        self.clicked = 0;
        self.doubled = 0;
        self.righted = 0;
        self.wheel = 0.0;
        self.wheel_x = 0.0;
        if self.retarget() {
            self.busy = true;
        }
        if self.frame % 600 == 0 {
            let now = self.frame;
            self.springs.retain(|_, s| now.wrapping_sub(s.1) < 1200);
        }
    }

    pub fn retarget(&mut self) -> bool {
        let (x, y) = (self.mx, self.my);
        let top = |list: &[(u64, R)]| list.iter().rev().find(|(_, b)| b.has(x, y)).map_or(0, |h| h.0);
        let hot = if self.inside { top(&self.hits) } else { 0 };
        self.wheel_zone = top(&self.zones);
        std::mem::replace(&mut self.hot, hot) != hot
    }

    pub fn press(&mut self) {
        self.active = self.hot;
    }
    pub fn release(&mut self) {
        if self.active != 0 && self.active == self.hot {
            self.clicked = self.active;
        }
        self.active = 0;
    }
    pub fn double(&mut self) {
        self.doubled = self.hot;
    }
    pub fn right(&mut self) {
        self.righted = self.hot;
    }

    pub fn push_clip(&mut self, b: R) {
        let b = self.clips.last().map_or(b, |c| c.clip(&b));
        self.clips.push(b);
    }
    pub fn pop_clip(&mut self) {
        self.clips.pop();
    }

    pub fn hit(&mut self, id: u64, b: R) -> Resp {
        let b = self.clips.last().map_or(b, |c| c.clip(&b));
        if b.w > 0.0 && b.h > 0.0 {
            self.hits.push((id, b));
        }
        let hover = self.hot == id && (self.active == 0 || self.active == id);
        Resp {
            hover,
            down: hover && self.active == id,
            held: self.active == id,
            click: self.clicked == id,
            double: self.doubled == id,
            right: self.righted == id,
        }
    }

    pub fn anim(&mut self, id: u64, to: f32, w: f32) -> f32 {
        self.anim_from(id, to, to, w)
    }
    pub fn anim_from(&mut self, id: u64, from: f32, to: f32, w: f32) -> f32 {
        let s = self.springs.entry(id).or_insert((Spring::at(from), 0));
        s.1 = self.frame;
        let eps = if to.abs() > 4.0 || s.0.x.abs() > 4.0 { 0.02 } else { 0.002 };
        if s.0.x != to || s.0.v != 0.0 {
            self.busy |= s.0.step(to, w, self.dt, eps);
        }
        s.0.x
    }
    pub fn set(&mut self, id: u64, x: f32) {
        self.springs.insert(id, (Spring::at(x), self.frame));
    }
    pub fn fade(&mut self, id: u64, on: bool) -> f32 {
        self.anim(id, if on { 1.0 } else { 0.0 }, if on { 30.0 } else { 18.0 })
    }

    pub fn wake_in(&mut self, secs: f64) {
        let at = self.now + secs;
        self.wake = Some(self.wake.map_or(at, |w| w.min(at)));
    }

    pub fn scroll(&mut self, s: &mut Scroll, id: u64, view: R, content: f32) -> f32 {
        self.zones.push((id, self.clips.last().map_or(view, |c| c.clip(&view))));
        let max = (content - view.h).max(0.0);
        if self.wheel_zone == id && self.wheel != 0.0 {
            s.to -= self.wheel;
            s.seen = 1.4;
        }
        s.to = s.to.clamp(0.0, max);
        let mut sp = Spring { x: s.pos, v: s.v };
        if sp.x != s.to || sp.v != 0.0 {
            self.busy |= sp.step(s.to, 24.0, self.dt, 0.05);
        }
        (s.pos, s.v) = (sp.x.clamp(0.0, max), sp.v);
        s.pos
    }

    pub fn scrollbar(&mut self, s: &mut Scroll, id: u64, track: R, view_h: f32, content: f32) -> Option<(R, f32)> {
        if content <= view_h + 1.0 {
            return None;
        }
        let max = content - view_h;
        let h = (track.h * view_h / content).max(36.0);
        let y = track.y + (track.h - h) * (s.pos / max);
        let hit = self.hit(id, r(track.x - 6.0, y, track.w + 8.0, h));
        if hit.held {
            let grab = *s.grab.get_or_insert(self.my - y);
            s.to = ((self.my - grab - track.y) / (track.h - h) * max).clamp(0.0, max);
            s.pos = s.to;
            s.seen = 1.4;
        } else {
            s.grab = None;
        }
        if hit.hover {
            s.seen = 1.4;
        }
        if s.seen > 0.0 {
            s.seen -= self.dt;
            self.busy |= s.seen < 0.35;
            if s.seen >= 0.35 {
                self.wake_in((s.seen - 0.34) as f64);
            }
        }
        let a = (s.seen / 0.35).clamp(0.0, 1.0);
        let grow = self.fade(id ^ 0x5b, hit.hover || hit.held) * 2.5;
        Some((r(track.x - grow, y, track.w + grow, h), a))
    }
}

pub const SHIELD: u64 = 2;

impl Ui {
    pub fn shield(&mut self, b: R) {
        self.hits.push((SHIELD, b));
        self.zones.push((SHIELD, b));
    }
    pub fn at(&self, x: f32, y: f32) -> u64 {
        self.hits.iter().rev().find(|(_, b)| b.has(x, y)).map_or(0, |h| h.0)
    }
}
