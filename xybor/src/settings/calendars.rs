//! Settings' "Your calendars": following a calendar by its secret link, with
//! the steps to find that link at Google Calendar, Outlook and Todoist.

use crate::calendar::feeds::{self, Check, Feed};
use crate::calendar::google;
use crate::config::Rgba;
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use super::widgets::{self, Pointer, faint};
use crate::ui::painter::{Align, Painter, TextStyle};

/// Where the link is found: the name, the settings page, and the steps.
pub struct Provider {
    pub name: &'static str,
    pub page: &'static str,
    pub steps: [&'static str; 3],
}

pub const PROVIDERS: [Provider; 3] = [
    Provider {
        name: "Google",
        page: "https://calendar.google.com/calendar/r/settings",
        steps: [
            k!("Open Google Calendar's settings with the button below."),
            k!("On the left, under \u{201C}Settings for my calendars\u{201D}, pick a calendar."),
            k!("Copy \u{201C}Secret address in iCal format\u{201D}, then press Paste link."),
        ],
    },
    Provider {
        name: "Outlook",
        page: "https://outlook.live.com/calendar/0/options/calendar/SharedCalendars",
        steps: [
            k!("Open Outlook's shared calendar settings with the button below."),
            k!("Under \u{201C}Publish a calendar\u{201D}, pick a calendar and \u{201C}Can view all details\u{201D}, then Publish."),
            k!("Copy the ICS link, then press Paste link."),
        ],
    },
    Provider {
        name: "Todoist",
        page: "https://app.todoist.com/app/settings/integrations",
        steps: [
            k!("Open Todoist's integration settings with the button below."),
            k!("Find \u{201C}Calendar Subscription URL\u{201D} (or a project's \u{201C}Project calendar feed\u{201D})."),
            k!("Copy the link, then press Paste link."),
        ],
    },
];

const GOOD: Rgba = Rgba(0x5E, 0xD6, 0x7E, 0xFF);
const TROUBLE: Rgba = Rgba(0xFF, 0xC4, 0x4D, 0xFF);
const LINE_H: f32 = 20.0;
const FEED_H: f32 = 30.0;
/// From the row's top to the provider choice.
const FIRST: f32 = 62.0;
/// Where the read-only calendars section starts, below Google sign-in.
const READ_TOP: f32 = 152.0;
/// The part above the list of calendars.
const ABOVE_LIST: f32 = 388.0;

/// What a press does here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CalHit {
    Provider(usize),
    Open(usize),
    Paste,
    Remove(usize),
    GoogleConnect,
    GoogleDisconnect,
    GoogleRefresh,
}

/// The row's height with `feeds` calendars followed.
pub fn height(feeds: usize) -> f32 {
    ABOVE_LIST + feeds as f32 * FEED_H + 12.0
}

/// What the last link added came to, and in what colour.
pub fn words(c: &Check) -> (String, Option<Rgba>) {
    match c {
        Check::Idle => (tr("Read-only. Copy a secret iCal link, then press Paste link.").into(), None),
        Check::Checking => (tr("Checking the link\u{2026}").into(), None),
        Check::Found { name, events } => (if *events == 1 { trf("Found 1 event in {} \u{2713}", &[name]) } else { trf("Found {} events in {} \u{2713}", &[events, name]) }, Some(GOOD)),
        Check::NotALink => (tr("That isn't a calendar link: copy the link first, then press Paste link.").into(), Some(TROUBLE)),
        Check::NotCalendar => (tr("That link gives a web page, not a calendar: copy the secret (iCal) address.").into(), Some(TROUBLE)),
        Check::NoAnswer => (tr("The link didn't answer: check the internet connection, or copy it again.").into(), Some(TROUBLE)),
        Check::Already => (tr("That calendar is here already.").into(), None),
        Check::TooMany => (tr("Up to 8 calendars can be followed.").into(), Some(TROUBLE)),
    }
}

/// How a followed calendar is doing.
fn state_of(f: &Feed) -> String {
    match f.count {
        Some(1) => tr("1 event").into(),
        Some(n) => trf("{} events", &[&n]),
        None => tr("Not read yet").into(),
    }
}

/// Draws the part below the row's label; `chosen` is the provider shown.
pub fn draw(p: &mut Painter, ptr: &Pointer, r: RectF, chosen: usize, hits: &mut Vec<(RectF, CalHit)>) {
    let x0 = r.x + widgets::INSET;
    let soft = TextStyle { size: 12.0, color: faint(0xAA), ..TextStyle::default() };
    let warn = TextStyle { size: 12.0, weight: 600, color: TROUBLE, ..TextStyle::default() };
    let good = TextStyle { size: 12.0, weight: 600, color: GOOD, ..TextStyle::default() };
    let heading = TextStyle { size: 12.5, weight: 600, color: faint(0xFF), ..TextStyle::default() };

    // Google Calendar first: the part you can add, edit and delete with.
    let gy = r.y + FIRST;
    let ui = google::ui();
    match ui.status {
        google::Status::Connecting => {
            p.text(&ui.message, RectF { x: x0, y: gy, w: r.w - 36.0, h: LINE_H }, &soft);
        }
        google::Status::Connected => {
            let who = if ui.email.is_empty() { String::new() } else { format!(" ({})", ui.email) };
            p.text(&format!("{}{}", tr("Connected to Google Calendar"), who), RectF { x: x0, y: gy, w: r.w - 36.0, h: LINE_H }, &good);
            let refresh = widgets::button(p, ptr, x0, gy + 24.0, tr("Sync now"));
            hits.push((refresh, CalHit::GoogleRefresh));
            let out = widgets::button(p, ptr, refresh.x + refresh.w + 10.0, gy + 24.0, tr("Sign out"));
            hits.push((out, CalHit::GoogleDisconnect));
            let (msg, st) = if ui.message.is_empty() {
                (tr("Events show in Planner, and changes sync back to Google Calendar.").to_string(), &soft)
            } else {
                (ui.message.clone(), &warn)
            };
            p.text(&msg, RectF { x: x0, y: gy + 60.0, w: r.w - 36.0, h: LINE_H }, st);
        }
        google::Status::Disconnected => {
            if google::configured() {
                let b = widgets::button(p, ptr, x0, gy, tr("Sign in with Google"));
                hits.push((b, CalHit::GoogleConnect));
                let (msg, st) = if ui.message.is_empty() {
                    (tr("Add, edit and delete events from the Planner.").to_string(), &soft)
                } else {
                    (ui.message.clone(), &warn)
                };
                p.text(&msg, RectF { x: x0, y: gy + 38.0, w: r.w - 36.0, h: LINE_H }, st);
            } else {
                p.text(tr("Google sign-in isn't configured on this PC."), RectF { x: x0, y: gy, w: r.w - 36.0, h: LINE_H }, &warn);
            }
        }
    }

    // Read-only calendars followed by their secret link.
    let hy = r.y + READ_TOP;
    p.text(tr("Other calendars (read-only)"), RectF { x: x0, y: hy, w: r.w - 36.0, h: LINE_H }, &heading);
    p.text(tr("Follow a shared calendar by its secret iCal link."), RectF { x: x0, y: hy + 19.0, w: r.w - 36.0, h: LINE_H }, &soft);
    let tabs_cy = hy + 64.0;
    let names = PROVIDERS.map(|pr| pr.name);
    let segs = widgets::segments(p, ptr, x0, tabs_cy, &names, Some(chosen));
    hits.extend(segs.into_iter().enumerate().map(|(i, s)| (s, CalHit::Provider(i))));
    let pr = &PROVIDERS[chosen.min(PROVIDERS.len() - 1)];
    let step = TextStyle { size: 12.0, color: faint(0xD8), ..TextStyle::default() };
    let steps_y = tabs_cy + 28.0;
    for (k, s) in pr.steps.iter().enumerate() {
        p.text(&format!("{}.  {}", k + 1, tr(s)), RectF { x: x0, y: steps_y + k as f32 * LINE_H, w: r.w - 36.0, h: LINE_H }, &step);
    }
    let by = steps_y + 3.0 * LINE_H + 8.0;
    let open = widgets::button(p, ptr, x0, by, &trf("Open {}", &[&pr.name]));
    hits.push((open, CalHit::Open(chosen)));
    let paste = widgets::button(p, ptr, open.x + open.w + 10.0, by, tr("Paste link"));
    hits.push((paste, CalHit::Paste));
    let (said, colour) = words(&feeds::check());
    let st = TextStyle { size: 12.0, weight: if colour.is_some() { 600 } else { 400 }, color: colour.unwrap_or(faint(0x88)), ..TextStyle::default() };
    p.text(&said, RectF { x: x0, y: by + 40.0, w: r.w - 36.0, h: LINE_H }, &st);
    let mut fy = r.y + ABOVE_LIST;
    for (i, f) in feeds::feeds().iter().enumerate() {
        let line = RectF { x: x0, y: fy, w: r.w - 36.0, h: FEED_H };
        p.circle(line.x + 5.0, line.y + FEED_H / 2.0, 4.0, f.colour);
        let name = TextStyle { size: 12.5, weight: 600, color: faint(0xFF), ellipsis: true, ..TextStyle::default() };
        p.text(&f.name, RectF { x: line.x + 18.0, w: line.w * 0.5, ..line }, &name);
        let list_soft = TextStyle { size: 12.0, color: faint(0x88), align: Align::Right, ..TextStyle::default() };
        p.text(&state_of(f), RectF { x: line.x + line.w * 0.5, w: line.w * 0.5 - 36.0, ..line }, &list_soft);
        let x = RectF { x: line.x + line.w - 28.0, w: 28.0, ..line };
        widgets::cross(p, ptr, x, 10.0);
        hits.push((x, CalHit::Remove(i)));
        fy += FEED_H;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "pictures to look at"]
    fn look_calendars() {
        let ev = |start: i64| crate::calendar::ics::Event { title: "".into(), start, end: start, all_day: false };
        feeds::pretend(&["Work", "Todoist"], vec![(0, ev(0)), (0, ev(1)), (1, ev(2))]);
        crate::ui::painter::shot::take("settings-calendars", 640, height(2) as u32, |p| {
            let mut hits = Vec::new();
            draw(p, &Pointer::default(), RectF { x: 0.0, y: 0.0, w: 640.0, h: height(2) }, 0, &mut hits);
        });
    }

    #[test]
    fn each_provider_opens_its_own_settings_over_https() {
        for p in &PROVIDERS {
            assert!(p.page.starts_with("https://"), "{}", p.name);
            assert!(p.steps.iter().all(|s| !s.is_empty()));
        }
        assert!(PROVIDERS[2].steps[1].contains("Calendar Subscription URL"));
    }

    #[test]
    fn what_a_link_came_to_is_said_plainly() {
        assert_eq!(words(&Check::Found { name: "Work".into(), events: 12 }), ("Found 12 events in Work \u{2713}".to_string(), Some(GOOD)));
        assert!(words(&Check::Found { name: "W".into(), events: 1 }).0.contains("1 event in"));
        assert_eq!(words(&Check::NotCalendar).1, Some(TROUBLE));
        assert_eq!(words(&Check::Idle).1, None);
        assert_eq!(height(0) + 2.0 * FEED_H, height(2));
    }
}
