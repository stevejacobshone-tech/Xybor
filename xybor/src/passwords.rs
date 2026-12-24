//! Xybor Passwords: local encrypted login vault (DPAPI-sealed files), an
//! on-island tab to save/copy/paste logins, and a localhost API for the
//! Xybor browser extension to look up and save passwords.

use std::ffi::c_void;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;

use crate::config::Rgba;
use crate::events::AppEvent;
use crate::i18n::tr;
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId};
use crate::popups::PopupKind;
use crate::ui::field::Field;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const PORT: u16 = 51974;
const TOKEN: &str = "xybor-pw-v1";
const MAX_LOGINS: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordAction {
    Focus,
    Copy(usize),
    Paste(usize),
    Delete(usize),
    Add,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Login {
    site: String,
    username: String,
    password: String,
}

#[derive(Clone, Debug)]
enum PendingKind {
    Fill { origin: String },
    Save { site: String, username: String, password: String },
}

static PENDING: Mutex<Option<(u64, PendingKind)>> = Mutex::new(None);
static RESULT: Mutex<Option<(u64, serde_json::Value)>> = Mutex::new(None);
static LAST_FILL: Mutex<Option<(String, u64)>> = Mutex::new(None);
static APP_TX: Mutex<Option<crate::events::EventSender>> = Mutex::new(None);

fn pending_request() -> Option<(u64, PendingKind)> {
    PENDING.lock().ok().and_then(|p| p.clone())
}

fn notify_app(kind: PopupKind) {
    if let Ok(tx) = APP_TX.lock() {
        if let Some(tx) = tx.as_ref() {
            tx.send(AppEvent::PasswordPrompt(kind));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Locked,
    Face,
    List,
    AddSite,
    AddUser,
    AddPass,
}

fn data_dir() -> PathBuf {
    crate::config::data_dir()
}

fn vault_path() -> PathBuf {
    data_dir().join("vault.dat")
}

fn seal_to(path: &PathBuf, text: &str) -> bool {
    let Some(s) = crate::clipboard::secret::seal(text) else { return false };
    fs::write(path, s).is_ok()
}

fn unseal_from(path: &PathBuf) -> Option<String> {
    let s = fs::read_to_string(path).ok()?;
    crate::clipboard::secret::unseal(s.trim())
}

fn load_logins() -> Vec<Login> {
    unseal_from(&vault_path())
        .and_then(|t| serde_json::from_str::<Vec<Login>>(&t).ok())
        .unwrap_or_default()
}

fn save_logins(list: &[Login]) -> bool {
    serde_json::to_string(list).is_ok_and(|t| seal_to(&vault_path(), &t))
}

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

// ---- Clipboard -----------------------------------------------------------------

#[link(name = "user32")]
unsafe extern "system" {
    fn OpenClipboard(hwnd: *mut c_void) -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, mem: *mut c_void) -> *mut c_void;
    fn CloseClipboard() -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
    fn GlobalLock(mem: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(mem: *mut c_void) -> i32;
}

fn set_clipboard(text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * 2;
    unsafe {
        let mem = GlobalAlloc(0x0002, bytes);
        if mem.is_null() {
            return false;
        }
        let ptr = GlobalLock(mem) as *mut u8;
        if ptr.is_null() {
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, ptr, bytes);
        GlobalUnlock(mem);
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        let ok = !SetClipboardData(13, mem).is_null(); // CF_UNICODETEXT
        CloseClipboard();
        ok
    }
}

// ---- Localhost API for the browser extension ----------------------------------

fn host_of(origin: &str) -> String {
    let s = origin.trim().to_lowercase();
    let host = s.split_once("://").map_or(s.as_str(), |(_, r)| r);
    let host = host.split(['/', '?', '#']).next().unwrap_or(host);
    let host = host.rsplit('@').next().unwrap_or(host);
    host.split(':').next().unwrap_or(host).trim_start_matches("www.").to_string()
}

fn site_key(site: &str) -> String {
    host_of(site).trim_end_matches(".lnk").to_string()
}

fn save_login(site: &str, username: &str, password: &str) -> bool {
    let mut list = load_logins();
    let host = site_key(site);
    if let Some(e) = list.iter_mut().find(|e| site_key(&e.site) == host && e.username == username) {
        e.password = password.to_string();
        e.site = site.to_string();
    } else if list.len() < MAX_LOGINS {
        list.push(Login { site: site.to_string(), username: username.to_string(), password: password.to_string() });
    } else {
        return false;
    }
    save_logins(&list)
}

pub fn check_pin(pin: &str) -> bool {
    let path = data_dir().join("pin.dat");
    !pin.is_empty() && unseal_from(&path).is_some_and(|p| p == pin)
}

/// Confirm or cancel the browser popup `id`: fill credentials or save a login.
pub fn resolve_browser_request(id: u64, confirm: bool, selected: usize) -> bool {
    let Some((pid, kind)) = pending_request() else { return false };
    if pid != id {
        return false;
    }
    match kind {
        PendingKind::Fill { origin } => {
            let host = host_of(&origin);
            if let Ok(mut last) = LAST_FILL.lock() {
                *last = Some((host.clone(), now_ms()));
            }
            let mut found: Vec<Login> = load_logins().into_iter().rev().filter(|l| site_key(&l.site) == host).collect();
            found.reverse();
            let picked = if found.is_empty() { None } else { Some(found[selected % found.len()].clone()) };
            let val = if confirm {
                match picked {
                    Some(l) => serde_json::json!({"ok": true, "site": l.site, "username": l.username, "password": l.password}),
                    None => serde_json::json!({"ok": false, "error": "No saved login for this site"}),
                }
            } else {
                serde_json::json!({"ok": false, "error": "Cancelled"})
            };
            if let Ok(mut r) = RESULT.lock() {
                *r = Some((id, val));
            }
        }
        PendingKind::Save { site, username, password } => {
            if confirm {
                let _ = save_login(&site, &username, &password);
            }
        }
    }
    if let Ok(mut pnd) = PENDING.lock() {
        *pnd = None;
    }
    true
}

fn http_json(stream: &mut TcpStream, status: &str, value: &serde_json::Value) {
    let body = value.to_string();
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: X-Xybor-Token, Content-Type\r\nAccess-Control-Allow-Methods: POST, OPTIONS\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

fn handle_api(mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = stream.read(&mut buf).unwrap_or(0);
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..pos]).into_owned();
            let len = head
                .lines()
                .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.trim().parse::<usize>().ok()))
                .unwrap_or(0);
            while raw.len() < pos + 4 + len {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
            }
            let body = &raw[pos + 4..(pos + 4 + len).min(raw.len())];
            let method = head.lines().next().and_then(|l| l.split_whitespace().next()).unwrap_or("");
            if method == "OPTIONS" {
                return http_json(&mut stream, "204 No Content", &serde_json::json!({}));
            }
            let token_ok = head.lines().any(|l| l.split_once(':').is_some_and(|(k, v)| k.trim().eq_ignore_ascii_case("x-xybor-token") && v.trim() == TOKEN));
            if !token_ok || method != "POST" {
                return http_json(&mut stream, "403 Forbidden", &serde_json::json!({"ok": false, "error": "forbidden"}));
            }
            let Ok(req) = serde_json::from_slice::<serde_json::Value>(body) else {
                return http_json(&mut stream, "400 Bad Request", &serde_json::json!({"ok": false, "error": "bad json"}));
            };
            let action = req.get("action").and_then(|a| a.as_str()).unwrap_or("");
            let origin = req.get("origin").and_then(|o| o.as_str()).unwrap_or("");
            // Xybor Island video mini-player window actions (browser extension).
            if let Some(reply) = crate::video::api(action, &req) {
                return http_json(&mut stream, "200 OK", &reply);
            }
            // Browser prompts are shown as small Xybor popups, not in the page.
            match action {
                "request_fill" => {
                    let host = host_of(origin);
                    if let Ok(last) = LAST_FILL.lock() {
                        if let Some((h, t)) = last.as_ref() {
                            if *h == host && now_ms().saturating_sub(*t) < 1800 {
                                return http_json(&mut stream, "200 OK", &serde_json::json!({"ok": true, "none": true}));
                            }
                        }
                    }
                    let mut logins: Vec<Login> = load_logins().into_iter().rev().filter(|l| site_key(&l.site) == host).collect();
                    logins.reverse();
                    if logins.is_empty() {
                        return http_json(&mut stream, "200 OK", &serde_json::json!({"ok": true, "none": true}));
                    }
                    let usernames: Vec<String> = logins.iter().map(|l| l.username.clone()).collect();
                    let id = now_ms().max(1);
                    *PENDING.lock().unwrap() = Some((id, PendingKind::Fill { origin: origin.to_string() }));
                    *RESULT.lock().unwrap() = None;
                    notify_app(PopupKind::BrowserFill { id, origin: origin.to_string(), usernames, selected: 0 });
                    return http_json(&mut stream, "200 OK", &serde_json::json!({"ok": true, "id": id}));
                }
                "request_result" => {
                    let id = req.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
                    let got = RESULT.lock().ok().and_then(|r| r.clone()).filter(|(i, _)| *i == id).map(|(_, v)| v);
                    return http_json(&mut stream, "200 OK", &got.unwrap_or_else(|| serde_json::json!({"ok": true, "pending": true})));
                }
                "request_save" => {
                    let username = req.get("username").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                    let password = req.get("password").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let host = host_of(origin);
                    if host.is_empty() || password.is_empty() {
                        return http_json(&mut stream, "200 OK", &serde_json::json!({"ok": false, "error": "missing site or password"}));
                    }
                    let list = load_logins();
                    if list.iter().any(|l| site_key(&l.site) == host && l.username == username && l.password == password) {
                        return http_json(&mut stream, "200 OK", &serde_json::json!({"ok": true, "same": true}));
                    }
                    let site = req.get("site").and_then(|s| s.as_str()).filter(|s| !s.trim().is_empty()).map(|s| s.trim().to_string()).unwrap_or_else(|| host.clone());
                    let id = now_ms().max(1);
                    *PENDING.lock().unwrap() = Some((id, PendingKind::Save { site: site.clone(), username: username.clone(), password }));
                    *RESULT.lock().unwrap() = None;
                    notify_app(PopupKind::BrowserSave { id, site, username });
                    return http_json(&mut stream, "200 OK", &serde_json::json!({"ok": true, "queued": true}));
                }
                _ => {}
            }
            let list = load_logins();
            match action {
                "lookup" => {
                    let host = host_of(origin);
                    let found = list.iter().rev().find(|l| {
                        let key = site_key(&l.site);
                        !host.is_empty() && !key.is_empty() && key == host
                    });
                    match found {
                        Some(l) => http_json(&mut stream, "200 OK", &serde_json::json!({"ok": true, "site": l.site, "username": l.username, "password": l.password})),
                        None => http_json(&mut stream, "200 OK", &serde_json::json!({"ok": false, "error": "no saved login for this site"})),
                    }
                }
                "save" => {
                    let username = req.get("username").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                    let password = req.get("password").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let host = host_of(origin);
                    if host.is_empty() || password.is_empty() {
                        return http_json(&mut stream, "200 OK", &serde_json::json!({"ok": false, "error": "missing site or password"}));
                    }
                    let site = req.get("site").and_then(|s| s.as_str()).filter(|s| !s.trim().is_empty()).map(|s| s.trim().to_string()).unwrap_or_else(|| host.clone());
                    if save_login(&site, &username, &password) {
                        http_json(&mut stream, "200 OK", &serde_json::json!({"ok": true}));
                    } else {
                        http_json(&mut stream, "500 Internal Server Error", &serde_json::json!({"ok": false, "error": "couldn't save vault"}));
                    }
                }
                "list" => {
                    let sites: Vec<serde_json::Value> = list.iter().map(|l| serde_json::json!({"site": l.site, "username": l.username})).collect();
                    http_json(&mut stream, "200 OK", &serde_json::json!({"ok": true, "logins": sites}));
                }
                _ => http_json(&mut stream, "400 Bad Request", &serde_json::json!({"ok": false, "error": "unknown action"})),
            }
            return;
        }
        if raw.len() > 64 * 1024 {
            break;
        }
    }
    http_json(&mut stream, "400 Bad Request", &serde_json::json!({"ok": false, "error": "bad request"}));
}

/// Binds the extension API port even while old connections are in TIME_WAIT.
fn bind_api() -> Option<TcpListener> {
    #[repr(C)]
    struct SockAddrIn {
        family: u16,
        port: u16,
        addr: u32,
        zero: [u8; 8],
    }
    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn WSAStartup(version: u16, data: *mut u8) -> i32;
        fn socket(af: i32, ty: i32, protocol: i32) -> usize;
        fn setsockopt(s: usize, level: i32, optname: i32, optval: *const u8, optlen: i32) -> i32;
        fn bind(s: usize, name: *const SockAddrIn, namelen: i32) -> i32;
        fn listen(s: usize, backlog: i32) -> i32;
        fn closesocket(s: usize) -> i32;
        fn htons(v: u16) -> u16;
        fn SetHandleInformation(h: *mut c_void, mask: u32, flags: u32) -> i32;
    }
    use std::os::windows::io::FromRawSocket;
    unsafe {
        let mut data = [0u64; 64];
        let _ = WSAStartup(0x0202, data.as_mut_ptr() as *mut u8);
        let s = socket(2, 1, 6); // AF_INET, SOCK_STREAM, IPPROTO_TCP
        if s == 0 || s == usize::MAX {
            return None;
        }
        // Never let helper/child processes inherit the listening socket.
        let _ = SetHandleInformation(s as *mut c_void, 1, 0);
        let yes: i32 = 1;
        let _ = setsockopt(s, 0xFFFF, 4, (&yes as *const i32).cast(), 4); // SOL_SOCKET, SO_REUSEADDR
        let sa = SockAddrIn { family: 2, port: htons(PORT), addr: u32::from_ne_bytes([127, 0, 0, 1]), zero: [0; 8] };
        if bind(s, &sa, std::mem::size_of::<SockAddrIn>() as i32) != 0 || listen(s, 64) != 0 {
            let _ = closesocket(s);
            return None;
        }
        Some(TcpListener::from_raw_socket(s as _))
    }
}

/// Starts the localhost API for the Xybor browser extension (once).
pub fn start_api(tx: crate::events::EventSender) {
    if let Ok(mut slot) = APP_TX.lock() {
        *slot = Some(tx);
    }
    let spawned = std::thread::Builder::new().name("xybor-pw-api".into()).spawn(|| {
        let listener = loop {
            if let Some(l) = bind_api() {
                break l;
            }
            std::thread::sleep(Duration::from_millis(300));
        };
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || handle_api(stream));
        }
    });
    if let Err(e) = spawned {
        crate::log::debug(&format!("passwords API thread failed: {e}"));
    }
}

// ---- Island panel ---------------------------------------------------------------

pub struct PasswordsPanel {
    mode: Mode,
    field: Field,
    entries: Vec<Login>,
    add: Login,
    message: String,
    unlocked_at: u64,
    face_hello: bool,
}

impl PasswordsPanel {
    pub fn new() -> Self {
        Self {
            mode: Mode::Locked,
            field: Field::default(),
            entries: Vec::new(),
            add: Login { site: String::new(), username: String::new(), password: String::new() },
            message: String::new(),
            unlocked_at: 0,
            face_hello: false,
        }
    }

    fn lock(&mut self) {
        self.entries.clear();
        self.field.text.clear();
        self.field.release();
        self.message.clear();
        self.unlocked_at = 0;
        self.mode = Mode::Locked;
    }

    fn save_add(&mut self) {
        if self.add.site.trim().is_empty() || self.add.password.is_empty() {
            self.message = tr("Site and password are required").into();
            self.mode = Mode::List;
            return;
        }
        self.entries = load_logins();
        let host = site_key(&self.add.site);
        if let Some(e) = self.entries.iter_mut().find(|e| site_key(&e.site) == host && e.username == self.add.username) {
            e.password = self.add.password.clone();
            e.site = self.add.site.trim().to_string();
        } else if self.entries.len() < MAX_LOGINS {
            self.entries.push(Login { site: self.add.site.trim().to_string(), username: self.add.username.clone(), password: self.add.password.clone() });
        }
        if save_logins(&self.entries) {
            self.message = format!("{} {}", tr("Saved"), self.add.site.trim());
        } else {
            self.message = tr("Couldn't save vault").into();
        }
        self.add = Login { site: String::new(), username: String::new(), password: String::new() };
        self.mode = Mode::List;
        self.field.text.clear();
    }

    fn draw_field_box(&self, p: &mut Painter, area: RectF, hint: &str, mask: bool) {
        let theme = p.theme.clone();
        let box_r = RectF { x: area.x + 8.0, y: area.y + 58.0, w: area.w - 16.0, h: 34.0 };
        p.round_rect(box_r, 17.0, Rgba(theme.text.0, theme.text.1, theme.text.2, if self.field.active() { 0x2C } else { 0x18 }));
        if mask && !self.field.text.is_empty() {
            let bullets = "•".repeat(self.field.text.chars().count());
            p.text(&bullets, RectF { x: box_r.x + 14.0, y: box_r.y + 6.0, w: box_r.w - 28.0, h: 22.0 }, &TextStyle { size: 15.0, color: theme.text, ..TextStyle::default() });
        } else {
            self.field.draw(p, RectF { x: box_r.x + 14.0, y: box_r.y + 6.0, w: box_r.w - 28.0, h: 22.0 }, hint, 13.0);
        }
    }

    fn draw_list(&self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let dim = |a: u8| Rgba(theme.text.0, theme.text.1, theme.text.2, a);
        p.text(&format!("{} ({} {})", tr("Passwords"), self.entries.len(), tr("saved")), RectF { x: area.x + 6.0, y: area.y, w: area.w - 12.0, h: 22.0 }, &TextStyle { size: 14.0, weight: 700, color: theme.text, ..TextStyle::default() });
        let max_rows = 4usize;
        if self.entries.is_empty() {
            p.text(tr("No passwords yet — click Add to save your first login."), RectF { x: area.x + 8.0, y: area.y + 34.0, w: area.w - 16.0, h: 22.0 }, &TextStyle { size: 12.0, color: theme.subtext, ..TextStyle::default() });
        }
        for (i, e) in self.entries.iter().rev().take(max_rows).enumerate() {
            let idx = self.entries.len() - 1 - i;
            let row = RectF { x: area.x, y: area.y + 28.0 + i as f32 * 30.0, w: area.w, h: 26.0 };
            p.round_rect(row, 10.0, dim(0x14));
            p.icon('\u{E8D7}', RectF { x: row.x + 8.0, y: row.y + 5.0, w: 16.0, h: 16.0 }, 11.0, theme.accent);
            p.text(&e.site, RectF { x: row.x + 30.0, y: row.y + 4.0, w: (row.w * 0.26).max(52.0), h: 18.0 }, &TextStyle { size: 12.0, weight: 600, color: theme.text, ..TextStyle::default() });
            p.text(&e.username, RectF { x: row.x + 34.0 + (row.w * 0.26).max(52.0), y: row.y + 4.0, w: (row.w * 0.20).max(44.0), h: 18.0 }, &TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() });
            let del = RectF { x: row.x + row.w - 156.0, y: row.y + 3.0, w: 48.0, h: 20.0 };
            let copy = RectF { x: row.x + row.w - 104.0, y: row.y + 3.0, w: 46.0, h: 20.0 };
            let paste = RectF { x: row.x + row.w - 52.0, y: row.y + 3.0, w: 46.0, h: 20.0 };
            p.round_rect(del, 10.0, dim(0x22));
            p.text(tr("Delete"), del, &TextStyle { size: 10.0, weight: 600, color: Rgba(0xFF, 0x7A, 0x7A, 0xFF), align: Align::Center, ..TextStyle::default() });
            p.round_rect(copy, 10.0, dim(0x22));
            p.text(tr("Copy"), copy, &TextStyle { size: 10.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() });
            p.round_rect(paste, 10.0, dim(0x2A));
            p.text(tr("Paste"), paste, &TextStyle { size: 10.0, weight: 600, color: theme.accent, align: Align::Center, ..TextStyle::default() });
            hits.push(HitRegion { rect: del, action: Action::Passwords(PasswordAction::Delete(idx)), drag: false });
            hits.push(HitRegion { rect: copy, action: Action::Passwords(PasswordAction::Copy(idx)), drag: false });
            hits.push(HitRegion { rect: paste, action: Action::Passwords(PasswordAction::Paste(idx)), drag: false });
        }
        let add = RectF { x: area.x + 8.0, y: area.y + area.h - 30.0, w: 76.0, h: 26.0 };
        p.round_rect(add, 13.0, theme.accent);
        p.text(tr("Add"), add, &TextStyle { size: 11.5, weight: 700, color: Rgba(0x10, 0x10, 0x12, 0xFF), align: Align::Center, ..TextStyle::default() });
        hits.push(HitRegion { rect: add, action: Action::Passwords(PasswordAction::Add), drag: false });
        if !self.message.is_empty() {
            p.text(&self.message, RectF { x: area.x + 96.0, y: area.y + area.h - 26.0, w: area.w - 104.0, h: 20.0 }, &TextStyle { size: 11.5, color: theme.subtext, align: Align::Right, ..TextStyle::default() });
        }
    }
}

impl Panel for PasswordsPanel {
    fn id(&self) -> PanelId {
        PanelId::Passwords
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        if self.mode == Mode::Face
            && let AppEvent::BiometricTab { ok } = e
        {
            if *ok {
                self.entries = load_logins();
                self.unlocked_at = now_ms();
                self.message.clear();
                self.mode = Mode::List;
            } else {
                self.mode = Mode::Locked;
                self.field.text.clear();
                self.message = tr("Face not recognised — enter master PIN").into();
                self.field.focus(ctx.hwnd);
            }
            return true;
        }
        false
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.entries.clear();
        self.field.text.clear();
        self.message.clear();
        self.unlocked_at = 0;
        if let Some(method) = crate::biometrics::default_method() {
            self.face_hello = method == crate::biometrics::Method::Hello;
            self.mode = Mode::Face;
            self.field.release();
            crate::biometrics::start_tab_verify(method, ctx.tx.clone());
        } else {
            self.mode = Mode::Locked;
            self.field.focus(ctx.hwnd);
        }
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.lock();
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        if self.mode == Mode::List && now_ms().saturating_sub(self.unlocked_at) > 60_000 {
            self.lock();
            self.mode = Mode::Locked;
        }
        let theme = p.theme.clone();
        if self.mode == Mode::List {
            return self.draw_list(p, area, hits);
        }
        if self.mode == Mode::Face {
            let title = if self.face_hello { tr("Windows Hello") } else { tr("Face ID") };
            let detail = if self.face_hello { tr("Follow the Windows prompt — or press Esc for PIN") } else { tr("Look at the camera and blink — press Esc for PIN") };
            p.text(title, RectF { x: area.x + 8.0, y: area.y + 8.0, w: area.w - 16.0, h: 26.0 }, &TextStyle { size: 17.0, weight: 700, color: theme.text, ..TextStyle::default() });
            p.text(detail, RectF { x: area.x + 8.0, y: area.y + 38.0, w: area.w - 16.0, h: 22.0 }, &TextStyle { size: 12.5, color: theme.accent, ..TextStyle::default() });
            if !self.message.is_empty() {
                p.text(&self.message, RectF { x: area.x + 8.0, y: area.y + 66.0, w: area.w - 16.0, h: 20.0 }, &TextStyle { size: 12.0, color: theme.subtext, ..TextStyle::default() });
            }
            return;
        }
        let (title, hint, mask) = match self.mode {
            Mode::Locked => (tr("Xybor Passwords"), tr("Enter master PIN"), true),
            Mode::Face => ("", "", false),
            Mode::AddSite => (tr("Add login — site"), tr("Site, e.g. github.com"), false),
            Mode::AddUser => (tr("Add login — username"), tr("Username or email"), false),
            Mode::AddPass => (tr("Add login — password"), tr("Password"), true),
            Mode::List => ("", "", false),
        };
        p.text(title, RectF { x: area.x + 8.0, y: area.y + 8.0, w: area.w - 16.0, h: 26.0 }, &TextStyle { size: 17.0, weight: 700, color: theme.text, ..TextStyle::default() });
        if self.mode == Mode::Locked {
            p.text(tr("Locked — enter your master PIN to view saved logins"), RectF { x: area.x + 8.0, y: area.y + 34.0, w: area.w - 16.0, h: 18.0 }, &TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() });
        }
        self.draw_field_box(p, area, hint, mask);
        hits.push(HitRegion { rect: RectF { x: area.x + 8.0, y: area.y + 58.0, w: area.w - 16.0, h: 34.0 }, action: Action::Passwords(PasswordAction::Focus), drag: false });
        if !self.message.is_empty() {
            p.text(&self.message, RectF { x: area.x + 8.0, y: area.y + 98.0, w: area.w - 16.0, h: 20.0 }, &TextStyle { size: 12.0, color: theme.accent, ..TextStyle::default() });
        }
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Passwords(a) = a else { return false };
        match a {
            PasswordAction::Focus => {
                self.field.focus(ctx.hwnd);
                true
            }
            PasswordAction::Add => {
                if self.mode != Mode::List {
                    return true;
                }
                self.mode = Mode::AddSite;
                self.add = Login { site: String::new(), username: String::new(), password: String::new() };
                self.field.text.clear();
                self.field.focus(ctx.hwnd);
                true
            }
            PasswordAction::Copy(i) => {
                if self.mode != Mode::List {
                    return true;
                }
                self.unlocked_at = now_ms();
                if let Some(e) = self.entries.get(*i) {
                    if set_clipboard(&e.password) {
                        self.message = format!("{} {}", tr("Copied password for"), e.site);
                    }
                }
                true
            }
            PasswordAction::Paste(i) => {
                if self.mode != Mode::List {
                    return true;
                }
                self.unlocked_at = now_ms();
                let Some(e) = self.entries.get(*i).cloned() else { return false };
                if set_clipboard(&e.password) {
                    self.field.release();
                    ctx.tx.send(AppEvent::CloseIsland);
                    crate::net::spawn("password-paste", move || {
                        std::thread::sleep(Duration::from_millis(140));
                        crate::clipboard::watch::send_paste();
                    });
                    self.message = format!("{} {}", tr("Pasted password for"), e.site);
                }
                true
            }
            PasswordAction::Delete(i) => {
                if self.mode != Mode::List {
                    return true;
                }
                self.unlocked_at = now_ms();
                if *i < self.entries.len() {
                    let removed = self.entries.remove(*i);
                    if save_logins(&self.entries) {
                        self.message = format!("{} {}", tr("Deleted password for"), removed.site);
                    } else {
                        self.entries = load_logins();
                        self.message = tr("Couldn't save vault").into();
                    }
                }
                true
            }
        }
    }

    fn on_char(&mut self, c: char, ctx: &mut Ctx) -> bool {
        if self.mode == Mode::List {
            return false;
        }
        if self.mode == Mode::Face {
            if c == '\u{1b}' {
                self.mode = Mode::Locked;
                self.message.clear();
                self.field.text.clear();
                self.field.focus(ctx.hwnd);
            }
            return true;
        }
        match c {
            '\r' => {
                let text = self.field.text.trim().to_string();
                self.field.text.clear();
                if self.mode == Mode::Locked {
                    if check_pin(&text) {
                        self.entries = load_logins();
                        self.message.clear();
                        self.unlocked_at = now_ms();
                        self.mode = Mode::List;
                        self.field.release();
                    } else {
                        self.message = tr("Wrong PIN").into();
                    }
                    return true;
                }
                match self.mode {
                    Mode::Locked | Mode::Face | Mode::List => {}
                    Mode::AddSite => {
                        if text.is_empty() {
                            self.message = tr("Enter a site").into();
                        } else {
                            self.add.site = text;
                            self.mode = Mode::AddUser;
                        }
                    }
                    Mode::AddUser => {
                        self.add.username = text;
                        self.mode = Mode::AddPass;
                    }
                    Mode::AddPass => {
                        self.add.password = text;
                        self.save_add();
                        self.field.release();
                    }
                }
                true
            }
            '\u{1b}' => {
                if self.mode == Mode::Locked {
                    self.lock();
                    ctx.tx.send(AppEvent::CloseIsland);
                } else if matches!(self.mode, Mode::AddSite | Mode::AddUser | Mode::AddPass) {
                    self.mode = Mode::List;
                    self.message.clear();
                    self.field.release();
                }
                true
            }
            c => {
                self.field.type_char(c);
                true
            }
        }
    }

    fn on_key(&mut self, _key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        false
    }

    fn holds_open(&self) -> bool {
        self.mode != Mode::List && self.field.has_keyboard()
    }

    fn tick_ms(&self) -> Option<u32> {
        (self.mode == Mode::List).then_some(1000)
    }
}
