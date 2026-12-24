//! Settings' Passwords section: set up Windows Hello (IR face / fingerprint)
//! on PCs that have those sensors, or webcam Face ID on RGB-only PCs.

use crate::biometrics::{self, Hardware};
use crate::config::Rgba;
use crate::i18n::tr;
use crate::layout::RectF;
use crate::settings::widgets::{self, Pointer, faint};
use crate::ui::painter::{Painter, TextStyle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BioHit {
    SetupFace,
    SetupFingerprint,
    SetupWebcam,
    RemoveWebcam,
}

const LINE: f32 = 20.0;
const GAP: f32 = 12.0;
const WARN: Rgba = Rgba(0xFF, 0xB4, 0x4D, 0xFF);

fn text(p: &mut Painter, x: f32, y: f32, w: f32, s: &str, size: f32, color: Rgba, weight: u16) {
    p.text(
        s,
        RectF { x, y, w, h: LINE },
        &TextStyle { size, weight, color, ..TextStyle::default() },
    );
}

/// Total row height for the current hardware.
pub fn height() -> f32 {
    let hw: Hardware = biometrics::hardware();
    let mut h = 44.0;
    if hw.ir_camera {
        h += 62.0;
    }
    if hw.fingerprint {
        h += 62.0;
    }
    if hw.webcam_unlock() {
        h += 142.0;
    }
    h
}

pub fn draw(p: &mut Painter, ptr: &Pointer, r: RectF, hits: &mut Vec<(RectF, BioHit)>) {
    let hw = biometrics::hardware();
    let x0 = r.x + widgets::INSET;
    let w = (r.w - 2.0 * widgets::INSET).max(120.0);
    let mut y = r.y + 44.0;

    if hw.ir_camera {
        text(p, x0, y, w, tr("Windows Hello Face"), 13.5, faint(0xFF), 600);
        text(p, x0, y + 21.0, w - 120.0, tr("Uses your infrared camera through Windows sign-in."), 12.0, faint(0xAA), 400);
        let b = widgets::button(p, ptr, x0 + w - 112.0, y + 2.0, tr("Set up face"));
        hits.push((b, BioHit::SetupFace));
        y += 62.0;
    }

    if hw.fingerprint {
        text(p, x0, y, w, tr("Windows Hello Fingerprint"), 13.5, faint(0xFF), 600);
        text(p, x0, y + 21.0, w - 130.0, tr("Uses your fingerprint sensor through Windows sign-in."), 12.0, faint(0xAA), 400);
        let b = widgets::button(p, ptr, x0 + w - 132.0, y + 2.0, tr("Set up fingerprint"));
        hits.push((b, BioHit::SetupFingerprint));
        y += 62.0;
    }

    if hw.webcam_unlock() {
        let configured = crate::face::configured();
        let working = crate::face::enroll_working();
        text(p, x0, y, w, tr("Webcam Face Unlock"), 13.5, faint(0xFF), 600);
        text(
            p,
            x0,
            y + 21.0,
            w,
            tr("Security notice: a webcam is easier to fool than Face ID — a photo or video may work."),
            12.0,
            WARN,
            600,
        );
        text(p, x0, y + 41.0, w, tr("Your master PIN always remains available as a fallback."), 12.0, faint(0xAA), 400);
        let status_y = y + 64.0;
        let (status, colour): (String, Rgba) = if working {
            (tr("Look at the camera — hold still while Face ID is set up…").into(), Rgba(0x2B, 0xE4, 0xEA, 0xFF))
        } else if let Some(e) = crate::face::enroll_error() {
            (e, WARN)
        } else if configured {
            (tr("Face ID is set up and used first when unlocking Passwords.").into(), faint(0xBB))
        } else {
            (tr("Not set up yet. Face ID replaces the master PIN prompt on this PC.").into(), faint(0xAA))
        };
        text(p, x0, status_y, w, &status, 12.0, colour, 500);
        let by = y + 92.0;
        let mut bx = x0;
        if !working {
            let label = if configured { tr("Re-enroll Face ID") } else { tr("Set up Face ID") };
            let b = widgets::button(p, ptr, bx, by, label);
            hits.push((b, BioHit::SetupWebcam));
            bx = b.x + b.w + 10.0;
            if configured {
                let b = widgets::button(p, ptr, bx, by, tr("Remove Face ID"));
                hits.push((b, BioHit::RemoveWebcam));
            }
        }
    }
}
