//! Home: analog clock, compact music controls and four quick-launch app tiles.
//!
//! Everything is drawn on the island's surface with `Painter`, like the other
//! tabs. By default the quick launcher shows Arke (when installed, otherwise
//! File Explorer), Chrome, Spotify (or another installed music app) and
//! Settings, with their real Windows icons. `[home] links` in config.toml
//! overrides those defaults with up to four custom tiles.

use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount64};

use crate::config::{Config, HomeLink, Rgba};
use crate::events::{AppEvent, EventSender};
use crate::i18n::tr;
use crate::layout::RectF;
use crate::music::lyrics::{LyricLine, TrackQuery, fetch, live_singing};
use crate::music::session::MusicService;
use crate::music::timeline::estimate_position;
use crate::music::{MediaSnapshot, MusicAction};
use crate::panels::{Ctx, Live, Panel, PanelId};
use crate::render::device::RenderDevice;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

/// Things a click on the Home tab can ask for.
#[derive(Clone, Debug, PartialEq)]
pub enum HomeAction {
    /// Open quick-launch entry `i` (app, shortcut, URI or web address).
    Open(usize),
    /// Pin/unpin the lyrics island over full-screen apps.
    Pin,
}

/// The four tiles of the default quick launcher.
const MAX_TILES: usize = 4;
const GAP: f32 = 10.0;
const PAD: f32 = 12.0;
const TILE_BG: u8 = 0x12;
const TILE_BTN: u8 = 0x1C;
/// Icons are fetched at 64 px and drawn at about 30 DIP.
const ICON_PX: i32 = 64;
const GLYPH_MUSIC: char = '\u{E8D6}';
const GLYPH_PLAY: char = '\u{E768}';
const GLYPH_PAUSE: char = '\u{E769}';
const GLYPH_PREV: char = '\u{E892}';
const GLYPH_NEXT: char = '\u{E893}';
const GLYPH_FOLDER: char = '\u{E8B7}';
const GLYPH_GLOBE: char = '\u{E774}';
const GLYPH_SETTINGS: char = '\u{E713}';
const GLYPH_PIN: char = '\u{E718}';
const GLYPH_MAIL: char = '\u{E715}';
const GLYPH_CALENDAR: char = '\u{E787}';
const GLYPH_CODE: char = '\u{E943}';
const GLYPH_BROWSER: char = '\u{E774}';

const PALETTE: [Rgba; 6] = [
    Rgba(0x2B, 0xE4, 0xEA, 0xFF),
    Rgba(0x8A, 0x3F, 0xFC, 0xFF),
    Rgba(0xFF, 0x5E, 0x8A, 0xFF),
    Rgba(0xFF, 0xB0, 0x2E, 0xFF),
    Rgba(0x34, 0xC7, 0x59, 0xFF),
    Rgba(0x4C, 0x9A, 0xFF, 0xFF),
];

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

fn v(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

fn fmt_time(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Points round a circle, clockwise from the top.
fn ring(cx: f32, cy: f32, r: f32) -> Vec<Vector2> {
    const STEPS: usize = 72;
    (0..=STEPS)
        .map(|i| {
            let a = TAU * i as f32 / STEPS as f32;
            v(cx + r * a.sin(), cy - r * a.cos())
        })
        .collect()
}

fn style(size: f32, weight: u16, color: Rgba) -> TextStyle {
    TextStyle { size, weight, color, ..TextStyle::default() }
}

/// Black or white, whichever reads better on the accent.
fn on_accent(c: Rgba) -> Rgba {
    let light = 0.299 * f32::from(c.0) + 0.587 * f32::from(c.1) + 0.114 * f32::from(c.2);
    if light > 140.0 { Rgba(0x10, 0x10, 0x12, 0xFF) } else { Rgba(0xFF, 0xFF, 0xFF, 0xFF) }
}

/// Known sites/apps get a fitting glyph and colour; shown only when a real
/// icon can't be read (or for a web link with no icon).
fn known_glyph(name: &str) -> Option<(char, Rgba)> {
    let n = name.to_ascii_lowercase();
    if n.contains("spotify") {
        Some((GLYPH_MUSIC, Rgba(0x1D, 0xB9, 0x54, 0xFF)))
    } else if n.contains("gmail") || n.contains("mail") {
        Some((GLYPH_MAIL, Rgba(0xEA, 0x43, 0x35, 0xFF)))
    } else if n.contains("calendar") {
        Some((GLYPH_CALENDAR, Rgba(0x4C, 0x9A, 0xFF, 0xFF)))
    } else if n.contains("youtube") {
        Some((GLYPH_PLAY, Rgba(0xFF, 0x3D, 0x3D, 0xFF)))
    } else if n.contains("github") {
        Some((GLYPH_CODE, Rgba(0xC9, 0xD1, 0xD9, 0xFF)))
    } else if n.contains("chatgpt") || n.contains("gpt") {
        Some(('\u{E99A}', Rgba(0x10, 0xA3, 0x7F, 0xFF)))
    } else if n.contains("claude") {
        Some(('\u{E99A}', Rgba(0xD9, 0x77, 0x57, 0xFF)))
    } else if n.contains("copilot") {
        Some(('\u{E99A}', Rgba(0x2B, 0xE4, 0xEA, 0xFF)))
    } else if n.contains("gemini") {
        Some(('\u{E99A}', Rgba(0x8A, 0x3F, 0xFC, 0xFF)))
    } else if crate::ai::looks_like_assistant(name) {
        Some(('\u{E99A}', PALETTE[1]))
    } else if n.contains("explorer") {
        Some((GLYPH_FOLDER, Rgba(0xFF, 0xC8, 0x3D, 0xFF)))
    } else if n.contains("chrome") || n.contains("browser") {
        Some((GLYPH_BROWSER, Rgba(0x4C, 0x9A, 0xFF, 0xFF)))
    } else if n.contains("settings") {
        Some((GLYPH_SETTINGS, Rgba(0xC9, 0xD1, 0xD9, 0xFF)))
    } else if n.contains("music") || n.contains("itunes") {
        Some((GLYPH_MUSIC, Rgba(0xFA, 0x57, 0x5C, 0xFF)))
    } else {
        None
    }
}

fn open_target(target: &str) {
    let t = target.trim();
    if t.is_empty() {
        return;
    }
    let uri = t.starts_with("http://")
        || t.starts_with("https://")
        || t.starts_with("mailto:")
        || t.starts_with("spotify:")
        || t.starts_with("ms-");
    if t.starts_with("shell:") {
        // AppsFolder entries must be invoked through the shell item API.
        if !crate::taskbar::pins::invoke_item(t) {
            open_uri(t);
        }
    } else if uri || !Path::new(t).exists() {
        open_uri(t);
    } else if !crate::taskbar::pins::launch(t) {
        open_uri(t);
    }
}

fn open_uri(target: &str) {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    unsafe {
        ShellExecuteW(None, windows::core::w!("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL);
    }
}

/// A quick-launch entry as resolved from config or the adaptive defaults,
/// before its icon is read from the shell.
#[derive(Clone, Debug, PartialEq)]
struct RawLink {
    name: String,
    target: String,
    /// Where the shell icon comes from (a `.lnk`, `.exe` or `shell:` path).
    icon: Option<String>,
    /// Shown when no real icon could be read.
    glyph: char,
    colour: Rgba,
}

/// One tile as drawn: its text, what it opens and its decoded icon.
struct Entry {
    name: String,
    target: String,
    icon: Option<ID2D1Bitmap1>,
    glyph: char,
    colour: Rgba,
}

fn pinned_path(cfg: &Config, needles: &[&str]) -> Option<String> {
    let mut pins: Vec<&String> = cfg.taskbar.pinned.as_deref().unwrap_or(&[]).iter().collect();
    // The plain taskbar pins are preferred over per-profile browser pins.
    pins.sort_by_key(|p| !p.to_ascii_lowercase().contains("\\taskbar\\"));
    for needle in needles {
        if let Some(p) = pins.iter().find(|p| {
            let file = Path::new(p).file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
            file.contains(needle)
        }) {
            return Some((*p).clone());
        }
    }
    None
}

fn first_existing(paths: &[PathBuf]) -> Option<String> {
    paths.iter().find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}

fn system_dir() -> PathBuf {
    std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

fn settings_exe() -> String {
    system_dir().join(r"ImmersiveControlPanel\SystemSettings.exe").to_string_lossy().into_owned()
}

fn chrome_exe() -> Option<String> {
    let mut paths = Vec::new();
    for key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(key) {
            paths.push(PathBuf::from(root).join(r"Google\Chrome\Application\chrome.exe"));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        paths.push(PathBuf::from(local).join(r"Google\Chrome\Application\chrome.exe"));
    }
    first_existing(&paths)
}

fn spotify_exe() -> Option<String> {
    let mut paths = Vec::new();
    if let Some(roaming) = std::env::var_os("APPDATA") {
        paths.push(PathBuf::from(roaming).join(r"Spotify\Spotify.exe"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local = PathBuf::from(local);
        paths.push(local.join(r"Microsoft\WindowsApps\Spotify.exe"));
        paths.push(local.join(r"Programs\Spotify\Spotify.exe"));
    }
    first_existing(&paths)
}

fn music_app(cfg: &Config) -> RawLink {
    #[derive(Clone, Copy)]
    struct Kind {
        needles: &'static [&'static str],
        name: &'static str,
        glyph: char,
        colour: Rgba,
    }
    let kinds = [
        Kind { needles: &["spotify"], name: "Spotify", glyph: GLYPH_MUSIC, colour: Rgba(0x1D, 0xB9, 0x54, 0xFF) },
        Kind { needles: &["apple music", "itunes"], name: "Apple Music", glyph: GLYPH_MUSIC, colour: Rgba(0xFA, 0x57, 0x5C, 0xFF) },
        Kind { needles: &["youtube music"], name: "YouTube Music", glyph: GLYPH_PLAY, colour: Rgba(0xFF, 0x3D, 0x3D, 0xFF) },
        Kind { needles: &["music"], name: "Music", glyph: GLYPH_MUSIC, colour: Rgba(0xFA, 0x57, 0x5C, 0xFF) },
    ];
    for k in kinds {
        if let Some(path) = pinned_path(cfg, k.needles) {
            return RawLink { name: k.name.to_string(), target: path.clone(), icon: Some(path), glyph: k.glyph, colour: k.colour };
        }
    }
    // No pinned music app: the usual install paths, then the spotify: scheme.
    if let Some(exe) = spotify_exe() {
        return RawLink { name: "Spotify".to_string(), target: exe.clone(), icon: Some(exe), glyph: GLYPH_MUSIC, colour: Rgba(0x1D, 0xB9, 0x54, 0xFF) };
    }
    let itunes = [
        std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join(r"iTunes\iTunes.exe")),
        std::env::var_os("ProgramFiles(x86)").map(|p| PathBuf::from(p).join(r"iTunes\iTunes.exe")),
    ];
    let itunes: Vec<PathBuf> = itunes.into_iter().flatten().collect();
    if let Some(exe) = first_existing(&itunes) {
        return RawLink { name: "iTunes".to_string(), target: exe.clone(), icon: Some(exe), glyph: GLYPH_MUSIC, colour: Rgba(0xFA, 0x57, 0x5C, 0xFF) };
    }
    let aumid = r"shell:AppsFolder\AppleInc.AppleMusicWin_nzyj5cx40ttqa!App";
    RawLink { name: "Spotify".to_string(), target: "spotify:".to_string(), icon: Some(aumid.to_string()), glyph: GLYPH_MUSIC, colour: Rgba(0x1D, 0xB9, 0x54, 0xFF) }
}

/// Apps Windows lists (name, AppUserModelID), read once from the shell.
fn installed_apps() -> Vec<(String, String)> {
    use std::sync::Mutex;
    static APPS: Mutex<Option<Vec<(String, String)>>> = Mutex::new(None);
    if let Ok(mut cache) = APPS.lock() {
        if let Some(list) = cache.as_ref() {
            return list.clone();
        }
        let list = crate::search::shell::app_list();
        if !list.is_empty() {
            *cache = Some(list.clone());
        }
        return list;
    }
    Vec::new()
}

/// A found AI app candidate: (rank, name, target, icon source). Lower rank
/// is preferred, with ChatGPT (GPT) first.
type AiCandidate = (u8, String, String, String);

fn ai_rank(name: &str) -> Option<u8> {
    let n = name.to_ascii_lowercase();
    if !crate::ai::looks_like_assistant(name) {
        return None;
    }
    if n.contains("chatgpt") {
        Some(0)
    } else if n.contains("gpt") {
        Some(1)
    } else if n.contains("claude") {
        Some(2)
    } else if n.contains("copilot") {
        Some(3)
    } else if n.contains("gemini") {
        Some(4)
    } else if n.contains("perplexity") {
        Some(5)
    } else if n.contains("deepseek") {
        Some(6)
    } else if n.contains("grok") {
        Some(7)
    } else {
        Some(8)
    }
}

/// The best installed AI app tile: pinned AI shortcuts and apps in Windows'
/// Applications folder, ChatGPT (GPT) first, then the other assistants.
fn best_ai_app(cfg: &Config, apps: &[(String, String)]) -> Option<AiCandidate> {
    let mut candidates: Vec<(u8, u8, AiCandidate)> = Vec::new();
    // Pinned AI shortcuts (taskbar pins first).
    let mut pins: Vec<&String> = cfg.taskbar.pinned.as_deref().unwrap_or(&[]).iter().collect();
    pins.sort_by_key(|p| !p.to_ascii_lowercase().contains("\\taskbar\\"));
    for pin in pins {
        let stem = Path::new(pin).file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if let Some(rank) = ai_rank(stem) {
            candidates.push((rank, 0, (rank, stem.to_string(), pin.clone(), pin.clone())));
        }
    }
    // Installed Start apps (Applications folder).
    for (name, id) in apps {
        if crate::taskbar::pins::valid_app_id(id)
            && let Some(rank) = ai_rank(name)
        {
            let shell = format!(r"shell:AppsFolder\{id}");
            candidates.push((rank, 1, (rank, name.clone(), shell.clone(), shell)));
        }
    }
    candidates.sort_by(|a, b| (a.0, a.1, a.2.1.to_ascii_lowercase()).cmp(&(b.0, b.1, b.2.1.to_ascii_lowercase())));
    candidates.into_iter().next().map(|(_, _, c)| c)
}

/// The four adaptive defaults: [Arke or File Explorer], [Chrome], [music
/// app], [best installed AI app, or Settings if none].
fn default_links(cfg: &Config, apps: &[(String, String)]) -> Vec<RawLink> {
    let mut out = Vec::new();
    // 1. Arke if the user has it pinned; otherwise File Explorer.
    if let Some(arke) = pinned_path(cfg, &["arke"]) {
        out.push(RawLink { name: "Arke".to_string(), target: arke.clone(), icon: Some(arke), glyph: 'A', colour: PALETTE[1] });
    } else {
        let explorer = system_dir().join("explorer.exe").to_string_lossy().into_owned();
        out.push(RawLink { name: tr("File Explorer").to_string(), target: explorer.clone(), icon: Some(explorer), glyph: GLYPH_FOLDER, colour: Rgba(0xFF, 0xC8, 0x3D, 0xFF) });
    }
    // 2. Chrome: the pinned shortcut when there is one, else its usual path.
    let chrome = pinned_path(cfg, &["google chrome"]).or_else(|| pinned_path(cfg, &["chrome"]));
    let chrome = chrome.or_else(chrome_exe);
    if let Some(path) = chrome {
        out.push(RawLink { name: "Chrome".to_string(), target: path.clone(), icon: Some(path), glyph: GLYPH_BROWSER, colour: Rgba(0x4C, 0x9A, 0xFF, 0xFF) });
    } else {
        out.push(RawLink { name: "Chrome".to_string(), target: "chrome.exe".to_string(), icon: None, glyph: GLYPH_BROWSER, colour: Rgba(0x4C, 0x9A, 0xFF, 0xFF) });
    }
    // 3. Spotify/a music app.
    out.push(music_app(cfg));
    // 4. The best installed AI app (ChatGPT/GPT first); Settings if none.
    if let Some((_, name, target, icon)) = best_ai_app(cfg, apps) {
        let (glyph, colour) = known_glyph(&name).unwrap_or(('\u{E99A}', PALETTE[1]));
        out.push(RawLink { name, target, icon: Some(icon), glyph, colour });
    } else {
        let settings = settings_exe();
        out.push(RawLink {
            name: tr("Settings").to_string(),
            target: "ms-settings:".to_string(),
            icon: Path::new(&settings).is_file().then_some(settings),
            glyph: GLYPH_SETTINGS,
            colour: Rgba(0xC9, 0xD1, 0xD9, 0xFF),
        });
    }
    out.truncate(MAX_TILES);
    out
}

fn custom_links(cfg: &Config) -> Vec<RawLink> {
    cfg.home
        .links
        .iter()
        .filter(|l: &&HomeLink| !l.name.trim().is_empty() && !l.target.trim().is_empty())
        .take(MAX_TILES)
        .enumerate()
        .map(|(i, l)| {
            let name = l.name.trim().to_string();
            let target = l.target.trim().to_string();
            let lower = target.to_ascii_lowercase();
            let icon = if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:") {
                None
            } else if lower.starts_with("ms-settings:") {
                Some(settings_exe())
            } else if lower.starts_with("spotify:") {
                spotify_exe()
            } else if lower.starts_with("shell:") || Path::new(&target).exists() {
                Some(target.clone())
            } else {
                None
            };
            let (glyph, colour) = known_glyph(&name).unwrap_or_else(|| {
                let ch = name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().next().unwrap_or(c)).unwrap_or('?');
                (ch, PALETTE[i % PALETTE.len()])
            });
            RawLink { name, target, icon, glyph, colour }
        })
        .collect()
}

fn resolve_links_with(cfg: &Config, apps: &[(String, String)]) -> Vec<RawLink> {
    if cfg.home.links.is_empty() { default_links(cfg, apps) } else { custom_links(cfg) }
}

fn resolve_links(cfg: &Config) -> Vec<RawLink> {
    if cfg.home.links.is_empty() {
        default_links(cfg, &installed_apps())
    } else {
        custom_links(cfg)
    }
}

fn arc(cx: f32, cy: f32, r: f32, from: f32, to: f32) -> Vec<Vector2> {
    const STEPS: usize = 64;
    (0..=STEPS)
        .map(|i| {
            let a = from + (to - from) * i as f32 / STEPS as f32;
            v(cx + r * a.sin(), cy - r * a.cos())
        })
        .collect()
}

/// The turntable artwork for the dashboard music player: a dark vinyl record
/// with grooves, a coloured centre label and a metal tonearm on the right.
fn draw_turntable(p: &mut Painter, area: RectF, art: Option<&ID2D1Bitmap1>, angle: f32, playing: bool) {
    let theme = p.theme.clone();
    let dark = Rgba(0x0B, 0x0C, 0x10, 0xFF);
    let cx = area.x + area.w * 0.40;
    let cy = area.y + area.h * 0.54;
    let radius = area.h * 0.45;
    if let Some(bmp) = art {
        // The cover art fills the whole record and turns with it.
        p.image_rotated(bmp, RectF { x: cx - radius, y: cy - radius, w: radius * 2.0, h: radius * 2.0 }, radius, angle);
        // Vinyl grooves and edge light over the cover keep the record look.
        for g in [0.52, 0.64, 0.76, 0.88] {
            p.stroke(&arc(cx, cy, radius * g, 0.0, TAU), 0.8, Rgba(0, 0, 0, 0x24));
        }
        p.stroke(&arc(cx, cy, radius - 0.6, 0.0, TAU), 1.6, Rgba(0, 0, 0, 0x88));
        p.stroke(&arc(cx, cy, radius - 1.6, 0.0, TAU), 0.9, faint(theme.text, 0x55));
        let mut wedge = arc(cx, cy, radius - 2.2, 0.55, 0.68);
        wedge.push(v(cx, cy));
        p.fill_polygon(&wedge, faint(theme.text, 0x18));
        p.circle(cx, cy, radius * 0.075, dark);
        p.circle(cx, cy, radius * 0.03, faint(theme.text, 0x88));
    } else {
        p.circle(cx, cy, radius, dark);
        // Soft light falling across the record.
        for (from, to, a) in [(0.55, 0.68, 0x22), (0.57, 0.66, 0x18), (0.08, 0.20, 0x14), (0.10, 0.17, 0x0E)] {
            let mut wedge = arc(cx, cy, radius - 0.5, from, to);
            wedge.push(v(cx, cy));
            p.fill_polygon(&wedge, faint(theme.text, a));
        }
        for g in [0.46, 0.55, 0.64, 0.73, 0.83, 0.93] {
            p.stroke(&arc(cx, cy, radius * g, 0.0, TAU), 0.8, faint(theme.text, 0x24));
        }
        p.stroke(&arc(cx, cy, radius - 0.4, 0.0, TAU), 1.0, faint(theme.text, 0x45));
        let label = radius * 0.36;
        let accent = if theme.accent.0 > 40 || theme.accent.1 > 100 { theme.accent } else { Rgba(0x2B, 0xE4, 0xEA, 0xFF) };
        p.circle(cx, cy, label, accent);
        p.stroke(&arc(cx, cy, label * 0.68, 0.0, TAU), 0.8, Rgba(0, 0, 0, 0x58));
        p.circle(cx, cy, radius * 0.075, dark);
    }
    // Tonearm: lowered onto the record while playing, parked at the right side otherwise.
    let ax = area.x + area.w * 0.86;
    let pivot = v(ax, cy - radius * 0.95);
    let metal = Rgba(theme.text.0, theme.text.1, theme.text.2, 0xD8);
    p.circle(pivot.x, pivot.y, radius * 0.18, faint(theme.text, 0x38));
    if playing {
        // The arm swings over the record, the stylus resting on the grooves.
        let stylus = v(cx + radius * 0.52, cy - radius * 0.08);
        let len = ((stylus.x - pivot.x).powi(2) + (stylus.y - pivot.y).powi(2)).sqrt().max(1.0);
        let (ux, uy) = ((stylus.x - pivot.x) / len, (stylus.y - pivot.y) / len);
        p.stroke(&[pivot, stylus], (radius * 0.09).max(1.6), metal);
        let head = v(stylus.x + ux * radius * 0.17, stylus.y + uy * radius * 0.17);
        p.stroke(&[stylus, head], (radius * 0.18).max(3.0), metal);
        p.circle(head.x + ux * radius * 0.03, head.y + uy * radius * 0.03, (radius * 0.045).max(1.2), dark);
        // Small light on the cartridge so it reads against the cover.
        p.stroke(&[stylus, head], (radius * 0.03).max(0.8), faint(theme.text, 0x88));
    } else {
        // Parked: straight down the right side, away from the record.
        let elbow = cy + radius * 0.36;
        let neck = v(ax - radius * 0.15, elbow + radius * 0.42);
        p.stroke(&[pivot, v(ax, elbow), neck], (radius * 0.09).max(1.6), metal);
        p.stroke(&[neck, v(ax - radius * 0.22, elbow + radius * 0.68)], (radius * 0.18).max(2.6), metal);
    }
    p.circle(pivot.x, pivot.y, radius * 0.075, metal);
}

/// Lyrics kept for this many recent tracks.
const LYRICS_CACHE: usize = 20;

type TrackKey = (String, String);

pub struct HomePanel {
    svc: MusicService,
    snap: Option<MediaSnapshot>,
    art_src: Option<Arc<Vec<u8>>>,
    art: Option<ID2D1Bitmap1>,
    entries: Vec<Entry>,
    /// How far the record has turned (radians) and when it last moved.
    spin: f32,
    last_spin_ms: u64,
    lyrics_on: bool,
    closed_lyrics_on: bool,
    /// Recent tracks' synced lyrics (empty = looked up, none found).
    lyrics: VecDeque<(TrackKey, Vec<LyricLine>)>,
    lyrics_pending: Option<TrackKey>,
    /// Pinned: keep the lyrics island over full-screen apps while playing.
    pinned: bool,
}

/// Turning speed of the record while a song plays (about 6 seconds per turn).
const SPIN_RAD_PER_SEC: f32 = 1.05;

impl HomePanel {
    pub fn new(tx: EventSender) -> Self {
        HomePanel {
            svc: MusicService::start(tx),
            snap: None,
            art_src: None,
            art: None,
            entries: Vec::new(),
            spin: 0.0,
            last_spin_ms: 0,
            lyrics_on: false,
            closed_lyrics_on: false,
            lyrics: VecDeque::new(),
            lyrics_pending: None,
            pinned: false,
        }
    }

    fn lines_for(&self, key: &TrackKey) -> Option<&Vec<LyricLine>> {
        self.lyrics.iter().find(|(k, _)| k == key).map(|(_, l)| l)
    }

    /// Asks LRCLIB once per track when synced lyrics are enabled.
    fn maybe_fetch_lyrics(&mut self, ctx: &Ctx) {
        self.lyrics_on = ctx.cfg.music.lyrics;
        self.closed_lyrics_on = ctx.cfg.music.closed_lyrics;
        self.pinned = ctx.cfg.music.pin_fullscreen;
        let Some(s) = &self.snap else { return };
        if !self.lyrics_on || s.title.trim().is_empty() {
            return;
        }
        let key = (s.title.clone(), s.artist.clone());
        if self.lines_for(&key).is_some() || self.lyrics_pending.as_ref() == Some(&key) {
            return;
        }
        self.lyrics_pending = Some(key.clone());
        fetch(ctx.tx.clone(), TrackQuery { key, album: s.album.clone(), duration_ms: s.duration_ms });
    }

    /// Decodes the media session's cover art for the record label.
    fn refresh_art(&mut self, dev: &RenderDevice) {
        let src = self.snap.as_ref().and_then(|s| s.art.clone());
        let same = match (&src, &self.art_src) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.art = None;
        self.art_src = src.clone();
        if let Some(bytes) = &src {
            match crate::render::image::decode_art(dev, bytes, 160) {
                Ok(a) => self.art = Some(a.bitmap),
                Err(e) => crate::log::debug(&format!("home album art decode failed: {e}")),
            }
        }
    }

    fn refresh_links(&mut self, cfg: &Config, dev: &RenderDevice) {
        self.entries = resolve_links(cfg)
            .into_iter()
            .map(|raw| {
                let icon = raw.icon.as_deref().and_then(|source| crate::taskbar::icons::shell_icon(dev, source, ICON_PX).ok());
                Entry { name: raw.name, target: raw.target, icon, glyph: raw.glyph, colour: raw.colour }
            })
            .collect();
    }

    fn draw_clock(&self, p: &mut Painter, r: RectF) {
        let theme = p.theme.clone();
        p.round_rect(r, 16.0, faint(theme.text, TILE_BG));
        let t = unsafe { GetLocalTime() };
        // Analog face, with only the day/month names written below it.
        let radius = ((r.h - 58.0) / 2.0).min(r.w / 2.0 - 12.0).clamp(34.0, 72.0);
        let cx = r.x + r.w / 2.0;
        let cy = r.y + 9.0 + radius;
        p.circle(cx, cy, radius, faint(theme.text, 0x0C));
        p.round_rect_stroke(RectF { x: cx - radius, y: cy - radius, w: radius * 2.0, h: radius * 2.0 }, radius, 1.5, faint(theme.text, 0x24));
        for i in 0..12 {
            let a = i as f32 / 12.0 * TAU;
            let (sin, cos) = a.sin_cos();
            let major = i % 3 == 0;
            let r1 = radius - 5.0;
            let r2 = radius - if major { 13.0 } else { 9.0 };
            p.stroke(&[v(cx + sin * r2, cy - cos * r2), v(cx + sin * r1, cy - cos * r1)], if major { 2.2 } else { 1.2 }, faint(theme.text, if major { 0x88 } else { 0x40 }));
        }
        let hour = (f32::from(t.wHour) % 12.0) + f32::from(t.wMinute) / 60.0 + f32::from(t.wSecond) / 3600.0;
        let minute = f32::from(t.wMinute) + f32::from(t.wSecond) / 60.0;
        let second = f32::from(t.wSecond);
        let hand = |angle: f32, len: f32| {
            let (sin, cos) = angle.sin_cos();
            v(cx + sin * len, cy - cos * len)
        };
        let ah = hour / 12.0 * TAU;
        p.stroke(&[v(cx, cy), hand(ah, radius * 0.46)], (radius * 0.062).max(3.0), theme.text);
        let am = minute / 60.0 * TAU;
        p.stroke(&[v(cx, cy), hand(am, radius * 0.66)], (radius * 0.046).max(2.2), theme.text);
        let asec = second / 60.0 * TAU;
        p.stroke(&[hand(asec + TAU, radius * 0.14), v(cx, cy), hand(asec, radius * 0.78)], 1.5, theme.accent);
        p.circle(cx, cy, 3.4, theme.accent);
        // Weekday and month names, prominent under the face.
        let day = crate::calendar::dates::Day::today();
        let date_y = cy + radius + 5.0;
        let weekday = day.text("dddd");
        p.text(&weekday, RectF { x: r.x + 4.0, y: date_y, w: r.w - 8.0, h: 17.0 }, &TextStyle { align: Align::Center, ..style(13.5, 700, theme.text) });
        let month_day = day.text("d MMMM");
        p.text(&month_day, RectF { x: r.x + 4.0, y: date_y + 15.5, w: r.w - 8.0, h: 16.0 }, &TextStyle { align: Align::Center, ..style(12.5, 600, theme.text) });
    }

    fn draw_music(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.round_rect(r, 16.0, faint(theme.text, TILE_BG));
        let active = self.snap.is_some();
        let playing = self.snap.as_ref().is_some_and(|s| s.playing);
        let now = now_ms();
        if playing {
            let dt = now.saturating_sub(self.last_spin_ms).min(250);
            self.spin = (self.spin + dt as f32 * SPIN_RAD_PER_SEC / 1000.0) % TAU;
        }
        self.last_spin_ms = now;
        // The record fills the card above the controls; the tonearm stays still.
        let disc = RectF {
            x: r.x + 3.0,
            y: r.y + 2.0,
            w: (r.w - 6.0).max(80.0),
            h: (r.h - 46.0).max(80.0),
        };
        draw_turntable(p, disc, self.art.as_ref(), self.spin, playing);
        // Pin button on the cover: keep the lyrics island above full-screen apps.
        let cx = disc.x + disc.w * 0.40;
        let cy = disc.y + disc.h * 0.54;
        let radius = disc.h * 0.45;
        let (bx, by) = (cx + radius * 0.62, cy - radius * 0.62);
        let pin_fill = if self.pinned { theme.accent } else { Rgba(0x10, 0x10, 0x12, 0xCC) };
        let pin_ink = if self.pinned { on_accent(theme.accent) } else { theme.text };
        p.circle(bx, by, 12.0, pin_fill);
        p.icon(GLYPH_PIN, RectF { x: bx - 8.0, y: by - 8.0, w: 16.0, h: 16.0 }, 12.0, pin_ink);
        hits.push(HitRegion { rect: RectF { x: bx - 15.0, y: by - 15.0, w: 30.0, h: 30.0 }, action: Action::Home(HomeAction::Pin), drag: false });
        let cy = r.y + r.h - 25.0;
        let cx = r.x + r.w / 2.0;
        let items: [(f32, f32, char, MusicAction, bool); 3] = [
            (-38.0, 14.0, GLYPH_PREV, MusicAction::Prev, false),
            (0.0, 18.0, if active && playing { GLYPH_PAUSE } else { GLYPH_PLAY }, MusicAction::PlayPause, true),
            (38.0, 14.0, GLYPH_NEXT, MusicAction::Next, false),
        ];
        for (dx, radius, glyph, action, filled) in items {
            let (x, y) = (cx + dx, cy);
            if filled {
                p.circle(x, y, radius, if active { theme.accent } else { faint(theme.accent, 0x66) });
                p.icon(glyph, RectF { x: x - radius, y: y - radius, w: radius * 2.0, h: radius * 2.0 }, 14.0, on_accent(theme.accent));
            } else {
                p.circle(x, y, radius, faint(theme.text, if active { TILE_BTN } else { 0x10 }));
                p.icon(glyph, RectF { x: x - radius, y: y - radius, w: radius * 2.0, h: radius * 2.0 }, 12.0, if active { theme.text } else { faint(theme.text, 0x66) });
            }
            if active {
                hits.push(HitRegion {
                    rect: RectF { x: x - radius, y: y - radius, w: radius * 2.0, h: radius * 2.0 },
                    action: Action::Music(action),
                    drag: false,
                });
            }
        }
    }

    fn draw_links(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.round_rect(r, 16.0, faint(theme.text, TILE_BG));
        p.text(tr("Quick launch"), RectF { x: r.x + PAD, y: r.y + 10.0, w: r.w - 2.0 * PAD, h: 18.0 }, &style(12.5, 600, theme.text));
        let top = r.y + 32.0;
        let gap = 7.0;
        let tile_w = ((r.w - 2.0 * PAD - gap) / 2.0).max(10.0);
        let tile_h = ((r.h - 32.0 - 10.0 - gap) / 2.0).max(10.0);
        if self.entries.is_empty() {
            p.text(tr("Add links in config.toml under [home]"), RectF { x: r.x + PAD, y: top, w: r.w - 2.0 * PAD, h: 34.0 }, &style(11.0, 400, theme.subtext));
            return;
        }
        for (i, entry) in self.entries.iter().take(MAX_TILES).enumerate() {
            let col = i % 2;
            let row = i / 2;
            let tile = RectF { x: r.x + PAD + col as f32 * (tile_w + gap), y: top + row as f32 * (tile_h + gap), w: tile_w, h: tile_h };
            p.round_rect(tile, 12.0, faint(theme.text, TILE_BTN));
            // Icons only: the app's real logo fills the tile, with no name under it.
            let icon_side = (tile.w.min(tile.h) * 0.66).clamp(26.0, 46.0);
            let icon = RectF { x: tile.x + (tile.w - icon_side) / 2.0, y: tile.y + (tile.h - icon_side) / 2.0, w: icon_side, h: icon_side };
            if let Some(bmp) = &entry.icon {
                p.scaled_image(bmp, icon);
            } else {
                p.round_rect(icon, icon_side * 0.24, faint(entry.colour, 0x33));
                let glyph = entry.glyph.to_string();
                let gs = TextStyle { align: Align::Center, color: entry.colour, ..style((icon_side * 0.52).max(11.0), 700, entry.colour) };
                p.text(&glyph, icon, &gs);
            }
            hits.push(HitRegion { rect: tile, action: Action::Home(HomeAction::Open(i)), drag: false });
        }
    }
}

impl Panel for HomePanel {
    fn id(&self) -> PanelId {
        PanelId::Home
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.refresh_links(ctx.cfg, ctx.dev);
        self.pinned = ctx.cfg.music.pin_fullscreen;
        self.maybe_fetch_lyrics(ctx);
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {}

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let side = (area.w * 0.29).clamp(138.0, 210.0);
        let music_w = (area.w - 2.0 * side - 2.0 * GAP).max(120.0);
        let clock = RectF { x: area.x, y: area.y, w: side, h: area.h };
        let music = RectF { x: clock.x + clock.w + GAP, y: area.y, w: music_w, h: area.h };
        let links = RectF { x: music.x + music.w + GAP, y: area.y, w: side, h: area.h };
        self.draw_clock(p, clock);
        self.draw_music(p, music, hits);
        self.draw_links(p, links, hits);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        match a {
            Action::Music(m) => {
                if !matches!(m, MusicAction::Seek(_) | MusicAction::Switch) {
                    self.svc.act(*m);
                    return true;
                }
                false
            }
            Action::Home(HomeAction::Pin) => {
                let next = !self.pinned;
                let value = if next { "true" } else { "false" };
                match crate::settings::edit::save_key("music", "pin_fullscreen", value) {
                    Ok(_) => {
                        self.pinned = next;
                        ctx.tx.send(AppEvent::ConfigChanged);
                        true
                    }
                    Err(e) => {
                        crate::log::debug(&format!("pin lyrics: {e}"));
                        false
                    }
                }
            }
            Action::Home(HomeAction::Open(i)) => {
                if let Some(entry) = self.entries.get(*i) {
                    open_target(&entry.target);
                    ctx.tx.send(AppEvent::CloseIsland);
                }
                false
            }
            _ => false,
        }
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::Media(snap) => {
                self.snap = snap.clone();
                self.refresh_art(ctx.dev);
                self.maybe_fetch_lyrics(ctx);
                true
            }
            AppEvent::ConfigChanged => {
                self.refresh_links(ctx.cfg, ctx.dev);
                self.pinned = ctx.cfg.music.pin_fullscreen;
                self.maybe_fetch_lyrics(ctx);
                true
            }
            AppEvent::Lyrics { key, lines } => {
                if self.lyrics_pending.as_ref() == Some(key) {
                    self.lyrics_pending = None;
                }
                if self.lyrics.len() >= LYRICS_CACHE {
                    self.lyrics.pop_front();
                }
                self.lyrics.push_back((key.clone(), lines.clone()));
                true
            }
            _ => false,
        }
    }

    fn tick_ms(&self) -> Option<u32> {
        // 30 fps while the record turns; otherwise the quarter-second clock tick.
        Some(if self.snap.as_ref().is_some_and(|s| s.playing) { 33 } else { 250 })
    }

    fn live(&self) -> Option<Live> {
        let s = self.snap.as_ref()?;
        if !s.playing {
            return None;
        }
        let (lyric, lyric_progress, next_lyric_ms) = if self.lyrics_on && self.closed_lyrics_on {
            let pos = estimate_position(s, now_ms());
            if let Some(lines) = self.lines_for(&(s.title.clone(), s.artist.clone())) {
                let (singing, next) = live_singing(lines, pos, s.duration_ms);
                (singing.as_ref().map(|v| v.text.clone()), singing.as_ref().map_or(0.0, |v| v.progress), next)
            } else {
                (None, 0.0, None)
            }
        } else {
            (None, 0.0, None)
        };
        Some(Live {
            art: self.art.clone(),
            color: Rgba(0x2B, 0xE4, 0xEA, 0xFF),
            playing: true,
            title: s.title.clone(),
            artist: s.artist.clone(),
            lyric,
            lyric_progress,
            next_lyric_ms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_launcher_is_arke_else_explorer_chrome_music_and_settings_without_ai() {
        let cfg = Config::default();
        let links = resolve_links_with(&cfg, &[]);
        let names: Vec<&str> = links.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(links.len(), 4);
        // On a PC without Arke pinned: File Explorer, Chrome, music app, Settings.
        assert_eq!(names[0], "File Explorer");
        assert_eq!(names[1], "Chrome");
        assert!(names[2] == "Spotify" || names[2] == "Apple Music" || names[2] == "iTunes" || names[2] == "Music" || names[2] == "YouTube Music");
        assert_eq!(names[3], "Settings");
    }

    #[test]
    fn an_installed_ai_app_replaces_settings_and_gpt_wins() {
        let cfg = Config::default();
        let apps = vec![
            ("Claude".to_string(), "Claude_pzs8sxrjxfjjc!Claude".to_string()),
            ("ChatGPT".to_string(), "OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0!App".to_string()),
            ("Copilot".to_string(), "Microsoft.Copilot_8wekyb3d8bbwe!App".to_string()),
        ];
        let links = resolve_links_with(&cfg, &apps);
        let names: Vec<&str> = links.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names[3], "ChatGPT");
        assert_eq!(links[3].target, r"shell:AppsFolder\OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0!App");
        // Without ChatGPT, Claude comes next; Settings only when no AI app exists.
        let no_gpt = resolve_links_with(&cfg, &apps[..1]);
        assert_eq!(no_gpt[3].name, "Claude");
    }

    #[test]
    fn arke_replaces_file_explorer_and_spotify_is_preferred_for_music() {
        let mut cfg = Config::default();
        cfg.taskbar.pinned = Some(vec![
            r"C:\Users\Me\AppData\Roaming\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\Arke.lnk".into(),
            r"C:\Users\Me\AppData\Roaming\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\Spotify.lnk".into(),
            r"C:\Users\Me\AppData\Roaming\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\Google Chrome.lnk".into(),
        ]);
        let links = resolve_links_with(&cfg, &[]);
        let names: Vec<&str> = links.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["Arke", "Chrome", "Spotify", "Settings"]);
        assert!(links[0].target.ends_with("Arke.lnk"));
        assert!(links[3].target.starts_with("ms-settings:"));
    }

    #[test]
    fn custom_home_links_replace_the_adaptive_defaults() {
        let cfg = crate::config::parse("[home]\nlinks = [{ name = \"Example\", target = \"https://example.com\" }, { name = \"Notes\", target = \"C:\\\\apps\\\\notes.exe\" }]\n").unwrap();
        assert_eq!(cfg.home.links.len(), 2);
        let links = resolve_links_with(&cfg, &[]);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].name, "Example");
        assert_eq!(links[0].target, "https://example.com");
        assert_eq!(links[1].target, r"C:\apps\notes.exe");
    }

    #[test]
    fn an_empty_home_table_keeps_the_adaptive_defaults() {
        let cfg = crate::config::parse("[home]\n").unwrap();
        assert_eq!(cfg.home, Config::default().home);
        assert_eq!(resolve_links_with(&cfg, &[]).len(), 4);
    }
}
