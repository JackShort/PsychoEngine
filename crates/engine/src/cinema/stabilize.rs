//! Versioned camera transport in film time. Marks depend only on the take and
//! authored frame centres, never on a render request's order or sample counts.
use super::*;
use clock::Camera;
use glam::DVec3;
use std::{collections::BTreeMap, sync::Mutex};
use timeline::Shot;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Mode {
    Transport,
    WorldUp,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Control {
    version: u32,
    mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    up: Option<[f64; 3]>,
}

impl Control {
    pub fn check(&self, shot: &Shot) -> Result<()> {
        ensure!(self.version == 1, "stabilization.version must be 1");
        ensure!(
            !shot.tracks.contains_key("rotation"),
            "stabilization controls a look-at shot. Use tracks.roll to bank or remove tracks.rotation"
        );
        if let Some(axis) = self.up {
            ensure!(
                DVec3::from_array(axis).try_normalize().is_some(),
                "stabilization.up must be a finite nonzero world vector"
            );
        }
        Ok(())
    }
    fn seed(&self, forward: DVec3) -> Result<DVec3> {
        let up = if let Some(axis) = self.up {
            DVec3::from_array(axis).normalize()
        } else if self.mode == Mode::Transport && forward.y.abs() > 0.99995 {
            DVec3::NEG_Z
        } else {
            DVec3::Y
        };
        let right = forward.cross(up);
        ensure!(
            right.length_squared() > 1e-10,
            "stabilization.up parallel to view. Set a different up vector or use transport before reaching the pole"
        );
        Ok(right.normalize())
    }
}

#[derive(Clone, Copy)]
pub(super) struct Axes {
    mode: Mode,
    pub right: DVec3,
    pub up: DVec3,
}
impl Axes {
    fn bank(mode: Mode, forward: DVec3, right: DVec3, roll: f64) -> Self {
        let up = right.cross(forward);
        let (s, c) = roll.sin_cos();
        Self {
            mode,
            right: right * c + up * s,
            up: up * c - right * s,
        }
    }
    pub fn describe(self) -> Value {
        json!({"version":1,"mode":self.mode,"right":self.right.to_array(),"up":self.up.to_array()})
    }
}

#[derive(Clone, Copy)]
struct Mark {
    tick: u32,
    forward: DVec3,
    right: DVec3,
}
impl Mark {
    /// Shortest-arc rotation. A 180 degree step has no unique plane of
    /// rotation, so an intermediate key or a camera cut is required.
    fn carry(self, forward: DVec3) -> Result<DVec3> {
        let denom = 1. + self.forward.dot(forward);
        ensure!(
            denom > 1e-8,
            "ambiguous stabilization reversal. Add an intermediate look direction or a cut"
        );
        let r = self.right - (self.forward + forward) * (self.right.dot(forward) / denom);
        // Reproject to bound drift in very long shots.
        (r - forward * r.dot(forward))
            .try_normalize()
            .context("degenerate stabilization basis")
    }
    fn direction(c: &Camera) -> DVec3 {
        (c.target - c.eye).normalize()
    }
}

// A sequence can overlap at most two shots at once. Allocate at most one
// unbanked mark per centre, scoped to this immutable replay. No history of
// fractional phases, prior optics, solver offsets or render order survives.
pub(super) struct Cache(BTreeMap<String, Mutex<Vec<Mark>>>);

impl Cache {
    pub fn new(seq: &Sequence) -> Self {
        Self(
            seq.shots
                .iter()
                .filter(|s| {
                    s.stabilization
                        .as_ref()
                        .is_some_and(|v| v.mode == Mode::Transport)
                })
                .map(|s| (s.id.clone(), Mutex::default()))
                .collect(),
        )
    }
    pub fn sample(
        &self,
        d: &Director<'_>,
        shot: &Shot,
        ctl: &Control,
        frame: f64,
        c: &Camera,
    ) -> Result<Axes> {
        let forward = Mark::direction(c);
        let right = if ctl.mode == Mode::WorldUp {
            ctl.seed(forward)?
        } else {
            let mut marks = self
                .0
                .get(&shot.id)
                .context("unbound stabilization shot")?
                .lock()
                .map_err(|_| anyhow::anyhow!("invalidated stabilization marks"))?;
            let [first, end] = shot.range;
            let mut which = (frame.floor() as u32).clamp(first, end - 1);
            // A shutter point following a level cut can belong to the next
            // centre even when its film time is just below that centre.
            if which + 1 < end && !d.same_level(shot, c.tick, which as f64) {
                which += 1;
            }
            let i = (which - first) as usize;
            while marks.len() <= i {
                let at = first + marks.len() as u32;
                let base;
                let lens = if at as f64 == frame {
                    c
                } else {
                    base = d
                        .authored_base(shot, at as f64)
                        .with_context(|| format!("stabilization frame {at}"))?;
                    &base
                };
                let dir = Mark::direction(lens);
                let right = match marks.last() {
                    Some(prev) if d.take.levels.continuous(prev.tick, lens.tick) => prev.carry(dir),
                    _ => ctl.seed(dir),
                }
                .with_context(|| format!("stabilization frame {at}"))?;
                marks.push(Mark {
                    tick: lens.tick,
                    forward: dir,
                    right,
                });
            }
            let from = marks[i];
            if !d.take.levels.continuous(from.tick, c.tick) {
                // Brief visits wholly between frame centres are separate cuts.
                ctl.seed(forward)?
            } else if which as f64 == frame {
                from.right
            } else {
                from.carry(forward)?
            }
        };
        Ok(Axes::bank(ctl.mode, forward, right, c.roll))
    }
}

/// Hold the boundary instead of removing weights when a damping window
/// reaches the shot edge. Never pull a pose through a scene transition.
pub(super) fn neighbor(d: &Director<'_>, shot: &Shot, tick: u32, frame: f64, delta: f64) -> f64 {
    let candidate = (frame + delta).clamp(shot.range[0] as f64 - 0.5, shot.range[1] as f64 - 0.5);
    d.within_level(shot, tick, frame, candidate)
}

/// Keep sequence IDs (strings) and other inline shot fields legal. The only
/// closed object here is the versioned stabilization block itself.
pub(crate) fn schema(name: &str, input: &mut Value) {
    let ctl = json!({
        "type":"object","additionalProperties":false,"required":["version","mode"],
        "description":"Opt in per shot. Carry the unbanked horizon in frame order across vertical moves or project a fixed up axis. Both hold damping weights at shot and level edges. Bank with tracks.roll in radians. Omit for legacy orientation and damping.",
        "properties":{
            "version":{"type":"integer","const":1},
            "mode":{"type":"string","enum":["transport","worldUp"]},
            "up":{"type":"array","minItems":3,"maxItems":3,"items":{"type":"number"},
            "description":"Nonzero world vector. Seeds transport at each cut. worldUp projects it every sample and requires a nonparallel view."}
        }
    });
    let mut shot = json!({"type":"object","properties":{"stabilization":ctl}});
    let field = match name {
        "sequence.create" | "sequence.patch" => "timeline",
        "sequence.sample" | "sequence.validate" | "film.plan" | "film.preview" | "film.direct" => {
            "sequence"
        }
        _ => return,
    };
    let props = &mut input["properties"];
    if props.get("focusTolerancePx").is_some() {
        props["focusTolerancePx"] = json!({"type":"number","minimum":0.01,"maximum":4096,
            "description":"Enable depthOfField review. Maximum geometric defocus diameter in output pixels at each tracked anchor, default 1 when requested by measures."});
        props["measures"]["description"] = json!("Select trajectory, screenBounds, composition, clearance, meshClearance, visibility, obstruction, focus or depthOfField. Depth of field predicts aperture blur and a shared focus for the selected subjects.");
    }
    clip::schema(&mut shot, None);
    props[field]["properties"]["shots"] = json!({"type":"array","items":shot});
    if name == "film.direct" {
        clip::schema(&mut shot, Some(props));
        props["shots"] = json!({"type":"array","items":shot});
        props["stabilization"] = ctl;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transport_keeps_horizon_through_both_verticals_and_does_not_integrate_bank() {
        let control = Control {
            version: 1,
            mode: Mode::Transport,
            up: None,
        };
        let mut m = Mark {
            tick: 0,
            forward: DVec3::NEG_Z,
            right: control.seed(DVec3::NEG_Z).unwrap(),
        };
        for i in 1..=4096 {
            let (s, c) = (std::f64::consts::TAU * i as f64 / 4096.).sin_cos();
            let f = DVec3::new(0., s, -c);
            let r = m.carry(f).unwrap();
            assert!(r.distance(DVec3::X) < 1e-12);
            let bank = Axes::bank(Mode::Transport, f, r, std::f64::consts::FRAC_PI_2);
            assert!(bank.up.distance(-r) < 1e-12);
            assert!(bank.right.dot(f).abs() < 1e-12);
            m = Mark {
                tick: 0,
                forward: f,
                right: r,
            };
        }
        assert!(m.carry(-m.forward).is_err());
    }
    #[test]
    fn transport_has_a_reversible_nonplanar_step() {
        let mut m = Mark {
            tick: 0,
            forward: DVec3::NEG_Z,
            right: DVec3::X,
        };
        let f = DVec3::new(0.7, 0.5, 0.3).normalize();
        m.right = m.carry(f).unwrap();
        m.forward = f;
        assert!(m.right.dot(f).abs() < 1e-12);
        assert!(m.carry(DVec3::NEG_Z).unwrap().distance(DVec3::X) < 1e-12);
    }
    #[test]
    fn fixed_up_does_not_silently_switch_at_a_pole() {
        let mut c = Control {
            version: 1,
            mode: Mode::WorldUp,
            up: None,
        };
        assert!(c.seed(DVec3::NEG_Y).is_err());
        c.up = Some([0., 0., -1.]);
        assert_eq!(c.seed(DVec3::NEG_Y).unwrap(), DVec3::X);
    }
}
