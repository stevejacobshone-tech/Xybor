//! Built-in alarm chime: a generated WAV loop played through PlaySound until
//! stopped. No files to download and no extra process or memory.

use std::fs;
use std::path::PathBuf;

use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_FLAGS, SND_LOOP, SND_NODEFAULT};

fn data_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default().join("data")
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A short two-note bell hush repeated every two seconds.
fn chime_wav() -> Vec<u8> {
    let rate = 44_100u32;
    let seconds = 2.0f32;
    let samples = (rate as f32 * seconds) as usize;
    let mut pcm = Vec::with_capacity(samples * 2);
    // (start seconds, length seconds, frequency Hz)
    let notes: [(f32, f32, f32); 4] = [
        (0.00, 0.55, 987.77),  // B5
        (0.20, 0.62, 1318.51), // E6
        (0.95, 0.55, 987.77),
        (1.15, 0.62, 1318.51),
    ];
    for i in 0..samples {
        let t = i as f32 / rate as f32;
        let mut v = 0.0f32;
        for (start, len, freq) in notes {
            if t >= start && t < start + len {
                let lt = t - start;
                let env = (1.0 - lt / len).max(0.0).powf(1.8) * (lt * 120.0).min(1.0);
                let tone = (std::f32::consts::TAU * freq * lt).sin() + 0.22 * (std::f32::consts::TAU * freq * 2.0 * lt).sin();
                v += env * tone * 0.28;
            }
        }
        let s = (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        pcm.extend_from_slice(&s.to_le_bytes());
    }
    let data_len = pcm.len() as u32;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(&pcm);
    wav
}

fn ensure_chime() -> Option<PathBuf> {
    let dir = data_dir();
    let path = dir.join("chime.wav");
    if !path.is_file() {
        let _ = fs::create_dir_all(&dir);
        let _ = fs::write(&path, chime_wav());
    }
    path.is_file().then_some(path)
}

/// Starts (or restarts) the chime loop.
pub fn ring() {
    let Some(path) = ensure_chime() else { return };
    let w = wide(&path.to_string_lossy());
    unsafe {
        let _ = PlaySoundW(PCWSTR(w.as_ptr()), None, SND_FILENAME | SND_ASYNC | SND_LOOP | SND_NODEFAULT);
    }
}

/// Plays the chime once (custom notifications).
pub fn chime_once() {
    let Some(path) = ensure_chime() else { return };
    let w = wide(&path.to_string_lossy());
    unsafe {
        let _ = PlaySoundW(PCWSTR(w.as_ptr()), None, SND_FILENAME | SND_ASYNC | SND_NODEFAULT);
    }
}

/// Stops the chime loop at once.
pub fn stop() {
    unsafe {
        let _ = PlaySoundW(PCWSTR::null(), None, SND_FLAGS(0));
    }
}
