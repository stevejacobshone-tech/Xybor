# Xybor

Xybor is a **rebranded, extended fork of [PixelPerch](https://github.com/Rover1218/PixelPerch)** 1.4.0 by Rover1218 (MIT). It keeps PixelPerch's Dynamic-Island-style notch and glass dock for Windows 11, with a new **Xybor** name, a **Panchang** wordmark/logo, and additional features built on top.

> Credit where it is due: the underlying app is PixelPerch, Copyright (c) 2026 Rover1218, MIT licensed. Its notice ships with every copy (`licenses/PixelPerch-LICENSE.txt`, installed as `Licenses\MIT-Notice.txt`).

## Download / install

**`dist\Xybor-Setup.exe`** - one file, per-user (HKCU + `%LOCALAPPDATA%`), no admin required.
Published release: [Xybor-Setup.exe](https://github.com/stevejacobshone-tech/Xybor/releases/latest/download/Xybor-Setup.exe).

| What the setup does | Details |
|---|---|
| Installs Xybor | `%LOCALAPPDATA%\Programs\Xybor\Xybor\xybor.exe` (the rebranded build) + `xybor_dock_auto.exe`. |
| Notice | Writes `Licenses\MIT-Notice.txt` beside the app. |
| Tuned config | Backs up an existing `config.toml` to `config.toml.bak`, then writes the Xybor config (island dock, notifications, Alt+Space search). Existing `[home]` overrides are kept in the backup. |
| Glass dock | 44 DIP island dock, Start + pinned/running apps, zoom, auto-hide in apps, visible on the desktop. |
| Notifications | Windows banners off per existing sender; Xybor's island shows notifications (`without_banners = true`). |
| Start menu | More pins, no recommendations/account nudges/Recent/Phone Link pane. |
| Autostart | `Xybor` and `XyborDockAuto` in the current user's `Run` key; removes old `PixelPerch` entries. |
| Starts everything | Launches `xybor.exe` and `xybor_dock_auto.exe`. |

`--silent` runs it with no dialogs. Re-running repairs/reapplies the setup.

## What Xybor adds on top of PixelPerch

### Home tab
- **Home tab**
  - **Analog clock** with hands and hour marks; no digital time. Under it the weekday and month names are shown larger and bolder.
  - **Dashboard music player** - just the vinyl turntable graphic (dark record, grooves, tonearm) with the song's **cover art spread across the entire record disc** and the **record spinning gently while playing** (~6 s per turn); the **tonearm sits on the record while playing and parks to the right side when not**, plus **previous / play-pause / next** controls. No song title/artist text and no progress bar; it follows whatever Windows media session reports.
  - **Quick launch: four icon-only app tiles** (no app names), using each app's real Windows icon:
    1. **Arke** if installed/pinned, else **File Explorer**
    2. **Chrome**
    3. **Spotify** or another installed music app
    4. The installed **AI app, ChatGPT/GPT first**, else **Settings** when no AI app is installed.
- **Separate Music tab = search & play after connecting only**
  - No now-playing player there anymore. It is a Spotify search screen: connect your own Spotify account (OAuth PKCE, loopback redirect `http://127.0.0.1:51973/callback`), then search songs and click a result to play it on your open Spotify player.
  - Enter your Spotify Developer app **Client ID** in `config.toml` under `[music] spotify_client_id` (the setup writes this key empty).
  - Playback needs **Spotify Premium** and an open Spotify player (desktop app or phone).
  - **Apple Music** direct search/playback still needs an Apple Developer MusicKit key; until then the dashboard player follows the Apple Music desktop app via Windows media controls.
- **Removed AI tab** (and its Settings page).

Optional: override the four Home quick-launch apps in `config.toml`:

```toml
[home]
links = [
    { name = "File Explorer", target = "C:\\Windows\\explorer.exe" },
    { name = "Chrome", target = "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe" },
    { name = "Spotify", target = "spotify:" },
    { name = "ChatGPT", target = "shell:AppsFolder\\OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0!App" },
]
```

### Streaming video mini-player (`Xybor Passwords & Island` browser extension)
- Open any HTML5 video on **YouTube, Netflix, Disney+, Prime Video, Twitch, Hulu, Vimeo, or any other streaming site**. Starting playback quietly arms the island without interrupting your video.
- When you **switch to another tab or window while the video is playing**, the video **flows out of the Xybor Island** into a clean, borderless rounded floating panel (Chrome/Edge/Brave use Document Picture-in-Picture; Firefox falls back to native Picture-in-Picture where available).
- The panel is minimal: video fills the island surface, with a small translucent **⠿ drag handle** at top-center, **✕ close** at top-right, **◢ resize grip** at the corner, and compact hover controls for play/pause, muted and seek. Close restores the video to its page and waits until you leave the streaming tab again.
- Returning to the streaming tab/window automatically puts the video back and hides the panel.
- If automatic activation is blocked on a site, use the **Open Xybor Island** pill or the extension toolbar icon.
- Load `%LOCALAPPDATA%\Xybor\Extension\chromium` (or `...\firefox`) as an unpacked extension. After updating, press **Reload** on the extension card in `chrome://extensions` and refresh the streaming tab.

### Alarms & custom notifications
Add entries in `config.toml` (or let the assistant add them later):

```toml
[alerts]
enabled = true
snooze_minutes = 5
alarms = [
    { label = "Wake up", at = "07:30", ring = true },             # every day, looping chime + Stop/Snooze
    { label = "Meeting in 10", at = "2026-12-24 09:50", ring = false }, # one-shot notification + single chime
]
```

- `ring = true`: alarm rings with the built-in chime loop and a popup with **Stop** and **Snooze**.
- `ring = false`: one-shot custom notification (single chime + popup, auto-dismisses).
- Changes in `config.toml` reload automatically.

### Timers
- When the Timer in the Widgets tab runs out, Xybor loops a built-in chime and shows a popup with **Stop** and **Snooze** (5 minutes).
- The chime is generated locally as `data\chime.wav` and played with Windows' `PlaySound`; no extra process or memory.

### Removed from PixelPerch
- **AI tab removed**, along with its AI settings page. The Home quick launcher now uses that slot for your installed AI app (see above).
- No upstream GitHub update checks/installer offers, no "Support/Project page/YouTube" buttons in the About card. The About card shows the version and the upstream PixelPerch/MIT credit instead.

## Planned next phases (from the product brief)
- Calendar: Google OAuth sign-in + meeting links on the island with one-click Join (secret-ICS calendar support is already in the base).
- Password vault: Xybor PIN/password encrypted vault, sync via Cloudflare Workers + D1, autofill extensions for Chrome, Edge, Firefox/Brave.
- Music: Apple Music direct search/play via MusicKit (Spotify search/play is in; Apple Music still needs your Apple Developer MusicKit key).
- Sync encrypted settings/config/passwords across devices.

## Storage & uninstall

- Installed app: `%LOCALAPPDATA%\Programs\Xybor\Xybor`
- Config/data: `...\Xybor\data\config.toml`, `data\...`
- Auto-start: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` -> `Xybor`, `XyborDockAuto`

To uninstall: quit `xybor.exe` and `xybor_dock_auto.exe`, delete the `Xybor` folder, remove the two Run values, and optionally restore Start/notification settings in Windows Settings.

## Building

```powershell
# in xybor/ (the fork source)
cargo build --release

# from the project root
copy xybor\target\release\xybor.exe setup\assets\xybor.exe
rustc -O -C strip=symbols -C panic=abort -o tools\xybor_dock_auto.exe tools\xybor_dock_auto.rs
copy tools\xybor_dock_auto.exe setup\assets\xybor_dock_auto.exe
# optional: icon + version resource for the installer
windres setup\setup.rc -O coff -o setup\assets\setup.res.o
# optional: embed your own Google Desktop OAuth client for the installer to seal;
# leave unset for a clean source build
$env:XYBOR_GOOGLE_CLIENT_JSON='{"client_id":"...","client_secret":"..."}'
rustc -O -C strip=symbols -C panic=abort -C link-arg=setup\assets\setup.res.o -o dist\Xybor-Setup.exe setup\main.rs
```

- `xybor/` - Xybor source based on PixelPerch 1.4.0 (MIT).
- `setup/main.rs` - single-file builder/installer embedding `setup/assets/xybor.exe` and `xybor_dock_auto.exe`.
- `tools/xybor_dock_auto.rs` - tiny helper toggling the dock between desktop-visible and app-hidden.
- `xybor-branding/` - local Panchang wordmark/icon generator (`make_logo.ps1`, not tracked).

Note: upstream PixelPerch targets MSVC; this local build uses the installed GNU Rust toolchain (`/DEPENDENTLOADFLAG` is limited to MSVC in `xybor/build.rs`).
