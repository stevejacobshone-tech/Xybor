//! Google Calendar sign-in (OAuth loopback) and read/write sync for the
//! Planner's calendar. Client credentials and the refresh token are sealed
//! with Windows DPAPI in `data\`.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, NaiveDate, Offset, SecondsFormat, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, w};

use super::dates::Day;
use super::ics::Event;
use super::words::{DAY_MIN, Repeat};
use crate::config::Rgba;
use crate::log;
use crate::net::{self, Net};

pub const COLOUR: Rgba = Rgba(0x42, 0x85, 0xF4, 0xFF);
const REDIRECT_HOST: &str = "127.0.0.1:51975";
const REDIRECT_URI: &str = "http://127.0.0.1:51975/callback";
const AUTH: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const API: &str = "https://www.googleapis.com/calendar/v3";
const USERINFO: &str = "https://www.googleapis.com/oauth2/v3/userinfo";
const SCOPES: &str = "https://www.googleapis.com/auth/calendar.events https://www.googleapis.com/auth/calendar.readonly https://www.googleapis.com/auth/userinfo.email";
const CLIENT_FILE: &str = "google_client.dat";
const TOKEN_FILE: &str = "google.json";
const SYNC_EVERY: Duration = Duration::from_secs(15 * 60);
const DAYS_BACK: i64 = 62;
/// Ten years ahead so recurring events keep showing when browsing far ahead.
const DAYS_ON: i64 = 3650;
/// Asked for a year at a time: Google expands no more than a couple of years
/// of one repeating event in a single reply.
const CHUNK_DAYS: i64 = 365;
const MAX_PAGES: usize = 10;
/// Sign-in credentials are written to `data\google_client.dat` (DPAPI-sealed)
/// by the installer; nothing secret is baked into the public source.

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Credentials {
    client_id: String,
    client_secret: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Saved {
    refresh_token: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Disconnected,
    Connecting,
    Connected,
}

#[derive(Clone, Debug)]
pub struct Ui {
    pub status: Status,
    pub email: String,
    pub message: String,
}

impl Default for Ui {
    fn default() -> Self {
        Self { status: Status::Disconnected, email: String::new(), message: String::new() }
    }
}

#[derive(Clone, Debug)]
pub struct GoogleEvent {
    pub id: String,
    /// The series id: different from `id` for an expanded repeating event, so
    /// deleting it removes every occurrence.
    pub series_id: String,
    pub event: Event,
    /// Google's own special events (birthdays, Gmail) cannot be edited/deleted.
    pub read_only: bool,
}

static UI: Mutex<Option<Ui>> = Mutex::new(None);
static ACCESS: Mutex<Option<(String, u64)>> = Mutex::new(None);
static REFRESH: Mutex<Option<String>> = Mutex::new(None);
static EMAIL: Mutex<Option<String>> = Mutex::new(None);
static EVENTS: Mutex<Vec<GoogleEvent>> = Mutex::new(Vec::new());
static STARTED: AtomicBool = AtomicBool::new(false);
static WAKE: Mutex<Option<Sender<()>>> = Mutex::new(None);

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

fn data_file(name: &str) -> std::path::PathBuf {
    crate::config::data_dir().join(name)
}

fn credentials() -> Option<Credentials> {
    let raw = std::fs::read_to_string(data_file(CLIENT_FILE)).ok()?;
    let plain = crate::clipboard::secret::unseal(raw.trim())?;
    let c = serde_json::from_str::<Credentials>(&plain).ok()?;
    if c.client_id.trim().is_empty() || c.client_secret.trim().is_empty() {
        return None;
    }
    Some(c)
}

pub fn configured() -> bool {
    credentials().is_some()
}

fn load_refresh() -> Option<String> {
    if let Ok(r) = REFRESH.lock() {
        if let Some(t) = r.as_ref() {
            return Some(t.clone());
        }
    }
    let text = std::fs::read_to_string(data_file(TOKEN_FILE)).ok()?;
    let saved: Saved = serde_json::from_str(&text).ok()?;
    let token = crate::clipboard::secret::unseal(&saved.refresh_token)?;
    if let Ok(mut r) = REFRESH.lock() {
        *r = Some(token.clone());
    }
    Some(token)
}

fn save_refresh(token: &str) {
    if let Ok(mut r) = REFRESH.lock() {
        *r = Some(token.to_string());
    }
    if let Some(sealed) = crate::clipboard::secret::seal(token) {
        if let Ok(text) = serde_json::to_string(&Saved { refresh_token: sealed }) {
            let _ = std::fs::write(data_file(TOKEN_FILE), text);
        }
    }
}

fn clear_tokens() {
    if let Ok(mut a) = ACCESS.lock() {
        *a = None;
    }
    if let Ok(mut r) = REFRESH.lock() {
        *r = None;
    }
    if let Ok(mut e) = EMAIL.lock() {
        *e = None;
    }
    if let Ok(mut ev) = EVENTS.lock() {
        ev.clear();
    }
    let _ = std::fs::remove_file(data_file(TOKEN_FILE));
}

fn set_ui(f: impl FnOnce(&mut Ui)) {
    let mut guard = UI.lock().unwrap_or_else(|e| e.into_inner());
    let ui = guard.get_or_insert_with(Ui::default);
    f(ui);
}

pub fn ui() -> Ui {
    let mut guard = UI.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        let connected = load_refresh().is_some();
        *guard = Some(Ui {
            status: if connected { Status::Connected } else { Status::Disconnected },
            email: EMAIL.lock().ok().and_then(|e| e.clone()).unwrap_or_default(),
            message: String::new(),
        });
    }
    guard.clone().unwrap_or_default()
}

pub fn connected() -> bool {
    load_refresh().is_some()
}

pub fn working() -> bool {
    ui().status == Status::Connecting
}

fn random_hex(n: usize) -> String {
    let mut out = vec![0u8; n];
    let _ = unsafe { BCryptGenRandom(None, &mut out, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    out.iter().map(|b| format!("{b:02x}")).collect()
}

fn form(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{}={}", net::url_encode(k), net::url_encode(v))).collect::<Vec<_>>().join("&")
}

fn post_token(body: &str) -> Result<serde_json::Value, (bool, String)> {
    let net = Net::new().map_err(|e| (false, e.to_string()))?;
    let answer = net
        .api("POST", TOKEN_URL, None, Some(("application/x-www-form-urlencoded", body)))
        .map_err(|e| (false, e.to_string()))?;
    if answer.status == 200 {
        answer.value.ok_or_else(|| (false, "Google returned an empty token response.".into()))
    } else {
        let detail = answer
            .value
            .as_ref()
            .and_then(|v| v.get("error_description").or_else(|| v.get("error")))
            .and_then(|v| v.as_str())
            .unwrap_or("token request failed");
        Err((answer.status == 400 || answer.status == 401, format!("Google sign-in failed: {detail}")))
    }
}

fn remember_tokens(v: &serde_json::Value) -> Result<String, String> {
    let access = v.get("access_token").and_then(|t| t.as_str()).ok_or("Google didn't return an access token.")?.to_string();
    let expires = v.get("expires_in").and_then(|t| t.as_u64()).unwrap_or(3600);
    if let Ok(mut a) = ACCESS.lock() {
        *a = Some((access.clone(), now_ms() + expires * 1000));
    }
    if let Some(refresh) = v.get("refresh_token").and_then(|t| t.as_str()) {
        save_refresh(refresh);
    }
    Ok(access)
}

fn refresh_access() -> Result<String, String> {
    let creds = credentials().ok_or("Google Calendar client credentials are missing.")?;
    let refresh = load_refresh().ok_or("Not signed in to Google Calendar.")?;
    let body = form(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", &refresh),
        ("client_id", creds.client_id.trim()),
        ("client_secret", creds.client_secret.trim()),
    ]);
    match post_token(&body) {
        Ok(v) => remember_tokens(&v),
        Err((rejected, msg)) => {
            if rejected {
                clear_tokens();
                set_ui(|u| {
                    u.status = Status::Disconnected;
                    u.message = "Google sign-in expired — sign in again.".into();
                });
            }
            Err(msg)
        }
    }
}

fn access_token() -> Result<String, String> {
    if let Ok(a) = ACCESS.lock() {
        if let Some((token, expires)) = a.as_ref() {
            if now_ms() + 60_000 < *expires {
                return Ok(token.clone());
            }
        }
    }
    refresh_access()
}

fn api_call(method: &str, url: &str, body: Option<(&str, &str)>) -> Result<(i32, Option<serde_json::Value>), String> {
    for attempt in 0..2 {
        let token = access_token()?;
        let net = Net::new().map_err(|e| e.to_string())?;
        let answer = net.api(method, url, Some(&token), body).map_err(|e| e.to_string())?;
        if answer.status == 401 && attempt == 0 {
            if let Ok(mut a) = ACCESS.lock() {
                *a = None;
            }
            continue;
        }
        if answer.status == 401 {
            clear_tokens();
            set_ui(|u| {
                u.status = Status::Disconnected;
                u.message = "Google sign-in expired — sign in again.".into();
            });
            return Err("Google sign-in expired. Sign in again.".into());
        }
        return Ok((answer.status, answer.value));
    }
    Err("Google request failed.".into())
}

fn google_error(value: &Option<serde_json::Value>) -> String {
    value
        .as_ref()
        .and_then(|v| v.get("error"))
        .and_then(|e| e.get("message").or(Some(e)))
        .and_then(|m| m.as_str())
        .unwrap_or("unknown error")
        .to_string()
}

/// Local wall-clock minutes since 1970 (same convention as reminders/ICS).
fn local_minutes(date: NaiveDate, hour: u32, minute: u32) -> Option<i64> {
    Some(date.and_hms_opt(hour, minute, 0)?.and_utc().timestamp().div_euclid(60))
}

fn local_from_instant<T: TimeZone>(dt: DateTime<T>) -> i64 {
    dt.with_timezone(&Local).naive_local().and_utc().timestamp().div_euclid(60)
}

fn parse_item(item: &serde_json::Value) -> Option<GoogleEvent> {
    if item.get("status").and_then(|s| s.as_str()) == Some("cancelled") {
        return None;
    }
    let kind = item.get("eventType").and_then(|v| v.as_str()).unwrap_or("default");
    let read_only = !matches!(kind, "default" | "");
    let id = item.get("id")?.as_str()?.to_string();
    let series_id = item.get("recurringEventId").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or(&id).to_string();
    let title = item.get("summary").and_then(|s| s.as_str()).unwrap_or("(No title)").to_string();
    let start_obj = item.get("start")?;
    if let Some(dt) = start_obj.get("dateTime").and_then(|v| v.as_str()) {
        let start = local_from_instant(DateTime::parse_from_rfc3339(dt).ok()?);
        let end = item
            .get("end")
            .and_then(|e| e.get("dateTime"))
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(local_from_instant)
            .unwrap_or(start + 60);
        Some(GoogleEvent { id, series_id, event: Event { title: title.into(), start, end: end.max(start + 1), all_day: false }, read_only })
    } else if let Some(date) = start_obj.get("date").and_then(|v| v.as_str()) {
        let start_date = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
        let start = local_minutes(start_date, 0, 0)?;
        let end = item
            .get("end")
            .and_then(|e| e.get("date"))
            .and_then(|v| v.as_str())
            .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
            .and_then(|d| local_minutes(d, 0, 0))
            .unwrap_or(start + DAY_MIN);
        Some(GoogleEvent { id, series_id, event: Event { title: title.into(), start, end: end.max(start + 1), all_day: true }, read_only })
    } else {
        None
    }
}

fn touches(start: i64, end: i64, d: Day) -> bool {
    let day = d.number() * DAY_MIN;
    start < day + DAY_MIN && end.max(start + 1) > day
}

fn sync_events() -> Result<usize, String> {
    let now = Utc::now();
    let mut all: Vec<GoogleEvent> = Vec::new();
    let mut seen: HashSet<(String, i64)> = HashSet::new();
    let mut start = now - chrono::Duration::days(DAYS_BACK);
    let end = now + chrono::Duration::days(DAYS_ON);
    while start < end {
        let chunk_end = (start + chrono::Duration::days(CHUNK_DAYS)).min(end);
        let from = start.to_rfc3339_opts(SecondsFormat::Secs, true);
        let to = chunk_end.to_rfc3339_opts(SecondsFormat::Secs, true);
        let url = format!(
            "{API}/calendars/primary/events?singleEvents=true&orderBy=startTime&maxResults=2500&timeMin={}&timeMax={}",
            net::url_encode(&from),
            net::url_encode(&to)
        );
        let mut page_token: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let page_url = match &page_token {
                Some(t) => format!("{url}&pageToken={}", net::url_encode(t)),
                None => url.clone(),
            };
            let (status, value) = api_call("GET", &page_url, None)?;
            if status != 200 {
                return Err(format!("Google Calendar: {}", google_error(&value)));
            }
            let value = value.unwrap_or_default();
            if let Some(items) = value.get("items").and_then(|i| i.as_array()) {
                for item in items {
                    if let Some(ev) = parse_item(item) {
                        if seen.insert((ev.id.clone(), ev.event.start)) {
                            all.push(ev);
                        }
                    }
                }
            }
            page_token = value.get("nextPageToken").and_then(|t| t.as_str()).map(str::to_string);
            if page_token.is_none() {
                break;
            }
        }
        start = chunk_end;
    }
    all.sort_by_key(|g| (g.event.start, g.event.title.to_string()));
    let count = all.len();
    if let Ok(mut events) = EVENTS.lock() {
        *events = all;
    }
    if let Ok(e) = EMAIL.lock() {
        if let Some(email) = e.clone() {
            set_ui(|u| u.email = email);
        }
    }
    set_ui(|u| {
        u.status = Status::Connected;
        u.message = String::new();
    });
    Ok(count)
}

fn fetch_email() {
    if let Ok((status, value)) = api_call("GET", USERINFO, None) {
        if status == 200 {
            if let Some(email) = value.and_then(|v| v.get("email").and_then(|e| e.as_str()).map(str::to_string)) {
                if let Ok(mut e) = EMAIL.lock() {
                    *e = Some(email.clone());
                }
                set_ui(|u| u.email = email);
            }
        }
    }
}

fn open_auth(url: &str) {
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL);
    }
}

/// Sign in with Google via loopback OAuth. Runs in the background.
pub fn connect() {
    if working() {
        return;
    }
    if !configured() {
        set_ui(|u| u.message = "Google Calendar client credentials are missing.".into());
        return;
    }
    set_ui(|u| {
        u.status = Status::Connecting;
        u.message = "Waiting for Google sign-in in your browser…".into();
    });
    net::spawn("google-auth", || {
        let result = (|| -> Result<Option<String>, String> {
            let creds = credentials().ok_or("Google Calendar client credentials are missing.")?;
            let listener = TcpListener::bind(REDIRECT_HOST).map_err(|e| format!("Can't listen on {REDIRECT_HOST}: {e}"))?;
            listener.set_nonblocking(true).map_err(|e| e.to_string())?;
            let state = random_hex(16);
            let url = format!(
                "{AUTH}?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=consent&include_granted_scopes=true&state={}",
                net::url_encode(creds.client_id.trim()),
                net::url_encode(REDIRECT_URI),
                net::url_encode(SCOPES),
                net::url_encode(&state),
            );
            open_auth(&url);
            let deadline = Instant::now() + Duration::from_secs(180);
            let mut code: Option<String> = None;
            let mut failure: Option<String> = None;
            while Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = [0u8; 4096];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let target = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/");
                        let pairs: Vec<(String, String)> = target
                            .split_once('?')
                            .map(|(_, q)| {
                                q.split('&')
                                    .filter_map(|p| p.split_once('='))
                                    .map(|(k, v)| (url_decode(k), url_decode(v)))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let get = |k: &str| pairs.iter().find(|(name, _)| name == k).map(|(_, v)| v.clone());
                        let ok = get("state").as_deref() == Some(state.as_str());
                        let (ok_page, title, message) = if get("error").is_some() {
                            failure = Some(get("error_description").or_else(|| get("error")).unwrap_or_else(|| "Google cancelled the sign-in.".into()));
                            (false, "Google sign-in cancelled", "You can close this tab and try again from Xybor.")
                        } else if ok && get("code").is_some() {
                            code = get("code");
                            (true, "Google Calendar connected", "Your events are ready in the Planner. You can close this tab.")
                        } else {
                            failure = Some("The sign-in reply didn't match this request.".into());
                            (false, "Sign-in could not be verified", "Close this tab and try again from Xybor.")
                        };
                        let response = net::callback_response(ok_page, title, message);
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.flush();
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(60)),
                    Err(e) => return Err(format!("Sign-in listener failed: {e}")),
                }
            }
            let code = code.ok_or_else(|| failure.unwrap_or_else(|| "Google sign-in timed out. Try again.".into()))?;
            let body = form(&[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", REDIRECT_URI),
                ("client_id", creds.client_id.trim()),
                ("client_secret", creds.client_secret.trim()),
            ]);
            let v = post_token(&body).map_err(|(_, m)| m)?;
            remember_tokens(&v)?;
            fetch_email();
            let note = sync_events().err();
            Ok(note)
        })();
        match result {
            Ok(note) => {
                wake();
                set_ui(|u| {
                    u.status = Status::Connected;
                    u.message = note.unwrap_or_default();
                });
            }
            Err(msg) => {
                log::debug(&format!("google connect: {msg}"));
                set_ui(|u| {
                    if u.status == Status::Connecting {
                        u.status = Status::Disconnected;
                    }
                    u.message = msg;
                });
            }
        }
    });
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    out.push(v);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn disconnect() {
    clear_tokens();
    set_ui(|u| {
        u.status = Status::Disconnected;
        u.email.clear();
        u.message.clear();
    });
}

/// Reload events now (background).
pub fn refresh() {
    if connected() {
        net::spawn("google-refresh", || {
            if let Err(e) = sync_events() {
                set_ui(|u| u.message = e);
            }
        });
    }
}

fn wake() {
    if let Ok(w) = WAKE.lock() {
        if let Some(tx) = w.as_ref() {
            let _ = tx.send(());
        }
    }
}

/// Loads the Google calendar and refreshes it periodically (once).
pub fn start() {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let (tx, rx) = mpsc::channel::<()>();
    if let Ok(mut w) = WAKE.lock() {
        *w = Some(tx);
    }
    net::spawn("google-sync", move || {
        loop {
            if connected() {
                if EMAIL.lock().ok().is_some_and(|e| e.is_none()) {
                    fetch_email();
                }
                if let Err(e) = sync_events() {
                    log::debug(&format!("google sync: {e}"));
                    set_ui(|u| u.message = e);
                }
            }
            let _ = rx.recv_timeout(SYNC_EVERY);
            while rx.try_recv().is_ok() {}
        }
    });
}

/// Events on day `d`.
pub fn on(d: Day) -> Vec<GoogleEvent> {
    EVENTS
        .lock()
        .map(|ev| ev.iter().filter(|g| touches(g.event.start, g.event.end, d)).cloned().collect())
        .unwrap_or_default()
}

pub fn has_on(d: Day) -> bool {
    EVENTS.lock().map(|ev| ev.iter().any(|g| touches(g.event.start, g.event.end, d))).unwrap_or(false)
}

fn rfc3339(minutes: i64) -> Option<String> {
    let naive = Utc.timestamp_opt(minutes.saturating_mul(60), 0).single()?.naive_utc();
    let local = Local.from_local_datetime(&naive).earliest()?;
    Some(local.with_timezone(&Utc).to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// The local UTC offset at `minutes` as `+HH:MM`/`-HH:MM`, which Google
/// Calendar accepts as the start/end `timeZone` (required for recurring
/// timed events).
fn tz_offset(minutes: i64) -> Option<String> {
    let naive = Utc.timestamp_opt(minutes.saturating_mul(60), 0).single()?.naive_utc();
    let local = Local.from_local_datetime(&naive).earliest()?;
    let offset = i64::from(local.offset().fix().local_minus_utc());
    let sign = if offset < 0 { '-' } else { '+' };
    let secs = offset.abs();
    Some(format!("{sign}{:02}:{:02}", secs / 3600, (secs % 3600) / 60))
}

fn timed_span(start: i64, end: i64) -> Option<(serde_json::Value, serde_json::Value)> {
    let (s, e) = (rfc3339(start)?, rfc3339(end)?);
    let mut start_obj = serde_json::json!({ "dateTime": s });
    let mut end_obj = serde_json::json!({ "dateTime": e });
    if let Some(tz) = tz_offset(start) {
        start_obj["timeZone"] = serde_json::json!(tz);
        end_obj["timeZone"] = serde_json::json!(tz);
    }
    Some((start_obj, end_obj))
}

fn date_text(minutes: i64) -> String {
    let d = Day::from_number(minutes.div_euclid(DAY_MIN));
    format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)
}

/// Creates a Google Calendar event at `start` (local minutes) for `minutes`,
/// optionally repeating (`weekdays` is a Monday-first bitmask for weekly) and/or all day.
pub fn create_event(title: &str, start: i64, minutes: i64, repeat: Repeat, all_day: bool, weekdays: u8) {
    if !connected() {
        set_ui(|u| u.message = "Sign in to Google Calendar first.".into());
        return;
    }
    let title = title.trim().to_string();
    if title.is_empty() {
        return;
    }
    let minutes = minutes.clamp(1, 7 * DAY_MIN);
    net::spawn("google-create", move || {
        let result = (|| -> Result<GoogleEvent, String> {
            let mut body = if all_day {
                let days = ((minutes + DAY_MIN - 1) / DAY_MIN).max(1);
                serde_json::json!({
                    "summary": title,
                    "start": { "date": date_text(start) },
                    "end": { "date": date_text(start + days * DAY_MIN) },
                })
            } else {
                let Some((start_obj, end_obj)) = timed_span(start, start + minutes) else { return Err("Bad event time.".into()) };
                serde_json::json!({
                    "summary": title,
                    "start": start_obj,
                    "end": end_obj,
                })
            };
            if let Some(rule) = repeat.rule(weekdays) {
                body["recurrence"] = serde_json::json!([rule]);
            }
            let body = body.to_string();
            let url = format!("{API}/calendars/primary/events");
            let (status, value) = api_call("POST", &url, Some(("application/json", &body)))?;
            if status != 200 && status != 201 {
                return Err(format!("Google Calendar: {}", google_error(&value)));
            }
            let parsed = parse_item(value.as_ref().unwrap_or(&serde_json::Value::Null))
                .ok_or("Google Calendar didn't return the new event.")?;
            Ok(parsed)
        })();
        match result {
            Ok(ev) => {
                if let Ok(mut events) = EVENTS.lock() {
                    events.push(ev);
                    events.sort_by_key(|g| (g.event.start, g.event.title.to_string()));
                }
                set_ui(|u| u.message.clear());
                refresh();
            }
            Err(e) => {
                log::debug(&format!("google create: {e}"));
                set_ui(|u| u.message = e);
            }
        }
    });
}

pub fn find(id: &str) -> Option<GoogleEvent> {
    EVENTS.lock().ok()?.iter().find(|g| g.id == id).cloned()
}

/// Updates an existing Google Calendar event's title/time/length.
pub fn update_event(id: &str, title: &str, start: i64, duration: i64, was_all_day: bool) {
    if !connected() {
        set_ui(|u| u.message = "Sign in to Google Calendar first.".into());
        return;
    }
    let id = id.to_string();
    let title = title.trim().to_string();
    if title.is_empty() {
        return;
    }
    let duration = duration.max(1);
    let keep_all_day = was_all_day && start.rem_euclid(DAY_MIN) == 0 && duration % DAY_MIN == 0 && duration >= DAY_MIN;
    net::spawn("google-update", move || {
        let result = (|| -> Result<GoogleEvent, String> {
            let body = if keep_all_day {
                let days = (duration / DAY_MIN).max(1);
                serde_json::json!({
                    "summary": title,
                    "start": { "date": date_text(start) },
                    "end": { "date": date_text(start + days * DAY_MIN) },
                })
                .to_string()
            } else {
                let Some((start_obj, end_obj)) = timed_span(start, start + duration) else { return Err("Bad event time.".into()) };
                serde_json::json!({ "summary": title, "start": start_obj, "end": end_obj }).to_string()
            };
            let url = format!("{API}/calendars/primary/events/{}", net::url_encode(&id));
            let (status, value) = api_call("PATCH", &url, Some(("application/json", &body)))?;
            if status != 200 {
                return Err(format!("Google Calendar: {}", google_error(&value)));
            }
            parse_item(value.as_ref().unwrap_or(&serde_json::Value::Null)).ok_or_else(|| "Google Calendar didn't return the updated event.".into())
        })();
        match result {
            Ok(updated) => {
                if let Ok(mut events) = EVENTS.lock() {
                    events.retain(|g| g.id != id);
                    events.push(updated);
                    events.sort_by_key(|g| (g.event.start, g.event.title.to_string()));
                }
                set_ui(|u| u.message.clear());
                refresh();
            }
            Err(e) => {
                log::debug(&format!("google update: {e}"));
                set_ui(|u| u.message = e);
            }
        }
    });
}

/// Deletes an event from Google Calendar.
pub fn delete_event(id: &str) {
    if !connected() {
        return;
    }
    let id = id.to_string();
    let target = if let Ok(mut events) = EVENTS.lock() {
        let target = events.iter().find(|g| g.id == id).map(|g| g.series_id.clone()).unwrap_or_else(|| id.clone());
        events.retain(|g| g.series_id != target);
        target
    } else {
        id.clone()
    };
    if target != id {
    }
    net::spawn("google-delete", move || {
        let url = format!("{API}/calendars/primary/events/{}", net::url_encode(&target));
        match api_call("DELETE", &url, None) {
            Ok((200 | 204, _)) => {
                refresh();
            }
            Ok((status, value)) => {
                let msg = format!("delete failed: {status} {}", google_error(&value));
                log::debug(&format!("google {msg}"));
                set_ui(|u| u.message = msg);
            }
            Err(e) => {
                log::debug(&format!("google delete: {e}"));
                set_ui(|u| u.message = e);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_wall_time_round_trips_through_rfc3339() {
        let when = Day { year: 2026, month: 12, day: 25 }.number() * DAY_MIN + 9 * 60 + 30;
        let text = rfc3339(when).expect("timestamp");
        let parsed = DateTime::parse_from_rfc3339(&text).expect("rfc3339");
        assert_eq!(local_from_instant(parsed), when);
    }

    #[test]
    fn google_items_parse_into_local_and_all_day_events() {
        let when = Day { year: 2026, month: 12, day: 25 }.number() * DAY_MIN + 9 * 60 + 30;
        let t = rfc3339(when).expect("timestamp");
        let timed = serde_json::json!({
            "id": "a_20261225T033000Z",
            "recurringEventId": "master",
            "summary": "Breakfast",
            "start": { "dateTime": t },
            "end": { "dateTime": rfc3339(when + 90).unwrap() }
        });
        let parsed = parse_item(&timed).expect("event");
        assert_eq!((parsed.series_id.as_str(), parsed.event.start, parsed.event.end, parsed.event.all_day), ("master", when, when + 90, false));
        let all_day = serde_json::json!({
            "id": "b",
            "summary": "Holiday",
            "start": { "date": "2026-12-25" },
            "end": { "date": "2026-12-26" }
        });
        let parsed = parse_item(&all_day).expect("all day");
        let midnight = Day { year: 2026, month: 12, day: 25 }.number() * DAY_MIN;
        assert_eq!((parsed.event.start, parsed.event.end, parsed.event.all_day), (midnight, midnight + DAY_MIN, true));
        assert_eq!(parsed.series_id, "b");
    }
}
