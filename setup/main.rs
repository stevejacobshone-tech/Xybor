//! Xybor + Dock Setup -- one-click, single-file installer/configurator.
//! Embeds the Xybor app (a rebranded build of PixelPerch 1.4.0, MIT, by Rover1218)
//! and the small dock-visibility helper. Per-user only: HKCU + %LOCALAPPDATA%.
#![windows_subsystem = "windows"]
use std::ffi::c_void;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

const APPBIN: &[u8] = include_bytes!("assets/xybor.exe");
const HELPER: &[u8] = include_bytes!("assets/xybor_dock_auto.exe");
const ONNXRUNTIME: &[u8] = include_bytes!("assets/onnxruntime.dll");
const YUNET: &[u8] = include_bytes!("assets/face/yunet.onnx");
const SFACE: &[u8] = include_bytes!("assets/face/sface.onnx");
const ONNX_LICENSE: &str = include_str!("assets/ONNXRuntime-LICENSE.txt");
const ONNX_NOTICES: &str = include_str!("assets/ONNXRuntime-ThirdPartyNotices.txt");
const THIRD_PARTY_NOTICES: &str = include_str!("../licenses/PixelPerch-LICENSE.txt");
const UI_SCRIPT: &str = include_str!("installer.ps1");
/// Optional build-time Google OAuth client JSON for the installer to seal
/// into the user's data folder. Leave unset for a public/source build.
const GOOGLE_CLIENT_JSON: &str = match option_env!("XYBOR_GOOGLE_CLIENT_JSON") {
    Some(s) => s,
    None => "",
};

const CONFIG: &str = r#"[wallpapers]
from = "calm"
daily = true

[widgets]
place = "Aluva, Kerala, India"

[taskbar]
enabled = true
preview = false
shape = "island"
edge = "auto"
autohide = true
hide = "maximized"
under = false
width = "fit"
height = 44.0
gap = 10.0
icons = 100.0
zoom = true
speed = "quick"
start = true
search = false
mic = false
network = false
sound = false
quick = "never"
language = false
clock = false
tray = "primary"
badges = true
desktop = false
apps = "all"

[notifications]
enabled = true
without_banners = true

[music]
spotify_client_id = "49fdbb206cc343a4b047f4b8c341fb54"

[alerts]
enabled = true
snooze_minutes = 5
# at: "HH:MM" daily or "YYYY-MM-DD HH:MM" once; ring=false is a custom notification.
alarms = [
    # { label = "Wake up", at = "07:30", ring = true },
]

[search]
key = "alt+space"
"#;

type HKEY = *mut c_void;
const HKEY_CURRENT_USER: HKEY = 0x80000001usize as HKEY;
const KEY_READ: u32 = 0x0002_0019;
const KEY_WRITE: u32 = 0x0002_0006;
const KEY_SET_VALUE: u32 = 0x0002;
const KEY_WOW64_64KEY: u32 = 0x0100;
const REG_SZ: u32 = 1;
const REG_DWORD: u32 = 4;

#[link(name = "advapi32")]
extern "system" {
    fn RegCreateKeyExW(key: HKEY, subkey: *const u16, reserved: u32, class: *mut u16, options: u32, sam: u32, attrs: *const c_void, result: *mut HKEY, disposition: *mut u32) -> i32;
    fn RegOpenKeyExW(key: HKEY, subkey: *const u16, options: u32, sam: u32, result: *mut HKEY) -> i32;
    fn RegSetValueExW(key: HKEY, name: *const u16, reserved: u32, kind: u32, data: *const u8, len: u32) -> i32;
    fn RegDeleteValueW(key: HKEY, name: *const u16) -> i32;
    fn RegQueryValueExW(key: HKEY, name: *const u16, reserved: *mut u32, kind: *mut u32, data: *mut u8, len: *mut u32) -> i32;
    fn RegEnumKeyExW(key: HKEY, index: u32, name: *mut u16, name_len: *mut u32, reserved: *mut u32, class: *mut u16, class_len: *mut u32, written: *mut c_void) -> i32;
    fn RegCloseKey(key: HKEY) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
}

#[repr(C)]
struct DataBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

#[link(name = "crypt32")]
extern "system" {
    fn CryptProtectData(
        data_in: *const DataBlob,
        description: *const u16,
        entropy: *const DataBlob,
        reserved: *mut c_void,
        prompt: *const c_void,
        flags: u32,
        data_out: *mut DataBlob,
    ) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(ptr: *mut c_void) -> *mut c_void;
}

/// Seals text for the current Windows user, matching the app's `dpapi:` format.
fn seal_for_user(text: &str) -> Option<String> {
    let input = DataBlob { cb_data: text.len() as u32, pb_data: text.as_ptr() as *mut u8 };
    let mut out = DataBlob { cb_data: 0, pb_data: std::ptr::null_mut() };
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            0x1,
            &mut out,
        )
    };
    if ok == 0 || out.pb_data.is_null() {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(out.pb_data, out.cb_data as usize) }.to_vec();
    unsafe {
        LocalFree(out.pb_data as *mut c_void);
    }
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Some(format!("dpapi:{hex}"))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn set_dword(subkey: &str, name: &str, value: u32) -> bool {
    let sk = wide(subkey);
    let mut h: HKEY = std::ptr::null_mut();
    if RegCreateKeyExW(HKEY_CURRENT_USER, sk.as_ptr(), 0, std::ptr::null_mut(), 0, KEY_WRITE | KEY_WOW64_64KEY, std::ptr::null(), &mut h, std::ptr::null_mut()) != 0 || h.is_null() {
        return false;
    }
    let n = wide(name);
    let v = value.to_le_bytes();
    let ok = RegSetValueExW(h, n.as_ptr(), 0, REG_DWORD, v.as_ptr(), 4) == 0;
    RegCloseKey(h);
    ok
}

unsafe fn set_string(subkey: &str, name: &str, value: &str) -> bool {
    let sk = wide(subkey);
    let mut h: HKEY = std::ptr::null_mut();
    if RegCreateKeyExW(HKEY_CURRENT_USER, sk.as_ptr(), 0, std::ptr::null_mut(), 0, KEY_WRITE | KEY_WOW64_64KEY, std::ptr::null(), &mut h, std::ptr::null_mut()) != 0 || h.is_null() {
        return false;
    }
    let n = wide(name);
    let v = wide(value);
    let ok = RegSetValueExW(h, n.as_ptr(), 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32) == 0;
    RegCloseKey(h);
    ok
}

unsafe fn delete_value(subkey: &str, name: &str) {
    let sk = wide(subkey);
    let mut h: HKEY = std::ptr::null_mut();
    if RegOpenKeyExW(HKEY_CURRENT_USER, sk.as_ptr(), 0, KEY_SET_VALUE | KEY_WOW64_64KEY, &mut h) == 0 && !h.is_null() {
        let n = wide(name);
        let _ = RegDeleteValueW(h, n.as_ptr());
        RegCloseKey(h);
    }
}

/// Disable Windows notification banners for every sender that has notifications enabled.
unsafe fn disable_banners() -> usize {
    let root = wide(r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings");
    let mut hroot: HKEY = std::ptr::null_mut();
    if RegOpenKeyExW(HKEY_CURRENT_USER, root.as_ptr(), 0, KEY_READ | KEY_WOW64_64KEY, &mut hroot) != 0 || hroot.is_null() {
        return 0;
    }
    let mut count = 0usize;
    let mut index = 0u32;
    loop {
        let mut name = [0u16; 512];
        let mut len = name.len() as u32;
        let rc = RegEnumKeyExW(hroot, index, name.as_mut_ptr(), &mut len, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        if rc != 0 { break; }
        index += 1;
        let sub = String::from_utf16_lossy(&name[..len as usize]);
        let full = format!(r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\{}", sub);
        let fw = wide(&full);
        let mut hsub: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, fw.as_ptr(), 0, KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY, &mut hsub) != 0 || hsub.is_null() {
            continue;
        }
        // Skip senders whose notifications are already turned off entirely.
        let en = wide("Enabled");
        let mut enabled = 0u32;
        let mut sz = 4u32;
        let mut kind = 0u32;
        let has_enabled = RegQueryValueExW(hsub, en.as_ptr(), std::ptr::null_mut(), &mut kind, &mut enabled as *mut u32 as *mut u8, &mut sz) == 0 && kind == REG_DWORD;
        if has_enabled && enabled == 0 {
            RegCloseKey(hsub);
            continue;
        }
        let banner = wide("ShowBanner");
        let zero = 0u32.to_le_bytes();
        if RegSetValueExW(hsub, banner.as_ptr(), 0, REG_DWORD, zero.as_ptr(), 4) == 0 {
            count += 1;
        }
        RegCloseKey(hsub);
    }
    RegCloseKey(hroot);
    count
}

fn hidden(mut cmd: Command) -> Command {
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

fn kill(name: &str) {
    let _ = hidden(Command::new("taskkill.exe")).args(["/F", "/IM", name]).status();
}

fn local_app_data() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
}

/// The installed app must carry the package identity's real name so Windows
/// keeps its notification permission between installs/restarts.
fn app_with_identity() -> Vec<u8> {
    let mut bytes = APPBIN.to_vec();
    let needle = b"packageName=\"PixelPerch.SetupApp\"";
    if let Some(at) = bytes.windows(needle.len()).position(|w| w == needle) {
        let start = at + b"packageName=\"PixelPerch.".len();
        bytes[start..start + 8].copy_from_slice(b"Personal");
    }
    bytes
}

fn write_retry(path: &PathBuf, bytes: &[u8]) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..12 {
        match fs::write(path, bytes) {
            Ok(()) => return Ok(()),
            Err(e) => { last = e.to_string(); std::thread::sleep(Duration::from_millis(350)); }
        }
    }
    Err(format!("Could not write {}: {}", path.display(), last))
}

fn run_setup() -> Result<(usize, PathBuf), String> {
    let dir = local_app_data().join(r"Programs\Xybor\Xybor");
    let data = dir.join("data");
    fs::create_dir_all(&data).map_err(|e| format!("Could not create {}: {}", data.display(), e))?;

    // Stop old copies (including a previous PixelPerch install) so their files can be replaced.
    for name in ["xybor.exe", "xybor_dock_auto.exe", "pixelperch.exe", "perch_dock_auto.exe"] {
        kill(name);
    }
    std::thread::sleep(Duration::from_millis(1200));

    let app = dir.join("xybor.exe");
    let helper = dir.join("xybor_dock_auto.exe");
    write_retry(&app, &app_with_identity())?;
    write_retry(&helper, HELPER)?;

    // Third-party notices (MIT and ONNX Runtime), with a neutral file name.
    let licenses = dir.join("Licenses");
    let _ = fs::create_dir_all(&licenses);
    let _ = fs::remove_file(licenses.join("PixelPerch-MIT.txt"));
    let _ = fs::write(licenses.join("MIT-Notice.txt"), THIRD_PARTY_NOTICES);

    // Local webcam Face ID: ONNX Runtime DLL beside the app and models in data\models.
    let put = |path: PathBuf, bytes: &[u8]| -> Result<(), String> {
        if fs::metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64) {
            return Ok(());
        }
        write_retry(&path, bytes)
    };
    put(dir.join("onnxruntime.dll"), ONNXRUNTIME)?;
    let models = data.join("models");
    let _ = fs::create_dir_all(&models);
    put(models.join("yunet.onnx"), YUNET)?;
    put(models.join("sface.onnx"), SFACE)?;
    let _ = fs::write(licenses.join("ONNXRuntime-LICENSE.txt"), ONNX_LICENSE);
    let _ = fs::write(licenses.join("ONNXRuntime-ThirdPartyNotices.txt"), ONNX_NOTICES);

    // Xybor Passwords browser extensions (load unpacked in Chrome/Edge/Brave or Firefox).
    let ext = local_app_data().join(r"Xybor\Extension");
    for (sub, files) in [
        ("chromium", [
            ("manifest.json", include_str!("../extension/chromium/manifest.json")),
            ("background.js", include_str!("../extension/chromium/background.js")),
            ("content.js", include_str!("../extension/chromium/content.js")),
        ]),
        ("firefox", [
            ("manifest.json", include_str!("../extension/firefox/manifest.json")),
            ("background.js", include_str!("../extension/firefox/background.js")),
            ("content.js", include_str!("../extension/firefox/content.js")),
        ]),
    ] {
        let folder = ext.join(sub);
        let _ = fs::create_dir_all(&folder);
        for (name, body) in files {
            let _ = fs::write(folder.join(name), body);
        }
    }

    // Keep the user's settings: only write the defaults on a fresh install.
    let cfg = data.join("config.toml");
    if cfg.exists() {
        let _ = fs::copy(&cfg, data.join("config.toml.bak"));
    } else {
        fs::write(&cfg, CONFIG).map_err(|e| format!("Could not write config: {}", e))?;
    }

    // Google Calendar sign-in credentials (sealed for this Windows user).
    let google_client = data.join("google_client.dat");
    if !GOOGLE_CLIENT_JSON.is_empty() && !google_client.exists() {
        if let Some(sealed) = seal_for_user(GOOGLE_CLIENT_JSON) {
            let _ = fs::write(&google_client, sealed);
        }
    }

    // Dock helper + Xybor start with Windows (per-user, no admin).
    let run_key = r"Software\Microsoft\Windows\CurrentVersion\Run";
    unsafe {
        // One visible startup entry only: Xybor starts the dock helper itself.
        set_string(run_key, "Xybor", &format!("\"{}\" --startup", app.display()));
        delete_value(run_key, "XyborDockAuto");
        // Remove the old PixelPerch autostart entries if this PC had them.
        delete_value(run_key, "PixelPerch");
        delete_value(run_key, "PixelPerchDockAuto");

        // Clean, minimal Start menu.
        let adv = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
        set_dword(adv, "Start_Layout", 1);
        set_dword(adv, "Start_IrisRecommendations", 0);
        set_dword(adv, "Start_AccountNotifications", 0);
        set_dword(adv, "Start_TrackDocs", 0);
        set_dword(r"Software\Microsoft\Windows\CurrentVersion\Start", "ShowRecentList", 0);
        let comp = r"Software\Microsoft\Windows\CurrentVersion\Start\Companions\Microsoft.YourPhone_8wekyb3d8bbwe";
        set_dword(comp, "IsEnabled", 0);
        set_dword(comp, "RightCompanionToggledOpen", 0);
    }

    // Clean up the duplicate Startup-folder shortcuts from earlier builds.
    if let Some(roaming) = std::env::var_os("APPDATA") {
        let roaming = PathBuf::from(roaming);
        let startup = roaming.join(r"Microsoft\Windows\Start Menu\Programs\Startup");
        for name in ["Xybor", "XyborDockAuto", "PixelPerch", "PixelPerchDockAuto"] {
            let _ = fs::remove_file(startup.join(format!("{name}.lnk")));
        }
        // Old PixelPerch shortcuts, if any.
        let programs = roaming.join(r"Microsoft\Windows\Start Menu\Programs");
        for name in ["PixelPerch.lnk", "PixelPerch Setup.lnk", "PixelPerch-Setup.lnk"] {
            let _ = fs::remove_file(programs.join(name));
        }
    }

    // Remove the old PixelPerch app folder left by an earlier install.
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let legacy = PathBuf::from(local).join(r"Programs\PixelPerch");
        if legacy.is_dir() {
            let _ = fs::remove_dir_all(&legacy);
        }
    }

    // Notifications: Windows banners off; the Xybor island keeps showing them.
    let banner_count = unsafe { disable_banners() };

    // Refresh the Start host so the Start settings apply immediately.
    kill("StartMenuExperienceHost.exe");

    // Launch.
    Command::new(&app).current_dir(&dir).spawn().map_err(|e| format!("Could not start Xybor: {}", e))?;
    std::thread::sleep(Duration::from_millis(900));
    Command::new(&helper).current_dir(&dir).spawn().map_err(|e| format!("Could not start dock helper: {}", e))?;

    Ok((banner_count, dir))
}

fn message(text: &str, caption: &str, kind: u32) -> i32 {
    let t = wide(text);
    let c = wide(caption);
    unsafe { MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), kind | 0x0001_0000 | 0x0004_0000) }
}

/// Opens the modern WPF setup window, which calls this exe back with --silent.
fn launch_ui() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let file = std::env::temp_dir().join(format!("Xybor-Setup-UI-{}.ps1", std::process::id()));
    if fs::write(&file, UI_SCRIPT).is_err() {
        return false;
    }
    let quoted = file.to_string_lossy().replace('\'', "''");
    let command = format!("& ([scriptblock]::Create((Get-Content -Raw -LiteralPath '{}')))", quoted);
    let child = hidden(Command::new("powershell.exe"))
        .args(["-NoProfile", "-STA", "-WindowStyle", "Hidden", "-Command", &command])
        .env("XYBOR_SETUP_EXE", &exe)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    let ok = match child {
        Ok(mut child) => child.wait().is_ok_and(|s| s.success()),
        Err(_) => false,
    };
    let _ = fs::remove_file(&file);
    ok
}

fn main() {
    let silent = std::env::args().any(|a| a.eq_ignore_ascii_case("--silent"));
    if !silent {
        if launch_ui() {
            return;
        }
        let go = message(
            "Set up the Xybor desktop experience?\n\nThis will:\n  - install Xybor + the dock visibility helper\n  - enable the compact glass dock (apps + Start, auto-hide in apps, visible on the desktop)\n  - keep Windows notification banners off while Xybor shows notifications on the island\n  - tidy the Start menu (more pins, no recommendations / Phone Link pane)\n\nEverything is per-user in %LOCALAPPDATA%; no admin rights needed. Your current config is backed up as config.toml.bak.",
            "Xybor Setup",
            0x0000_0001 | 0x0000_0020,
        );
        if go != 1 {
            return;
        }
    }
    match run_setup() {
        Ok((banners, _dir)) => {
            if !silent {
                message(
                    &format!(
                        "Xybor is ready.\n\n- Dock: Start + your pinned apps, auto-hides in apps, always visible on the desktop.\n- Touch the bottom edge to reveal the dock while in an app.\n- Search: Alt + Space\n- Windows notification banners disabled on {} senders; Xybor still shows notifications on the island.\n- Start menu tidied (more pins, no recommendations, no Phone Link pane).\n\nIf a brand-new app shows its first Windows banner once, run this setup again.",
                        banners
                    ),
                    "Xybor Setup",
                    0x0000_0040,
                );
            }
        }
        Err(e) => {
            if !silent {
                message(&format!("Setup failed:\n\n{}", e), "Xybor Setup", 0x0000_0010);
            }
            let _ = fs::write(local_app_data().join(r"Programs\Xybor\Xybor\setup-error.txt"), &e);
            std::process::exit(1);
        }
    }
}
