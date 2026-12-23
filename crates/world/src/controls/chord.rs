//! A binding is a physical key, a modifier (either side or one side), or a
//! key or mouse button held with one or more modifiers. Both players use
//! this parser, including for a saved remap.
use crate::Result;

const NAMES: [&str; 4] = ["Control", "Shift", "Alt", "Meta"];
const ANY: u16 = 0xf;
const SHIFT: u16 = 2;

/// The low four bits mean that either side is down. The next two groups of
/// four identify the actual sides, when known. A pointer event alone can
/// identify a family, but must never guess the side.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Modifiers(u16);

impl Modifiers {
    pub fn flags(shift: bool, control: bool, alt: bool, meta: bool) -> Self {
        Self(u16::from(control) | (u16::from(shift) << 1) | (u16::from(alt) << 2) | (u16::from(meta) << 3))
    }
    pub fn bits(self) -> u16 {
        self.0
    }
    pub fn from_bits(bits: u16) -> Self {
        Self(bits & 0xfff)
    }
    pub fn code(code: &str) -> Option<Self> {
        let (name, side) = if let Some(name) = code.strip_suffix("Left") {
            (name, 4)
        } else if let Some(name) = code.strip_suffix("Right") {
            (name, 8)
        } else {
            (code, 0)
        };
        let bit = match name {
            "Control" | "Ctrl" => 1,
            "Shift" => SHIFT,
            "Alt" | "Option" => 4,
            "Meta" | "Command" | "Cmd" => 8,
            _ => return None,
        };
        Some(Self(bit | (bit << side)))
    }
    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    pub fn without(self, released: Self) -> Self {
        let retained = self.0 & !released.0;
        Self(retained | ((retained >> 4 | retained >> 8) & ANY))
    }
    pub fn contains(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }
    pub fn overlaps(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
    /// Whether this binding lost a required bit. A release on one side
    /// leaves the family bit set if the opposite side is still down.
    pub fn lost(self, before: Self, now: Self) -> bool {
        self.0 & before.0 & !now.0 != 0
    }
    pub fn count(self) -> u32 {
        (self.0 & ANY).count_ones()
    }
    pub fn families(self) -> Self {
        Self(self.0 & ANY)
    }
    /// Include only families for which a physical keydown was observed.
    pub fn physical(self) -> Self {
        let sides = self.0 & !ANY;
        Self(sides | ((sides >> 4 | sides >> 8) & ANY))
    }
    /// Shift alone has always allowed ordinary keys (e.g. sprint + walk).
    /// Never treat an unrelated system shortcut as a plain key press.
    pub fn permits_key(self, required: Self) -> bool {
        self.0 & ANY & !SHIFT & !required.0 == 0
    }
    pub fn prefix(self, key: &str) -> String {
        let mut code = String::new();
        for (i, name) in NAMES.iter().enumerate() {
            if self.0 & (1 << i) == 0 {
                continue;
            }
            if !code.is_empty() {
                code.push('+');
            }
            code.push_str(name);
            if self.0 & (16 << i) != 0 {
                code.push_str("Left");
            } else if self.0 & (256 << i) != 0 {
                code.push_str("Right");
            }
        }
        if !key.is_empty() && !code.is_empty() {
            code.push('+');
        }
        code.push_str(key);
        code
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chord {
    pub required: Modifiers,
    pub key: String,
    pub modifier: Option<Modifiers>,
    pub mouse: Option<u32>,
}

impl Chord {
    pub fn parse(code: &str) -> Result<Self> {
        let unavailable = || format!("unavailable binding {code}");
        let mut required = Modifiers::default();
        let mut parts = code.split('+');
        let key = parts.next_back().unwrap();
        for part in parts {
            let modifier = Modifiers::code(part).ok_or_else(unavailable)?;
            if required.overlaps(modifier) {
                return Err(unavailable());
            }
            required = required.union(modifier);
        }
        let modifier = Modifiers::code(key);
        let mut mouse = None;
        let key = if let Some(single) = modifier {
            if required.count() != 0 {
                return Err(unavailable());
            }
            single.prefix("")
        } else {
            if !crate::valid_id(key)
                || matches!(key, "Escape" | "Tab" | "CapsLock" | "NumLock" | "ContextMenu" | "Unidentified")
                || ["Control", "Ctrl", "Shift", "Alt", "Option", "Meta", "Command", "Cmd"].iter().any(|prefix| key.starts_with(prefix))
                || key.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok())
            {
                return Err(unavailable());
            }
            if let Some(button) = key.strip_prefix("Mouse") {
                if !matches!(button, "0" | "1" | "2" | "3" | "4") {
                    return Err(unavailable());
                }
                mouse = button.parse().ok();
            }
            key.to_owned()
        };
        Ok(Self { required, key, modifier, mouse })
    }
    pub fn name(&self) -> String {
        self.required.prefix(&self.key)
    }
    /// Claim both physical slots of an either-side modifier. A generic
    /// binding and a left-only binding would otherwise depend on row order.
    pub fn slots(&self) -> Vec<String> {
        let code = self.name();
        if let Some(number) = code.strip_prefix("Mouse") {
            return vec![format!("mouse {number}")];
        }
        let mut slots = vec![String::new()];
        for token in code.split('+') {
            for slot in &mut slots {
                if !slot.is_empty() {
                    slot.push('+');
                }
                slot.push_str(token);
            }
            if NAMES.contains(&token) {
                let right = slots.iter().map(|s| format!("{s}Right")).collect::<Vec<_>>();
                for slot in &mut slots {
                    slot.push_str("Left");
                }
                slots.extend(right);
            }
        }
        slots.into_iter().map(|s| format!("key {s}")).collect()
    }
}
