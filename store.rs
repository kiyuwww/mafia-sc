use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::*;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::{HSTRING, w};

use crate::api::{Track, User};
use crate::hotkeys::Keys;

pub fn dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let base = std::env::var_os("ONYX_DATA").map(PathBuf::from).unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_else(|| ".".into())).join("Onyx")
        });
        let _ = std::fs::create_dir_all(&base);
        base
    })
    .clone()
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Session {
    pub token: Option<String>,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub me: Option<User>,
    #[serde(default)]
    pub guest: bool,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct State {
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: u8,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
    pub place: Option<(i32, i32)>,
    pub muted: bool,
    pub recent: Vec<Arc<Track>>,
    pub queue: Vec<Arc<Track>>,
    pub index: usize,
    pub position: f64,
}

impl Default for State {
    fn default() -> Self {
        State {
            volume: 0.8,
            shuffle: false,
            repeat: 0,
            width: 1280,
            height: 820,
            maximized: false,
            place: None,
            muted: false,
            recent: Vec::new(),
            queue: Vec::new(),
            index: 0,
            position: 0.0,
        }
    }
}

pub fn write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    static TURN: AtomicU64 = AtomicU64::new(0);
    let tmp = path.with_extension(format!("{}-{}.tmp", std::process::id(), TURN.fetch_add(1, Relaxed)));
    let done = std::fs::write(&tmp, data).and_then(|()| std::fs::rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

impl State {
    fn healed(mut self) -> State {
        let fresh = State::default();
        if !(0.0..=1.0).contains(&self.volume) {
            self.volume = fresh.volume;
        }
        if !self.position.is_finite() || self.position < 0.0 {
            self.position = 0.0;
        }
        self.repeat = self.repeat.min(2);
        self.width = self.width.clamp(400, 16_000);
        self.height = self.height.clamp(300, 16_000);
        self.recent.truncate(RECENT);
        if self.index >= self.queue.len() {
            (self.index, self.position) = (0, 0.0);
        }
        self
    }
}

pub const RECENT: usize = 60;

pub fn load_state() -> State {
    read_json::<State>("state.json").unwrap_or_default().healed()
}

pub fn save_state(s: &State, turn: u64) {
    static LAST: Mutex<u64> = Mutex::new(0);
    let Ok(v) = serde_json::to_vec(s) else { return };
    let mut last = LAST.lock().unwrap();
    if turn > *last {
        *last = turn;
        let _ = write(&dir().join("state.json"), &v);
    }
}

pub fn load_keys() -> Keys {
    read_json::<Keys>("keys.json").unwrap_or_default().healed()
}

pub fn save_keys(keys: &Keys) -> bool {
    serde_json::to_vec(keys).is_ok_and(|v| write(&dir().join("keys.json"), &v).is_ok())
}

fn read_json<T: DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_slice(&std::fs::read(dir().join(name)).ok()?).ok()
}

pub fn load_session() -> Session {
    std::fs::read(dir().join("session.bin"))
        .ok()
        .and_then(|raw| dpapi(&raw, false))
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

fn save_session(s: &Session) -> bool {
    serde_json::to_vec(s)
        .ok()
        .and_then(|raw| dpapi(&raw, true))
        .is_some_and(|raw| write(&dir().join("session.bin"), &raw).is_ok())
}

struct Turn(HANDLE);

impl Turn {
    fn take() -> Option<Turn> {
        unsafe {
            let h = CreateMutexW(None, false, &HSTRING::from(mark("Session"))).ok()?;
            WaitForSingleObject(h, 3000);
            Some(Turn(h))
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn mark(kind: &str) -> String {
    let place: String = dir().to_string_lossy().chars().map(|c| if c == '\\' { '/' } else { c }).collect();
    format!("Local\\Onyx.{kind}:{place}")
}

pub fn edit_session(f: impl FnOnce(&mut Session)) -> bool {
    let _turn = Turn::take();
    let mut s = load_session();
    f(&mut s);
    save_session(&s)
}

pub fn forget_session() -> bool {
    let _ = std::fs::remove_file(dir().join("session.bin"));
    let profile = dir().join("login");
    let _ = std::fs::remove_dir_all(&profile);
    !profile.exists()
}

fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if protect {
            CryptProtectData(&input, w!("Onyx"), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_state_is_healed() {
        let s: State = serde_json::from_str(r#"{"volume":7.5,"repeat":9,"width":-3,"height":0,"position":-1.0,"index":5}"#).unwrap();
        let s = s.healed();
        assert_eq!((s.volume, s.repeat, s.width, s.height, s.position, s.index), (0.8, 2, 400, 300, 0.0, 0));
    }

    #[test]
    fn dpapi_round_trip_hides_the_token() {
        let raw = br#"{"token":"2-secret"}"#;
        let sealed = dpapi(raw, true).unwrap();
        assert!(!sealed.windows(6).any(|w| w == b"secret"));
        assert_eq!(dpapi(&sealed, false).unwrap(), raw);
    }
}
