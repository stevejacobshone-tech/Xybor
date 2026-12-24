//! Tiny Xybor helper: keeps the dock visible on the desktop/home view and
//! hidden while another app is in front by rewriting `hide = "..."` in
//! Xybor's config.toml (hot-reloaded). As a safety net it also puts Windows'
//! own taskbar back if Xybor isn't running (e.g. it failed to start at boot),
//! and gives Xybor one restart attempt during the first seconds after login.
#![windows_subsystem = "windows"]
use std::ffi::c_void;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

#[link(name = "user32")]
extern "system" {
    fn GetForegroundWindow() -> *mut c_void;
    fn GetClassNameW(hwnd: *mut c_void, buf: *mut u16, max: i32) -> i32;
    fn GetWindowTextW(hwnd: *mut c_void, buf: *mut u16, max: i32) -> i32;
    fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
    fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
    fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
    fn CreateMutexW(attrs: *mut c_void, owner: i32, name: *const u16) -> *mut c_void;
    fn GetLastError() -> u32;
}
#[link(name = "shell32")]
extern "system" {
    fn SHAppBarMessage(msg: u32, data: *mut APPBARDATA) -> usize;
}
#[link(name = "kernel32")]
extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn QueryFullProcessImageNameW(process: *mut c_void, flags: u32, buf: *mut u16, size: *mut u32) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
}

#[repr(C)]
struct APPBARDATA {
    cb_size: u32,
    hwnd: *mut c_void,
    callback: u32,
    edge: u32,
    rc: [i32; 4],
    lparam: isize,
}

const ABM_SETSTATE: u32 = 0x0000_000A;
const SW_SHOW: i32 = 5;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn class_of(hwnd: *mut c_void) -> String {
    if hwnd.is_null() { return String::new(); }
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), 128) };
    if n <= 0 { return String::new(); }
    String::from_utf16_lossy(&buf[..n as usize]).to_ascii_lowercase()
}

fn title_of(hwnd: *mut c_void) -> String {
    if hwnd.is_null() { return String::new(); }
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), 256) };
    if n <= 0 { return String::new(); }
    String::from_utf16_lossy(&buf[..n as usize]).to_ascii_lowercase()
}

fn process_of(hwnd: *mut c_void) -> String {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 { return String::new(); }
        let h = OpenProcess(0x1000, 0, pid); // PROCESS_QUERY_LIMITED_INFORMATION
        if h.is_null() { return String::new(); }
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        if ok == 0 { return String::new(); }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        full.rsplit('\\').next().unwrap_or("").to_ascii_lowercase()
    }
}

/// Desktop/home view: the shell itself, Xybor, or no foreground window.
fn on_home() -> bool {
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_null() { return true; }
    let cls = class_of(fg);
    if cls.is_empty() || cls.starts_with("xybor") { return true; }
    if matches!(cls.as_str(), "progman" | "workerw" | "syslistview32" | "xamlexplorerhostislandwindow_wasdk" | "shell_traywnd" | "shell_secondarytraywnd") {
        return true;
    }
    if cls == "windows.ui.core.corewindow" && title_of(fg).contains("lock screen") {
        return true;
    }
    let proc = process_of(fg);
    if proc == "lockapp.exe" { return true; }
    if matches!(proc.as_str(), "startmenuexperiencehost.exe" | "searchhost.exe" | "searchapp.exe" | "shellexperiencehost.exe" | "shellhost.exe") {
        return true;
    }
    if proc == "explorer.exe" && !matches!(cls.as_str(), "cabinetwclass" | "explorewclass" | "arke") {
        return true;
    }
    false
}

fn config_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join(r"Programs\Xybor\Xybor\data\config.toml"))
}

fn marker_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join(r"Programs\Xybor\Xybor\data\taskbar-hidden.txt"))
}

fn overlay_running() -> bool {
    let cls = wide("XyborOverlay");
    !unsafe { FindWindowW(cls.as_ptr(), std::ptr::null()) }.is_null()
}

/// Shows Windows' taskbar again with auto-hide off and drops Xybor's stale
/// "taskbar hidden" marker, for when Xybor is not running.
fn restore_windows_taskbar() {
    for name in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"] {
        let cls = wide(name);
        let h = unsafe { FindWindowW(cls.as_ptr(), std::ptr::null()) };
        if h.is_null() {
            continue;
        }
        unsafe {
            ShowWindow(h, SW_SHOW);
        }
        if name == "Shell_TrayWnd" {
            let mut data = APPBARDATA {
                cb_size: size_of::<APPBARDATA>() as u32,
                hwnd: h,
                callback: 0,
                edge: 0,
                rc: [0; 4],
                lparam: 0, // ABS_AUTOHIDE off
            };
            unsafe {
                SHAppBarMessage(ABM_SETSTATE, &mut data);
            }
        }
    }
    if let Some(m) = marker_path() {
        let _ = fs::remove_file(m);
    }
}

fn set_hide(path: &PathBuf, want: &str) {
    let Ok(text) = fs::read_to_string(path) else { return };
    let mut in_taskbar = false;
    let mut changed = false;
    let mut out = String::with_capacity(text.len() + 8);
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_taskbar = trimmed.eq_ignore_ascii_case("[taskbar]");
        }
        if in_taskbar && trimmed.starts_with("hide") && trimmed.contains('=') {
            let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
            let newline = if line.ends_with("\r\n") { "\r\n" } else if line.ends_with('\n') { "\n" } else { "" };
            let new_line = format!("{indent}hide = \"{want}\"{newline}");
            if new_line != line {
                out.push_str(&new_line);
                changed = true;
            } else {
                out.push_str(line);
            }
        } else {
            out.push_str(line);
        }
    }
    if !changed { return; }
    let tmp = path.with_extension("toml.docktmp");
    if fs::write(&tmp, out).is_ok() && fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

fn main() {
    let Some(cfg) = config_path() else { return };
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf()));
    // One helper per session, however often Xybor starts.
    let mname = wide(r"Local\Xybor.DockAuto.Single");
    let _mutex = unsafe { CreateMutexW(std::ptr::null_mut(), 0, mname.as_ptr()) };
    if unsafe { GetLastError() } == 183 {
        return;
    }
    let started = Instant::now();
    let mut last_try: Option<Instant> = None;
    let mut missing_since: Option<Instant> = None;
    let mut last: Option<&str> = None;
    loop {
        let want = if on_home() { "maximized" } else { "always" };
        if last != Some(want) {
            set_hide(&cfg, want);
            last = Some(want);
        }
        // Safety net: if Xybor isn't running, bring Windows' taskbar back.
        if overlay_running() {
            missing_since = None;
        } else {
            let since = *missing_since.get_or_insert_with(Instant::now);
            // During login, keep trying to start Xybor for the first 60 seconds.
            if since.elapsed() >= Duration::from_millis(800)
                && started.elapsed() < Duration::from_secs(60)
                && last_try.is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
            {
                last_try = Some(Instant::now());
                if let Some(d) = &dir {
                    use std::os::windows::process::CommandExt;
                    let _ = Command::new(d.join("xybor.exe")).arg("--startup").current_dir(d).creation_flags(0x0800_0000).spawn();
                }
            }
            if since.elapsed() >= Duration::from_secs(3) {
                restore_windows_taskbar();
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
