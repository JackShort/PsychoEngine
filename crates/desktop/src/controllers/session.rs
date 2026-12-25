//! The conversation with one PlayStation or Switch controller: what to send
//! next, and what its answers mean. It touches no device, so the tests run it
//! without one. `hid` carries the reports.
use super::reports::{self, Held, Kind, Motors};
use std::time::{Duration, Instant};

const MS: Duration = Duration::from_millis(1);
/// Attempts in a row before a controller counts as one without motors.
const TRIES: u32 = 3;

pub struct Session {
    kind: Kind,
    bluetooth: bool,
    /// Another program lets this one only read.
    writes: bool,
    held: Option<Held>,
    /// What the game asked for, and when it ends.
    wanted: Option<(Motors, Instant)>,
    /// What the controller was told last, and when.
    told: Motors,
    sent: Option<Instant>,
    /// The levels in the report that is on its way.
    sending: Motors,
    failed: u32,
    /// Orders that a Switch controller has yet to confirm.
    orders: Vec<Order>,
    vibrates: bool,
    count: u8,
}
struct Order {
    number: u8,
    values: Vec<u8>,
    tries: u32,
    /// When to give up waiting for the answer.
    until: Option<Instant>,
}

impl Session {
    pub fn new(kind: Kind, bluetooth: bool, writes: bool) -> Self {
        Self {
            kind,
            bluetooth,
            writes,
            held: None,
            wanted: None,
            told: Motors::default(),
            sent: None,
            sending: Motors::default(),
            failed: 0,
            orders: vec![],
            vibrates: false,
            count: 0,
        }
    }
    /// What is held, once the controller has said so.
    pub fn held(&self) -> Option<&Held> {
        self.held.as_ref()
    }
    pub fn rumbles(&self) -> bool {
        self.writes && self.failed < TRIES
    }
    /// The controller sent a report.
    pub fn report(&mut self, r: &[u8]) {
        if let Some(held) = reports::read(self.kind, self.bluetooth, r) {
            self.held = Some(held);
        }
        if self.kind == Kind::Switch && self.orders.first().is_some_and(|o| reports::switch_did(r, o.number)) {
            self.orders.remove(0);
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
        let at = order.or_else(|| self.motors_due(now))?;
        Some(at.saturating_duration_since(now).max(MS))
    }
    /// The report to send now, if there is one. The last one must have
    /// ended before, as `written` says.
    pub fn next(&mut self, now: Instant) -> Option<Vec<u8>> {
        if !self.rumbles() {
            return None;
        }
        if self.orders.first().is_some_and(|o| o.until.is_some_and(|until| until <= now) && o.tries >= TRIES) {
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
            self.count = self.count.wrapping_add(1);
            return Some(reports::switch_order(self.count, self.told, order.number, &order.values));
        }
        if self.motors_due(now).is_none_or(|at| now < at) {
            return None;
        }
        if self.kind != Kind::Switch {
            self.sending = motors;
            return Some(reports::sony_rumble(self.kind, self.bluetooth, motors));
        }
        if !std::mem::replace(&mut self.vibrates, true) {
            self.order(reports::VIBRATION, &[1]);
            return self.next(now);
        }
        self.sending = motors;
        self.count = self.count.wrapping_add(1);
        Some(reports::switch_rumble(self.count, motors))
    }
    fn order(&mut self, number: u8, values: &[u8]) {
        self.orders.push(Order { number, values: values.to_vec(), tries: 0, until: None });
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
        !self.rumbles() || self.told.still() && self.wanted.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: Motors = Motors { strong: 1., weak: 0.5 };
    /// A controller that has said that nothing is held.
    fn session(kind: Kind, bluetooth: bool) -> Session {
        let mut s = Session::new(kind, bluetooth, true);
        match (kind, bluetooth) {
            (Kind::Switch, _) => s.report(&[0x3f, 0, 0, 8, 0, 0x80, 0, 0x80, 0, 0x80, 0, 0x80]),
            (_, true) => s.report(&[0x01, 0x80, 0x80, 0x80, 0x80, 8, 0, 0, 0, 0]),
            _ => s.report(&[&[0x01, 0x80, 0x80, 0x80, 0x80, 0, 0, 0, 8][..], &[8; 55]].concat()),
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
        s.report(&answer);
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
        locked.report(&[0x01, 0x80, 0x80, 0x80, 0x80, 8, 0, 0, 0, 0]);
        locked.pulse(FULL, 500, now);
        assert!(run(&mut locked, now, 300, |_| true).is_empty() && !locked.rumbles());
    }
    #[test]
    fn the_long_report_takes_over_from_the_short_one() {
        let mut s = session(Kind::Ps5, true);
        let mut long = [0; 78];
        (long[0], long[2], long[3], long[4], long[5], long[9]) = (0x31, 0x80, 0x80, 0x80, 0x80, 0x20 | 8);
        s.report(&long);
        assert_eq!(s.held().unwrap().buttons[0], 1.);
    }
}
