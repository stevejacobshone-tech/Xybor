//! The few requests Xybor makes to the internet, each for something the
//! user asked for (lyrics, weather, wallpapers). No cookies and nothing in
//! Windows' web cache; what is kept, the callers keep in the data folder.

use windows::Foundation::Uri;
use windows::Storage::Streams::{DataReader, InputStreamOptions, UnicodeEncoding};
use windows::Web::Http::Filters::{HttpBaseProtocolFilter, HttpCacheReadBehavior, HttpCacheWriteBehavior, HttpCookieUsageBehavior};
use windows::Web::Http::{HttpClient, HttpCompletionOption, HttpMethod, HttpRequestMessage, HttpResponseMessage, HttpStringContent};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{HSTRING, Result};

use crate::log;

const USER_AGENT: &str = "Xybor";
/// Larger answers are refused.
const MAX_BYTES: u32 = 40 * 1024 * 1024;

pub struct Net(HttpClient);

/// The answer to one API request.
pub struct Answer {
    pub status: i32,
    /// Seconds from `Retry-After`, when the server sent one.
    pub retry_after: Option<u64>,
    pub value: Option<serde_json::Value>,
}

impl Net {
    pub fn new() -> Result<Net> {
        let filter = HttpBaseProtocolFilter::new()?;
        filter.SetAllowUI(false)?;
        // Windows' own unpacking fails on the weather service's compressed
        // answers (0x80072F8F: decoding failed), so plain ones are asked for.
        filter.SetAutomaticDecompression(false)?;
        filter.SetCookieUsageBehavior(HttpCookieUsageBehavior::NoCookies)?;
        let cache = filter.CacheControl()?;
        cache.SetReadBehavior(HttpCacheReadBehavior::NoCache)?;
        cache.SetWriteBehavior(HttpCacheWriteBehavior::NoCache)?;
        let client = HttpClient::Create(&filter)?;
        client.DefaultRequestHeaders()?.UserAgent()?.TryParseAdd(&HSTRING::from(USER_AGENT))?;
        Ok(Net(client))
    }

    /// The answer, when the server gave one ("not found" and the like: `None`).
    fn get(&self, url: &str) -> Result<Option<HttpResponseMessage>> {
        let resp = self.0.GetAsync(&Uri::CreateUri(&HSTRING::from(url))?)?.join()?;
        Ok(resp.IsSuccessStatusCode()?.then_some(resp))
    }

    pub fn json(&self, url: &str) -> Result<Option<serde_json::Value>> {
        let Some(resp) = self.get(url)? else { return Ok(None) };
        let body = resp.Content()?.ReadAsStringAsync()?.join()?;
        Ok(serde_json::from_str(&body.to_string_lossy()).ok())
    }

    /// One API request (GET/POST/PUT) with an optional bearer token and body;
    /// returns the status, the `Retry-After` header in seconds when present,
    /// and the parsed JSON body when it is JSON.
    pub fn api(&self, method: &str, url: &str, bearer: Option<&str>, body: Option<(&str, &str)>) -> Result<Answer> {
        let req = HttpRequestMessage::new()?;
        let verb = match method {
            "POST" => HttpMethod::Post()?,
            "PUT" => HttpMethod::Put()?,
            "DELETE" => HttpMethod::Delete()?,
            "PATCH" => HttpMethod::Patch()?,
            _ => HttpMethod::Get()?,
        };
        req.SetMethod(&verb)?;
        req.SetRequestUri(&Uri::CreateUri(&HSTRING::from(url))?)?;
        if let Some(token) = bearer {
            req.Headers()?.Append(&HSTRING::from("Authorization"), &HSTRING::from(format!("Bearer {token}")))?;
        }
        if let Some((kind, text)) = body {
            let content = HttpStringContent::CreateFromStringWithEncodingAndMediaType(&HSTRING::from(text), UnicodeEncoding::Utf8, &HSTRING::from(kind))?;
            req.SetContent(&content)?;
        }
        let resp = self.0.SendRequestAsync(&req)?.join()?;
        let status = resp.StatusCode()?.0;
        let retry_after = resp
            .Headers()
            .ok()
            .and_then(|h| h.Lookup(&HSTRING::from("Retry-After")).ok())
            .and_then(|v| v.to_string_lossy().trim().parse::<u64>().ok());
        let text = resp.Content()?.ReadAsStringAsync()?.join()?;
        let text = text.to_string_lossy();
        let value = if text.trim().is_empty() { None } else { serde_json::from_str(&text).ok() };
        Ok(Answer { status, retry_after, value })
    }

    pub fn bytes(&self, url: &str) -> Result<Option<Vec<u8>>> {
        self.bytes_up_to(url, MAX_BYTES)
    }

    /// The answer's bytes, when there are at most `most` of them.
    pub fn bytes_up_to(&self, url: &str, most: u32) -> Result<Option<Vec<u8>>> {
        // Only the headers first: the body is read below, a piece at a time.
        let resp = self.0.GetWithOptionAsync(&Uri::CreateUri(&HSTRING::from(url))?, HttpCompletionOption::ResponseHeadersRead)?.join()?;
        if !resp.IsSuccessStatusCode()? {
            return Ok(None);
        }
        // Refused before reading, when the server says how long it is.
        let said = resp.Content()?.Headers()?.ContentLength().ok().and_then(|n| n.Value().ok());
        if said.is_some_and(|n| n > u64::from(most)) {
            return Ok(None);
        }
        let reader = DataReader::CreateDataReader(&resp.Content()?.ReadAsInputStreamAsync()?.join()?)?;
        reader.SetInputStreamOptions(InputStreamOptions::Partial)?;
        read_capped(
            || {
                let n = reader.LoadAsync(PIECE)?.join()?;
                let mut piece = vec![0u8; n as usize];
                reader.ReadBytes(&mut piece)?;
                Ok(piece)
            },
            most,
        )
    }
}

/// How much of an answer is read at a time.
const PIECE: u32 = 64 * 1024;

/// The pieces `next` gives until an empty one, or `None` as soon as they
/// come to more than `most` bytes (the rest is never read).
fn read_capped(mut next: impl FnMut() -> Result<Vec<u8>>, most: u32) -> Result<Option<Vec<u8>>> {
    let mut out = Vec::new();
    loop {
        let piece = next()?;
        if piece.is_empty() {
            return Ok(Some(out));
        }
        out.extend_from_slice(&piece);
        if out.len() > most as usize {
            return Ok(None);
        }
    }
}

/// Runs `job` on a thread of its own, ready for `Net`.
pub fn spawn(name: &str, job: impl FnOnce() + Send + 'static) {
    let spawned = std::thread::Builder::new().name(name.into()).spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        job();
    });
    if let Err(e) = spawned {
        log::debug(&format!("{name} thread failed: {e}"));
    }
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A styled local callback page shown in the browser after Google/Spotify
/// sign-in (with the HTTP response headers).
pub fn callback_response(ok: bool, title: &str, message: &str) -> String {
    fn esc(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    }
    let (badge, badge_class, accent) = if ok { ("\u{2713}", "", "#2be4ea") } else { ("!", " err", "#ff8a8a") };
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Xybor</title><style>\
:root{{color-scheme:dark}}*{{box-sizing:border-box}}html,body{{margin:0;min-height:100%}}body{{min-height:100vh;display:grid;place-items:center;padding:24px;font-family:\"Segoe UI Variable Display\",\"Segoe UI\",system-ui,sans-serif;color:#f4f5f7;background:radial-gradient(1200px 620px at 50% -12%,#1d2b3a 0%,#0e1015 52%,#07080a 100%)}}\
.card{{width:min(440px,100%);padding:34px 34px 30px;text-align:center;border-radius:26px;border:1px solid rgba(255,255,255,.12);background:linear-gradient(180deg,rgba(255,255,255,.09),rgba(255,255,255,.035));box-shadow:0 26px 80px rgba(0,0,0,.55),inset 0 1px 0 rgba(255,255,255,.08);backdrop-filter:blur(20px)}}\
.logo{{display:inline-flex;align-items:center;gap:10px;margin-bottom:24px;font-size:15px;font-weight:650;letter-spacing:.2px;color:#e8eaed}}.pill{{width:46px;height:18px;padding-right:6px;display:flex;align-items:center;justify-content:flex-end;border-radius:9px;background:#050608;border:1px solid rgba(255,255,255,.14)}}.dot{{width:6px;height:6px;border-radius:50%;background:#2be4ea;box-shadow:0 0 10px #2be4ea}}\
.badge{{width:58px;height:58px;margin:0 auto 18px;display:grid;place-items:center;border-radius:50%;font-size:26px;font-weight:700;background:rgba(43,228,234,.14);color:#2be4ea;border:1px solid rgba(43,228,234,.35)}}.badge.err{{background:rgba(255,110,110,.14);color:#ff8a8a;border-color:rgba(255,110,110,.35)}}\
h1{{margin:0 0 10px;font-size:24px;line-height:1.22;font-weight:650}}p{{margin:0;font-size:14px;line-height:1.55;color:#a9afbd}}.accent{{height:3px;width:42px;margin:20px auto 0;border-radius:2px;background:{accent}}}\
button{{margin-top:26px;padding:11px 24px;border:0;border-radius:999px;background:#2be4ea;color:#071014;font:inherit;font-size:13.5px;font-weight:650;cursor:pointer}}button:hover{{background:#67eef2}}.foot{{margin-top:16px;font-size:12px;color:#6f7685}}\
</style></head><body><main class=\"card\"><div class=\"logo\"><span class=\"pill\"><span class=\"dot\"></span></span>Xybor</div><div class=\"badge{badge_class}\">{badge}</div><h1>{}</h1><p>{}</p><div class=\"accent\"></div><button onclick=\"window.close()\">Close tab</button><div class=\"foot\">You can return to Xybor.</div></main></body></html>",
        esc(title),
        esc(message)
    );
    format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{}", html.len(), html)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_too_long_is_given_up_without_reading_the_rest() {
        let mut asked = 0;
        let got = read_capped(
            || {
                asked += 1;
                Ok(vec![7u8; 4])
            },
            10,
        );
        assert_eq!(got.unwrap(), None);
        assert_eq!(asked, 3, "stopped at the chunk that went over");
        let mut parts = vec![vec![1u8, 2], vec![3], vec![]].into_iter();
        assert_eq!(read_capped(|| Ok(parts.next().unwrap_or_default()), 3).unwrap(), Some(vec![1, 2, 3]), "exactly the most is fine");
    }

    #[test]
    fn query_values_are_percent_encoded() {
        assert_eq!(url_encode("AC/DC & Me ü"), "AC%2FDC%20%26%20Me%20%C3%BC");
        assert_eq!(url_encode("a-b_c.d~"), "a-b_c.d~");
    }
}
