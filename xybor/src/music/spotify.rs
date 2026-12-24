//! Spotify connection, song search and playback for the Music tab.
//!
//! Uses Spotify's Authorization Code flow with PKCE (no client secret) and a
//! loopback redirect. The user creates a Spotify Developer app and enters its
//! Client ID in `[music] spotify_client_id`. The refresh token is kept sealed
//! with Windows DPAPI in `data\spotify.json`. Search and playback use the Web
//! API; starting songs in the island requires Spotify Premium and an open
//! Spotify player (the desktop app or phone).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::core::{HSTRING, w};
use windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, BCryptHash,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::net::{self, Net};

/// Must match the Redirect URI registered on the Spotify Developer app.
pub const REDIRECT_URI: &str = "http://127.0.0.1:51973/callback";
const REDIRECT_HOST: &str = "127.0.0.1:51973";
const AUTHORIZE: &str = "https://accounts.spotify.com/authorize";
const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";
const API: &str = "https://api.spotify.com/v1";
const SCOPES: &str = "user-read-playback-state user-modify-playback-state";
const MAX_RATE_RETRIES: u32 = 3;
const SEARCH_CACHE_TTL: Duration = Duration::from_secs(300);
const SEARCH_CACHE_SIZE: usize = 16;
const FILE: &str = "spotify.json";

/// What a click on the Music tab can ask for.
#[derive(Clone, Debug, PartialEq)]
pub enum SpotifyAction {
    /// Open the browser to connect the Spotify account.
    Connect,
    /// Forget the saved Spotify session.
    Disconnect,
    /// Search for the text in the search field.
    Search,
    /// Search and play; a result row was clicked.
    Play(usize),
    /// Put the keyboard in the search field.
    Focus,
}

/// One matching song from Spotify's catalogue.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Track {
    pub title: String,
    pub artists: String,
    pub album: String,
    pub uri: String,
    pub duration_ms: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Disconnected,
    Connecting,
    Connected,
}

impl Default for Status {
    fn default() -> Self {
        Status::Disconnected
    }
}

/// What the Music tab shows right now.
#[derive(Clone, Debug, Default)]
pub struct Ui {
    pub status: Status,
    /// Last status/error line (shown under the search bar).
    pub message: String,
    pub results: Vec<Track>,
    pub busy: bool,
}

static UI: Mutex<Ui> = Mutex::new(Ui { status: Status::Disconnected, message: String::new(), results: Vec::new(), busy: false });
static ACCESS: Mutex<Option<(String, u64)>> = Mutex::new(None);
static REFRESH: Mutex<Option<String>> = Mutex::new(None);
static CONNECTED_ONCE: Mutex<bool> = Mutex::new(false);
/// Recent searches (in memory only, briefly) so the same query doesn't spend
/// quota twice.
static SEARCHES: Mutex<Vec<CachedSearch>> = Mutex::new(Vec::new());
/// While a quota error is in force, its message; no request is sent until
/// the server's `Retry-After` has passed.
static QUOTA: Mutex<Option<(std::time::Instant, String)>> = Mutex::new(None);

struct CachedSearch {
    query: String,
    at: std::time::Instant,
    tracks: Vec<Track>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Saved {
    refresh_token: String,
}

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

fn file_path() -> std::path::PathBuf {
    crate::config::data_dir().join(FILE)
}

fn snapshot_ui() -> Ui {
    UI.lock().map(|u| u.clone()).unwrap_or_default()
}

pub fn snapshot() -> Ui {
    snapshot_ui()
}

fn set_ui(f: impl FnOnce(&mut Ui)) {
    if let Ok(mut u) = UI.lock() {
        f(&mut u);
    }
}

fn save_refresh(token: &str) {
    if let Ok(mut r) = REFRESH.lock() {
        *r = Some(token.to_string());
    }
    if let Some(sealed) = crate::clipboard::secret::seal(token) {
        let saved = Saved { refresh_token: sealed };
        if let Ok(text) = serde_json::to_string(&saved) {
            let _ = std::fs::write(file_path(), text);
        }
    }
}

fn load_refresh() -> Option<String> {
    if let Ok(r) = REFRESH.lock() {
        if let Some(t) = r.as_ref() {
            return Some(t.clone());
        }
    }
    let text = std::fs::read_to_string(file_path()).ok()?;
    let saved: Saved = serde_json::from_str(&text).ok()?;
    let token = crate::clipboard::secret::unseal(&saved.refresh_token)?;
    if let Ok(mut r) = REFRESH.lock() {
        *r = Some(token.clone());
    }
    Some(token)
}

fn clear_tokens() {
    if let Ok(mut a) = ACCESS.lock() {
        *a = None;
    }
    if let Ok(mut r) = REFRESH.lock() {
        *r = None;
    }
    if let Ok(mut c) = CONNECTED_ONCE.lock() {
        *c = false;
    }
}

/// Called when the Music tab opens: a saved refresh token means connected.
pub fn resume() {
    if load_refresh().is_some() {
        set_ui(|u| {
            if u.status == Status::Disconnected && u.message.is_empty() {
                u.status = Status::Connected;
            }
        });
    }
}

/// Forget the Spotify session and start again as disconnected.
fn forget_session() {
    clear_tokens();
    let _ = std::fs::remove_file(file_path());
    if let Ok(mut s) = SEARCHES.lock() {
        s.clear();
    }
    set_ui(|u| {
        u.status = Status::Disconnected;
        u.busy = false;
        u.results.clear();
    });
}

/// Forget the saved Spotify session.
pub fn disconnect() {
    forget_session();
    set_ui(|u| {
        *u = Ui::default();
    });
}

fn form(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{}={}", net::url_encode(k), net::url_encode(v))).collect::<Vec<_>>().join("&")
}

fn random_bytes(n: usize) -> Result<Vec<u8>, String> {
    let mut out = vec![0u8; n];
    let status = unsafe { BCryptGenRandom(None, &mut out, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    status.ok().map_err(|e| format!("no random bytes: {e}"))?;
    Ok(out)
}

fn b64url(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((data.len() * 4 + 2) / 3);
    for chunk in data.chunks(3) {
        let a = chunk[0] as u32;
        let b = chunk.get(1).copied().unwrap_or(0) as u32;
        let c = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (a << 16) | (b << 8) | c;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        }
    }
    out
}

fn sha256(data: &[u8]) -> Result<[u8; 32], String> {
    let mut out = [0u8; 32];
    let status = unsafe { BCryptHash(BCRYPT_ALG_HANDLE(BCRYPT_SHA256_ALG_HANDLE.0), None, data, &mut out) };
    status.ok().map_err(|e| format!("sha256 failed: {e}"))?;
    Ok(out)
}

fn percent_decode(s: &str) -> String {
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

fn query_pairs(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (percent_decode(k), percent_decode(v)))
        .collect()
}

fn error_detail(value: &Option<serde_json::Value>) -> &str {
    value.as_ref().and_then(|v| v.pointer("/error/message")).and_then(|m| m.as_str()).unwrap_or("")
}

fn error_reason(value: &Option<serde_json::Value>) -> &str {
    value.as_ref().and_then(|v| v.pointer("/error/reason")).and_then(|r| r.as_str()).unwrap_or("")
}

fn api_message(status: i32, value: &Option<serde_json::Value>) -> String {
    let detail = error_detail(value);
    if status == 403 {
        let cause = "check the app's User Management allowlist, the app owner's Spotify Premium, and the granted scopes; playback control also needs Premium";
        return if detail.is_empty() {
            format!("Spotify refused the request (403): {cause}.")
        } else {
            format!("{detail} ({cause}).")
        };
    }
    if !detail.is_empty() {
        return detail.to_string();
    }
    match status {
        401 => "Spotify session expired. Click Connect Spotify to sign in again.".into(),
        404 => "No active Spotify player was found. Open the Spotify app first.".into(),
        429 => "Spotify is busy. Try again in a moment.".into(),
        _ => format!("Spotify answered with HTTP {status}."),
    }
}

/// Why a token request failed: Spotify rejected the grant (re-authorize) or
/// the request itself failed (keep what we have and try later).
enum TokenError {
    Rejected(String),
    Failed(String),
}

fn post_token(body: &str) -> Result<serde_json::Value, TokenError> {
    let net = Net::new().map_err(|e| TokenError::Failed(e.to_string()))?;
    let answer = net
        .api("POST", TOKEN_URL, None, Some(("application/x-www-form-urlencoded", body)))
        .map_err(|e| TokenError::Failed(e.to_string()))?;
    if answer.status == 200 {
        answer.value.ok_or_else(|| TokenError::Failed("Spotify returned an empty token response.".into()))
    } else if answer.status == 400 || answer.status == 401 {
        Err(TokenError::Rejected(api_message(answer.status, &answer.value)))
    } else {
        Err(TokenError::Failed(api_message(answer.status, &answer.value)))
    }
}

fn remember_tokens(v: &serde_json::Value) -> Result<String, String> {
    let access = v.get("access_token").and_then(|t| t.as_str()).ok_or("Spotify didn't return an access token.")?.to_string();
    let expires = v.get("expires_in").and_then(|t| t.as_u64()).unwrap_or(3600);
    if let Ok(mut a) = ACCESS.lock() {
        *a = Some((access.clone(), now_ms() + expires * 1000));
    }
    if let Some(refresh) = v.get("refresh_token").and_then(|t| t.as_str()) {
        save_refresh(refresh);
    }
    Ok(access)
}

fn refresh_access(client_id: &str) -> Result<String, String> {
    let client_id = client_id.trim();
    if client_id.is_empty() {
        return Err("Add your Spotify Client ID in config.toml under [music] spotify_client_id.".into());
    }
    let refresh = load_refresh().ok_or("Not connected to Spotify. Click Connect Spotify first.")?;
    let body = form(&[("grant_type", "refresh_token"), ("refresh_token", &refresh), ("client_id", client_id)]);
    match post_token(&body) {
        Ok(v) => remember_tokens(&v),
        Err(TokenError::Rejected(msg)) => {
            // The refresh token is no longer accepted: sign in again.
            forget_session();
            Err(format!("Spotify sign-in expired; click Connect Spotify to sign in again. ({msg})"))
        }
        Err(TokenError::Failed(msg)) => Err(msg),
    }
}

fn token(client_id: &str) -> Result<String, String> {
    if let Ok(a) = ACCESS.lock() {
        if let Some((token, expires)) = a.as_ref() {
            if now_ms() + 30_000 < *expires {
                return Ok(token.clone());
            }
        }
    }
    refresh_access(client_id)
}

/// Starts the PKCE sign-in: opens the browser, waits for the loopback
/// redirect, exchanges the code for tokens and saves the refresh token.
pub fn connect(client_id: &str, tx: EventSender) {
    let client_id = client_id.trim().to_string();
    if client_id.is_empty() {
        set_ui(|u| {
            u.status = Status::Disconnected;
            u.busy = false;
            u.message = "Add your Spotify Client ID in config.toml under [music] spotify_client_id.".into();
        });
        tx.send(AppEvent::Spotify);
        return;
    }
    set_ui(|u| {
        u.status = Status::Connecting;
        u.busy = true;
        u.message = "Waiting for your browser to finish connecting Spotify…".into();
    });
    tx.send(AppEvent::Spotify);
    net::spawn("spotify-auth", move || {
        let result = (|| -> Result<(), String> {
            let listener = TcpListener::bind(REDIRECT_HOST).map_err(|e| format!("Can't listen on {REDIRECT_HOST}: {e}"))?;
            listener.set_nonblocking(true).map_err(|e| e.to_string())?;
            let verifier = b64url(&random_bytes(48)?);
            let challenge = b64url(&sha256(verifier.as_bytes())?);
            let state = b64url(&random_bytes(16)?);
            let url = format!(
                "{AUTHORIZE}?client_id={}&response_type=code&redirect_uri={}&code_challenge_method=S256&code_challenge={}&state={}&scope={}",
                net::url_encode(&client_id),
                net::url_encode(REDIRECT_URI),
                net::url_encode(&challenge),
                net::url_encode(&state),
                net::url_encode(SCOPES),
            );
            unsafe {
                let _ = ShellExecuteW(None, w!("open"), &HSTRING::from(&url), None, None, SW_SHOWNORMAL);
            }
            let deadline = std::time::Instant::now() + Duration::from_secs(180);
            let mut code: Option<String> = None;
            let mut failure: Option<String> = None;
            while std::time::Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = [0u8; 4096];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let target = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/");
                        let pairs = target.split_once('?').map(|(_, q)| query_pairs(q)).unwrap_or_default();
                        let get = |k: &str| pairs.iter().find(|(name, _)| name == k).map(|(_, v)| v.clone());
                        let ok = get("state").as_deref() == Some(state.as_str());
                        let (ok_page, title, message) = if get("error").is_some() {
                            failure = Some(get("error_description").or_else(|| get("error")).unwrap_or_else(|| "Spotify cancelled the sign-in.".into()));
                            (false, "Spotify sign-in cancelled", "You can close this tab and try again from Xybor.")
                        } else if ok && get("code").is_some() {
                            code = get("code");
                            (true, "Spotify connected", "You can close this tab and return to Xybor.")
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
            let code = code.ok_or_else(|| failure.unwrap_or_else(|| "Spotify sign-in timed out. Try Connect Spotify again.".into()))?;
            let body = form(&[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", REDIRECT_URI),
                ("client_id", &client_id),
                ("code_verifier", &verifier),
            ]);
            let v = post_token(&body).map_err(|e| match e {
                TokenError::Rejected(m) | TokenError::Failed(m) => m,
            })?;
            remember_tokens(&v)?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                set_ui(|u| {
                    *u = Ui { status: Status::Connected, message: "Spotify connected. Search for a song to play.".into(), results: Vec::new(), busy: false };
                });
            }
            Err(msg) => {
                log::debug(&format!("spotify connect: {msg}"));
                set_ui(|u| {
                    u.status = Status::Disconnected;
                    u.busy = false;
                    u.message = msg;
                });
            }
        }
        tx.send(AppEvent::Spotify);
    });
}

fn cached_search(query: &str) -> Option<Vec<Track>> {
    let key = query.trim().to_lowercase();
    let mut list = SEARCHES.lock().ok()?;
    list.retain(|c| c.at.elapsed() < SEARCH_CACHE_TTL);
    list.iter().find(|c| c.query == key).map(|c| c.tracks.clone())
}

fn cache_search(query: &str, tracks: &[Track]) {
    let key = query.trim().to_lowercase();
    let Ok(mut list) = SEARCHES.lock() else { return };
    list.retain(|c| c.at.elapsed() < SEARCH_CACHE_TTL && c.query != key);
    list.insert(0, CachedSearch { query: key, at: std::time::Instant::now(), tracks: tracks.to_vec() });
    list.truncate(SEARCH_CACHE_SIZE);
}

/// The message while a quota error is still in force; calls stop until the
/// server's wait has passed.
fn quota_block() -> Option<String> {
    let mut quota = QUOTA.lock().ok()?;
    match quota.as_ref() {
        Some((until, msg)) if std::time::Instant::now() < *until => Some(msg.clone()),
        Some(_) => {
            *quota = None;
            None
        }
        None => None,
    }
}

fn block_quota(retry_after: Option<u64>) -> String {
    // Quota waits can be much longer than rate limits; without a header, stop
    // for the rest of the day rather than retrying automatically.
    let wait = retry_after.unwrap_or(24 * 60 * 60).max(60);
    let msg = "Spotify's request quota is used up. This feature is temporarily unavailable; try again later.".to_string();
    if let Ok(mut quota) = QUOTA.lock() {
        *quota = Some((std::time::Instant::now() + Duration::from_secs(wait), msg.clone()));
    }
    msg
}

/// Calls a Web API endpoint, refreshing the token once on 401 and waiting
/// out `Retry-After` for rate limits. Quota errors stop calls and are not
/// retried. Other statuses (including 4xx) go back to the caller.
fn api_call(client_id: &str, method: &str, url: &str, body: Option<(&str, &str)>) -> Result<(i32, Option<serde_json::Value>), String> {
    if let Some(msg) = quota_block() {
        return Err(msg);
    }
    let mut retries = 0u32;
    let mut refreshed = false;
    loop {
        let token = token(client_id)?;
        let net = Net::new().map_err(|e| e.to_string())?;
        let answer = net.api(method, url, Some(&token), body).map_err(|e| e.to_string())?;
        match answer.status {
            401 if !refreshed => {
                refreshed = true;
                if let Ok(mut a) = ACCESS.lock() {
                    *a = None;
                }
            }
            401 => {
                forget_session();
                return Err("Spotify session expired. Click Connect Spotify to sign in again.".into());
            }
            429 => {
                if error_reason(&answer.value) == "QUOTA_EXCEEDED" {
                    return Err(block_quota(answer.retry_after));
                }
                let wait = answer.retry_after.unwrap_or(1);
                if retries >= MAX_RATE_RETRIES {
                    return Err("Spotify is rate limited right now. Try again in a moment.".into());
                }
                if wait > 60 {
                    return Err(format!("Spotify is rate limited. Try again in {wait} seconds."));
                }
                retries += 1;
                std::thread::sleep(Duration::from_secs(wait));
            }
            status => return Ok((status, answer.value)),
        }
    }
}

/// The device to start playback on: an active one if there is one, else the
/// first open player that isn't restricted.
fn pick_device(devices: &Option<serde_json::Value>) -> Option<String> {
    fn usable(d: &serde_json::Value) -> bool {
        d.get("restricted").and_then(|r| r.as_bool()) != Some(true)
    }
    let list = devices.as_ref()?.get("devices")?.as_array()?;
    let active = list.iter().filter(|d| usable(d)).find(|d| d.get("is_active").and_then(|a| a.as_bool()) == Some(true));
    active
        .or_else(|| list.iter().filter(|d| usable(d)).next())
        .and_then(|d| d.get("id").and_then(|id| id.as_str()).map(String::from))
}

/// Searches Spotify's catalogue; the first results go to the Music tab.
pub fn search(query: &str, client_id: &str, tx: EventSender) {
    let q = query.trim().to_string();
    if q.is_empty() {
        set_ui(|u| u.message = "Type a song name to search.".into());
        tx.send(AppEvent::Spotify);
        return;
    }
    set_ui(|u| {
        u.busy = true;
        u.message = "Searching Spotify…".into();
    });
    tx.send(AppEvent::Spotify);
    let client_id = client_id.trim().to_string();
    net::spawn("spotify-search", move || {
        let outcome = (|| -> Result<Vec<Track>, String> {
            // A repeat of the same search within a few minutes costs no quota.
            if let Some(hits) = cached_search(&q) {
                return Ok(hits);
            }
            let url = format!("{API}/search?q={}&type=track&limit=8", net::url_encode(&q));
            let (status, value) = api_call(&client_id, "GET", &url, None)?;
            if status != 200 {
                return Err(api_message(status, &value));
            }
            let items = value.as_ref().and_then(|v| v.pointer("/tracks/items")).and_then(|v| v.as_array()).cloned().unwrap_or_default();
            let results: Vec<Track> = items
                .iter()
                .filter_map(|it| {
                    let title = it.get("name")?.as_str()?.to_string();
                    let artists = it
                        .get("artists")?
                        .as_array()?
                        .iter()
                        .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let album = it.pointer("/album/name").and_then(|n| n.as_str()).unwrap_or("").to_string();
                    let uri = it.get("uri")?.as_str()?.to_string();
                    let duration_ms = it.get("duration_ms").and_then(|d| d.as_u64()).unwrap_or(0) as u32;
                    Some(Track { title, artists, album, uri, duration_ms })
                })
                .collect();
            if !results.is_empty() {
                cache_search(&q, &results);
            }
            Ok(results)
        })();
        match outcome {
            Ok(results) => {
                let empty = results.is_empty();
                set_ui(|u| {
                    u.results = results;
                    u.busy = false;
                    u.message = if empty { "No songs found.".into() } else { String::new() };
                });
            }
            Err(msg) => {
                set_ui(|u| {
                    u.busy = false;
                    u.results = Vec::new();
                    u.message = msg;
                });
            }
        }
        tx.send(AppEvent::Spotify);
    });
}

/// Plays a search result on the active Spotify player (Premium required).
pub fn play(index: usize, client_id: &str, tx: EventSender) {
    let Some(track) = snapshot_ui().results.get(index).cloned() else { return };
    let client_id = client_id.trim().to_string();
    let title = track.title.clone();
    set_ui(|u| {
        u.busy = true;
        u.message = format!("Starting {}…", track.title);
    });
    tx.send(AppEvent::Spotify);
    net::spawn("spotify-play", move || {
        let outcome = (|| -> Result<(), String> {
            // Find a Spotify player already open (desktop app, phone, web).
            // (the token and HTTP client are handled by api_call)
            let (status, devices) = api_call(&client_id, "GET", &format!("{API}/me/player/devices"), None)?;
            if status != 200 {
                return Err(api_message(status, &devices));
            }
            let Some(device) = pick_device(&devices) else {
                return Err("No open Spotify player was found. Open Spotify on your PC or phone, then try again.".into());
            };
            let url = format!("{API}/me/player/play?device_id={}", net::url_encode(&device));
            let body = serde_json::json!({ "uris": [track.uri] }).to_string();
            let (status, value) = api_call(&client_id, "PUT", &url, Some(("application/json", &body)))?;
            if (200..300).contains(&status) {
                Ok(())
            } else {
                Err(api_message(status, &value))
            }
        })();
        match outcome {
            Ok(()) => set_ui(|u| {
                u.busy = false;
                u.message = format!("Playing {} — {}", title, u.results.iter().find(|t| t.title == title).map(|t| t.artists.as_str()).unwrap_or(""));
            }),
            Err(msg) => set_ui(|u| {
                u.busy = false;
                u.message = msg;
            }),
        }
        tx.send(AppEvent::Spotify);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_encoding_and_sha256_match_the_rfc_vectors() {
        assert_eq!(b64url(b""), "");
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64url(b"fo"), "Zm8");
        assert_eq!(b64url(b"foo"), "Zm9v");
        // RFC 7636 appendix B example verifier/challenge.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert_eq!(b64url(&sha256(verifier.as_bytes()).unwrap()), expected);
    }

    #[test]
    fn query_pairs_are_percent_decoded() {
        let pairs = query_pairs("code=abc%2F123&state=xyz&error_description=User%20said%20no");
        assert_eq!(pairs[0], ("code".into(), "abc/123".into()));
        assert_eq!(pairs[1], ("state".into(), "xyz".into()));
        assert_eq!(pairs[2].1, "User said no");
    }

    #[test]
    fn saved_refresh_tokens_are_sealed_on_disk() {
        let sealed = crate::clipboard::secret::seal("refresh-token-123").unwrap();
        let saved = Saved { refresh_token: sealed };
        let text = serde_json::to_string(&saved).unwrap();
        assert!(!text.contains("refresh-token-123"));
        let back: Saved = serde_json::from_str(&text).unwrap();
        assert_eq!(crate::clipboard::secret::unseal(&back.refresh_token).as_deref(), Some("refresh-token-123"));
    }

    #[test]
    fn quota_errors_are_told_apart_from_rate_limits_and_403s_explain_causes() {
        let quota = Some(serde_json::json!({"error": {"status": 429, "message": "Too many requests", "reason": "QUOTA_EXCEEDED"}}));
        assert_eq!(error_reason(&quota), "QUOTA_EXCEEDED");
        let limited = Some(serde_json::json!({"error": {"status": 429, "message": "Too many requests"}}));
        assert_eq!(error_reason(&limited), "");
        let refused = Some(serde_json::json!({"error": {"status": 403, "message": "Player command failed: Premium required"}}));
        let msg = api_message(403, &refused);
        assert!(msg.contains("Premium required"), "{msg}");
        assert!(msg.contains("allowlist"), "{msg}");
        let bare = api_message(403, &None);
        assert!(bare.contains("User Management allowlist") && bare.contains("Premium"), "{bare}");
    }

    #[test]
    fn playback_prefers_an_active_unrestricted_player() {
        let devices = Some(serde_json::json!({"devices": [
            {"id": "phone", "is_active": false, "restricted": false},
            {"id": "tv", "is_active": false, "restricted": true},
            {"id": "desktop", "is_active": true, "restricted": false}
        ]}));
        assert_eq!(pick_device(&devices).as_deref(), Some("desktop"));
        let idle = Some(serde_json::json!({"devices": [
            {"id": "tv", "is_active": true, "restricted": true},
            {"id": "phone", "is_active": false, "restricted": false}
        ]}));
        assert_eq!(pick_device(&idle).as_deref(), Some("phone"));
        assert_eq!(pick_device(&Some(serde_json::json!({"devices": []}))), None);
        assert_eq!(pick_device(&None), None);
    }

    #[test]
    fn search_results_are_cached_briefly_and_quota_blocks_further_calls() {
        // Unique key so this test can't collide with another.
        let track = Track { title: "Cache test".into(), uri: "spotify:track:test".into(), ..Track::default() };
        assert!(cached_search("quota cache probe").is_none());
        cache_search("quota cache probe", &[track.clone()]);
        assert_eq!(cached_search(" Quota Cache Probe ").unwrap(), vec![track]);

        assert!(quota_block().is_none());
        let msg = block_quota(Some(600));
        assert!(msg.contains("temporarily unavailable"), "{msg}");
        assert_eq!(quota_block().as_deref(), Some(msg.as_str()));
        // Tidy the shared state so later tests in this process start clear.
        if let Ok(mut q) = QUOTA.lock() {
            *q = None;
        }
        if let Ok(mut s) = SEARCHES.lock() {
            s.clear();
        }
    }
}
