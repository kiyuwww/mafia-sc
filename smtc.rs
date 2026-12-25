use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};

use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::*;
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::core::{HSTRING, Ref, Result, factory};

use crate::api::{Track, art_url};

#[derive(Clone, Copy, PartialEq)]
pub enum Key {
    Play,
    Pause,
    Next,
    Prev,
    Seek(f64),
}

enum News {
    Track(Arc<Track>),
    State { on: bool, at: f64, dur: f64 },
}

pub struct Media(Sender<News>);

impl Media {
    pub fn new(hwnd: HWND, on: impl Fn(Key) + Send + Sync + 'static) -> Result<Media> {
        let interop = factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        let c: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd)? };
        c.SetIsPlayEnabled(true)?;
        c.SetIsPauseEnabled(true)?;
        c.SetIsStopEnabled(true)?;
        c.SetIsNextEnabled(true)?;
        c.SetIsPreviousEnabled(true)?;
        let on = Arc::new(on);
        let press = on.clone();
        c.ButtonPressed(&TypedEventHandler::new(move |_, e: Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
            if let Some(e) = e.as_ref() {
                match e.Button()? {
                    SystemMediaTransportControlsButton::Play => press(Key::Play),
                    SystemMediaTransportControlsButton::Pause | SystemMediaTransportControlsButton::Stop => press(Key::Pause),
                    SystemMediaTransportControlsButton::Next => press(Key::Next),
                    SystemMediaTransportControlsButton::Previous => press(Key::Prev),
                    _ => {}
                }
            }
            Ok(())
        }))?;
        c.PlaybackPositionChangeRequested(&TypedEventHandler::new(move |_, e: Ref<PlaybackPositionChangeRequestedEventArgs>| {
            if let Some(e) = e.as_ref() {
                on(Key::Seek(e.RequestedPlaybackPosition()?.Duration as f64 / 1e7));
            }
            Ok(())
        }))?;
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("media".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                }
                while let Ok(first) = rx.recv() {
                    let (mut track, mut state) = (None, None);
                    for news in std::iter::once(first).chain(rx.try_iter()) {
                        match news {
                            News::Track(t) => track = Some(t),
                            News::State { on, at, dur } => state = Some((on, at, dur)),
                        }
                    }
                    if let Some(t) = track {
                        let _ = show(&c, &t);
                    }
                    if let Some((on, at, dur)) = state {
                        let _ = tell(&c, on, at, dur);
                    }
                }
            })
            .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        Ok(Media(tx))
    }

    pub fn show(&self, t: &Arc<Track>) {
        let _ = self.0.send(News::Track(t.clone()));
    }

    pub fn state(&self, on: bool, at: f64, dur: f64) {
        let _ = self.0.send(News::State { on, at, dur });
    }
}

fn show(c: &SystemMediaTransportControls, t: &Track) -> Result<()> {
    c.SetIsEnabled(true)?;
    let d = c.DisplayUpdater()?;
    d.SetType(MediaPlaybackType::Music)?;
    let m = d.MusicProperties()?;
    m.SetTitle(&HSTRING::from(&t.title))?;
    m.SetArtist(&HSTRING::from(&t.user.name))?;
    let art = t.cover().and_then(|url| {
        let uri = Uri::CreateUri(&HSTRING::from(art_url(url, 300.0))).ok()?;
        RandomAccessStreamReference::CreateFromUri(&uri).ok()
    });
    d.SetThumbnail(art.as_ref())?;
    d.Update()
}

fn tell(c: &SystemMediaTransportControls, on: bool, at: f64, dur: f64) -> Result<()> {
    c.SetPlaybackStatus(if on { MediaPlaybackStatus::Playing } else { MediaPlaybackStatus::Paused })?;
    let span = |secs: f64| TimeSpan { Duration: (secs.max(0.0) * 1e7) as i64 };
    let line = SystemMediaTransportControlsTimelineProperties::new()?;
    line.SetStartTime(span(0.0))?;
    line.SetMinSeekTime(span(0.0))?;
    line.SetEndTime(span(dur))?;
    line.SetMaxSeekTime(span(dur))?;
    line.SetPosition(span(at.min(dur)))?;
    c.UpdateTimelineProperties(&line)
}
