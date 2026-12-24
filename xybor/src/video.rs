//! Xybor Island video mini-player window management.
//!
//! The browser extension moves a streaming site's `<video>` element into a
//! Chrome/Edge Document Picture-in-Picture window. This module adopts that
//! window: it places it at the island and animates it out into a floating
//! mini-player, then handles moving/resizing from the extension's drag and
//! resize buttons over the same localhost API as the password helper.

use std::ffi::c_void;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};

type Hwnd = *mut c_void;
type Hmonitor = *mut c_void;

const HWND_TOPMOST: Hwnd = -1isize as Hwnd;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;
const SWP_SHOWWINDOW: u32 = 0x0040;
const GWL_EXSTYLE: i32 = -20;
const WS_EX_TOPMOST: u32 = 0x0000_0008;
const VK_LBUTTON: i32 = 0x01;
const SM_CXSCREEN: i32 = 0;
const SM_CYSCREEN: i32 = 1;
const MONITOR_DEFAULTTONEAREST: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Rect {
    fn width(self) -> i32 {
        self.right - self.left
    }
    fn height(self) -> i32 {
        self.bottom - self.top
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct MonitorInfo {
    cb_size: u32,
    rc_monitor: Rect,
    rc_work: Rect,
    dw_flags: u32,
}

type EnumWindowsProc = unsafe extern "system" fn(Hwnd, isize) -> i32;

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumWindows(callback: EnumWindowsProc, lparam: isize) -> i32;
    fn IsWindow(hwnd: Hwnd) -> i32;
    fn IsWindowVisible(hwnd: Hwnd) -> i32;
    fn GetClassNameW(hwnd: Hwnd, buf: *mut u16, max: i32) -> i32;
    fn GetWindowLongW(hwnd: Hwnd, index: i32) -> i32;
    fn GetWindowRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
    fn SetWindowPos(hwnd: Hwnd, after: Hwnd, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn GetSystemMetrics(index: i32) -> i32;
    fn FindWindowW(class: *const u16, title: *const u16) -> Hwnd;
    fn MonitorFromWindow(hwnd: Hwnd, flags: u32) -> Hmonitor;
    fn GetMonitorInfoW(monitor: Hmonitor, info: *mut MonitorInfo) -> i32;
    fn ShowWindow(hwnd: Hwnd, command: i32) -> i32;
    fn SetWindowRgn(hwnd: Hwnd, region: *mut c_void, redraw: i32) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateRoundRectRgn(left: i32, top: i32, right: i32, bottom: i32, ellipse_w: i32, ellipse_h: i32) -> *mut c_void;
    fn DeleteObject(object: *mut c_void) -> i32;
}

const SW_HIDE: i32 = 0;

/// The documented picture-in-picture window currently controlled by the island.
static TRACKED: Mutex<Option<isize>> = Mutex::new(None);

/// Geometry of the browser chrome inside Chromium's Document PiP window so we
/// can clip it out and show only our rounded island surface.
#[derive(Clone, Copy)]
struct Metrics {
    border: i32,
    chrome_top: i32,
    radius: i32,
    scale: f32,
}

static METRICS: Mutex<Option<Metrics>> = Mutex::new(None);

fn read_metrics() -> Option<Metrics> {
    *METRICS.lock().ok()?
}

fn metrics_from_request(req: &Value, physical_w: i32, physical_h: i32) -> Metrics {
    let css_w = req.get("outerWidth").and_then(Value::as_f64).unwrap_or(480.0).max(180.0) as f32;
    let css_h = req.get("outerHeight").and_then(Value::as_f64).unwrap_or(330.0).max(120.0) as f32;
    let css_iw = req.get("innerWidth").and_then(Value::as_f64).unwrap_or(css_w as f64 - 14.0).max(120.0) as f32;
    let css_ih = req.get("innerHeight").and_then(Value::as_f64).unwrap_or(css_h as f64 - 90.0).max(60.0) as f32;
    let scale = if physical_w > 0 && css_w > 0.0 { physical_w as f32 / css_w } else { 1.0 };
    let border = (((css_w - css_iw).max(0.0)) * 0.5 * scale).round().max(0.0) as i32;
    let chrome_top = (((css_h - css_ih).max(0.0)) * scale - border as f32).round().max(0.0) as i32;
    let radius = (18.0 * scale).round().max(8.0) as i32;
    let _ = physical_h;
    Metrics { border, chrome_top, radius, scale }
}

fn apply_region(hwnd: Hwnd, window_w: i32, window_h: i32, m: Metrics) {
    let left = m.border;
    let top = m.chrome_top;
    let right = (window_w - m.border).max(left + 2);
    let bottom = (window_h - m.border).max(top + 2);
    let radius = m.radius.min((bottom - top) / 2).max(0);
    unsafe {
        let region = CreateRoundRectRgn(left, top, right, bottom, radius * 2, radius * 2);
        if !region.is_null() && SetWindowRgn(hwnd, region, 1) == 0 {
            let _ = DeleteObject(region);
        }
    }
}

/// Converts a visible content rectangle (screen coordinates) to the outer
/// Chromium window rectangle that puts our page exactly there.
fn window_rect_for_visible(visible: Rect, m: Metrics) -> Rect {
    Rect {
        left: visible.left - m.border,
        top: visible.top - m.chrome_top,
        right: visible.right + m.border,
        bottom: visible.bottom + m.border,
    }
}

fn tracked_any() -> Option<Hwnd> {
    let raw = (*TRACKED.lock().ok()?)?;
    let hwnd = raw as Hwnd;
    unsafe { (IsWindow(hwnd) != 0).then_some(hwnd) }
}

fn tracked() -> Option<Hwnd> {
    let hwnd = tracked_any()?;
    unsafe { (IsWindowVisible(hwnd) != 0).then_some(hwnd) }
}

fn set_tracked(hwnd: Option<Hwnd>) {
    if let Ok(mut slot) = TRACKED.lock() {
        *slot = hwnd.map(|h| h as isize);
    }
}

/// The manifest asks for document-picture-in-picture and Chromium renders it
/// in a topmost `Chrome_WidgetWin_1` window of this approximate size.
struct FindPip {
    best: Option<(Hwnd, i64)>,
}

unsafe extern "system" fn find_pip_callback(hwnd: Hwnd, lparam: isize) -> i32 {
    let find = unsafe { &mut *(lparam as *mut FindPip) };
    unsafe {
        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let mut class = [0u16; 64];
        let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        if n <= 0 {
            return 1;
        }
        let class = String::from_utf16_lossy(&class[..n as usize]);
        if class != "Chrome_WidgetWin_1" {
            return 1;
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if ex_style & WS_EX_TOPMOST == 0 {
            return 1;
        }
        let mut rect = Rect::default();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return 1;
        }
        let (w, h) = (rect.width(), rect.height());
        if !(260..=1000).contains(&w) || !(140..=700).contains(&h) {
            return 1;
        }
        let area = i64::from(w) * i64::from(h);
        if find.best.is_none_or(|(_, best)| area < best) {
            find.best = Some((hwnd, area));
        }
    }
    1
}

fn find_pip() -> Option<Hwnd> {
    let mut find = FindPip { best: None };
    unsafe {
        let _ = EnumWindows(find_pip_callback, &mut find as *mut FindPip as isize);
    }
    find.best.map(|(hwnd, _)| hwnd)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn overlay_rect() -> Option<Rect> {
    let class = wide("XyborOverlay");
    let hwnd = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
    if hwnd.is_null() {
        return None;
    }
    let mut rect = Rect::default();
    (unsafe { GetWindowRect(hwnd, &mut rect) } != 0).then_some(rect)
}

fn work_area(hwnd: Hwnd) -> Rect {
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if !monitor.is_null() {
            let mut info = MonitorInfo {
                cb_size: size_of::<MonitorInfo>() as u32,
                rc_monitor: Rect::default(),
                rc_work: Rect::default(),
                dw_flags: 0,
            };
            if GetMonitorInfoW(monitor, &mut info) != 0 {
                return info.rc_work;
            }
        }
        let w = GetSystemMetrics(SM_CXSCREEN).max(800);
        let h = GetSystemMetrics(SM_CYSCREEN).max(600);
        Rect { left: 0, top: 0, right: w, bottom: h }
    }
}

/// Hides the freshly created Document PiP window until the user leaves the tab.
fn arm_window(req: &Value) -> Value {
    let mut hwnd = find_pip();
    for _ in 0..20 {
        if hwnd.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        hwnd = find_pip();
    }
    let Some(hwnd) = hwnd else {
        return json!({"ok": false, "error": "mini-player window not found"});
    };
    set_tracked(Some(hwnd));
    let mut rect = Rect::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut rect);
    }
    let metrics = metrics_from_request(req, rect.width(), rect.height());
    if let Ok(mut slot) = METRICS.lock() {
        *slot = Some(metrics);
    }
    apply_region(hwnd, rect.width(), rect.height(), metrics);
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
    }
    json!({"ok": true})
}

/// Hides the floating mini-player while keeping its window ready to show again.
fn hide_window() -> Value {
    if let Some(hwnd) = tracked_any() {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
        json!({"ok": true})
    } else {
        json!({"ok": false, "error": "no mini-player"})
    }
}

fn open_window(req: &Value) -> Value {
    // The extension calls this after requestWindow() resolved; the window may
    // already be tracked and hidden, or found here if it was shown directly.
    let mut hwnd = tracked_any();
    for _ in 0..20 {
        if hwnd.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        hwnd = find_pip();
    }
    let Some(hwnd) = hwnd else {
        return json!({"ok": false, "error": "mini-player window not found"});
    };
    set_tracked(Some(hwnd));

    let mut initial = Rect::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut initial);
    }
    let metrics = metrics_from_request(req, initial.width(), initial.height());
    if let Ok(mut slot) = METRICS.lock() {
        *slot = Some(metrics);
    }
    let scale = metrics.scale.max(0.5);
    let header = (38.0 * scale).round() as i32;

    let area = work_area(hwnd);
    let center_x = overlay_rect()
        .map(|r| (r.left + r.right) / 2)
        .unwrap_or((area.left + area.right) / 2);
    let screen_w_css = area.width() as f32 / scale;
    let final_w_css = (screen_w_css * 0.42).clamp(360.0, 560.0);
    let final_w = (final_w_css * scale).round() as i32;
    let final_h = ((final_w as f32 * 9.0 / 16.0).round() as i32 + header).max(200);
    let final_x = (center_x - final_w / 2).clamp(area.left, area.right - final_w);
    let final_y = area.top;

    // Flow out of the dynamic island: start as a small rounded pill at the
    // top centre, then expand downward into the video mini-player.
    let start_w = ((final_w as f32) * 0.38).round() as i32;
    let start_h = ((40.0 * scale).round() as i32).max(34);
    let start_x = center_x - start_w / 2;
    let start_y = area.top;

    let start_visible = Rect { left: start_x, top: start_y, right: start_x + start_w, bottom: start_y + start_h };
    let final_visible = Rect { left: final_x, top: final_y, right: final_x + final_w, bottom: final_y + final_h };
    let wr = window_rect_for_visible(start_visible, metrics);
    unsafe {
        SetWindowPos(hwnd, HWND_TOPMOST, wr.left, wr.top, wr.width(), wr.height(), SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
    apply_region(hwnd, wr.width(), wr.height(), metrics);
    let frames = 20;
    for i in 1..=frames {
        if tracked_any().is_none() {
            break;
        }
        let t = i as f32 / frames as f32;
        let ease = 1.0 - (1.0 - t).powi(3);
        let lerp = |a: i32, b: i32| a + ((b - a) as f32 * ease).round() as i32;
        let visible = Rect {
            left: lerp(start_visible.left, final_visible.left),
            top: lerp(start_visible.top, final_visible.top),
            right: lerp(start_visible.right, final_visible.right),
            bottom: lerp(start_visible.bottom, final_visible.bottom),
        };
        let wr = window_rect_for_visible(visible, metrics);
        unsafe {
            SetWindowPos(hwnd, HWND_TOPMOST, wr.left, wr.top, wr.width(), wr.height(), SWP_NOACTIVATE);
        }
        apply_region(hwnd, wr.width(), wr.height(), metrics);
        std::thread::sleep(Duration::from_millis(16));
    }
    json!({"ok": true, "rect": [final_x, final_y, final_w, final_h]})
}

fn left_down() -> bool {
    unsafe { GetAsyncKeyState(VK_LBUTTON) < 0 }
}

fn drag_window() -> Value {
    let Some(hwnd) = tracked() else {
        return json!({"ok": false, "error": "no mini-player"});
    };
    let mut cursor = Point::default();
    let mut rect = Rect::default();
    unsafe {
        if GetCursorPos(&mut cursor) == 0 || GetWindowRect(hwnd, &mut rect) == 0 {
            return json!({"ok": false, "error": "cursor/window unavailable"});
        }
    }
    let dx = cursor.x - rect.left;
    let dy = cursor.y - rect.top;
    while left_down() {
        if tracked().is_none() {
            break;
        }
        unsafe {
            if GetCursorPos(&mut cursor) != 0 {
                SetWindowPos(hwnd, HWND_TOPMOST, cursor.x - dx, cursor.y - dy, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    json!({"ok": true})
}

fn resize_window() -> Value {
    let Some(hwnd) = tracked() else {
        return json!({"ok": false, "error": "no mini-player"});
    };
    let mut start_cursor = Point::default();
    let mut start_rect = Rect::default();
    unsafe {
        if GetCursorPos(&mut start_cursor) == 0 || GetWindowRect(hwnd, &mut start_rect) == 0 {
            return json!({"ok": false, "error": "cursor/window unavailable"});
        }
    }
    let area = work_area(hwnd);
    let metrics = read_metrics().unwrap_or(Metrics { border: 0, chrome_top: 0, radius: 24, scale: 1.0 });
    let min_w = ((250.0 * metrics.scale).round() as i32 + 2 * metrics.border).max(200);
    let min_h = ((150.0 * metrics.scale).round() as i32 + metrics.chrome_top + metrics.border).max(140);
    let max_w = area.width().max(min_w);
    let max_h = area.height().max(min_h);
    let mut cursor = start_cursor;
    while left_down() {
        if tracked().is_none() {
            break;
        }
        unsafe {
            if GetCursorPos(&mut cursor) != 0 {
                let w = (start_rect.width() + (cursor.x - start_cursor.x)).clamp(min_w, max_w);
                let h = (start_rect.height() + (cursor.y - start_cursor.y)).clamp(min_h, max_h);
                SetWindowPos(hwnd, HWND_TOPMOST, start_rect.left, start_rect.top, w, h, SWP_NOACTIVATE);
                apply_region(hwnd, w, h, metrics);
            }
        }
        std::thread::sleep(Duration::from_millis(12));
    }
    json!({"ok": true})
}

/// Handles video mini-player API actions; `None` leaves password actions alone.
pub fn api(action: &str, req: &Value) -> Option<Value> {
    match action {
        "video_arm" => Some(arm_window(req)),
        "video_hide" => Some(hide_window()),
        "video_open" => Some(open_window(req)),
        "video_drag" => Some(drag_window()),
        "video_resize" => Some(resize_window()),
        "video_close" => {
            set_tracked(None);
            Some(json!({"ok": true}))
        }
        _ => None,
    }
}
