use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

const TEXT: u32 = 13;

#[derive(Default)]
pub struct Field {
    buf: Vec<u16>,
    pub text: String,
    pub caret: usize,
    pub anchor: usize,
    pub focus: bool,
    pub shift: f32,
    pub touched: f64,
}

impl Field {
    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }
    pub fn set(&mut self, s: &str) {
        self.buf = s.encode_utf16().collect();
        self.text = s.to_owned();
        self.caret = self.buf.len();
        self.anchor = self.caret;
    }
    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.buf.len();
    }
    pub fn place(&mut self, at: u32, extend: bool) {
        self.caret = (at as usize).min(self.buf.len());
        if !extend {
            self.anchor = self.caret;
        }
    }
    fn replace(&mut self, with: &[u16]) {
        let (a, b) = self.selection();
        self.buf.splice(a..b, with.iter().copied());
        self.caret = a + with.len();
        self.anchor = self.caret;
        self.text = String::from_utf16_lossy(&self.buf);
    }
    pub fn typed(&mut self, c: u16) -> bool {
        if c < 32 || c == 127 || self.buf.len() > 300 {
            return false;
        }
        self.replace(&[c]);
        true
    }
    fn word(&self, back: bool) -> usize {
        let gap = |i: usize| self.buf.get(i).is_none_or(|c| *c == 32);
        let mut i = self.caret;
        if back {
            while i > 0 && gap(i - 1) {
                i -= 1;
            }
            while i > 0 && !gap(i - 1) {
                i -= 1;
            }
        } else {
            while i < self.buf.len() && !gap(i) {
                i += 1;
            }
            while i < self.buf.len() && gap(i) {
                i += 1;
            }
        }
        i
    }
    pub fn key(&mut self, k: VIRTUAL_KEY, ctrl: bool, shift: bool) -> (bool, bool) {
        let (a, b) = self.selection();
        let step = |back: bool, s: &Self| match (ctrl, back) {
            (true, _) => s.word(back),
            (_, true) => s.caret.saturating_sub(1),
            (_, false) => (s.caret + 1).min(s.buf.len()),
        };
        match k {
            VK_LEFT | VK_RIGHT => {
                let back = k == VK_LEFT;
                self.caret = if a != b && !shift { if back { a } else { b } } else { step(back, self) };
                if !shift {
                    self.anchor = self.caret;
                }
            }
            VK_HOME | VK_END => {
                self.caret = if k == VK_HOME { 0 } else { self.buf.len() };
                if !shift {
                    self.anchor = self.caret;
                }
            }
            VK_BACK | VK_DELETE => {
                if a == b {
                    self.anchor = step(k == VK_BACK, self);
                }
                let changed = self.caret != self.anchor;
                self.replace(&[]);
                return (true, changed);
            }
            VK_A if ctrl => self.select_all(),
            VK_C | VK_X if ctrl => {
                if a != b {
                    copy(&String::from_utf16_lossy(&self.buf[a..b]));
                    if k == VK_X {
                        self.replace(&[]);
                        return (true, true);
                    }
                }
            }
            VK_V if ctrl => {
                let s: Vec<u16> = paste().trim().chars().filter(|c| !c.is_control()).take(300).collect::<String>().encode_utf16().collect();
                self.replace(&s);
                return (true, true);
            }
            _ => return (false, false),
        }
        (true, false)
    }
}

pub fn copy(s: &str) {
    let wide: Vec<u16> = s.encode_utf16().chain([0]).collect();
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let p = GlobalLock(mem).cast::<u16>();
            if !p.is_null() {
                p.copy_from_nonoverlapping(wide.as_ptr(), wide.len());
                let _ = GlobalUnlock(mem);
                let _ = SetClipboardData(TEXT, Some(HANDLE(mem.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

fn paste() -> String {
    unsafe {
        if OpenClipboard(None).is_err() {
            return String::new();
        }
        let mut out = String::new();
        if let Ok(h) = GetClipboardData(TEXT) {
            let mem = HGLOBAL(h.0);
            let p = GlobalLock(mem).cast::<u16>();
            if !p.is_null() {
                let max = GlobalSize(mem) / 2;
                let len = (0..max).position(|i| *p.add(i) == 0).unwrap_or(max);
                out = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
                let _ = GlobalUnlock(mem);
            }
        }
        let _ = CloseClipboard();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_words_and_selection() {
        let mut f = Field::default();
        f.set("boards of canada");
        assert_eq!(f.key(VK_BACK, true, false), (true, true));
        assert_eq!(f.text, "boards of ");
        f.select_all();
        assert!(f.typed('я' as u16));
        assert_eq!((f.text.as_str(), f.caret), ("я", 1));
        assert_eq!(f.key(VK_DELETE, false, false), (true, false));
    }
}
