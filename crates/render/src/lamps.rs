//! Attach local sources to the same interpolated poses used for drawing.
//! The project remains the authority for parent links. Rebuild mounts only
//! when a level changes. GPU assignments can then reuse stable source indices.
use art::{
    scene::{Manifest, Radiance, entity_matrix},
    *,
};
use serde_json::{Value, json};
use crate::lighting::clusters::MAX_LAMPS;
use world::{Entity, Presentation, Project, State, levels::{cells::Cell, stream::{Content, World}}};

mod cells;
mod film;
pub(crate) mod reach;
mod rows;
pub(crate) use film::Cue;

/// Rows left for the lamps that a film adds.
const FILM: usize = 8;

pub struct Mount {
    pub root: String,
    pub direct: bool,
    local: Mat4,
}
impl Mount {
    pub fn new(project: &Project, entity: &Entity) -> Self {
        let mut root = entity;
        while let Some(parent) = root.parent.as_ref().and_then(|id| project.by_id(id)) {
            root = parent
        }
        let direct = root.id == entity.id;
        let local = if direct {
            Mat4::IDENTITY
        } else {
            entity_matrix(project, root).inverse() * entity_matrix(project, entity)
        };
        Self {
            root: root.id.clone(),
            local,
            direct,
        }
    }
    pub fn model(&self, pose: &Presentation) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            Vec3::from_array(pose.scale),
            Quat::from_array(pose.rotation),
            Vec3::from_array(pose.translation),
        ) * self.local
    }
}

struct Source {
    id: String,
    mount: Mount,
    light: world::Light,
    /// Precomputed world-space lamp at its authored rest pose (with any
    /// profile already packed), so static lights stay authoritative to
    /// `Project` without reading stale `Manifest.lights`.
    rest: Radiance,
    /// The light's profile layer and roll, applied whenever a driven pose
    /// moves the lamp.
    profile: Option<(crate::light_profiles::Slot, f32)>,
}
pub(crate) struct Lamps {
    sources: Vec<Source>,
    /// Which of them the light list shows.
    rows: rows::Rows,
    /// Lamps of a streamed world's live cells, whose rows follow the sources.
    cells: cells::Cells,
    current: Vec<Radiance>,
    overridden: bool,
    film_names: Vec<String>,
}
impl Lamps {
    pub fn new(p: &Project, world: Option<&World>) -> Self {
        let slots = crate::light_profiles::slots(p, world);
        let mut sources: Vec<_> = p
            .scene
            .entities
            .iter()
            .filter_map(|e| {
                let light = e.components.light.clone()?;
                let rest_matrix = entity_matrix(p, e);
                let profile = light.profile.as_ref().and_then(|q| Some((*slots.get(&q.asset)?, q.roll)));
                let mut rest = Radiance::local(&light, rest_matrix);
                if let Some((slot, roll)) = profile {
                    rest.profile(rest_matrix, slot.layer, slot.projected, roll);
                }
                Some(Source {
                    id: e.id.clone(),
                    mount: Mount::new(p, e),
                    light,
                    rest,
                    profile,
                })
            })
            .collect();
        // Match `art::props::cook` emissive-first partition so emissive-linked
        // lights occupy rows `0..255` regardless of entity declaration order.
        sources.sort_by_key(|s| s.light.emissive.is_none());
        let rows = rows::Rows::new(&sources, world.is_some());
        Self {
            cells: cells::Cells::new(slots, rows.count(sources.len())),
            rows,
            sources,
            current: vec![],
            overridden: false,
            film_names: vec![],
        }
    }
    pub(crate) fn source_count(&self) -> usize {
        self.sources.len()
    }
    /// Take up what the live cells hold. Returns how far a streamed frame has moved.
    pub fn sync(&mut self, run: &world::Run) -> Result<Vec3, String> {
        self.cells.sync(run)
    }
    /// Whether these lamps already follow a streamed world. If not, they do
    /// from now on, and every cell in reach has to be named again.
    pub(crate) fn enter(&mut self, world: &std::sync::Arc<World>) -> bool {
        self.cells.enter(world)
    }
    /// Take up a cell whose lamps count although it is not live. Tells whether
    /// `enclose` should follow.
    pub(crate) fn learn(&mut self, content: &Content) -> bool {
        self.cells.learn(content)
    }
    /// Let the walls of a learned cell stop the light of its lamps while the
    /// cell is not live.
    pub(crate) fn enclose(&mut self, cell: Cell, walls: &[reach::Wall]) {
        self.cells.enclose(cell, walls);
    }
    /// Name the lamps of this frame that shine from behind such walls, after
    /// their shadow maps are planned.
    pub(crate) fn bind_tables(&mut self, q: &wgpu::Queue, f: &mut crate::lighting::Frame, transport: &crate::lighting::Transport) {
        let Some(place) = transport.reach_tables() else { return };
        let first = self.rows.count(self.sources.len());
        f.shadow_book[3] = place as u32;
        if self.overridden {
            return;
        }
        let words = &transport.cluster_words;
        for row in self.cells.tables(|row, table| q.write_buffer(words, ((place + row * reach::WORDS) * 4) as u64, bytemuck::cast_slice(table))) {
            let i = first + row;
            if i < MAX_LAMPS {
                let slot = &mut f.shadow_slots[i / 128][i / 4 % 32][i % 4];
                // The map of a cell that was just released loses its casters.
                let mode = if *slot >> 24 == 1 { 0 } else { *slot >> 24 };
                *slot = mode << 24 | reach::FLAG | row as u32;
            }
        }
    }
    /// Name the learned cells whose lamps still count. `keep` tells which
    /// others will not be learned again.
    pub(crate) fn around(&mut self, ring: impl Iterator<Item = Cell>, keep: impl Fn(Cell) -> bool) {
        self.cells.around(ring, keep);
    }
    /// The distance from the eye up to which every lamp is learned and may
    /// shine. Live play starts at `start` metres and spreads to it, `whole`
    /// pictures are there at once. Returns whether it is there.
    pub(crate) fn reach(&mut self, metres: f32, start: f32, whole: bool) -> bool {
        self.cells.reach(metres, start, whole)
    }
    /// How many rows always belong to the same lamp, then ID and shadow of the others.
    pub fn named(&self) -> (usize, impl Iterator<Item = (&str, world::illumination::Shadow)>) {
        let shared = self.rows.shared();
        let chosen = (0..if shared { self.rows.count(0) } else { 0 }).map(|row| {
            let source = self.rows.source(row).map(|i| &self.sources[i]);
            source.map_or(("", world::illumination::Shadow::None), |s| (s.id.as_str(), s.light.shadow.unwrap_or_default()))
        });
        (if shared { 0 } else { self.sources.len() }, chosen.chain(self.cells.shadows()))
    }
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn sample(
        &mut self,
        manifest: &Manifest,
        state: &State,
        alpha: f32,
        eyes: &[Vec3],
        whole: bool,
        overrides: Option<&[Radiance]>,
    ) -> &[Radiance] {
        self.sample_with_preview(manifest, state, alpha, eyes, whole, overrides, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sample_with_preview(
        &mut self,
        _manifest: &Manifest,
        state: &State,
        alpha: f32,
        eyes: &[Vec3],
        whole: bool,
        overrides: Option<&[Radiance]>,
        preview: Option<&crate::presentation_preview::PresentationPreview>,
    ) -> &[Radiance] {
        self.overridden = overrides.is_some();
        self.current.clear();
        self.film_names.clear();
        if let Some(lights) = overrides {
            if lights.len() <= MAX_LAMPS {
                self.current.extend_from_slice(lights);
            } else {
                // Prioritize the top MAX_LAMPS active lights by screen-space angular
                // importance (min eye distance / radius), matching `lamps/rows.rs`.
                let rank = |l: &Radiance| {
                    if l.color_watts[3] <= 0. || l.pos_radius[3] <= 0. {
                        return f32::INFINITY;
                    }
                    let at = Vec3::from_slice(&l.pos_radius[..3]);
                    let dist = if eyes.is_empty() {
                        at.length()
                    } else {
                        eyes.iter().map(|e| e.distance(at)).fold(f32::MAX, f32::min)
                    };
                    dist / l.pos_radius[3].max(1e-3)
                };
                let mut order: Vec<(f32, usize)> = lights
                    .iter()
                    .enumerate()
                    .map(|(i, l)| (rank(l), i))
                    .collect();
                order.select_nth_unstable_by(MAX_LAMPS, |a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                order.truncate(MAX_LAMPS);
                order.sort_unstable_by_key(|&(_, i)| i);
                self.current.extend(order.into_iter().map(|(_, i)| lights[i]));
            }
            return &self.current;
        }
        self.current.reserve(self.sources.len());
        // Rows::choose discards every non-fixed lamp with zero power.
        // The current visibility bit also wins at a transition. A preview
        // can override that bit, and emissive meshes own fixed indices.
        let shared = self.rows.shared() && preview.is_none_or(|p| p.is_empty());
        let sample = |source: &Source| {
            if shared && source.light.emissive.is_none() && state.play.as_ref()
                .and_then(|f| f.poses.get(&source.mount.root)).is_some_and(|pose| !pose.visible)
            {
                return Radiance::default();
            }
            let pose = match preview {
                Some(p) if !p.is_empty() => p.lookup(state, &source.mount.root, alpha),
                _ => state.root_presentation(&source.mount.root, alpha),
            };
            let mut lamp = if let Some(pose) = pose {
                let changed = if source.mount.direct {
                    pose.light.as_ref()
                } else {
                    None
                };
                let light = changed.unwrap_or(&source.light);
                let m = source.mount.model(&pose);
                let mut l = Radiance::local(light, m);
                if let Some((slot, roll)) = source.profile {
                    l.profile(m, slot.layer, slot.projected, roll);
                }
                if !pose.visible {
                    l.color_watts[3] = 0.;
                }
                (l, light.flicker.clone())
            } else {
                (source.rest, source.light.flicker.clone())
            };
            if let (l, Some(f)) = &mut lamp {
                let (glow, way) = f.at(&source.id, (f64::from(state.tick) + f64::from(alpha)) / f64::from(world::HZ));
                l.color_watts[3] *= glow;
                for i in 0..3 {
                    l.pos_radius[i] += way[i];
                }
            }
            lamp.0
        };
        // Pose interpolation and flicker are independent. Fill disjoint
        // ranges in source order so row assignment and shadows stay stable.
        const BATCH: usize = 32;
        if self.sources.len() >= 256 && crate::prepare::parallel() {
            self.current.resize(self.sources.len(), Radiance::default());
            let mut batches: Vec<_> = self.current.chunks_mut(BATCH).collect();
            let sources = &self.sources;
            crate::prepare::fill(&mut batches, 4, |i, batch| {
                for (slot, source) in batch.iter_mut().zip(&sources[i * BATCH..]) {
                    *slot = sample(source);
                }
            });
        } else {
            self.current.extend(self.sources.iter().map(sample));
        }
        self.rows.choose(&mut self.current, eyes, whole);
        self.cells.sample(state, alpha, eyes, whole, &mut self.current);
        &self.current
    }
    /// Those of the last `sample`, with what `direct` changed.
    pub fn current(&self) -> &[Radiance] {
        &self.current
    }
    pub fn cells_report(&self) -> Value {
        let mut v = self.cells.report();
        v["sharedWithoutRoom"] = json!(self.rows.waiting());
        v
    }
    pub fn report(&self) -> Value {
        self.report_limited(usize::MAX).0
    }
    pub fn report_limited(&self, limit: usize) -> (Value, usize) {
        let mut list = vec![];
        let mut omitted = 0;
        let shared = (0..self.rows.count(self.sources.len())).map(|row| {
            let s = &self.sources[self.rows.source(row)?];
            Some((s.id.as_str(), &s.light, Some(s.mount.root.as_str())))
        });
        let rows = shared.chain(self.cells.listed()).collect::<Vec<_>>();
        for (i, l) in self.current.iter().enumerate() {
            let source = rows.get(i).copied().filter(|_| !self.overridden);
            // A row that waits for the next lamp of a cell.
            if source == Some(None) {
                continue;
            }
            if list.len() >= limit {
                omitted += 1;
                continue;
            }
            let source = source.flatten();
            let spot = l.cone[0] > 0.;
            let shadow = match source.and_then(|s| s.1.shadow).unwrap_or_default() {
                world::illumination::Shadow::Proxy => "proxy",
                world::illumination::Shadow::Map => "map",
                world::illumination::Shadow::None => "none",
            };
            let mut v = json!({"id":source.map(|s|s.0),"index":i,"root":source.and_then(|s|s.2),
                "position":&l.pos_radius[..3],"radius":l.pos_radius[3],"linearRgb":&l.color_watts[..3],
                "scattering":l.cone[1],"intensity":l.color_watts[3],"kind":if spot{"spot"}else{"point"},"shadow":shadow,"override":self.overridden});
            if spot {
                v["direction"] = json!(&l.direction[..3]);
                v["inner"] = json!(l.cone[0].clamp(-1., 1.).acos().to_degrees());
                v["outer"] = json!(l.direction[3].clamp(-1., 1.).acos().to_degrees());
            }
            if let Some(id) = i.checked_sub(self.current.len() - self.film_names.len())
                .and_then(|j| self.film_names.get(j))
            {
                v["filmLight"] = json!(id);
            }
            list.push(v)
        }
        (Value::Array(list), omitted)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pose_carries_asset_axis_and_offset() {
        let light: world::Light = serde_json::from_value(
            json!({"lumens":200,"color":"#ffaa44","radius":12,"spot":{"inner":10,"outer":30}}),
        )
        .unwrap();
        let mount = Mount {
            root: "hero".into(),
            direct: false,
            local: tr(1., 2., 0.),
        };
        let pose = Presentation {
            translation: [1., 2., 3.],
            scale: [2.; 3],
            rotation: Quat::from_rotation_y(FRAC_PI_2).to_array(),
            ..Default::default()
        };
        let l = Radiance::local(&light, mount.model(&pose));
        assert!(Vec4::from_array(l.pos_radius).distance(vec4(1., 6., 1., 12.)) < 1e-5);
        assert!(Vec4::from_array(l.direction).distance(vec4(-1., 0., 0., (PI / 6.).cos())) < 1e-5);
        assert!(l.direction[3] < l.cone[0]);
        let legacy = json!({"pos_radius":[1,2,3,4],"color_watts":[1,1,1,10]});
        let l = serde_json::from_value::<Radiance>(legacy.clone()).unwrap();
        assert_eq!(
            json!(l),
            json!({"pos_radius":[1.,2.,3.,4.],"color_watts":[1.,1.,1.,10.]})
        );
        assert_eq!(std::mem::size_of::<Radiance>(), 64);
    }
    #[test]
    fn threaded_lamp_batches_keep_source_order_with_a_partial_batch() {
        let mut project = world::fixtures::example();
        let state = State { tick: 99, limit: 1000, seed: 1, player: 0, result: None, play: None, orders: 0 };
        project.scene.entities = (0..281).map(|i| serde_json::from_value(json!({
            "id":format!("lamp{i}"), "name":format!("Source {i}"),
            "components":{"Transform":{"translation":[i,1.,2.]},
                "Light":{"color":"#ff9933","radius":7.,"lumens":800.+i as f32}}
        })).unwrap()).collect();
        let sample = || {
            let mut lamps = Lamps::new(&project, None);
            lamps.sample(&Manifest::default(), &state, 0.48, &[Vec3::ZERO], true, None).to_vec()
        };
        let linear = world::parallel::with_threads(1, sample);
        assert_eq!(linear.len(), 281);
        assert_eq!(linear, world::parallel::with_threads(3, sample));
    }

    #[test]
    fn project_entities_are_authoritative_over_stale_manifest_lights() {
        let mut project = world::fixtures::example();
        project.scene.entities.retain(|e| e.components.light.is_none());
        let nav = world::Navigation::cook(&project);
        let state = State::start(&project, &nav, 1, 0).unwrap();
        let mut lamps = Lamps::new(&project, None);
        let mut stale = Manifest::default();
        stale.lights.push(Radiance::point(vec3(1., 2., 3.), 6., Vec3::ONE, 500., 0.));
        let sampled = lamps.sample(&stale, &state, 0., &[Vec3::ZERO], true, None);
        assert!(sampled.is_empty(), "deleted entity lights must not remain active from scenery.lights");
        assert_eq!(lamps.source_count(), 0);
    }
    #[test]
    fn override_lights_above_max_lamps_prioritize_by_screen_importance() {
        let project = world::fixtures::example();
        let nav = world::Navigation::cook(&project);
        let state = State::start(&project, &nav, 1, 0).unwrap();
        let mut lamps = Lamps::new(&project, None);
        let mut overrides = Vec::with_capacity(MAX_LAMPS + 20);
        // Distant small lights first, then close large lights past MAX_LAMPS.
        for i in 0..MAX_LAMPS + 10 {
            overrides.push(Radiance::point(vec3(500. + i as f32 * 2., 2., 0.), 2., Vec3::ONE, 100., 0.));
        }
        for i in 0..10 {
            overrides.push(Radiance::point(vec3(i as f32, 2., 0.), 25., Vec3::ONE, 500., 0.));
        }
        let sampled = lamps.sample(&Manifest::default(), &state, 0., &[vec3(4., 2., 0.)], true, Some(&overrides));
        assert_eq!(sampled.len(), MAX_LAMPS);
        for i in 0..10 {
            assert!(sampled.iter().any(|l| l.pos_radius == [i as f32, 2., 0., 25.]), "close large override light {i} must be prioritized");
        }
        let (compact, omitted) = lamps.report_limited(32);
        let full = lamps.report();
        assert_eq!(omitted + 32, MAX_LAMPS);
        assert_eq!(compact.as_array().unwrap(), &full.as_array().unwrap()[..32]);
        assert_eq!(full.as_array().unwrap().len(), MAX_LAMPS);
    }
}
