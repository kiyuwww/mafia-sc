use crate::gfx::{C, hex};

pub const fn milk(a: f32) -> C {
    C(0.976, 0.971, 0.957, a)
}

pub const INK: C = hex(0x161615);
pub const IVORY: C = hex(0xebe9e2);
pub const ACCENT: C = hex(0xf8f6f0);
pub const CLOSE: C = hex(0xc42b1c);

pub const TEXT: C = milk(0.96);
pub const SOFT: C = milk(0.66);
pub const FAINT: C = milk(0.5);
pub const LINE: C = milk(0.09);

pub const TILE: C = hex(0x323232);
pub const BAR: C = hex(0x2b2b2b);
pub const PANEL: C = hex(0x242424);
pub const SHEET: C = hex(0x2a2a2a);
pub const MENU: C = hex(0x333333);
pub const CAP: C = hex(0x3e3e3e);
pub const TOAST: C = hex(0x3c3c3c);

const BASE: f32 = 0.05;
const LIGHTS: [(f32, f32, f32, f32); 3] = [(0.18, 0.03, 0.195, 0.38), (1.28, 1.02, 0.088, 0.42), (1.48, 0.1, 0.034, 0.3)];

fn grid(x: i32, y: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1) ^ (y as u32).wrapping_mul(0x85eb_ca77);
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
    ((h ^ (h >> 15)) & 0xffff) as f32 / 32767.5 - 1.0
}

fn cloud(x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let ease = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (fx, fy) = (ease(x - ix), ease(y - iy));
    let at = |dx, dy| grid(ix as i32 + dx, iy as i32 + dy);
    let top = at(0, 0) + (at(1, 0) - at(0, 0)) * fx;
    let low = at(0, 1) + (at(1, 1) - at(0, 1)) * fx;
    top + (low - top) * fy
}

pub fn smoke(u: f32, v: f32) -> C {
    let (x, y) = (u * 1.6, v);
    let light: f32 = LIGHTS.iter().map(|(cx, cy, k, s)| k * (-((x - cx).powi(2) + (y - cy).powi(2)) / (2.0 * s * s)).exp()).sum();
    let drift = cloud(x * 1.7 + 3.1, y * 2.3 + 1.7) * 0.65 + cloud(x * 3.9 + 9.2, y * 4.6 + 5.3) * 0.35;
    let l = BASE + light * (1.0 + 0.16 * drift);
    C(l, l * 0.996, l * 0.988, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn over(top: C, under: C) -> [f32; 3] {
        let mix = |a: f32, b: f32| b + (a - b) * top.3;
        [mix(top.0, under.0), mix(top.1, under.1), mix(top.2, under.2)]
    }
    fn light(c: [f32; 3]) -> f32 {
        let l = c.map(|v| if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
        0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2]
    }
    fn contrast(top: C, under: C) -> f32 {
        let (a, b) = (light(over(top, under)), light([under.0, under.1, under.2]));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    fn ground() -> impl Iterator<Item = C> {
        (0..=60).flat_map(|y| (0..=96).map(move |x| smoke(x as f32 / 96.0, y as f32 / 60.0)))
    }

    #[test]
    fn the_ground_is_graphite_and_never_black() {
        let (mut lo, mut hi) = (1.0f32, 0.0f32);
        for c in ground() {
            (lo, hi) = (lo.min(c.1), hi.max(c.1));
        }
        assert!(lo * 255.0 > 11.0 && hi * 255.0 < 66.0 && hi > lo * 3.0, "{} {}", lo * 255.0, hi * 255.0);
    }

    #[test]
    fn the_ground_has_no_steps() {
        for y in 0..200 {
            for x in 0..319 {
                let (a, b) = (smoke(x as f32 / 319.0, y as f32 / 199.0), smoke((x + 1) as f32 / 319.0, y as f32 / 199.0));
                assert!((a.0 - b.0).abs() < 1.6 / 255.0, "{x} {y}");
            }
        }
    }

    #[test]
    fn every_text_reads_on_every_surface() {
        let panels = [BAR, PANEL, SHEET, MENU, TOAST];
        for under in ground().chain(panels) {
            assert!(contrast(TEXT, under) > 9.0);
            assert!(contrast(SOFT, under) > 4.5);
            assert!(contrast(FAINT, under) > 3.4, "{under:?} {}", contrast(FAINT, under));
            assert!(contrast(ACCENT, under) > 9.0);
        }
        assert!(contrast(INK, IVORY) > 12.0);
    }
}
