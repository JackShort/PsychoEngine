//! Which make a controller is, and what is printed on its buttons.
use super::Pad;
use serde_json::{Value, json};

/// The makes whose buttons have names of their own. Nothing in the simulation
/// may depend on this: a recording holds what a button did, not its name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Family {
    /// A maker nobody knows. Most of them copy the letters of an Xbox controller.
    #[default]
    Other,
    Xbox,
    PlayStation,
    /// The PlayStation 5 controller, which has Create instead of Share.
    DualSense,
    Nintendo,
}
impl Family {
    /// From the numbers of the USB maker and product, which say it for certain.
    pub fn made(vendor: u16, product: u16) -> Option<Self> {
        Some(match (vendor, product) {
            (0x054c, 0x0ce6 | 0x0df2) => Self::DualSense,
            (0x054c, _) => Self::PlayStation,
            (0x057e, _) => Self::Nintendo,
            (0x045e, _) => Self::Xbox,
            _ => return None,
        })
    }
    /// From the name of the device. Browsers put the numbers into it, as in
    /// `Wireless Controller (STANDARD GAMEPAD Vendor: 054c Product: 0ce6)` or
    /// `054c-0ce6-Wireless Controller`. Others give only words.
    pub fn of(id: &str) -> Self {
        let id = id.to_ascii_lowercase();
        let number = |text: &str| u16::from_str_radix(text, 16).ok();
        let after = |key: &str| {
            let rest = id[id.find(key)? + key.len()..].trim_start();
            number(rest.split(|c: char| !c.is_ascii_hexdigit()).next()?)
        };
        let mut parts = id.splitn(3, '-').map(str::trim);
        let numbers = after("vendor:").zip(after("product:")).or_else(|| parts.next().and_then(number).zip(parts.next().and_then(number)));
        if let Some(known) = numbers.and_then(|(vendor, product)| Self::made(vendor, product)) {
            return known;
        }
        let any = |list: &[&str]| list.iter().any(|word| id.contains(word));
        if any(&["dualsense", "ps5", "playstation 5"]) {
            Self::DualSense
        } else if any(&["dualshock", "ps4", "ps3", "playstation", "sony"]) {
            Self::PlayStation
        } else if any(&["nintendo", "switch pro", "joy-con"]) {
            Self::Nintendo
        } else if any(&["xbox", "x-box", "xinput"]) {
            Self::Xbox
        } else {
            Self::Other
        }
    }
    /// The word that a game reads.
    pub fn name(self) -> &'static str {
        match self {
            Self::Other => "other",
            Self::Xbox => "xbox",
            Self::PlayStation | Self::DualSense => "playstation",
            Self::Nintendo => "nintendo",
        }
    }
    /// The names of the buttons of the standard layout. That one goes by
    /// place, so the lowest of the four is first on every make.
    pub fn buttons(self) -> [&'static str; 16] {
        let [a, b, x, y, l1, r1, l2, r2, select, start, l3, r3] = match self {
            Self::Other | Self::Xbox => ["A", "B", "X", "Y", "LB", "RB", "LT", "RT", "Back", "Start", "LS", "RS"],
            Self::PlayStation => ["Cross", "Circle", "Square", "Triangle", "L1", "R1", "L2", "R2", "Share", "Options", "L3", "R3"],
            Self::DualSense => ["Cross", "Circle", "Square", "Triangle", "L1", "R1", "L2", "R2", "Create", "Options", "L3", "R3"],
            Self::Nintendo => ["B", "A", "Y", "X", "L", "R", "ZL", "ZR", "Minus", "Plus", "LS", "RS"],
        };
        [a, b, x, y, l1, r1, l2, r2, select, start, l3, r3, "D-pad up", "D-pad down", "D-pad left", "D-pad right"]
    }
    pub fn describe(self) -> Value {
        json!({"family":self.name(),"buttons":self.buttons()})
    }
}
impl Pad {
    /// The make, from the player if it knows the numbers.
    pub fn family(&self) -> Family {
        self.family.unwrap_or_else(|| Family::of(&self.id))
    }
}

/// The controllers whose names are on screen: the one that anybody used last
/// and the last one of each seat. A key or the mouse does not change them.
#[derive(Clone, Default)]
pub(super) struct Shown {
    last: Option<(usize, Family)>,
    seats: Vec<Option<(usize, Family)>>,
}
impl Shown {
    pub fn seats(&mut self, count: usize) {
        self.seats = vec![None; count];
    }
    /// A controller arrives. It counts only while there is no other.
    pub fn arrives(&mut self, index: usize, family: Family) {
        self.last.get_or_insert((index, family));
    }
    pub fn uses(&mut self, index: usize, family: Family, seat: Option<usize>) {
        self.last = Some((index, family));
        if let Some(place) = seat.and_then(|s| self.seats.get_mut(s)) {
            *place = self.last;
        }
    }
    /// A controller has really gone, and `next` is one that is still there.
    pub fn leaves(&mut self, index: usize, next: Option<(usize, Family)>) {
        if self.last.is_some_and(|(i, _)| i == index) {
            self.last = next;
        }
        for place in &mut self.seats {
            if place.is_some_and(|(i, _)| i == index) {
                *place = None;
            }
        }
    }
    /// What the interface reads as `u.game.controller`.
    pub fn describe(&self, in_use: &[usize]) -> Value {
        let Some((index, family)) = self.last else { return Value::Null };
        let mut out = family.describe();
        out["inUse"] = json!(in_use.contains(&index));
        if self.seats.len() > 1 {
            out["seats"] = self.seats.iter().map(|s| s.map_or(Value::Null, |(_, f)| f.describe())).collect();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_are_known_by_number_and_else_by_name() {
        for (id, family) in [
            ("Wireless Controller (STANDARD GAMEPAD Vendor: 054c Product: 0ce6)", Family::DualSense),
            ("Wireless Controller (STANDARD GAMEPAD Vendor: 054c Product: 09cc)", Family::PlayStation),
            ("Pro Controller (STANDARD GAMEPAD Vendor: 057e Product: 2009)", Family::Nintendo),
            ("Xbox 360 Controller (XInput STANDARD GAMEPAD)", Family::Xbox),
            ("054c-0df2-Wireless Controller", Family::DualSense),
            ("045e-0b13-Xbox Wireless Controller", Family::Xbox),
            // Names of the desktop player and of its libraries.
            ("PlayStation 4 controller", Family::PlayStation),
            ("PlayStation 5 controller", Family::DualSense),
            ("Switch Pro controller", Family::Nintendo),
            ("PS4 Controller", Family::PlayStation),
            // An unknown maker, a name that begins like a number, and nothing.
            ("Racing Wheel (Vendor: 1234 Product: bead)", Family::Other),
            ("8-bit Pad", Family::Other),
            ("", Family::Other),
            ("Vendor: é", Family::Other),
        ] {
            assert_eq!(Family::of(id), family, "{id}");
        }
        // Without the numbers this name would say nothing.
        let pad = Pad { id: "Wireless Controller".into(), family: Family::made(0x054c, 0x09cc), ..Pad::default() };
        assert_eq!((pad.family(), Family::of(&pad.id)), (Family::PlayStation, Family::Other));
    }
    #[test]
    fn buttons_are_named_by_their_place() {
        let lower_and_right = |f: Family| [f.buttons()[0], f.buttons()[1]];
        assert_eq!(lower_and_right(Family::Other), ["A", "B"]);
        assert_eq!(lower_and_right(Family::Nintendo), ["B", "A"]);
        assert_eq!(lower_and_right(Family::PlayStation), ["Cross", "Circle"]);
        assert_eq!([Family::PlayStation.buttons()[8], Family::DualSense.buttons()[8]], ["Share", "Create"]);
        assert_eq!(Family::PlayStation.name(), Family::DualSense.name());
    }
}
