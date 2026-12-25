//! The reports of PlayStation and Switch controllers, byte for byte.
//!
//! The makers publish none of this. Every number here is given alike by two
//! public descriptions that do not come from one another, except where a
//! comment says otherwise. No code was taken from them.
//!
//! | Controller | Descriptions |
//! |---|---|
//! | PlayStation 4 | SDL, `SDL_hidapi_ps4.c`. Chromium, `dualshock4_controller.cc`. |
//! | PlayStation 5 | SDL, `SDL_hidapi_ps5.c`. "DualSense Explorer" by nondebug. |
//! | Switch Pro | "Nintendo_Switch_Reverse_Engineering" by dekuNukem. SDL, `SDL_hidapi_switch.c`, and Chromium, `nintendo_controller.cc`. |
//!
//! The numbers of makers and products are those of SDL's `usb_ids.h` and of the
//! public SDL_GameControllerDB. Offsets count from the number of the report,
//! which is byte 0.

const SONY: u16 = 0x054c;
const NINTENDO: u16 = 0x057e;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ps4,
    Ps5,
    Switch,
}
impl Kind {
    /// Only for the numbers listed here. No other device is ever opened.
    pub fn made(vendor: u16, product: u16) -> Option<Self> {
        Some(match (vendor, product) {
            // The first and the second model, and Sony's wireless adapter.
            (SONY, 0x05c4 | 0x09cc | 0x0ba0) => Self::Ps4,
            // The DualSense and the DualSense Edge.
            (SONY, 0x0ce6 | 0x0df2) => Self::Ps5,
            (NINTENDO, 0x2009) => Self::Switch,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Ps4 => "PlayStation 4 controller",
            Self::Ps5 => "PlayStation 5 controller",
            Self::Switch => "Switch Pro controller",
        }
    }
}

/// What a controller says is held, in the browser's standard layout.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Held {
    pub buttons: [f64; 16],
    pub axes: [f64; 4],
}

/// Put bits into the standard layout. Each entry is a byte of the report, a
/// bit of it, and the button.
fn press(held: &mut Held, r: &[u8], table: &[(usize, u8, usize)]) {
    for (byte, bit, button) in table {
        if r[*byte] & bit != 0 {
            held.buttons[*button] = 1.;
        }
    }
}
/// The D-pad as a number from 0 for up, clockwise. Anything above 7 is its centre.
fn hat(held: &mut Held, at: u8) {
    for (button, directions) in [(12, [7, 0, 1]), (15, [1, 2, 3]), (13, [3, 4, 5]), (14, [5, 6, 7])] {
        held.buttons[button] = f64::from(directions.contains(&at));
    }
}
/// A stick axis from its lowest to its highest number. Right and down are high.
fn axis(value: f64, highest: f64) -> f64 {
    (value / highest * 2. - 1.).clamp(-1., 1.)
}

/// Read one input report. Nothing for those that say something else. `sticks`
/// is for the long report of a Switch controller.
pub fn read(kind: Kind, bluetooth: bool, sticks: &Sticks, r: &[u8]) -> Option<Held> {
    match (kind, r.first()?) {
        // Over a cable both models use number 1, each with its own order.
        (Kind::Ps5, 0x01) if !bluetooth => sony(r.get(1..64)?, 4, 7),
        (Kind::Ps4, 0x01) if !bluetooth => sony(r.get(1..64)?, 7, 4),
        // Over Bluetooth they start with a short one, which has one order for
        // both. For the PlayStation 4 only SDL says so. A controller that got an
        // output report sends the long one.
        (Kind::Ps4 | Kind::Ps5, 0x01) => sony(r.get(1..)?, 7, 4),
        (Kind::Ps5, 0x31) if bluetooth => sony(r.get(2..LONG)?, 4, 7),
        // Numbers up to 0x19 carry sound as well, which nobody asks for here.
        // No description says where their checksum is, so they are not read.
        (Kind::Ps4, 0x11) if bluetooth && r.get(1)? & 0x80 != 0 => sony(r.get(3..LONG)?, 7, 4),
        (Kind::Switch, 0x3f) => switch_short(r),
        // An answer to an order has the buttons too.
        (Kind::Switch, 0x30 | 0x21) => switch_long(r, sticks),
        _ => None,
    }
}
/// The length of the long reports over Bluetooth. The last four bytes are a
/// checksum. Windows may add more behind them.
const LONG: usize = 78;
/// Whether the checksum of a report is right. Nothing for a report without one.
///
/// For the PlayStation 4 SDL and Chromium have it in the same place, and for the
/// PlayStation 5 only SDL has it. Only SDL says that Bluetooth's own first byte
/// of an input report, 0xa1, counts too. `Session` allows for a mistake in that.
pub fn whole(kind: Kind, bluetooth: bool, r: &[u8]) -> Option<bool> {
    matches!((kind, bluetooth, r.first()?), (Kind::Ps5, true, 0x31) | (Kind::Ps4, true, 0x11)).then(|| r.get(..LONG).is_some_and(|r| r[LONG - 4..] == seal(0xa1, &r[..LONG - 4])))
}
/// The checksum for these bytes, with the one that Bluetooth sends before them.
pub fn seal(first: u8, r: &[u8]) -> [u8; 4] {
    checksum([&[first], r]).to_le_bytes()
}
/// `r` starts with the left stick. The triggers and the buttons follow in either order.
fn sony(r: &[u8], triggers: usize, buttons: usize) -> Option<Held> {
    if r.len() < 9 {
        return None;
    }
    let mut held = Held::default();
    let (faces, others) = (buttons, buttons + 1);
    // Square, Cross, Circle and Triangle, then L1, R1, L2, R2, Share or Create, Options, L3 and R3.
    press(&mut held, r, &[
        (faces, 0x10, 2), (faces, 0x20, 0), (faces, 0x40, 1), (faces, 0x80, 3),
        (others, 0x01, 4), (others, 0x02, 5), (others, 0x04, 6), (others, 0x08, 7),
        (others, 0x10, 8), (others, 0x20, 9), (others, 0x40, 10), (others, 0x80, 11),
    ]);
    hat(&mut held, r[faces] & 0x0f);
    for at in 0..2 {
        held.buttons[6 + at] = held.buttons[6 + at].max(f64::from(r[triggers + at]) / 255.);
    }
    held.axes = [0, 1, 2, 3].map(|i| axis(f64::from(r[i]), 255.));
    Some(held)
}
/// What a Switch Pro Controller sends over Bluetooth until it is asked for more.
/// The order of the first eight buttons and the ends of the sticks have only one
/// source, SDL and its public SDL_GameControllerDB. dekuNukem's table gives the
/// buttons for a single Joy-Con.
fn switch_short(r: &[u8]) -> Option<Held> {
    if r.len() < 12 {
        return None;
    }
    let mut held = Held::default();
    // B, A, Y, X, L, R, ZL, ZR, then Minus, Plus and the two sticks.
    press(&mut held, r, &[
        (1, 0x01, 0), (1, 0x02, 1), (1, 0x04, 2), (1, 0x08, 3), (1, 0x10, 4), (1, 0x20, 5), (1, 0x40, 6), (1, 0x80, 7),
        (2, 0x01, 8), (2, 0x02, 9), (2, 0x04, 10), (2, 0x08, 11),
    ]);
    hat(&mut held, r[3]);
    held.axes = [4, 6, 8, 10].map(|i| axis(f64::from(u16::from_le_bytes([r[i], r[i + 1]])), 65535.));
    Some(held)
}

/// What a Switch Pro Controller sends over a cable, and over Bluetooth once a
/// program has asked for it.
fn switch_long(r: &[u8], sticks: &Sticks) -> Option<Held> {
    if r.len() < 12 {
        return None;
    }
    let mut held = Held::default();
    // B, A, Y, X, R, ZR. Then Minus, Plus and the sticks, the D-pad, L and ZL.
    press(&mut held, r, &[
        (3, 0x04, 0), (3, 0x08, 1), (3, 0x01, 2), (3, 0x02, 3), (3, 0x40, 5), (3, 0x80, 7),
        (4, 0x01, 8), (4, 0x02, 9), (4, 0x08, 10), (4, 0x04, 11),
        (5, 0x02, 12), (5, 0x01, 13), (5, 0x08, 14), (5, 0x04, 15), (5, 0x40, 4), (5, 0x80, 6),
    ]);
    let [x, y] = pair(&r[6..9]);
    let [look_x, look_y] = pair(&r[9..12]);
    // Up is the larger number here. Chromium and SDL both turn it around.
    let [left, right] = &sticks.0;
    held.axes = [left[0].level(x), -left[1].level(y), right[0].level(look_x), -right[1].level(look_y)];
    Some(held)
}
/// Two numbers of 12 bits in three bytes.
fn pair(r: &[u8]) -> [u16; 2] {
    let [a, b, c] = [r[0], r[1], r[2]].map(u16::from);
    [a | (b & 0x0f) << 8, b >> 4 | c << 4]
}
/// The numbers of one stick axis at its ends and at rest.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    low: f64,
    rest: f64,
    high: f64,
}
impl Span {
    fn level(&self, value: u16) -> f64 {
        let off = f64::from(value) - self.rest;
        (off / if off < 0. { self.rest - self.low } else { self.high - self.rest }).clamp(-1., 1.)
    }
}
/// How the sticks of a Switch controller were measured, left and right, each
/// across and up.
#[derive(Clone, Debug, PartialEq)]
pub struct Sticks([[Span; 2]; 2]);
impl Default for Sticks {
    /// About the usual numbers, for a controller that doesn't say its own.
    fn default() -> Self {
        Self([[Span { low: 600., rest: 2048., high: 3500. }; 2]; 2])
    }
}
/// Where the memory of the controller keeps the numbers from the factory, and
/// those of the player who measured the sticks again. And how many bytes.
pub const FACTORY: (u32, u8) = (0x603d, 18);
pub const PLAYER: (u32, u8) = (0x8010, 22);
impl Sticks {
    /// Take what the controller answered for `FACTORY` or `PLAYER`.
    pub fn learn(&mut self, place: (u32, u8), values: &[u8]) {
        if values.len() < usize::from(place.1) {
            return;
        }
        let blocks = if place == FACTORY {
            [Some(&values[..9]), Some(&values[9..18])]
        } else {
            // Each block begins with two bytes that say whether it is there.
            [0, 11].map(|at| (values[at..at + 2] == [0xb2, 0xa1]).then(|| &values[at + 2..at + 11]))
        };
        // The left stick has the way up, the middle and the way down, and the
        // right one the middle, the way down and the way up.
        for (stick, order) in [[0, 1, 2], [2, 0, 1]].into_iter().enumerate() {
            let Some(block) = blocks[stick] else { continue };
            let [up, rest, down] = order.map(|i| pair(&block[i * 3..i * 3 + 3]).map(f64::from));
            for axis in 0..2 {
                // Memory that was never written says 4095 everywhere, or zero.
                if up[axis] > 0. && down[axis] > 0. && rest[axis] - down[axis] >= 0. && rest[axis] + up[axis] <= 4095. {
                    self.0[stick][axis] = Span { low: rest[axis] - down[axis], rest: rest[axis], high: rest[axis] + up[axis] };
                }
            }
        }
    }
}

/// Motor levels from 0 to 1: the strong, slow one and the weak, fast one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motors {
    pub strong: f64,
    pub weak: f64,
}
impl Motors {
    pub fn still(self) -> bool {
        self == Self::default()
    }
}
fn level(v: f64) -> u8 {
    (v.clamp(0., 1.) * 255.).round() as u8
}

/// The report that turns the motors of a PlayStation controller. The bits that
/// say what else it changes stay clear, so the lights, the player numbers and
/// the triggers keep what they have.
pub fn sony_rumble(kind: Kind, bluetooth: bool, motors: Motors) -> Vec<u8> {
    let (strong, weak) = (level(motors.strong), level(motors.weak));
    let (mut r, start) = match (kind, bluetooth) {
        (Kind::Ps5, false) => (vec![0; 48], 1),
        (Kind::Ps5, true) => (vec![0; 78], 3),
        (_, false) => (vec![0; 32], 1),
        (_, true) => (vec![0; 78], 3),
    };
    r[0] = match (kind, bluetooth) {
        (Kind::Ps5, false) => 0x02,
        (Kind::Ps5, true) => 0x31,
        (_, false) => 0x05,
        (_, true) => 0x11,
    };
    if kind == Kind::Ps5 {
        // Motors like those of older controllers, in place of the sound that
        // games can send to them. Firmware from 2.24 on has a second way, whose
        // place the descriptions give differently. This one works on both.
        r[start] = 0x01 | 0x02;
        // SDL alone halves the levels here, to come close to other controllers.
        (r[start + 2], r[start + 3]) = (weak / 2, strong / 2);
        if bluetooth {
            r[2] = 0x10;
        }
    } else {
        r[start] = 0x01;
        (r[start + 3], r[start + 4]) = (weak, strong);
        if bluetooth {
            // The report has a checksum. The 4 is SDL's: a report every 4 ms.
            r[1] = 0xc0 | 4;
        }
    }
    if bluetooth {
        let end = r.len() - 4;
        // Bluetooth's own first byte of an output report counts, though it is not in `r`.
        let sum = seal(0xa2, &r[..end]);
        r[end..].copy_from_slice(&sum);
    }
    r
}
/// The ordinary CRC-32, as in a zip file.
fn checksum<const N: usize>(parts: [&[u8]; N]) -> u32 {
    !parts.into_iter().flatten().fold(!0, |sum, byte| (0..8).fold(sum ^ u32::from(*byte), |sum, _| (sum >> 1) ^ (0xedb8_8320 & (sum & 1).wrapping_neg())))
}

/// The eight bytes that every output report of a Switch controller has for its
/// two motors. Each of them plays a high and a low tone at once. The tones
/// are the ones of the motors at rest, 320 and 160 Hz.
fn switch_motors(motors: Motors) -> [u8; 8] {
    // dekuNukem warns that more than one tone's full level can damage the
    // motors, and nobody says what both may have together. So they share it.
    let sum = (motors.strong + motors.weak).max(1.);
    let (high, low) = (amplitude(motors.weak / sum), amplitude(motors.strong / sum));
    let one = [0x00, 0x01 | (2 * high), 0x40 | ((low & 1) << 7), 0x40 + low / 2];
    [one, one].concat().try_into().unwrap()
}
/// The code of an amplitude, from 0 to 100 for full. The two formulas are
/// dekuNukem's, and the steps below them come from the table there.
fn amplitude(level: f64) -> u8 {
    let code = match level {
        l if l > 0.23 => 32. * (8.7 * l).log2(),
        l if l > 0.112 => 16. * (17. * l).log2(),
        l if l > 0.0118 => 3. + 4. * (l / 0.014061).log2(),
        l if l > 0. => 1.,
        _ => 0.,
    };
    code.round().clamp(0., 100.) as u8
}
/// The motors of a Switch controller alone. `count` goes up with every report.
pub fn switch_rumble(count: u8, motors: Motors) -> Vec<u8> {
    [&[0x10, count & 0x0f][..], &switch_motors(motors)].concat()
}
/// An order to a Switch controller, which also carries the motors.
pub fn switch_order(count: u8, motors: Motors, order: u8, values: &[u8]) -> Vec<u8> {
    [&[0x01, count & 0x0f][..], &switch_motors(motors), &[order], values].concat()
}
/// The address of a controller, which it has over a cable as well.
pub type Address = [u8; 6];
/// The feature report in which a PlayStation controller on a cable gives its
/// address, last byte first, behind the number of the report.
///
/// This is SDL's. ds4drv takes another number for the PlayStation 4, with the
/// same six bytes. If it is wrong, a controller on a cable that is still
/// connected over Bluetooth counts twice, as it would without this.
pub fn sony_address(kind: Kind) -> Option<u8> {
    match kind {
        Kind::Ps4 => Some(0x12),
        Kind::Ps5 => Some(0x09),
        Kind::Switch => None,
    }
}
/// From six bytes with the last one first. One that is empty is none.
pub fn address(r: &[u8]) -> Option<Address> {
    let mut a: Address = r.try_into().ok()?;
    a.reverse();
    (a != [0; 6] && a != [0xff; 6]).then_some(a)
}
/// From the twelve digits that Windows has as the serial number over Bluetooth.
pub fn spelled_address(text: &str) -> Option<Address> {
    let digits: Vec<u8> = text.chars().filter(|c| !matches!(c, ':' | '-')).map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
    let mut a: Vec<u8> = (digits.len() == 12).then(|| digits.chunks(2).map(|d| d[0] << 4 | d[1]).collect())?;
    a.reverse();
    address(&a)
}

/// The orders used here.
pub const VIBRATION: u8 = 0x48;
/// Which report to send, with its number.
pub const REPORTS: u8 = 0x03;
/// The four lights, one bit each.
pub const LIGHTS: u8 = 0x30;
/// Read the memory at an address.
pub const MEMORY: u8 = 0x10;

/// Over a cable a Switch controller first has to be talked into using it.
pub fn switch_cable(word: u8) -> Vec<u8> {
    vec![0x80, word]
}
pub fn switch_cable_did(r: &[u8], word: u8) -> bool {
    r.len() > 1 && r[..2] == [0x81, word]
}
/// Asks a Switch controller on a cable what it is. dekuNukem and SDL have the
/// address in the same place of the answer.
pub const STATUS: u8 = 0x01;
pub fn switch_address(r: &[u8]) -> Option<Address> {
    address(r.get(4..10).filter(|_| switch_cable_did(r, STATUS))?)
}
pub fn switch_memory((address, len): (u32, u8)) -> Vec<u8> {
    [&address.to_le_bytes()[..], &[len]].concat()
}
/// What the memory holds there, if this report is the answer for that place.
pub fn switch_remembers(r: &[u8], (address, len): (u32, u8)) -> Option<&[u8]> {
    (switch_did(r, MEMORY) && r.get(15..19)? == address.to_le_bytes() && r.get(19) == Some(&len)).then(|| r.get(20..20 + usize::from(len)))?
}
/// Whether this report says that a Switch controller did as it was told.
pub fn switch_did(r: &[u8], order: u8) -> bool {
    r.len() > 14 && r[0] == 0x21 && r[13] & 0x80 != 0 && r[14] == order
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(kind: Kind, bluetooth: bool, r: &[u8]) -> Option<Held> {
        super::read(kind, bluetooth, &Sticks::default(), r)
    }
    fn pressed(held: &Held) -> Vec<usize> {
        (0..16).filter(|i| held.buttons[*i] == 1.).collect()
    }
    #[test]
    fn only_listed_products_are_known() {
        for (product, kind) in [(0x05c4, Kind::Ps4), (0x09cc, Kind::Ps4), (0x0ba0, Kind::Ps4), (0x0ce6, Kind::Ps5), (0x0df2, Kind::Ps5)] {
            assert_eq!(Kind::made(SONY, product), Some(kind));
        }
        assert_eq!(Kind::made(NINTENDO, 0x2009), Some(Kind::Switch));
        // A camera and a headset of Sony, a single Joy-Con, an Xbox controller, and swapped numbers.
        for (vendor, product) in [(SONY, 0x0bb2), (SONY, 0x0ccd), (NINTENDO, 0x2006), (0x045e, 0x028e), (0x0ce6, SONY)] {
            assert_eq!(Kind::made(vendor, product), None);
        }
    }
    #[test]
    fn a_dualsense_reads_alike_over_a_cable_and_bluetooth() {
        // The sticks, L2 and R2, a counter, then the buttons.
        let block = [0x80, 0xff, 0x00, 0x80, 0x40, 0xff, 7, 0x10 | 1, 0x20 | 0x08, 0, 0];
        let mut cable = [&[0x01][..], &block].concat();
        cable.resize(64, 0);
        let mut radio = [&[0x31, 0x00][..], &block].concat();
        radio.resize(78, 0);
        let held = read(Kind::Ps5, false, &cable).unwrap();
        assert_eq!(pressed(&held), [2, 7, 9, 12, 15], "Square, R2, Options, up and right");
        assert_eq!(held.buttons[6], 64. / 255.);
        assert!(held.axes[0].abs() < 0.01 && held.axes[1] == 1. && held.axes[2] == -1.);
        assert_eq!(read(Kind::Ps5, true, &radio), Some(held));
        // At rest, as the DualSense Explorer shows it, by cable and in the short form.
        for (bluetooth, mut rest) in [(false, vec![0x01, 0x7e, 0x81, 0x84, 0x84, 0, 0, 0x4b, 0x08, 0, 0]), (true, vec![0x01, 0x7d, 0x7e, 0x83, 0x82, 0x08, 0, 0, 0, 0])] {
            rest.resize(if bluetooth { 10 } else { 64 }, 0);
            let held = read(Kind::Ps5, bluetooth, &rest).unwrap();
            assert_eq!(held.buttons, [0.; 16]);
            assert!(held.axes.iter().all(|a| a.abs() < 0.05));
        }
    }
    #[test]
    fn a_dualshock_reads_alike_over_a_cable_and_bluetooth() {
        // The sticks, the buttons, a counter, then L2 and R2.
        let block = [0x00, 0x80, 0x80, 0xff, 0x20 | 5, 0x01 | 0x80, 0xfc, 0x00, 0x80];
        let cable = [&[0x01][..], &block, &[0; 54]].concat();
        let held = read(Kind::Ps4, false, &cable).unwrap();
        assert_eq!(pressed(&held), [0, 4, 11, 13, 14], "Cross, L1, R3, down and left");
        assert_eq!((held.axes[0], held.axes[3], held.buttons[7]), (-1., 1., 128. / 255.));
        let radio = |first: u8| [&[0x11, first, 0][..], &block, &[0; 66]].concat();
        assert_eq!(read(Kind::Ps4, true, &radio(0xc0)), Some(held.clone()));
        assert_eq!(read(Kind::Ps4, true, &cable[..10]), Some(held));
        // One that says it has no buttons in it, one of another number, and short ones.
        assert_eq!(read(Kind::Ps4, true, &radio(0x40)), None);
        assert_eq!(read(Kind::Ps4, false, &radio(0xc0)), None);
        for number in 0x12..=0x19 {
            assert_eq!(read(Kind::Ps4, true, &[&[number][..], &radio(0xc0)[1..]].concat()), None);
        }
    }
    #[test]
    fn a_report_that_is_cut_off_says_nothing() {
        for (kind, bluetooth, number, whole_len) in [
            (Kind::Ps5, false, 0x01, 64), (Kind::Ps4, false, 0x01, 64), (Kind::Ps5, true, 0x01, 10), (Kind::Ps4, true, 0x01, 10),
            (Kind::Ps5, true, 0x31, 78), (Kind::Ps4, true, 0x11, 78), (Kind::Switch, true, 0x3f, 12), (Kind::Switch, false, 0x30, 12),
        ] {
            let mut r = vec![0xff; 600];
            r[0] = number;
            for len in 0..r.len() {
                assert_eq!(read(kind, bluetooth, &r[..len]).is_some(), len >= whole_len, "{kind:?} {number} {len}");
            }
        }
    }
    #[test]
    fn a_long_report_over_bluetooth_has_a_checksum() {
        for (kind, number) in [(Kind::Ps5, 0x31), (Kind::Ps4, 0x11)] {
            let mut r: Vec<u8> = (0..78).collect();
            r[0] = number;
            let sum = checksum([&[0xa1], &r[..74]]);
            r[74..].copy_from_slice(&sum.to_le_bytes());
            assert_eq!(whole(kind, true, &r), Some(true));
            // Windows may hand out more than the controller sent.
            assert_eq!(whole(kind, true, &[&r[..], &[0; 469]].concat()), Some(true));
            for len in 1..78 {
                assert_eq!(whole(kind, true, &r[..len]), Some(false));
            }
            for bit in 8..78 * 8 {
                r[bit / 8] ^= 1 << (bit % 8);
                assert_eq!(whole(kind, true, &r), Some(false), "bit {bit}");
                r[bit / 8] ^= 1 << (bit % 8);
            }
            assert_eq!((whole(kind, false, &r), whole(kind, true, &[1; 78]), whole(kind, true, &[])), (None, None, None));
        }
    }
    #[test]
    fn a_controller_has_the_same_address_both_ways() {
        let a = [0x7c, 0xbb, 0x8a, 0xea, 0x30, 0x57];
        for text in ["7cbb8aea3057", "7C:BB:8A:EA:30:57", "7c-bb-8a-ea-30-57"] {
            assert_eq!(spelled_address(text), Some(a));
        }
        // The answer in dekuNukem's notes.
        let mut answer = vec![0x81, 0x01, 0x00, 0x02, 0x57, 0x30, 0xea, 0x8a, 0xbb, 0x7c];
        assert_eq!(switch_address(&answer), Some(a));
        assert_eq!(switch_address(&answer[..9]), None);
        answer[1] = 0x02;
        assert_eq!(switch_address(&answer), None);
        for none in ["", "7cbb8aea305", "7cbb8aea3057a", "000000000000", "ffffffffffff", "not an address"] {
            assert_eq!(spelled_address(none), None, "{none}");
        }
    }
    #[test]
    fn a_switch_controller_is_read_by_the_place_of_its_buttons() {
        let held = read(Kind::Switch, true, &[0x3f, 0x01 | 0x40, 0x02, 6, 0x00, 0x80, 0x00, 0x00, 0xff, 0xff, 0x00, 0x80]).unwrap();
        assert_eq!(pressed(&held), [0, 6, 9, 14], "B, ZL, Plus and left");
        assert!(held.axes[0].abs() < 0.001 && held.axes[1] == -1. && held.axes[2] == 1.);
        assert_eq!(read(Kind::Switch, true, &[0x3f; 11]), None);
    }
    #[test]
    fn the_checksum_is_the_ordinary_one() {
        // The value that every description of CRC-32 gives for these digits.
        assert_eq!(checksum([b"123456789"]), 0xcbf4_3926);
        assert_eq!(checksum([b"1234", b"56789"]), 0xcbf4_3926);
    }
    #[test]
    fn rumble_of_a_playstation_controller_changes_nothing_else() {
        let motors = Motors { strong: 1., weak: 0.2 };
        // The bytes that are not zero.
        let set = |r: &[u8]| r.iter().copied().enumerate().filter(|(_, b)| *b != 0).collect::<Vec<_>>();
        let ps5 = sony_rumble(Kind::Ps5, false, motors);
        assert_eq!((ps5.len(), set(&ps5)), (48, vec![(0, 0x02), (1, 0x03), (3, 25), (4, 127)]));
        let ps4 = sony_rumble(Kind::Ps4, false, motors);
        assert_eq!((ps4.len(), set(&ps4)), (32, vec![(0, 0x05), (1, 0x01), (4, 51), (5, 255)]));
        for (kind, start) in [(Kind::Ps5, vec![(0, 0x31), (2, 0x10), (3, 0x03), (5, 25), (6, 127)]), (Kind::Ps4, vec![(0, 0x11), (1, 0xc4), (3, 0x01), (6, 51), (7, 255)])] {
            let r = sony_rumble(kind, true, motors);
            assert_eq!((r.len(), set(&r[..74])), (78, start));
            // The four bytes at the end, lowest first, over all before them.
            let mut whole = vec![0xa2];
            whole.extend(&r[..74]);
            assert_eq!(u32::from_le_bytes(r[74..].try_into().unwrap()), checksum([&whole]));
        }
        // Still is a report too, with the same bits and no motor.
        assert_eq!(set(&sony_rumble(Kind::Ps4, false, Motors::default())), [(0, 0x05), (1, 0x01)]);
        assert_eq!(set(&sony_rumble(Kind::Ps5, false, Motors { strong: 9., weak: f64::NAN })), [(0, 0x02), (1, 0x03), (4, 127)]);
    }
    #[test]
    fn rumble_of_a_switch_controller_stays_within_the_safe_range() {
        let rest = [0x00, 0x01, 0x40, 0x40];
        assert_eq!(switch_rumble(0x13, Motors::default()), [&[0x10, 0x03][..], &rest, &rest].concat());
        // The ends of the safe range, 0xc8 for the high tone and 0x0072 for the low one.
        assert_eq!(switch_rumble(0, Motors { strong: 0., weak: 1. })[2..6], [0x00, 0xc9, 0x40, 0x40]);
        assert_eq!(switch_rumble(0, Motors { strong: 1., weak: 0. })[6..10], [0x00, 0x01, 0x40, 0x72]);
        // Rows of dekuNukem's table: amplitude, high byte, low bytes.
        for (level, high, low) in [
            (0.007843, 0x02, [0x80, 0x40]), (0.014061, 0x06, [0x80, 0x41]), (0.056246, 0x16, [0x80, 0x45]),
            (0.112491, 0x1e, [0x80, 0x47]), (0.117471, 0x20, [0x00, 0x48]), (0.122671, 0x22, [0x80, 0x48]),
        ] {
            let code = amplitude(level);
            assert_eq!((2 * code, [(code & 1) << 7, 0x40 + code / 2]), (high, low), "{level}");
        }
        let mut last = 0;
        for i in 0..=1000 {
            let code = amplitude(f64::from(i) / 1000.);
            assert!(code >= last && code <= 100);
            last = code;
        }
        // Both at once share the range.
        let both = switch_motors(Motors { strong: 1., weak: 1. });
        assert_eq!((both[1] & 0xfe) / 2, amplitude(0.5));
        assert_eq!(both[..4], both[4..]);
    }
    #[test]
    fn an_order_to_a_switch_controller_and_its_answer() {
        let order = switch_order(2, Motors::default(), VIBRATION, &[1]);
        assert_eq!(order, [0x01, 0x02, 0x00, 0x01, 0x40, 0x40, 0x00, 0x01, 0x40, 0x40, 0x48, 0x01]);
        let mut answer = [0; 49];
        (answer[0], answer[13], answer[14]) = (0x21, 0x80, VIBRATION);
        assert!(switch_did(&answer, VIBRATION) && !switch_did(&answer, 0x03) && !switch_did(&answer[..14], VIBRATION));
        answer[13] = 0;
        assert!(!switch_did(&answer, VIBRATION));
    }
    /// Two numbers of 12 bits as the controller packs them.
    fn packed(x: u16, y: u16) -> [u8; 3] {
        [x as u8, (x >> 8) as u8 | (y << 4) as u8, (y >> 4) as u8]
    }
    #[test]
    fn a_switch_controller_on_a_cable_has_another_report() {
        let mut r = vec![0; 64];
        (r[0], r[3], r[4], r[5]) = (0x30, 0x04 | 0x40, 0x02 | 0x08, 0x02 | 0x80);
        r[6..9].copy_from_slice(&packed(2048, 4000));
        r[9..12].copy_from_slice(&packed(100, 2048));
        let held = read(Kind::Switch, false, &r).unwrap();
        assert_eq!(pressed(&held), [0, 5, 6, 9, 10, 12], "B, R, ZL, Plus, the left stick and up");
        assert_eq!(held.axes, [0., -1., -1., 0.], "up is negative, as everywhere");
        // Home, Capture and the inner buttons of a Joy-Con are not in the layout.
        (r[3], r[4], r[5]) = (0x30, 0x30, 0x30);
        assert_eq!(read(Kind::Switch, false, &r).unwrap().buttons, [0.; 16]);
        assert_eq!(read(Kind::Switch, false, &r[..11]), None);
        assert_eq!(read(Kind::Switch, false, &[0x81, 0x02]), None);
    }
    #[test]
    fn the_sticks_are_measured_by_the_factory_and_by_the_player() {
        let factory = [packed(1400, 1300), packed(2000, 2100), packed(1500, 1200), packed(1900, 2200), packed(1000, 1100), packed(1600, 1700)].concat();
        let mut sticks = Sticks::default();
        sticks.learn(FACTORY, &factory);
        let span = |low: f64, rest: f64, high: f64| Span { low, rest, high };
        assert_eq!(sticks.0, [[span(500., 2000., 3400.), span(900., 2100., 3400.)], [span(900., 1900., 3500.), span(1100., 2200., 3900.)]]);
        assert_eq!([500, 1250, 2000, 2700, 3400, 4095].map(|v| sticks.0[0][0].level(v)), [-1., -0.5, 0., 0.5, 1., 1.]);
        // The player measured only the right one.
        let before = sticks.clone();
        let player = [&[0xff; 11][..], &[0xb2, 0xa1], &packed(2000, 2000), &packed(1000, 1000), &packed(1000, 1000)].concat();
        sticks.learn(PLAYER, &player);
        assert_eq!((sticks.0[0], sticks.0[1]), (before.0[0], [span(1000., 2000., 3000.); 2]));
        // Memory that was never written, and an answer that is too short.
        for (place, values) in [(FACTORY, vec![0xff; 18]), (FACTORY, vec![0; 18]), (PLAYER, vec![0xff; 22]), (FACTORY, vec![1; 17])] {
            let before = sticks.clone();
            sticks.learn(place, &values);
            assert_eq!(sticks, before);
        }
    }
    #[test]
    fn the_memory_answers_for_the_place_that_was_asked() {
        assert_eq!(switch_memory(FACTORY), [0x3d, 0x60, 0, 0, 18]);
        let mut r = [0; 64];
        (r[0], r[13], r[14]) = (0x21, 0x90, MEMORY);
        r[15..20].copy_from_slice(&[0x3d, 0x60, 0, 0, 18]);
        r[20..38].fill(7);
        assert_eq!(switch_remembers(&r, FACTORY), Some(&[7; 18][..]));
        assert_eq!(switch_remembers(&r, PLAYER), None);
        assert_eq!(switch_remembers(&r[..30], FACTORY), None);
    }
}
