//! On-island assistant backed by OpenRouter online models (no local model /
//! extra RAM). Uses tool calling: every proposed desktop action is shown on a
//! confirm card, and only runs after Confirm. All chat state is in memory.

use std::path::PathBuf;
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;
use windows::core::{HSTRING, w};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::config::{self, Rgba};
use crate::events::{AppEvent, EventSender};
use crate::i18n::tr;
use crate::layout::RectF;
use crate::net::Net;
use crate::panels::{Ctx, Panel, PanelId};
use crate::ui::field::Field;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssistantAction {
    Focus,
    Send,
    Confirm,
    Cancel,
}

/// One tool call proposed by the model.
#[derive(Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub args: serde_json::Value,
}

/// News from the OpenRouter background thread.
#[derive(Clone, Debug)]
pub enum News {
    Reply(String),
    Tools { calls: Vec<ToolCall>, raw: serde_json::Value, note: String },
}

const DEFAULT_PERSONA: &str = "You are Xybor's assistant living inside a sleek Windows 11 Dynamic Island. Your vibe is sharp, casual, modern and a little witty â€” like a smart friend who gets things done, never corporate or robotic, never cringe. Keep normal answers short (1â€“2 sentences) unless asked for detail. Actually operate the user's PC with your tools instead of giving instructions. Every action is confirmed by the user first; after running, report what happened plainly. Never claim something worked unless the tool says it did. If a tool is not available for what the user wants, say so briefly.";

struct Call {
    id: String,
    name: String,
    args: serde_json::Value,
    ok: bool,
}

pub struct AssistantPanel {
    field: Field,
    history: Vec<serde_json::Value>,
    bubbles: Vec<(bool, String)>,
    pending: Option<Vec<Call>>,
    pending_note: String,
    busy: bool,
    tx: EventSender,
}

fn style(size: f32, weight: u16, color: Rgba) -> TextStyle {
    TextStyle { size, weight, color, ..TextStyle::default() }
}

fn key() -> Option<String> {
    let text = std::fs::read_to_string(config::data_dir().join("assistant.key")).ok()?;
    crate::clipboard::secret::unseal(text.trim())
}

fn setting(name: &str, fallback: &str) -> String {
    let Ok(text) = std::fs::read_to_string(config::config_path()) else { return fallback.into() };
    let mut section = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            section = t.eq_ignore_ascii_case("[assistant]");
        } else if section && let Some((k, v)) = t.split_once('=') {
            if k.trim().eq_ignore_ascii_case(name) {
                let v = v.trim().trim_matches('"');
                if !v.is_empty() {
                    return v.to_string();
                }
            }
        }
    }
    fallback.into()
}

fn system_prompt() -> String {
    format!("{}\n\nPersona: {}", DEFAULT_PERSONA, setting("personality", "modern, casual, witty, concise"))
}

fn tools() -> serde_json::Value {
    let obj = |props: serde_json::Value, req: &[&str]| serde_json::json!({
        "type": "object", "properties": props, "required": req, "additionalProperties": false
    });
    let s = |d: &str| serde_json::json!({"type": "string", "description": d});
    serde_json::json!([
        {"type":"function","function":{"name":"open_url","description":"Open a website or URI in the default browser/app.","parameters":obj(serde_json::json!({"url":s("http(s) URL or URI such as spotify:")}),&["url"])}},
        {"type":"function","function":{"name":"open_app","description":"Launch an installed Windows app by its name (e.g. Spotify, Chrome, Calculator, Settings, Notepad).","parameters":obj(serde_json::json!({"name":s("App name")}),&["name"])}},
        {"type":"function","function":{"name":"change_setting","description":"Change one Xybor config.toml key. value must be valid TOML literal, e.g. true, 44.0, \"dark\", [\"a\",\"b\"].","parameters":obj(serde_json::json!({"table":s("Config table, e.g. music or taskbar"),"key":s("Key name"),"value":s("TOML literal value")}),&["table","key","value"])}},
        {"type":"function","function":{"name":"write_file","description":"Create or overwrite a UTF-8 text file inside the user's Desktop, Documents or Downloads folder.","parameters":obj(serde_json::json!({"path":s("Full path under Desktop, Documents or Downloads"),"content":s("Text to write")}),&["path","content"])}},
        {"type":"function","function":{"name":"send_email","description":"Open a ready-to-send email draft in the default mail app with recipient, subject and body.","parameters":obj(serde_json::json!({"to":s("Recipient email"),"subject":s("Subject"),"body":s("Email body")}),&["to","subject","body"])}},
        {"type":"function","function":{"name":"set_timer","description":"Set a one-shot timer that rings after N minutes with the looping chime and Stop/Snooze popup.","parameters":obj(serde_json::json!({"minutes":serde_json::json!({"type":"integer"}),"label":s("What the timer is for")}),&["minutes","label"])}},
        {"type":"function","function":{"name":"set_alarm","description":"Set an alarm that rings with Stop/Snooze. time is HH:MM (every day) or YYYY-MM-DD HH:MM (once).","parameters":obj(serde_json::json!({"time":s("HH:MM or YYYY-MM-DD HH:MM"),"label":s("Alarm label")}),&["time","label"])}},
        {"type":"function","function":{"name":"send_notification","description":"Schedule a one-shot custom notification popup with a single chime at time (YYYY-MM-DD HH:MM or HH:MM).","parameters":obj(serde_json::json!({"time":s("YYYY-MM-DD HH:MM or HH:MM"),"label":s("Notification text")}),&["time","label"])}},
        {"type":"function","function":{"name":"add_task","description":"Add a task to the Planner task list; it can include a due day/time like 'Pay rent friday' or 'Call mom tomorrow 6pm'.","parameters":obj(serde_json::json!({"text":s("Task text, optionally with a day/time")}),&["text"])}},
    ])
}

fn open_uri(target: &str) {
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL);
    }
}

fn at_now() -> chrono::DateTime<chrono::Local> {
    chrono::Local::now()
}

fn add_alert(label: &str, at: &str, ring: bool) -> Result<String, String> {
    let text = std::fs::read_to_string(config::config_path()).map_err(|e| format!("Can't read config.toml: {e}"))?;
    let cfg = config::parse(&text).map_err(|e| e.to_string())?;
    let mut items = cfg.alerts.alarms.clone();
    items.push(config::AlertItem { label: label.to_string(), at: at.to_string(), ring });
    let arr = format!(
        "[{}]",
        items
            .iter()
            .map(|i| format!("{{ label = {}, at = {}, ring = {} }}", crate::settings::edit::toml_string(&i.label), crate::settings::edit::toml_string(&i.at), i.ring))
            .collect::<Vec<_>>()
            .join(", ")
    );
    crate::settings::edit::save_key("alerts", "alarms", &arr).map_err(|e| e.to_string())?;
    Ok(format!("{} set for {}.", if ring { "Alarm" } else { "Notification" }, at))
}

fn arg(call: &Call, name: &str) -> String {
    call.args.get(name).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

fn arg_int(call: &Call, name: &str) -> i64 {
    call.args.get(name).and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0)
}

fn allowed_roots() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("USERPROFILE") else { return Vec::new() };
    [r"Desktop", r"Documents", r"Downloads"].into_iter().map(|d| PathBuf::from(&home).join(d)).collect()
}

fn run_tool(call: &Call) -> String {
    match call.name.as_str() {
        "open_url" => {
            let url = arg(call, "url");
            if url.trim().is_empty() {
                return "No URL given.".into();
            }
            open_uri(url.trim());
            format!("Opened {url}.")
        }
        "open_app" => {
            let name = arg(call, "name");
            if name.trim().is_empty() {
                return "No app name given.".into();
            }
            let needle = name.trim().to_lowercase();
            let list = crate::search::shell::app_list();
            if let Some((_, id)) = list.iter().find(|(n, _)| n.to_lowercase() == needle).or_else(|| list.iter().find(|(n, _)| n.to_lowercase().contains(&needle))) {
                if crate::taskbar::pins::invoke_item(&format!(r"shell:AppsFolder\{id}")) {
                    return format!("Launched {}.", name.trim());
                }
            }
            open_uri(name.trim());
            format!("Asked Windows to open {}.", name.trim())
        }
        "change_setting" => {
            let (table, key_name, value) = (arg(call, "table"), arg(call, "key"), arg(call, "value"));
            match crate::settings::edit::save_key(table.trim(), key_name.trim(), value.trim()) {
                Ok(_) => format!("Set [{table}] {key_name} = {value}."),
                Err(e) => return format!("Couldn't change the setting: {e}"),
            }
        }
        "write_file" => {
            let raw = arg(call, "path");
            let content = arg(call, "content");
            let Ok(path) = std::path::absolute(PathBuf::from(raw.trim())) else { return "Invalid path.".into() };
            let allowed = allowed_roots().into_iter().any(|root| path.starts_with(&root));
            if !allowed {
                return "Refused: files can only be written inside Desktop, Documents or Downloads.".into();
            }
            if content.len() > 200_000 {
                return "Refused: file content is too large (max 200 KB).".into();
            }
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::write(&path, content) {
                Ok(()) => format!("Wrote {}.", path.display()),
                Err(e) => format!("Couldn't write the file: {e}"),
            }
        }
        "send_email" => {
            let query = format!("subject={}&body={}", crate::net::url_encode(&arg(call, "subject")), crate::net::url_encode(&arg(call, "body")));
            open_uri(&format!("mailto:{}?{}", arg(call, "to").trim(), query));
            "Opened the email draft in your mail app â€” press Send there.".into()
        }
        "set_timer" => {
            let mins = arg_int(call, "minutes").clamp(1, 24 * 60);
            let label = if arg(call, "label").trim().is_empty() { format!("{} minute timer", mins) } else { arg(call, "label") };
            let when = (at_now() + chrono::Duration::minutes(mins)).format("%Y-%m-%d %H:%M").to_string();
            add_alert(&label, &when, true).map(|s| format!("Timer ({mins} min): {s}")).unwrap_or_else(|e| e)
        }
        "set_alarm" => {
            let when = arg(call, "time");
            let label = if arg(call, "label").trim().is_empty() { "Alarm".into() } else { arg(call, "label") };
            add_alert(&label, when.trim(), true).unwrap_or_else(|e| e)
        }
        "send_notification" => {
            let when = arg(call, "time");
            let label = if arg(call, "label").trim().is_empty() { "Notification".into() } else { arg(call, "label") };
            add_alert(&label, when.trim(), false).unwrap_or_else(|e| e)
        }
        "add_task" => {
            let text = arg(call, "text");
            let now = crate::calendar::remind::now();
            let Some((text, due)) = crate::todo::parse(&text, now) else { return "Task was empty.".into() };
            let file = config::data_dir().join("todos.json");
            let mut list = crate::kept::load::<Vec<crate::todo::Todo>>(&file);
            let added_ms = (crate::clipboard::panel::now_unix_ms() as u64).max(list.iter().map(|t| t.added_ms + 1).max().unwrap_or(0));
            list.push(crate::todo::Todo { text: text.clone(), due, done: false, added_ms });
            match crate::kept::save(&file, &list) {
                Ok(()) => format!("Added task: {text}."),
                Err(e) => format!("Couldn't save the task: {e}"),
            }
        }
        other => format!("Unknown tool {other}."),
    }
}

fn history_request(history: &[serde_json::Value]) -> String {
    let mut msgs = vec![serde_json::json!({"role":"system","content":system_prompt()})];
    msgs.extend_from_slice(history);
    serde_json::json!({
        "model": setting("model", "nvidia/nemotron-3.5-lightning:free"),
        "messages": msgs,
        "tools": tools(),
        "tool_choice": "auto",
        "max_tokens": 1200
    })
    .to_string()
}

fn ask(history: Vec<serde_json::Value>, tx: EventSender) {
    let Some(api_key) = key() else {
        tx.send(AppEvent::Assistant(News::Reply("OpenRouter key missing (data\\assistant.key).".into())));
        return;
    };
    let body = history_request(&history);
    crate::net::spawn("assistant", move || {
        let news = (|| -> Result<News, String> {
            let net = Net::new().map_err(|e| e.to_string())?;
            let answer = net
                .api("POST", "https://openrouter.ai/api/v1/chat/completions", Some(&api_key), Some(("application/json", &body)))
                .map_err(|e| e.to_string())?;
            if answer.status != 200 {
                let why = answer.value.as_ref().and_then(|v| v.pointer("/error/message")).and_then(|m| m.as_str()).unwrap_or("OpenRouter refused the request");
                return Err(format!("OpenRouter ({}): {why}", answer.status));
            }
            let raw = answer
                .value
                .as_ref()
                .and_then(|v| v.pointer("/choices/0/message"))
                .cloned()
                .ok_or("OpenRouter returned no message")?;
            let note = raw.get("content").and_then(|c| c.as_str()).unwrap_or("").trim().to_string();
            let mut calls: Vec<ToolCall> = Vec::new();
            let mut clean_calls: Vec<serde_json::Value> = Vec::new();
            if let Some(arr) = raw.get("tool_calls").and_then(|t| t.as_array()) {
                for t in arr {
                    let Some(id) = t.get("id").and_then(|i| i.as_str()) else { continue };
                    let Some(name) = t.pointer("/function/name").and_then(|n| n.as_str()) else { continue };
                    let args_text = t.pointer("/function/arguments").and_then(|a| a.as_str()).unwrap_or("{}");
                    let args = serde_json::from_str(args_text).unwrap_or(serde_json::Value::Null);
                    clean_calls.push(serde_json::json!({
                        "id": id, "type": "function",
                        "function": {"name": name, "arguments": args_text}
                    }));
                    calls.push(ToolCall { id: id.to_string(), name: name.to_string(), args });
                }
            }
            if calls.is_empty() {
                Ok(News::Reply(if note.is_empty() { "â€¦".into() } else { note }))
            } else {
                // Keep only the fields OpenRouter accepts back in history.
                let clean = serde_json::json!({
                    "role": "assistant",
                    "content": if note.is_empty() { serde_json::Value::Null } else { serde_json::Value::String(note.clone()) },
                    "tool_calls": clean_calls
                });
                Ok(News::Tools { calls, raw: clean, note })
            }
        })();
        tx.send(AppEvent::Assistant(match news {
            Ok(n) => n,
            Err(e) => News::Reply(format!("Couldn't reach OpenRouter: {e}")),
        }));
    });
}

impl AssistantPanel {
    pub fn new(tx: EventSender) -> Self {
        Self { field: Field::default(), history: Vec::new(), bubbles: Vec::new(), pending: None, pending_note: String::new(), busy: false, tx }
    }

    fn send_prompt(&mut self) {
        let text = self.field.text.trim().to_string();
        if text.is_empty() || self.busy || self.pending.is_some() {
            return;
        }
        self.field.text.clear();
        self.bubbles.push((true, text.clone()));
        self.history.push(serde_json::json!({"role":"user","content":text}));
        self.busy = true;
        ask(self.history.clone(), self.tx.clone());
    }

    fn resolve(&mut self, ok: bool) {
        let Some(calls) = self.pending.take() else { return };
        self.pending_note.clear();
        for c in calls {
            let result = if !ok {
                "User declined this action in the confirmation card.".to_string()
            } else if c.ok {
                run_tool(&c)
            } else {
                "User declined this action in the confirmation card.".to_string()
            };
            self.history.push(serde_json::json!({"role":"tool","tool_call_id":c.id,"content":result}));
        }
        self.busy = true;
        ask(self.history.clone(), self.tx.clone());
    }

    fn card_line(c: &Call) -> String {
        match c.name.as_str() {
            "open_url" => format!("Open {}", arg(c, "url")),
            "open_app" => format!("Open app {}", arg(c, "name")),
            "change_setting" => format!("Set [{}.{}] = {}", arg(c, "table"), arg(c, "key"), arg(c, "value")),
            "write_file" => format!("Write file {}", arg(c, "path")),
            "send_email" => format!("Email {}: {}", arg(c, "to"), arg(c, "subject")),
            "set_timer" => format!("Timer {} min â€” {}", arg_int(c, "minutes"), arg(c, "label")),
            "set_alarm" => format!("Alarm {} â€” {}", arg(c, "time"), arg(c, "label")),
            "send_notification" => format!("Notify {} â€” {}", arg(c, "time"), arg(c, "label")),
            "add_task" => format!("Add task: {}", arg(c, "text")),
            other => format!("{} {}", other, c.args),
        }
    }
}

impl Panel for AssistantPanel {
    fn id(&self) -> PanelId {
        PanelId::Assistant
    }

    fn on_open(&mut self, _ctx: &mut Ctx) {}

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.field.release();
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let dim = |a: u8| Rgba(theme.text.0, theme.text.1, theme.text.2, a);
        let ink = if 0.299 * f32::from(theme.accent.0) + 0.587 * f32::from(theme.accent.1) + 0.114 * f32::from(theme.accent.2) > 140.0 {
            Rgba(0x10, 0x10, 0x12, 0xFF)
        } else {
            Rgba(0xFF, 0xFF, 0xFF, 0xFF)
        };
        // Header: sparkle avatar, name and model badge.
        p.icon('\u{E99A}', RectF { x: area.x, y: area.y + 2.0, w: 20.0, h: 20.0 }, 11.0, ink);
        p.text("Xybor AI", RectF { x: area.x + 28.0, y: area.y, w: 130.0, h: 22.0 }, &style(13.5, 700, theme.text));
        let badge = RectF { x: area.x + 104.0, y: area.y + 4.0, w: 104.0, h: 16.0 };
        p.round_rect(badge, 8.0, dim(0x1C));
        p.text(&setting("model", "nvidia/nemotron-3.5-lightning:free"), badge, &TextStyle { size: 9.5, weight: 500, color: theme.subtext, align: Align::Center, ..TextStyle::default() });

        let input_h = 34.0;
        let top = area.y + 28.0;
        let bottom = area.y + area.h - input_h - 8.0;

        if let Some(calls) = &self.pending {
            // Confirmation card: what will happen, Cancel / Confirm.
            let card = RectF { x: area.x, y: top, w: area.w, h: (bottom - top).max(40.0) };
            p.round_rect(card, 14.0, dim(0x18));
            p.round_rect(RectF { x: card.x, y: card.y + 8.0, w: 3.0, h: card.h - 16.0 }, 1.5, theme.accent);
            p.text(if self.pending_note.is_empty() { tr("Confirm action") } else { &self.pending_note }, RectF { x: card.x + 14.0, y: card.y + 7.0, w: card.w - 28.0, h: 18.0 }, &style(11.5, 600, theme.accent));
            let mut y = card.y + 26.0;
            for c in calls.iter().take(2) {
                p.text(&Self::card_line(c), RectF { x: card.x + 14.0, y, w: card.w - 28.0, h: 17.0 }, &style(12.5, 600, theme.text));
                y += 18.0;
            }
            if calls.len() > 2 {
                p.text(&format!("+{} more", calls.len() - 2), RectF { x: card.x + 14.0, y, w: card.w - 28.0, h: 15.0 }, &style(10.5, 400, theme.subtext));
            }
            let by = card.y + card.h - 30.0;
            let confirm = RectF { x: card.x + card.w - 12.0 - 78.0, y: by, w: 78.0, h: 24.0 };
            let cancel = RectF { x: confirm.x - 8.0 - 72.0, y: by, w: 72.0, h: 24.0 };
            p.round_rect(cancel, 12.0, dim(0x24));
            p.text(tr("Cancel"), cancel, &TextStyle { size: 11.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() });
            p.round_rect(confirm, 12.0, theme.accent);
            p.text(tr("Confirm"), confirm, &TextStyle { size: 11.5, weight: 600, color: ink, align: Align::Center, ..TextStyle::default() });
            hits.push(HitRegion { rect: cancel, action: Action::Assistant(AssistantAction::Cancel), drag: false });
            hits.push(HitRegion { rect: confirm, action: Action::Assistant(AssistantAction::Confirm), drag: false });
            let _ = bottom;
        } else {
            // Chat bubbles: newest at the bottom.
            if self.bubbles.is_empty() {
                p.round_rect(RectF { x: area.x, y: top, w: area.w, h: 54.0 }, 14.0, dim(0x14));
                p.text(tr("Hey â€” I'm Xybor AI."), RectF { x: area.x + 14.0, y: top + 8.0, w: area.w - 28.0, h: 20.0 }, &style(14.0, 700, theme.text));
                p.text(tr("Ask me to open apps, set timers/alarms, write files, draft email or change settings."), RectF { x: area.x + 14.0, y: top + 29.0, w: area.w - 28.0, h: 18.0 }, &style(11.0, 400, theme.subtext));
            } else {
                let mut rows = Vec::new();
                for (mine, text) in self.bubbles.iter().rev().take(3) {
                    rows.push((*mine, text.replace('\n', " ")));
                }
                let mut y = bottom;
                for (mine, text) in rows {
                    let th = 24.0;
                    y -= th;
                    if y < top {
                        break;
                    }
                    let maxw = area.w * 0.82;
                    let tw = (p.text_width(&text, &style(12.0, 500, theme.text)).ceil() + 24.0).min(maxw);
                    let bubble = RectF { x: if mine { area.x + area.w - tw } else { area.x }, y, w: tw, h: th };
                    p.round_rect(bubble, 12.0, if mine { dim(0x26) } else { Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0x2A) });
                    p.text(&text, RectF { x: bubble.x + 12.0, y: bubble.y + 4.0, w: bubble.w - 24.0, h: 16.0 }, &style(12.0, if mine { 500 } else { 600 }, theme.text));
                    y -= 4.0;
                }
                if self.busy {
                    p.text(tr("Thinkingâ€¦"), RectF { x: area.x + 6.0, y: top, w: 120.0, h: 16.0 }, &style(10.5, 500, theme.subtext));
                }
            }
        }

        let input = RectF { x: area.x, y: area.y + area.h - input_h, h: input_h, w: area.w - 74.0, ..area };
        p.round_rect(input, input_h / 2.0, dim(if self.field.active() { 0x2C } else { 0x18 }));
        p.icon('\u{E99A}', RectF { x: input.x + 11.0, y: input.y + 9.0, w: 16.0, h: 16.0 }, 10.0, theme.accent);
        self.field.draw(p, RectF { x: input.x + 34.0, y: input.y + 6.0, w: input.w - 46.0, h: 22.0 }, tr("Tell Xybor AI what to doâ€¦"), 12.5);
        hits.push(HitRegion { rect: input, action: Action::Assistant(AssistantAction::Focus), drag: false });
        let blocked = self.busy || self.pending.is_some();
        let send = RectF { x: area.x + area.w - 66.0, y: input.y, w: 66.0, h: input_h };
        p.round_rect(send, input_h / 2.0, if blocked { dim(0x22) } else { theme.accent });
        p.icon('\u{E725}', send, 12.0, if blocked { theme.subtext } else { ink });
        if !blocked {
            hits.push(HitRegion { rect: send, action: Action::Assistant(AssistantAction::Send), drag: false });
        }
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Assistant(a) = a else { return false };
        match a {
            AssistantAction::Focus => {
                self.field.focus(ctx.hwnd);
                true
            }
            AssistantAction::Send => {
                self.send_prompt();
                true
            }
            AssistantAction::Confirm => {
                self.resolve(true);
                true
            }
            AssistantAction::Cancel => {
                self.resolve(false);
                true
            }
        }
    }

    fn on_event(&mut self, e: &AppEvent, _ctx: &mut Ctx) -> bool {
        let AppEvent::Assistant(news) = e else { return false };
        match news {
            News::Reply(text) => {
                self.busy = false;
                self.history.push(serde_json::json!({"role":"assistant","content":text}));
                self.bubbles.push((false, text.clone()));
            }
            News::Tools { calls, raw, note } => {
                self.busy = false;
                self.history.push(raw.clone());
                if !note.is_empty() {
                    self.bubbles.push((false, note.clone()));
                }
                self.pending = Some(
                    calls
                        .iter()
                        .map(|c| Call { id: c.id.clone(), name: c.name.clone(), args: c.args.clone(), ok: true })
                        .collect(),
                );
                self.pending_note = if note.is_empty() { tr("Confirm action").into() } else { note.clone() };
            }
        }
        true
    }

    fn on_char(&mut self, c: char, _ctx: &mut Ctx) -> bool {
        if !self.field.active() {
            return false;
        }
        match c {
            '\r' => {
                self.send_prompt();
                true
            }
            '\u{1b}' => {
                self.field.let_go();
                true
            }
            c => {
                self.field.type_char(c);
                true
            }
        }
    }

    fn on_key(&mut self, _key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        self.field.active()
    }

    fn holds_open(&self) -> bool {
        self.field.has_keyboard()
    }
}
