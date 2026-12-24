//! Custom alarms and one-shot notifications from `[alerts] alarms` in
//! config.toml. A background thread checks the local clock once a second and
//! fires each entry once per day (HH:MM) or once ever (YYYY-MM-DD HH:MM).

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::config::AlertsCfg;
use crate::events::{AppEvent, EventSender};
use crate::net;

#[derive(Clone, Debug, PartialEq)]
pub struct AlertDue {
    pub label: String,
    pub ring: bool,
    pub snooze_minutes: u32,
}

static GEN: AtomicU64 = AtomicU64::new(0);

/// Replaces the running alarm checker with one for `cfg`.
pub fn start(cfg: &AlertsCfg, tx: EventSender) {
    let generation = GEN.fetch_add(1, Ordering::SeqCst) + 1;
    if !cfg.enabled || cfg.alarms.is_empty() {
        return;
    }
    let items = cfg.alarms.clone();
    let snooze_minutes = cfg.snooze_minutes.max(1);
    net::spawn("alerts", move || {
        let mut fired: Vec<String> = Vec::new();
        while GEN.load(Ordering::SeqCst) == generation {
            let now = chrono::Local::now();
            let hm = now.format("%H:%M").to_string();
            let date = now.format("%Y-%m-%d").to_string();
            let date_hm = now.format("%Y-%m-%d %H:%M").to_string();
            for item in &items {
                let at = item.at.trim();
                if at.is_empty() || item.label.trim().is_empty() {
                    continue;
                }
                let due = if at.len() <= 5 { at == hm } else { at == date_hm };
                if !due {
                    continue;
                }
                let key = format!("{}|{}|{}", if at.len() <= 5 { &date } else { &date_hm }, at, item.label);
                if fired.contains(&key) {
                    continue;
                }
                fired.push(key);
                if fired.len() > 256 {
                    fired.drain(0..128);
                }
                let _ = tx.send(AppEvent::AlertDue(AlertDue {
                    label: item.label.trim().to_string(),
                    ring: item.ring,
                    snooze_minutes,
                }));
            }
            std::thread::sleep(Duration::from_millis(1000));
        }
    });
}
