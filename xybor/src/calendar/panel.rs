//! The Calendar tab: the picked day and its reminders at the left, its month
//! at the right.

use crate::i18n::{tr, trf};
use windows::Win32::Graphics::DirectWrite::{DWRITE_TEXT_METRICS, IDWriteTextLayout};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::WindowsAndMessaging::MB_ICONINFORMATION;

use super::dates::{Day, Month, distance, week_start};
use super::feeds;
use super::google;
use super::ics::Event;
use super::remind::{self, Reminder, Reminders, when_text};
use super::words::{self, DAY_MIN, Repeat, Why};
use crate::config::{Rgba, data_dir};
use crate::events::{AppEvent, EventSender};
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId, StripIndicator};
use crate::popups::PopupKind;
use crate::taskbar::clock::{clock_text, time_of};
use crate::todo::panel::TodoPanel;
use crate::ui::field::Field;
use crate::ui::glide::Request;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

/// The day's column, and the space between it and the month (DIP).
const DAY_W: f32 = 196.0;
const GAP: f32 = 18.0;
const HEAD_H: f32 = 26.0;
const NAMES_H: f32 = 18.0;
const BUTTON: f32 = 26.0;
/// The mark on the closed island for one that was missed.
const MISSED: Rgba = Rgba(0xFF, 0xC4, 0x4D, 0xFF);
/// The round mark on today and on the picked day.
const MARK: f32 = 24.0;
const WHEEL_NOTCH: i32 = 120;
/// The months the wheel glides through, counted from year 0.
const FIRST_MONTH: i32 = 1990 * 12;
const LAST_MONTH: i32 = 2060 * 12 + 11;

fn month_number(m: Month) -> i32 {
    m.year * 12 + i32::from(m.month) - 1
}

fn month_from(n: i32) -> Month {
    Month { year: n.div_euclid(12), month: n.rem_euclid(12) as u8 + 1 }
}
/// How often the time is looked at.
const TICK_MS: u32 = 1000;

/// The day itself, a reminder's row and the box to write one in.
const DAY_H: f32 = 64.0;
const ROW_H: f32 = 25.0;
const WRITE_H: f32 = 30.0;
/// Kept free at the end of a reminder for its remove button, and of an event.
const REMOVE_W: f32 = 24.0;
const GOOGLE_SPARE: f32 = 48.0;
const EVENT_SPARE: f32 = 2.0;
/// Four lines of a long one, and the line saying there are more.
const WORDS_MOST: f32 = 64.0;
const MORE_H: f32 = 15.0;

const GLYPH_BELL: char = '\u{EA8F}';
const GLYPH_DONE: char = '\u{E73E}';
const GLYPH_REMOVE: char = '\u{E711}';
const GLYPH_EDIT: char = '\u{E70F}';
const GLYPH_DELETE: char = '\u{E74D}';
const GLYPH_ADD: char = '\u{E710}';
const GLYPH_BACK: char = '\u{E76B}';
const GLYPH_ON: char = '\u{E76C}';
const GLYPH_DOWN: char = '\u{E70D}';

#[derive(Clone, Debug, PartialEq)]
pub enum CalAction {
    /// Months forward (or back).
    Move(i32),
    Pick(Day),
    Today,
    /// Into the box for a new reminder.
    Write,
    /// The one at this time, with these words.
    Remove(i64, String),
    /// Switch between month view and the task list.
    ToggleTasks,
    /// Switch the new-entry box between Google event and local reminder.
    ToggleEventMode,
    /// Delete a Google Calendar event by id.
    RemoveGoogle(String),
    /// Load a Google Calendar event into the entry box for editing.
    EditGoogle(String),
    /// Save what is in the entry box (same as Enter).
    SaveEntry,
    /// Clear the entry box and leave editing.
    CancelEntry,
    /// Show or hide the month picker.
    OpenPicker,
    /// Move the month picker a year back or on.
    PickerYear(i32),
    /// Choose a month in the picker.
    PickMonth(Month),
    /// Cycle the new Google event between once, daily, weekly, monthly and yearly.
    CycleRepeat,
    /// Turn one weekday (0 = Monday .. 6 = Sunday) on/off for a weekly repeat.
    ToggleWeekday(u8),
}

pub struct CalendarPanel {
    month: Month,
    picked: Day,
    week_starts: u8,
    /// Wheel movement not yet worth a month.
    wheel: i32,
    /// Where the months are scrolled to while they glide (a month number with
    /// a fraction), the height of one month as drawn, and what a click asks
    /// of the glide.
    month_pos: Option<f32>,
    grid_h: f32,
    request: Option<Request>,
    reminders: Reminders,
    field: Field,
    /// Rows of the day's reminders scrolled past, and whether the wheel is
    /// over them.
    first: usize,
    over_day: bool,
    /// The day's column as drawn last.
    day_area: RectF,
    popups: Vec<PopupKind>,
    todo: TodoPanel,
    show_tasks: bool,
    event_mode: bool,
    event_mode_defaulted: bool,
    /// Google event id, duration (minutes) and whether it is all day, while editing.
    editing: Option<(String, i64, bool)>,
    /// The month picker is over the grid, and the year it shows.
    picking: bool,
    pick_year: i32,
    /// How the next new Google event repeats, and its weekdays when weekly.
    repeat: Repeat,
    weekdays: u8,
}

impl CalendarPanel {
    /// Without reminders.
    fn bare() -> Self {
        let today = Day::today();
        CalendarPanel {
            month: Month::of(today),
            picked: today,
            week_starts: 0,
            wheel: 0,
            month_pos: None,
            grid_h: 0.0,
            request: None,
            reminders: Reminders::default(),
            field: Field::default(),
            first: 0,
            over_day: false,
            day_area: RectF::default(),
            popups: Vec::new(),
            todo: TodoPanel::new(),
            show_tasks: false,
            event_mode: false,
            event_mode_defaulted: false,
            editing: None,
            picking: false,
            pick_year: today.year,
            repeat: Repeat::Never,
            weekdays: 0,
        }
    }

    /// They are waited for from the start, whether the tab is opened or not.
    pub fn new(tx: &EventSender) -> Self {
        feeds::start(tx.clone());
        google::start();
        CalendarPanel { reminders: Reminders::load(data_dir().join("reminders.json"), Some(tx.clone())), ..Self::bare() }
    }

    /// Enter: the reminder is set, and its day shown. Otherwise the words
    /// stay, with what is missing below them.
    fn set_reminder(&mut self, now: i64) {
        let Ok((what, at)) = words::read(&self.field.text, self.picked, now) else { return };
        if self.reminders.add(&what, at) {
            self.field.text.clear();
            self.field.release();
            let day = Day::from_number(at.div_euclid(DAY_MIN));
            self.go_to(day);
            let mine = self.reminders.on(day).iter().position(|r| r.at == at && r.what == what).unwrap_or(0);
            self.first = mine;
        }
    }

    fn set_entry(&mut self, now: i64) {
        if let Some((id, _, all_day)) = self.editing.clone() {
            if let Ok(span) = words::read_event_for_day(&self.field.text, self.picked) {
                let mut at = span.at;
                let mut minutes = span.minutes;
                let make_all_day = all_day || span.all_day;
                if span.all_day {
                    at = Day::from_number(at.div_euclid(DAY_MIN)).number() * DAY_MIN;
                    minutes = DAY_MIN;
                }
                self.field.text.clear();
                self.editing = None;
                self.field.release();
                google::update_event(&id, &span.what, at, minutes, make_all_day);
            }
            return;
        }
        if self.event_mode && google::connected() {
            if let Ok(span) = words::read_event(&self.field.text, self.picked, now) {
                let repeat = if span.repeat != Repeat::Never { span.repeat } else { self.repeat };
                let mut at = span.at;
                let mut minutes = span.minutes;
                if span.all_day {
                    at = Day::from_number(at.div_euclid(DAY_MIN)).number() * DAY_MIN;
                    minutes = DAY_MIN;
                }
                let mut weekdays = if repeat == Repeat::Weekly {
                    if span.weekdays != 0 {
                        span.weekdays
                    } else {
                        self.weekdays
                    }
                } else {
                    0
                };
                if repeat == Repeat::Weekly {
                    if weekdays == 0 {
                        weekdays = 1 << Day::from_number(at.div_euclid(DAY_MIN)).weekday();
                    }
                    at = align_weekday(at, weekdays);
                }
                self.field.text.clear();
                self.repeat = Repeat::Never;
                self.weekdays = 0;
                self.field.release();
                google::create_event(&span.what, at, minutes, repeat, span.all_day, weekdays);
            }
            return;
        }
        self.set_reminder(now);
    }

    fn say_due(&mut self, now: i64) -> bool {
        let due = self.reminders.take_due(now);
        if due.is_empty() {
            return false;
        }
        self.popups.extend(due.iter().map(|r| PopupKind::Reminder { what: r.what.clone(), when: when_text(r.at, now) }));
        unsafe {
            let _ = MessageBeep(MB_ICONINFORMATION);
        }
        true
    }

    fn go_to(&mut self, d: Day) {
        self.picked = d;
        self.month = Month::of(d);
        self.month_pos = None;
        self.request = Some(Request::Stop);
        // Those still to come are what matters (events come first).
        let events = feeds::on(d).len() + google::on(d).len();
        self.first = if events > 0 { 0 } else { self.reminders.on(d).iter().position(|r| !r.said).unwrap_or(0) };
    }

    fn draw_day(&self, p: &mut Painter, r: RectF, today: Day) {
        let theme = p.theme.clone();
        let d = self.picked;
        let line = |size: f32, weight: u16, color: Rgba| TextStyle { size, weight, color, ..TextStyle::default() };
        let number = line(50.0, 600, theme.text);
        let nw = p.text_width(&d.day.to_string(), &number).ceil() + 2.0;
        p.text(&d.day.to_string(), RectF { y: r.y - 4.0, w: nw, ..r }, &number);
        let side = RectF { x: r.x + nw + 10.0, w: r.w - nw - 10.0, ..r };
        p.text(&d.text("dddd"), RectF { h: 20.0, ..side }, &line(14.5, 600, theme.accent));
        p.text(&format!("{}  ·  {}", distance(d, today), trf("W{}", &[&d.week()])), RectF { y: r.y + 19.0, h: 17.0, ..side }, &line(12.0, 400, theme.subtext));
        p.text(&clock_text().0, RectF { y: r.y + 35.0, h: 19.0, ..side }, &line(13.5, 600, theme.text));
    }

    fn draw_reminders(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let of_day = self.reminders.on(self.picked);
        let events = feeds::on(self.picked);
        let google_events = google::on(self.picked);
        if of_day.is_empty() && events.is_empty() && google_events.is_empty() {
            let st = TextStyle { size: 12.0, color: theme.subtext, ..TextStyle::default() };
            let next = self.reminders.next().next().map(|n| (when_text(n.at, remind::now()), n.what.clone()));
            p.text(tr("Nothing on this day"), RectF { h: 20.0, ..r }, &st);
            if let Some((when, what)) = next {
                p.text(&trf("Next: {}", &[&when]), RectF { y: r.y + 28.0, h: 17.0, ..r }, &TextStyle { weight: 600, ..st });
                p.text(&what, RectF { y: r.y + 45.0, h: 18.0, ..r }, &TextStyle { color: theme.text, ..st });
            }
            return;
        }
        let mut items: Vec<Item> = events
            .into_iter()
            .map(|(c, e)| Item::Event(c, e))
            .chain(google_events.into_iter().map(Item::Google))
            .chain(of_day.iter().map(|one| Item::Mine(one)))
            .collect();
        items.sort_by_key(Item::order);
        let rows: Vec<Row> = items.iter().map(|i| i.row(p, r.w, self.picked)).collect();
        let heights: Vec<f32> = rows.iter().map(|w| w.h).collect();
        let (first, shown) = fitting(&heights, self.first, r.h, MORE_H);
        self.first = first;
        let mut y = r.y;
        for ((item, row), h) in items.iter().zip(&rows).zip(&heights).skip(first).take(shown) {
            let at = RectF { y, h: *h, ..r };
            match item {
                Item::Mine(one) => {
                    row.draw(p, at, one);
                    let x = RectF { x: r.x + r.w - 22.0, w: 22.0, h: ROW_H, ..at };
                    p.icon(GLYPH_REMOVE, x, 9.0, theme.subtext);
                    hits.push(HitRegion { rect: x, action: Action::Cal(CalAction::Remove(one.at, one.what.clone())), drag: false });
                }
                Item::Event(colour, e) => draw_event(p, at, *colour, e, self.picked, row, 0.0),
                Item::Google(g) => {
                    if g.read_only {
                        // Google's own birthday/Gmail events can't be changed.
                        draw_event(p, at, Rgba(0x8E, 0xA4, 0xCC, 0xFF), &g.event, self.picked, row, 2.0);
                    } else {
                        hits.push(HitRegion { rect: at, action: Action::Cal(CalAction::EditGoogle(g.id.clone())), drag: false });
                        draw_event(p, at, google::COLOUR, &g.event, self.picked, row, GOOGLE_SPARE);
                        let del = RectF { x: r.x + r.w - 22.0, w: 22.0, h: ROW_H, ..at };
                        let edit = RectF { x: del.x - 24.0, w: 22.0, h: ROW_H, ..at };
                        p.icon(GLYPH_EDIT, edit, 9.0, theme.subtext);
                        p.icon(GLYPH_DELETE, del, 9.0, theme.subtext);
                        hits.push(HitRegion { rect: edit, action: Action::Cal(CalAction::EditGoogle(g.id.clone())), drag: false });
                        hits.push(HitRegion { rect: del, action: Action::Cal(CalAction::RemoveGoogle(g.id.clone())), drag: false });
                    }
                }
            }
            y += h;
        }
        let hidden = items.len() - shown;
        if hidden > 0 {
            let st = TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() };
            p.text(&trf("{} more, scroll here", &[&hidden]), RectF { x: r.x + 20.0, y, w: r.w - 20.0, h: MORE_H }, &st);
        }
    }

    /// The box for a new one, and above it what is understood so far.
    fn draw_write(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.round_rect(r, r.h / 2.0, Rgba(theme.text.0, theme.text.1, theme.text.2, if self.field.active() { 0x2A } else { 0x17 }));
        p.icon(GLYPH_ADD, RectF { x: r.x + 10.0, w: 14.0, ..r }, 10.0, theme.accent);
        let google_on = google::connected();
        let editing = self.editing.is_some();
        let active = self.field.active();
        let room = if active {
            52.0
        } else if google_on && !editing {
            54.0
        } else {
            0.0
        };
        let hint = if editing {
            tr("Edit event 15:30")
        } else if self.event_mode && google_on {
            tr("Event 15:30")
        } else {
            tr("Remind 15:30")
        };
        self.field.draw(p, RectF { x: r.x + 31.0, w: r.w - 43.0 - room, ..r }, hint, 12.5);
        hits.push(HitRegion { rect: r, action: Action::Cal(CalAction::Write), drag: false });
        if active {
            let cancel = RectF { x: r.x + r.w - 27.0, y: r.y + 4.0, w: 22.0, h: r.h - 8.0 };
            let save = RectF { x: cancel.x - 24.0, y: cancel.y, w: 22.0, h: cancel.h };
            let good = self.understood(remind::now()).is_some_and(|(_, good)| good);
            p.icon(GLYPH_DONE, save, 11.0, if good { theme.accent } else { theme.subtext });
            p.icon(GLYPH_REMOVE, cancel, 10.0, theme.subtext);
            hits.push(HitRegion { rect: save, action: Action::Cal(CalAction::SaveEntry), drag: false });
            hits.push(HitRegion { rect: cancel, action: Action::Cal(CalAction::CancelEntry), drag: false });
        } else if google_on && !editing {
            let b = RectF { x: r.x + r.w - 50.0, y: r.y + 4.0, w: 46.0, h: r.h - 8.0 };
            let on = self.event_mode;
            p.round_rect(b, b.h / 2.0, if on { theme.accent } else { Rgba(theme.text.0, theme.text.1, theme.text.2, 0x24) });
            let ink = if on { Rgba(0x10, 0x10, 0x12, 0xFF) } else { theme.text };
            p.text(if on { tr("Event") } else { tr("Remind") }, b, &TextStyle { size: 10.5, weight: 600, color: ink, align: Align::Center, ..TextStyle::default() });
            hits.push(HitRegion { rect: b, action: Action::Cal(CalAction::ToggleEventMode), drag: false });
        }
    }

    fn understood(&self, now: i64) -> Option<(String, bool)> {
        if !self.field.active() || self.field.text.trim().is_empty() {
            return None;
        }
        if self.editing.is_some() {
            return Some(match words::read_event_for_day(&self.field.text, self.picked) {
                Ok(span) => (format!("{}  ·  {}", tr("Save event"), when_text(span.at, now)), true),
                Err(Why::NoTime) => (tr("Add a time, like 6pm or 14:30-15:30").into(), false),
                Err(Why::Past) => (tr("That time is over").into(), false),
            });
        }
        if self.event_mode && google::connected() {
            return Some(match words::read_event(&self.field.text, self.picked, now) {
                Ok(span) => {
                    let repeat = if span.repeat != Repeat::Never { span.repeat } else { self.repeat };
                    let tail = if repeat != Repeat::Never { repeat_word(repeat).to_string() } else { span_words(span.minutes) };
                    (format!("{}  ·  {}", when_text(span.at, now), tail), true)
                }
                Err(Why::NoTime) => (tr("Add a time, like 6pm or 14:30-15:30").into(), false),
                Err(Why::Past) => (tr("That time is over").into(), false),
            });
        }
        Some(match words::read(&self.field.text, self.picked, now) {
            Ok((_, at)) => (format!("{}  ·  {}", when_text(at, now), tr("Enter")), true),
            Err(Why::NoTime) => (tr("Add a time, like 6pm or tomorrow").into(), false),
            Err(Why::Past) => (tr("That time is over").into(), false),
        })
    }

    fn draw_head(&self, p: &mut Painter, r: RectF, today: Day, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let tab = RectF { x: r.x + 2.0, y: r.y + 2.0, w: 64.0, h: r.h - 4.0 };
        p.round_rect(tab, tab.h / 2.0, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x1F));
        p.text(tr("Tasks"), tab, &TextStyle { size: 11.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() });
        hits.push(HitRegion { rect: tab, action: Action::Cal(CalAction::ToggleTasks), drag: false });
        let title_style = TextStyle { size: 14.0, weight: 600, color: theme.text, ..TextStyle::default() };
        let title = self.month.first().text("MMMM yyyy");
        let title_rect = RectF { x: r.x + 72.0, w: r.w - 210.0, ..r };
        p.text(&title, title_rect, &title_style);
        let tw = p.text_width(&title, &title_style).ceil();
        if tw + 18.0 <= title_rect.w {
            p.icon(GLYPH_DOWN, RectF { x: title_rect.x + tw + 4.0, w: 12.0, ..r }, 8.0, theme.subtext);
        }
        hits.push(HitRegion { rect: title_rect, action: Action::Cal(CalAction::OpenPicker), drag: false });
        let on = RectF { x: r.x + r.w - BUTTON, w: BUTTON, ..r };
        let back = RectF { x: on.x - BUTTON, ..on };
        for (cell, glyph, by) in [(back, GLYPH_BACK, -1), (on, GLYPH_ON, 1)] {
            p.icon(glyph, cell, 11.0, theme.text);
            hits.push(HitRegion { rect: cell, action: Action::Cal(CalAction::Move(by)), drag: false });
        }
        if self.month != Month::of(today) || self.picked != today {
            let st = TextStyle { size: 11.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
            // As wide as its word needs, at least as before.
            let w = (p.text_width(tr("Today"), &st).ceil() + 20.0).max(54.0);
            let b = RectF { x: back.x - 4.0 - w, y: r.y + 2.0, w, h: r.h - 4.0 };
            p.round_rect(b, b.h / 2.0, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x1F));
            p.text(tr("Today"), b, &st);
            hits.push(HitRegion { rect: b, action: Action::Cal(CalAction::Today), drag: false });
        }
    }

    /// A year at a glance to jump months without many clicks.
    fn draw_picker(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let year_rect = RectF { x: r.x, y: r.y, w: r.w, h: 24.0 };
        p.text(&self.pick_year.to_string(), year_rect, &TextStyle { size: 13.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() });
        let prev = RectF { x: r.x + 2.0, y: r.y + 1.0, w: 24.0, h: 22.0 };
        let next = RectF { x: r.x + r.w - 26.0, y: r.y + 1.0, w: 24.0, h: 22.0 };
        p.icon(GLYPH_BACK, prev, 9.0, theme.text);
        p.icon(GLYPH_ON, next, 9.0, theme.text);
        hits.push(HitRegion { rect: prev, action: Action::Cal(CalAction::PickerYear(-1)), drag: false });
        hits.push(HitRegion { rect: next, action: Action::Cal(CalAction::PickerYear(1)), drag: false });
        let grid = RectF { y: r.y + 28.0, h: r.h - 28.0, ..r };
        let (cw, ch) = (grid.w / 3.0, grid.h / 4.0);
        for m in 1..=12u8 {
            let i = usize::from(m - 1);
            let cell = RectF { x: grid.x + (i % 3) as f32 * cw + 4.0, y: grid.y + (i / 3) as f32 * ch + 3.0, w: cw - 8.0, h: ch - 6.0 };
            let target = Month { year: self.pick_year, month: m };
            let picked = target == Month::of(self.picked);
            let today_month = target == Month::of(Day::today());
            let current = target == self.month;
            if current {
                p.round_rect(cell, 8.0, theme.accent);
            } else if picked {
                p.round_rect(cell, 8.0, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x22));
            } else if today_month {
                p.round_rect_stroke(cell, 8.0, 1.0, Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0x90));
            }
            let ink = if current { on_accent(theme.accent) } else { theme.text };
            let weight = if current || picked || today_month { 600 } else { 400 };
            let label = target.first().text("MMMM");
            p.text(&label, cell, &TextStyle { size: 12.5, weight, color: ink, align: Align::Center, ..TextStyle::default() });
            hits.push(HitRegion { rect: cell, action: Action::Cal(CalAction::PickMonth(target)), drag: false });
        }
    }

    fn draw_month(&self, p: &mut Painter, r: RectF, today: Day, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let cw = r.w / 7.0;
        let name = TextStyle { size: 10.5, weight: 600, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
        for (i, d) in self.month.grid(self.week_starts)[..7].iter().enumerate() {
            p.text(&d.text("ddd"), RectF { x: r.x + i as f32 * cw, y: r.y, w: cw, h: NAMES_H }, &name);
        }
        // The months lie one under the other; the wheel glides along them and
        // the one that is nearest is the one the title names.
        let grid = RectF { y: r.y + NAMES_H, h: r.h - NAMES_H, ..r };
        let at = self.month_pos.unwrap_or(month_number(self.month) as f32);
        if (FIRST_MONTH..=LAST_MONTH).contains(&(at.round() as i32)) {
            let months = (LAST_MONTH - FIRST_MONTH + 1) as f32;
            crate::ui::scroll::report_paged(grid, (at - FIRST_MONTH as f32) * grid.h, months * grid.h, grid.h);
        }
        let first_hit = hits.len();
        p.push_clip(grid);
        let base = at.floor() as i32;
        for n in base..=base + 1 {
            let dy = (n as f32 - at) * grid.h;
            if dy.abs() < grid.h {
                self.draw_grid(p, grid, month_from(n), dy, today, hits);
            }
        }
        p.pop_clip();
        // Days scrolled out of view must not take clicks.
        let tail: Vec<HitRegion> = hits.split_off(first_hit);
        let (top, bottom) = (grid.y, grid.y + grid.h);
        hits.extend(tail.into_iter().filter_map(|h| {
            let (y0, y1) = (h.rect.y.max(top), (h.rect.y + h.rect.h).min(bottom));
            (y1 - y0 > 1.0).then_some(HitRegion { rect: RectF { y: y0, h: y1 - y0, ..h.rect }, ..h })
        }));
    }

    /// The six weeks of `month`, `dy` lower than `grid`'s top.
    fn draw_grid(&self, p: &mut Painter, grid: RectF, month: Month, dy: f32, today: Day, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let days = month.grid(self.week_starts);
        let (cw, ch) = (grid.w / 7.0, grid.h / 6.0);
        for (i, d) in days.iter().enumerate() {
            let cell = RectF { x: grid.x + (i % 7) as f32 * cw, y: grid.y + dy + (i / 7) as f32 * ch, w: cw, h: ch };
            let mark = RectF { x: cell.x + (cw - MARK) / 2.0, y: cell.y + (ch - MARK) / 2.0, w: MARK, h: MARK };
            p.light_as(mark, MARK / 2.0);
            let ours = Month::of(*d) == month;
            let color = if *d == today {
                p.round_rect(mark, MARK / 2.0, theme.accent);
                on_accent(theme.accent)
            } else {
                if *d == self.picked {
                    p.round_rect(mark, MARK / 2.0, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x2E));
                }
                let dim = Rgba(theme.subtext.0, theme.subtext.1, theme.subtext.2, theme.subtext.3 / 2);
                if ours { theme.text } else { dim }
            };
            let weight = if *d == today || *d == self.picked { 700 } else { 400 };
            let mine = self.reminders.on(*d).iter().any(|r| !r.said).then_some(theme.accent);
            let mut dots: Vec<Rgba> = mine.into_iter().chain(feeds::colours_on(*d)).collect();
            if google::has_on(*d) {
                dots.push(google::COLOUR);
            }
            let dots: Vec<Rgba> = dots.into_iter().take(MOST_DOTS).collect();
            let dots: Vec<Rgba> = if *d == today { dots.iter().map(|_| on_accent(theme.accent)).collect() } else { dots };
            for (k, c) in dots.iter().enumerate() {
                let x = cell.x + cw / 2.0 + (k as f32 - (dots.len() as f32 - 1.0) / 2.0) * DOT_GAP;
                p.circle(x, mark.y + MARK - 3.5, 1.8, *c);
            }
            p.text(&d.day.to_string(), cell, &TextStyle { size: 12.0, weight, color, align: Align::Center, ..TextStyle::default() });
            hits.push(HitRegion { rect: cell, action: Action::Cal(CalAction::Pick(*d)), drag: false });
        }
    }
}

/// The most dots under a day: a reminder's, then one per calendar.
const MOST_DOTS: usize = 3;
const DOT_GAP: f32 = 4.5;

/// One line of the day's list.
enum Item<'a> {
    /// An event of a followed calendar, in its colour.
    Event(Rgba, Event),
    /// An event from the signed-in Google Calendar.
    Google(google::GoogleEvent),
    Mine(&'a Reminder),
}

impl Item<'_> {
    /// All-day events first, then everything by time.
    fn order(&self) -> (bool, i64) {
        match self {
            Item::Event(_, e) => (!e.all_day, e.start),
            Item::Google(g) => (!g.event.all_day, g.event.start),
            Item::Mine(r) => (true, r.at),
        }
    }

    /// How it is laid out in a list `w` wide.
    fn row(&self, p: &Painter, w: f32, day: Day) -> Row {
        match self {
            Item::Event(_, e) => Row::fit(p, &event_time(e, day), &e.title, w, EVENT_SPARE, &event_style(p)),
            Item::Google(g) => Row::fit(
                p,
                &event_time(&g.event, day),
                &g.event.title,
                w,
                if g.read_only { EVENT_SPARE } else { GOOGLE_SPARE },
                &event_style(p),
            ),
            Item::Mine(one) => Row::fit(p, &Row::time(one), &one.what, w, REMOVE_W, &Row::style(p, one)),
        }
    }
}

/// When an event is, as the day's list says it.
fn event_time(e: &Event, day: Day) -> String {
    let midnight = day.number() * DAY_MIN;
    match () {
        _ if e.all_day => tr("All day").into(),
        _ if e.start < midnight => trf("Until {}", &[&time_of((e.end - midnight).clamp(0, DAY_MIN - 1) as u16)]),
        _ => time_of((e.start - midnight) as u16),
    }
}

fn event_style(p: &Painter) -> TextStyle {
    TextStyle { size: 12.0, weight: 600, color: p.theme.text, ..TextStyle::default() }
}

fn span_words(minutes: i64) -> String {
    let (h, m) = (minutes / 60, minutes % 60);
    match (h, m) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

fn repeat_word(repeat: Repeat) -> &'static str {
    match repeat {
        Repeat::Never => tr("Once"),
        Repeat::Daily => tr("Daily"),
        Repeat::Weekly => tr("Weekly"),
        Repeat::Monthly => tr("Monthly"),
        Repeat::Yearly => tr("Yearly"),
    }
}

/// Moves a local-minute time forward to the next day in `mask` (Monday = bit 0).
fn align_weekday(at: i64, mask: u8) -> i64 {
    let day = Day::from_number(at.div_euclid(DAY_MIN));
    let wd = day.weekday();
    if mask & (1 << wd) != 0 {
        return at;
    }
    for ahead in 1..=7u8 {
        if mask & (1 << ((wd + ahead) % 7)) != 0 {
            return at + i64::from(ahead) * DAY_MIN;
        }
    }
    at
}

/// Two-letter weekday name for a weekday toggle (0 = Monday).
fn weekday_label(i: u8) -> String {
    Day { year: 2026, month: 12, day: 7 + i }.text("ddd").chars().take(2).collect()
}

/// An event: its calendar's colour, when, and what; a long title goes below.
fn draw_event(p: &mut Painter, r: RectF, colour: Rgba, e: &Event, day: Day, row: &Row, spare: f32) {
    let line = RectF { h: ROW_H, ..r };
    p.round_rect(RectF { x: r.x + 5.0, y: line.y + 6.0, w: 3.0, h: r.h - 12.0 }, 1.5, colour);
    let when = event_time(e, day);
    let bold = event_style(p);
    let tw = p.text_width(&when, &bold).ceil() + 1.0;
    p.text(&when, RectF { x: r.x + 20.0, w: tw, ..line }, &bold);
    if row.draw_words(p, r, bold.color) {
        return;
    }
    let x = r.x + 20.0 + tw + 7.0;
    p.text(&e.title, RectF { x, w: (r.x + r.w - spare - x).max(0.0), ..line }, &TextStyle { weight: 400, ellipsis: true, ..bold });
}

/// Which of the rows show from `first` on in `room`, as (first, how many).
/// When not all do, `more` is kept free for saying so.
fn fitting(heights: &[f32], first: usize, room: f32, more: f32) -> (usize, usize) {
    if heights.iter().sum::<f32>() <= room {
        return (0, heights.len());
    }
    let fits = |h: &mut f32, row: &f32| {
        *h += row;
        (*h <= room - more).then_some(())
    };
    // The last page is full.
    let last = heights.iter().rev().scan(0.0, fits).count().max(1);
    let first = first.min(heights.len() - last);
    (first, heights[first..].iter().scan(0.0, fits).count().max(1))
}

/// A line of the day's list: on one line, or its words below the time.
struct Row {
    h: f32,
    lines: Option<IDWriteTextLayout>,
}

impl Row {
    fn time(one: &Reminder) -> String {
        time_of(one.at.rem_euclid(DAY_MIN) as u16)
    }

    fn style(p: &Painter, one: &Reminder) -> TextStyle {
        TextStyle { size: 12.0, weight: 600, color: if one.said { p.theme.subtext } else { p.theme.text }, ..TextStyle::default() }
    }

    /// `spare` is what is kept free at the end of the first line.
    fn fit(p: &Painter, when: &str, words: &str, w: f32, spare: f32, bold: &TextStyle) -> Row {
        let soft = TextStyle { weight: 400, ..*bold };
        let used = p.text_width(when, bold) + p.text_width(words, &soft);
        let lines = (used + 28.0 + spare > w).then(|| p.lines(words, w - 24.0, &soft)).flatten();
        let mut m = DWRITE_TEXT_METRICS::default();
        match lines {
            Some(l) if unsafe { l.GetMetrics(&mut m) }.is_ok() => Row { h: ROW_H + m.height.min(WORDS_MOST) + 1.0, lines: Some(l) },
            _ => Row { h: ROW_H, lines: None },
        }
    }

    fn draw(&self, p: &mut Painter, r: RectF, one: &Reminder) {
        let theme = p.theme.clone();
        let line = RectF { h: ROW_H, ..r };
        let (glyph, color) = if one.said { (GLYPH_DONE, theme.subtext) } else { (GLYPH_BELL, theme.accent) };
        p.icon(glyph, RectF { w: 14.0, ..line }, 11.0, color);
        let (time, at) = (Self::style(p, one), Self::time(one));
        let tw = p.text_width(&at, &time).ceil() + 1.0;
        p.text(&at, RectF { x: r.x + 20.0, w: tw, ..line }, &time);
        if !self.draw_words(p, r, time.color) {
            let x = r.x + 20.0 + tw + 7.0;
            p.text(&one.what, RectF { x, w: r.x + r.w - REMOVE_W - x, ..line }, &TextStyle { weight: 400, ..time });
        }
    }

    /// The words below the time; false when they go beside it.
    fn draw_words(&self, p: &mut Painter, r: RectF, color: Rgba) -> bool {
        let Some(l) = &self.lines else { return false };
        p.push_clip(RectF { y: r.y + ROW_H - 4.0, h: r.h - ROW_H + 3.0, ..r });
        p.draw_lines(l, r.x + 20.0, r.y + ROW_H - 4.0, color);
        p.pop_clip();
        true
    }
}

/// Black or white, whichever reads better on the accent.
fn on_accent(c: Rgba) -> Rgba {
    let light = 0.299 * f32::from(c.0) + 0.587 * f32::from(c.1) + 0.114 * f32::from(c.2);
    if light > 140.0 { Rgba(0x10, 0x10, 0x12, 0xFF) } else { Rgba(0xFF, 0xFF, 0xFF, 0xFF) }
}

impl Panel for CalendarPanel {
    fn id(&self) -> PanelId {
        PanelId::Calendar
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.todo.on_open(ctx);
        self.week_starts = week_start();
        self.wheel = 0;
        self.picking = false;
        self.go_to(Day::today());
        self.reminders.see();
        if !self.event_mode_defaulted && google::connected() {
            self.event_mode = true;
            self.event_mode_defaulted = true;
        }
        google::refresh();
    }

    fn on_close(&mut self, ctx: &mut Ctx) {
        self.todo.on_close(ctx);
        self.picking = false;
        self.field.release();
        self.reminders.see();
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let today = Day::today();
        let left = RectF { w: DAY_W, ..area };
        self.day_area = left;
        self.draw_day(p, RectF { h: DAY_H, ..left }, today);
        let write = RectF { y: left.y + left.h - WRITE_H, h: WRITE_H, ..left };
        let list = RectF { y: left.y + DAY_H, h: left.h - DAY_H - WRITE_H - 6.0, ..left };
        let understood = self.understood(remind::now());
        let notice = if understood.is_none() && !self.field.active() && google::connected() { google::ui().message } else { String::new() };
        let show_repeat = google::connected() && self.event_mode && self.editing.is_none();
        let hint_h = if understood.is_some() || show_repeat || !notice.is_empty() { 18.0 } else { 0.0 };
        self.draw_reminders(p, RectF { h: list.h - hint_h, ..list }, hits);
        let hint_y = write.y - hint_h - 3.0;
        let mut used_right = 0.0;
        let show_days = show_repeat && self.repeat == Repeat::Weekly && !self.field.active() && notice.is_empty();
        if show_repeat {
            let theme = p.theme.clone();
            let label = format!("\u{21bb} {}", repeat_word(self.repeat));
            let st = TextStyle { size: 10.5, weight: 600, ..TextStyle::default() };
            let w = p.text_width(&label, &st).ceil() + 16.0;
            let pill = RectF { x: list.x + list.w - w, y: hint_y, w, h: hint_h };
            let (fill, ink) = if self.repeat != Repeat::Never {
                (theme.accent, on_accent(theme.accent))
            } else {
                (Rgba(theme.text.0, theme.text.1, theme.text.2, 0x22), theme.text)
            };
            p.round_rect(pill, 9.0, fill);
            p.text(&label, pill, &TextStyle { color: ink, align: Align::Center, ..st });
            hits.push(HitRegion { rect: pill, action: Action::Cal(CalAction::CycleRepeat), drag: false });
            used_right = w + 4.0;
        }
        if show_days {
            let theme = p.theme.clone();
            let room = (list.w - used_right).max(0.0);
            let step = (room / 7.0).min(18.0);
            let start_x = list.x + 2.0;
            let cy = hint_y + hint_h / 2.0;
            for i in 0..7u8 {
                let on = self.weekdays & (1 << i) != 0;
                let cx = start_x + (f32::from(i) + 0.5) * step;
                let fill = if on { theme.accent } else { Rgba(theme.text.0, theme.text.1, theme.text.2, 0x20) };
                let ink = if on { on_accent(theme.accent) } else { theme.subtext };
                p.circle(cx, cy, 6.8, fill);
                let cell = RectF { x: start_x + f32::from(i) * step, y: hint_y, w: step, h: hint_h };
                p.text(&weekday_label(i), cell, &TextStyle { size: 8.5, weight: 600, color: ink, align: Align::Center, ..TextStyle::default() });
                hits.push(HitRegion { rect: cell, action: Action::Cal(CalAction::ToggleWeekday(i)), drag: false });
            }
        }
        if let Some((words, good)) = understood {
            let color = if good { p.theme.accent } else { p.theme.subtext };
            let room = (list.w - 4.0 - used_right).max(0.0);
            p.text(&words, RectF { x: list.x + 4.0, y: hint_y, w: room, h: hint_h }, &TextStyle { size: 11.5, weight: 600, color, ..TextStyle::default() });
        } else if !notice.is_empty() {
            let room = (list.w - 4.0 - used_right).max(0.0);
            p.text(&notice, RectF { x: list.x + 4.0, y: hint_y, w: room, h: hint_h }, &TextStyle { size: 11.0, weight: 600, color: Rgba(0xFF, 0xC4, 0x4D, 0xFF), ..TextStyle::default() });
        }
        self.draw_write(p, write, hits);
        let right = RectF { x: area.x + DAY_W + GAP, w: area.w - DAY_W - GAP, ..area };
        if self.show_tasks {
            let head = RectF { h: HEAD_H, ..right };
            let b = RectF { x: head.x + 2.0, y: head.y + 2.0, w: 78.0, h: head.h - 4.0 };
            p.round_rect(b, b.h / 2.0, Rgba(p.theme.text.0, p.theme.text.1, p.theme.text.2, 0x1F));
            p.text(tr("Calendar"), b, &TextStyle { size: 11.5, weight: 600, color: p.theme.text, align: Align::Center, ..TextStyle::default() });
            hits.push(HitRegion { rect: b, action: Action::Cal(CalAction::ToggleTasks), drag: false });
            self.todo.draw(p, RectF { y: right.y + HEAD_H + 4.0, h: right.h - HEAD_H - 4.0, ..right }, hits);
        } else {
            self.grid_h = (right.h - HEAD_H - 2.0 - NAMES_H).max(1.0);
            if let Some(at) = self.month_pos {
                self.month = month_from(at.round() as i32);
            }
            self.draw_head(p, RectF { h: HEAD_H, ..right }, today, hits);
            let body = RectF { y: right.y + HEAD_H + 2.0, h: right.h - HEAD_H - 2.0, ..right };
            if self.picking {
                self.draw_picker(p, body, hits);
            } else {
                self.draw_month(p, body, today, hits);
            }
        }
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        if matches!(a, Action::Todo(_)) {
            return self.show_tasks && self.todo.on_action(a, ctx);
        }
        let Action::Cal(a) = a else { return false };
        match a {
            CalAction::ToggleTasks => {
                self.show_tasks = !self.show_tasks;
                self.picking = false;
            }
            CalAction::ToggleEventMode => {
                self.editing = None;
                self.field.text.clear();
                self.event_mode = !self.event_mode;
            }
            CalAction::RemoveGoogle(id) => {
                if self.editing.as_ref().is_some_and(|(eid, _, _)| eid == id) {
                    self.editing = None;
                    self.field.text.clear();
                }
                google::delete_event(id);
            }
            CalAction::EditGoogle(id) => {
                if let Some(g) = google::find(id) {
                    let duration = (g.event.end - g.event.start).max(1);
                    self.editing = Some((g.id.clone(), duration, g.event.all_day));
                    self.event_mode = true;
                    self.picking = false;
                    let day = Day::from_number(g.event.start.div_euclid(DAY_MIN));
                    self.picked = day;
                    self.month = Month::of(day);
                    let start = g.event.start.rem_euclid(DAY_MIN);
                    let end = (start + duration).rem_euclid(DAY_MIN);
                    self.field.text = format!("{} {:02}:{:02}-{:02}:{:02}", g.event.title, start / 60, start % 60, end / 60, end % 60);
                    self.field.focus(ctx.hwnd);
                }
            }
            CalAction::SaveEntry => {
                self.set_entry(remind::now())
            }
            CalAction::CancelEntry => {
                self.editing = None;
                self.field.text.clear();
                self.field.release();
            }
            CalAction::CycleRepeat => {
                self.repeat = match self.repeat {
                    Repeat::Never => Repeat::Daily,
                    Repeat::Daily => Repeat::Weekly,
                    Repeat::Weekly => Repeat::Monthly,
                    Repeat::Monthly => Repeat::Yearly,
                    Repeat::Yearly => Repeat::Never,
                };
                if self.repeat == Repeat::Weekly {
                    if self.weekdays == 0 {
                        self.weekdays = 1 << self.picked.weekday();
                    }
                } else {
                    self.weekdays = 0;
                }
            }
            CalAction::ToggleWeekday(day) => {
                if *day < 7 && self.repeat == Repeat::Weekly {
                    let bit = 1u8 << *day;
                    if self.weekdays & bit != 0 {
                        if self.weekdays != bit {
                            self.weekdays &= !bit;
                        }
                    } else {
                        self.weekdays |= bit;
                    }
                }
            }
            CalAction::OpenPicker => {
                self.picking = !self.picking;
                self.pick_year = self.month.year;
                self.month_pos = None;
                self.request = Some(Request::Stop);
            }
            CalAction::PickerYear(by) => {
                self.pick_year = (self.pick_year + by).clamp(1700, 2500);
            }
            CalAction::PickMonth(m) => {
                let first = m.first().number();
                let days = m.moved(1).first().number() - first;
                let day = self.picked.day.min(days as u8).max(1);
                self.go_to(Day { year: m.year, month: m.month, day });
                self.picking = false;
            }
            CalAction::Move(by) => {
                self.picking = false;
                let slides = (FIRST_MONTH..=LAST_MONTH).contains(&month_number(self.month.moved(*by)));
                if slides && self.grid_h > 1.0 && crate::ui::hover::animations_on() {
                    // Glides there; a second press goes on from where the first is going.
                    self.request = Some(Request::By(*by as f32 * self.grid_h));
                } else {
                    self.month = self.month.moved(*by);
                    self.month_pos = None;
                    self.request = Some(Request::Stop);
                }
            }
            CalAction::Pick(d) => self.go_to(*d),
            CalAction::Today => {
                self.picking = false;
                self.go_to(Day::today());
            }
            CalAction::Write => self.field.focus(ctx.hwnd),
            CalAction::Remove(at, what) => self.reminders.remove(*at, what),
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, _ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::ReminderDue => self.say_due(remind::now()),
            AppEvent::CalendarsChanged => true,
            AppEvent::EventSoon { what, at } => {
                self.popups.push(PopupKind::Reminder { what: what.clone(), when: when_text(*at, remind::now()) });
                true
            }
            _ => false,
        }
    }

    fn on_char(&mut self, c: char, ctx: &mut Ctx) -> bool {
        if !self.field.active() {
            return self.show_tasks && self.todo.on_char(c, ctx);
        }
        match c {
            '\r' => self.set_entry(remind::now()),
            '\u{1b}' => {
                self.editing = None;
                self.field.text.clear();
                self.field.release();
            }
            c => self.field.type_char(c),
        }
        true
    }

    fn holds_open(&self) -> bool {
        self.field.has_keyboard() || (self.show_tasks && self.todo.holds_open())
    }

    fn take_popups(&mut self) -> Vec<PopupKind> {
        std::mem::take(&mut self.popups)
    }

    /// One was said that the user may have missed.
    fn strip_indicator(&self) -> Option<StripIndicator> {
        self.reminders.unseen().then_some(StripIndicator { glyph: GLYPH_BELL, color: MISSED, badge: None })
    }

    fn on_hover(&mut self, x: f32, y: f32) {
        self.over_day = self.day_area.contains(x, y);
    }

    fn tick_ms(&self) -> Option<u32> {
        Some(TICK_MS)
    }

    fn smooth_wheel(&self) -> bool {
        true
    }

    fn set_scroll(&mut self, offset: f32) {
        if self.grid_h > 0.0 {
            self.month_pos = Some(FIRST_MONTH as f32 + offset / self.grid_h);
        }
    }

    fn glide_request(&mut self) -> Option<Request> {
        self.request.take()
    }

    /// One notch, one month; touchpads send notches in small pieces. (Over the
    /// months the wheel glides instead, unless animations are off.)
    fn on_wheel(&mut self, delta: i32) -> bool {
        self.wheel += delta;
        let notches = self.wheel / WHEEL_NOTCH;
        self.wheel -= notches * WHEEL_NOTCH;
        if self.over_day {
            self.first = self.first.saturating_add_signed(-notches as isize);
            return notches != 0;
        }
        self.month = self.month.moved(-notches);
        self.month_pos = None;
        notches != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_says_when_it_is_on_the_day_shown() {
        let d = Day { year: 2026, month: 12, day: 10 };
        let midnight = d.number() * DAY_MIN;
        let ev = |start: i64, end: i64, all_day| Event { title: "".into(), start, end, all_day };
        assert_eq!(event_time(&ev(midnight, midnight + DAY_MIN, true), d), "All day");
        assert_eq!(event_time(&ev(midnight + 570, midnight + 600, false), d), time_of(570));
        assert_eq!(event_time(&ev(midnight - 60, midnight + 90, false), d), format!("Until {}", time_of(90)));
    }

    #[test]
    fn a_long_event_title_goes_on_below_its_time() {
        let e = |title: &str| Item::Event(Rgba(0, 0, 0, 0xFF), Event { title: title.into(), start: 600, end: 660, all_day: false });
        let mut heights = Vec::new();
        crate::ui::painter::shot::take("event-rows", 196, 60, |p| {
            heights = ["Stand-up", "Assignment 2: compare two sorting algorithms"].map(|t| e(t).row(p, DAY_W, Day::from_number(0)).h).to_vec();
        });
        assert_eq!(heights[0], ROW_H);
        assert!(heights[1] > ROW_H + 20.0, "{heights:?}");
    }

    #[test]
    fn the_wheel_moves_whole_months_and_collects_small_steps() {
        let mut c = CalendarPanel::bare();
        c.month = Month { year: 2026, month: 12 };
        assert!(c.on_wheel(-120));
        assert_eq!(c.month, Month { year: 2027, month: 1 });
        assert!(!c.on_wheel(60));
        assert!(c.on_wheel(60));
        assert_eq!(c.month, Month { year: 2026, month: 12 });
    }

    #[test]
    fn months_are_counted_and_named_back() {
        for (y, m) in [(1990, 1), (2026, 12), (2060, 12)] {
            let month = Month { year: y, month: m };
            assert_eq!(month_from(month_number(month)), month);
        }
        assert_eq!(month_number(Month { year: 2027, month: 1 }), month_number(Month { year: 2026, month: 12 }) + 1);
    }

    #[test]
    fn a_month_that_glides_is_named_by_the_nearest() {
        let mut c = CalendarPanel::bare();
        c.grid_h = 100.0;
        c.set_scroll((month_number(Month { year: 2026, month: 12 }) - FIRST_MONTH) as f32 * 100.0 + 60.0);
        assert_eq!(month_from(c.month_pos.unwrap().round() as i32), Month { year: 2027, month: 1 });
    }

    #[test]
    fn picking_a_neighbouring_months_day_goes_there() {
        let mut c = CalendarPanel::bare();
        c.go_to(Day { year: 2027, month: 1, day: 2 });
        assert_eq!((c.month, c.picked.day), (Month { year: 2027, month: 1 }, 2));
    }

    #[test]
    fn a_reminder_goes_to_its_day_and_words_without_a_time_stay() {
        let now = 20_794 * DAY_MIN + 14 * 60;
        let mut c = CalendarPanel::bare();
        c.picked = Day::from_number(20_794);
        c.field.text = "call mum".into();
        c.set_reminder(now);
        assert_eq!(c.field.text, "call mum");
        c.field.text = "call mum tomorrow 6pm".into();
        c.set_reminder(now);
        assert_eq!((c.field.text.as_str(), c.picked.number()), ("", 20_795));
        assert_eq!(c.reminders.on(c.picked).len(), 1);
    }

    #[test]
    fn a_full_day_scrolls_to_its_last_reminder_and_no_further() {
        assert_eq!(fitting(&[25.0, 25.0], 5, 100.0, 15.0), (0, 2));
        let many = [25.0; 7];
        assert_eq!(fitting(&many, 0, 100.0, 15.0), (0, 3));
        assert_eq!(fitting(&many, 2, 100.0, 15.0), (2, 3));
        assert_eq!(fitting(&many, 99, 100.0, 15.0), (4, 3));
        // Long ones: at least one always shows.
        assert_eq!(fitting(&[25.0, 89.0, 25.0], 1, 80.0, 15.0), (1, 1));
    }

    #[test]
    fn numbers_stay_readable_on_any_accent() {
        assert_eq!(on_accent(Rgba(0x2B, 0xE4, 0xEA, 0xFF)).0, 0x10);
        assert_eq!(on_accent(Rgba(0x10, 0x20, 0x90, 0xFF)).0, 0xFF);
    }

    /// Its other looks: typing with a full day, and an empty day.
    #[test]
    #[ignore = "pictures to look at"]
    fn look_calendar() {
        let small = std::env::var("NP_WIDTH").is_ok_and(|w| w == "520");
        let mut c = CalendarPanel::bare();
        let today = Day::today().number() * DAY_MIN;
        c.reminders.add("Ask the landlord about the broken window in the kitchen", today + 2 * DAY_MIN + 600);
        if small {
            c.picked = Day::from_number(Day::today().number() + 2);
            c.field = Field::typed("");
        } else {
            for (i, what) in ["Stretch", "Ask the landlord about the broken window", "Water the plants", "Call Mum", "Read", "Sleep"].iter().enumerate() {
                c.reminders.add(what, today + i as i64 * 60);
            }
            c.reminders.take_due(today + 100);
            c.field = Field::typed("ask about the broken window in the kitchen tomorrow at 18:30");
        }
        crate::ui::painter::shot::tab(PanelId::Calendar, |p, area, hits| c.draw(p, area, hits));
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn look_calendar_with_events() {
        let mut c = CalendarPanel::bare();
        let today = Day::today().number() * DAY_MIN;
        c.reminders.add("Call Mum", today + 18 * 60);
        let ev = |title: &str, start: i64, len: i64, all_day| Event { title: title.into(), start, end: start + len, all_day };
        feeds::pretend(
            &["Work", "Todoist"],
            vec![
                (0, ev("Stand-up", today + 9 * 60 + 30, 15, false)),
                (0, ev("Design review with the whole team", today + 14 * 60, 60, false)),
                (1, ev("Pay rent", today, DAY_MIN, true)),
                (0, ev("Sync", today + 3 * DAY_MIN + 600, 30, false)),
                (1, ev("Groceries", today + 3 * DAY_MIN, DAY_MIN, true)),
            ],
        );
        crate::ui::painter::shot::tab_as("tab-calendar-events", PanelId::Calendar, |p, area, hits| c.draw(p, area, hits));
    }

    /// A reminder being typed, letter by letter, and then set.
    #[test]
    #[ignore = "for scripts/film.py"]
    fn film_calendar() {
        use crate::ui::painter::shot;
        let text = "call mum tomorrow 6pm";
        let mut c = CalendarPanel::bare();
        for i in 0..=text.len() {
            c.field = Field::typed(&text[..i]);
            shot::tab_as(&format!("film-calendar-{i:03}"), PanelId::Calendar, |p, area, hits| c.draw(p, area, hits));
        }
        c.set_reminder(remind::now());
        shot::tab_as(&format!("film-calendar-{:03}", text.len() + 1), PanelId::Calendar, |p, area, hits| c.draw(p, area, hits));
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_calendar() {
        let mut c = CalendarPanel::bare();
        let today = Day::today().number() * DAY_MIN;
        for (what, day, hour) in [("Water the plants", 0, 19), ("Call Mum", 0, 21), ("Dentist", 3, 10), ("Hand in the report", 8, 9), ("Film night", 12, 20)] {
            c.reminders.add(what, today + day * DAY_MIN + hour * 60);
        }
        crate::ui::painter::shot::tab(PanelId::Calendar, |p, area, hits| c.draw(p, area, hits));
    }
}
