//! Short popups (volume, mic, caps lock, brightness, Bluetooth, errors,
//! notifications), one at a time: levels and single words in a small pill,
//! the rest at `SizeClass::Popup`.

pub mod osd;
pub mod sources;
pub mod volume_keys;

use std::collections::VecDeque;
use std::mem::discriminant;

use crate::i18n::{tr, trf};
use crate::config::Rgba;
use crate::layout::{RectF, SizeClass};
use crate::ui::painter::{Align, Painter, TextStyle};

#[derive(Clone, Debug, PartialEq)]
pub enum PopupKind {
    Volume { level: f32, muted: bool },
    Mic(bool),
    Caps(bool),
    Brightness(u8),
    Bluetooth { name: String, battery: Option<u8> },
    /// A Bluetooth device went away (#74).
    BluetoothGone { name: String },
    /// A Wi-Fi network joined, or left (#74).
    Wifi { name: String, connected: bool },
    Error(String),
    /// A custom alarm rings until Stop/Snooze.
    Alarm { label: String, snooze_minutes: u32 },
    /// A one-shot custom notification popup.
    Custom { label: String },
    /// The Widgets tab's timer ran out.
    Timer { minutes: u32 },
    /// A reminder from the Calendar tab.
    Reminder { what: String, when: String },
    /// `aumid`: the app it came from, opened by a click (empty: unknown).
    Notification { app: String, title: String, body: String, aumid: String },
    /// Something the Tools tab has done (or couldn't do).
    Note { glyph: char, title: String, detail: String },
    /// The browser extension asks to fill a saved login (one of `usernames`).
    BrowserFill { id: u64, origin: String, usernames: Vec<String>, selected: usize },
    /// Master PIN entry for a browser password action.
    BrowserPin { id: u64, len: usize, error: bool },
    /// Face ID / Windows Hello verification in progress for a browser action.
    BrowserFace { id: u64, hello: bool },
    /// The browser extension offers to save a password.
    BrowserSave { id: u64, site: String, username: String },
}

/// Buttons on a ringing timer/alarm or browser password popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupAction {
    Stop,
    Snooze,
    Confirm,
    Cancel,
    Next,
}

/// A ringing timer stays up until its button is pressed.
const RING_MS: u64 = 10 * 60_000;

const ERROR_MS: u64 = 5000;
const TIMER_MS: u64 = 8000;
const REMINDER_MS: u64 = 12_000;
const LONG_MS: u64 = 3000;

impl PopupKind {
    /// How long this kind shows; `configured` is `popups.duration_ms`.
    fn duration(&self, configured: u64) -> u64 {
        match self {
            PopupKind::Error(_) => ERROR_MS,
            PopupKind::Timer { .. } | PopupKind::Alarm { .. } | PopupKind::BrowserFill { .. } | PopupKind::BrowserSave { .. } | PopupKind::BrowserPin { .. } | PopupKind::BrowserFace { .. } => RING_MS,
            PopupKind::Custom { .. } => REMINDER_MS,
            PopupKind::Reminder { .. } => REMINDER_MS,
            PopupKind::Bluetooth { .. } | PopupKind::BluetoothGone { .. } | PopupKind::Wifi { .. } | PopupKind::Notification { .. } | PopupKind::Note { .. } => LONG_MS,
            _ => configured,
        }
    }

    /// The island's size for it.
    pub fn size(&self) -> SizeClass {
        match self {
            PopupKind::Volume { .. } | PopupKind::Brightness(_) | PopupKind::Mic(_) | PopupKind::Caps(_) => SizeClass::Level,
            PopupKind::Bluetooth { .. } | PopupKind::BluetoothGone { .. } | PopupKind::Wifi { .. } | PopupKind::Error(_) | PopupKind::Timer { .. } | PopupKind::Alarm { .. } | PopupKind::Custom { .. } | PopupKind::Reminder { .. } | PopupKind::Notification { .. } | PopupKind::Note { .. } | PopupKind::BrowserFill { .. } | PopupKind::BrowserSave { .. } | PopupKind::BrowserPin { .. } | PopupKind::BrowserFace { .. } => {
                SizeClass::Popup
            },
        }
    }

    /// Windows has a popup of its own for it.
    pub fn doubles_windows(&self) -> bool {
        matches!(self, PopupKind::Volume { .. } | PopupKind::Brightness(_))
    }

    /// Waits until it can be seen, when the island is hidden or open.
    pub fn can_wait(&self) -> bool {
        matches!(self, PopupKind::Reminder { .. } | PopupKind::Timer { .. } | PopupKind::Alarm { .. } | PopupKind::Custom { .. } | PopupKind::BrowserFill { .. } | PopupKind::BrowserSave { .. } | PopupKind::BrowserPin { .. } | PopupKind::BrowserFace { .. })
    }

    /// `other` takes its place; two reminders both show.
    fn same_variant(&self, other: &PopupKind) -> bool {
        discriminant(self) == discriminant(other) && (!self.can_wait() || self == other)
    }
}

/// One popup at a time. A popup of the same kind replaces the showing one
/// (or a waiting one) and restarts its timer; other kinds wait in order. A
/// waiting popup's time starts when the one before it ends.
#[derive(Default)]
pub struct PopupQueue {
    showing: Option<(PopupKind, u64)>,
    waiting: VecDeque<(PopupKind, u64)>,
}

impl PopupQueue {
    pub fn push(&mut self, k: PopupKind, now_ms: u64, duration_ms: u64) {
        let dur = k.duration(duration_ms);
        if let Some((cur, deadline)) = &mut self.showing {
            if cur.same_variant(&k) {
                *cur = k;
                *deadline = now_ms + dur;
                return;
            }
        } else {
            self.showing = Some((k, now_ms + dur));
            return;
        }
        if let Some(slot) = self.waiting.iter_mut().find(|(w, _)| w.same_variant(&k)) {
            *slot = (k, dur);
        } else {
            self.waiting.push_back((k, dur));
        }
    }

    /// Replaces what is showing now without changing its time left.
    pub fn replace_showing(&mut self, k: PopupKind) {
        if let Some((cur, _)) = &mut self.showing {
            *cur = k;
        }
    }

    /// The popup to show at `now_ms`, advancing past expired ones.
    pub fn current(&mut self, now_ms: u64) -> Option<&PopupKind> {
        while let Some((_, deadline)) = self.showing {
            if now_ms < deadline {
                break;
            }
            self.showing = self.waiting.pop_front().map(|(k, d)| (k, deadline + d));
        }
        self.showing.as_ref().map(|(k, _)| k)
    }

    /// When the showing popup ends (for arming a one-shot timer).
    pub fn deadline(&self) -> Option<u64> {
        self.showing.as_ref().map(|(_, d)| *d)
    }

    /// Removes the popup being shown (its Stop/Snooze button was pressed)
    /// and lets the next waiting one show from `now_ms`.
    pub fn dismiss_current(&mut self, now_ms: u64) {
        self.showing = None;
        if let Some((k, dur)) = self.waiting.pop_front() {
            self.showing = Some((k, now_ms + dur));
        }
    }

    /// Empties it; those that hadn't shown yet and must be seen come back.
    pub fn clear(&mut self) -> Vec<PopupKind> {
        self.showing = None;
        self.waiting.drain(..).map(|(k, _)| k).filter(PopupKind::can_wait).collect()
    }
}

/// What a popup shows: an icon, a title, a detail line and optionally a level bar.
#[derive(Clone, Debug, PartialEq)]
pub struct PopupContent {
    pub glyph: char,
    pub title: String,
    pub detail: String,
    /// 0..=1 for level popups (volume, brightness).
    pub level: Option<f32>,
    /// Muted: its level bar is dimmed.
    pub muted: bool,
}

fn on_off(b: bool) -> String {
    if b { tr("On").into() } else { tr("Off").into() }
}

/// A notification's two lines: who it is from, and what it says (#284).
fn notification_lines(app: &str, title: &str, body: &str) -> (String, String) {
    let said = body.lines().map(str::trim).find(|l| !l.is_empty());
    match said {
        None => (app.into(), title.into()),
        Some(said) if title.is_empty() || title == app => (app.into(), said.into()),
        Some(said) => (format!("{app} · {title}"), said.into()),
    }
}

pub fn popup_content(k: &PopupKind) -> PopupContent {
    let (glyph, title, detail, level) = match k {
        PopupKind::Volume { level, muted } => {
            let glyph = match (*muted, *level) {
                (true, _) => '\u{E74F}',
                (_, l) if l < 0.01 => '\u{E992}',
                (_, l) if l < 0.34 => '\u{E993}',
                (_, l) if l < 0.67 => '\u{E994}',
                _ => '\u{E995}',
            };
            let detail = if *muted { tr("Muted").into() } else { format!("{}%", (level * 100.0).round() as u32) };
            (glyph, tr("Volume").into(), detail, Some(*level))
        }
        PopupKind::Mic(muted) => {
            let glyph = if *muted { '\u{EC54}' } else { '\u{E720}' };
            (glyph, tr("Microphone").into(), if *muted { tr("Muted").into() } else { tr("On").into() }, None)
        }
        PopupKind::Caps(on) => ('\u{E765}', tr("Caps Lock").into(), on_off(*on), None),
        PopupKind::Brightness(b) => ('\u{E706}', tr("Brightness").into(), format!("{b}%"), Some(*b as f32 / 100.0)),
        PopupKind::Bluetooth { name, battery } => {
            let detail = match battery {
                Some(b) => format!("{} · {b}%", tr("Connected")),
                None => tr("Connected").into(),
            };
            ('\u{E702}', name.clone(), detail, None)
        }
        PopupKind::BluetoothGone { name } => ('\u{E702}', name.clone(), tr("Disconnected").into(), None),
        PopupKind::Wifi { name, connected } => {
            let word = if *connected { tr("Connected") } else { tr("Disconnected") };
            ('\u{E701}', name.clone(), word.into(), None)
        }
        PopupKind::Error(msg) => ('\u{E783}', tr("Settings error").into(), msg.clone(), None),
        PopupKind::Timer { minutes } => ('\u{E916}', tr("Time's up").into(), trf("Your {} minute timer", &[minutes]), None),
        PopupKind::Alarm { label, .. } => ('\u{E7E7}', tr("Alarm").into(), label.clone(), None),
        PopupKind::Custom { label } => ('\u{EA8F}', tr("Notification").into(), label.clone(), None),
        PopupKind::Reminder { what, when } => ('\u{E787}', what.clone(), when.clone(), None),
        PopupKind::Notification { app, title, body, .. } => {
            let (head, line) = notification_lines(app, title, body);
            ('\u{EA8F}', head, line, None)
        }
        PopupKind::Note { glyph, title, detail } => (*glyph, title.clone(), detail.clone(), None),
        PopupKind::BrowserFill { origin, usernames, selected, .. } => {
            if usernames.len() > 1 {
                let who = usernames.get(*selected % usernames.len()).filter(|u| !u.is_empty()).cloned().unwrap_or_else(|| tr("no username").into());
                ('\u{E8D7}', tr("Choose login").into(), format!("{} ({}/{})", who, selected % usernames.len() + 1, usernames.len()), None)
            } else {
                ('\u{E8D7}', tr("Fill saved password?").into(), origin.clone(), None)
            }
        }
        PopupKind::BrowserSave { site, username, .. } => {
            let detail = if username.is_empty() { site.clone() } else { format!("{site} ({username})") };
            ('\u{E8D7}', tr("Save password?").into(), detail, None)
        }
        PopupKind::BrowserPin { len, error, .. } => {
            let detail = if *error { tr("Wrong PIN").to_string() } else if *len == 0 { tr("Enter master PIN").to_string() } else { "•".repeat(*len) };
            ('\u{E72E}', tr("Master PIN").into(), detail, None)
        }
        PopupKind::BrowserFace { hello, .. } => {
            if *hello {
                ('\u{E72E}', tr("Windows Hello").into(), tr("Follow the Windows prompt — or use PIN").into(), None)
            } else {
                ('\u{E72E}', tr("Face ID").into(), tr("Look at the camera and blink").into(), None)
            }
        }
    };
    let muted = matches!(k, PopupKind::Volume { muted: true, .. });
    PopupContent { glyph, title, detail, level, muted }
}

/// The small pill: an icon, then a bar and its number, or a name and a word.
fn draw_small(p: &mut Painter, r: RectF, c: &PopupContent) {
    let theme = p.theme.clone();
    let icon = RectF { x: r.x + 12.0, y: r.y, w: 20.0, h: r.h };
    p.icon(c.glyph, icon, 15.0, theme.text);
    let word = TextStyle { size: 12.5, weight: 600, color: theme.text, align: Align::Right, ..TextStyle::default() };
    let (left, right) = (icon.x + icon.w + 10.0, r.x + r.w - 16.0);
    // Room for the word, however long it is in this language.
    let word_w = (p.text_width(&c.detail, &word).ceil() + 2.0).clamp(46.0, (right - left) / 2.0);
    p.text(&c.detail, RectF { x: right - word_w, y: r.y, w: word_w, h: r.h }, &word);
    let rest = RectF { x: left, y: r.y, w: right - word_w - 8.0 - left, h: r.h };
    match c.level {
        Some(level) => {
            let color = if c.muted { theme.subtext } else { theme.accent };
            p.progress(RectF { y: r.y + (r.h - 5.0) / 2.0, h: 5.0, ..rest }, level, color);
        }
        None => p.text(&c.title, rest, &TextStyle { align: Align::Left, ..word }),
    }
}

/// Draws a popup filling `r` (the island at the popup's size).
pub fn draw(p: &mut Painter, r: RectF, k: &PopupKind, hits: &mut Vec<crate::ui::hit::HitRegion>) {
    let c = popup_content(k);
    if k.size() == SizeClass::Level {
        return draw_small(p, r, &c);
    }
    let theme = p.theme.clone();
    let accent = if matches!(k, PopupKind::Error(_)) { Rgba(0xFF, 0x6B, 0x6B, 0xFF) } else { theme.accent };
    let tile = RectF { x: r.x + 12.0, y: r.y + (r.h - 40.0) / 2.0, w: 40.0, h: 40.0 };
    // A notification shows its app's own picture once it is ready (#24).
    let app = match k {
        PopupKind::Notification { aumid, .. } => crate::ui::app_icons::get(aumid),
        _ => None,
    };
    match app {
        Some(bmp) => p.scaled_image(&bmp, RectF { x: tile.x + 4.0, y: tile.y + 4.0, w: 32.0, h: 32.0 }),
        None => {
            p.round_rect(tile, 12.0, Rgba(accent.0, accent.1, accent.2, 0x2E));
            p.icon(c.glyph, tile, 18.0, accent);
        }
    }

    let ring = matches!(k, PopupKind::Timer { .. } | PopupKind::Alarm { .. } | PopupKind::BrowserFill { .. } | PopupKind::BrowserSave { .. } | PopupKind::BrowserPin { .. } | PopupKind::BrowserFace { .. });
    let buttons_w = if ring { 2.0 * 62.0 + 8.0 } else { 0.0 };
    let text_x = tile.x + tile.w + 12.0;
    let text_w = (r.x + r.w - 16.0 - buttons_w - text_x).max(20.0);
    let title = TextStyle { size: 13.0, weight: 600, color: theme.text, ..TextStyle::default() };
    let sub = TextStyle { size: 12.0, weight: 400, color: theme.subtext, ..TextStyle::default() };
    p.text(&c.title, RectF { x: text_x, y: r.y + 10.0, w: text_w, h: 20.0 }, &title);
    p.text(&c.detail, RectF { x: text_x, y: r.y + 30.0, w: text_w, h: 18.0 }, &sub);
    if ring {
        let stop = RectF { x: r.x + r.w - 12.0 - 62.0, y: r.y + (r.h - 26.0) / 2.0, w: 62.0, h: 26.0 };
        let snooze = RectF { x: stop.x - 8.0 - 62.0, ..stop };
        let light = 0.299 * f32::from(theme.accent.0) + 0.587 * f32::from(theme.accent.1) + 0.114 * f32::from(theme.accent.2);
        let ink = if light > 140.0 { Rgba(0x10, 0x10, 0x12, 0xFF) } else { Rgba(0xFF, 0xFF, 0xFF, 0xFF) };
        let st = TextStyle { size: 11.5, weight: 600, align: Align::Center, ..TextStyle::default() };
        let (left_label, right_label, left_action, right_action) = match k {
            PopupKind::BrowserFill { usernames, .. } if usernames.len() > 1 => (tr("Next"), tr("Fill"), PopupAction::Next, PopupAction::Confirm),
            PopupKind::BrowserFill { .. } => (tr("Cancel"), tr("Fill"), PopupAction::Cancel, PopupAction::Confirm),
            PopupKind::BrowserSave { .. } => (tr("Cancel"), tr("Save"), PopupAction::Cancel, PopupAction::Confirm),
            PopupKind::BrowserPin { .. } => (tr("Cancel"), tr("Unlock"), PopupAction::Cancel, PopupAction::Confirm),
            PopupKind::BrowserFace { .. } => (tr("Cancel"), tr("Use PIN"), PopupAction::Cancel, PopupAction::Confirm),
            _ => (tr("Snooze"), tr("Stop"), PopupAction::Snooze, PopupAction::Stop),
        };
        p.round_rect(snooze, 13.0, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x24));
        p.text(left_label, snooze, &TextStyle { color: theme.text, ..st });
        p.round_rect(stop, 13.0, theme.accent);
        p.text(right_label, stop, &TextStyle { color: ink, ..st });
        hits.push(crate::ui::hit::HitRegion { rect: snooze, action: crate::ui::hit::Action::Popup(left_action), drag: false });
        hits.push(crate::ui::hit::HitRegion { rect: stop, action: crate::ui::hit::Action::Popup(right_action), drag: false });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notification_says_who_it_is_from_and_what() {
        let lines = |title, body| {
            let (a, b) = notification_lines("QQ", title, body);
            format!("{a}|{b}")
        };
        assert_eq!(lines("My phone", "123"), "QQ · My phone|123");
        assert_eq!(lines("My phone", "\n first \nsecond"), "QQ · My phone|first");
        assert_eq!(lines("My phone", ""), "QQ|My phone");
        assert_eq!(lines("QQ", "123"), "QQ|123");
        assert_eq!(lines("", "123"), "QQ|123");
    }

    #[test]
    fn volume_content_shows_percent_and_mute_glyph() {
        let c = popup_content(&PopupKind::Volume { level: 0.42, muted: false });
        assert_eq!((c.title.as_str(), c.detail.as_str(), c.level), ("Volume", "42%", Some(0.42)));
        let m = popup_content(&PopupKind::Volume { level: 0.42, muted: true });
        assert_eq!((m.glyph, m.detail.as_str()), ('\u{E74F}', "Muted"));
    }

    #[test]
    fn a_device_or_network_that_goes_away_says_disconnected() {
        // #74, with names made up here.
        let b = popup_content(&PopupKind::BluetoothGone { name: "Buds".into() });
        assert_eq!((b.glyph, b.title.as_str(), b.detail.as_str()), ('\u{E702}', "Buds", "Disconnected"));
        let on = popup_content(&PopupKind::Wifi { name: "Home".into(), connected: true });
        assert_eq!((on.title.as_str(), on.detail.as_str()), ("Home", "Connected"));
        let off = popup_content(&PopupKind::Wifi { name: "Home".into(), connected: false });
        assert_eq!(off.detail, "Disconnected");
        for k in [PopupKind::BluetoothGone { name: "x".into() }, PopupKind::Wifi { name: "x".into(), connected: true }] {
            assert_eq!(k.size(), SizeClass::Popup);
        }
    }

    #[test]
    fn bluetooth_content_shows_battery_when_known() {
        let c = popup_content(&PopupKind::Bluetooth { name: "Buds".into(), battery: Some(80) });
        assert_eq!((c.title.as_str(), c.detail.as_str(), c.level), ("Buds", "Connected · 80%", None));
        let n = popup_content(&PopupKind::Bluetooth { name: "Mouse".into(), battery: None });
        assert_eq!(n.detail, "Connected");
    }

    #[test]
    fn caps_and_mic_content() {
        assert_eq!(popup_content(&PopupKind::Caps(true)).detail, "On");
        assert_eq!(popup_content(&PopupKind::Mic(true)).glyph, '\u{EC54}');
        assert_eq!(popup_content(&PopupKind::Brightness(70)).level, Some(0.7));
    }

    #[test]
    fn same_kind_replaces_and_extends() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Volume { level: 0.2, muted: false }, 0, 1500);
        q.push(PopupKind::Volume { level: 0.4, muted: false }, 1000, 1500);
        assert_eq!(q.current(2400), Some(&PopupKind::Volume { level: 0.4, muted: false }));
        assert_eq!(q.current(2600), None);
    }

    #[test]
    fn different_kind_queues_fifo() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 0, 1500);
        q.push(PopupKind::Mic(true), 100, 1500);
        assert_eq!(q.current(200), Some(&PopupKind::Caps(true)));
        assert_eq!(q.current(1600), Some(&PopupKind::Mic(true)));
        assert_eq!(q.current(3200), None);
    }

    #[test]
    fn two_reminders_for_the_same_time_both_show() {
        let r = |what: &str| PopupKind::Reminder { what: what.into(), when: "Today, 18:00".into() };
        let mut q = PopupQueue::default();
        q.push(r("a"), 0, 1000);
        q.push(r("b"), 0, 1000);
        q.push(r("c"), 0, 1000);
        assert_eq!(q.current(REMINDER_MS - 1), Some(&r("a")));
        assert_eq!(q.current(REMINDER_MS + 1), Some(&r("b")));
        assert_eq!(q.current(2 * REMINDER_MS + 1), Some(&r("c")));
    }

    #[test]
    fn opening_the_island_keeps_the_reminders_not_shown_yet() {
        let r = |what: &str| PopupKind::Reminder { what: what.into(), when: "Today, 18:00".into() };
        let mut q = PopupQueue::default();
        q.push(r("seen"), 0, 1000);
        q.push(PopupKind::Timer { minutes: 5 }, 0, 1000);
        q.push(r("next"), 0, 1000);
        assert_eq!(q.clear(), [r("next")]);
        assert_eq!(q.current(0), None);
    }

    #[test]
    fn expired_popup_advances() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Brightness(50), 0, 1000);
        q.push(PopupKind::Caps(false), 0, 1000);
        assert_eq!(q.current(1001), Some(&PopupKind::Caps(false)));
        assert!(q.deadline().is_some());
    }

    #[test]
    fn error_uses_5000ms() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Error("bad".into()), 0, 1500);
        assert!(q.current(4999).is_some());
        assert!(q.current(5001).is_none());
    }

    #[test]
    fn bluetooth_and_notification_use_3000ms() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Bluetooth { name: "Buds".into(), battery: Some(80) }, 0, 1500);
        assert!(q.current(2999).is_some());
        assert!(q.current(3001).is_none());
    }

    #[test]
    fn same_kind_waiting_in_queue_is_updated_in_place() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 0, 1000);
        q.push(PopupKind::Volume { level: 0.1, muted: false }, 0, 1000);
        q.push(PopupKind::Volume { level: 0.9, muted: false }, 10, 1000);
        assert_eq!(q.current(1001), Some(&PopupKind::Volume { level: 0.9, muted: false }));
    }
}
