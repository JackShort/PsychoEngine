//! What the desktop knows about its own devices: key names and whether the
//! system can drive rumble. The input rules are the player's, in
//! `render::input`, which the web player uses too.
pub use render::input::{Pad, RumbleBatch, round3};
use serde_json::{Value, json};

/// Platform force-feedback capability and diagnostics reported in `inspect`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RumbleCapability {
    pub platform: &'static str,
    pub backend: &'static str,
    pub driver_supported: bool,
    pub game_controller_present: bool,
    pub core_haptics_present: bool,
    pub reason: Option<&'static str>,
}
impl RumbleCapability {
    pub fn detect() -> Self {
        #[cfg(target_os = "macos")]
        {
            let game_controller_present = objc2::runtime::AnyClass::get("GCController").is_some()
                || std::path::Path::new("/System/Library/Frameworks/GameController.framework").exists();
            let core_haptics_present = objc2::runtime::AnyClass::get("CHHapticEngine").is_some()
                || std::path::Path::new("/System/Library/Frameworks/CoreHaptics.framework").exists();
            Self {
                platform: "macos",
                backend: "gilrs-iokit",
                driver_supported: false,
                game_controller_present,
                core_haptics_present,
                reason: Some(
                    "gilrs on macOS does not expose GameController/CoreHaptics force feedback; hardware cues count as unsupported",
                ),
            }
        }
        #[cfg(target_os = "windows")]
        {
            Self {
                platform: "windows",
                backend: "gilrs-xinput",
                driver_supported: true,
                game_controller_present: false,
                core_haptics_present: false,
                reason: None,
            }
        }
        #[cfg(target_os = "linux")]
        {
            Self {
                platform: "linux",
                backend: "gilrs-evdev",
                driver_supported: true,
                game_controller_present: false,
                core_haptics_present: false,
                reason: None,
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            Self {
                platform: std::env::consts::OS,
                backend: "none",
                driver_supported: false,
                game_controller_present: false,
                core_haptics_present: false,
                reason: Some("force feedback is unavailable on this platform"),
            }
        }
    }
    pub fn to_json(&self) -> Value {
        json!({
            "platform": self.platform,
            "backend": self.backend,
            "driverSupported": self.driver_supported,
            "gameControllerPresent": self.game_controller_present,
            "coreHapticsPresent": self.core_haptics_present,
            "reason": self.reason,
        })
    }
}

/// The page's `KeyboardEvent.code` for a physical key. The names match the
/// variants winit already uses, apart from the platform key.
pub fn code(key: winit::keyboard::PhysicalKey) -> Option<String> {
    let winit::keyboard::PhysicalKey::Code(code) = key else {
        return None;
    };
    let name = format!("{code:?}");
    Some(match name.as_str() {
        "SuperLeft" => "MetaLeft".into(),
        "SuperRight" => "MetaRight".into(),
        _ => name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_positions_match_the_browser() {
        use winit::keyboard::KeyCode::*;
        for (physical, expected) in [
            (ShiftLeft, "ShiftLeft"), (ShiftRight, "ShiftRight"),
            (ControlLeft, "ControlLeft"), (ControlRight, "ControlRight"),
            (AltLeft, "AltLeft"), (AltRight, "AltRight"),
            (SuperLeft, "MetaLeft"), (SuperRight, "MetaRight"),
        ] {
            assert_eq!(code(physical.into()).as_deref(), Some(expected));
        }
    }

    #[test]
    fn capability_reports_the_platform_and_backend() {
        let cap = RumbleCapability::detect();
        assert!(!cap.platform.is_empty());
        assert!(!cap.backend.is_empty());
        #[cfg(target_os = "macos")]
        {
            assert_eq!(cap.platform, "macos");
            assert!(!cap.driver_supported);
            assert!(cap.reason.is_some());
        }
    }
}
