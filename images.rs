use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};

use crate::gfx::{Fx, FxMap, Gfx, hash_of};
use crate::{net, store};

const GPU_BUDGET: usize = 72 * 1024 * 1024;
const DISK_BUDGET: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Cover,
    Blur,
}

struct Want {
    key: u64,
    url: String,
    px: u32,
    kind: Kind,
}

struct Pixels {
    key: u64,
    size: u32,
    data: Vec<u8>,
}

enum State {
    Pending,
    Failed(Instant),
    Ready { bmp: ID2D1Bitmap1, bytes: usize, born: f64 },
}

struct Entry {
    state: State,
    used: f64,
}

pub struct Images {
    map: FxMap<u64, Entry>,
    stack: Arc<(Mutex<Vec<Want>>, Condvar)>,
    done: Receiver<Result<Pixels, u64>>,
    bytes: usize,
}

impl Images {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Images {
        let stack: Arc<(Mutex<Vec<Want>>, Condvar)> = Default::default();
        let (tx, done) = channel();
        for i in 0..4 {
            let (stack, tx, wake) = (stack.clone(), tx.clone(), wake.clone());
            let _ = std::thread::Builder::new().name("covers".into()).stack_size(512 * 1024).spawn(move || {
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                }
                if i == 0 {
                    tidy();
                }
                worker(stack, tx, wake)
            });
        }
        Images { map: Default::default(), stack, done, bytes: 0 }
    }

    pub fn pump(&mut self, g: &Gfx, now: f64) -> bool {
        for _ in 0..6 {
            match self.done.try_recv() {
                Ok(Ok(p)) => {
                    let state = match g.upload(p.size, p.size, &p.data) {
                        Some(bmp) => {
                            self.bytes += p.data.len();
                            State::Ready { bmp, bytes: p.data.len(), born: now }
                        }
                        None => State::Failed(Instant::now()),
                    };
                    self.map.insert(p.key, Entry { state, used: now });
                }
                Ok(Err(key)) => {
                    self.map.insert(key, Entry { state: State::Failed(Instant::now()), used: now });
                }
                Err(_) => return false,
            }
        }
        true
    }

    pub fn trim(&mut self) {
        if self.bytes <= GPU_BUDGET {
            return;
        }
        let mut old: Vec<_> = self
            .map
            .iter()
            .filter_map(|(k, e)| match &e.state {
                State::Ready { bytes, .. } => Some((e.used, *k, *bytes)),
                _ => None,
            })
            .collect();
        old.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, key, bytes) in old {
            if self.bytes <= GPU_BUDGET * 3 / 4 {
                break;
            }
            self.map.remove(&key);
            self.bytes -= bytes;
        }
    }

    pub fn reset(&mut self) {
        self.map.clear();
        self.bytes = 0;
    }

    pub fn get(&mut self, url: &str, px: u32, kind: Kind, now: f64) -> Option<(ID2D1Bitmap1, f32)> {
        let key = hash_of((url, px, kind));
        if let Some(e) = self.map.get_mut(&key) {
            e.used = now;
            match &e.state {
                State::Ready { bmp, born, .. } => return Some((bmp.clone(), ((now - born) / 0.24).clamp(0.0, 1.0) as f32)),
                State::Pending => return None,
                State::Failed(at) if at.elapsed() < Duration::from_secs(20) => return None,
                State::Failed(_) => {}
            }
        }
        self.map.insert(key, Entry { state: State::Pending, used: now });
        let mut stack = self.stack.0.lock().unwrap();
        stack.push(Want { key, url: url.to_owned(), px, kind });
        if stack.len() > 120 {
            for w in stack.drain(..40) {
                self.map.remove(&w.key);
            }
        }
        self.stack.1.notify_one();
        None
    }
}

fn folder() -> PathBuf {
    let dir = store::dir().join("covers");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn tidy() {
    let Ok(list) = std::fs::read_dir(folder()) else { return };
    let mut files: Vec<_> = list
        .flatten()
        .filter_map(|f| {
            let m = f.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), f.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, path) in files {
        if total <= DISK_BUDGET {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= len;
        }
    }
}

fn worker(stack: Arc<(Mutex<Vec<Want>>, Condvar)>, tx: Sender<Result<Pixels, u64>>, wake: Arc<dyn Fn() + Send + Sync>) {
    let factory: IWICImagingFactory = unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        match CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) {
            Ok(f) => f,
            Err(_) => return,
        }
    };
    let dir = folder();
    loop {
        let want = {
            let mut list = stack.0.lock().unwrap();
            loop {
                match list.pop() {
                    Some(w) => break w,
                    None => list = stack.1.wait(list).unwrap(),
                }
            }
        };
        let made = load(&factory, &dir, &want);
        if tx.send(made.ok_or(want.key)).is_err() {
            return;
        }
        wake();
    }
}

fn load(factory: &IWICImagingFactory, dir: &std::path::Path, want: &Want) -> Option<Pixels> {
    let mut h = Fx::default();
    want.url.hash(&mut h);
    let file = dir.join(format!("{:016x}", h.finish()));
    let raw = match std::fs::read(&file) {
        Ok(raw) if !raw.is_empty() => raw,
        _ => {
            let r = net::get(&want.url, net::COVER).ok().filter(|r| r.status == 200)?;
            let _ = store::write(&file, &r.body);
            r.body
        }
    };
    let size = if want.kind == Kind::Blur { 40 } else { want.px };
    let data = decode(factory, &raw, size);
    if data.is_none() {
        let _ = std::fs::remove_file(&file);
    }
    let mut data = data?;
    if want.kind == Kind::Blur {
        blur(&mut data, size as usize);
    }
    Some(Pixels { key: want.key, size, data })
}

fn decode(f: &IWICImagingFactory, raw: &[u8], size: u32) -> Option<Vec<u8>> {
    unsafe {
        let stream = f.CreateStream().ok()?;
        stream.InitializeFromMemory(raw).ok()?;
        let decoder = f.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h).ok()?;
        let side = w.min(h);
        if side == 0 || w.max(h) > 12_000 {
            return None;
        }
        let crop = f.CreateBitmapClipper().ok()?;
        let area = WICRect { X: ((w - side) / 2) as i32, Y: ((h - side) / 2) as i32, Width: side as i32, Height: side as i32 };
        crop.Initialize(&frame, &area).ok()?;
        let format = f.CreateFormatConverter().ok()?;
        format
            .Initialize(&crop, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
            .ok()?;
        let scaler = f.CreateBitmapScaler().ok()?;
        scaler.Initialize(&format, size, size, WICBitmapInterpolationModeFant).ok()?;
        let mut px = vec![0u8; (size * size * 4) as usize];
        scaler.CopyPixels(std::ptr::null(), size * 4, &mut px).ok()?;
        Some(px)
    }
}

fn blur(px: &mut [u8], n: usize) {
    const RAD: isize = 6;
    for pass in 0..6 {
        let src = px.to_vec();
        let (step, line) = if pass % 2 == 0 { (4, n * 4) } else { (n * 4, 4) };
        for l in 0..n {
            for i in 0..n {
                for c in 0..3 {
                    let sum: u32 = (-RAD..=RAD)
                        .map(|d| src[l * line + (i as isize + d).clamp(0, n as isize - 1) as usize * step + c] as u32)
                        .sum();
                    px[l * line + i * step + c] = (sum / (2 * RAD as u32 + 1)) as u8;
                }
            }
        }
    }
    for p in px.as_chunks_mut::<4>().0 {
        let grey = (p[0] as f32 + p[1] as f32 + p[2] as f32) / 3.0;
        for c in &mut p[..3] {
            *c = (grey + (*c as f32 - grey) * 1.45).clamp(0.0, 255.0) as u8;
        }
    }
}
