use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Networking::WinHttp::*;
use windows::core::{HSTRING, PCWSTR, w};

struct Handle(*mut c_void);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

struct Session {
    root: Handle,
    hosts: Mutex<HashMap<String, &'static Handle>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Broken {
    Offline,
    Stopped,
}

pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    pub retry_after: u32,
}

#[derive(Clone, Copy)]
pub struct Limits {
    pub body: usize,
    pub silence_ms: i32,
}

pub const TEXT: Limits = Limits { body: 24 << 20, silence_ms: 20_000 };
pub const COVER: Limits = Limits { body: 8 << 20, silence_ms: 15_000 };
pub const MEDIA: Limits = Limits { body: 32 << 20, silence_ms: 8_000 };

struct Ask<'a> {
    method: &'a str,
    url: &'a str,
    auth: Option<&'a str>,
    body: Option<&'a str>,
    limits: Limits,
    follow: bool,
}

fn session() -> &'static Session {
    static S: OnceLock<Session> = OnceLock::new();
    S.get_or_init(|| unsafe {
        let agent = HSTRING::from(concat!("Onyx/", env!("CARGO_PKG_VERSION"), " (Windows)"));
        let root = WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
        let set = |opt: u32, v: u32| {
            let _ = WinHttpSetOption(Some(root), opt, Some(&v.to_le_bytes()));
        };
        set(WINHTTP_OPTION_DECOMPRESSION, WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE);
        set(WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL, WINHTTP_PROTOCOL_FLAG_HTTP2);
        let _ = WinHttpSetTimeouts(root, 8000, 8000, 15000, 20000);
        Session { root: Handle(root), hosts: Default::default() }
    })
}

fn connect(host: &str) -> *mut c_void {
    let s = session();
    let mut hosts = s.hosts.lock().unwrap();
    if let Some(h) = hosts.get(host) {
        return h.0;
    }
    let h = unsafe { WinHttpConnect(s.root.0, &HSTRING::from(host), 443, 0) };
    if h.is_null() {
        return h;
    }
    hosts.insert(host.to_owned(), Box::leak(Box::new(Handle(h))));
    h
}

pub fn get(url: &str, limits: Limits) -> Result<Reply, Broken> {
    stream(url, limits, &mut |_| true)
}

pub fn stream(url: &str, limits: Limits, sink: &mut dyn FnMut(&[u8]) -> bool) -> Result<Reply, Broken> {
    ask(&Ask { method: "GET", url, auth: None, body: None, limits, follow: true }, sink).map(|r| r.0)
}

pub fn send(method: &str, url: &str, auth: Option<&str>, body: Option<&str>) -> Result<Reply, Broken> {
    ask(&Ask { method, url, auth, body, limits: TEXT, follow: auth.is_none() }, &mut |_| true).map(|r| r.0)
}

pub fn target(url: &str) -> Result<Option<String>, Broken> {
    ask(&Ask { method: "GET", url, auth: None, body: None, limits: TEXT, follow: false }, &mut |_| true).map(|r| r.1)
}

pub fn warm(url: &str) {
    let _ = ask(&Ask { method: "HEAD", url, auth: None, body: None, limits: TEXT, follow: false }, &mut |_| true);
}

fn ask(a: &Ask, sink: &mut dyn FnMut(&[u8]) -> bool) -> Result<(Reply, Option<String>), Broken> {
    let rest = a.url.strip_prefix("https://").ok_or(Broken::Offline)?;
    let (host, path) = match rest.find(['/', '?']) {
        Some(i) if rest.as_bytes()[i] == b'/' => (&rest[..i], rest[i..].to_owned()),
        Some(i) => (&rest[..i], format!("/{}", &rest[i..])),
        None => (rest, "/".to_owned()),
    };
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
        return Err(Broken::Offline);
    }
    let conn = connect(host);
    if conn.is_null() {
        return Err(Broken::Offline);
    }
    let off = |_| Broken::Offline;
    unsafe {
        let req = WinHttpOpenRequest(
            conn,
            &HSTRING::from(a.method),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE | WINHTTP_FLAG_ESCAPE_DISABLE,
        );
        if req.is_null() {
            return Err(Broken::Offline);
        }
        let req = Handle(req);
        let mut disable = WINHTTP_DISABLE_COOKIES;
        if !a.follow {
            disable |= WINHTTP_DISABLE_REDIRECTS;
        }
        WinHttpSetOption(Some(req.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&disable.to_le_bytes())).map_err(off)?;
        let _ = WinHttpSetTimeouts(req.0, 8000, 8000, 15_000, a.limits.silence_ms);

        let mut head = String::from("Accept: */*\r\n");
        if let Some(token) = a.auth {
            head += &format!("Authorization: {token}\r\n");
        }
        if a.body.is_some() {
            head += "Content-Type: application/json\r\n";
        }
        let head: Vec<u16> = head.encode_utf16().collect();
        let data = a.body.unwrap_or("").as_bytes();
        let ptr = (!data.is_empty()).then_some(data.as_ptr().cast());
        WinHttpSendRequest(req.0, Some(&head), ptr, data.len() as u32, data.len() as u32, 0).map_err(off)?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(off)?;

        let number = |what: u32| {
            let (mut v, mut len) = (0u32, 4u32);
            WinHttpQueryHeaders(
                req.0,
                what | WINHTTP_QUERY_FLAG_NUMBER,
                w!(""),
                Some((&raw mut v).cast()),
                &mut len,
                std::ptr::null_mut(),
            )
            .map(|_| v)
        };
        let status = number(WINHTTP_QUERY_STATUS_CODE).map_err(off)? as u16;
        let retry_after = number(WINHTTP_QUERY_RETRY_AFTER).unwrap_or(0);
        let mut place = None;
        if !a.follow && (300..400).contains(&status) {
            let mut wide = [0u16; 2048];
            let mut len = size_of_val(&wide) as u32;
            if WinHttpQueryHeaders(req.0, WINHTTP_QUERY_LOCATION, w!(""), Some(wide.as_mut_ptr().cast()), &mut len, std::ptr::null_mut()).is_ok() {
                place = Some(String::from_utf16_lossy(&wide[..len as usize / 2]));
            }
        }
        let expected = number(WINHTTP_QUERY_CONTENT_LENGTH).unwrap_or(16 * 1024) as usize;
        let mut out = vec![0u8; expected.clamp(4096, 2 << 20) + 1];
        let mut have = 0;
        loop {
            if have == out.len() {
                out.resize((have * 2).min(a.limits.body + 1), 0);
            }
            let part = (out.len() - have).min(64 * 1024) as u32;
            let mut got = 0u32;
            WinHttpReadData(req.0, out.as_mut_ptr().add(have).cast(), part, &mut got).map_err(off)?;
            if got == 0 {
                break;
            }
            have += got as usize;
            if have > a.limits.body {
                return Err(Broken::Offline);
            }
            if (200..300).contains(&status) && !sink(&out[..have]) {
                return Err(Broken::Stopped);
            }
        }
        out.truncate(have);
        Ok((Reply { status, body: out, retry_after }, place))
    }
}

pub fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_https_hosts_are_contacted() {
        for bad in ["http://soundcloud.com/", "https://", "https://a@b.com/", "https://b.com:8080/", "file:///c:/x"] {
            assert_eq!(get(bad, TEXT).err(), Some(Broken::Offline), "{bad}");
        }
    }

    #[test]
    fn values_are_percent_encoded() {
        assert_eq!(enc("a b&я"), "a%20b%26%D1%8F");
    }
}
