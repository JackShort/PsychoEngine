//! Window preferences are a property of the host. The game sees the observed
//! mode and a pending flag, never an optimistic value from a saved setting.
use crate::{platform::Mods, storage::Store, window_mode::WindowMode};
use serde_json::{Value, json};
use std::sync::Arc;
use winit::window::Window;

const KEY: &str = "game.renderer.windowMode";

pub struct Display {
    controller: WindowMode,
    store: Option<Store>,
    settled: &'static str,
    /// The mode the author asked for, until it is reached. It is not the player's choice, so it is not kept.
    authored: Option<String>,
    error: Option<String>,
}

/// The command line comes first, then the player's choice, then the author's.
fn initial<'a>(flag: Option<&'a str>, saved: Option<&'a str>, authored: Option<&'a str>, supported: &[&str]) -> &'a str {
    let can = |mode: &&str| supported.contains(mode);
    // Where only one kind of full screen exists, the author's wish means that one.
    let authored = authored.map(|mode| if can(&mode) { mode } else { "borderless" }).filter(can);
    flag.or(saved.filter(can)).or(authored).unwrap_or("windowed")
}

impl Display {
    pub fn new(window: Arc<Window>, store: &Store, flag: Option<&str>, authored: Option<&str>, remember: bool) -> Self {
        let controller = WindowMode::new(window);
        let saved = if remember { store.get(KEY) } else { None };
        let wanted = initial(flag, saved.as_deref(), authored.filter(|_| remember), controller.modes());
        let mut this = Self {
            settled: controller.mode(),
            authored: (flag.is_none() && saved.is_none()).then(|| wanted.to_string()),
            controller,
            store: remember.then(|| store.clone()),
            error: None,
        };
        if wanted != this.settled {
            this.request(wanted);
        }
        this
    }

    pub fn request(&mut self, mode: &str) {
        self.error = self.controller.request(mode).err();
    }

    pub fn update(&mut self) -> bool {
        let change = self.controller.update();
        let current = self.controller.mode();
        if self.controller.pending().is_none() && current != self.settled {
            self.settled = current;
            let chosen = self.authored.take().is_none_or(|mode| mode != current);
            if chosen
                && self.controller.error().is_none()
                && self.error.is_none()
                && let Some(store) = &self.store
                && store.set(KEY, current).is_err()
            {
                self.error = Some("Could not save window mode".into());
            }
            return true;
        }
        change
    }

    #[cfg(windows)]
    pub fn refresh_rate(&mut self) -> Option<f64> {
        self.controller.refresh_rate()
    }

    pub fn pending(&self) -> bool {
        self.controller.pending().is_some()
    }

    pub fn settled_at(&self, wanted: &str) -> bool {
        !self.pending() && self.controller.mode() == wanted
    }

    pub fn can_drag(&self) -> bool {
        self.settled_at("windowed")
    }

    pub fn toggle(&mut self) {
        if !self.pending() {
            let next = if self.controller.mode() != "windowed" {
                "windowed"
            } else if self.controller.modes().contains(&"fullscreen") {
                "fullscreen"
            } else {
                "borderless"
            };
            self.request(next);
        }
    }

    pub fn model(&self) -> Value {
        json!({
            "windowMode": self.controller.mode(),
            "windowModes": self.controller.modes(),
            "windowPending": self.pending(),
            "windowError": self.error.as_deref().or(self.controller.error()),
        })
    }

    pub fn inspect(&self, window: &Window) -> Value {
        let mut info = self.model();
        let size = window.inner_size();
        // AppKit's is_zoomed probe temporarily reinstates missing window
        // decorations. Inspecting a borderless window must not resize it.
        let framed = self.can_drag() && window.is_decorated();
        info["window"] = json!({
            "size": [size.width, size.height],
            "position": window.outer_position().ok().map(|p| [p.x, p.y]),
            "scaleFactor": window.scale_factor(),
            "decorated": framed,
            "maximized": framed && window.is_maximized(),
            "resizable": framed && window.is_resizable(),
        });
        info
    }
}

pub fn shortcut(code: &str, mods: Mods) -> bool {
    !mods.shift && !mods.control && !mods.meta && ((code == "F11" && !mods.alt) || (code == "Enter" && mods.alt))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_saved_mode_is_ignored_and_windowed_can_recover_launch() {
        let modes = ["windowed", "borderless"];
        assert_eq!(initial(None, None, None, &modes), "windowed");
        assert_eq!(initial(None, Some("fullscreen"), None, &modes), "windowed");
        assert_eq!(initial(None, Some("borderless"), Some("fullscreen"), &modes), "borderless");
        assert_eq!(initial(Some("windowed"), Some("borderless"), Some("fullscreen"), &modes), "windowed");
        assert_eq!(initial(None, Some("unknown"), None, &modes), "windowed");
        // The author's wish, and what the player chose since.
        assert_eq!(initial(None, None, Some("fullscreen"), &modes), "borderless");
        assert_eq!(initial(None, None, Some("fullscreen"), &["windowed", "borderless", "fullscreen"]), "fullscreen");
        assert_eq!(initial(None, Some("windowed"), Some("fullscreen"), &modes), "windowed");
    }

    #[test]
    fn ordinary_enter_and_text_editing_modifiers_are_preserved() {
        let plain = Mods::default();
        assert!(!shortcut("Enter", plain));
        assert!(shortcut("F11", plain));
        assert!(shortcut("Enter", Mods { alt: true, ..plain }));
        assert!(!shortcut(
            "Enter",
            Mods {
                control: true,
                alt: true,
                ..plain
            }
        ));
        assert!(!shortcut("F11", Mods { meta: true, ..plain }));
        assert!(!shortcut("F11", Mods { shift: true, ..plain }));
    }
}
