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

/// Read one input report. Nothing for those that say something else.
pub fn read(kind: Kind, bluetooth: bool, r: &[u8]) -> Option<Held> {
    match (kind, r.first()?) {
        // Over a cable both models use number 1, each with its own order.
        (Kind::Ps5, 0x01) if !bluetooth => sony(r.get(1..)?, 4, 7),
        (Kind::Ps4, 0x01) if !bluetooth => sony(r.get(1..)?, 7, 4),
        // Over Bluetooth they start with a short one, which has one order for
        // both. A controller that got an output report sends the long one.
        (Kind::Ps4 | Kind::Ps5, 0x01) => sony(r.get(1..)?, 7, 4),
        (Kind::Ps5, 0x31) if bluetooth => sony(r.get(2..)?, 4, 7),
        (Kind::Ps4, 0x11..=0x19) if bluetooth && r.get(1)? & 0x80 != 0 => sony(r.get(3..)?, 7, 4),
        (Kind::Switch, 0x3f) => switch_short(r),
        _ => None,
    }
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
/// The order of the first eight buttons is SDL's and that of the public
/// SDL_GameControllerDB. dekuNukem's table gives them for a single Joy-Con.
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
        // SDL halves the levels in this way, because they come out twice as
        // strong as on an Xbox controller.
        (r[start + 2], r[start + 3]) = (weak / 2, strong / 2);
        if bluetooth {
            r[2] = 0x10;
        }
    } else {
        r[start] = 0x01;
        (r[start + 3], r[start + 4]) = (weak, strong);
        if bluetooth {
            // The report has a checksum, and the controller answers every 4 ms.
            r[1] = 0xc0 | 4;
        }
    }
    if bluetooth {
        let end = r.len() - 4;
        // Bluetooth's own first byte of an output report counts, though it is not in `r`.
        let sum = checksum([&[0xa2], &r[..end]]);
        r[end..].copy_from_slice(&sum.to_le_bytes());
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
    // Together they stay within what one tone may have. dekuNukem and SDL both
    // warn that more can damage the motors.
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
/// The orders used here.
pub const VIBRATION: u8 = 0x48;
/// Whether this report says that a Switch controller did as it was told.
pub fn switch_did(r: &[u8], order: u8) -> bool {
    r.len() > 14 && r[0] == 0x21 && r[13] & 0x80 != 0 && r[14] == order
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for (bluetooth, rest) in [(false, vec![0x01, 0x7e, 0x81, 0x84, 0x84, 0, 0, 0x4b, 0x08, 0, 0]), (true, vec![0x01, 0x7d, 0x7e, 0x83, 0x82, 0x08, 0, 0, 0, 0])] {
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
        for len in 0..10 {
            assert_eq!(read(Kind::Ps4, true, &cable[..len]), None);
            assert_eq!(read(Kind::Ps5, true, &[&[0x31][..], &[0; 9]].concat()[..len]), None);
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
}
