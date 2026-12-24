//! Biometric capabilities (camera, IR/Windows Hello face, fingerprint),
//! Windows Hello verification and setup links.

use std::sync::OnceLock;

use windows::Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_PRESENT, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW, SP_DEVINFO_DATA, SPDRP_DEVICEDESC,
    SPDRP_FRIENDLYNAME,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, HSTRING, PCWSTR, w};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hardware {
    /// Regular colour webcam (RGB).
    pub rgb_camera: bool,
    /// Infrared / Windows Hello face camera.
    pub ir_camera: bool,
    /// Fingerprint reader.
    pub fingerprint: bool,
}

impl Hardware {
    pub fn has_options(&self) -> bool {
        self.ir_camera || self.fingerprint || (self.rgb_camera && !self.ir_camera)
    }
    /// Webcam Face Unlock is offered only when there is no IR sensor.
    pub fn webcam_unlock(&self) -> bool {
        self.rgb_camera && !self.ir_camera
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Hello,
    Webcam,
}

const CAMERA_GUID: GUID = GUID { data1: 0xca3e7ab9, data2: 0xb4c3, data3: 0x4ae6, data4: [0x82, 0x51, 0x57, 0x9e, 0xf9, 0x33, 0x89, 0x0f] };
const BIOMETRIC_GUID: GUID = GUID { data1: 0x53d29ef7, data2: 0x377c, data3: 0x4d14, data4: [0x86, 0x4b, 0xeb, 0x3a, 0x85, 0x76, 0x93, 0x59] };
const IMAGE_GUID: GUID = GUID { data1: 0x6bdd1fc6, data2: 0x810f, data3: 0x11d0, data4: [0xbe, 0xc7, 0x08, 0x00, 0x2b, 0xe2, 0x09, 0x2f] };

fn class_names(guid: GUID) -> Vec<String> {
    let mut names = Vec::new();
    unsafe {
        let Ok(set) = SetupDiGetClassDevsW(Some(&guid), PCWSTR::null(), None, DIGCF_PRESENT) else { return names };
        let mut index = 0u32;
        loop {
            let mut data = SP_DEVINFO_DATA { cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
            if SetupDiEnumDeviceInfo(set, index, &mut data).is_err() {
                break;
            }
            index += 1;
            let mut name = String::new();
            for prop in [SPDRP_FRIENDLYNAME, SPDRP_DEVICEDESC] {
                let mut buf = [0u8; 1024];
                if SetupDiGetDeviceRegistryPropertyW(set, &data, prop, None, Some(&mut buf), None).is_ok() {
                    let wide: Vec<u16> = buf.chunks_exact(2).map(|c| u16::from_ne_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
                    if !wide.is_empty() {
                        name = String::from_utf16_lossy(&wide);
                        break;
                    }
                }
            }
            if !name.is_empty() {
                names.push(name);
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    names
}

fn ir_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("infrared") || n.contains("ir camera") || n.contains("ir webcam") || n.contains("windows hello") || n.contains("hello face") || n.contains("face camera")
        || n.contains("realsense")
}
fn fp_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("fingerprint") || n.contains("finger print") || n.contains("touch id") || n.contains("touch sensor")
}
fn face_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("face") || n.contains("hello") || n.contains("infrared") || n.contains("ir camera")
}

fn detect() -> Hardware {
    let mut hw = Hardware::default();
    for n in class_names(CAMERA_GUID) {
        if ir_name(&n) {
            hw.ir_camera = true;
        } else {
            hw.rgb_camera = true;
        }
    }
    for n in class_names(IMAGE_GUID) {
        if ir_name(&n) {
            hw.ir_camera = true;
        } else if fp_name(&n) {
            hw.fingerprint = true;
        }
    }
    for n in class_names(BIOMETRIC_GUID) {
        if fp_name(&n) {
            hw.fingerprint = true;
        } else if face_name(&n) {
            hw.ir_camera = true;
        }
    }
    hw
}

pub fn hardware() -> Hardware {
    static HW: OnceLock<Hardware> = OnceLock::new();
    *HW.get_or_init(detect)
}

/// The preferred biometric method for unlocking Passwords (None: use master PIN).
pub fn default_method() -> Option<Method> {
    let hw = hardware();
    if hw.ir_camera || hw.fingerprint {
        Some(Method::Hello)
    } else if hw.webcam_unlock() && crate::face::configured() {
        Some(Method::Webcam)
    } else {
        None
    }
}

pub fn hello_verify() -> bool {
    let message = HSTRING::from("Unlock Xybor Passwords");
    UserConsentVerifier::RequestVerificationAsync(&message)
        .and_then(|op| op.join())
        .map(|r| r == UserConsentVerificationResult::Verified)
        .unwrap_or(false)
}

pub fn start_verify(method: Method, id: u64, tx: crate::events::EventSender) {
    crate::net::spawn("biometric-verify", move || {
        let ok = match method {
            Method::Hello => hello_verify(),
            Method::Webcam => crate::face::verify(),
        };
        tx.send(crate::events::AppEvent::BiometricResult { id, ok });
    });
}

pub fn start_tab_verify(method: Method, tx: crate::events::EventSender) {
    crate::net::spawn("biometric-tab", move || {
        let ok = match method {
            Method::Hello => hello_verify(),
            Method::Webcam => crate::face::verify(),
        };
        tx.send(crate::events::AppEvent::BiometricTab { ok });
    });
}

pub fn open_uri(uri: &str) {
    let text = HSTRING::from(uri);
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), &text, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

