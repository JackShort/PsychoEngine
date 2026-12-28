//! A physical mouse press carried across queued UI feedback. A captured
//! viewport keeps a continuous position even at the edge of a display.
#[derive(Clone, Copy, Debug)]
pub struct Drag<M> {
    pub id: i64,
    pub button: i64,
    pub at: [f64; 2],
    pub mods: M,
}

impl<M: Copy> Drag<M> {
    pub fn observe(
        held: &mut Option<Self>,
        kind: &str,
        input: Self,
        buttons: Option<u32>,
    ) -> Option<Self> {
        if kind == "pointerdown" {
            *held = Some(input);
            return None;
        }
        let d = held.as_mut().filter(|d| d.id == input.id)?;
        if kind == "pointermove" {
            d.at = input.at;
            // Pointer Events only sends pointerup for the *last* button.
            // A chord can release the initiating button in a move instead.
            let mask = match d.button {
                0 => 1,
                1 => 4,
                2 => 2,
                3 => 8,
                4 => 16,
                _ => 0,
            };
            if mask != 0 && buttons.is_some_and(|bits| bits & mask == 0) {
                return held.take();
            }
        } else if matches!(kind, "pointerup" | "pointercancel") {
            *held = None;
        }
        None
    }
    pub fn eligible(held: Option<Self>, active: bool, captured: bool, button: i64) -> bool {
        active && !captured && held.is_some_and(|d| d.button == button)
    }
    pub fn motion(&mut self, dx: f64, dy: f64) -> Self {
        self.at[0] += dx;
        self.at[1] += dy;
        *self
    }
}

/// The desktop APIs report one line as 100 input units. Browser pixel
/// deltas, including fractional trackpad motion, already use input units.
pub fn wheel(delta: f64, mode: u64, page: f64) -> f64 {
    match mode {
        1 => delta * 100.,
        2 => delta * page.max(1.),
        _ => delta,
    }
}

#[test]
fn chord_releases_the_initiating_button_even_before_a_grab() {
    let press = Drag {
        id: 4,
        button: 2,
        at: [14., 7.],
        mods: 1,
    };
    let mut held = None;
    Drag::observe(&mut held, "pointerdown", press, Some(2));
    assert!(
        Drag::observe(
            &mut held,
            "pointermove",
            Drag { button: 0, ..press },
            Some(3)
        )
        .is_none()
    );
    assert!(Drag::eligible(held, true, false, 2));
    let up = Drag::observe(
        &mut held,
        "pointermove",
        Drag {
            at: [17., 20.],
            ..press
        },
        Some(1),
    )
    .unwrap();
    assert_eq!((up.at, up.button, up.mods), ([17., 20.], 2, 1));
    assert!(!Drag::eligible(held, true, false, 2));
    assert_eq!(wheel(-0.25, 0, 480.), -0.25);
    assert_eq!(wheel(2.0, 1, 480.), 200.);
    assert_eq!(wheel(-1.0, 2, 480.), -480.);
}
