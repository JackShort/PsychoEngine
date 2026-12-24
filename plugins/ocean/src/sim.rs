//! Unified simulation runtime (`OceanState` + `SimPlugin` + `WaterField` + Psychoscript API).
//!
//! Unifies spectral JONSWAP ocean, coastal shoaling, pressure-dipole wakes,
//! distributed Hull/Piece/Compound hydrodynamics, and bounded hydrology
//! (Ocean, Lake, River, Waterfall, DryDeck) inside a single deterministic `PluginState`.

use crate::OceanPlugin;
use crate::air::AirState;
use crate::hydro::{self, HullEntry, PieceEntry, StepFrame};
use crate::hydrology::{CompiledHydrology, validate_point};
use crate::schema::{
    HullComponent, MAX_COMPOUND_PARTS, MAX_DRY, MAX_HULLS, MAX_IMPULSES, MAX_PIECES, MAX_ROCKS,
    MAX_SPRAY_CAPACITY, OceanConfig, PieceComponent, PiecePartsComponent, RockComponent,
    SpectralConfig, WaterKind, read_entity_component_raw, source_bits,
};
use crate::shelf;
use crate::trail::{Dipole, TrailState};
use crate::waves::{self, Modes, ModesPacket, Row, Sea, bearing, sqrt_f32, swell};
use glam::{Quat, Vec2, Vec3, Vec3Swizzles};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::BTreeMap;
use world::plugin::{
    ComponentSchemaDesc, InitCtx, PluginId, PluginScriptSchema, PluginState, QueryCtx,
    ScriptMethodDesc, SimPlugin, TickCtx,
    services::{WaterField, WaterSurfaceSample},
    shift_place,
};
use world::{Issue, Physics, Project, Result, Terrain, Water};

const SNAPSHOT_MAGIC: &[u8; 4] = b"PEOC";
const SNAPSHOT_VERSION: u32 = 2;
const SNAPSHOT_CONFIG_MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RippleImpulse {
    pub point: [f32; 2],
    pub amplitude: f32,
    pub radius: f32,
    pub born_tick: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RockEntry {
    pub config: RockComponent,
    pub position: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpectralRuntime {
    pub level: f32,
    pub authored_wind: [f32; 2],
    pub wind_dir: [f32; 2],
    pub wind_speed: f32,
    pub fetch: f32,
    pub current: [f32; 2],
    pub swell_a: [f32; 4],
    pub swell_b: [f32; 4],
    pub seed: u32,
    pub sources: u32,
    pub weather: f32,
    pub foam_life: f32,
    pub density: f32,
    pub rain: f32,
}

impl Default for SpectralRuntime {
    fn default() -> Self {
        Self::from_config(&SpectralConfig::default(), 0)
    }
}

impl SpectralRuntime {
    pub fn from_config(cfg: &SpectralConfig, world_seed: u32) -> Self {
        let seed = if cfg.seed == 0 {
            world_seed & 0x00ff_ffff
        } else {
            cfg.seed & 0x00ff_ffff
        };
        let [dx, dz, speed] = bearing(cfg.wind[0], cfg.wind[1]);
        Self {
            level: cfg.level,
            authored_wind: cfg.wind,
            wind_dir: [dx, dz],
            wind_speed: speed.min(50.0),
            fetch: cfg.fetch,
            current: cfg.current,
            swell_a: swell(cfg.swell_a),
            swell_b: swell(cfg.swell_b),
            seed,
            sources: cfg.sources,
            weather: cfg.weather,
            foam_life: cfg.foam_life,
            density: cfg.density,
            rain: 0.0,
        }
    }

    pub fn pack_header(&self, tick: u32, sea: &mut [Row]) {
        sea[0] = [self.level, tick as f32 / world::HZ as f32, self.wind_speed, self.fetch];
        sea[1] = [self.wind_dir[0], self.wind_dir[1], self.current[0], self.current[1]];
        sea[2] = self.swell_a;
        sea[3] = self.swell_b;
        sea[4] = [self.seed as f32, self.sources as f32, self.density, self.foam_life];
        sea[5][3] = self.rain.clamp(0.0, 1.0);
    }
}

/// How many squares of detailed water there can be besides `OceanState::coast`.
pub const SHORES: usize = 3;
/// Per tick: one opens in a second, and closes in four so that its foam can go.
const SHORE_OPENS: f32 = 1.0 / 60.0;
const SHORE_CLOSES: f32 = 1.0 / 240.0;

/// Another 128 m of detailed water. Its place in the list stays the same as long as it is open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shore {
    pub middle: [f32; 2],
    /// How much it counts, from 0 to 1.
    pub weight: f32,
    /// The actor it follows, none while it closes.
    pub owner: String,
}

/// Bring the middle of detailed water to `at`, in steps of 2 m so that its half-metre grid lies
/// the same in the world after every step.
fn keep_around(middle: &mut [f32; 2], at: Vec2, frame: Vec2) {
    if apart_by(at, Vec2::from(*middle)) > 3.0 {
        *middle = (((at - frame) * 0.5).round() * 2.0 + frame).to_array();
    }
}

fn apart_by(a: Vec2, b: Vec2) -> f32 {
    (a - b).abs().max_element()
}

/// Complete deterministic runtime state for `pe-ocean`.
#[derive(Clone, Debug)]
pub struct OceanState {
    // --- Authoritative state (serialized in deterministic snapshot) ---
    pub tick: u32,
    pub world_seed: u32,
    pub water_y: f32,
    pub config: OceanConfig,
    pub spectral_active: bool,
    pub spectral: SpectralRuntime,
    pub air: AirState,
    pub impulses: Vec<RippleImpulse>,
    pub trail: TrailState,
    pub hulls: BTreeMap<String, HullEntry>,
    pub pieces: BTreeMap<String, PieceEntry>,
    pub piece_parts: BTreeMap<String, PiecePartsComponent>,
    pub rocks: BTreeMap<String, RockEntry>,
    /// How far the origin of a streamed world has moved since the level opened. The waves
    /// of the open sea are functions of the place where it opened, as are `config.ripples`.
    pub frame: [f32; 3],
    /// The same since `config.bodies` were given, by the project or by a script.
    pub bodies_frame: [f32; 3],
    /// The same since `config.dry` was given.
    pub dry_frame: [f32; 3],
    /// The middle in XZ of the 128 m where the coast, foam and wakes are worked out. It stays
    /// at the origin unless the world is streamed, and follows `cells.focus` there.
    pub coast: [f32; 2],
    /// More such squares, for what is too far from the first.
    pub shores: [Option<Shore>; SHORES],

    // --- Derived deterministic caches (rebuilt on init/tick/restore) ---
    pub basis: Modes,
    pub sea_packet: Sea,
    pub modes_packet: ModesPacket,
    pub hull_packet: hydro::Packet,
    pub hull_owners: Vec<String>,
    pub compiled_hydrology: CompiledHydrology,
    /// The ground under the sea.
    pub terrain_snapshot: Terrain,
    pub terrain_digest: String,
    /// The ground of the live cells, for lakes and rivers, if the sea needs another.
    pub live_ground: Option<Terrain>,
}

impl OceanState {
    pub fn from_project(
        project: &Project,
        config: OceanConfig,
        seed: u32,
        physics: Option<&Physics>,
    ) -> Result<Self> {
        config.validate()?;
        config.validate_owners(project)?;

        let mut hulls = BTreeMap::new();
        let mut pieces = BTreeMap::new();
        let mut piece_parts = BTreeMap::new();
        let mut rocks = BTreeMap::new();

        for entity in &project.scene.entities {
            let has_hull = read_entity_component_raw(entity, "Hull").is_some();
            let has_piece = read_entity_component_raw(entity, "Piece").is_some();
            if has_hull && has_piece {
                return Err(format!(
                    "entity {} cannot have both ocean.Hull and ocean.Piece",
                    entity.id
                ));
            }
            if let Some(raw) = read_entity_component_raw(entity, "Hull") {
                if hulls.len() >= MAX_HULLS {
                    return Err(format!("ocean supports at most {MAX_HULLS} Hull entities"));
                }
                let comp: HullComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} ocean.Hull: {e}", entity.id))?;
                comp.validate()?;
                hulls.insert(entity.id.clone(), HullEntry::new(comp));
            }
            if let Some(raw) = read_entity_component_raw(entity, "Piece") {
                if pieces.len() >= MAX_PIECES {
                    return Err(format!("ocean supports at most {MAX_PIECES} Piece entities"));
                }
                let comp: PieceComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} ocean.Piece: {e}", entity.id))?;
                comp.validate()?;
                pieces.insert(entity.id.clone(), PieceEntry::new(comp));
            }
            if let Some(raw) = read_entity_component_raw(entity, "PieceParts") {
                let comp: PiecePartsComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} ocean.PieceParts: {e}", entity.id))?;
                comp.validate()?;
                piece_parts.insert(entity.id.clone(), comp);
            }
            if let Some(raw) = read_entity_component_raw(entity, "Rock") {
                if rocks.len() >= MAX_ROCKS {
                    return Err(format!("ocean supports at most {MAX_ROCKS} Rock entities"));
                }
                let comp: RockComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} ocean.Rock: {e}", entity.id))?;
                comp.validate()?;
                rocks.insert(
                    entity.id.clone(),
                    RockEntry {
                        config: comp,
                        position: project.position_on_ground(entity),
                    },
                );
            }
        }

        let spectral_active = config.spectral.is_some();
        let spectral = match &config.spectral {
            Some(spec) => SpectralRuntime::from_config(spec, seed),
            None => SpectralRuntime::from_config(&SpectralConfig::default(), seed),
        };
        let water_y = project.game.environment.water_y;
        let terrain_snapshot = project.game.terrain().clone();
        let terrain_digest = world::fingerprint(&terrain_snapshot);
        let compiled_hydrology =
            CompiledHydrology::from_physics(&config.bodies, &config.dry, water_y, physics);

        let mut state = Self {
            tick: 0,
            world_seed: seed,
            water_y,
            config,
            spectral_active,
            spectral,
            air: AirState::EMPTY,
            impulses: Vec::new(),
            trail: TrailState::empty(),
            hulls,
            pieces,
            piece_parts,
            rocks,
            frame: [0.0; 3],
            bodies_frame: [0.0; 3],
            dry_frame: [0.0; 3],
            coast: [0.0; 2],
            shores: Default::default(),
            basis: Modes::EMPTY,
            sea_packet: waves::empty_sea(),
            modes_packet: [[0.0; 4]; 823],
            hull_packet: Vec::new(),
            hull_owners: Vec::new(),
            compiled_hydrology,
            terrain_snapshot,
            terrain_digest,
            live_ground: None,
        };
        state.rebuild_derived(physics);
        Ok(state)
    }

    fn compile_hydrology(&mut self, physics: Option<&Physics>) {
        self.compiled_hydrology = CompiledHydrology::from_physics(
            &self.config.bodies,
            &self.config.dry,
            // `water_y` has moved with the origin, and `moved` lifts the bodies that rest on it.
            self.water_y - self.bodies_frame[1],
            physics,
        )
        .moved(self.bodies_frame.into(), self.dry_frame.into());
        self.compiled_hydrology.level = self.water_y;
    }

    pub fn rebuild_sea_packet(&mut self) {
        if !self.spectral_active {
            self.sea_packet = waves::empty_sea();
            return;
        }
        let hull_count = self.hull_packet.len() / 4;
        let imp_count = self.impulses.len();
        let rock_count = self.rocks.len();

        let hull_off = waves::SEA_HEADER_WORDS;
        let imp_off = hull_off + hull_count * 4;
        let rock_off = imp_off + imp_count;
        let imp_tick_off = rock_off + rock_count;
        let shore_off = imp_tick_off + imp_count;
        let shores = self.shores.iter().rposition(Option::is_some).map_or(0, |last| last + 1);
        let total_words = (shore_off + shores).max(waves::SEA_MIN_WORDS);

        self.sea_packet.clear();
        self.sea_packet.resize(total_words, [0.0; 4]);
        self.spectral.pack_header(self.tick, &mut self.sea_packet);
        self.sea_packet[5] = [
            hull_count as f32,
            imp_count as f32,
            rock_count as f32,
            self.spectral.rain.clamp(0.0, 1.0),
        ];
        self.sea_packet[6] = [
            hull_off as f32,
            imp_off as f32,
            rock_off as f32,
            imp_tick_off as f32,
        ];
        self.sea_packet[7][..2].copy_from_slice(&self.coast);
        if shores > 0 {
            self.sea_packet[7][2..].copy_from_slice(&[shores as f32, shore_off as f32]);
        }
        for (i, shore) in self.shores.iter().enumerate() {
            if let Some(Shore { middle: [x, z], weight, .. }) = shore {
                self.sea_packet[shore_off + i] = [*x, *z, *weight, 0.0];
            }
        }
        self.sea_packet[hull_off..hull_off + hull_count * 4]
            .copy_from_slice(&self.hull_packet[..hull_count * 4]);
        for (i, imp) in self.impulses.iter().enumerate() {
            self.sea_packet[imp_off + i] = [imp.point[0], imp.point[1], imp.amplitude, imp.radius];
            self.sea_packet[imp_tick_off + i] = [imp.born_tick as f32, 0.0, 0.0, 0.0];
        }
        for (i, entry) in self.rocks.values().enumerate() {
            let [x, y, z] = entry.position;
            self.sea_packet[rock_off + i] = [x, z, entry.config.radius, y + entry.config.top];
        }
    }

    pub fn rebuild_derived(&mut self, physics: Option<&Physics>) {
        self.compile_hydrology(physics);
        if self.spectral_active {
            self.rebuild_sea_packet();
            self.basis = waves::prepare(&self.sea_packet, self.frame_xz());
            self.modes_packet = waves::pack_modes(&self.basis);
        } else {
            self.basis = Modes::EMPTY;
            self.sea_packet = waves::empty_sea();
            self.modes_packet = [[0.0; 4]; 823];
        }
    }

    fn frame_xz(&self) -> [f32; 2] {
        [self.frame[0], self.frame[2]]
    }

    /// Move every place in the world, in the state and in the packets made from it.
    fn shift(&mut self, delta: [f32; 3]) {
        let add = Vec3::from(delta);
        for frame in [&mut self.frame, &mut self.bodies_frame, &mut self.dry_frame] {
            shift_place(frame, delta);
        }
        let shores = self.shores.iter_mut().flatten().map(|shore| &mut shore.middle);
        for middle in shores.chain([&mut self.coast]) {
            *middle = (Vec2::from(*middle) + add.xz()).to_array();
        }
        self.water_y += add.y;
        self.spectral.level += add.y;
        if let Some(authored) = &mut self.config.spectral {
            authored.level += add.y;
        }
        for impulse in &mut self.impulses {
            impulse.point = (Vec2::from(impulse.point) + add.xz()).to_array();
        }
        for wake in self.trail.packets.iter_mut().filter(|p| p.impulse != 0.0) {
            wake.x += add.x;
            wake.z += add.z;
        }
        for rock in self.rocks.values_mut() {
            shift_place(&mut rock.position, delta);
        }
        for i in 0..(self.hull_packet.len() / 4) {
            shift_place(&mut self.hull_packet[4 * i], delta);
        }
        let hulls = self.hulls.values_mut().map(|h| &mut h.diag.center);
        for center in hulls.chain(self.pieces.values_mut().map(|p| &mut p.diag.center)) {
            // Zero until the first step.
            if *center != [0.0; 3] {
                shift_place(center, delta);
            }
        }
        let mut dry = std::mem::take(&mut self.compiled_hydrology.dry);
        let mut wakes = std::mem::take(&mut self.compiled_hydrology.wakes);
        dry.iter_mut().for_each(|deck| deck.center += add);
        wakes.iter_mut().for_each(|wake| wake.center += add.xz());
        self.rebuild_derived(None);
        self.compiled_hydrology.dry = dry;
        self.compiled_hydrology.wakes = wakes;
    }

    /// Take the ground as it is now. That of a streamed world comes and goes with its cells: it
    /// ends with the live ones, and it is that of the layer the frame's origin is in. The sea
    /// belongs to the layer that the level opened in, and its shore reaches farther.
    fn take_ground(&mut self, stage: &world::Stage) -> Result<()> {
        let Some(region) = stage.level.as_ref().and_then(|level| level.stream.as_ref()) else {
            self.terrain_snapshot = stage.terrain.clone();
            return Ok(());
        };
        let (world, origin) = (&region.world, region.origin);
        let size = world.grid.size as f32;
        let layer = origin[1] + (self.frame[1] / size).round() as i32;
        let live = region.cells.iter().map(|c| c[0].abs_diff(origin[0]).max(c[2].abs_diff(origin[2])));
        let near = world.stream.recenter() + (shelf::SIGHT / size).ceil() as u32;
        let reach = live.fold(near, u32::max);
        if !self.spectral_active || layer == origin[1] && region.span / 2 >= reach {
            self.terrain_snapshot = stage.terrain.clone();
            self.terrain_digest = format!("{origin:?}+{}", region.span);
            self.live_ground = None;
            return Ok(());
        }
        let digest = format!("{origin:?}+{layer}+{reach}");
        if self.terrain_digest != digest {
            self.terrain_snapshot = world.ground_of(origin, layer, reach)?;
            self.terrain_digest = digest;
        }
        self.live_ground = Some(stage.terrain.clone());
        Ok(())
    }
    pub(crate) fn live_ground(&self) -> &Terrain {
        self.live_ground.as_ref().unwrap_or(&self.terrain_snapshot)
    }

    /// Keep the coast around what the cells of a streamed world follow.
    fn follow(&mut self, ctx: &TickCtx<'_>) {
        let place = |id: &String| Some(Vec3::from(ctx.poses.get(id)?.translation).xz());
        let frame = Vec2::from(self.frame_xz());
        let region = ctx.stage.level.as_ref().and_then(|level| level.stream.as_ref());
        if let Some(region) = region {
            let focus = region.world.grid.focus.as_ref().and_then(place);
            keep_around(&mut self.coast, focus.unwrap_or(Vec2::ZERO), frame);
        }

        // Who else needs one: first the other actors that keep cells live, then the hulls that
        // leave a wake, those nearest to the coast first.
        let coast = Vec2::from(self.coast);
        let mut wanted = Vec::new();
        if let Some(region) = region {
            let others = region.world.stream.focus.iter().enumerate();
            wanted.extend(others.filter_map(|(i, id)| Some((0, i as f32, id, place(id)?))));
        }
        for (id, hull) in &self.hulls {
            let owns = self.shores.iter().flatten().any(|shore| shore.owner == *id);
            let Some(pose) = ctx.physics.pose(id).filter(|pose| pose.enabled) else {
                continue;
            };
            let through = Vec3::from(pose.velocity).xz() - Vec2::from(self.spectral.current);
            let wake = hydro::emission(hull.diag.immersion, hull.config.wake) > 0.001;
            let moves = wake && through.length_squared() > 0.25;
            if moves || owns {
                let at = Vec3::from(pose.translation).xz();
                // Two at the same distance must not take it from each other all the time.
                let away = at.distance(coast) * if owns { 0.7 } else { 1.0 };
                wanted.push((if moves { 1 } else { 2 }, away, id, at));
            }
        }
        wanted.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(b.2)));
        let mut picked: Vec<(&String, Vec2)> = Vec::new();
        for (_, _, id, at) in wanted {
            // What the detailed water of another covers needs none.
            let owns = self.shores.iter().flatten().any(|shore| shore.owner == *id);
            let apart = if owns { 44.0 } else { 52.0 };
            let others = picked.iter().map(|(_, at)| *at).chain([coast]);
            if picked.len() < SHORES && others.map(|o| apart_by(o, at)).all(|by| by > apart) {
                picked.push((id, at));
            }
        }

        for slot in &mut self.shores {
            let Some(shore) = slot else { continue };
            if let Some(i) = picked.iter().position(|(id, _)| **id == shore.owner) {
                keep_around(&mut shore.middle, picked.remove(i).1, frame);
                shore.weight = (shore.weight + SHORE_OPENS).min(1.0);
            } else {
                shore.owner.clear();
                shore.weight -= SHORE_CLOSES;
                if shore.weight <= 0.0 {
                    *slot = None;
                }
            }
        }
        for (id, at) in picked {
            let closing = |s: &Shore| s.owner.is_empty() && apart_by(s.middle.into(), at) < 44.0;
            if let Some(shore) = self.shores.iter_mut().flatten().find(|shore| closing(shore)) {
                shore.owner = id.clone();
            } else if let Some(slot) = self.shores.iter_mut().find(|slot| slot.is_none()) {
                let mut shore = Shore { owner: id.clone(), ..Shore::default() };
                keep_around(&mut shore.middle, at, frame);
                *slot = Some(shore);
            }
        }
    }

    /// Take the decks, the wakes and the hulls from the bodies as they are now. Answers with the
    /// owners of the hulls, which `rebuild_sea_packet` puts into the packet.
    fn read_bodies(&mut self, terrain: &Terrain, physics: &Physics, tick: u32) -> Vec<u64> {
        let seconds = tick as f32 / world::HZ as f32;
        self.compiled_hydrology.update_decks(|id| {
            let pose = physics.pose(id)?;
            pose.enabled.then_some((pose.translation, pose.rotation))
        });
        self.compiled_hydrology.update_wakes(terrain, Some(physics), seconds);
        if !self.spectral_active {
            return Vec::new();
        }
        let (keys, owners) = hydro::refresh(&mut self.hull_packet, physics, &self.hulls);
        self.hull_owners = owners;
        keys
    }

    fn pack_impulses(&mut self) {
        self.rebuild_sea_packet();
    }

    fn pack_rocks(&mut self) {
        self.rebuild_sea_packet();
    }

    fn prune_impulses(&mut self, tick: u32) {
        self.impulses.retain(|imp| tick.saturating_sub(imp.born_tick) < 20);
        self.pack_impulses();
    }

    fn resolve_weather(&mut self, ctx: &TickCtx<'_>) {
        let seconds = ctx.tick as f32 / world::HZ as f32;
        let query_point = Vec3::new(0.0, self.spectral.level + 10.0, 0.0);
        let (target_wind, rain) = if let Some(atmo) = ctx.atmosphere() {
            let s = atmo.sample(query_point, seconds);
            ([s.wind.x, s.wind.z], s.rain)
        } else {
            let w = &ctx.stage.weather;
            let mut sum = 0.0f32;
            let mut drift = Vec3::ZERO;
            for v in &ctx.stage.atmosphere.volumes {
                let d = v.sample(query_point, seconds, w.wind);
                sum += d;
                drift += Vec3::from(v.velocity) * d;
            }
            if sum > 0.0 {
                drift /= sum;
            }
            let [dx, dz, _] = bearing(self.spectral.authored_wind[0], self.spectral.authored_wind[1]);
            (
                [w.wind * 5.0 * dx + drift.x, w.wind * 5.0 * dz + drift.z],
                w.rain,
            )
        };
        let [x, z, speed] = bearing(
            self.spectral.authored_wind[0]
                + self.spectral.weather * (target_wind[0] - self.spectral.authored_wind[0]),
            self.spectral.authored_wind[1]
                + self.spectral.weather * (target_wind[1] - self.spectral.authored_wind[1]),
        );
        self.spectral.wind_speed = speed.min(50.0);
        self.spectral.wind_dir = [x, z];
        self.spectral.rain = rain.clamp(0.0, 1.0);
        self.spectral.pack_header(self.tick, &mut self.sea_packet);
    }

    fn sample_spectral_raw(&self, p: [f32; 3]) -> ((f32, [f32; 3], [f32; 3]), f32, bool, f32) {
        let (mut water, bottom, wet) =
            shelf::contact_at(&self.sea_packet, &self.basis, &self.terrain_snapshot, p);
        if wet {
            self.trail
                .sample(&self.sea_packet, p[0], p[2], &mut water, bottom);
        }
        let n = water.1;
        let slope = sqrt_f32(n[0] * n[0] + n[2] * n[2]);
        let foam = if wet && (self.sea_packet[4][1] as u32 & source_bits::WHITECAPS != 0) {
            ((slope - 0.27) * 3.0).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (water, bottom, wet, foam)
    }

    pub fn update_hulls_packet(&mut self, packet: hydro::Packet) {
        self.hull_packet = packet;
        self.rebuild_sea_packet();
    }
}

fn bounded_to_sample(s: &crate::hydrology::BoundedSurface) -> WaterSurfaceSample {
    WaterSurfaceSample {
        height: s.height,
        normal: s.normal,
        velocity: s.velocity,
        foam: s.foam,
        wake: s.wake,
        edge: s.edge,
        density: s.density,
        drag: s.drag,
        is_waterfall: s.kind == WaterKind::Waterfall,
        kind: s.kind as u8,
    }
}

impl WaterField for OceanState {
    fn sample(&self, point: Vec3, seconds: f32) -> Option<WaterSurfaceSample> {
        self.sample_for_body(point, seconds, None, None)
    }

    fn sample_for_body(
        &self,
        point: Vec3,
        seconds: f32,
        owner: Option<&str>,
        deck_pose: Option<&dyn Fn(&str) -> Option<(Vec3, Quat)>>,
    ) -> Option<WaterSurfaceSample> {
        if !point.is_finite() || !seconds.is_finite() {
            return None;
        }
        if self
            .compiled_hydrology
            .clipped_with_pose(point, owner, deck_pose)
        {
            return None;
        }

        // 1. Bounded hydrology pool + waterfall-above-pool rule.
        let bounded_pool = self
            .compiled_hydrology
            .for_body_bounded(point.xz(), seconds, owner, deck_pose)
            .map(|s| bounded_to_sample(&s));
        let fall = self
            .compiled_hydrology
            .fall(point, owner, deck_pose)
            .map(|s| bounded_to_sample(&s));

        // 2. Spectral ocean surface (if active).
        let spectral = if self.spectral_active {
            let ((h, n, v), _, wet, foam) = self.sample_spectral_raw(point.into());
            if wet
                && !self
                    .compiled_hydrology
                    .clipped_with_pose(Vec3::new(point.x, h, point.z), owner, deck_pose)
            {
                Some(WaterSurfaceSample {
                    height: h,
                    normal: Vec3::from(n),
                    velocity: Vec3::from(v),
                    foam,
                    wake: 0.0,
                    edge: 1.0e6,
                    density: self.spectral.density / 1000.0,
                    drag: 2.5,
                    is_waterfall: false,
                    kind: WaterKind::Ocean as u8,
                })
            } else {
                None
            }
        } else {
            None
        };

        // 3. Merge bounded pool + spectral (higher wet surface wins).
        let pool = match (bounded_pool, spectral) {
            (Some(b), Some(s)) => Some(if b.height >= s.height { b } else { s }),
            (Some(b), None) => Some(b),
            (None, Some(s)) => Some(s),
            (None, None) => None,
        };

        // Apply waterfall precedence: above lower pool -> waterfall; submerged in lower pool -> pool.
        if let Some(sheet) = fall {
            return if let Some(pooled) = pool
                && point.y < pooled.height
                && pooled.height < sheet.height
            {
                Some(pooled)
            } else {
                Some(sheet)
            };
        }

        if pool.is_some() {
            return pool;
        }

        // 4. Fallback to legacy Terrain.water if neither spectral nor bounded bodies are active.
        if !self.spectral_active && !self.compiled_hydrology.configured {
            return self
                .compiled_hydrology
                .for_body(self.live_ground(), point.xz(), seconds, owner, deck_pose)
                .map(|s| bounded_to_sample(&s));
        }

        None
    }

    fn is_clipped(
        &self,
        point: Vec3,
        owner: Option<&str>,
        deck_pose: Option<&dyn Fn(&str) -> Option<(Vec3, Quat)>>,
    ) -> bool {
        self.compiled_hydrology
            .clipped_with_pose(point, owner, deck_pose)
    }

    fn waterfall(
        &self,
        point: Vec3,
        owner: Option<&str>,
        deck_pose: Option<&dyn Fn(&str) -> Option<(Vec3, Quat)>>,
    ) -> Option<WaterSurfaceSample> {
        self.compiled_hydrology
            .fall(point, owner, deck_pose)
            .map(|s| bounded_to_sample(&s))
    }

    fn rest_height(&self, x: f32, z: f32) -> Option<f32> {
        let mut best: Option<f32> = None;
        if self.compiled_hydrology.configured {
            best = self
                .compiled_hydrology
                .rest_height(self.live_ground(), x, z);
        }
        if self.spectral_active {
            let h = self.spectral.level;
            if !self
                .compiled_hydrology
                .clipped(Vec3::new(x, h, z), None)
                && self.terrain_snapshot.ground(x, z).is_none_or(|g| g < h)
            {
                best = Some(best.map_or(h, |prev| prev.max(h)));
            }
        }
        if !self.compiled_hydrology.configured && !self.spectral_active {
            return self
                .compiled_hydrology
                .rest_height(self.live_ground(), x, z);
        }
        best
    }

    fn bank(&self, x: f32, z: f32) -> f32 {
        if !self.compiled_hydrology.configured && !self.spectral_active {
            return self.compiled_hydrology.bank(self.live_ground(), x, z);
        }
        let mut best = 1000.0f32;
        if self.compiled_hydrology.configured {
            best = best.min(self.compiled_hydrology.bank(self.live_ground(), x, z));
        }
        if self.spectral_active {
            let h = self.spectral.level;
            if !self
                .compiled_hydrology
                .clipped(Vec3::new(x, h, z), None)
            {
                let floor = self.terrain_snapshot.height(x, z);
                best = best.min((floor - h - 0.06) * 2.8);
            }
        }
        best
    }

    fn sand_fraction(&self, x: f32, z: f32, height: f32, noise: f32) -> f32 {
        if !self.compiled_hydrology.configured && !self.spectral_active {
            return self
                .compiled_hydrology
                .sand_fraction(self.live_ground(), x, z, height, noise);
        }
        let mut best = 0.0f32;
        if self.compiled_hydrology.configured {
            best = best.max(self.compiled_hydrology.sand_fraction(
                self.live_ground(),
                x,
                z,
                height,
                noise,
            ));
        }
        if self.spectral_active {
            let h = self.spectral.level;
            if !self
                .compiled_hydrology
                .clipped(Vec3::new(x, h, z), None)
            {
                let tint = 1.0 - shelf::smooth(h + 0.04, h + 0.55, height + (noise - 0.48) * 0.28);
                best = best.max(tint);
            }
        }
        best
    }
}

// ============================================================================
// Canonical Little-Endian Binary Snapshot / Restore (PluginState)
// ============================================================================

struct Writer(Vec<u8>);

impl Writer {
    fn new() -> Self {
        Self(Vec::with_capacity(2048))
    }
    fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        let bits = if v == 0.0 { 0u32 } else { v.to_bits() };
        self.u32(bits);
    }
    fn f32s(&mut self, slice: &[f32]) {
        for &v in slice {
            self.f32(v);
        }
    }
    fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.bytes(s.as_bytes());
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "ocean snapshot overflow".to_string())?;
        if end > self.data.len() {
            return Err("truncated ocean snapshot".into());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn bool(&mut self) -> Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(format!("invalid bool byte {other} in ocean snapshot")),
        }
    }
    fn u32(&mut self) -> Result<u32> {
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(u32::from_le_bytes(b))
    }
    fn u64(&mut self) -> Result<u64> {
        let b: [u8; 8] = self.take(8)?.try_into().unwrap();
        Ok(u64::from_le_bytes(b))
    }
    fn f32(&mut self) -> Result<f32> {
        let v = f32::from_bits(self.u32()?);
        if !v.is_finite() {
            return Err("non-finite float in ocean snapshot".into());
        }
        Ok(if v == 0.0 { 0.0 } else { v })
    }
    fn f32_array<const N: usize>(&mut self) -> Result<[f32; N]> {
        let mut out = [0.0; N];
        for slot in &mut out {
            *slot = self.f32()?;
        }
        Ok(out)
    }
    fn string(&mut self, max_len: usize) -> Result<String> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err("string exceeds limit in ocean snapshot".into());
        }
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|e| format!("invalid utf-8 in ocean snapshot: {e}"))
    }
}

fn normalize_json_floats(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(normalize_json_floats),
        Value::Object(o) => o.values_mut().for_each(normalize_json_floats),
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if f == 0.0 {
                    *n = serde_json::Number::from(0);
                }
            }
        }
        _ => {}
    }
}

impl PluginState for OceanState {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
    fn clone_box(&self) -> Box<dyn PluginState> {
        Box::new(self.clone())
    }

    fn snapshot(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.bytes(SNAPSHOT_MAGIC);
        w.u32(SNAPSHOT_VERSION);
        w.u32(self.tick);
        w.u32(self.world_seed);
        w.f32(self.water_y);

        // Config as canonical JSON.
        let mut cfg_val = serde_json::to_value(&self.config).unwrap_or(Value::Null);
        normalize_json_floats(&mut cfg_val);
        let cfg_bytes = serde_json::to_vec(&cfg_val).unwrap_or_default();
        w.u32(cfg_bytes.len() as u32);
        w.bytes(&cfg_bytes);

        // Spectral runtime
        w.bool(self.spectral_active);
        let s = &self.spectral;
        w.f32(s.level);
        w.f32s(&s.authored_wind);
        w.f32s(&s.wind_dir);
        w.f32(s.wind_speed);
        w.f32(s.fetch);
        w.f32s(&s.current);
        w.f32s(&s.swell_a);
        w.f32s(&s.swell_b);
        w.u32(s.seed);
        w.u32(s.sources);
        w.f32(s.weather);
        w.f32(s.foam_life);
        w.f32(s.density);
        w.f32(s.rain);

        // Air state
        w.bool(self.air.active);
        w.u32(self.air.source_tick);
        w.u32(self.air.received_tick);
        w.u32(self.air.response_ticks);
        w.f32s(&self.air.mean);
        w.f32s(&self.air.gust);
        w.f32s(&self.air.applied);
        w.bool(self.air.clipped);
        w.f32(self.air.rain);

        // Impulses
        let imp_len = self.impulses.len().min(MAX_IMPULSES);
        w.u32(imp_len as u32);
        for imp in &self.impulses[..imp_len] {
            w.f32s(&imp.point);
            w.f32(imp.amplitude);
            w.f32(imp.radius);
            w.u32(imp.born_tick);
        }

        // Trail (dynamic)
        w.u32(self.trail.active_count as u32);
        w.u32(self.trail.packets.len() as u32);
        for p in &self.trail.packets {
            w.f32(p.x);
            w.f32(p.z);
            w.f32(p.fx);
            w.f32(p.fz);
            w.f32(p.half);
            w.f32(p.beam);
            w.f32(p.impulse);
            w.f32(p.age);
            w.f32(p.variance);
            w.u64(p.owner);
        }
        w.bytes(&self.trail.oldest);

        // Hulls (BTreeMap order)
        w.u32(self.hulls.len() as u32);
        for (id, entry) in &self.hulls {
            w.str(id);
            w.bool(entry.config.bow_minus_z);
            for col in &entry.config.columns {
                w.f32s(col);
            }
            w.f32s(&entry.config.heights);
            w.f32(entry.config.density);
            w.f32s(&entry.config.drag);
            w.f32s(&entry.config.lift);
            w.f32(entry.config.damping);
            w.f32(entry.config.friction);
            w.f32(entry.config.spin);
            w.f32(entry.config.ballast);
            w.f32(entry.config.wake);
            // Live diagnostics
            w.u32(entry.diag.geometry);
            w.f32(entry.diag.capacity);
            w.f32(entry.diag.section_area);
            w.f32(entry.diag.displacement);
            w.f32s(&entry.diag.center);
            w.f32(entry.diag.immersion);
            w.f32s(&entry.diag.load);
            w.f32s(&entry.diag.buoyancy);
            w.f32s(&entry.diag.drag_force);
            w.f32s(&entry.diag.lift_force);
            w.f32s(&entry.diag.moment);
            for row in &entry.diag.contact_frame {
                w.f32s(row);
            }
        }

        // Pieces (BTreeMap order)
        w.u32(self.pieces.len() as u32);
        for (id, entry) in &self.pieces {
            w.str(id);
            w.u32(entry.config.model);
            w.f32s(&entry.config.column);
            w.f32s(&entry.config.half_extents);
            w.f32(entry.config.density);
            w.f32s(&entry.config.drag);
            w.f32(entry.config.damping);
            w.f32(entry.config.spin);
            w.f32(entry.config.friction);
            w.u32(entry.diag.geometry);
            w.f32(entry.diag.displacement);
            w.f32(entry.diag.capacity);
            w.f32(entry.diag.section_area);
            w.f32s(&entry.diag.center);
            w.f32s(&entry.diag.buoyancy);
            w.f32s(&entry.diag.drag_force);
            w.f32s(&entry.diag.moment);
        }

        // PieceParts (BTreeMap order, dynamic Vecs)
        w.u32(self.piece_parts.len() as u32);
        for (id, parts) in &self.piece_parts {
            w.str(id);
            w.u32(parts.count);
            w.u32(parts.orientations.len() as u32);
            for q in &parts.orientations {
                w.f32s(q);
            }
            w.u32(parts.columns.len() as u32);
            for c in &parts.columns {
                w.f32s(c);
            }
            w.u32(parts.half_extents.len() as u32);
            for e in &parts.half_extents {
                w.f32s(e);
            }
        }

        // Rocks (BTreeMap order)
        w.u32(self.rocks.len() as u32);
        for (id, rock) in &self.rocks {
            w.str(id);
            w.f32(rock.config.radius);
            w.f32(rock.config.top);
            w.f32s(&rock.position);
        }

        // Only a streamed world has these.
        let frames = [self.frame, self.bodies_frame, self.dry_frame];
        let shores = self.shores.iter().any(Option::is_some);
        if frames != [[0.0; 3]; 3] || self.coast != [0.0; 2] || shores {
            frames.iter().for_each(|frame| w.f32s(frame));
            w.f32s(&self.coast);
        }
        if shores {
            for shore in &self.shores {
                w.bool(shore.is_some());
                if let Some(shore) = shore {
                    w.f32s(&shore.middle);
                    w.f32(shore.weight);
                    w.str(&shore.owner);
                }
            }
        }

        w.0
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut r = Reader::new(bytes);
        if r.take(4)? != SNAPSHOT_MAGIC {
            return Err("invalid pe-ocean snapshot magic".into());
        }
        let ver = r.u32()?;
        if ver != SNAPSHOT_VERSION {
            return Err(format!("unsupported pe-ocean snapshot version {ver}"));
        }
        let tick = r.u32()?;
        let world_seed = r.u32()?;
        let water_y = r.f32()?;

        let cfg_len = r.u32()? as usize;
        if cfg_len > SNAPSHOT_CONFIG_MAX_BYTES {
            return Err("pe-ocean snapshot config exceeds limit".into());
        }
        let cfg_bytes = r.take(cfg_len)?;
        let config: OceanConfig = world::parse_json_slice(cfg_bytes)?;
        config.validate()?;

        let spectral_active = r.bool()?;
        let spectral = SpectralRuntime {
            level: r.f32()?,
            authored_wind: r.f32_array()?,
            wind_dir: r.f32_array()?,
            wind_speed: r.f32()?,
            fetch: r.f32()?,
            current: r.f32_array()?,
            swell_a: r.f32_array()?,
            swell_b: r.f32_array()?,
            seed: r.u32()?,
            sources: r.u32()?,
            weather: r.f32()?,
            foam_life: r.f32()?,
            density: r.f32()?,
            rain: r.f32()?,
        };

        let air = AirState {
            active: r.bool()?,
            source_tick: r.u32()?,
            received_tick: r.u32()?,
            response_ticks: r.u32()?,
            mean: r.f32_array()?,
            gust: r.f32_array()?,
            applied: r.f32_array()?,
            clipped: r.bool()?,
            rain: r.f32()?,
        };

        let imp_len = r.u32()? as usize;
        if imp_len > MAX_IMPULSES {
            return Err("pe-ocean snapshot impulse count out of bounds".into());
        }
        let mut impulses = Vec::with_capacity(imp_len);
        for _ in 0..imp_len {
            impulses.push(RippleImpulse {
                point: r.f32_array()?,
                amplitude: r.f32()?,
                radius: r.f32()?,
                born_tick: r.u32()?,
            });
        }

        let active_count = r.u32()? as usize;
        let pkt_len = r.u32()? as usize;
        if active_count > pkt_len || pkt_len > world::budgets::SAFE_MAX_COUNT {
            return Err("pe-ocean snapshot trail count out of bounds".into());
        }
        let mut packets = Vec::with_capacity(pkt_len);
        for _ in 0..pkt_len {
            packets.push(Dipole {
                x: r.f32()?,
                z: r.f32()?,
                fx: r.f32()?,
                fz: r.f32()?,
                half: r.f32()?,
                beam: r.f32()?,
                impulse: r.f32()?,
                age: r.f32()?,
                variance: r.f32()?,
                owner: r.u64()?,
            });
        }
        let oldest = r.take(pkt_len)?.to_vec();
        let trail = TrailState {
            packets,
            oldest,
            active_count,
        };

        let hull_len = r.u32()? as usize;
        if hull_len > MAX_HULLS {
            return Err("pe-ocean snapshot hull count out of bounds".into());
        }
        let mut hulls = BTreeMap::new();
        for _ in 0..hull_len {
            let id = r.string(128)?;
            let bow_minus_z = r.bool()?;
            let mut columns = [[0.0; 4]; 12];
            for col in &mut columns {
                *col = r.f32_array()?;
            }
            let heights = r.f32_array()?;
            let cfg = HullComponent {
                bow_minus_z,
                columns,
                heights,
                density: r.f32()?,
                drag: r.f32_array()?,
                lift: r.f32_array()?,
                damping: r.f32()?,
                friction: r.f32()?,
                spin: r.f32()?,
                ballast: r.f32()?,
                wake: r.f32()?,
            };
            let diag = crate::schema::HullDiagnostics {
                geometry: r.u32()?,
                capacity: r.f32()?,
                section_area: r.f32()?,
                displacement: r.f32()?,
                center: r.f32_array()?,
                immersion: r.f32()?,
                load: r.f32_array()?,
                buoyancy: r.f32_array()?,
                drag_force: r.f32_array()?,
                lift_force: r.f32_array()?,
                moment: r.f32_array()?,
                contact_frame: [r.f32_array()?, r.f32_array()?, r.f32_array()?],
            };
            hulls.insert(id, HullEntry { config: cfg, diag });
        }

        let piece_len = r.u32()? as usize;
        if piece_len > MAX_PIECES {
            return Err("pe-ocean snapshot piece count out of bounds".into());
        }
        let mut pieces = BTreeMap::new();
        for _ in 0..piece_len {
            let id = r.string(128)?;
            let cfg = PieceComponent {
                model: r.u32()?,
                column: r.f32_array()?,
                half_extents: r.f32_array()?,
                density: r.f32()?,
                drag: r.f32_array()?,
                damping: r.f32()?,
                spin: r.f32()?,
                friction: r.f32()?,
            };
            let diag = crate::schema::PieceDiagnostics {
                geometry: r.u32()?,
                displacement: r.f32()?,
                capacity: r.f32()?,
                section_area: r.f32()?,
                center: r.f32_array()?,
                buoyancy: r.f32_array()?,
                drag_force: r.f32_array()?,
                moment: r.f32_array()?,
            };
            pieces.insert(id, PieceEntry { config: cfg, diag });
        }

        let parts_len = r.u32()? as usize;
        if parts_len > MAX_PIECES {
            return Err("pe-ocean snapshot piece_parts count out of bounds".into());
        }
        let mut piece_parts = BTreeMap::new();
        for _ in 0..parts_len {
            let id = r.string(128)?;
            let count = r.u32()?;
            let orient_len = r.u32()? as usize;
            if orient_len > MAX_COMPOUND_PARTS {
                return Err("pe-ocean snapshot piece_parts orientations out of bounds".into());
            }
            let mut orientations = Vec::with_capacity(orient_len);
            for _ in 0..orient_len {
                orientations.push(r.f32_array()?);
            }
            let col_len = r.u32()? as usize;
            if col_len > MAX_COMPOUND_PARTS {
                return Err("pe-ocean snapshot piece_parts columns out of bounds".into());
            }
            let mut columns = Vec::with_capacity(col_len);
            for _ in 0..col_len {
                columns.push(r.f32_array()?);
            }
            let ext_len = r.u32()? as usize;
            if ext_len > MAX_COMPOUND_PARTS {
                return Err("pe-ocean snapshot piece_parts extents out of bounds".into());
            }
            let mut half_extents = Vec::with_capacity(ext_len);
            for _ in 0..ext_len {
                half_extents.push(r.f32_array()?);
            }
            piece_parts.insert(
                id,
                PiecePartsComponent {
                    count,
                    orientations,
                    columns,
                    half_extents,
                },
            );
        }

        let rock_len = r.u32()? as usize;
        if rock_len > MAX_ROCKS {
            return Err("pe-ocean snapshot rock count out of bounds".into());
        }
        let mut rocks = BTreeMap::new();
        for _ in 0..rock_len {
            let id = r.string(128)?;
            let radius = r.f32()?;
            let top = r.f32()?;
            let position = r.f32_array()?;
            rocks.insert(
                id,
                RockEntry {
                    config: RockComponent { radius, top },
                    position,
                },
            );
        }

        let mut frames = [[0.0; 3]; 3];
        if r.pos < r.data.len() {
            for frame in &mut frames {
                *frame = r.f32_array()?;
            }
        }
        let coast = if r.pos < r.data.len() { r.f32_array()? } else { [0.0; 2] };
        let mut shores: [Option<Shore>; SHORES] = Default::default();
        if r.pos < r.data.len() {
            for shore in &mut shores {
                if r.bool()? {
                    let (middle, weight) = (r.f32_array()?, r.f32()?);
                    *shore = Some(Shore { middle, weight, owner: r.string(256)? });
                }
            }
        }
        if r.pos != r.data.len() {
            return Err("trailing bytes in pe-ocean snapshot".into());
        }

        self.tick = tick;
        self.world_seed = world_seed;
        self.water_y = water_y;
        self.config = config;
        self.spectral_active = spectral_active;
        self.spectral = spectral;
        self.air = air;
        self.impulses = impulses;
        self.trail = trail;
        self.hulls = hulls;
        self.pieces = pieces;
        self.piece_parts = piece_parts;
        self.rocks = rocks;
        [self.frame, self.bodies_frame, self.dry_frame] = frames;
        self.coast = coast;
        self.shores = shores;
        self.rebuild_derived(None);
        Ok(())
    }
}

// ============================================================================
// SimPlugin implementation for OceanPlugin
// ============================================================================

impl SimPlugin for OceanPlugin {
    fn id(&self) -> PluginId {
        "ocean"
    }

    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }

    fn optional_dependencies(&self) -> &'static [PluginId] {
        &["atmosphere"]
    }

    fn is_active(&self, project: &Project) -> bool {
        let configured = project
            .game
            .plugin_configs
            .get("ocean")
            .is_some_and(|v| !matches!(v, Value::Bool(false)));
        configured || project.game.terrain().water != Water::Dry
    }

    fn validate_project(&self, project: &Project) -> Vec<Issue> {
        OceanConfig::validate_project_issues(project)
    }

    fn build_static_water_field(
        &self,
        project: &Project,
        physics: Option<&Physics>,
    ) -> Option<Box<dyn WaterField>> {
        if !self.is_active(project) {
            return None;
        }
        let config = OceanConfig::from_project(project).ok()?.unwrap_or_default();
        let state = OceanState::from_project(project, config, project.game.seed, physics).ok()?;
        Some(Box::new(state))
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        let config = if ctx.config.is_null() {
            OceanConfig::from_project(ctx.project)?.unwrap_or_default()
        } else {
            OceanConfig::from_value(ctx.config)?
        };
        let state = OceanState::from_project(ctx.project, config, ctx.seed, None)?;
        Ok(Box::new(state))
    }

    fn pre_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let ocean = state
            .as_any_mut()
            .downcast_mut::<OceanState>()
            .ok_or("invalid OceanState")?;
        ocean.tick = ctx.tick;
        ocean.water_y = ctx.stage.water_y;
        ocean.take_ground(ctx.stage)?;
        let seconds = ctx.tick as f32 / world::HZ as f32;

        // 1. Update bounded hydrology dry decks & cosmetic wakes.
        {
            let physics_ref = &*ctx.physics;
            ocean.compiled_hydrology.level = ctx.stage.water_y;
            ocean.compiled_hydrology.update_decks(|id| {
                let pose = physics_ref.pose(id)?;
                pose.enabled.then_some((pose.translation, pose.rotation))
            });
            ocean
                .compiled_hydrology
                .update_wakes(&ctx.stage.terrain, Some(physics_ref), seconds);
        }

        if !ocean.spectral_active {
            return Ok(());
        }

        if ocean.rocks.len() > MAX_ROCKS {
            return Err(format!("ocean supports at most {MAX_ROCKS} Rock entities"));
        }
        if ocean.hulls.len() > MAX_HULLS {
            return Err(format!("ocean supports at most {MAX_HULLS} Hull entities"));
        }

        ocean.follow(ctx);

        // Refresh rock world positions from physics / presentation poses.
        for (id, rock) in ocean.rocks.iter_mut() {
            if let Some(pose) = ctx.physics.pose(id) {
                rock.position = pose.translation;
            } else if let Some(pres) = ctx.poses.get(id) {
                rock.position = pres.translation;
            }
        }
        ocean.pack_rocks();

        // Prune expired impulses and inject scheduled ripples for this tick.
        ocean.prune_impulses(ctx.tick);
        let scheduled: Vec<_> = ocean
            .config
            .ripples
            .iter()
            .filter(|r| r.tick == ctx.tick)
            .copied()
            .collect();
        for r in scheduled {
            if ocean.impulses.len() < MAX_IMPULSES {
                let [dx, dz] = ocean.frame_xz();
                ocean.impulses.push(RippleImpulse {
                    point: [r.point[0] + dx, r.point[1] + dz],
                    amplitude: r.amplitude,
                    radius: r.radius,
                    born_tick: ctx.tick,
                });
            }
        }
        ocean.pack_impulses();

        // Weather + optional script airflow coupling.
        ocean.resolve_weather(ctx);
        ocean.air.update(&mut ocean.sea_packet);
        ocean.spectral.wind_dir = [ocean.sea_packet[1][0], ocean.sea_packet[1][1]];
        ocean.spectral.wind_speed = ocean.sea_packet[0][2];
        ocean.spectral.rain = ocean.sea_packet[5][3];

        // Prepare spectral basis and GPU modes packet.
        ocean.basis = waves::prepare(&ocean.sea_packet, ocean.frame_xz());
        ocean.modes_packet = waves::pack_modes(&ocean.basis);

        // Prepare previous-tick pressure dipole factors.
        let pressure = ocean.trail.prepare();
        let step_frame = StepFrame {
            dt: ctx.dt,
            gravity: ctx.physics.config().gravity,
        };
        let sea_copy = ocean.sea_packet.clone();
        let basis_copy = ocean.basis;
        let trail_copy = ocean.trail.clone();
        let terrain_ref = &ocean.terrain_snapshot;
        let hydrology_ref = &ocean.compiled_hydrology;

        let (hulls_packet, owners) = hydro::step(
            &step_frame,
            ctx.physics,
            &mut ocean.hulls,
            &mut ocean.pieces,
            &ocean.piece_parts,
            |owner, center, radii| trail_copy.incident(owner, center, radii, &pressure),
            |mask, p| {
                let [x, _, z] = p;
                let (mut surface, bottom, wet) =
                    shelf::contact_at(&sea_copy, &basis_copy, terrain_ref, p);
                if wet && !hydrology_ref.clipped(Vec3::new(x, surface.0, z), None) {
                    if !mask.is_empty() {
                        trail_copy.incoming(
                            &sea_copy,
                            mask,
                            x,
                            z,
                            &mut surface,
                            bottom,
                            &pressure,
                        );
                    }
                    surface
                } else {
                    (-100_000.0, [0.0, 1.0, 0.0], [0.0; 3])
                }
            },
        )?;
        ocean.update_hulls_packet(hulls_packet);
        ocean.hull_owners = owners;
        Ok(())
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let ocean = state
            .as_any_mut()
            .downcast_mut::<OceanState>()
            .ok_or("invalid OceanState")?;
        let owner_keys = ocean.read_bodies(&ctx.stage.terrain, ctx.physics, ctx.tick);
        if !ocean.spectral_active {
            return Ok(());
        }

        for (id, rock) in ocean.rocks.iter_mut() {
            if let Some(pose) = ctx.physics.pose(id) {
                rock.position = pose.translation;
            } else if let Some(pres) = ctx.poses.get(id) {
                rock.position = pres.translation;
            }
        }
        ocean.rebuild_sea_packet();

        ocean.trail.step(&ocean.sea_packet, ocean.tick, &owner_keys);
        Ok(())
    }

    fn shift_frame(&self, state: &mut dyn PluginState, delta: [f32; 3]) -> Result<()> {
        let ocean = state
            .as_any_mut()
            .downcast_mut::<OceanState>()
            .ok_or("invalid OceanState")?;
        ocean.shift(delta);
        Ok(())
    }

    fn refresh(&self, state: &mut dyn PluginState, stage: &world::Stage, physics: &Physics) -> Result<()> {
        let ocean = state
            .as_any_mut()
            .downcast_mut::<OceanState>()
            .ok_or("invalid OceanState")?;
        ocean.take_ground(stage)?;
        ocean.read_bodies(&stage.terrain, physics, ocean.tick);
        ocean.rebuild_sea_packet();
        Ok(())
    }

    fn water_field<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn WaterField> {
        state
            .as_any()
            .downcast_ref::<OceanState>()
            .map(|s| s as &dyn WaterField)
    }

    fn carry(
        &self,
        prev: &dyn PluginState,
        next: &mut dyn PluginState,
        carry: &world::levels::Carry,
    ) -> Result<()> {
        let (Some(old), Some(new)) = (
            prev.as_any().downcast_ref::<OceanState>(),
            next.as_any_mut().downcast_mut::<OceanState>(),
        ) else {
            return Ok(());
        };
        if carry.weather || carry.extensions.contains("ocean") {
            new.spectral_active = old.spectral_active;
            new.spectral = old.spectral;
            new.air = old.air;
        }
        for id in &carry.entities {
            if let Some(h) = old.hulls.get(id) {
                if new.hulls.len() < MAX_HULLS || new.hulls.contains_key(id) {
                    new.hulls.insert(id.clone(), h.clone());
                }
            }
            if let Some(p) = old.pieces.get(id) {
                if new.pieces.len() < MAX_PIECES || new.pieces.contains_key(id) {
                    new.pieces.insert(id.clone(), p.clone());
                }
            }
            if let Some(pp) = old.piece_parts.get(id) {
                new.piece_parts.insert(id.clone(), pp.clone());
            }
            if let Some(r) = old.rocks.get(id) {
                if new.rocks.len() < MAX_ROCKS || new.rocks.contains_key(id) {
                    new.rocks.insert(id.clone(), *r);
                }
            }
        }
        // Reset transient wake/ripple histories on level handoff.
        new.trail = TrailState::empty();
        new.impulses.clear();
        new.hull_packet.clear();
        new.hull_owners.clear();
        new.rebuild_derived(None);
        Ok(())
    }

    fn script_schema(&self) -> PluginScriptSchema {
        let vec2 = json!({"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2});
        let vec3 = json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3});
        let vec4 = json!({"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4});
        let accepted = json!({"type": "object", "required": ["accepted"], "properties": {"accepted": {"type": "boolean"}}});
        let point_param = json!({"type": "object", "required": ["point"], "properties": {"point": vec3}});

        PluginScriptSchema {
            components: vec![
                ComponentSchemaDesc {
                    name: HullComponent::COMPONENT_NAME,
                    summary: HullComponent::COMPONENT_SUMMARY,
                    schema: HullComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: PieceComponent::COMPONENT_NAME,
                    summary: PieceComponent::COMPONENT_SUMMARY,
                    schema: PieceComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: PiecePartsComponent::COMPONENT_NAME,
                    summary: PiecePartsComponent::COMPONENT_SUMMARY,
                    schema: PiecePartsComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: RockComponent::COMPONENT_NAME,
                    summary: RockComponent::COMPONENT_SUMMARY,
                    schema: RockComponent::component_schema(),
                },
            ],
            methods: vec![
                ScriptMethodDesc::command(
                    "configure",
                    "Configure spectral ocean state (and optional bounded water bodies/dry decks).",
                    json!({
                        "type": "object",
                        "properties": {
                            "level": {"type": "number", "minimum": -9000, "maximum": 9000},
                            "wind": vec2,
                            "fetch": {"type": "number", "minimum": 1, "maximum": 10000000},
                            "current": vec2,
                            "swellA": vec4,
                            "swellB": vec4,
                            "seed": {"type": "integer", "minimum": 0, "maximum": 16777215},
                            "sources": {"type": "integer", "minimum": 0, "maximum": 511},
                            "weather": {"type": "number", "minimum": 0, "maximum": 1},
                            "foamLife": {"type": "number", "minimum": 0.05, "maximum": 10},
                            "density": {"type": "number", "minimum": 1, "maximum": 2000},
                            "sprayCapacity": {"type": "integer", "minimum": 64, "maximum": MAX_SPRAY_CAPACITY},
                            "bodies": {"type": "array"},
                            "dry": {"type": "array"}
                        }
                    }),
                    accepted.clone(),
                ),
                ScriptMethodDesc::command(
                    "sources",
                    "Set the 9-bit spectral source bitmask (0..=511).",
                    json!({"type": "object", "required": ["enabled"], "properties": {"enabled": {"type": "integer", "minimum": 0, "maximum": 511}}}),
                    accepted.clone(),
                ),
                ScriptMethodDesc::command(
                    "airflow",
                    "Bind script-mediated horizontal airflow and rain coupling.",
                    json!({
                        "type": "object",
                        "required": ["enabled", "mean", "gust", "sourceTick", "responseTicks"],
                        "properties": {
                            "enabled": {"type": "boolean"},
                            "mean": vec3,
                            "gust": vec3,
                            "rain": {"type": "number", "minimum": -1, "maximum": 1},
                            "sourceTick": {"type": "integer", "minimum": 0},
                            "responseTicks": {"type": "integer", "minimum": 0, "maximum": 3600}
                        }
                    }),
                    accepted.clone(),
                ),
                ScriptMethodDesc::query(
                    "flow",
                    "Inspect current script-mediated airflow filter state.",
                    json!({"type": "object"}),
                    json!({
                        "type": "object",
                        "properties": {
                            "active": {"type": "boolean"},
                            "tick": {"type": "integer"},
                            "receivedTick": {"type": "integer"},
                            "sourceTick": {"type": "integer"},
                            "mean": vec3,
                            "gust": vec3,
                            "requested": vec3,
                            "wind": vec3,
                            "clipped": {"type": "boolean"},
                            "responseTicks": {"type": "integer"},
                            "rain": {"type": "number"},
                            "rainApplied": {"type": "boolean"},
                            "verticalApplied": {"type": "boolean"},
                            "gustApplied": {"type": "boolean"}
                        }
                    }),
                ),
                ScriptMethodDesc::command(
                    "ripple",
                    "Emit a transient interactive ripple impulse.",
                    json!({
                        "type": "object",
                        "required": ["point", "amplitude", "radius"],
                        "properties": {
                            "point": vec2,
                            "amplitude": {"type": "number", "minimum": -3, "maximum": 3},
                            "radius": {"type": "number", "minimum": 0.1, "maximum": 16}
                        }
                    }),
                    accepted,
                ),
                ScriptMethodDesc::query(
                    "surface",
                    "Query free-surface height, normal, velocity, foam, and wetness at a world point.",
                    point_param.clone(),
                    json!({
                        "type": "object",
                        "properties": {
                            "height": {"type": "number"},
                            "normal": vec3,
                            "velocity": vec3,
                            "foam": {"type": "number"},
                            "wet": {"type": "boolean"}
                        }
                    }),
                ),
                ScriptMethodDesc::query(
                    "sample",
                    "Diagnostic water sample including depth, waterDepth, seconds, and optional bounded metadata.",
                    point_param,
                    json!({
                        "type": "object",
                        "properties": {
                            "height": {"type": "number"},
                            "normal": vec3,
                            "velocity": vec3,
                            "foam": {"type": "number"},
                            "wet": {"type": "boolean"},
                            "depth": {"type": "number"},
                            "waterDepth": {"type": "number"},
                            "seconds": {"type": "number"}
                        }
                    }),
                ),
                ScriptMethodDesc::query(
                    "status",
                    "Inspect current ocean simulation configuration, active counts, and weather state.",
                    json!({"type": "object"}),
                    json!({
                        "type": "object",
                        "properties": {
                            "tick": {"type": "integer"},
                            "wind": vec2,
                            "level": {"type": "number"},
                            "fetch": {"type": "number"},
                            "current": vec2,
                            "swellA": vec4,
                            "swellB": vec4,
                            "seed": {"type": "integer"},
                            "sources": {"type": "integer"},
                            "hulls": {"type": "integer"},
                            "rocks": {"type": "integer"},
                            "impulses": {"type": "integer"},
                            "rain": {"type": "number"},
                            "bodies": {"type": "integer"},
                            "dry": {"type": "integer"}
                        }
                    }),
                ),
            ],
        }
    }

    fn script_query(
        &self,
        state: &dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &QueryCtx<'_>,
    ) -> Result<Value> {
        let ocean = state
            .as_any()
            .downcast_ref::<OceanState>()
            .ok_or("invalid OceanState")?;
        match method {
            "flow" => Ok(ocean.air.inspect(ocean.tick, &ocean.sea_packet)),
            "status" => {
                let s = &ocean.sea_packet;
                Ok(json!({
                    "tick": ocean.tick,
                    "level": if ocean.spectral_active { s[0][0] } else { ocean.water_y },
                    "wind": [s[1][0] * s[0][2], s[1][1] * s[0][2]],
                    "fetch": s[0][3],
                    "current": [s[1][2], s[1][3]],
                    "swellA": s[2],
                    "swellB": s[3],
                    "seed": s[4][0] as u32,
                    "sources": s[4][1] as u32,
                    "hulls": s[5][0] as u32,
                    "impulses": s[5][1] as u32,
                    "rocks": s[5][2] as u32,
                    "rain": s[5][3],
                    "bodies": ocean.config.bodies.len(),
                    "dry": ocean.config.dry.len(),
                }))
            }
            "surface" | "sample" => {
                let point: [f32; 3] = world::parse_json_value(
                    args.get("point")
                        .ok_or("ocean query requires point: [x, y, z]")?,
                )
                .map_err(|e| format!("ocean.{method}.point: {e}"))?;
                validate_point(point)?;
                let diagnostic = method == "sample";
                let seconds = ctx.tick as f32 / world::HZ as f32;

                // Evaluate unified surface (spectral + bounded + legacy fallback).
                let p = Vec3::from(point);
                let clipped = ocean.compiled_hydrology.clipped(p, None);
                let bounded = if !clipped && ocean.compiled_hydrology.configured {
                    ocean
                        .compiled_hydrology
                        .liquid(&ctx.stage.terrain, p, seconds, None, None)
                } else {
                    None
                };

                let spectral_res = if !clipped && ocean.spectral_active {
                    let ((h, n, v), bottom, wet, foam) =
                        ocean.sample_spectral_raw(point);
                    let spec_clipped = ocean
                        .compiled_hydrology
                        .clipped(Vec3::new(point[0], h, point[2]), None);
                    Some((h, n, v, bottom, wet && !spec_clipped, foam))
                } else {
                    None
                };

                // Pick higher wet surface between bounded & spectral, or legacy terrain fallback.
                let use_bounded = match (&bounded, &spectral_res) {
                    (Some(b), Some((sh, _, _, _, swet, _))) => !swet || b.height >= *sh,
                    (Some(_), None) => true,
                    (None, _) => false,
                };

                if use_bounded {
                    let b = bounded.unwrap();
                    let floor = ctx.stage.terrain.ground_at(p, 0.0);
                    let wet = floor.is_none_or(|fh| fh < b.height);
                    let mut out = json!({
                        "height": b.height,
                        "normal": b.normal.to_array(),
                        "velocity": b.velocity.to_array(),
                        "foam": b.foam,
                        "wet": wet,
                    });
                    if diagnostic {
                        let fall = b.kind == WaterKind::Waterfall;
                        let depth = if wet && !fall {
                            (b.height - point[1]).max(0.0)
                        } else {
                            0.0
                        };
                        let water_depth = if fall {
                            0.0
                        } else {
                            floor.map_or(10_000.0, |fh| (b.height - fh).max(0.0))
                        };
                        out["depth"] = json!(depth);
                        out["waterDepth"] = json!(water_depth);
                        out["seconds"] = json!(seconds);
                        out["id"] = json!(b.id);
                        out["kind"] = json!(b.kind);
                        out["edge"] = json!(b.edge);
                        out["wake"] = json!(b.wake);
                        out["submerged"] = json!(depth > 0.0);
                    }
                    return Ok(out);
                }

                if let Some((h, n, v, bottom, wet, foam)) = spectral_res {
                    let mut out = json!({
                        "height": h,
                        "normal": n,
                        "velocity": v,
                        "foam": foam,
                        "wet": wet,
                    });
                    if diagnostic {
                        let depth = if wet { (h - point[1]).max(0.0) } else { 0.0 };
                        out["depth"] = json!(depth);
                        out["waterDepth"] = json!((h - bottom).max(0.0));
                        out["seconds"] = json!(ocean.sea_packet[0][1]);
                    }
                    return Ok(out);
                }

                // Legacy terrain water fallback.
                if let Some(b) = ocean
                    .compiled_hydrology
                    .for_body(&ctx.stage.terrain, Vec2::new(point[0], point[2]), seconds, None, None)
                {
                    let floor = ctx.stage.terrain.ground_at(p, 0.0);
                    let wet = floor.is_none_or(|fh| fh < b.height);
                    let mut out = json!({
                        "height": b.height,
                        "normal": b.normal.to_array(),
                        "velocity": b.velocity.to_array(),
                        "foam": b.foam,
                        "wet": wet,
                    });
                    if diagnostic {
                        let depth = if wet { (b.height - point[1]).max(0.0) } else { 0.0 };
                        out["depth"] = json!(depth);
                        out["waterDepth"] = json!(floor.map_or(10_000.0, |fh| (b.height - fh).max(0.0)));
                        out["seconds"] = json!(seconds);
                        out["id"] = json!(b.id);
                        out["kind"] = json!(b.kind);
                        out["edge"] = json!(b.edge);
                        out["wake"] = json!(b.wake);
                        out["submerged"] = json!(depth > 0.0);
                    }
                    return Ok(out);
                }

                let bottom = ctx.stage.terrain.ground_at(p, 0.0).unwrap_or(ocean.water_y - 10_000.0);
                let mut out = json!({
                    "height": ocean.water_y,
                    "normal": [0.0, 1.0, 0.0],
                    "velocity": [0.0, 0.0, 0.0],
                    "foam": 0.0,
                    "wet": false,
                });
                if diagnostic {
                    out["depth"] = json!(0.0);
                    out["waterDepth"] = json!((ocean.water_y - bottom).max(0.0));
                    out["seconds"] = json!(seconds);
                }
                Ok(out)
            }
            _ => Err(format!("unknown ocean query ocean.{method}")),
        }
    }

    fn script_command(
        &self,
        state: &mut dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &mut TickCtx<'_>,
    ) -> Result<Value> {
        let ocean = state
            .as_any_mut()
            .downcast_mut::<OceanState>()
            .ok_or("invalid OceanState")?;
        match method {
            "configure" => {
                let mut spec = ocean.config.spectral.unwrap_or_default();
                if let Some(v) = args.get("level").and_then(Value::as_f64) {
                    spec.level = v as f32;
                }
                if let Some(v) = args.get("wind") {
                    spec.wind = world::parse_json_value(v)
                        .map_err(|e| format!("ocean.configure.wind: {e}"))?;
                }
                if let Some(v) = args.get("fetch").and_then(Value::as_f64) {
                    spec.fetch = v as f32;
                }
                if let Some(v) = args.get("current") {
                    spec.current = world::parse_json_value(v)
                        .map_err(|e| format!("ocean.configure.current: {e}"))?;
                }
                if let Some(v) = args.get("swellA") {
                    spec.swell_a = world::parse_json_value(v)
                        .map_err(|e| format!("ocean.configure.swellA: {e}"))?;
                }
                if let Some(v) = args.get("swellB") {
                    spec.swell_b = world::parse_json_value(v)
                        .map_err(|e| format!("ocean.configure.swellB: {e}"))?;
                }
                if let Some(v) = args.get("seed").and_then(Value::as_u64) {
                    spec.seed = u32::try_from(v).map_err(|_| "ocean.configure.seed out of u32")?;
                }
                if let Some(v) = args.get("sources").and_then(Value::as_u64) {
                    spec.sources =
                        u32::try_from(v).map_err(|_| "ocean.configure.sources out of u32")?;
                }
                if let Some(v) = args.get("weather").and_then(Value::as_f64) {
                    spec.weather = v as f32;
                }
                if let Some(v) = args.get("foamLife").and_then(Value::as_f64) {
                    spec.foam_life = v as f32;
                }
                if let Some(v) = args.get("density").and_then(Value::as_f64) {
                    spec.density = v as f32;
                }
                if let Some(v) = args.get("sprayCapacity").and_then(Value::as_u64) {
                    spec.spray_capacity = u32::try_from(v)
                        .map_err(|_| "ocean.configure.sprayCapacity out of u32")?;
                }
                spec.validate()?;

                if let Some(bodies_val) = args.get("bodies") {
                    let bodies = world::parse_json_value(bodies_val)
                        .map_err(|e| format!("ocean.configure.bodies: {e}"))?;
                    ocean.config.bodies = bodies;
                    ocean.bodies_frame = [0.0; 3];
                }
                if let Some(dry_val) = args.get("dry") {
                    let dry: Vec<crate::schema::DryDeck> = world::parse_json_value(dry_val)
                        .map_err(|e| format!("ocean.configure.dry: {e}"))?;
                    if dry.len() > MAX_DRY {
                        return Err(format!("ocean.configure.dry supports at most {MAX_DRY} decks"));
                    }
                    ocean.config.dry = dry;
                    ocean.dry_frame = [0.0; 3];
                }
                ocean.config.spectral = Some(spec);
                ocean.config.validate()?;
                ocean.spectral_active = true;
                ocean.spectral = SpectralRuntime::from_config(&spec, ocean.world_seed);
                ocean.rebuild_sea_packet();
                ocean.resolve_weather(ctx);
                ocean.air.update(&mut ocean.sea_packet);
                ocean.basis = waves::prepare(&ocean.sea_packet, ocean.frame_xz());
                ocean.modes_packet = waves::pack_modes(&ocean.basis);
                ocean.compile_hydrology(Some(ctx.physics));
                Ok(json!({"accepted": true}))
            }
            "sources" => {
                let enabled = args
                    .get("enabled")
                    .and_then(Value::as_u64)
                    .ok_or("ocean.sources requires integer enabled in 0..=511")?;
                if enabled > u64::from(source_bits::ALL) {
                    return Err("ocean.sources.enabled must be in 0..=511".into());
                }
                ocean.spectral.sources = enabled as u32;
                ocean.sea_packet[4][1] = enabled as f32;
                if let Some(spec) = &mut ocean.config.spectral {
                    spec.sources = enabled as u32;
                }
                Ok(json!({"accepted": true}))
            }
            "airflow" => {
                let enabled = args
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or("ocean.airflow requires boolean enabled")?;
                let mean: [f32; 3] = match args.get("mean") {
                    Some(v) => world::parse_json_value(v)
                        .map_err(|e| format!("ocean.airflow.mean: {e}"))?,
                    None => [0.0; 3],
                };
                let gust: [f32; 3] = match args.get("gust") {
                    Some(v) => world::parse_json_value(v)
                        .map_err(|e| format!("ocean.airflow.gust: {e}"))?,
                    None => [0.0; 3],
                };
                if !mean.iter().all(|v| v.is_finite() && (-256.0..=256.0).contains(v))
                    || !gust.iter().all(|v| v.is_finite() && (-256.0..=256.0).contains(v))
                {
                    return Err("ocean.airflow mean and gust must be within [-256, 256]".into());
                }
                let rain = args.get("rain").and_then(Value::as_f64).unwrap_or(-1.0) as f32;
                if !rain.is_finite() || !(-1.0..=1.0).contains(&rain) {
                    return Err("ocean.airflow.rain must be within [-1, 1]".into());
                }
                let source_tick = args
                    .get("sourceTick")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let source_tick =
                    u32::try_from(source_tick).map_err(|_| "ocean.airflow.sourceTick out of u32")?;
                let response_ticks = args
                    .get("responseTicks")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if response_ticks > 3600 {
                    return Err("ocean.airflow.responseTicks must be within 0..=3600".into());
                }
                let tick = ocean.tick.max(ctx.tick);
                let ok = ocean.air.bind(
                    tick,
                    &ocean.sea_packet,
                    enabled,
                    source_tick,
                    mean,
                    gust,
                    rain,
                    response_ticks as u32,
                );
                Ok(json!({"accepted": ok}))
            }
            "ripple" => {
                let point: [f32; 2] = world::parse_json_value(
                    args.get("point").ok_or("ocean.ripple requires point: [x, z]")?,
                )
                .map_err(|e| format!("ocean.ripple.point: {e}"))?;
                let amplitude = args
                    .get("amplitude")
                    .and_then(Value::as_f64)
                    .ok_or("ocean.ripple requires amplitude")? as f32;
                let radius = args
                    .get("radius")
                    .and_then(Value::as_f64)
                    .ok_or("ocean.ripple requires radius")? as f32;
                if !point.iter().all(|v| v.is_finite() && v.abs() <= 100_000.0)
                    || !amplitude.is_finite()
                    || !(-3.0..=3.0).contains(&amplitude)
                    || !radius.is_finite()
                    || !(0.1..=16.0).contains(&radius)
                {
                    return Err(
                        "ocean.ripple expects point within ±100000, amplitude [-3, 3], radius [0.1, 16]"
                            .into(),
                    );
                }
                let born = ocean.tick.max(ctx.tick);
                ocean.prune_impulses(born);
                let accepted = ocean.impulses.len() < MAX_IMPULSES;
                if accepted {
                    ocean.impulses.push(RippleImpulse {
                        point,
                        amplitude,
                        radius,
                        born_tick: born,
                    });
                    ocean.pack_impulses();
                }
                Ok(json!({"accepted": accepted}))
            }
            _ => Err(format!("unknown ocean command ocean.{method}")),
        }
    }
}
