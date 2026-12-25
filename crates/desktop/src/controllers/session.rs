//! The conversation with one PlayStation or Switch controller: what to send
//! next, and what its answers mean. It touches no device, so the tests run it
//! without one. `hid` carries the reports.
use super::reports::{self, Address, Held, Kind, Motors, Sticks};
use std::time::{Duration, Instant};

const MS: Duration = Duration::from_millis(1);
/// Attempts in a row before a controller counts as one without motors, and how
/// often an order is said that gets no answer.
const TRIES: u32 = 3;
/// After so long without a report nothing counts as held any more. SDL takes a
/// PlayStation controller for lost after the same time.
const SILENCE: Duration = Duration::from_millis(500);
/// So many reports without news show that a controller sends them all the time.
/// Some send only what changes, and with those silence means nothing.
const REPEATS: u32 = 50;
/// So many wrong checksums without a right one show that this controller counts
/// them in another way. That is about a fifth of a second.
const STRANGE: u32 = 50;

pub struct Session {
    kind: Kind,
    bluetooth: bool,
    /// Another program lets this one only read.
    writes: bool,
    held: Option<Held>,
    /// The number of the last report, when it came, and how many had no news.
    number: u8,
    heard: Option<Instant>,
    repeats: u32,
    /// One of its checksums was right, and how many were wrong until then.
    sealed: bool,
    wrong: u32,
    /// Its address, if it has to be asked for that by a report.
    who: Option<Address>,
    sticks: Sticks,
    /// Its memory was asked how the sticks were measured.
    measured: bool,
    /// What the game asked for, and when it ends.
    wanted: Option<(Motors, Instant)>,
    /// What the controller was told last, and when.
    told: Motors,
    sent: Option<Instant>,
    /// The levels in the report that is on its way.
    sending: Motors,
    failed: u32,
    /// What a Switch controller has yet to be told, or to confirm.
    orders: Vec<Order>,
    vibrates: bool,
    count: u8,
    /// It must be told that this program lets go of it.
    bye: bool,
}
enum Say {
    /// Over a cable, and whether it answers.
    Cable(u8, bool),
    Order(u8, Vec<u8>),
    Memory((u32, u8)),
}
struct Order {
    say: Say,
    tries: u32,
    most: u32,
    /// When to give up waiting for the answer.
    until: Option<Instant>,
}

impl Session {
    pub fn new(kind: Kind, bluetooth: bool, writes: bool) -> Self {
        let mut new = Self {
            kind,
            bluetooth,
            writes,
            held: None,
            number: 0,
            heard: None,
            repeats: 0,
            sealed: false,
            wrong: 0,
            who: None,
            sticks: Sticks::default(),
            measured: false,
            wanted: None,
            told: Motors::default(),
            sent: None,
            sending: Motors::default(),
            failed: 0,
            orders: vec![],
            vibrates: false,
            count: 0,
            bye: false,
        };
        if new.on_cable() && writes {
            // dekuNukem's, SDL's and Chromium's order: hello, the fast speed,
            // hello again at that speed, and stay with the cable. One that was
            // only just plugged in needs a moment for the first.
            new.say(Say::Cable(0x02, true), 20);
            // Then who it is, because it may be connected over Bluetooth too.
            new.say(Say::Cable(reports::STATUS, true), TRIES);
            new.say(Say::Cable(0x03, true), TRIES);
            new.say(Say::Cable(0x02, true), TRIES);
            new.say(Say::Cable(0x04, false), 1);
            new.say(Say::Order(reports::REPORTS, vec![0x30]), TRIES);
            // The lights run until somebody says which player this is.
            new.say(Say::Order(reports::LIGHTS, vec![1]), TRIES);
        }
        new
    }
    /// A Switch controller on a cable, which says nothing until it is asked.
    fn on_cable(&self) -> bool {
        self.kind == Kind::Switch && !self.bluetooth
    }
    /// Whether the game should know of this controller.
    pub fn here(&self) -> bool {
        !self.on_cable() || self.held.is_some() && !(self.rumbles() && self.orders.iter().any(|o| matches!(o.say, Say::Cable(reports::STATUS, _))))
    }
    pub fn who(&self) -> Option<Address> {
        self.who
    }
    /// What is held, once the controller has said so.
    pub fn held(&self) -> Option<&Held> {
        self.held.as_ref()
    }
    pub fn rumbles(&self) -> bool {
        self.writes && self.failed < TRIES
    }
    /// It was asked for its buttons in vain.
    pub fn silent(&self) -> bool {
        self.held.is_none() && self.on_cable() && (self.orders.is_empty() || !self.rumbles())
    }
    /// The controller sent a report.
    pub fn report(&mut self, r: &[u8], now: Instant) {
        match reports::whole(self.kind, self.bluetooth, r) {
            Some(true) => self.sealed = true,
            Some(false) => {
                self.wrong = self.wrong.saturating_add(1);
                // What is held stays so, but no longer than `SILENCE`.
                if self.sealed || self.wrong <= STRANGE {
                    return;
                }
            }
            None => {}
        }
        if let Some(held) = reports::read(self.kind, self.bluetooth, &self.sticks, r) {
            // The answers of a Switch controller come among its other reports.
            let number = if r[0] == 0x21 { 0x30 } else { r[0] };
            if number != self.number {
                (self.number, self.repeats) = (number, 0);
            } else if self.held.as_ref() == Some(&held) {
                self.repeats = self.repeats.saturating_add(1);
            }
            (self.held, self.heard) = (Some(held), Some(now));
        }
        if self.kind != Kind::Switch {
            return;
        }
        // The long report has the bare numbers of the sticks.
        if r.first() == Some(&0x30) && !std::mem::replace(&mut self.measured, true) {
            self.say(Say::Memory(reports::FACTORY), TRIES);
            self.say(Say::Memory(reports::PLAYER), TRIES);
        }
        let did = match self.orders.first().map(|o| &o.say) {
            Some(Say::Cable(word, _)) => {
                self.who = self.who.or(reports::switch_address(r));
                reports::switch_cable_did(r, *word)
            }
            Some(Say::Order(number, _)) => reports::switch_did(r, *number),
            Some(Say::Memory(place)) => reports::switch_remembers(r, *place).map(|values| self.sticks.learn(*place, values)).is_some(),
            None => false,
        };
        if did {
            self.orders.remove(0);
        }
    }
    /// How long until silence means that nothing is held. Nothing if it never does.
    pub fn falls_silent(&self, now: Instant) -> Option<Duration> {
        let holds = self.repeats >= REPEATS && self.held.as_ref().is_some_and(|h| *h != Held::default());
        Some((self.heard.filter(|_| holds)? + SILENCE).saturating_duration_since(now))
    }
    /// Let go of everything if the controller has said nothing for too long.
    pub fn hush(&mut self, now: Instant) {
        if self.falls_silent(now).is_some_and(|d| d.is_zero()) {
            self.held = Some(Held::default());
        }
    }
    /// Turn the motors for a time. The newest request counts.
    pub fn pulse(&mut self, motors: Motors, ms: u32, now: Instant) {
        if self.rumbles() {
            self.wanted = Some((motors, now + ms * MS));
        }
    }
    pub fn still(&mut self) {
        self.wanted = None;
    }
    /// This program lets go of the controller.
    pub fn leave(&mut self) {
        self.still();
        self.orders.clear();
        self.bye = self.on_cable() && self.held.is_some();
    }
    fn level(&self, now: Instant) -> Motors {
        self.wanted.filter(|(_, end)| now < *end).map_or(Motors::default(), |(motors, _)| motors)
    }
    /// The shortest time between two reports, and after how long a level is
    /// repeated. A Switch controller stops by itself without new reports, and
    /// SDL found that more than one in 30 ms can end its connection. For the
    /// others nobody says how long they go on.
    fn pace(&self) -> [Duration; 2] {
        if self.kind == Kind::Switch { [30 * MS, 50 * MS] } else { [10 * MS, 1000 * MS] }
    }
    /// When the motors need the next report, if they need one.
    fn motors_due(&self, now: Instant) -> Option<Instant> {
        // Over Bluetooth the first report makes a PlayStation controller send
        // longer ones from then on. So it gets none before this program has
        // proved that it can read this controller.
        if !self.rumbles() || self.held.is_none() {
            return None;
        }
        let level = self.level(now);
        let ends = self.wanted.map(|(_, end)| end).filter(|end| now < *end);
        let [gap, repeat] = self.pace();
        // A report that failed is tried again, but not at once.
        let gap = if self.failed > 0 { 250 * MS } else { gap };
        let after = |wait: Duration| self.sent.map_or(now, |sent| sent + wait);
        if level != self.told {
            Some(after(gap))
        } else if level.still() {
            None
        } else {
            Some(ends.map_or(after(repeat), |end| end.min(after(repeat))).max(after(gap)))
        }
    }
    /// How long nothing needs to be sent, or nothing at all.
    pub fn due(&self, now: Instant) -> Option<Duration> {
        if !self.rumbles() {
            return None;
        }
        let order = self.orders.first().map(|o| o.until.unwrap_or(now));
        let at = order.or_else(|| self.motors_due(now)).or(self.bye.then_some(now))?;
        Some(at.saturating_duration_since(now).max(MS))
    }
    /// The report to send now, if there is one. The last one must have
    /// ended before, as `written` says.
    pub fn next(&mut self, now: Instant) -> Option<Vec<u8>> {
        if !self.rumbles() {
            return None;
        }
        if self.orders.first().is_some_and(|o| o.until.is_some_and(|until| until <= now) && o.tries >= o.most) {
            // It may do it without saying so.
            self.orders.remove(0);
        }
        self.wanted = self.wanted.filter(|(_, end)| now < *end);
        let motors = self.level(now);
        if let Some(order) = self.orders.first_mut() {
            if order.until.is_some_and(|until| now < until) {
                return None;
            }
            order.tries += 1;
            order.until = Some(now + 100 * MS);
            self.sending = self.told;
            let (number, values) = match &order.say {
                Say::Cable(word, answers) => {
                    let report = reports::switch_cable(*word);
                    if !answers {
                        self.orders.remove(0);
                    }
                    return Some(report);
                }
                Say::Order(number, values) => (*number, values.clone()),
                Say::Memory(place) => (reports::MEMORY, reports::switch_memory(*place)),
            };
            self.count = self.count.wrapping_add(1);
            return Some(reports::switch_order(self.count, self.told, number, &values));
        }
        if self.motors_due(now).is_none_or(|at| now < at) {
            // It may look for its console again.
            let bye = self.told.still() && std::mem::take(&mut self.bye);
            self.sending = self.told;
            return bye.then(|| reports::switch_cable(0x05));
        }
        if self.kind != Kind::Switch {
            self.sending = motors;
            return Some(reports::sony_rumble(self.kind, self.bluetooth, motors));
        }
        if !std::mem::replace(&mut self.vibrates, true) {
            self.say(Say::Order(reports::VIBRATION, vec![1]), TRIES);
            return self.next(now);
        }
        self.sending = motors;
        self.count = self.count.wrapping_add(1);
        Some(reports::switch_rumble(self.count, motors))
    }
    fn say(&mut self, say: Say, most: u32) {
        self.orders.push(Order { say, tries: 0, most, until: None });
    }
    /// The last report from `next` arrived or was refused.
    pub fn written(&mut self, arrived: bool, now: Instant) {
        self.sent = Some(now);
        if arrived {
            self.failed = 0;
            self.told = self.sending;
        } else {
            self.failed += 1;
        }
    }
    /// Whether the motors stand still and nothing is left to say.
    pub fn done(&self) -> bool {
        !self.rumbles() || self.told.still() && self.wanted.is_none() && !self.bye
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: Motors = Motors { strong: 1., weak: 0.5 };
    /// A controller that has said that nothing is held.
    fn session(kind: Kind, bluetooth: bool) -> Session {
        let now = Instant::now();
        let mut s = Session::new(kind, bluetooth, true);
        match (kind, bluetooth) {
            (Kind::Switch, _) => s.report(&[0x3f, 0, 0, 8, 0, 0x80, 0, 0x80, 0, 0x80, 0, 0x80], now),
            (_, true) => s.report(&[0x01, 0x80, 0x80, 0x80, 0x80, 8, 0, 0, 0, 0], now),
            _ => s.report(&[&[0x01, 0x80, 0x80, 0x80, 0x80, 0, 0, 0, 8][..], &[8; 55]].concat(), now),
        }
        assert!(s.held().is_some());
        s
    }
    /// Let `ms` pass and collect what is sent and when.
    fn run(s: &mut Session, from: Instant, ms: u32, accepts: impl Fn(u32) -> bool) -> Vec<(u32, Vec<u8>)> {
        let mut out = vec![];
        for at in 0..ms {
            let now = from + at * MS;
            if let Some(r) = s.next(now) {
                s.written(accepts(at), now);
                out.push((at, r));
            }
        }
        out
    }

    #[test]
    fn nothing_is_sent_until_a_game_rumbles() {
        let now = Instant::now();
        for kind in [Kind::Ps4, Kind::Ps5, Kind::Switch] {
            for bluetooth in [false, true] {
                // This one has to be asked for its buttons. See below.
                if (kind, bluetooth) == (Kind::Switch, false) {
                    continue;
                }
                let mut s = session(kind, bluetooth);
                assert!(run(&mut s, now, 5000, |_| true).is_empty() && s.due(now).is_none() && s.done());
                // Nor when a cue asks for nothing.
                s.pulse(Motors::default(), 100, now);
                assert!(run(&mut s, now, 200, |_| true).is_empty());
            }
        }
    }
    #[test]
    fn a_pulse_starts_at_once_and_ends_on_time() {
        let now = Instant::now();
        let mut s = session(Kind::Ps5, false);
        s.pulse(FULL, 300, now);
        assert!(!s.done());
        let sent = run(&mut s, now, 1000, |_| true);
        assert_eq!(sent, [(0, reports::sony_rumble(Kind::Ps5, false, FULL)), (300, reports::sony_rumble(Kind::Ps5, false, Motors::default()))]);
        assert!(s.done());
        // A long one is said again, a new one replaces it, and `still` ends it.
        let now = now + 1000 * MS;
        s.pulse(FULL, 5000, now);
        assert_eq!(run(&mut s, now, 1500, |_| true).iter().map(|(at, _)| *at).collect::<Vec<_>>(), [0, 1000]);
        let now = now + 1500 * MS;
        s.pulse(Motors { strong: 0., weak: 1. }, 100, now);
        s.pulse(Motors { strong: 0., weak: 0.4 }, 100, now);
        assert_eq!(run(&mut s, now, 50, |_| true), [(0, reports::sony_rumble(Kind::Ps5, false, Motors { strong: 0., weak: 0.4 }))]);
        s.still();
        assert_eq!(run(&mut s, now + 50 * MS, 50, |_| true), [(0, reports::sony_rumble(Kind::Ps5, false, Motors::default()))]);
        assert!(s.done());
    }
    #[test]
    fn a_switch_controller_is_told_to_vibrate_and_then_kept_going() {
        let now = Instant::now();
        let mut s = session(Kind::Switch, true);
        s.pulse(FULL, 200, now);
        let order = s.next(now).unwrap();
        assert_eq!((order[0], order[10], order[11]), (0x01, 0x48, 1));
        s.written(true, now);
        assert_eq!(s.next(now + 20 * MS), None, "it has not answered");
        let mut answer = [0; 49];
        (answer[0], answer[13], answer[14]) = (0x21, 0x80, 0x48);
        s.report(&answer, now);
        assert!(s.held().is_some(), "an answer is no button");
        let sent = run(&mut s, now + 30 * MS, 400, |_| true);
        assert_eq!(sent.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [0, 50, 100, 150, 180]);
        assert!(sent.iter().all(|(_, r)| r[0] == 0x10));
        assert_eq!(sent.iter().map(|(_, r)| r[1]).collect::<Vec<_>>(), [2, 3, 4, 5, 6]);
        assert_eq!(sent[4].1[2..], reports::switch_rumble(0, Motors::default())[2..]);
        // The second pulse needs no order, and one that never answers is not waited for.
        s.pulse(FULL, 60, now + 500 * MS);
        assert_eq!(s.next(now + 500 * MS).unwrap()[0], 0x10);
        let mut silent = session(Kind::Switch, true);
        silent.pulse(FULL, 1000, now);
        let sent = run(&mut silent, now, 400, |_| true);
        assert_eq!(sent.iter().take(4).map(|(at, r)| (*at, r[0])).collect::<Vec<_>>(), [(0, 0x01), (100, 0x01), (200, 0x01), (300, 0x10)]);
    }
    #[test]
    fn a_controller_that_refuses_is_left_alone() {
        let now = Instant::now();
        for kind in [Kind::Ps4, Kind::Switch] {
            let mut s = session(kind, true);
            s.pulse(FULL, 5000, now);
            let sent = run(&mut s, now, 5000, |_| false);
            assert_eq!(sent.len(), 3);
            assert!(!s.rumbles() && s.done() && s.due(now).is_none());
            // It still plays.
            assert!(s.held().is_some());
            s.pulse(FULL, 100, now);
            assert!(run(&mut s, now, 200, |_| true).is_empty());
        }
        // One failure is no more than a delay. The motors must not run on.
        let mut s = session(Kind::Ps4, false);
        s.pulse(FULL, 100, now);
        let sent = run(&mut s, now, 1000, |at| !(100..=200).contains(&at));
        assert_eq!(sent.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [0, 100, 350]);
        assert_eq!(sent[2].1, reports::sony_rumble(Kind::Ps4, false, Motors::default()));
        assert!(s.rumbles() && s.done());
    }
    #[test]
    fn nothing_is_sent_to_one_that_cannot_be_read_or_written() {
        let now = Instant::now();
        let mut unread = Session::new(Kind::Ps5, true, true);
        unread.pulse(FULL, 500, now);
        assert!(run(&mut unread, now, 300, |_| true).is_empty());
        let mut locked = Session::new(Kind::Ps5, true, false);
        locked.report(&[0x01, 0x80, 0x80, 0x80, 0x80, 8, 0, 0, 0, 0], now);
        locked.pulse(FULL, 500, now);
        assert!(run(&mut locked, now, 300, |_| true).is_empty() && !locked.rumbles());
    }
    /// The long report of a DualSense over Bluetooth.
    fn long(cross: bool) -> Vec<u8> {
        let mut r = vec![0; 78];
        (r[0], r[2], r[3], r[4], r[5], r[9]) = (0x31, 0x80, 0x80, 0x80, 0x80, 8 | if cross { 0x20 } else { 0 });
        let sum = reports::seal(0xa1, &r[..74]);
        r[74..].copy_from_slice(&sum);
        r
    }
    fn cross(s: &Session) -> bool {
        s.held().unwrap().buttons[0] == 1.
    }
    #[test]
    fn a_damaged_report_neither_presses_nor_lets_go() {
        let now = Instant::now();
        let mut s = session(Kind::Ps5, true);
        // Damaged before the first good one.
        let mut bad = long(true);
        bad[20] ^= 1;
        for _ in 0..STRANGE {
            s.report(&bad, now);
        }
        assert!(!cross(&s));
        s.report(&long(true), now);
        let mut bad = long(false);
        bad[20] ^= 1;
        for i in 0..1000 {
            s.report(&bad, now);
            s.report(&long(false)[..i % 78], now);
        }
        assert!(cross(&s));
        s.report(&long(false), now);
        assert!(!cross(&s));
        // One that never has a checksum as described is read all the same.
        let mut s = session(Kind::Ps5, true);
        let mut other = long(true);
        other[74] ^= 0xff;
        for i in 0..=STRANGE {
            assert!(!cross(&s), "{i}");
            s.report(&other, now);
        }
        assert!(cross(&s));
        let mut short = other;
        short[9] = 8;
        s.report(&short[..77], now);
        assert!(cross(&s), "but not when it is cut off");
    }
    #[test]
    fn noise_is_no_press() {
        let now = Instant::now();
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut byte = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 32) as u8
        };
        for (kind, number) in [(Kind::Ps5, 0x31), (Kind::Ps4, 0x11)] {
            let mut s = session(kind, true);
            s.sealed = true;
            let before = s.held().cloned();
            for i in 0..20_000 {
                let mut r: Vec<u8> = (0..i % 100).map(|_| byte()).collect();
                if let Some(first) = r.first_mut() {
                    *first = number;
                }
                s.report(&r, now);
            }
            assert_eq!(s.held().cloned(), before);
        }
        // Without a checksum noise can look like a press. It must not do more.
        for kind in [Kind::Ps4, Kind::Ps5, Kind::Switch] {
            for bluetooth in [false, true] {
                let mut s = Session::new(kind, bluetooth, true);
                for i in 0..20_000 {
                    let r: Vec<u8> = (0..i % 100).map(|_| byte()).collect();
                    s.report(&r, now);
                    if let Some(h) = s.held() {
                        assert!(h.buttons.iter().all(|b| (0. ..=1.).contains(b)) && h.axes.iter().all(|a| (-1. ..=1.).contains(a)));
                    }
                }
            }
        }
    }
    #[test]
    fn a_silent_controller_holds_nothing() {
        let now = Instant::now();
        let mut s = session(Kind::Ps5, true);
        // One that sends all the time, every 4 ms.
        for i in 0..100 {
            s.report(&long(true), now + i * 4 * MS);
        }
        let last = now + 396 * MS;
        s.hush(last + 499 * MS);
        assert!(cross(&s) && s.falls_silent(last) == Some(SILENCE));
        // Damaged reports are no sign of life.
        let mut bad = long(true);
        bad[9] ^= 1;
        s.report(&bad, last + 499 * MS);
        s.hush(last + 500 * MS);
        assert!(s.held() == Some(&Held::default()) && s.falls_silent(last).is_none());
        s.report(&long(true), last + 900 * MS);
        assert!(cross(&s), "it is back");
        // One that says only what changes may hold a button as long as it likes.
        let mut s = session(Kind::Switch, true);
        for i in 0..200 {
            s.report(&[0x3f, i % 2, 0, 8, 0, 0x80, 0, 0x80, 0, 0x80, 0, 0x80], now);
        }
        s.hush(now + 60_000 * MS);
        assert!(cross(&s) && s.falls_silent(now).is_none());
    }
    #[test]
    fn the_long_report_takes_over_from_the_short_one() {
        let now = Instant::now();
        let mut s = session(Kind::Ps5, true);
        s.report(&long(true), now);
        assert_eq!(s.held().unwrap().buttons[0], 1.);
    }
    /// A Switch controller on a cable that answers like the descriptions say.
    fn answer(r: &[u8]) -> Option<Vec<u8>> {
        let mut out = vec![0; 64];
        match r[0] {
            0x80 if r[1] != 0x04 => {
                (out[0], out[1]) = (0x81, r[1]);
                if r[1] == reports::STATUS {
                    out[3..10].copy_from_slice(&[0x03, 6, 5, 4, 3, 2, 1]);
                }
            }
            0x01 => {
                // The sticks at 2,000 of 4,095, as in every report.
                out[6..12].copy_from_slice(&[0xd0, 0x07, 0x7d, 0xd0, 0x07, 0x7d]);
                (out[0], out[13], out[14]) = (0x21, 0x80, r[10]);
                if r[10] == reports::MEMORY {
                    out[15..20].copy_from_slice(&r[11..16]);
                    // The factory measured 2,000 at rest and 1,000 to each side.
                    let block = [[0xe8, 0x83, 0x3e], [0xd0, 0x07, 0x7d], [0xe8, 0x83, 0x3e], [0xd0, 0x07, 0x7d], [0xe8, 0x83, 0x3e], [0xe8, 0x83, 0x3e]].concat();
                    out[20..38].copy_from_slice(&if r[11] == 0x3d { block } else { vec![0xff; 18] });
                }
            }
            _ => return None,
        }
        Some(out)
    }
    #[test]
    fn a_switch_controller_on_a_cable_is_talked_into_it() {
        let now = Instant::now();
        let mut s = Session::new(Kind::Switch, false, true);
        assert!(!s.here() && !s.silent(), "it has not said anything yet");
        let mut said = vec![];
        let mut long = [0; 64];
        long[0] = 0x30;
        long[6..12].copy_from_slice(&[0xd0, 0x07, 0x7d, 0xb8, 0x8b, 0xbb]);
        for at in 0..100 {
            let now = now + at * MS;
            while let Some(r) = s.next(now) {
                s.written(true, now);
                if let Some(answer) = answer(&r) {
                    s.report(&answer, now);
                }
                said.push(if r[0] == 0x80 { (r[0], r[1]) } else { (r[0], r[10]) });
            }
            if at >= 10 {
                s.report(&long, now);
            }
        }
        let cable = [(0x80, 0x02), (0x80, 0x01), (0x80, 0x03), (0x80, 0x02), (0x80, 0x04)];
        assert_eq!(said, [&cable[..], &[(0x01, 0x03), (0x01, 0x30), (0x01, 0x10), (0x01, 0x10)]].concat());
        assert!(s.here() && s.due(now).is_none() && s.who() == Some([1, 2, 3, 4, 5, 6]));
        // The right stick is at 3,000 both ways, which is its end up and to the right.
        assert_eq!(s.held().unwrap().axes, [0., 0., 1., -1.]);
        // It gets its rumble, and in the end the leave to go.
        let now = now + 200 * MS;
        s.pulse(FULL, 5000, now);
        assert_eq!(s.next(now).unwrap()[10], 0x48);
        s.written(true, now);
        let mut did = [0; 64];
        (did[0], did[13], did[14]) = (0x21, 0x80, 0x48);
        s.report(&did, now);
        assert_eq!(run(&mut s, now + 30 * MS, 40, |_| true).len(), 1);
        s.leave();
        assert!(!s.done());
        let sent = run(&mut s, now + 70 * MS, 100, |_| true);
        assert_eq!(sent.iter().map(|(_, r)| r[0]).collect::<Vec<_>>(), [0x10, 0x80]);
        assert_eq!((sent[1].1.clone(), s.done()), (vec![0x80, 0x05], true));
    }
    #[test]
    fn one_that_never_answers_stays_unknown_to_the_game() {
        let now = Instant::now();
        let mut s = Session::new(Kind::Switch, false, true);
        let sent = run(&mut s, now, 10_000, |_| true);
        assert!(s.silent() && s.due(now + 10_000 * MS).is_none(), "it is not asked for ever");
        assert!(sent.len() < 40 && sent.last().unwrap().0 < 4000);
        s.leave();
        assert!(s.done(), "nor told goodbye");
        // Another program has already done all this.
        let mut long = [0; 64];
        long[0] = 0x30;
        s.report(&long, now);
        assert!(s.here() && !s.silent());
        // It waits to be asked who it is.
        let mut s = Session::new(Kind::Switch, false, true);
        s.report(&long, now);
        assert!(!s.here());
        run(&mut s, now, 3000, |_| true);
        assert!(s.here() && s.who().is_none());
        // One that takes no report at all.
        let mut s = Session::new(Kind::Switch, false, true);
        assert_eq!(run(&mut s, now, 5000, |_| false).len(), 3);
        assert!(s.silent());
    }
}
