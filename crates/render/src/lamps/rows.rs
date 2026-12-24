//! Rows of the light list for a level that places more lamps than the list
//! holds. The ones that look largest from the eye shine, and the last of them
//! dim before they leave, so none goes out at once. A lamp keeps its row for as
//! long as it shines, which keeps its shadow maps.
use super::*;

/// The part of the order over which a full list dims its last lamps.
const EDGE: f32 = 0.15;
/// How much a lamp may be off its light before the eye counts as moved. Any
/// change to the list lights the scene anew.
const STEP: f32 = 1. / 32.;

#[derive(Default)]
pub(super) struct Rows {
    /// The source in each row. Empty while all of them fit, when each has the
    /// row of its own index.
    rows: Vec<Option<usize>>,
    /// The row of each source.
    of: Vec<Option<usize>>,
    /// Sources that a glowing mesh names by index. They never move.
    fixed: Vec<bool>,
    /// Where the order was measured from, and how far that may be off.
    eyes: Vec<Vec3>,
    slack: f32,
    /// Lamps that shine but found no row.
    waiting: usize,
}
impl Rows {
    /// A streamed world shares the list with the lamps of its cells.
    pub(super) fn new(sources: &[Source], streamed: bool) -> Self {
        if sources.len() <= MAX_LAMPS {
            return Self::default();
        }
        let room = if streamed { MAX_LAMPS / 2 } else { MAX_LAMPS - FILM };
        let mut v = Self { rows: vec![None; room], of: vec![None; sources.len()], fixed: vec![false; sources.len()], ..Default::default() };
        for (i, _) in sources.iter().enumerate().take(room).filter(|(_, s)| s.light.emissive.is_some()) {
            (v.rows[i], v.of[i], v.fixed[i]) = (Some(i), Some(i), true);
        }
        v
    }
    pub(super) fn shared(&self) -> bool {
        !self.rows.is_empty()
    }
    /// Rows that `sources` lamps take.
    pub(super) fn count(&self, sources: usize) -> usize {
        if self.shared() { self.rows.len() } else { sources }
    }
    pub(super) fn source(&self, row: usize) -> Option<usize> {
        if self.shared() { self.rows[row] } else { Some(row) }
    }
    pub(super) fn of(&self, source: usize) -> Option<usize> {
        if self.shared() { self.of[source] } else { Some(source) }
    }
    pub(super) fn waiting(&self) -> usize {
        self.waiting
    }
    /// Leave in `lamps`, one for each source, what the list shows.
    pub(super) fn choose(&mut self, lamps: &mut Vec<Radiance>, eyes: &[Vec3], whole: bool) {
        if !self.shared() {
            return;
        }
        let off = |a: &Vec3, all: &[Vec3]| all.iter().all(|b| a.distance(*b) > self.slack);
        if whole || eyes.iter().any(|e| off(e, &self.eyes)) || self.eyes.iter().any(|e| off(e, eyes)) {
            self.eyes = eyes.to_vec();
        }
        // The smaller, the larger it looks.
        let rank = |l: &Radiance| {
            let at = Vec3::from_slice(&l.pos_radius[..3]);
            self.eyes.iter().map(|e| e.distance(at)).fold(f32::MAX, f32::min) / l.pos_radius[3].max(1e-3)
        };
        let mut order: Vec<(f32, usize)> = lamps
            .iter()
            .enumerate()
            .filter(|(i, l)| !self.fixed[*i] && l.color_watts[3] > 0.)
            .map(|(i, l)| (rank(l), i))
            .collect();
        let room = self.rows.len() - self.fixed.iter().filter(|v| **v).count();
        self.waiting = order.len().saturating_sub(room);
        self.slack = 0.;
        if self.waiting > 0 {
            order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let end = order[room].0;
            order.truncate(room);
            let mut least = f32::MAX;
            for &(d, i) in &order {
                least = least.min(lamps[i].pos_radius[3]);
                lamps[i].color_watts[3] *= ((end - d) / (end * EDGE).max(1e-6)).clamp(0., 1.);
            }
            self.slack = end * EDGE * STEP * least;
        }
        let mut stays = self.fixed.clone();
        for &(_, i) in &order {
            stays[i] = true;
        }
        for v in &mut self.rows {
            if let Some(i) = v.filter(|&i| !stays[i]) {
                self.of[i] = None;
                *v = None;
            }
        }
        let mut free = 0;
        for &(_, i) in &order {
            if self.of[i].is_none() {
                while self.rows[free].is_some() {
                    free += 1;
                }
                (self.rows[free], self.of[i]) = (Some(i), Some(free));
            }
        }
        let shown = self.rows.iter().map(|v| v.map_or_else(Radiance::default, |i| lamps[i])).collect();
        *lamps = shown;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A street grid of lamps 20 m apart, `side` along each edge.
    fn city(side: usize, change: impl Fn(usize, &mut Value)) -> Lamps {
        let sources = (0..side * side).map(|i| {
            let mut light = json!({"color":"#ffb878","lumens":9000,"radius":27});
            change(i, &mut light);
            let light: world::Light = serde_json::from_value(light).unwrap();
            let at = tr((i % side) as f32 * 20., 6., (i / side) as f32 * 20.);
            let rest = Radiance::local(&light, at);
            Source { id: format!("lamp{i}"), mount: Mount { root: format!("lamp{i}"), direct: true, local: Mat4::IDENTITY }, light, rest, profile: None }
        }).collect::<Vec<_>>();
        Lamps { rows: Rows::new(&sources, false), sources, cells: Default::default(), current: vec![], overridden: false, film_names: vec![] }
    }
    fn show(lamps: &mut Lamps, eye: Vec3, whole: bool) -> BTreeMap<usize, (usize, f32)> {
        let project = world::fixtures::example();
        let state = State::start(&project, &world::Navigation::cook(&project), 1, 0).unwrap();
        let list = lamps.sample(&Manifest::default(), &state, 0., &[eye], whole, None).to_vec();
        assert!(list.len() <= MAX_LAMPS);
        list.iter().enumerate().filter_map(|(row, l)| Some((lamps.rows.source(row)?, (row, l.color_watts[3])))).collect()
    }

    #[test]
    fn a_level_that_fits_keeps_every_lamp_in_its_own_row() {
        let mut lamps = city(32, |_, _| {});
        let seen = show(&mut lamps, vec3(0., 60., 0.), false);
        assert_eq!(seen.len(), 1024);
        assert!(seen.iter().all(|(i, (row, light))| i == row && *light == lamps.sources[*i].rest.color_watts[3]));
        assert_eq!(lamps.named().0, 1024);
    }
    #[test]
    fn a_city_shows_the_lamps_that_look_largest() {
        // 4,900 lamps over 1.4 km.
        let mut lamps = city(70, |_, _| {});
        let eye = vec3(700., 120., 700.);
        let seen = show(&mut lamps, eye, true);
        assert_eq!(seen.len(), MAX_LAMPS - FILM);
        assert_eq!(lamps.rows.waiting(), 4900 - seen.len());
        let far = |i: usize| Vec3::from_slice(&lamps.sources[i].rest.pos_radius[..3]).distance(eye);
        let last = seen.keys().map(|&i| far(i)).fold(0., f32::max);
        assert!((0..4900).all(|i| seen.contains_key(&i) || far(i) >= last - 1e-3));
        let full = lamps.sources[0].rest.color_watts[3];
        // Near ones have all their light and the last has next to none.
        assert!(seen.iter().filter(|(i, _)| far(**i) < last * 0.8).all(|(_, v)| v.1 == full));
        assert!(seen.iter().filter(|(i, _)| far(**i) > last - 1.).all(|(_, v)| v.1 < full * 0.05));
        let names = lamps.named().1.filter(|v| !v.0.is_empty()).map(|v| v.0.to_owned()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(names, seen.keys().map(|i| format!("lamp{i}")).collect());
    }
    #[test]
    fn crossing_a_city_moves_no_lamp_and_pops_none() {
        let mut lamps = city(70, |_, _| {});
        let mut before = show(&mut lamps, vec3(300., 120., 700.), false);
        let full = lamps.sources[0].rest.color_watts[3];
        let mut changed = 0;
        for step in 1..400 {
            let seen = show(&mut lamps, vec3(300. + step as f32 * 2., 120., 700.), false);
            for i in before.keys().chain(seen.keys()) {
                let (a, b) = (before.get(i), seen.get(i));
                let light = |v: Option<&(usize, f32)>| v.map_or(0., |v| v.1);
                assert!((light(a) - light(b)).abs() < full * 0.15, "lamp {i} at step {step}: {a:?} {b:?}");
                if let (Some(a), Some(b)) = (a, b) {
                    assert_eq!(a.0, b.0, "lamp {i} changed its row");
                } else {
                    changed += 1;
                }
            }
            before = seen;
        }
        assert!(changed > 200, "the list never followed the eye");
    }
    #[test]
    fn a_large_lamp_far_away_goes_before_a_small_one_nearby() {
        let mut lamps = city(70, |i, l| if i == 4899 { l["radius"] = json!(400) });
        assert!(show(&mut lamps, vec3(0., 20., 0.), true).contains_key(&4899));
    }
    #[test]
    fn a_dark_lamp_takes_no_row() {
        let mut lamps = city(40, |i, l| if i % 2 == 0 { l["lumens"] = json!(0) });
        let seen = show(&mut lamps, vec3(400., 60., 400.), true);
        assert_eq!((seen.len(), lamps.rows.waiting()), (800, 0));
        assert!(seen.keys().all(|i| i % 2 == 1));
    }
    #[test]
    fn a_lamp_that_a_mesh_names_never_leaves_its_row() {
        let mut lamps = city(70, |i, l| if i == 7 { l["emissive"] = json!("glow") });
        for x in [0., 700., 1400.] {
            assert_eq!(show(&mut lamps, vec3(x, 60., 1400.), true)[&7].0, 7);
        }
    }
    #[test]
    fn a_film_dims_a_shown_lamp_and_passes_over_a_waiting_one() {
        let mut lamps = city(70, |_, _| {});
        let seen = show(&mut lamps, vec3(0., 30., 0.), true);
        let cue = |source: &str| serde_json::from_value::<Cue>(json!({"mode":"dim","id":format!("cue-{source}"),"source":source,"dimmer":0.5})).unwrap();
        let row = seen[&0].0;
        let after = lamps.direct(&[cue("lamp0"), cue("lamp4899")]).unwrap()[row].color_watts[3];
        assert_eq!(after, seen[&0].1 * 0.5);
        assert!(!seen.contains_key(&4899));
    }
}
