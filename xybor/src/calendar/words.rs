//! "call mum 6pm" into what and when (pure). Times are minutes of local time
//! since 1970, as the clock on the wall shows them.

use super::dates::{Day, Month};

pub const DAY_MIN: i64 = 24 * 60;
/// A day without a time means this one (9:00), "tonight" this one (20:00).
const MORNING: i64 = 9 * 60;
const EVENING: i64 = 20 * 60;
/// From this hour on a bare "7" or "at 7" on another day is in the morning.
const DAY_STARTS: u32 = 7;
/// The furthest "in 3 hours", "in 2 weeks" can be.
const MOST_IN: i64 = 100_000;

/// Words that belong to the time after them.
const LINKS: [&str; 8] = ["at", "@", "on", "by", "next", "this", "around", "from"];
const LEADS: [&str; 3] = ["remind me to ", "remind me ", "reminder "];

const WEEKDAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
const MONTHS: [&str; 12] = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];

/// Why there is no reminder in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    NoTime,
    Past,
}

/// A time as it was written.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Clock {
    minute: i64,
    /// Could be in the morning or in the evening.
    either: bool,
}

/// The words, and which of them are about the time.
struct Words<'a> {
    all: Vec<&'a str>,
    low: Vec<String>,
    used: Vec<bool>,
}

impl<'a> Words<'a> {
    fn new(text: &'a str) -> Self {
        let all: Vec<&str> = text.split_whitespace().collect();
        let low: Vec<String> = all.iter().map(|w| w.trim_end_matches([',', ';', '!', '?', '.']).to_lowercase()).collect();
        Words { used: vec![false; all.len()], all, low }
    }

    fn at(&self, i: usize) -> &str {
        self.low.get(i).map_or("", String::as_str)
    }

    fn before(&self, i: usize) -> &str {
        i.checked_sub(1).map_or("", |b| self.at(b))
    }

    /// Takes `n` words from `i` on, and what leads up to them.
    fn take(&mut self, i: usize, n: usize) {
        self.used[i..i + n].fill(true);
        let mut b = i;
        while b > 0 && !self.used[b - 1] && LINKS.contains(&self.before(b)) {
            b -= 1;
            self.used[b] = true;
        }
    }

    fn rest(&self) -> String {
        let left: Vec<&str> = self.all.iter().zip(&self.used).filter(|(_, u)| !**u).map(|(w, _)| *w).collect();
        left.join(" ")
    }
}

/// "6", "6:30", "6.30" as hour and minute.
fn hour_minute(s: &str) -> Option<(u32, u32)> {
    let digits = |s: &str, most: usize| (!s.is_empty() && s.len() <= most && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten();
    match s.split_once([':', '.']) {
        Some((h, m)) if m.len() == 2 => Some((digits(h, 2)?, digits(m, 2).filter(|m| *m < 60)?)),
        Some(_) => None,
        None => Some((digits(s, 2)?, 0)),
    }
}

/// With "am" or "pm" after it.
fn with_half(s: &str, half: &str) -> Option<Clock> {
    let late = match half {
        "am" | "a.m" => 0,
        "pm" | "p.m" => 12,
        _ => return None,
    };
    let (h, m) = hour_minute(s).filter(|(h, _)| (1..=12).contains(h))?;
    Some(Clock { minute: i64::from((h % 12 + late) * 60 + m), either: false })
}

/// `s` is a time by itself; `led`: after "at", where less will do.
fn clock(s: &str, led: bool) -> Option<Clock> {
    match s {
        "noon" => return Some(Clock { minute: 12 * 60, either: false }),
        "midnight" => return Some(Clock { minute: DAY_MIN, either: false }),
        _ => {}
    }
    if let Some(c) = ["am", "pm", "a.m", "p.m"].iter().find_map(|half| with_half(s.strip_suffix(half)?, half)) {
        return Some(c);
    }
    if !led && !s.contains(':') {
        return None;
    }
    let (h, m) = hour_minute(s).filter(|(h, _)| *h < 24)?;
    Some(Clock { minute: i64::from(h * 60 + m), either: (1..12).contains(&h) && !s.starts_with('0') })
}

/// The time in the words; the last one counts.
fn find_clock(w: &mut Words) -> Option<(usize, Clock)> {
    for i in (0..w.low.len()).rev().filter(|i| !w.used[*i]).collect::<Vec<_>>() {
        if let Some(c) = with_half(w.at(i).trim_start_matches('@'), w.at(i + 1)) {
            w.take(i, 2);
            return Some((i, c));
        }
        if let Some(c) = clock(w.at(i).trim_start_matches('@'), w.at(i).starts_with('@')) {
            w.take(i, 1);
            return Some((i, c));
        }
    }
    // "at 6", unless more follows it ("at 5 Park Street").
    for i in (1..w.low.len()).rev() {
        let ends = i + 1 == w.low.len() || w.used[i + 1];
        if ends && !w.used[i] && matches!(w.before(i), "at" | "@") {
            if let Some(c) = clock(w.at(i), true) {
                w.take(i, 1);
                return Some((i, c));
            }
        }
    }
    None
}

/// "in 10 minutes", "in 2h", "in half an hour", "in 3 days": minutes from now.
fn find_in(w: &mut Words) -> Option<i64> {
    for i in 0..w.low.len().saturating_sub(1) {
        if w.at(i) != "in" {
            continue;
        }
        if w.at(i + 1) == "half" && w.at(i + 2) == "an" && w.at(i + 3) == "hour" {
            w.take(i, 4);
            return Some(30);
        }
        let (number, unit) = w.at(i + 1).split_at(w.at(i + 1).find(|c: char| !c.is_ascii_digit()).unwrap_or(w.at(i + 1).len()));
        let (n, unit, words) = match (number, unit) {
            ("", "a" | "an" | "one") => (1, w.at(i + 2), 3),
            ("", _) => continue,
            (n, "") => (n.parse().unwrap_or(0), w.at(i + 2), 3),
            (n, unit) => (n.parse().unwrap_or(0), unit, 2),
        };
        let each = match unit {
            "m" | "min" | "mins" | "minute" | "minutes" => 1,
            "h" | "hr" | "hrs" | "hour" | "hours" => 60,
            "d" | "day" | "days" => DAY_MIN,
            "week" | "weeks" => 7 * DAY_MIN,
            _ => continue,
        };
        if (1..=MOST_IN).contains(&n) {
            w.take(i, words);
            return Some(n * each);
        }
    }
    None
}

/// The place in `names` of `s`, written out or as its first letters.
fn named(names: &[&str], s: &str) -> Option<usize> {
    names.iter().position(|n| *n == s || (s.len() >= 3 && s.len() <= 4 && n.starts_with(s)))
}

/// 1..=31 out of "12", "12th", "3rd".
fn day_number(s: &str) -> Option<u8> {
    let digits = ["st", "nd", "rd", "th"].iter().find_map(|e| s.strip_suffix(e)).unwrap_or(s);
    digits.parse().ok().filter(|d| digits.len() <= 2 && (1..=31).contains(d))
}

/// The next `day`.`month` that isn't over.
fn next_date(month: u8, day: u8, today: Day) -> Option<Day> {
    let there = |d: &Day| Month::of(Day::from_number(d.number())) == Month::of(*d);
    (0..=8).map(|y| Day { year: today.year + y, month, day }).find(|d| there(d) && *d >= today)
}

/// A day in the words. `time`: where the time was found; short names of
/// weekdays count only next to it ("fri 3pm", not "sun cream").
fn find_day(w: &mut Words, time: Option<usize>, today: Day) -> Option<(Day, bool)> {
    for i in 0..w.low.len() {
        if w.used[i] {
            continue;
        }
        let ahead = match w.at(i) {
            "today" => Some((0, false)),
            "tonight" => Some((0, true)),
            "tomorrow" | "tmrw" | "tmr" => Some((1, false)),
            _ => None,
        };
        if let Some((n, tonight)) = ahead {
            w.take(i, 1);
            return Some((Day::from_number(today.number() + n), tonight));
        }
        let by_time = time.is_some_and(|_| (i > 0 && w.used[i - 1]) || w.used.get(i + 1) == Some(&true));
        let led = matches!(w.before(i), "on" | "next" | "this" | "by");
        if let Some(n) = named(&WEEKDAYS, w.at(i)).filter(|n| WEEKDAYS[*n] == w.at(i) || by_time || led) {
            let on = (n as i64 - i64::from(today.weekday())).rem_euclid(7);
            w.take(i, 1);
            // "Next" and a day is never today.
            return Some((Day::from_number(today.number() + if on == 0 { 7 } else { on }), false));
        }
        for (m, d) in [(i, i + 1), (i + 1, i)] {
            let free = !w.used.get(m).is_none_or(|u| *u) && !w.used.get(d).is_none_or(|u| *u);
            if let (true, Some(month), Some(day)) = (free, named(&MONTHS, w.at(m)), day_number(w.at(d))) {
                let date = next_date(month as u8 + 1, day, today)?;
                w.take(i, 2);
                return Some((date, false));
            }
        }
    }
    None
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// What to say, and when. `picked` is the day on show, for text that names none.
pub fn read(text: &str, picked: Day, now: i64) -> Result<(String, i64), Why> {
    let low = text.trim_start().to_lowercase();
    let text = LEADS.iter().find(|l| low.starts_with(**l)).and_then(|l| text.trim_start().get(l.len()..)).unwrap_or(text);
    let mut w = Words::new(text);
    let today = Day::from_number(now.div_euclid(DAY_MIN));
    let ahead = find_in(&mut w);
    let at = match ahead {
        Some(m) if m % DAY_MIN != 0 => now + m,
        _ => {
            let time = find_clock(&mut w);
            let named = match ahead {
                Some(m) => Some((Day::from_number(today.number() + m / DAY_MIN), false)),
                None => find_day(&mut w, time.map(|t| t.0), today),
            };
            when(time.map(|t| t.1), named, picked.max(today), today, now)?
        }
    };
    let what = capital(w.rest().trim_end_matches([',', ';', '-', ' ']));
    Ok((if what.is_empty() { crate::i18n::tr("Reminder").into() } else { what }, at))
}

/// Like `read`, but for editing an existing event on `day`: the title is kept
/// as written (day words in it are not eaten), the time is required, and the
/// time may be in the past.
pub fn read_for_day(text: &str, day: Day) -> Result<(String, i64), Why> {
    let low = text.trim_start().to_lowercase();
    let text = LEADS.iter().find(|l| low.starts_with(**l)).and_then(|l| text.trim_start().get(l.len()..)).unwrap_or(text);
    let mut w = Words::new(text);
    let (_, clock) = find_clock(&mut w).ok_or(Why::NoTime)?;
    let minute = clock.minute + if clock.either && clock.minute < i64::from(DAY_STARTS) * 60 { DAY_MIN / 2 } else { 0 };
    let at = (day.number() + minute.div_euclid(DAY_MIN)) * DAY_MIN + minute.rem_euclid(DAY_MIN);
    let what = capital(w.rest().trim_end_matches([',', ';', '-', ' ']));
    Ok((if what.is_empty() { crate::i18n::tr("Event").into() } else { what }, at))
}

/// How an event repeats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Never,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Repeat {
    /// The RRULE for Google Calendar; `weekdays` is a Monday-first bitmask
    /// used when repeating weekly.
    pub fn rule(self, weekdays: u8) -> Option<String> {
        const CODES: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
        match self {
            Repeat::Never => None,
            Repeat::Daily => Some("RRULE:FREQ=DAILY".into()),
            Repeat::Weekly => {
                let days: Vec<&str> = CODES.iter().enumerate().filter(|(i, _)| weekdays & (1 << i) != 0).map(|(_, c)| *c).collect();
                Some(if days.is_empty() { "RRULE:FREQ=WEEKLY".into() } else { format!("RRULE:FREQ=WEEKLY;BYDAY={}", days.join(",")) })
            }
            Repeat::Monthly => Some("RRULE:FREQ=MONTHLY".into()),
            Repeat::Yearly => Some("RRULE:FREQ=YEARLY".into()),
        }
    }
}

/// A Google event as read from words: what, when, how long, and whether it
/// repeats or takes the whole day. `weekdays` is a Monday-first bitmask for a
/// weekly repeat (0 when every day/not weekly).
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub what: String,
    pub at: i64,
    pub minutes: i64,
    pub repeat: Repeat,
    pub all_day: bool,
    pub weekdays: u8,
}

struct SpanOpts {
    minutes: i64,
    repeat: Repeat,
    all_day: bool,
    weekdays: u8,
}

const EVENT_MINUTES: i64 = 60;
const SPAN_MOST: i64 = 7 * DAY_MIN;

/// A new event: like `read`, with ranges, lengths, repeats and weekdays.
pub fn read_event(text: &str, picked: Day, now: i64) -> Result<Span, Why> {
    let today = Day::from_number(now.div_euclid(DAY_MIN));
    let (text, opts) = event_words(text, today, true);
    let (what, at) = read(&text, picked, now)?;
    Ok(Span { what, at, minutes: opts.minutes, repeat: opts.repeat, all_day: opts.all_day, weekdays: opts.weekdays })
}

/// An event being edited on `day`: title kept, day fixed, length allowed.
pub fn read_event_for_day(text: &str, day: Day) -> Result<Span, Why> {
    let (text, opts) = event_words(text, day, false);
    let (what, at) = read_for_day(&text, day)?;
    Ok(Span { what, at, minutes: opts.minutes, repeat: opts.repeat, all_day: opts.all_day, weekdays: opts.weekdays })
}

fn has_clock_mark(s: &str) -> bool {
    let low = s.to_ascii_lowercase();
    let low = low.trim_matches(['.', ',', ';']);
    s.contains(':') || low.ends_with("am") || low.ends_with("pm") || matches!(low, "noon" | "midnight")
}

fn clock_token(s: &str) -> Option<Clock> {
    let low = s.trim_matches(['.', ',', ';']).to_ascii_lowercase();
    (!low.is_empty()).then(|| clock(&low, true)).flatten()
}

fn start_clock_token(minute: i64) -> String {
    let m = minute.rem_euclid(DAY_MIN);
    format!("{:02}:{:02}", m / 60, m % 60)
}

fn resolve_span(a: Clock, b: Clock) -> (i64, i64) {
    let (mut start, mut end) = (a.minute, b.minute);
    if a.either && !b.either {
        let mut pick = None;
        for c in [start, start + DAY_MIN / 2] {
            if c < end && end - c <= DAY_MIN / 2 && pick.is_none_or(|p| c > p) {
                pick = Some(c);
            }
        }
        if let Some(c) = pick {
            start = c;
        }
    } else if b.either && !a.either {
        let mut pick = None;
        for c in [end, end + DAY_MIN / 2] {
            if c > start && c - start <= DAY_MIN / 2 && pick.is_none_or(|p| c < p) {
                pick = Some(c);
            }
        }
        if let Some(c) = pick {
            end = c;
        }
    }
    if end <= start {
        end += DAY_MIN;
    }
    (start, end)
}

fn duration_unit(unit: &str) -> Option<f64> {
    match unit.to_ascii_lowercase().trim_matches('.') {
        "m" | "min" | "mins" | "minute" | "minutes" => Some(1.0),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(60.0),
        _ => None,
    }
}

fn duration_minutes(n: f64, factor: f64) -> Option<i64> {
    let m = (n * factor).round();
    (n.is_finite() && m >= 1.0).then(|| (m as i64).min(SPAN_MOST))
}

fn duration_word(s: &str) -> Option<i64> {
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (n, unit) = s.split_at(split);
    duration_minutes(n.parse().ok()?, duration_unit(unit)?)
}

fn duration_pair(n: &str, unit: &str) -> Option<i64> {
    duration_minutes(n.parse().ok()?, duration_unit(unit)?)
}

fn clean_word(s: &str) -> String {
    s.trim_matches(|c: char| !c.is_alphanumeric()).to_ascii_lowercase()
}

fn weekday_word(s: &str) -> Option<(u8, bool, bool)> {
    let low = clean_word(s);
    for (i, w) in WEEKDAYS.iter().enumerate() {
        if *w == low {
            return Some((i as u8, true, false));
        }
    }
    if let Some(stem) = low.strip_suffix('s') {
        for (i, w) in WEEKDAYS.iter().enumerate() {
            if *w == stem {
                return Some((i as u8, true, true));
            }
        }
    }
    if (3..=5).contains(&low.len()) {
        for (i, w) in WEEKDAYS.iter().enumerate() {
            if w.starts_with(&low) {
                return Some((i as u8, false, false));
            }
        }
    }
    None
}

/// One token may hold several days: `Mon/Wed/Fri` or `Mon,Wed`.
fn weekday_token(s: &str) -> Option<(Vec<u8>, bool, bool)> {
    if let Some(mask) = match clean_word(s).as_str() {
        "weekday" | "weekdays" => Some(0b0001_1111u8),
        "weekend" | "weekends" => Some(0b0110_0000u8),
        _ => None,
    } {
        let days: Vec<u8> = (0..7u8).filter(|d| mask & (1 << d) != 0).collect();
        return Some((days, true, true));
    }
    let parts: Vec<&str> = s.split(['/', ',', '&']).map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    let mut days = Vec::new();
    let mut strong = false;
    let mut plural = false;
    for part in &parts {
        let (day, st, pl) = weekday_word(part)?;
        days.push(day);
        strong |= st;
        plural |= pl;
    }
    if days.len() > 1 {
        strong = true;
    }
    Some((days, strong, plural))
}

/// Pulls `all day`, repeat words (`every year`, `every Monday`, `daily`),
/// weekdays (`Mon`, `Mon/Wed/Fri`, `weekdays`), `for 90m` and time ranges out
/// of the words, leaving a plain title and one start time for the parser.
fn event_words(text: &str, base: Day, take_weekdays: bool) -> (String, SpanOpts) {
    let mut words: Vec<String> = text.split_whitespace().map(str::to_string).collect();
    let mut minutes = EVENT_MINUTES;
    let mut repeat = Repeat::Never;
    let mut all_day = false;
    let mut weekdays = 0u8;

    if let Some(last) = words.last() {
        if clean_word(last) == "allday" {
            all_day = true;
            words.pop();
        }
    }
    if !all_day && words.len() >= 2 && clean_word(&words[words.len() - 2]) == "all" && clean_word(&words[words.len() - 1]) == "day" {
        all_day = true;
        words.truncate(words.len() - 2);
    }

    let mut i = 0;
    while i < words.len() {
        let low = clean_word(&words[i]);
        let single = match low.as_str() {
            "daily" => Some(Repeat::Daily),
            "weekly" => Some(Repeat::Weekly),
            "monthly" => Some(Repeat::Monthly),
            "yearly" | "annually" | "annual" => Some(Repeat::Yearly),
            _ => None,
        };
        if let Some(r) = single {
            repeat = r;
            words.remove(i);
            continue;
        }
        if matches!(low.as_str(), "every" | "each") && i + 1 < words.len() {
            let next = clean_word(&words[i + 1]);
            let unit = match next.as_str() {
                "day" => Some(Repeat::Daily),
                "week" => Some(Repeat::Weekly),
                "month" => Some(Repeat::Monthly),
                "year" => Some(Repeat::Yearly),
                _ => None,
            };
            if let Some(r) = unit {
                repeat = r;
                words.drain(i..=i + 1);
                continue;
            }
            if named(&WEEKDAYS, &next).is_some() {
                // Keep the weekday so the date is the next one; the repeat is weekly.
                repeat = Repeat::Weekly;
                words.remove(i);
                continue;
            }
        }
        i += 1;
    }

    if take_weekdays {
        let raw: Vec<(usize, Vec<u8>, bool, bool)> = words
            .iter()
            .enumerate()
            .filter_map(|(idx, word)| weekday_token(word).map(|(days, strong, plural)| (idx, days, strong, plural)))
            .collect();
        let clock_near = |idx: usize| -> bool {
            let check = |j: usize| words.get(j).is_some_and(|w| has_clock_mark(w) && clock_token(w).is_some());
            (idx > 0 && check(idx - 1)) || check(idx + 1)
        };
        let connector_between = |a: usize, b: usize| -> bool {
            let (lo, hi) = if a < b { (a, b) } else { (b, a) };
            if hi - lo == 1 {
                return true;
            }
            hi - lo == 2 && matches!(clean_word(&words[lo + 1]).as_str(), "and" | "or" | "+" | "&" | "/" | ",")
        };
        let mut mentions: Vec<(usize, Vec<u8>, bool, bool)> = Vec::new();
        let mut forced_weekly = false;
        for (i, days, strong, plural) in &raw {
            let idx = *i;
            let prev = idx.checked_sub(1).and_then(|j| words.get(j)).map(|w| clean_word(w));
            let linked = matches!(prev.as_deref(), Some("every" | "each" | "on" | "next" | "this" | "by"));
            if linked && matches!(prev.as_deref(), Some("every" | "each")) {
                forced_weekly = true;
            }
            let in_list = raw.len() >= 2 && raw.iter().any(|(j, _, _, _)| *j != idx && connector_between(idx, *j));
            let accept = *strong || linked || clock_near(idx) || repeat == Repeat::Weekly || in_list;
            if accept {
                if *plural || days.len() > 1 {
                    forced_weekly = true;
                }
                mentions.push((idx, days.clone(), *strong, *plural));
            }
        }
        if !mentions.is_empty() {
            let mut mask = 0u8;
            for (_, days, _, _) in &mentions {
                for d in days {
                    mask |= 1 << d;
                }
            }
            if mentions.len() > 1 {
                forced_weekly = true;
            }
            if forced_weekly && repeat == Repeat::Never {
                repeat = Repeat::Weekly;
            }
            weekdays = mask;
            let today_wd = base.weekday();
            let (mut anchor_day, mut best) = (0u8, 8u8);
            for d in 0..7u8 {
                if mask & (1 << d) != 0 {
                    let mut ahead = (d + 7 - today_wd) % 7;
                    if ahead == 0 {
                        ahead = 7;
                    }
                    if ahead < best {
                        best = ahead;
                        anchor_day = d;
                    }
                }
            }
            let anchor_idx = mentions.iter().find(|(_, days, _, _)| days.contains(&anchor_day)).map(|(idx, _, _, _)| *idx).unwrap_or(mentions[0].0);
            let mut skip = vec![false; words.len()];
            let mut replacement: Vec<Option<String>> = vec![None; words.len()];
            for (idx, _, _, _) in &mentions {
                if *idx == anchor_idx {
                    replacement[*idx] = Some(WEEKDAYS[anchor_day as usize].to_string());
                } else {
                    skip[*idx] = true;
                }
                let mut j = *idx;
                while j > 0 {
                    let prev = clean_word(&words[j - 1]);
                    if matches!(prev.as_str(), "on" | "every" | "each" | "next" | "this" | "by") {
                        j -= 1;
                        skip[j] = true;
                    } else {
                        break;
                    }
                }
            }
            for idx in 0..words.len() {
                if skip[idx] {
                    continue;
                }
                let low = clean_word(&words[idx]);
                if matches!(low.as_str(), "and" | "or" | "+") {
                    let near_mention = (idx > 0 && mentions.iter().any(|(m, _, _, _)| *m == idx - 1))
                        || (idx + 1 < words.len() && mentions.iter().any(|(m, _, _, _)| *m == idx + 1));
                    if near_mention {
                        skip[idx] = true;
                    }
                }
            }
            let mut kept = Vec::with_capacity(words.len());
            for (idx, word) in words.iter().enumerate() {
                if skip[idx] {
                    continue;
                }
                if let Some(name) = &replacement[idx] {
                    kept.push(name.clone());
                } else {
                    kept.push(word.clone());
                }
            }
            words = kept;
        }
    }

    for i in (0..words.len()).rev() {
        if !words[i].eq_ignore_ascii_case("for") {
            continue;
        }
        let tail = &words[i + 1..];
        let parsed = match tail.len() {
            1 => duration_word(&tail[0]),
            2 => duration_pair(&tail[0], &tail[1]),
            _ => None,
        };
        if let Some(m) = parsed {
            minutes = m;
            words.truncate(i);
            break;
        }
    }

    let mut i = 0;
    while i < words.len() {
        let word = words[i].clone();
        if let Some((a, b)) = word.char_indices().find(|(_, c)| matches!(c, '-' | '\u{2013}' | '\u{2014}')).and_then(|(at, c)| {
            let (a, rest) = word.split_at(at);
            let b = rest.get(c.len_utf8()..)?;
            (!a.is_empty() && !b.is_empty()).then_some((a, b))
        }) {
            if has_clock_mark(a) || has_clock_mark(b) {
                if let (Some(ca), Some(cb)) = (clock_token(a), clock_token(b)) {
                    let (start, end) = resolve_span(ca, cb);
                    minutes = (end - start).clamp(1, SPAN_MOST);
                    words[i] = start_clock_token(start);
                    break;
                }
            }
        }
        if i + 2 < words.len() && matches!(words[i + 1].to_ascii_lowercase().as_str(), "to" | "-" | "\u{2013}" | "\u{2014}") {
            if has_clock_mark(&word) || has_clock_mark(&words[i + 2]) {
                if let (Some(ca), Some(cb)) = (clock_token(&word), clock_token(&words[i + 2])) {
                    let (start, end) = resolve_span(ca, cb);
                    minutes = (end - start).clamp(1, SPAN_MOST);
                    words[i] = start_clock_token(start);
                    words.drain(i + 1..=i + 2);
                    break;
                }
            }
        }
        i += 1;
    }

    // A repeat without a time repeats at 9:00 (a birthday on its date, a
    // weekly class on its weekday), unless it is all day.
    if repeat != Repeat::Never && !all_day && !words.iter().any(|w| clock_token(w).is_some()) {
        words.push("9:00".into());
    }
    (words.join(" "), SpanOpts { minutes, repeat, all_day, weekdays })
}

fn when(time: Option<Clock>, named: Option<(Day, bool)>, picked: Day, today: Day, now: i64) -> Result<i64, Why> {
    let (day, tonight) = named.unwrap_or((picked, false));
    let start = day.number() * DAY_MIN;
    let Some(t) = time else {
        let at = start + if tonight { EVENING } else { MORNING };
        return if (named.is_some() || day > today) && at > now { Ok(at) } else { Err(Why::NoTime) };
    };
    let half = DAY_MIN / 2;
    let later = |d: i64| d + if t.either && t.minute < i64::from(DAY_STARTS) * 60 { t.minute + half } else { t.minute };
    if t.either && (tonight || day == today) {
        let both = [start + t.minute, start + t.minute + half];
        if let Some(at) = both.into_iter().skip(usize::from(tonight)).find(|at| *at > now) {
            return Ok(at);
        }
    } else if later(start) > now {
        return Ok(later(start));
    }
    // Over for today, and nobody said today: tomorrow.
    if named.is_none() { Ok(later(start + DAY_MIN)) } else { Err(Why::Past) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Monday, 14:05.
    const TODAY: Day = Day { year: 2026, month: 12, day: 7 };

    fn now() -> i64 {
        TODAY.number() * DAY_MIN + 14 * 60 + 5
    }

    /// What, days from today, and the time.
    fn got(text: &str) -> (String, i64, String) {
        on(text, TODAY)
    }

    fn on(text: &str, picked: Day) -> (String, i64, String) {
        let (what, at) = read(text, picked, now()).unwrap_or_else(|e| panic!("{text}: {e:?}"));
        let m = at.rem_euclid(DAY_MIN);
        (what, at.div_euclid(DAY_MIN) - TODAY.number(), format!("{}:{:02}", m / 60, m % 60))
    }

    fn is(what: &str, days: i64, time: &str) -> (String, i64, String) {
        (what.into(), days, time.into())
    }

    #[test]
    fn a_time_anywhere_in_the_words() {
        assert_eq!(got("call mum 6pm"), is("Call mum", 0, "18:00"));
        assert_eq!(got("6:30 pm call mum"), is("Call mum", 0, "18:30"));
        assert_eq!(got("remind me to call Mum at 18:30"), is("Call Mum", 0, "18:30"));
        assert_eq!(got("Take the cake out @5"), is("Take the cake out", 0, "17:00"));
        assert_eq!(got("lunch 12pm"), is("Lunch", 1, "12:00"));
        assert_eq!(got("new year midnight"), is("New year", 1, "0:00"));
        assert_eq!(got("pills, 8.15 p.m."), is("Pills", 0, "20:15"));
        assert_eq!(got("6pm"), is("Reminder", 0, "18:00"));
    }

    #[test]
    fn a_time_that_is_over_means_tomorrow_unless_today_was_said() {
        assert_eq!(got("stretch 9am"), is("Stretch", 1, "9:00"));
        assert_eq!(read("stretch today 9am", TODAY, now()), Err(Why::Past));
    }

    #[test]
    fn without_am_or_pm_the_next_one_is_meant() {
        assert_eq!(got("tea at 3"), is("Tea", 0, "15:00"));
        assert_eq!(got("tea at 1"), is("Tea", 1, "13:00"));
        assert_eq!(got("tea at 2:30"), is("Tea", 0, "14:30"));
        assert_eq!(got("run tomorrow at 8"), is("Run", 1, "8:00"));
        assert_eq!(got("dinner tomorrow at 6"), is("Dinner", 1, "18:00"));
        assert_eq!(got("run tomorrow 06:30"), is("Run", 1, "6:30"));
        assert_eq!(got("film tonight at 9"), is("Film", 0, "21:00"));
    }

    #[test]
    fn days_by_name_and_by_date() {
        assert_eq!(got("dentist tomorrow 10am"), is("Dentist", 1, "10:00"));
        assert_eq!(got("dentist on friday at 10"), is("Dentist", 4, "10:00"));
        assert_eq!(got("meeting fri 3pm"), is("Meeting", 4, "15:00"));
        assert_eq!(got("3pm wed meeting"), is("Meeting", 2, "15:00"));
        assert_eq!(got("bins next monday"), is("Bins", 7, "9:00"));
        assert_eq!(got("Mira's birthday 12 dec"), is("Mira's birthday", 5, "9:00"));
        assert_eq!(got("Mira's birthday Jan 3rd 8pm"), is("Mira's birthday", 27, "20:00"));
        assert_eq!(got("feed the cat tonight"), is("Feed the cat", 0, "20:00"));
        assert_eq!(read("taxes feb 31 9am", TODAY, now()).map(|r| r.1.div_euclid(DAY_MIN) - TODAY.number()), Ok(1));
    }

    #[test]
    fn so_long_from_now() {
        assert_eq!(got("tea in 10 minutes"), is("Tea", 0, "14:15"));
        assert_eq!(got("in 2h call back"), is("Call back", 0, "16:05"));
        assert_eq!(got("walk in half an hour"), is("Walk", 0, "14:35"));
        assert_eq!(got("walk in an hour"), is("Walk", 0, "15:05"));
        assert_eq!(got("renew in 3 days at 5pm"), is("Renew", 3, "17:00"));
        assert_eq!(got("look in the attic 5pm"), is("Look in the attic", 0, "17:00"));
    }

    #[test]
    fn the_picked_day_counts_when_none_is_named() {
        let friday = Day { day: 11, ..TODAY };
        assert_eq!(on("call mum 6pm", friday), is("Call mum", 4, "18:00"));
        assert_eq!(on("call mum", friday), is("Call mum", 4, "9:00"));
        assert_eq!(on("call mum tomorrow 6pm", friday), is("Call mum", 1, "18:00"));
        // A day that is over is no day for a reminder.
        assert_eq!(on("call mum 6pm", Day { day: 1, ..TODAY }), is("Call mum", 0, "18:00"));
    }

    #[test]
    fn ordinary_words_and_numbers_stay_words() {
        assert_eq!(got("buy sun cream 6pm"), is("Buy sun cream", 0, "18:00"));
        assert_eq!(got("pay 6.30 for 2 tickets at 5pm"), is("Pay 6.30 for 2 tickets", 0, "17:00"));
        assert_eq!(got("meet at 5 Park Street 6pm"), is("Meet at 5 Park Street", 0, "18:00"));
        assert_eq!(got("মাকে ফোন 6pm"), is("মাকে ফোন", 0, "18:00"));
    }

    #[test]
    fn without_a_time_there_is_none() {
        for t in ["", "call mum", "call mum today", "call 12 people", "at", "in", "25:00", "13pm", "in 0 minutes", "ß 6", "@"] {
            assert_eq!(read(t, TODAY, now()), Err(Why::NoTime), "{t}");
        }
    }

    #[test]
    fn editing_keeps_the_event_day_and_title_words() {
        let d = Day { year: 2026, month: 12, day: 25 };
        let (what, at) = read_for_day("Party tomorrow 18:30", d).unwrap();
        assert_eq!((what.as_str(), at), ("Party tomorrow", d.number() * DAY_MIN + 18 * 60 + 30));
        assert_eq!(read_for_day("Holiday 06:30", d).unwrap().1.rem_euclid(DAY_MIN), 6 * 60 + 30);
        let past = Day { year: 2020, month: 1, day: 1 };
        assert_eq!(read_for_day("Old 09:00", past).unwrap().1, past.number() * DAY_MIN + 9 * 60);
        assert_eq!(read_for_day("no time", d), Err(Why::NoTime));
    }

    #[test]
    fn event_spans_take_a_range_or_a_length() {
        let start = TODAY.number() * DAY_MIN;
        let span = read_event("Team sync 15:30-17:00", TODAY, now()).unwrap();
        assert_eq!((span.what.as_str(), span.at, span.minutes), ("Team sync", start + 15 * 60 + 30, 90));
        let span = read_event("Meeting tomorrow 3pm-4:30pm", TODAY, now()).unwrap();
        assert_eq!((span.what.as_str(), span.at, span.minutes), ("Meeting", start + DAY_MIN + 15 * 60, 90));
        let span = read_event("Call 3-4:30pm", TODAY, now()).unwrap();
        assert_eq!((span.at, span.minutes), (start + 15 * 60, 90));
        let span = read_event("Lunch 13:00 for 45m", TODAY, now()).unwrap();
        assert_eq!((span.at.rem_euclid(DAY_MIN), span.minutes), (13 * 60, 45));
        let span = read_event("Workshop 18:00 for 2 hours", TODAY, now()).unwrap();
        assert_eq!((span.what.as_str(), span.at, span.minutes), ("Workshop", start + 18 * 60, 120));
        let span = read_event("Sleep 23:00-01:00", TODAY, now()).unwrap();
        assert_eq!((span.at, span.minutes), (start + 23 * 60, 120));
        let past = Day { year: 2020, month: 1, day: 1 };
        let span = read_event_for_day("Old 09:00-10:30", past).unwrap();
        assert_eq!((span.what.as_str(), span.minutes), ("Old", 90));
        assert_eq!(read_event("Call 15:30", TODAY, now()).unwrap().minutes, 60);
        assert_eq!(read_event("Project 3-4", TODAY, now()).map(|s| s.what), Err(Why::NoTime));
    }

    #[test]
    fn event_repeats_and_all_day_are_read() {
        let year = TODAY.year;
        let birthday = read_event("Mum's birthday 8 Jan every year", TODAY, now()).unwrap();
        assert_eq!((birthday.what.as_str(), birthday.repeat), ("Mum's birthday", Repeat::Yearly));
        assert_eq!(birthday.at, Day { year: year + 1, month: 1, day: 8 }.number() * DAY_MIN + 9 * 60);
        let gym = read_event("Gym every Monday at 6pm", TODAY, now()).unwrap();
        assert_eq!((gym.what.as_str(), gym.repeat, gym.weekdays), ("Gym", Repeat::Weekly, 1));
        assert_eq!(gym.at, TODAY.number() * DAY_MIN + 7 * DAY_MIN + 18 * 60);
        let legs = read_event("Leg exercises every Monday 18:00", TODAY, now()).unwrap();
        assert_eq!((legs.what.as_str(), legs.repeat, legs.weekdays), ("Leg exercises", Repeat::Weekly, 1));
        let multi = read_event("Gym every Mon, Wed, Fri 7am", TODAY, now()).unwrap();
        assert_eq!((multi.what.as_str(), multi.repeat, multi.weekdays), ("Gym", Repeat::Weekly, 0b001_0101));
        assert_eq!(multi.at, TODAY.number() * DAY_MIN + 2 * DAY_MIN + 7 * 60);
        let one = read_event("Leg exercises on Monday 18:00", TODAY, now()).unwrap();
        assert_eq!((one.what.as_str(), one.weekdays), ("Leg exercises", 1));
        let weekdays = read_event("Standup weekdays 9am", TODAY, now()).unwrap();
        assert_eq!((weekdays.repeat, weekdays.weekdays), (Repeat::Weekly, 0b001_1111));
        let plural = read_event("Leg exercises Mondays 18:00", TODAY, now()).unwrap();
        assert_eq!((plural.what.as_str(), plural.repeat, plural.weekdays), ("Leg exercises", Repeat::Weekly, 1));
        let standup = read_event("Standup daily 9:15", TODAY, now()).unwrap();
        assert_eq!((standup.repeat, standup.at.rem_euclid(DAY_MIN)), (Repeat::Daily, 9 * 60 + 15));
        let rent = read_event("Pay rent monthly 1 Feb 10:00", TODAY, now()).unwrap();
        assert_eq!((rent.what.as_str(), rent.repeat), ("Pay rent", Repeat::Monthly));
        let day = read_event("Birthday 25 Dec all day", TODAY, now()).unwrap();
        assert!(day.all_day && day.repeat == Repeat::Never);
        assert_eq!(day.what, "Birthday");
        let both = read_event("Anniversary 8 Jan every year all day", TODAY, now()).unwrap();
        assert!(both.all_day && both.repeat == Repeat::Yearly);
        assert_eq!(both.what, "Anniversary");
    }
}
