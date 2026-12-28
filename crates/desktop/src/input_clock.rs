//! Position a desktop press in the tick the player saw. Frame pacing and
//! renderer telemetry have different launch origins. Measure the interval
//! between two instants so startup work cannot shift the input phase.
use std::time::Instant;

#[derive(Default)]
pub(crate) struct InputClock {
    frame: Option<(Instant, f64)>,
}

impl InputClock {
    pub(crate) fn presented(&mut self, began: Instant, alpha: f64, playing: bool) {
        self.frame = playing.then_some((began, alpha));
    }

    pub(crate) fn at(&self, event: Instant) -> Option<f64> {
        let (began, alpha) = self.frame?;
        let elapsed = event.saturating_duration_since(began).as_secs_f64();
        Some((alpha + elapsed * 60.).clamp(0., 0.999))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn presses_use_the_presented_phase_across_a_slow_launch() {
        let start = Instant::now();
        let picture = start + Duration::from_secs(7);
        let mut clock = InputClock::default();
        assert_eq!(clock.at(start), None);
        clock.presented(picture, 0.25, true);
        assert_eq!(clock.at(picture), Some(0.25));
        assert_eq!(clock.at(picture + Duration::from_millis(5)), Some(0.55));
        assert_eq!(clock.at(picture + Duration::from_millis(120)), Some(0.999));
        clock.presented(picture + Duration::from_millis(130), 1., false);
        assert_eq!(clock.at(picture + Duration::from_millis(140)), None);
    }

    #[test]
    fn a_new_picture_replaces_the_old_input_phase() {
        let start = Instant::now();
        let mut clock = InputClock::default();
        clock.presented(start, 1., true);
        assert_eq!(clock.at(start), Some(0.999));
        let next = start + Duration::from_millis(20);
        clock.presented(next, 0., true);
        assert_eq!(clock.at(next), Some(0.));
        assert_eq!(clock.at(next + Duration::from_millis(5)), Some(0.3));
    }
}
