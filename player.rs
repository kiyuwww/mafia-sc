use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use symphonia_core::audio::{AudioBufferRef, Channels, Signal};
use symphonia_core::codecs::{CODEC_TYPE_AAC, CodecParameters, Decoder, DecoderOptions};
use symphonia_core::formats::Packet;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::core::{Interface, PCWSTR, implement, w};

use crate::api::{Api, Fail, Track};
use crate::net;
use crate::web::Web;

const FRAME: usize = 1024;
const RING: usize = 1 << 17;
const FADE: usize = 512;
const DEPTH: usize = 4;
const KEPT: usize = 6;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase {
    Idle,
    Loading,
    Playing,
    Ended,
}

impl From<u8> for Phase {
    fn from(v: u8) -> Phase {
        match v {
            1 => Phase::Loading,
            2 => Phase::Playing,
            3 => Phase::Ended,
            _ => Phase::Idle,
        }
    }
}

type Wake = Arc<dyn Fn() + Send + Sync>;
type Job = Box<dyn FnOnce() + Send>;

enum Cmd {
    Load { generation: u32, track: Arc<Track>, at: f64, epoch: u32 },
    Next(Option<(u32, Arc<Track>)>),
    Prime(Arc<Track>),
    Seek { at: f64, epoch: u32 },
    Poke,
}

struct Shared {
    epoch: AtomicU32,
    generation: AtomicU32,
    pos: AtomicU64,
    phase: AtomicU8,
    level: AtomicU32,
    want: AtomicBool,
    volume: AtomicU32,
    moved: AtomicBool,
    stream: Mutex<Option<Arc<Stream>>>,
    errors: Mutex<Vec<(u32, Fail)>>,
    event: HANDLE,
    wake: Wake,
}
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Shared {
    fn set_phase(&self, p: Phase) {
        if self.phase.swap(p as u8, AcqRel) != p as u8 {
            (self.wake)();
        }
    }
    fn poke_output(&self) {
        unsafe {
            let _ = SetEvent(self.event);
        }
    }
    fn report(&self, generation: u32, why: Fail) {
        self.errors.lock().unwrap().push((generation, why));
        (self.wake)();
    }
}

struct Pool {
    queue: Mutex<[VecDeque<Job>; 2]>,
    ready: Condvar,
}

impl Pool {
    fn new(threads: usize) -> Arc<Pool> {
        let pool = Arc::new(Pool { queue: Default::default(), ready: Condvar::new() });
        for _ in 0..threads {
            let pool = pool.clone();
            spawn("fetch", THREAD_PRIORITY_NORMAL, move || {
                loop {
                    let job = {
                        let mut q = pool.queue.lock().unwrap();
                        loop {
                            if let Some(job) = q[0].pop_front() {
                                break job;
                            }
                            if let Some(job) = q[1].pop_front() {
                                break job;
                            }
                            q = pool.ready.wait(q).unwrap();
                        }
                    };
                    job();
                }
            });
        }
        pool
    }
    fn push(&self, urgent: bool, job: Job) {
        self.queue.lock().unwrap()[usize::from(!urgent)].push_back(job);
        self.ready.notify_one();
    }
}

pub struct Player {
    s: Arc<Shared>,
    tx: Sender<Cmd>,
    pub web: Web,
    on_web: bool,
    track: Option<(u32, Arc<Track>, f64)>,
    primed: u64,
}

impl Player {
    pub fn new(api: Arc<Api>, volume: f32, wake: Wake) -> Player {
        let event = unsafe { CreateEventW(None, false, false, None) }.unwrap_or_default();
        let s = Arc::new(Shared {
            epoch: AtomicU32::new(0),
            generation: AtomicU32::new(0),
            pos: AtomicU64::new(0),
            phase: AtomicU8::new(Phase::Idle as u8),
            level: AtomicU32::new(0),
            want: AtomicBool::new(false),
            volume: AtomicU32::new(volume.to_bits()),
            moved: AtomicBool::new(false),
            stream: Mutex::new(None),
            errors: Mutex::new(Vec::new()),
            event,
            wake,
        });
        let web = Web::new(api.clone(), volume, s.wake.clone());
        let (tx, rx) = channel();
        let pool = Pool::new(4);
        pool.push(false, Box::new(|| net::warm("https://playback.media-streaming.soundcloud.cloud/")));
        let deck = Deck {
            api,
            pool,
            poke: tx.clone(),
            s: s.clone(),
            rx,
            epoch: 0,
            shelf: Vec::new(),
            cur: None,
            last: None,
            next: None,
            primed: None,
            out: None,
            full: false,
            rest_until: None,
        };
        spawn("decode", THREAD_PRIORITY_ABOVE_NORMAL, move || deck.run());
        let shared = s.clone();
        spawn("output", THREAD_PRIORITY_HIGHEST, move || output(shared));
        Player { s, tx, web, on_web: false, track: None, primed: 0 }
    }

    pub fn load(&mut self, generation: u32, t: Arc<Track>, at: f64, play: bool, sealed: bool) {
        self.track = Some((generation, t.clone(), at));
        self.primed = 0;
        if sealed {
            self.s.want.store(false, Relaxed);
            self.s.poke_output();
            self.on_web = true;
            self.web.load(generation, &t, at, play);
            return;
        }
        if std::mem::take(&mut self.on_web) {
            self.web.stop();
        }
        self.s.want.store(play, Relaxed);
        let epoch = self.renumber(at);
        self.s.set_phase(Phase::Loading);
        let _ = self.tx.send(Cmd::Load { generation, track: t, at, epoch });
    }
    fn renumber(&self, at: f64) -> u32 {
        let epoch = self.s.epoch.fetch_add(1, AcqRel) + 1;
        self.s.pos.store(at.to_bits(), Release);
        epoch
    }
    pub fn next(&self, n: Option<(u32, Arc<Track>)>) {
        let _ = self.tx.send(Cmd::Next(n));
    }
    pub fn prime(&mut self, t: &Arc<Track>, sealed: bool) {
        if std::mem::replace(&mut self.primed, t.id) == t.id || self.track.as_ref().is_some_and(|x| x.1.id == t.id) {
            return;
        }
        if sealed {
            self.web.warm(t.id, true);
        } else {
            let _ = self.tx.send(Cmd::Prime(t.clone()));
        }
    }
    pub fn warm(&mut self, t: &Track, deep: bool) {
        self.web.warm(t.id, deep);
    }
    pub fn on_web(&self) -> bool {
        self.on_web
    }
    pub fn seek(&mut self, at: f64) {
        if self.on_web {
            return self.web.seek(at);
        }
        let epoch = self.renumber(at);
        let _ = self.tx.send(Cmd::Seek { at, epoch });
    }
    pub fn play(&mut self, on: bool) {
        if self.on_web {
            return self.web.play(on);
        }
        self.s.want.store(on, Relaxed);
        self.s.poke_output();
        if on {
            let _ = self.tx.send(Cmd::Poke);
        }
    }
    pub fn hush(&mut self) {
        if self.playing() {
            self.play(false);
            std::thread::sleep(Duration::from_millis(70));
        }
    }
    pub fn playing(&self) -> bool {
        if self.on_web { self.web.playing() } else { self.s.want.load(Relaxed) }
    }
    pub fn set_volume(&mut self, v: f32) {
        self.web.set_volume(v);
        self.s.volume.store(v.to_bits(), Relaxed);
    }
    pub fn phase(&self) -> Phase {
        if self.on_web { self.web.phase() } else { Phase::from(self.s.phase.load(Acquire)) }
    }
    pub fn generation(&self) -> u32 {
        if self.on_web { self.web.generation() } else { self.s.generation.load(Acquire) }
    }
    pub fn level(&self) -> f32 {
        f32::from_bits(self.s.level.load(Relaxed))
    }
    pub fn position(&self) -> f64 {
        if self.on_web { self.web.position() } else { f64::from_bits(self.s.pos.load(Acquire)).max(0.0) }
    }
    pub fn take_errors(&mut self) -> Vec<(u32, Fail)> {
        let mut list = std::mem::take(&mut *self.s.errors.lock().unwrap());
        if let Some((generation, t, at)) = self.track.clone()
            && !self.on_web
            && list.contains(&(generation, Fail::Drm))
        {
            list.retain(|e| *e != (generation, Fail::Drm));
            let play = self.s.want.swap(false, Relaxed);
            self.on_web = true;
            self.web.load(generation, &t, at, play);
        }
        list.extend(self.web.take_errors());
        list
    }
}

fn spawn(name: &str, priority: THREAD_PRIORITY, f: impl FnOnce() + Send + 'static) {
    let run = move || {
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), priority);
        }
        f()
    };
    std::thread::Builder::new().name(name.into()).stack_size(512 * 1024).spawn(run).expect("thread");
}

struct Ring {
    buf: Box<[[AtomicU32; 2]]>,
    head: AtomicUsize,
    tail: AtomicUsize,
}

impl Ring {
    fn new(frames: usize) -> Ring {
        let frames = frames.next_power_of_two();
        Ring { buf: (0..frames).map(|_| Default::default()).collect(), head: AtomicUsize::new(0), tail: AtomicUsize::new(0) }
    }
    fn len(&self) -> usize {
        self.head.load(Acquire) - self.tail.load(Acquire)
    }
    fn free(&self) -> usize {
        self.buf.len() - self.len()
    }
    fn push(&self, frames: impl Iterator<Item = [f32; 2]>) {
        let mask = self.buf.len() - 1;
        let mut head = self.head.load(Relaxed);
        for f in frames {
            let slot = &self.buf[head & mask];
            slot[0].store(f[0].to_bits(), Relaxed);
            slot[1].store(f[1].to_bits(), Relaxed);
            head += 1;
        }
        self.head.store(head, Release);
    }
    fn read(&self, at: usize) -> [f32; 2] {
        let slot = &self.buf[at & (self.buf.len() - 1)];
        [f32::from_bits(slot[0].load(Relaxed)), f32::from_bits(slot[1].load(Relaxed))]
    }
}

#[derive(Clone, Copy)]
struct Mark {
    at: usize,
    generation: u32,
    base: f64,
    rate: u32,
}

struct Stream {
    epoch: u32,
    ring: Ring,
    marks: Mutex<VecDeque<Mark>>,
    eof: AtomicBool,
}

#[derive(Clone)]
struct Seg {
    url: String,
    start: f64,
}

enum Data {
    Coming(Option<Arc<Vec<u8>>>),
    Ready(Arc<Vec<u8>>),
    Lost(Fail),
}

#[derive(Default, PartialEq)]
enum Stage {
    #[default]
    Rest,
    Queued,
    Running,
}

#[derive(Default)]
struct SourceState {
    segs: Vec<Seg>,
    version: u32,
    init: Option<Init>,
    data: HashMap<usize, Data>,
    err: Option<Fail>,
    stage: Stage,
    wish: f64,
}

struct Source {
    track: Arc<Track>,
    api: Arc<Api>,
    pool: Arc<Pool>,
    poke: Sender<Cmd>,
    alive: AtomicBool,
    urgent: AtomicBool,
    focus: AtomicUsize,
    depth: AtomicUsize,
    renewing: Mutex<()>,
    st: Mutex<SourceState>,
}

fn index_at(segs: &[Seg], at: f64) -> usize {
    segs.partition_point(|s| s.start <= at).saturating_sub(1)
}

impl Source {
    fn open(self: &Arc<Self>, at: f64, depth: usize, urgent: bool) {
        self.depth.store(depth, Relaxed);
        self.urgent.store(urgent, Relaxed);
        let mut st = self.st.lock().unwrap();
        self.alive.store(true, Relaxed);
        st.wish = at;
        if st.init.is_some() && !st.segs.is_empty() {
            let first = index_at(&st.segs, at);
            drop(st);
            return self.want(first);
        }
        if st.stage == Stage::Running || st.stage == Stage::Queued && !urgent {
            return;
        }
        st.stage = Stage::Queued;
        st.err = None;
        drop(st);
        let me = self.clone();
        self.pool.push(urgent, Box::new(move || me.prepare()));
    }

    fn rest(&self) {
        let mut st = self.st.lock().unwrap();
        self.alive.store(false, Relaxed);
        st.data.retain(|i, d| *i < 2 && matches!(d, Data::Ready(_)));
    }

    fn prepare(self: &Arc<Self>) {
        {
            let mut st = self.st.lock().unwrap();
            if st.stage != Stage::Queued {
                return;
            }
            st.stage = Stage::Running;
        }
        loop {
            let made = self.manifest();
            let mut st = self.st.lock().unwrap();
            if made == Err(None) && self.alive.load(Relaxed) {
                continue;
            }
            st.stage = Stage::Rest;
            if let Err(Some(e)) = made {
                st.err = Some(e);
            }
            break;
        }
        let _ = self.poke.send(Cmd::Poke);
    }

    fn manifest(self: &Arc<Self>) -> Result<(), Option<Fail>> {
        let live = || if self.alive.load(Relaxed) { Ok(()) } else { Err(None) };
        live()?;
        let (url, _) = self.api.stream_url(&self.track)?;
        live()?;
        let list = fetch(&url)?;
        let (map, segs) = playlist(&String::from_utf8_lossy(&list), &url);
        if segs.is_empty() {
            return Err(Some(Fail::Bad));
        }
        let first = {
            let mut st = self.st.lock().unwrap();
            st.segs = segs;
            st.version += 1;
            if st.init.is_some() {
                return Ok(());
            }
            index_at(&st.segs, st.wish)
        };
        self.want(first);
        let made = init(&fetch(&map.ok_or(Some(Fail::Bad))?)?).ok_or(Some(Fail::Bad))?;
        self.st.lock().unwrap().init = Some(made);
        Ok(())
    }

    fn renew(self: &Arc<Self>, version: u32) -> bool {
        let _one = self.renewing.lock().unwrap();
        let known = self.st.lock().unwrap().version;
        known != version || self.manifest().is_ok()
    }

    fn want(self: &Arc<Self>, at: usize) {
        let mut st = self.st.lock().unwrap();
        self.focus.store(at, Relaxed);
        let depth = self.depth.load(Relaxed);
        let end = (at + depth).min(st.segs.len());
        for i in at..end {
            if st.data.contains_key(&i) {
                continue;
            }
            st.data.insert(i, Data::Coming(None));
            let me = self.clone();
            self.pool.push(self.urgent.load(Relaxed), Box::new(move || me.pull(i)));
        }
        if st.data.len() > 16 {
            st.data.retain(|&i, d| i + 3 >= at && i <= at + depth + 1 || matches!(d, Data::Coming(_)));
        }
    }

    fn relevant(&self, i: usize) -> bool {
        let focus = self.focus.load(Relaxed);
        self.alive.load(Relaxed) && i >= focus && i <= focus + self.depth.load(Relaxed)
    }

    fn ahead(&self, seg: usize) -> bool {
        let st = self.st.lock().unwrap();
        (seg..=seg + 1).all(|i| i >= st.segs.len() || matches!(st.data.get(&i), Some(Data::Ready(_))))
    }

    fn pull(self: &Arc<Self>, i: usize) {
        let mut tries = 0u32;
        let why = loop {
            let (url, version) = {
                let mut st = self.st.lock().unwrap();
                if !self.relevant(i) {
                    st.data.remove(&i);
                    return;
                }
                match st.segs.get(i) {
                    Some(s) => (s.url.clone(), st.version),
                    None => return,
                }
            };
            let (mut told, mut when) = (0usize, Instant::now());
            let got = net::stream(&url, net::MEDIA, &mut |part| {
                if !self.relevant(i) {
                    return false;
                }
                if part.len() >= told + 24 * 1024 && when.elapsed() > Duration::from_millis(25) && i == self.focus.load(Relaxed) {
                    (told, when) = (part.len(), Instant::now());
                    let copy = Arc::new(part.to_vec());
                    self.st.lock().unwrap().data.insert(i, Data::Coming(Some(copy)));
                    let _ = self.poke.send(Cmd::Poke);
                }
                true
            });
            let e = match got {
                Ok(r) if r.status == 200 => {
                    self.st.lock().unwrap().data.insert(i, Data::Ready(Arc::new(r.body)));
                    let _ = self.poke.send(Cmd::Poke);
                    return;
                }
                Ok(r) => Fail::Status(r.status),
                Err(net::Broken::Offline) => Fail::Offline,
                Err(net::Broken::Stopped) => continue,
            };
            tries += 1;
            if tries > 4 {
                break e;
            }
            if !matches!(e, Fail::Status(_)) || !self.renew(version) {
                std::thread::sleep(Duration::from_millis(200 << tries));
            }
        };
        let mut st = self.st.lock().unwrap();
        if i == self.focus.load(Relaxed) && self.alive.load(Relaxed) {
            st.data.insert(i, Data::Lost(why));
        } else {
            st.data.remove(&i);
        }
        drop(st);
        let _ = self.poke.send(Cmd::Poke);
    }
}

fn fetch(url: &str) -> Result<Vec<u8>, Fail> {
    match net::get(url, net::MEDIA) {
        Ok(r) if r.status == 200 => Ok(r.body),
        Ok(r) => Err(Fail::Status(r.status)),
        Err(_) => Err(Fail::Offline),
    }
}

fn playlist(text: &str, base: &str) -> (Option<String>, Vec<Seg>) {
    let full = |u: &str| {
        if u.starts_with("https://") {
            u.to_owned()
        } else {
            let stem = base.split('?').next().unwrap_or(base);
            format!("{}/{u}", stem.rsplit_once('/').map_or(stem, |x| x.0))
        }
    };
    let (mut map, mut segs, mut at, mut dur) = (None, Vec::new(), 0.0, 0.0);
    for line in text.lines().map(str::trim) {
        if let Some(x) = line.strip_prefix("#EXTINF:") {
            dur = x.split(',').next().and_then(|d| d.parse().ok()).unwrap_or(0.0);
        } else if let Some(x) = line.strip_prefix("#EXT-X-MAP:") {
            map = x.split("URI=\"").nth(1).and_then(|u| u.split('"').next()).map(full);
        } else if !line.is_empty() && !line.starts_with('#') {
            segs.push(Seg { url: full(line), start: at });
            at += dur;
        }
    }
    (map, segs)
}

#[derive(Clone, Debug, PartialEq)]
struct Init {
    config: Vec<u8>,
    rate: u32,
    channels: u32,
    prime: usize,
}

fn be(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn boxes(b: &[u8]) -> impl Iterator<Item = (&[u8], usize, &[u8])> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let size = be(b, at)? as usize;
        let kind = b.get(at + 4..at + 8)?;
        let size = if size == 0 { b.len() - at } else { size };
        let body = b.get(at + 8..at + size)?;
        let start = at + 8;
        at += size.max(8);
        Some((kind, start, body))
    })
}

fn child<'a>(b: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(b, |b, k| boxes(b).find(|x| x.0 == **k).map(|x| x.2))
}

fn init(b: &[u8]) -> Option<Init> {
    let trak = child(b, &[b"moov", b"trak"])?;
    let mdhd = child(trak, &[b"mdia", b"mdhd"])?;
    let scale = be(mdhd, if *mdhd.first()? == 1 { 20 } else { 12 })?;
    let stsd = child(trak, &[b"mdia", b"minf", b"stbl", b"stsd"])?;
    let (_, _, entry) = boxes(stsd.get(8..)?).find(|x| x.0 == b"mp4a")?;
    let channels = u16::from_be_bytes(entry.get(16..18)?.try_into().ok()?) as u32;
    let rate = be(entry, 24)? >> 16;
    let (_, _, esds) = boxes(entry.get(28..)?).find(|x| x.0 == b"esds")?;
    let config = decoder_config(esds.get(4..)?)?;
    let delay = child(trak, &[b"edts", b"elst"])
        .and_then(|e| if *e.first()? == 1 { be(e, 20) } else { be(e, 12) })
        .filter(|&d| d < scale / 2)
        .unwrap_or(0);
    let prime = (delay as u64 * rate as u64 / scale.max(1) as u64) as usize;
    Some(Init { config, rate, channels, prime })
}

fn decoder_config(mut b: &[u8]) -> Option<Vec<u8>> {
    loop {
        let tag = *b.first()?;
        let (mut len, mut i) = (0usize, 1);
        loop {
            let c = *b.get(i)?;
            len = len << 7 | (c & 127) as usize;
            i += 1;
            if c & 128 == 0 {
                break;
            }
        }
        let body = b.get(i..)?;
        b = match tag {
            3 => body.get(3..)?,
            4 => body.get(13..)?,
            5 => return Some(body.get(..len)?.to_vec()),
            _ => body.get(len..)?,
        };
    }
}

fn samples(b: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (kind, start, moof) in boxes(b) {
        if kind != b"moof" {
            continue;
        }
        let moof_at = start - 8;
        for (_, _, traf) in boxes(moof).filter(|x| x.0 == b"traf") {
            let mut fixed = 0;
            for (kind, _, x) in boxes(traf) {
                let flags = be(x, 0).unwrap_or(0) & 0xff_ffff;
                if kind == b"tfhd" {
                    let skip = 8 + 8 * (flags & 1) as usize + 4 * (flags >> 1 & 1) as usize + 4 * (flags >> 3 & 1) as usize;
                    if flags & 0x10 != 0 {
                        fixed = be(x, skip).unwrap_or(0) as usize;
                    }
                }
                if kind != b"trun" {
                    continue;
                }
                let count = be(x, 4).unwrap_or(0) as usize;
                let mut i = 8;
                let mut at = moof_at;
                if flags & 1 != 0 {
                    at = moof_at.wrapping_add_signed(be(x, i).unwrap_or(0) as i32 as isize);
                    i += 4;
                }
                i += 4 * (flags >> 2 & 1) as usize;
                let has = |f: u32| 4 * usize::from(flags & f != 0);
                let step = has(0x100) + has(0x200) + has(0x400) + has(0x800);
                for k in 0..count {
                    let size = match flags & 0x200 != 0 {
                        true => match be(x, i + k * step + has(0x100)) {
                            Some(s) => s as usize,
                            None => break,
                        },
                        false => fixed,
                    };
                    if at + size > b.len() {
                        break;
                    }
                    out.push((at, size));
                    at += size;
                }
            }
        }
    }
    out
}

struct Part {
    data: Arc<Vec<u8>>,
    list: Vec<(usize, usize)>,
    whole: bool,
}

struct Cursor {
    generation: u32,
    src: Arc<Source>,
    seek: Option<f64>,
    seg: usize,
    part: Option<Part>,
    sample: usize,
    skip: usize,
    dec: Option<(Box<dyn Decoder>, Init)>,
    ts: u64,
    bad: u32,
}

impl Cursor {
    fn new(generation: u32, src: Arc<Source>, at: f64) -> Cursor {
        Cursor { generation, src, seek: Some(at), seg: 0, part: None, sample: 0, skip: 0, dec: None, ts: 0, bad: 0 }
    }
}

enum Step {
    More,
    Wait(Option<Duration>),
    End,
    Fail(Fail),
}

const SOON: Step = Step::Wait(Some(Duration::from_millis(400)));

struct Deck {
    api: Arc<Api>,
    pool: Arc<Pool>,
    poke: Sender<Cmd>,
    s: Arc<Shared>,
    rx: Receiver<Cmd>,
    epoch: u32,
    shelf: Vec<Arc<Source>>,
    cur: Option<Cursor>,
    last: Option<(u32, Arc<Source>)>,
    next: Option<(u32, Arc<Track>, Option<Arc<Source>>)>,
    primed: Option<Arc<Source>>,
    out: Option<Arc<Stream>>,
    full: bool,
    rest_until: Option<Instant>,
}

impl Deck {
    fn run(mut self) {
        let mut idle = None;
        loop {
            let first = match idle {
                None => self.rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(d) => self.rx.recv_timeout(d),
            };
            match first {
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            while let Ok(cmd) = self.rx.try_recv() {
                self.handle(cmd);
            }
            idle = Some(Duration::ZERO);
            for _ in 0..8 {
                match self.step() {
                    Step::More => continue,
                    Step::Wait(d) => {
                        self.prepare_next();
                        idle = if self.cur.is_none() { None } else { d };
                    }
                    Step::End => self.advance(),
                    Step::Fail(e) => {
                        let failed = self.cur.take().map_or(0, |c| {
                            self.shelf.retain(|s| !Arc::ptr_eq(s, &c.src));
                            c.generation
                        });
                        if let Some(out) = &self.out {
                            out.eof.store(true, Release);
                            self.s.poke_output();
                        }
                        self.s.report(failed, e);
                        idle = None;
                    }
                }
                break;
            }
        }
    }

    fn source(&mut self, track: &Arc<Track>) -> Arc<Source> {
        if let Some(i) = self.shelf.iter().position(|s| s.track.id == track.id) {
            let old = self.shelf.remove(i);
            if old.st.lock().unwrap().err.is_none() {
                self.shelf.push(old.clone());
                return old;
            }
        }
        let made = Arc::new(Source {
            track: track.clone(),
            api: self.api.clone(),
            pool: self.pool.clone(),
            poke: self.poke.clone(),
            alive: AtomicBool::new(true),
            urgent: AtomicBool::new(false),
            focus: AtomicUsize::new(0),
            depth: AtomicUsize::new(1),
            renewing: Mutex::new(()),
            st: Default::default(),
        });
        self.shelf.push(made.clone());
        made
    }

    fn settle(&mut self) {
        let used: Vec<*const Source> = [
            self.cur.as_ref().map(|c| &c.src),
            self.last.as_ref().map(|l| &l.1),
            self.next.as_ref().and_then(|n| n.2.as_ref()),
            self.primed.as_ref(),
        ]
        .into_iter()
        .flatten()
        .map(Arc::as_ptr)
        .collect();
        let mut spare = self.shelf.len().saturating_sub(KEPT);
        self.shelf.retain(|s| {
            if used.contains(&Arc::as_ptr(s)) {
                return true;
            }
            s.rest();
            let drop = spare > 0;
            spare = spare.saturating_sub(1);
            !drop
        });
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Load { generation, track, at, epoch } => {
                self.epoch = epoch;
                self.cut();
                let ready = self.next.take().filter(|n| n.0 == generation).and_then(|n| n.2);
                let src = ready.unwrap_or_else(|| self.source(&track));
                src.open(at, DEPTH, true);
                self.cur = Some(Cursor::new(generation, src, at));
                self.last = None;
                self.primed = None;
                self.settle();
            }
            Cmd::Next(n) => {
                let same = |a: &(u32, Arc<Track>, _), b: &(u32, Arc<Track>)| a.0 == b.0 && a.1.id == b.1.id;
                match (&self.next, n) {
                    (Some(a), Some(b)) if same(a, &b) => return,
                    (_, n) => self.next = n.map(|(g, t)| (g, t, None)),
                }
                self.rest_until = None;
                self.settle();
            }
            Cmd::Prime(track) => {
                let src = self.source(&track);
                let busy = self.cur.as_ref().is_some_and(|c| Arc::ptr_eq(&c.src, &src));
                if !busy {
                    src.open(0.0, 1, true);
                    self.primed = Some(src);
                }
                self.settle();
            }
            Cmd::Seek { at, epoch } => {
                self.epoch = epoch;
                let audible = self.s.generation.load(Acquire);
                let cur = self.cur.take().map(|c| (c.generation, c.src));
                let back = match (cur, self.last.take()) {
                    (Some(ahead), Some(last)) if last.0 == audible && ahead.0 != audible => {
                        self.next = Some((ahead.0, ahead.1.track.clone(), Some(ahead.1)));
                        Some(last)
                    }
                    (cur, last) => cur.or(last),
                };
                self.cut();
                if let Some((generation, src)) = back {
                    src.open(at, DEPTH, true);
                    self.cur = Some(Cursor::new(generation, src, at));
                }
                self.settle();
            }
            Cmd::Poke => {}
        }
    }

    fn cut(&mut self) {
        self.out = None;
        self.full = false;
        let empty = Stream { epoch: self.epoch, ring: Ring::new(1), marks: Default::default(), eof: AtomicBool::new(false) };
        *self.s.stream.lock().unwrap() = Some(Arc::new(empty));
        self.s.poke_output();
    }

    fn prepare_next(&mut self) {
        let ready = self.cur.as_ref().is_some_and(|c| c.seek.is_none() && c.src.ahead(c.seg));
        if !ready || self.rest_until.is_some_and(|t| t > Instant::now()) {
            return;
        }
        let Some((generation, track, slot)) = self.next.take() else { return };
        let src = match slot {
            Some(src) => src,
            None => {
                let src = self.source(&track);
                if !self.cur.as_ref().is_some_and(|c| Arc::ptr_eq(&c.src, &src)) {
                    src.open(0.0, 1, false);
                }
                src
            }
        };
        let err = src.st.lock().unwrap().err;
        self.next = Some((generation, track, Some(src)));
        match err {
            None => {}
            Some(Fail::Offline | Fail::Limited | Fail::Auth) => {
                self.next.as_mut().unwrap().2 = None;
                self.rest_until = Some(Instant::now() + Duration::from_secs(5));
            }
            Some(e) => {
                self.next = None;
                self.s.report(generation, e);
            }
        }
    }

    fn advance(&mut self) {
        self.last = self.cur.take().map(|c| (c.generation, c.src));
        match self.next.take() {
            Some((generation, track, src)) => {
                let src = src.unwrap_or_else(|| self.source(&track));
                src.open(0.0, DEPTH, true);
                self.cur = Some(Cursor::new(generation, src, 0.0));
            }
            None => {
                if let Some(out) = &self.out {
                    out.eof.store(true, Release);
                    self.s.poke_output();
                }
            }
        }
        self.settle();
    }

    fn step(&mut self) -> Step {
        let Some(cur) = &mut self.cur else { return Step::Wait(None) };
        if let Some(out) = &self.out {
            let free = out.ring.free();
            self.full = free < if self.full { RING / 2 } else { FRAME * 2 };
            if self.full {
                return Step::Wait(self.s.want.load(Relaxed).then_some(Duration::from_millis(600)));
            }
        }
        if let Some(at) = cur.seek {
            let (init, first) = {
                let st = cur.src.st.lock().unwrap();
                match (&st.init, st.err) {
                    (Some(i), _) => {
                        let media = at + i.prime as f64 / i.rate as f64;
                        let seg = index_at(&st.segs, media);
                        let offset = ((media - st.segs[seg].start) * i.rate as f64).max(0.0) as usize;
                        (i.clone(), (seg, offset))
                    }
                    (None, Some(e)) => return Step::Fail(e),
                    _ => return SOON,
                }
            };
            let mut params = CodecParameters::new();
            params
                .for_codec(CODEC_TYPE_AAC)
                .with_sample_rate(init.rate)
                .with_channels(if init.channels == 1 { Channels::FRONT_LEFT } else { Channels::FRONT_LEFT | Channels::FRONT_RIGHT })
                .with_extra_data(init.config.clone().into_boxed_slice());
            let dec = match symphonia_codec_aac::AacDecoder::try_new(&params, &DecoderOptions::default()) {
                Ok(d) => d,
                Err(_) => return Step::Fail(Fail::Bad),
            };
            cur.seg = first.0;
            cur.sample = (first.1 / FRAME).saturating_sub(1);
            cur.skip = first.1 - cur.sample * FRAME;
            let rate = init.rate;
            cur.dec = Some((Box::new(dec), init));
            cur.seek = None;
            cur.part = None;

            let mut m = Mark { at: 0, generation: cur.generation, base: at, rate };
            match &self.out {
                Some(out) => {
                    m.at = out.ring.head.load(Relaxed);
                    out.marks.lock().unwrap().push_back(m);
                }
                None => {
                    let out = Arc::new(Stream {
                        epoch: self.epoch,
                        ring: Ring::new(RING),
                        marks: Mutex::new([m].into()),
                        eof: AtomicBool::new(false),
                    });
                    *self.s.stream.lock().unwrap() = Some(out.clone());
                    self.out = Some(out);
                }
            }
        }
        let Some((dec, init)) = &mut cur.dec else { return SOON };
        let Some(out) = &self.out else { return SOON };

        let sample = match &cur.part {
            Some(p) => p.list.get(cur.sample).copied(),
            None => None,
        };
        let Some((at, len)) = sample else {
            if cur.part.as_ref().is_some_and(|p| p.whole) {
                cur.part = None;
                cur.sample = 0;
                cur.seg += 1;
            }
            if cur.part.is_none() {
                cur.src.want(cur.seg);
            }
            let have = cur.part.as_ref().map_or(0, |p| p.data.len());
            let mut st = cur.src.st.lock().unwrap();
            if cur.seg >= st.segs.len() {
                return Step::End;
            }
            let (data, whole) = match st.data.get(&cur.seg) {
                Some(Data::Ready(d)) => (d.clone(), true),
                Some(Data::Coming(Some(d))) if d.len() > have => (d.clone(), false),
                Some(Data::Lost(e)) => {
                    let e = *e;
                    st.data.remove(&cur.seg);
                    return Step::Fail(e);
                }
                _ => return SOON,
            };
            drop(st);
            let list = samples(&data);
            if whole && list.len() <= cur.sample {
                cur.sample = 0;
                cur.skip = 0;
                cur.part = None;
                cur.seg += 1;
                return Step::More;
            }
            cur.part = Some(Part { data, list, whole });
            return Step::More;
        };
        cur.sample += 1;
        cur.ts += FRAME as u64;
        let part = cur.part.as_ref().unwrap();
        let packet = Packet::new_from_slice(0, cur.ts, FRAME as u64, &part.data[at..at + len]);
        let silent = match dec.decode(&packet) {
            Ok(AudioBufferRef::F32(buf)) => {
                let frames = buf.frames();
                let skip = cur.skip.min(frames);
                cur.skip -= skip;
                let l = &buf.chan(0)[skip..];
                let r = if init.channels > 1 { &buf.chan(1)[skip..] } else { l };
                out.ring.push(l.iter().zip(r).map(|(l, r)| [*l, *r]));
                0
            }
            Ok(_) => return Step::Fail(Fail::Bad),
            Err(_) => {
                cur.bad += 1;
                if cur.bad > 40 {
                    return Step::Fail(Fail::Bad);
                }
                let skip = cur.skip.min(FRAME);
                cur.skip -= skip;
                FRAME - skip
            }
        };
        if silent > 0 {
            out.ring.push(std::iter::repeat_n([0.0; 2], silent));
        }
        if out.ring.len() < FRAME * 3 {
            self.s.poke_output();
        }
        Step::More
    }
}

struct Device {
    client: IAudioClient,
    render: IAudioRenderClient,
    event: HANDLE,
    size: u32,
    rate: u32,
    running: bool,
}

impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
            let _ = CloseHandle(self.event);
        }
    }
}

#[implement(IMMNotificationClient)]
struct Watch(Arc<Shared>);

impl IMMNotificationClient_Impl for Watch_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> windows::core::Result<()> {
        if flow == eRender && role == eConsole {
            self.0.moved.store(true, Release);
            self.0.poke_output();
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

unsafe fn open_device(all: &IMMDeviceEnumerator, rate: u32) -> windows::core::Result<Device> {
    unsafe {
        let client: IAudioClient = all.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        if let Ok(second) = client.cast::<IAudioClient2>() {
            let kind = AudioClientProperties {
                cbSize: size_of::<AudioClientProperties>() as u32,
                eCategory: AudioCategory_Media,
                ..Default::default()
            };
            let _ = second.SetClientProperties(&kind);
        }
        let format = WAVEFORMATEX {
            wFormatTag: 3,
            nChannels: 2,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 400_000, 0, &format, None)?;
        let render = client.GetService()?;
        let size = client.GetBufferSize()?;
        let event = CreateEventW(None, false, false, None)?;
        let device = Device { client, render, event, size, rate, running: false };
        device.client.SetEventHandle(event)?;
        Ok(device)
    }
}

struct Voice {
    gain: f32,
    level: f32,
    quiet: u32,
    farewell: VecDeque<[f32; 2]>,
}

fn output(s: Arc<Shared>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let mut task = 0;
        let _ = AvSetMmThreadCharacteristicsW(w!("Audio"), &mut task);
        let Ok(all) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return };
        let watch: IMMNotificationClient = Watch(s.clone()).into();
        let _ = all.RegisterEndpointNotificationCallback(&watch);
        let mut device = open_device(&all, 44100).ok();
        let mut stream: Option<Arc<Stream>> = None;
        let mut mark = Mark { at: 0, generation: 0, base: 0.0, rate: 44100 };
        let mut refused = 0;
        let mut voice = Voice { gain: 0.0, level: 0.0, quiet: 0, farewell: VecDeque::new() };
        loop {
            if let Some(new) = s.stream.lock().unwrap().take() {
                if let Some(old) = &stream
                    && voice.gain > 0.01
                    && device.as_ref().is_some_and(|d| d.running)
                {
                    let from = old.ring.tail.load(Relaxed);
                    let n = old.ring.len().min(FADE);
                    voice.farewell = (0..n)
                        .map(|i| {
                            let k = voice.gain * (1.0 - i as f32 / n as f32);
                            old.ring.read(from + i).map(|x| x * k)
                        })
                        .collect();
                }
                stream = Some(new);
                voice.gain = 0.0;
                voice.quiet = 0;
            }
            if s.moved.swap(false, AcqRel) {
                device = None;
            }
            let want = s.want.load(Relaxed);
            let live = stream.as_ref().is_some_and(|x| x.ring.len() > 0 || !x.marks.lock().unwrap().is_empty());
            if voice.farewell.is_empty() && (stream.is_none() || !want && (voice.gain < 0.001 || !live)) {
                if let Some(d) = &mut device
                    && std::mem::take(&mut d.running)
                {
                    let _ = d.client.Stop();
                    s.level.store(0, Relaxed);
                }
                WaitForSingleObject(s.event, INFINITE);
                continue;
            }
            let Some(st) = stream.clone() else {
                voice.farewell.clear();
                continue;
            };
            let current = st.epoch == s.epoch.load(Acquire);
            let tail = st.ring.tail.load(Relaxed);
            let following = {
                let mut marks = st.marks.lock().unwrap();
                while let Some(m) = marks.front().copied().filter(|m| m.at <= tail) {
                    marks.pop_front();
                    mark = m;
                    if current {
                        s.pos.store(m.base.to_bits(), Release);
                        if s.generation.swap(m.generation, AcqRel) != m.generation {
                            (s.wake)();
                        }
                    }
                }
                marks.front().map(|m| m.at)
            };
            if device.as_ref().is_none_or(|d| d.rate != mark.rate) {
                voice.farewell.clear();
                drop(device.take());
                device = open_device(&all, mark.rate).ok();
                if device.is_none() {
                    refused += 1;
                    if refused == 4 {
                        refused = 0;
                        s.want.store(false, Relaxed);
                        s.report(mark.generation, Fail::Device);
                    }
                    WaitForSingleObject(s.event, 500);
                    continue;
                }
                refused = 0;
            }
            let d = device.as_mut().unwrap();
            match play(&s, d, &st, &mark, following, &mut voice, want, current) {
                Ok(true) => stream = None,
                Ok(false) => {
                    WaitForMultipleObjects(&[d.event, s.event], false, 200);
                }
                Err(_) => {
                    device = None;
                    WaitForSingleObject(s.event, 200);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn play(
    s: &Shared,
    d: &mut Device,
    st: &Stream,
    mark: &Mark,
    following: Option<usize>,
    voice: &mut Voice,
    want: bool,
    current: bool,
) -> windows::core::Result<bool> {
    unsafe {
        let queued = d.client.GetCurrentPadding()?;
        let room = d.size - queued;
        let mut over = false;
        if room > 0 {
            let p = d.render.GetBuffer(room)?;
            let buf = std::slice::from_raw_parts_mut(p.cast::<[f32; 2]>(), room as usize);
            let tail = st.ring.tail.load(Relaxed);
            let avail = st.ring.len().min(following.map_or(usize::MAX, |n| n - tail)).min(buf.len());
            let v = f32::from_bits(s.volume.load(Relaxed)).clamp(0.0, 1.0);
            let goal = if want { v * v } else { 0.0 };
            let k = 1.0 - (-1.0 / (0.012 * mark.rate as f32)).exp();
            let (mut gain, mut peak) = (voice.gain, 0f32);
            for (i, out) in buf[..avail].iter_mut().enumerate() {
                let [l, r] = st.ring.read(tail + i);
                gain += (goal - gain) * k;
                peak = peak.max(l.abs()).max(r.abs());
                *out = [l * gain, r * gain];
            }
            voice.gain = gain;
            buf[avail..].fill([0.0; 2]);
            let n = voice.farewell.len().min(buf.len());
            for (out, old) in buf.iter_mut().zip(voice.farewell.drain(..n)) {
                *out = [out[0] + old[0], out[1] + old[1]];
            }
            for out in &mut buf[..avail.max(n)] {
                *out = out.map(|x| x.clamp(-1.0, 1.0));
            }
            voice.quiet = if avail > 0 { 0 } else { voice.quiet }.saturating_add(room - avail as u32);
            st.ring.tail.store(tail + avail, Release);
            d.render.ReleaseBuffer(room, 0)?;
            voice.level += (peak - voice.level) * if peak > voice.level { 0.5 } else { 0.12 };
            s.level.store(voice.level.to_bits(), Relaxed);
            if avail > 0 {
                if current {
                    let written = (tail + avail).saturating_sub(mark.at) as f64;
                    let heard = (written - (queued as usize + avail) as f64).max(0.0);
                    s.pos.store((mark.base + heard / mark.rate as f64).to_bits(), Release);
                    s.set_phase(Phase::Playing);
                }
            } else if following.is_none() {
                if !st.eof.load(Acquire) {
                    if !want {
                        voice.gain = 0.0;
                    }
                    if current {
                        s.set_phase(Phase::Loading);
                    }
                } else if st.ring.len() == 0 && voice.quiet >= d.size {
                    voice.gain = 0.0;
                    over = true;
                    if current {
                        s.set_phase(Phase::Ended);
                    }
                }
            }
        }
        if !d.running {
            d.client.Start()?;
            d.running = true;
        }
        Ok(over)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_is_parsed_with_starts() {
        let text = "#EXTM3U\n#EXT-X-MAP:URI=\"https://a/init.mp4?x=1\"\n#EXTINF:10.0,\nhttps://a/0.m4s\n#EXTINF:9.5,\n1.m4s\n#EXT-X-ENDLIST";
        let (map, segs) = playlist(text, "https://b/c/list.m3u8?sig=1");
        assert_eq!(map.as_deref(), Some("https://a/init.mp4?x=1"));
        assert_eq!(segs.iter().map(|s| (s.url.as_str(), s.start)).collect::<Vec<_>>(), [("https://a/0.m4s", 0.0), ("https://b/c/1.m4s", 10.0)]);
    }

    #[test]
    fn malformed_mp4_never_panics() {
        for n in 0..64 {
            let junk: Vec<u8> = (0..n * 7).map(|i| (i * 37 + n) as u8).collect();
            let _ = (init(&junk), samples(&junk), decoder_config(&junk));
        }
    }

    #[test]
    fn ring_keeps_order_across_the_wrap() {
        let ring = Ring::new(4);
        ring.push([[1.0, 1.0], [2.0, 2.0], [3.0, 3.0]].into_iter());
        ring.tail.store(3, Release);
        ring.push([[4.0, 4.0], [5.0, 5.0]].into_iter());
        assert_eq!((ring.len(), ring.free()), (2, 2));
        assert_eq!(f32::from_bits(ring.buf[0][0].load(Relaxed)), 5.0);
    }

    #[test]
    #[ignore]
    fn live_expired_links_are_renewed() {
        let api = Arc::new(Api::new(Default::default()));
        let list = api.tracks_page("/search/tracks?q=lofi&limit=20").unwrap().items;
        let track = list.into_iter().find(|t| !t.locked() && !t.preview && t.dur > 120_000).unwrap();
        let (poke, rx) = channel();
        let src = Arc::new(Source {
            track,
            api,
            pool: Pool::new(4),
            poke,
            alive: AtomicBool::new(true),
            urgent: AtomicBool::new(true),
            focus: AtomicUsize::new(0),
            depth: AtomicUsize::new(DEPTH),
            renewing: Mutex::new(()),
            st: Default::default(),
        });
        let ready = |n: std::ops::Range<usize>| {
            let begin = Instant::now();
            while begin.elapsed() < Duration::from_secs(15) {
                let _ = rx.recv_timeout(Duration::from_millis(50));
                let st = src.st.lock().unwrap();
                if n.clone().all(|i| matches!(st.data.get(&i), Some(Data::Ready(_)))) {
                    return begin.elapsed();
                }
            }
            panic!("no data");
        };
        src.open(0.0, DEPTH, true);
        println!("opened in {:?}", ready(0..DEPTH));
        {
            let mut st = src.st.lock().unwrap();
            st.data.clear();
            for s in &mut st.segs {
                s.url = s.url.replace("Signature=", "Signature=x");
            }
        }
        src.want(5);
        println!("renewed in {:?}", ready(5..5 + DEPTH));
        assert_eq!(src.st.lock().unwrap().version, 2);
    }

    #[test]
    #[ignore]
    fn live_track_reports_its_end() {
        let api = Arc::new(Api::new(Default::default()));
        let list = api.tracks_page("/search/tracks?q=lofi&limit=20").unwrap().items;
        let t = list.into_iter().find(|t| !t.locked() && !t.preview && t.dur > 60_000).unwrap();
        let mut p = Player::new(api, 0.0, Arc::new(|| {}));
        let end = t.dur as f64 / 1000.0;
        p.load(1, t, end - 3.0, true, false);
        let begin = Instant::now();
        while p.phase() != Phase::Ended && begin.elapsed() < Duration::from_secs(12) {
            std::thread::sleep(Duration::from_millis(20));
        }
        println!("ended after {:?} at {:.2} of {end:.2}", begin.elapsed(), p.position());
        assert!(p.phase() == Phase::Ended && p.take_errors().is_empty());
    }

    #[test]
    #[ignore]
    fn live_stream_decodes() {
        let api = Api::new(Default::default());
        let list = api.tracks_page("/search/tracks?q=techno%20set&limit=20").unwrap().items;
        let (track, url) = list.iter().find_map(|t| Some((t, api.stream_url(t).ok()?.0))).unwrap();
        let (map, segs) = playlist(&String::from_utf8_lossy(&fetch(&url).unwrap()), &url);
        let init = init(&fetch(&map.unwrap()).unwrap()).unwrap();
        println!("{} | {init:?} | {} segments", track.title, segs.len());
        let mut p = CodecParameters::new();
        p.for_codec(CODEC_TYPE_AAC).with_sample_rate(init.rate).with_channels(Channels::FRONT_LEFT | Channels::FRONT_RIGHT);
        p.with_extra_data(init.config.clone().into_boxed_slice());
        let mut dec = symphonia_codec_aac::AacDecoder::try_new(&p, &DecoderOptions::default()).unwrap();
        let data = fetch(&segs[3].url).unwrap();
        let list = samples(&data);
        let (begin, mut frames, mut peak) = (Instant::now(), 0, 0f32);
        for (at, len) in &list {
            if let Ok(AudioBufferRef::F32(b)) = dec.decode(&Packet::new_from_slice(0, 0, 1024, &data[*at..at + len])) {
                frames += b.frames();
                peak = b.chan(0).iter().fold(peak, |p, x| p.max(x.abs()));
            }
        }
        let secs = frames as f64 / init.rate as f64;
        println!("{} samples, {secs:.2} s of audio in {:?}, peak {peak:.2}", list.len(), begin.elapsed());
        assert!((secs - 10.0).abs() < 0.2 && peak > 0.05);
    }

    #[test]
    #[ignore]
    fn live_latency() {
        let api = Arc::new(Api::new(Default::default()));
        let list: Vec<_> = api.tracks_page("/search/tracks?q=techno%20track&limit=50").unwrap().items.into_iter()
            .filter(|t| !t.locked() && !t.preview && (180_000..900_000).contains(&t.dur)).collect();
        assert!(list.len() >= 14, "{}", list.len());
        let mut p = Player::new(api, 0.0, Arc::new(|| {}));
        let wait = |p: &Player, generation: u32, at: f64| {
            let begin = Instant::now();
            while !(p.phase() == Phase::Playing && p.generation() == generation && p.position() > at + 0.0005 && p.position() < at + 1.5) {
                assert!(begin.elapsed() < Duration::from_secs(20), "stuck {:?} {} {}", p.phase(), p.generation(), p.position());
                std::thread::sleep(Duration::from_micros(300));
            }
            begin.elapsed().as_secs_f64() * 1000.0
        };
        let show = |name: &str, mut v: Vec<f64>| {
            v.sort_by(f64::total_cmp);
            println!("{name:<34} медиана {:>6.0} мс   худший {:>6.0} мс   ({})", v[v.len() / 2], v[v.len() - 1], v.iter().map(|x| format!("{x:.0}")).collect::<Vec<_>>().join(" "));
        };
        std::thread::sleep(Duration::from_millis(1500));
        let mut generation = 1;
        p.load(generation, list[0].clone(), 0.0, true, false);
        show("первый запуск", vec![wait(&p, generation, 0.0)]);
        let mut v = Vec::new();
        for t in &list[1..7] {
            std::thread::sleep(Duration::from_millis(700));
            generation += 1;
            p.load(generation, t.clone(), 0.0, true, false);
            v.push(wait(&p, generation, 0.0));
        }
        show("другой трек", v);
        let (mut far, mut near) = (Vec::new(), Vec::new());
        for at in [120.0, 60.0, 150.0, 90.0] {
            std::thread::sleep(Duration::from_millis(500));
            p.seek(at);
            far.push(wait(&p, generation, at));
            std::thread::sleep(Duration::from_millis(1200));
            p.seek(at + 4.0);
            near.push(wait(&p, generation, at + 4.0));
        }
        show("перемотка в новое место", far);
        show("перемотка рядом", near);
        let mut v = Vec::new();
        for t in &list[12..14] {
            std::thread::sleep(Duration::from_millis(700));
            p.prime(t, false);
            std::thread::sleep(Duration::from_millis(180));
            generation += 1;
            p.load(generation, t.clone(), 0.0, true, false);
            v.push(wait(&p, generation, 0.0));
        }
        show("двойной щелчок (второй нажим)", v);
        let mut v = Vec::new();
        for t in &list[7..12] {
            generation += 1;
            p.next(Some((generation, t.clone())));
            std::thread::sleep(Duration::from_millis(4000));
            p.load(generation, t.clone(), 0.0, true, false);
            v.push(wait(&p, generation, 0.0));
        }
        show("кнопка «следующий» через 4 с", v);
    }

    #[test]
    #[ignore]
    fn live_player_survives_impatient_hands() {
        let api = Arc::new(Api::new(Default::default()));
        let list: Vec<_> = api.tracks_page("/search/tracks?q=house%20track&limit=50").unwrap().items.into_iter()
            .filter(|t| !t.locked() && !t.preview && (150_000..900_000).contains(&t.dur)).take(12).collect();
        let mut p = Player::new(api, 0.0, Arc::new(|| {}));
        let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64 | 1;
        println!("seed {seed}");
        let mut roll = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let mut generation = 0;
        for round in 0..4 {
            for _ in 0..60 {
                let t = &list[roll(12) as usize];
                match roll(10) {
                    0..=2 => {
                        generation += 1;
                        p.next(None);
                        p.load(generation, t.clone(), roll(100) as f64, true, false);
                    }
                    3..=5 => p.seek(roll(140) as f64),
                    6 => p.prime(t, false),
                    7 => {
                        generation += 1;
                        p.next(Some((generation, t.clone())));
                    }
                    8 => p.play(false),
                    _ => p.play(true),
                }
                std::thread::sleep(Duration::from_millis(roll(60)));
            }
            generation += 1;
            p.load(generation, list[round].clone(), 30.0, true, false);
            let begin = Instant::now();
            while !(p.phase() == Phase::Playing && p.generation() == generation && p.position() > 32.0) {
                assert!(begin.elapsed() < Duration::from_secs(12), "round {round}: stuck {:?} at {} gen {} of {generation}", p.phase(), p.position(), p.generation());
                std::thread::sleep(Duration::from_millis(5));
            }
            println!("round {round}: 2 s of music after {:?}, errors {:?}", begin.elapsed(), p.take_errors());
            assert!(p.position() < 33.0);
        }
    }
}
