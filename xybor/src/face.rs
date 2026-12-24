//! Local webcam face unlock: Windows camera capture, YuNet face detection,
//! SFace embeddings and simple blink liveness. Templates are DPAPI-sealed.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use windows::Graphics::Imaging::{BitmapBufferAccessMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Capture::{MediaCapture, MediaCaptureInitializationSettings, MediaCaptureMemoryPreference, StreamingCaptureMode};
use windows::Media::Capture::Frames::{MediaFrameReader, MediaFrameReaderStartStatus, MediaFrameSourceKind};
use windows::Media::MediaProperties::MediaEncodingSubtypes;
use windows::Win32::System::WinRT::IMemoryBufferByteAccess;
use windows::core::Interface;

pub struct Frame {
    pub w: usize,
    pub h: usize,
    /// BGRA rows.
    pub bgra: Vec<u8>,
}

struct Camera {
    capture: MediaCapture,
    reader: MediaFrameReader,
}

impl Camera {
    fn open() -> Result<Self, String> {
        let capture = MediaCapture::new().map_err(err)?;
        let settings = MediaCaptureInitializationSettings::new().map_err(err)?;
        settings.SetStreamingCaptureMode(StreamingCaptureMode::Video).map_err(err)?;
        settings.SetMemoryPreference(MediaCaptureMemoryPreference::Cpu).map_err(err)?;
        capture.InitializeWithSettingsAsync(&settings).map_err(err)?.join().map_err(err)?;
        let mut chosen = None;
        for pair in capture.FrameSources().map_err(err)? {
            let source = pair.Value().map_err(err)?;
            if let Ok(info) = source.Info()
                && info.SourceKind().ok() == Some(MediaFrameSourceKind::Color)
            {
                chosen = Some(source);
                break;
            }
        }
        let source = chosen.ok_or_else(|| "No colour camera source found".to_string())?;
        let subtype = MediaEncodingSubtypes::Bgra8().map_err(err)?;
        let reader = capture.CreateFrameReaderWithSubtypeAsync(&source, &subtype).map_err(err)?.join().map_err(err)?;
        let status = reader.StartAsync().map_err(err)?.join().map_err(err)?;
        if status != MediaFrameReaderStartStatus::Success {
            return Err(format!("Camera reader didn't start ({})", status.0));
        }
        std::thread::sleep(Duration::from_millis(140));
        Ok(Self { capture, reader })
    }

    fn frame(&self) -> Result<Frame, String> {
        let mut last_err = String::from("Camera produced no frame");
        for _ in 0..12 {
            let reference = match self.reader.TryAcquireLatestFrame() {
                Ok(r) => r,
                Err(e) => {
                    last_err = format!("Camera frame: {e}");
                    std::thread::sleep(Duration::from_millis(35));
                    continue;
                }
            };
            let result = (|| -> Result<Frame, String> {
                let video = reference.VideoMediaFrame().map_err(err)?;
                let src = video.SoftwareBitmap().map_err(err)?;
                let bmp = if src.BitmapPixelFormat().map_err(err)? == BitmapPixelFormat::Bgra8 {
                    src
                } else {
                    SoftwareBitmap::Convert(&src, BitmapPixelFormat::Bgra8).map_err(err)?
                };
                let w = bmp.PixelWidth().map_err(err)? as usize;
                let h = bmp.PixelHeight().map_err(err)? as usize;
                let buffer = bmp.LockBuffer(BitmapBufferAccessMode::Read).map_err(err)?;
                let desc = buffer.GetPlaneDescription(0).map_err(err)?;
                let buffer_ref = buffer.CreateReference().map_err(err)?;
                let access: IMemoryBufferByteAccess = buffer_ref.cast().map_err(err)?;
                let mut ptr: *mut u8 = std::ptr::null_mut();
                let mut cap = 0u32;
                unsafe { access.GetBuffer(&mut ptr, &mut cap).map_err(err)? };
                let stride = desc.Stride.max(0) as usize;
                let start = desc.StartIndex.max(0) as usize;
                let need = start + stride.saturating_mul(h);
                if ptr.is_null() || need > cap as usize || w == 0 || h == 0 {
                    return Err("Camera frame was empty".into());
                }
                let all = unsafe { std::slice::from_raw_parts(ptr as *const u8, need) };
                let mut bgra = Vec::with_capacity(w * h * 4);
                for y in 0..h {
                    let row = &all[start + y * stride..];
                    bgra.extend_from_slice(&row[..w * 4]);
                }
                Ok(Frame { w, h, bgra })
            })();
            let _ = reference.Close();
            match result {
                Ok(f) => return Ok(f),
                Err(e) => {
                    last_err = e;
                    std::thread::sleep(Duration::from_millis(35));
                }
            }
        }
        Err(last_err)
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        if let Ok(op) = self.reader.StopAsync() {
            let _ = op.join();
        }
        let _ = &self.capture;
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, Debug)]
struct Detection {
    score: f32,
    bbox: [f32; 4],
    kps: [[f32; 2]; 5],
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct FaceData {
    templates: Vec<Vec<f32>>,
}

struct Engine {
    yunet: Session,
    sface: Session,
}

static ENGINE: OnceLock<Result<Mutex<Engine>, String>> = OnceLock::new();
static ENROLL: Mutex<EnrollState> = Mutex::new(EnrollState::Idle);

pub enum EnrollState {
    Idle,
    Working,
    Done,
    Failed(String),
}

fn model_dir() -> PathBuf {
    crate::config::data_dir().join("models")
}

fn runtime_dll() -> PathBuf {
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
    let beside = exe_dir.join("onnxruntime.dll");
    if beside.is_file() {
        return beside;
    }
    let data = model_dir().join("onnxruntime.dll");
    if data.is_file() {
        return data;
    }
    beside
}

fn engine() -> Result<std::sync::MutexGuard<'static, Engine>, String> {
    ENGINE
        .get_or_init(|| {
            let dll = runtime_dll();
            if !dll.is_file() {
                return Err("Face model runtime is missing".into());
            }
            let env = Box::leak(Box::new(ort::init_from(dll).map_err(|e| err(e.to_string()))?.build().map_err(|e| err(e.to_string()))?));
            let dir = model_dir();
            let yunet = Session::builder(&env)
                .map_err(|e| err(e.to_string()))?
                .with_optimization_level(GraphOptimizationLevel::Level3)
                .map_err(|e| err(e.to_string()))?
                .with_intra_threads(std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 4))
                .map_err(|e| err(e.to_string()))?
                .commit_from_file(dir.join("yunet.onnx"))
                .map_err(|e| err(e.to_string()))?;
            let sface = Session::builder(&env)
                .map_err(|e| err(e.to_string()))?
                .with_optimization_level(GraphOptimizationLevel::Level3)
                .map_err(|e| err(e.to_string()))?
                .with_intra_threads(std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 4))
                .map_err(|e| err(e.to_string()))?
                .commit_from_file(dir.join("sface.onnx"))
                .map_err(|e| err(e.to_string()))?;
            Ok(Mutex::new(Engine { yunet, sface }))
        })
        .as_ref()
        .map_err(|e| e.clone())?
        .lock()
        .map_err(|_| "Face engine is busy".to_string())
}

// ---- YuNet detection -----------------------------------------------------------

fn resize_chw_bgr(frame: &Frame, dw: usize, dh: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; 3 * dw * dh];
    let plane = dw * dh;
    for y in 0..dh {
        let fy = ((y as f32 + 0.5) * frame.h as f32 / dh as f32) - 0.5;
        let y0 = fy.floor().max(0.0) as usize;
        let y1 = (y0 + 1).min(frame.h - 1);
        let wy = (fy - y0 as f32).clamp(0.0, 1.0);
        for x in 0..dw {
            let fx = ((x as f32 + 0.5) * frame.w as f32 / dw as f32) - 0.5;
            let x0 = fx.floor().max(0.0) as usize;
            let x1 = (x0 + 1).min(frame.w - 1);
            let wx = (fx - x0 as f32).clamp(0.0, 1.0);
            let p = |px: usize, py: usize, c: usize| frame.bgra[(py * frame.w + px) * 4 + c] as f32;
            let mix = |c: usize| {
                let a = p(x0, y0, c) * (1.0 - wx) + p(x1, y0, c) * wx;
                let b = p(x0, y1, c) * (1.0 - wx) + p(x1, y1, c) * wx;
                a * (1.0 - wy) + b * wy
            };
            // YuNet expects BGR planes, 0..255.
            out[y * dw + x] = mix(0);
            out[plane + y * dw + x] = mix(1);
            out[2 * plane + y * dw + x] = mix(2);
        }
    }
    out
}

fn iou(a: &Detection, b: &Detection) -> f32 {
    let ax1 = a.bbox[0];
    let ay1 = a.bbox[1];
    let ax2 = a.bbox[0] + a.bbox[2];
    let ay2 = a.bbox[1] + a.bbox[3];
    let bx1 = b.bbox[0];
    let by1 = b.bbox[1];
    let bx2 = b.bbox[0] + b.bbox[2];
    let by2 = b.bbox[1] + b.bbox[3];
    let iw = (ax2.min(bx2) - ax1.max(bx1)).max(0.0);
    let ih = (ay2.min(by2) - ay1.max(by1)).max(0.0);
    let inter = iw * ih;
    let union = a.bbox[2] * a.bbox[3] + b.bbox[2] * b.bbox[3] - inter;
    if union > 0.0 { inter / union } else { 0.0 }
}

fn decode_yunet(outputs: &ort::session::SessionOutputs<'_>, frame: &Frame, input: usize) -> Vec<Detection> {
    let mut found = Vec::new();
    for stride in [8usize, 16, 32] {
        let get = |name: &str| -> Option<Vec<f32>> {
            outputs.get(name).and_then(|v| v.try_extract_tensor::<f32>().ok()).map(|(_, d)| d.to_vec())
        };
        let (Some(cls), Some(obj), Some(bbox), Some(kps)) = (
            get(&format!("cls_{stride}")),
            get(&format!("obj_{stride}")),
            get(&format!("bbox_{stride}")),
            get(&format!("kps_{stride}")),
        ) else {
            continue;
        };
        let cols = input / stride;
        let rows = input / stride;
        for idx in 0..cols * rows {
            if idx * 4 + 3 >= bbox.len() || idx >= cls.len() || idx >= obj.len() || idx * 10 + 9 >= kps.len() {
                break;
            }
            let c = cls[idx].clamp(0.0, 1.0);
            let o = obj[idx].clamp(0.0, 1.0);
            let score = (c * o).sqrt();
            if score < 0.6 {
                continue;
            }
            let col = (idx % cols) as f32;
            let row = (idx / cols) as f32;
            let s = stride as f32;
            let cx = (col + bbox[idx * 4]) * s;
            let cy = (row + bbox[idx * 4 + 1]) * s;
            let w = bbox[idx * 4 + 2].exp() * s;
            let h = bbox[idx * 4 + 3].exp() * s;
            let sx = frame.w as f32 / input as f32;
            let sy = frame.h as f32 / input as f32;
            let mut det = Detection {
                score,
                bbox: [(cx - w / 2.0) * sx, (cy - h / 2.0) * sy, w * sx, h * sy],
                kps: [[0.0; 2]; 5],
            };
            for n in 0..5 {
                det.kps[n] = [
                    (kps[idx * 10 + 2 * n] + col) * s * sx,
                    (kps[idx * 10 + 2 * n + 1] + row) * s * sy,
                ];
            }
            if det.bbox[2] > 24.0 && det.bbox[3] > 24.0 {
                found.push(det);
            }
        }
    }
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Detection> = Vec::new();
    for d in found {
        if kept.iter().all(|k| iou(k, &d) < 0.3) {
            kept.push(d);
        }
        if kept.len() >= 5 {
            break;
        }
    }
    kept
}

// ---- SFace alignment and embedding ---------------------------------------------

const REF: [[f32; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];

fn align_rgb(frame: &Frame, kps: &[[f32; 2]; 5]) -> Vec<f32> {
    // Similarity transform (scale, rotation, translation) mapping image -> template.
    let mut sm = [0.0f64; 2];
    let mut dm = [0.0f64; 2];
    for i in 0..5 {
        sm[0] += kps[i][0] as f64;
        sm[1] += kps[i][1] as f64;
        dm[0] += REF[i][0] as f64;
        dm[1] += REF[i][1] as f64;
    }
    sm[0] /= 5.0;
    sm[1] /= 5.0;
    dm[0] /= 5.0;
    dm[1] /= 5.0;
    let mut num_r = 0.0f64;
    let mut num_i = 0.0f64;
    let mut den = 0.0f64;
    for i in 0..5 {
        let sx = kps[i][0] as f64 - sm[0];
        let sy = kps[i][1] as f64 - sm[1];
        let dx = REF[i][0] as f64 - dm[0];
        let dy = REF[i][1] as f64 - dm[1];
        num_r += dx * sx + dy * sy;
        num_i += dy * sx - dx * sy;
        den += sx * sx + sy * sy;
    }
    if den < 1e-6 {
        return vec![0.0; 3 * 112 * 112];
    }
    let ar = num_r / den;
    let ai = num_i / den;
    let br = dm[0] - (ar * sm[0] - ai * sm[1]);
    let bi = dm[1] - (ar * sm[1] + ai * sm[0]);
    let a2 = ar * ar + ai * ai;
    if a2 < 1e-9 {
        return vec![0.0; 3 * 112 * 112];
    }
    let mut out = vec![0.0f32; 3 * 112 * 112];
    let plane = 112 * 112;
    for y in 0..112usize {
        for x in 0..112usize {
            // Inverse similarity: template pixel -> camera pixel.
            let dr = x as f64 - br;
            let di = y as f64 - bi;
            let sx = (ar * dr + ai * di) / a2 - 0.5;
            let sy = (ar * di - ai * dr) / a2 - 0.5;
            let x0 = sx.floor() as i32;
            let y0 = sy.floor() as i32;
            let wx = (sx - x0 as f64) as f32;
            let wy = (sy - y0 as f64) as f32;
            let mut rgb = [0.0f32; 3];
            for (dx, dy, w) in [(0, 0, (1.0 - wx) * (1.0 - wy)), (1, 0, wx * (1.0 - wy)), (0, 1, (1.0 - wx) * wy), (1, 1, wx * wy)] {
                let px = (x0 + dx).clamp(0, frame.w as i32 - 1) as usize;
                let py = (y0 + dy).clamp(0, frame.h as i32 - 1) as usize;
                let p = &frame.bgra[(py * frame.w + px) * 4..];
                rgb[0] += p[2] as f32 * w;
                rgb[1] += p[1] as f32 * w;
                rgb[2] += p[0] as f32 * w;
            }
            out[y * 112 + x] = rgb[0];
            out[plane + y * 112 + x] = rgb[1];
            out[2 * plane + y * 112 + x] = rgb[2];
        }
    }
    out
}

fn eye_openness(aligned: &[f32]) -> f32 {
    // Contrast in small patches around the two eye centres of the aligned face.
    let plane = 112 * 112;
    let gray = |x: usize, y: usize| -> f32 {
        let i = y * 112 + x;
        (aligned[i] + aligned[plane + i] + aligned[2 * plane + i]) / 3.0
    };
    let mut vals = Vec::new();
    for (cx, cy) in [(38usize, 51usize), (73usize, 51usize)] {
        for y in cy.saturating_sub(5)..(cy + 5).min(112) {
            for x in cx.saturating_sub(10)..(cx + 10).min(112) {
                vals.push(gray(x, y));
            }
        }
    }
    if vals.is_empty() {
        return 0.0;
    }
    let mean = vals.iter().sum::<f32>() / vals.len() as f32;
    (vals.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / vals.len() as f32).sqrt()
}

struct FaceSample {
    embedding: Vec<f32>,
    eye_open: f32,
}

/// Loads the ONNX Runtime sessions ahead of the first unlock.
pub fn warm() {
    if configured() {
        crate::net::spawn("face-warm", || {
            drop(engine());
        });
    }
}

fn analyze_engine(engine: &mut Engine, frame: &Frame, want_embedding: bool) -> Option<FaceSample> {
    let input = 640usize;
    let data = resize_chw_bgr(frame, input, input);
    let tensor = Tensor::from_array(([1usize, 3, input, input], data)).ok()?;
    let y = engine.yunet.run(ort::inputs!["input" => tensor]).ok()?;
    let dets = decode_yunet(&y, frame, input);
    let det = dets.first()?;
    let aligned = align_rgb(frame, &det.kps);
    let eye_open = eye_openness(&aligned);
    if !want_embedding {
        return Some(FaceSample { embedding: Vec::new(), eye_open });
    }
    let tensor = Tensor::from_array(([1usize, 3, 112usize, 112usize], aligned)).ok()?;
    let out = engine.sface.run(ort::inputs!["data" => tensor]).ok()?;
    let emb = out.get("fc1")?.try_extract_tensor::<f32>().ok()?.1.to_vec();
    if emb.len() != 128 {
        return None;
    }
    let norm = emb.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm < 1e-6 {
        return None;
    }
    Some(FaceSample { embedding: emb.into_iter().map(|v| v / norm).collect(), eye_open })
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let mut d = 0.0;
    for (x, y) in a.iter().zip(b.iter()) {
        d += x * y;
    }
    d
}

fn data_path() -> PathBuf {
    crate::config::data_dir().join("face.dat")
}

fn load_data() -> Option<FaceData> {
    let raw = std::fs::read_to_string(data_path()).ok()?;
    let plain = crate::clipboard::secret::unseal(raw.trim())?;
    serde_json::from_str::<FaceData>(&plain).ok()
}

fn save_data(data: &FaceData) -> bool {
    let Ok(json) = serde_json::to_string(data) else { return false };
    let Some(sealed) = crate::clipboard::secret::seal(&json) else { return false };
    std::fs::write(data_path(), sealed).is_ok()
}

pub fn configured() -> bool {
    load_data().is_some_and(|d| !d.templates.is_empty())
}

pub fn remove() {
    let _ = std::fs::remove_file(data_path());
    if let Ok(mut st) = ENROLL.lock() {
        *st = EnrollState::Idle;
    }
}

fn capture_templates() -> Result<Vec<Vec<f32>>, String> {
    let camera = Camera::open()?;
    let mut engine = engine()?;
    let mut templates: Vec<Vec<f32>> = Vec::new();
    for i in 0..20 {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(24));
        }
        let Ok(frame) = camera.frame() else { continue };
        let embed = templates.len() < 4 && i % 2 == 0;
        if let Some(s) = analyze_engine(&mut engine, &frame, embed)
            && embed
            && !s.embedding.is_empty()
        {
            templates.push(s.embedding);
            if templates.len() == 4 && i >= 8 {
                break;
            }
        }
    }
    Ok(templates)
}

/// Captures a few templates from the camera. State is visible to Settings.
pub fn enroll_start() {
    if let Ok(mut st) = ENROLL.lock() {
        if matches!(*st, EnrollState::Working) {
            return;
        }
        *st = EnrollState::Working;
    }
    crate::net::spawn("face-enroll", || {
        let result = (|| -> Result<FaceData, String> {
            let templates = capture_templates()?;
            if templates.len() < 2 {
                return Err("No face detected — look at the camera in good light".into());
            }
            let data = FaceData { templates };
            if !save_data(&data) {
                return Err("Couldn't save Face ID".into());
            }
            Ok(data)
        })();
        if let Ok(mut st) = ENROLL.lock() {
            *st = match result {
                Ok(_) => EnrollState::Done,
                Err(e) => EnrollState::Failed(e),
            };
        }
    });
}

pub fn enroll_working() -> bool {
    matches!(ENROLL.lock().map(|s| matches!(*s, EnrollState::Working)), Ok(true))
}

pub fn enroll_error() -> Option<String> {
    let guard = ENROLL.lock().ok()?;
    match &*guard {
        EnrollState::Failed(e) => Some(e.clone()),
        _ => None,
    }
}

pub fn enroll_take_message() -> Option<Result<(), String>> {
    let mut st = ENROLL.lock().ok()?;
    match &*st {
        EnrollState::Done => {
            *st = EnrollState::Idle;
            Some(Ok(()))
        }
        EnrollState::Failed(e) => {
            let msg = e.clone();
            *st = EnrollState::Idle;
            Some(Err(msg))
        }
        _ => None,
    }
}

/// Diagnostics for the local webcam face pipeline.
pub fn selftest() -> String {
    let mut out = String::new();
    out.push_str(&format!("dll={} exists={} models={} {}\n", runtime_dll().display(), runtime_dll().is_file(), model_dir().join("yunet.onnx").is_file(), model_dir().join("sface.onnx").is_file()));
    let camera = match Camera::open() {
        Ok(c) => c,
        Err(e) => {
            out.push_str(&format!("camera error: {e}\n"));
            return out;
        }
    };
    out.push_str("camera open ok\n");
    let mut engine = match engine() {
        Ok(e) => e,
        Err(e) => {
            out.push_str(&format!("engine error: {e}\n"));
            return out;
        }
    };
    out.push_str("engine ok\n");
    for i in 0..5 {
        match camera.frame() {
            Ok(frame) => match analyze_engine(&mut engine, &frame, true) {
                Some(s) => {
                    out.push_str(&format!("frame {i}: {}x{} face=yes eye={:.2}\n", frame.w, frame.h, s.eye_open));
                    return out;
                }
                None => out.push_str(&format!("frame {i}: {}x{} face=no\n", frame.w, frame.h)),
            },
            Err(e) => out.push_str(&format!("frame {i}: error {e}\n")),
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    out
}

fn blink_in(eyes: &[f32]) -> bool {
    if eyes.len() < 6 {
        return false;
    }
    let mut sorted = eyes.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let median = sorted[sorted.len() / 2];
    let lowest = sorted[0];
    median - lowest > 0.55 && lowest < median * 0.86
}

/// Looks at the camera, asks for a blink and compares against enrolled templates.
pub fn verify() -> bool {
    let Some(data) = load_data() else { return false };
    let Ok(camera) = Camera::open() else { return false };
    let Ok(mut engine) = engine() else { return false };
    let mut best = -1.0f32;
    let mut eyes = Vec::new();
    let mut valid = 0usize;
    for i in 0..30 {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(24));
        }
        let Ok(frame) = camera.frame() else { continue };
        let embed = i % 3 == 0;
        let Some(s) = analyze_engine(&mut engine, &frame, embed) else { continue };
        valid += 1;
        eyes.push(s.eye_open);
        if embed && !s.embedding.is_empty() {
            for t in &data.templates {
                if t.len() == s.embedding.len() {
                    best = best.max(cosine(&s.embedding, t));
                }
            }
        }
        if valid >= 10 && best >= 0.42 && blink_in(&eyes) {
            return true;
        }
    }
    valid >= 6 && best >= 0.42 && blink_in(&eyes)
}
