use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::net::{self, Broken, enc};
use crate::store::{self, Session};

const BASE: &str = "https://api-v2.soundcloud.com";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fail {
    Offline,
    Auth,
    Limited,
    Status(u16),
    Bad,
    Drm,
    NoBrowser,
    Device,
    Check,
}

impl Fail {
    pub fn text(self) -> String {
        match self {
            Fail::Offline => "Нет связи с SoundCloud".into(),
            Fail::Auth => "Нужно войти заново".into(),
            Fail::Limited => "SoundCloud просит подождать, слишком много запросов".into(),
            Fail::Status(404) => "Не найдено: удалено или скрыто автором".into(),
            Fail::Status(s) => format!("SoundCloud ответил ошибкой {s}"),
            Fail::Bad => "Не удалось прочитать ответ SoundCloud".into(),
            Fail::Drm => "SoundCloud не дал запустить этот трек".into(),
            Fail::NoBrowser => "Нужен Microsoft Edge WebView2, он входит в Windows 11".into(),
            Fail::Device => "Windows не нашла, куда выводить звук. Подключите наушники или колонки".into(),
            Fail::Check => "Страница SoundCloud закрыта, отметка не сохранилась".into(),
        }
    }
}

pub type Res<T> = Result<T, Fail>;

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct User {
    pub id: u64,
    pub name: String,
    pub avatar: Option<String>,
    #[serde(default)]
    pub followers: u64,
    #[serde(default)]
    pub tracks: u64,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub verified: bool,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Media {
    pub url: String,
    pub preset: String,
    pub protocol: String,
    pub quality: String,
    pub snipped: bool,
}

impl Media {
    fn plain(&self) -> bool {
        self.protocol == "hls" && self.preset.starts_with("aac")
    }
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Track {
    pub id: u64,
    pub title: String,
    pub user: User,
    pub art: Option<String>,
    pub dur: u64,
    pub plays: u64,
    pub likes: u64,
    pub url: String,
    pub wave: Option<String>,
    #[serde(default)]
    pub media: Vec<Media>,
    #[serde(default)]
    pub auth: String,
    #[serde(default)]
    pub preview: bool,
}

impl Track {
    pub fn cover(&self) -> Option<&str> {
        self.art.as_deref().or(self.user.avatar.as_deref())
    }
    pub fn locked(&self) -> bool {
        !self.media.is_empty() && !self.media.iter().any(Media::plain)
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum SetId {
    Num(u64),
    Urn(String),
}

#[derive(Clone, Debug)]
pub struct Set {
    pub id: SetId,
    pub title: String,
    pub user: User,
    pub art: Option<String>,
    pub count: u64,
    pub url: String,
    pub album: bool,
    pub dur: u64,
    pub tracks: Vec<Arc<Track>>,
}

#[derive(Clone, Debug)]
pub enum Card {
    Track(Arc<Track>),
    Set(Arc<Set>),
    User(Arc<User>),
}

#[derive(Clone, Debug)]
pub struct Post {
    pub card: Card,
    pub repost: bool,
}

#[derive(Clone, Debug)]
pub struct Shelf {
    pub title: String,
    pub cards: Vec<Card>,
}

pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<String>,
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k)?.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}
fn n(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(|x| x.as_u64().or_else(|| x.as_f64().map(|f| f as u64))).unwrap_or(0)
}
fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(Value::as_array).map_or(&[], |a| a.as_slice())
}

pub fn user(v: &Value) -> User {
    User {
        id: n(v, "id"),
        name: s(v, "username").unwrap_or_default(),
        avatar: s(v, "avatar_url").filter(|u| !u.contains("default_avatar")),
        followers: n(v, "followers_count"),
        tracks: n(v, "track_count"),
        city: s(v, "city").unwrap_or_default(),
        url: s(v, "permalink_url").unwrap_or_default(),
        verified: v.get("verified").and_then(Value::as_bool).unwrap_or(false),
    }
}

pub fn track(v: &Value) -> Option<Arc<Track>> {
    let title = s(v, "title")?;
    let media: Vec<Media> = v
        .get("media")
        .map(|m| list(m, "transcodings"))
        .unwrap_or(&[])
        .iter()
        .filter_map(|m| {
            let f = m.get("format")?;
            Some(Media {
                url: s(m, "url")?,
                preset: s(m, "preset").unwrap_or_default(),
                protocol: s(f, "protocol").unwrap_or_default(),
                quality: s(m, "quality").unwrap_or_default(),
                snipped: m.get("snipped").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect();
    let preview = s(v, "policy").as_deref() == Some("SNIP") || !media.is_empty() && media.iter().all(|m| m.snipped);
    Some(Arc::new(Track {
        id: n(v, "id"),
        title,
        user: v.get("user").map(user).unwrap_or_default(),
        art: s(v, "artwork_url"),
        dur: n(v, "duration"),
        plays: n(v, "playback_count"),
        likes: n(v, "likes_count"),
        url: s(v, "permalink_url").unwrap_or_default(),
        wave: s(v, "waveform_url"),
        media,
        auth: s(v, "track_authorization").unwrap_or_default(),
        preview,
    }))
}

pub fn set(v: &Value) -> Option<Arc<Set>> {
    let id = match v.get("id")? {
        Value::Number(x) => SetId::Num(x.as_u64()?),
        Value::String(x) => SetId::Urn(x.clone()),
        _ => return None,
    };
    let raw = list(v, "tracks");
    let tracks: Vec<_> = raw.iter().filter_map(track).collect();
    let art = s(v, "artwork_url")
        .or_else(|| s(v, "calculated_artwork_url"))
        .or_else(|| tracks.first().and_then(|t| t.cover().map(str::to_owned)));
    Some(Arc::new(Set {
        id,
        title: s(v, "short_title").or_else(|| s(v, "title"))?,
        user: v.get("user").map(user).unwrap_or_default(),
        art,
        count: n(v, "track_count").max(raw.len() as u64),
        url: s(v, "permalink_url").unwrap_or_default(),
        album: v.get("is_album").and_then(Value::as_bool).unwrap_or(false),
        dur: n(v, "duration"),
        tracks,
    }))
}

pub fn card(v: &Value) -> Option<Card> {
    match v.get("kind")?.as_str()? {
        "track" => track(v).map(Card::Track),
        "playlist" | "system-playlist" => set(v).map(Card::Set),
        "user" => Some(Card::User(Arc::new(user(v)))),
        _ => None,
    }
}

fn post(v: &Value) -> Option<Post> {
    let card = match (v.get("track"), v.get("playlist")) {
        (Some(t), _) => Card::Track(track(t)?),
        (_, Some(p)) => Card::Set(set(p)?),
        _ => return None,
    };
    Some(Post { card, repost: s(v, "type").is_some_and(|t| t.ends_with("repost")) })
}

fn page<T>(v: &Value, f: impl Fn(&Value) -> Option<T>) -> Page<T> {
    Page { items: list(v, "collection").iter().filter_map(f).collect(), next: s(v, "next_href") }
}

pub struct Api {
    pub session: RwLock<Session>,
    refreshed: Mutex<Option<Instant>>,
    pub lost: AtomicBool,
}

impl Api {
    pub fn new(session: Session) -> Api {
        Api { session: RwLock::new(session), refreshed: Mutex::new(None), lost: AtomicBool::new(false) }
    }

    pub fn me(&self) -> Option<User> {
        self.session.read().unwrap().me.clone()
    }
    fn me_id(&self) -> Res<u64> {
        self.me().map(|m| m.id).ok_or(Fail::Auth)
    }

    fn client_id(&self, stale: Option<&str>) -> Res<String> {
        let current = || Some(self.session.read().unwrap().client_id.clone()).filter(|c| !c.is_empty() && Some(c.as_str()) != stale);
        if let Some(c) = current() {
            return Ok(c);
        }
        let mut when = self.refreshed.lock().unwrap();
        if let Some(c) = current() {
            return Ok(c);
        }
        if let Some(old) = stale
            && when.is_some_and(|t| t.elapsed() < Duration::from_secs(120))
        {
            return Ok(old.to_owned());
        }
        let home = net::get("https://soundcloud.com/discover", net::TEXT).map_err(|_| Fail::Offline)?;
        let id = client_id_of(&String::from_utf8_lossy(&home.body)).ok_or(Fail::Bad)?;
        *when = Some(Instant::now());
        self.session.write().unwrap().client_id = id.clone();
        store::edit_session(|s| s.client_id = id.clone());
        Ok(id)
    }

    fn call(&self, method: &str, path: &str, body: Option<&str>) -> Res<Value> {
        let url = if path.starts_with("https://") { path.to_owned() } else { format!("{BASE}{path}") };
        if !url.starts_with("https://api-v2.soundcloud.com/") {
            return Err(Fail::Bad);
        }
        let token = self.session.read().unwrap().token.clone().map(|t| format!("OAuth {t}"));
        let mut stale: Option<String> = None;
        let mut bare = false;
        for attempt in 0..5u32 {
            let cid = self.client_id(stale.as_deref())?;
            let sep = if url.contains('?') { '&' } else { '?' };
            let reply = match net::send(method, &format!("{url}{sep}client_id={cid}"), token.as_deref().filter(|_| !bare), body) {
                Ok(r) => r,
                Err(Broken::Offline) if attempt < 2 && method == "GET" => {
                    std::thread::sleep(Duration::from_millis(300 << attempt));
                    continue;
                }
                Err(_) => return Err(Fail::Offline),
            };
            match reply.status {
                200..=299 if reply.body.is_empty() => return Ok(Value::Null),
                200..=299 => return serde_json::from_slice(&reply.body).or(if method == "GET" { Err(Fail::Bad) } else { Ok(Value::Null) }),
                401 | 403 if stale.is_none() => stale = Some(cid),
                401 => {
                    if token.is_some() && !bare {
                        self.lost.store(true, Relaxed);
                        if method == "GET" && !url.contains("soundcloud.com/me/") && !url.ends_with("/me") {
                            bare = true;
                            continue;
                        }
                    }
                    return Err(Fail::Auth);
                }
                429 if attempt >= 2 => return Err(Fail::Limited),
                429 | 500..=599 if attempt < 3 => {
                    let wait = (reply.retry_after as u64 * 1000).clamp(400u64 << attempt, 5000);
                    std::thread::sleep(Duration::from_millis(wait));
                }
                code => return Err(Fail::Status(code)),
            }
        }
        Err(Fail::Auth)
    }

    pub fn get(&self, path: &str) -> Res<Value> {
        self.call("GET", path, None)
    }

    pub fn load_me(&self) -> Res<User> {
        let me = user(&self.get("/me")?);
        if me.id == 0 {
            return Err(Fail::Bad);
        }
        self.session.write().unwrap().me = Some(me.clone());
        store::edit_session(|s| s.me = Some(me.clone()));
        Ok(me)
    }
    pub fn liked_ids(&self) -> Res<Vec<u64>> {
        self.ids("/me/track_likes/ids?limit=5000")
    }
    pub fn followed_ids(&self) -> Res<Vec<u64>> {
        self.ids("/me/followings/ids?limit=5000")
    }
    fn ids(&self, path: &str) -> Res<Vec<u64>> {
        let mut out = Vec::new();
        let mut next = Some(path.to_owned());
        for _ in 0..20 {
            let Some(path) = next.take() else { break };
            let v = self.get(&path)?;
            let part = list(&v, "collection");
            out.extend(part.iter().filter_map(Value::as_u64));
            next = s(&v, "next_href").filter(|_| !part.is_empty());
        }
        Ok(out)
    }
    pub fn unlike(&self, track: u64) -> Res<()> {
        self.call("DELETE", &format!("/users/{}/track_likes/{track}", self.me_id()?), None).map(|_| ())
    }
    pub fn unfollow(&self, who: u64) -> Res<()> {
        self.call("DELETE", &format!("/me/followings/{who}"), None).map(|_| ())
    }
    pub fn likes(&self) -> Res<Page<Arc<Track>>> {
        self.tracks_page(&format!("/users/{}/track_likes?limit=50", self.me_id()?))
    }
    pub fn history(&self) -> Res<Page<Arc<Track>>> {
        self.tracks_page("/me/play-history/tracks?limit=50")
    }
    pub fn feed(&self) -> Res<Page<Post>> {
        self.posts_page("/stream?limit=30")
    }
    pub fn library(&self) -> Res<Page<Arc<Set>>> {
        self.sets_page("/me/library/all?limit=50")
    }
    pub fn followings(&self) -> Res<Page<Arc<User>>> {
        self.users_page(&format!("/users/{}/followings?limit=50", self.me_id()?))
    }

    pub fn tracks_page(&self, path: &str) -> Res<Page<Arc<Track>>> {
        Ok(page(&self.get(path)?, |v| track(v.get("track").unwrap_or(v))))
    }
    pub fn sets_page(&self, path: &str) -> Res<Page<Arc<Set>>> {
        Ok(page(&self.get(path)?, |v| set(v.get("playlist").or_else(|| v.get("system_playlist")).unwrap_or(v))))
    }
    pub fn posts_page(&self, path: &str) -> Res<Page<Post>> {
        Ok(page(&self.get(path)?, post))
    }
    pub fn users_page(&self, path: &str) -> Res<Page<Arc<User>>> {
        Ok(page(&self.get(path)?, |v| Some(Arc::new(user(v))).filter(|u| u.id != 0)))
    }

    pub fn home(&self) -> Res<Vec<Shelf>> {
        let v = self.get("/mixed-selections?limit=16")?;
        Ok(list(&v, "collection")
            .iter()
            .filter_map(|v| {
                let cards: Vec<_> = list(v.get("items")?, "collection").iter().filter_map(card).collect();
                Some(Shelf { title: s(v, "title")?, cards }).filter(|x| !x.cards.is_empty())
            })
            .collect())
    }

    pub fn track(&self, id: u64) -> Res<Arc<Track>> {
        track(&self.get(&format!("/tracks/{id}"))?).ok_or(Fail::Bad)
    }
    pub fn related(&self, id: u64) -> Res<Vec<Arc<Track>>> {
        Ok(self.tracks_page(&format!("/tracks/{id}/related?limit=25"))?.items)
    }
    pub fn user(&self, id: u64) -> Res<User> {
        Ok(user(&self.get(&format!("/users/{id}"))?))
    }

    pub fn set(&self, id: &SetId) -> Res<Arc<Set>> {
        let v = match id {
            SetId::Num(x) => self.get(&format!("/playlists/{x}?representation=full"))?,
            SetId::Urn(x) => self.get(&format!("/system-playlists/{}", enc(x)))?,
        };
        let head = set(&v).ok_or(Fail::Bad)?;
        let order: Vec<u64> = list(&v, "tracks").iter().map(|t| n(t, "id")).collect();
        let mut known: std::collections::HashMap<u64, Arc<Track>> = head.tracks.iter().map(|t| (t.id, t.clone())).collect();
        let missing: Vec<u64> = order.iter().copied().filter(|id| !known.contains_key(id)).collect();
        let chunks: Vec<&[u64]> = missing.chunks(50).collect();
        let turn = AtomicUsize::new(0);
        let work = || {
            let mut got: Vec<Res<Value>> = Vec::new();
            while let Some(ids) = chunks.get(turn.fetch_add(1, Relaxed)) {
                let ids = ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
                got.push(self.get(&format!("/tracks?ids={ids}")));
            }
            got
        };
        let parts: Vec<Res<Value>> = std::thread::scope(|scope| {
            let helpers: Vec<_> = (1..chunks.len().min(4)).map(|_| scope.spawn(work)).collect();
            let mut all = work();
            for h in helpers {
                all.extend(h.join().unwrap_or_default());
            }
            all
        });
        let mut trouble = None;
        for part in parts {
            match part {
                Ok(v) => known.extend(v.as_array().into_iter().flatten().filter_map(track).map(|t| (t.id, t))),
                Err(e) => trouble = Some(e),
            }
        }
        if let Some(e) = trouble
            && known.is_empty()
        {
            return Err(e);
        }
        let tracks: Vec<_> = order.iter().filter_map(|id| known.get(id).cloned()).collect();
        let art = head.art.clone().or_else(|| tracks.first().and_then(|t| t.cover().map(str::to_owned)));
        Ok(Arc::new(Set { tracks, art, ..(*head).clone() }))
    }

    pub fn resolve(&self, link: &Link) -> Res<Card> {
        let url = match link {
            Link::Page(url) => url.clone(),
            Link::Short(url) => {
                let place = net::target(url).map_err(|_| Fail::Offline)?.ok_or(Fail::Status(404))?;
                match link_of(&place) {
                    Some(Link::Page(url)) => url,
                    _ => return Err(Fail::Status(404)),
                }
            }
        };
        card(&self.get(&format!("/resolve?url={}", enc(&url)))?).ok_or(Fail::Bad)
    }

    pub fn stream_url(&self, t: &Track) -> Res<(String, bool)> {
        match self.stream_of(t) {
            Err(Fail::Status(_) | Fail::Bad | Fail::Drm | Fail::Auth) => {
                let fresh = self.track(t.id)?;
                self.stream_of(&fresh)
            }
            other => other,
        }
    }

    fn stream_of(&self, t: &Track) -> Res<(String, bool)> {
        if t.auth.is_empty() {
            return Err(Fail::Bad);
        }
        let mut plain: Vec<&Media> = t.media.iter().filter(|m| m.plain()).collect();
        plain.sort_by_key(|m| (m.snipped, m.quality != "hq", !m.preset.contains("160")));
        let last = plain.len().saturating_sub(1);
        for (i, m) in plain.iter().enumerate() {
            match self.get(&format!("{}?track_authorization={}", m.url, t.auth)) {
                Ok(v) => return s(&v, "url").map(|u| (u, m.snipped)).ok_or(Fail::Bad),
                Err(Fail::Status(_)) if i < last => continue,
                Err(e) => return Err(e),
            }
        }
        Err(if t.media.iter().any(|m| m.protocol.contains("encrypted")) { Fail::Drm } else { Fail::Status(404) })
    }

    pub fn waveform(&self, url: &str) -> Res<Vec<f32>> {
        let raw = net::get(url, net::TEXT).map_err(|_| Fail::Offline)?;
        if raw.status != 200 {
            return Err(Fail::Status(raw.status));
        }
        let v: Value = serde_json::from_slice(&raw.body).map_err(|_| Fail::Bad)?;
        let top = n(&v, "height").max(1) as f32;
        Ok(list(&v, "samples").iter().map(|x| x.as_f64().unwrap_or(0.0) as f32 / top).collect())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Page(String),
    Short(String),
}

pub fn link_of(text: &str) -> Option<Link> {
    let text = text.trim();
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")).unwrap_or(text);
    let (host, path) = rest.split_once('/')?;
    if path.is_empty() || path.contains(char::is_whitespace) {
        return None;
    }
    match host.to_ascii_lowercase().as_str() {
        "soundcloud.com" | "www.soundcloud.com" | "m.soundcloud.com" => {
            let clean = path.split(['?', '#']).next().unwrap_or(path).trim_end_matches('/');
            (!clean.is_empty()).then(|| Link::Page(format!("https://soundcloud.com/{clean}")))
        }
        "on.soundcloud.com" => Some(Link::Short(format!("https://on.soundcloud.com/{path}"))),
        _ => None,
    }
}

fn client_id_of(html: &str) -> Option<String> {
    let at = html.find(r#""hydratable":"apiClient""#)?;
    let rest = &html[at..];
    let rest = &rest[rest.find(r#""id":""#)? + 6..];
    let id = &rest[..rest.find('"')?];
    (id.len() >= 16 && id.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| id.to_owned())
}

pub fn art_url(url: &str, px: f32) -> String {
    let size = match px as u32 {
        0..=120 => "t120x120",
        121..=200 => "t200x200",
        201..=300 => "t300x300",
        _ => "t500x500",
    };
    url.replace("-large.", &format!("-{size}."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn client_id_comes_from_the_hydration_blob() {
        let html = r#"x[{"hydratable":"apiClient","data":{"id":"abcdefABCDEF0123456789","isExpiring":true}}]"#;
        assert_eq!(client_id_of(html).as_deref(), Some("abcdefABCDEF0123456789"));
        assert_eq!(client_id_of("<html>"), None);
    }

    #[test]
    fn stubs_are_not_tracks_and_wrapped_ones_are() {
        assert!(track(&json!({"id": 5, "kind": "track"})).is_none());
        let v = json!({"collection": [{"kind": "like", "track": {"id": 7, "title": "A", "user": {"id": 1, "username": "u"}}}, {"kind": "like"}], "next_href": null});
        let p = page(&v, |v| track(v.get("track").unwrap_or(v)));
        assert_eq!((p.items.len(), p.items[0].id, p.next), (1, 7, None));
    }

    #[test]
    fn system_playlists_have_text_ids() {
        let v = json!({"kind": "system-playlist", "id": "soundcloud:system-playlists:x", "title": "T", "tracks": [{"id": 1}, {"id": 2}]});
        let s = set(&v).unwrap();
        assert_eq!((s.id.clone(), s.count), (SetId::Urn("soundcloud:system-playlists:x".into()), 2));
    }

    #[test]
    fn links_are_recognised_in_every_form() {
        let page = |s: &str| Some(Link::Page(s.into()));
        assert_eq!(link_of("https://m.soundcloud.com/a/b?si=1#t=0"), page("https://soundcloud.com/a/b"));
        assert_eq!(link_of(" soundcloud.com/a/sets/c/ "), page("https://soundcloud.com/a/sets/c"));
        assert_eq!(link_of("https://soundcloud.com/a/b/s-AbC123"), page("https://soundcloud.com/a/b/s-AbC123"));
        assert_eq!(link_of("https://on.soundcloud.com/xYz"), Some(Link::Short("https://on.soundcloud.com/xYz".into())));
        for no in ["ac/dc live", "https://soundcloud.com/", "https://soundcloud.com.evil.org/a", "lofi"] {
            assert_eq!(link_of(no), None, "{no}");
        }
    }

    #[test]
    fn covers_scale_with_the_drawn_size() {
        assert_eq!(art_url("https://i1.sndcdn.com/a-large.jpg", 180.0), "https://i1.sndcdn.com/a-t200x200.jpg");
    }
}
