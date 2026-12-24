//! Unified simulation runtime (`AtmosphereState` + `SimPlugin` + `AtmosphereField`
//! + `LightFeed` + Psychoscript API).
//!
//! Provides deterministic local weather regions, wind/gust/turbulence/swirl flow,
//! precipitation profiles, volumetric cloud banks, surface coating/shelter receivers,
//! actor attachments, smooth transitions, and dynamic lightning `PluginLight` emission
//! inside a single canonical `PluginState`.

use crate::AtmospherePlugin;
use crate::attach::Link;
use crate::edit::Tween;
use crate::field::{Packet, Row, Vec3, at, group_begin, hash, id};
use crate::schema::{
    AtmosphereConfig, BEGIN, CAP, CLOUD, CloudVolumeComponent, EVENT, LightningAnchorComponent,
    REGION, STORM_ROWS, STRIDE, SURFACE, SurfaceReceiverComponent, TRAVEL_ROWS, TRAVEL_STRIDE, U24,
    WeatherRegionComponent,
};
use glam::Vec3 as GVec3;
use serde_json::{Value, json};
use std::any::Any;
use world::climate::Weather;
use world::plugin::{
    ComponentSchemaDesc, InitCtx, PluginId, PluginScriptSchema, PluginState, QueryCtx,
    ScriptMethodDesc, SimPlugin, TickCtx,
    services::{AtmosphereField, AtmosphereSample, LightFeed, PluginLight},
    shift_place,
};
use world::{Issue, Project, Result};

const SNAPSHOT_MAGIC: &[u8; 4] = b"PEAT";
const SNAPSHOT_VERSION: u32 = 2;

/// Complete deterministic runtime state for `pe-atmosphere`.
#[derive(Clone, Debug)]
pub struct AtmosphereState {
    // --- Authoritative state (serialized in deterministic binary snapshot) ---
    pub p: Packet,
    pub group_cap: [usize; 4],
    pub transitions: Vec<Tween>,
    pub links: [Vec<Link>; 3],
    pub n: [u32; 4],
    pub axis: Vec3,
    pub requested: [u32; 3],
    pub resolution: [u32; 3],
    pub mask: u32,
    pub initialized: bool,
    pub active: bool,
    pub tick: u32,
    pub revision: u32,
    pub steps: u32,
    pub dirty: bool,
    pub updates: u32,
    pub published: u32,
    pub work: u32,
    pub calls: u32,
    pub clipped: u32,
    pub rebuilds: u32,
    pub travel_len: u32,
    pub travel: Vec<Row>,
    pub light_count: u32,
    pub baseline_weather: Weather,
    pub optics: Option<world::climate::light::Optics>,
    pub sky_clouds: Option<world::climate::Clouds>,
    /// How far the origin of a streamed world has moved since the level opened. Gusts are
    /// functions of the place where the level opened, so they don't jump with it.
    pub frame: Vec3,

    // --- Derived deterministic caches (rebuilt on init/tick/restore) ---
    pub grid: Vec<u32>,
    pub grid_len: usize,
    pub lights: Vec<PluginLight>,
}

impl Default for AtmosphereState {
    fn default() -> Self {
        let mut p = vec![[0.0; 4]; STORM_ROWS];
        p[6] = BEGIN.map(|o| o as f32);
        p[7] = [12_288.0, 14_336.0, 16_384.0, 17_408.0];
        Self {
            p,
            group_cap: [9, 8, 8, 8],
            transitions: Vec::new(),
            links: [Vec::new(), Vec::new(), Vec::new()],
            n: [0; 4],
            axis: [0.0; 3],
            requested: [7, 5, 7],
            resolution: [7, 5, 7],
            mask: 251,
            initialized: false,
            active: false,
            tick: 0,
            revision: 0,
            steps: 0,
            dirty: false,
            updates: 0,
            published: 0,
            work: 0,
            calls: 0,
            clipped: 0,
            rebuilds: 0,
            travel_len: 0,
            travel: vec![[0.0; 4]; TRAVEL_ROWS],
            light_count: 0,
            baseline_weather: Weather::from(&world::Environment::default()),
            optics: None,
            sky_clouds: None,
            frame: [0.0; 3],
            grid: Vec::new(),
            grid_len: 0,
            lights: Vec::new(),
        }
    }
}

impl AtmosphereState {
    /// Grow the packet backing `Vec` when group `g` needs more than `self.group_cap[g]` slots,
    /// repacking all groups contiguously and updating the dynamic offset header in `p[6]`.
    pub fn ensure_group_capacity(&mut self, g: usize, needed: usize) {
        if needed <= self.group_cap[g] {
            return;
        }
        let mut cap = self.group_cap[g].max(8);
        while cap < needed {
            cap = cap.saturating_mul(2);
        }
        let mut new_caps = self.group_cap;
        new_caps[g] = cap;
        let old_off = [
            group_begin(&self.p, REGION),
            group_begin(&self.p, CLOUD),
            group_begin(&self.p, SURFACE),
            group_begin(&self.p, EVENT),
        ];
        let off0 = BEGIN[REGION];
        let off1 = off0 + new_caps[REGION] * STRIDE[REGION];
        let off2 = off1 + new_caps[CLOUD] * STRIDE[CLOUD];
        let off3 = off2 + new_caps[SURFACE] * STRIDE[SURFACE];
        let new_off = [off0, off1, off2, off3];
        let new_len = (off3 + new_caps[EVENT] * STRIDE[EVENT]).max(STORM_ROWS);
        let mut next = vec![[0.0; 4]; new_len];
        next[..BEGIN[REGION]].copy_from_slice(&self.p[..BEGIN[REGION]]);
        for grp in 0..4 {
            let rows = (self.n[grp] as usize) * STRIDE[grp];
            if rows > 0 {
                let src = old_off[grp];
                let dst = new_off[grp];
                next[dst..dst + rows].copy_from_slice(&self.p[src..src + rows]);
            }
        }
        next[6] = new_off.map(|o| o as f32);
        self.p = next;
        self.group_cap = new_caps;
    }

    /// Compute the dynamic sprite slot partition `[precip_end, impact_end, tracer_end, total]`.
    pub fn sprite_partition(&self) -> [u32; 4] {
        let precip = 12_288u32;
        let impacts = self.n[SURFACE].max(8).saturating_mul(256);
        let local_regions = self.n[REGION].saturating_sub(1);
        let tracers = local_regions.max(8).saturating_mul(256);
        let bolts = self.n[EVENT].max(8).saturating_mul(128);
        let impact_end = precip.saturating_add(impacts);
        let tracer_end = impact_end.saturating_add(tracers);
        let total = tracer_end.saturating_add(bolts);
        [precip, impact_end, tracer_end, total]
    }
    #[inline]
    pub fn seed(&self) -> u32 {
        self.p[1][3] as u32
    }

    #[inline]
    pub fn feature(&self, feature: u32, seed: u32) -> u32 {
        hash(self.seed() ^ hash(feature) ^ seed) & U24
    }

    #[inline]
    pub fn find(&self, g: usize, k: u32) -> Option<usize> {
        (0..self.n[g] as usize).find(|&i| id(&self.p, g, i) == k)
    }

    #[inline]
    pub fn weather_row(&self) -> Row {
        [
            self.baseline_weather.wind,
            self.baseline_weather.rain,
            self.baseline_weather.snow,
            self.baseline_weather.clouds,
        ]
    }

    #[inline]
    pub fn baseline(&self) -> Row {
        if self.tick == 0 || !self.active {
            self.weather_row()
        } else {
            self.p[4]
        }
    }

    /// Build initialized state from a `Project` and `AtmosphereConfig`.
    pub fn from_project(project: &Project, config: &AtmosphereConfig) -> Result<Self> {
        config.validate()?;
        let mut state = Self {
            baseline_weather: Weather::from(&project.game.environment),
            ..Self::default()
        };
        state.p[4] = state.weather_row();
        state.apply_config_and_entities(config, project)?;
        state.sync_packet_header(0);
        state.update_strikes(0);
        state.update_bolts();
        if state.active {
            state.build_grid_words();
        }
        Ok(state)
    }

    /// Update header rows (`p[0..8]` and global fallback lanes) for `tick`.
    pub fn sync_packet_header(&mut self, tick: u32) {
        let w = self.weather_row();
        self.p[4] = w;
        self.p[0][3] = tick as f32;
        self.p[3][2] = tick as f32 / 60.0;
        self.p[2] = self.n.map(|n| n as f32);
        if self.n[REGION] > 0 {
            self.p[2][0] = (self.n[REGION] - 1) as f32;
        }
        self.p[7] = self.sprite_partition().map(|v| v as f32);
        if self.n[REGION] > 0 {
            let g = group_begin(&self.p, REGION);
            let m = self.p[g][2] as u32;
            if (m & 8) == 0 {
                self.p[g + 8][3] = w[3];
            }
            if (m & 16) == 0 {
                self.p[g + 8][0] = w[1];
            }
            if (m & 32) == 0 {
                self.p[g + 8][1] = w[2];
            }
        }
    }

    /// Execute one deterministic fixed-tick simulation step (60 Hz).
    pub fn step_tick(
        &mut self,
        tick: u32,
        stage_weather: &Weather,
        physics: &world::Physics,
        poses: &std::collections::BTreeMap<String, world::arcade::Presentation>,
    ) {
        self.tick = tick;
        self.work = 0;
        self.calls = 2;
        let before = self.p[4];
        self.baseline_weather = stage_weather.clone();
        let w = self.weather_row();
        self.p[4] = w;
        if !self.initialized {
            return;
        }
        self.advance(tick);
        self.update_anchors(physics, poses);
        self.sync_packet_header(tick);
        self.update_strikes(tick);
        self.update_bolts();
        self.update_travel(tick);
        if !self.active {
            if self.dirty {
                self.grid_len = 0;
                if !self.grid.is_empty() {
                    self.grid[0] = 0;
                }
                self.calls = self.calls.saturating_add(2);
                self.dirty = false;
            }
            return;
        }
        self.steps = self.steps.saturating_add(1);
        if self.dirty || w != before || self.dynamic_grid() {
            self.publish_grid();
            self.published = tick;
            self.dirty = false;
            self.calls = self.calls.saturating_add(1);
        }
        self.calls = self.calls.saturating_add(1);
    }

    /// Move every place in the world, in the state and in what is made from it.
    fn shift(&mut self, delta: Vec3) {
        shift_place(&mut self.frame, delta);
        shift_place(&mut self.p[0], delta);
        for (g, center) in [(REGION, 1), (CLOUD, 1), (SURFACE, 0), (EVENT, 0)] {
            for j in 0..self.n[g] as usize {
                let row_idx = at(&self.p, g, j) + center;
                shift_place(&mut self.p[row_idx], delta);
            }
        }
        for tween in self.transitions.iter_mut().filter(|t| t.id != 0) {
            if tween.field == if tween.g as usize == REGION { 8192 } else { 1 } {
                shift_place(&mut tween.from, delta);
                shift_place(&mut tween.to, delta);
            }
        }
        for region in self.travel[..self.travel_len as usize].chunks_mut(TRAVEL_STRIDE) {
            for cohort in region[1..].chunks_mut(5) {
                shift_place(&mut cohort[3], delta);
            }
        }
        for light in &mut self.lights {
            light.position += GVec3::from_array(delta);
            light.previous_position += GVec3::from_array(delta);
        }
        self.rebuild_grid();
    }

    /// Build the projected grid again without counting it as an update.
    fn rebuild_grid(&mut self) {
        let clipped = self.clipped;
        if self.active && self.initialized {
            self.build_grid_words();
            self.clipped = clipped;
        }
    }

    /// Slice of active projected climate field v1 `u32` words (empty when inactive).
    pub fn climate_grid_words(&self) -> &[u32] {
        if self.active && self.grid_len > 0 {
            &self.grid[..self.grid_len]
        } else {
            &[]
        }
    }
}

// ============================================================================
// Cross-Plugin Services: AtmosphereField & LightFeed
// ============================================================================

impl AtmosphereField for AtmosphereState {
    fn sample(&self, point: GVec3, seconds: f32) -> AtmosphereSample {
        let reading = self.evaluate_at(point.to_array(), seconds, false);
        let has_vec_wind =
            reading.vector != 0 || reading.flow != [0.0; 3] || reading.gust != [0.0; 3];
        let wind = if has_vec_wind {
            GVec3::from_array(reading.wind)
        } else {
            GVec3::new(self.baseline_weather.wind, 0.0, 0.0)
        };
        let wetness = if reading.surface != 0 {
            reading.wet
        } else {
            self.baseline_weather.wetness.unwrap_or(reading.rain)
        };
        let snow_cover = if reading.surface != 0 {
            reading.cover
        } else {
            self.baseline_weather.snow_cover.unwrap_or(reading.snow)
        };
        let fog = (self.baseline_weather.fog + reading.extinction * 10.0).clamp(0.0, 4.0);
        let sun = GVec3::from_array(self.baseline_weather.sun).normalize_or(GVec3::Y);
        AtmosphereSample {
            wind,
            rain: reading.rain,
            snow: reading.snow,
            clouds: reading.coverage,
            fog,
            wetness,
            snow_cover,
            sun,
            sun_strength: self.baseline_weather.sun_strength * reading.direct,
            cloud_density: reading.cloud,
            mist_density: reading.extinction,
        }
    }
}

impl LightFeed for AtmosphereState {
    fn collect_lights(&self, out: &mut Vec<PluginLight>) {
        self.collect_active_lights(out);
    }
}

// ============================================================================
// Deterministic Canonical Binary Snapshot / Restore (`PluginState`)
// ============================================================================

#[inline]
fn canon_f32_bits(v: f32) -> u32 {
    if v == 0.0 { 0u32 } else { v.to_bits() }
}

fn push_u8(out: &mut Vec<u8>, v: u8) {
    out.push(v);
}
fn push_bool(out: &mut Vec<u8>, v: bool) {
    out.push(u8::from(v));
}
fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn push_f32(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&canon_f32_bits(v).to_le_bytes());
}
fn push_vec3(out: &mut Vec<u8>, v: [f32; 3]) {
    for c in v {
        push_f32(out, c);
    }
}
fn push_row(out: &mut Vec<u8>, v: Row) {
    for c in v {
        push_f32(out, c);
    }
}
fn push_opt_f32(out: &mut Vec<u8>, v: Option<f32>) {
    match v {
        Some(x) => {
            push_u8(out, 1);
            push_f32(out, x);
        }
        None => push_u8(out, 0),
    }
}
fn push_opt_str(out: &mut Vec<u8>, v: Option<&str>) {
    match v {
        Some(s) => {
            push_u8(out, 1);
            push_u32(out, s.len() as u32);
            out.extend_from_slice(s.as_bytes());
        }
        None => push_u8(out, 0),
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.pos.saturating_add(n) > self.bytes.len() {
            return Err("truncated atmosphere snapshot".into());
        }
        let s = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn bool(&mut self) -> Result<bool> {
        Ok(self.u8()? != 0)
    }
    fn u32(&mut self) -> Result<u32> {
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(u32::from_le_bytes(b))
    }
    fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn vec3(&mut self) -> Result<[f32; 3]> {
        Ok([self.f32()?, self.f32()?, self.f32()?])
    }
    fn row(&mut self) -> Result<Row> {
        Ok([self.f32()?, self.f32()?, self.f32()?, self.f32()?])
    }
    fn opt_f32(&mut self) -> Result<Option<f32>> {
        if self.u8()? != 0 {
            Ok(Some(self.f32()?))
        } else {
            Ok(None)
        }
    }
    fn opt_str(&mut self) -> Result<Option<String>> {
        if self.u8()? != 0 {
            let len = self.u32()? as usize;
            let raw = self.take(len)?;
            let s = std::str::from_utf8(raw)
                .map_err(|e| format!("invalid UTF-8 in atmosphere snapshot: {e}"))?;
            Ok(Some(s.to_owned()))
        } else {
            Ok(None)
        }
    }
}

impl PluginState for AtmosphereState {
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
        let mut out = Vec::with_capacity(8192);
        out.extend_from_slice(SNAPSHOT_MAGIC);
        push_u32(&mut out, SNAPSHOT_VERSION);

        push_u32(&mut out, self.tick);
        push_u32(&mut out, self.revision);
        push_u32(&mut out, self.steps);
        push_u32(&mut out, self.updates);
        push_u32(&mut out, self.published);
        push_u32(&mut out, self.work);
        push_u32(&mut out, self.calls);
        push_u32(&mut out, self.clipped);
        push_u32(&mut out, self.rebuilds);
        push_bool(&mut out, self.initialized);
        push_bool(&mut out, self.active);
        push_bool(&mut out, self.dirty);
        push_u32(&mut out, self.mask);
        for v in self.n {
            push_u32(&mut out, v);
        }
        push_vec3(&mut out, self.axis);
        for v in self.requested {
            push_u32(&mut out, v);
        }
        for v in self.resolution {
            push_u32(&mut out, v);
        }
        for v in self.group_cap {
            push_u32(&mut out, v as u32);
        }
        push_u32(&mut out, self.p.len() as u32);
        for row in &self.p {
            push_row(&mut out, *row);
        }
        push_u32(&mut out, self.transitions.len() as u32);
        for t in &self.transitions {
            push_u32(&mut out, t.field);
            push_u32(&mut out, t.g);
            push_u32(&mut out, t.id);
            push_u32(&mut out, t.start);
            push_u32(&mut out, t.end);
            push_u32(&mut out, t.switch);
            push_u32(&mut out, t.ease);
            push_vec3(&mut out, t.from);
            push_vec3(&mut out, t.to);
        }
        for group in &self.links {
            push_u32(&mut out, group.len() as u32);
            for link in group {
                push_u32(&mut out, link.id);
                push_opt_str(&mut out, link.target.as_deref());
                push_vec3(&mut out, link.offset);
                push_bool(&mut out, link.orient);
                push_bool(&mut out, link.available);
            }
        }
        push_u32(&mut out, self.travel_len);
        push_u32(&mut out, self.travel.len() as u32);
        for row in &self.travel {
            push_row(&mut out, *row);
        }
        push_u32(&mut out, self.light_count);

        // Baseline weather
        let w = &self.baseline_weather;
        push_f32(&mut out, w.fog);
        push_f32(&mut out, w.rain);
        push_f32(&mut out, w.snow);
        push_f32(&mut out, w.clouds);
        push_f32(&mut out, w.wind);
        push_f32(&mut out, w.lightning);
        push_vec3(&mut out, w.sun);
        push_f32(&mut out, w.sun_strength);
        push_f32(&mut out, w.exposure);
        push_opt_f32(&mut out, w.wetness);
        push_opt_f32(&mut out, w.snow_cover);
        push_opt_f32(&mut out, w.cloud_type);
        push_opt_f32(&mut out, w.cloud_density);
        push_opt_f32(&mut out, w.cirrus);

        // Optional optics & sky_clouds (canonical JSON bytes when present)
        let optics_json = self
            .optics
            .as_ref()
            .and_then(|o| serde_json::to_string(o).ok());
        push_opt_str(&mut out, optics_json.as_deref());
        let sky_clouds_json = self
            .sky_clouds
            .as_ref()
            .and_then(|c| serde_json::to_string(c).ok());
        push_opt_str(&mut out, sky_clouds_json.as_deref());

        // Only a world whose origin has moved has these.
        if self.frame != [0.0; 3] {
            push_vec3(&mut out, self.frame);
        }
        out
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut r = Reader::new(bytes);
        if r.take(4)? != SNAPSHOT_MAGIC {
            return Err("invalid atmosphere snapshot magic".into());
        }
        let version = r.u32()?;
        if version != SNAPSHOT_VERSION {
            return Err(format!("unsupported atmosphere snapshot version {version}"));
        }

        let mut next = Self::default();
        next.tick = r.u32()?;
        next.revision = r.u32()?;
        next.steps = r.u32()?;
        next.updates = r.u32()?;
        next.published = r.u32()?;
        next.work = r.u32()?;
        next.calls = r.u32()?;
        next.clipped = r.u32()?;
        next.rebuilds = r.u32()?;
        next.initialized = r.bool()?;
        next.active = r.bool()?;
        next.dirty = r.bool()?;
        next.mask = r.u32()?;
        for v in &mut next.n {
            *v = r.u32()?;
        }
        if next.n[0] as usize > CAP.saturating_add(1)
            || next.n[1] as usize > CAP
            || next.n[2] as usize > CAP
            || next.n[3] as usize > CAP
        {
            return Err("atmosphere snapshot group counts exceed capacity".into());
        }
        next.axis = r.vec3()?;
        for v in &mut next.requested {
            *v = r.u32()?;
        }
        for v in &mut next.resolution {
            *v = r.u32()?;
        }
        for v in &mut next.group_cap {
            *v = r.u32()? as usize;
        }
        let p_len = r.u32()? as usize;
        if p_len < STORM_ROWS || p_len > world::budgets::SAFE_MAX_COUNT {
            return Err("atmosphere snapshot packet length out of range".into());
        }
        next.p = Vec::with_capacity(p_len);
        for _ in 0..p_len {
            next.p.push(r.row()?);
        }
        for grp in 0..4 {
            let end = group_begin(&next.p, grp)
                .saturating_add((next.n[grp] as usize).saturating_mul(STRIDE[grp]));
            if end > next.p.len() {
                return Err("atmosphere snapshot group layout exceeds packet length".into());
            }
        }
        let transitions_len = r.u32()? as usize;
        if transitions_len > world::budgets::SAFE_MAX_COUNT {
            return Err("atmosphere snapshot transition count exceeds safe limit".into());
        }
        next.transitions = Vec::with_capacity(transitions_len);
        for _ in 0..transitions_len {
            let mut t = Tween::default();
            t.field = r.u32()?;
            t.g = r.u32()?;
            t.id = r.u32()?;
            t.start = r.u32()?;
            t.end = r.u32()?;
            t.switch = r.u32()?;
            t.ease = r.u32()?;
            t.from = r.vec3()?;
            t.to = r.vec3()?;
            next.transitions.push(t);
        }
        for group in &mut next.links {
            let links_len = r.u32()? as usize;
            if links_len > world::budgets::SAFE_MAX_COUNT {
                return Err("atmosphere snapshot link count exceeds safe limit".into());
            }
            group.clear();
            group.reserve(links_len);
            for _ in 0..links_len {
                let mut link = Link::default();
                link.id = r.u32()?;
                link.target = r.opt_str()?;
                link.offset = r.vec3()?;
                link.orient = r.bool()?;
                link.available = r.bool()?;
                group.push(link);
            }
        }
        next.travel_len = r.u32()?;
        let travel_cap = r.u32()? as usize;
        if travel_cap < TRAVEL_ROWS
            || travel_cap > world::budgets::SAFE_MAX_COUNT
            || next.travel_len as usize > travel_cap
        {
            return Err("atmosphere snapshot travel_len exceeds capacity".into());
        }
        next.travel = Vec::with_capacity(travel_cap);
        for _ in 0..travel_cap {
            next.travel.push(r.row()?);
        }
        next.light_count = r.u32()?;

        next.baseline_weather = Weather {
            fog: r.f32()?,
            rain: r.f32()?,
            snow: r.f32()?,
            clouds: r.f32()?,
            wind: r.f32()?,
            lightning: r.f32()?,
            sun: r.vec3()?,
            sun_strength: r.f32()?,
            exposure: r.f32()?,
            wetness: r.opt_f32()?,
            snow_cover: r.opt_f32()?,
            cloud_type: r.opt_f32()?,
            cloud_density: r.opt_f32()?,
            cirrus: r.opt_f32()?,
        };
        if let Some(s) = r.opt_str()? {
            next.optics = Some(
                serde_json::from_str(&s)
                    .map_err(|e| format!("invalid optics in atmosphere snapshot: {e}"))?,
            );
        }
        if let Some(s) = r.opt_str()? {
            next.sky_clouds = Some(
                serde_json::from_str(&s)
                    .map_err(|e| format!("invalid skyClouds in atmosphere snapshot: {e}"))?,
            );
        }

        if r.pos != bytes.len() {
            next.frame = r.vec3()?;
        }

        // Rebuild derived deterministic caches (projected grid & active lights).
        next.rebuild_grid();
        next.rebuild_lights_readonly();

        *self = next;
        Ok(())
    }
}

// ============================================================================
// SimPlugin Implementation
// ============================================================================

impl SimPlugin for AtmospherePlugin {
    fn id(&self) -> PluginId {
        "atmosphere"
    }

    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }

    fn is_active(&self, project: &Project) -> bool {
        AtmosphereConfig::is_project_active(project)
    }

    fn is_used(&self, project: &Project) -> bool {
        self.is_active(project) || world::climate::clouds::permitted(&project.game.environment)
    }

    fn validate_project(&self, project: &Project) -> Vec<Issue> {
        AtmosphereConfig::validate_project_issues(project)
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        let cfg = match ctx.config {
            Value::Null | Value::Bool(true) => AtmosphereConfig::default(),
            Value::Bool(false) => {
                let mut dormant = AtmosphereState::default();
                dormant.baseline_weather = Weather::from(&ctx.project.game.environment);
                return Ok(Box::new(dormant));
            }
            other => AtmosphereConfig::from_value(other)?,
        };
        let state = AtmosphereState::from_project(ctx.project, &cfg)?;
        Ok(Box::new(state))
    }

    fn pre_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let s = state
            .as_any_mut()
            .downcast_mut::<AtmosphereState>()
            .ok_or_else(|| "invalid atmosphere state".to_string())?;
        // Refresh baseline weather before sibling plugins (e.g. pe-ocean) sample AtmosphereField.
        s.baseline_weather = ctx.stage.weather.clone();
        Ok(())
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let s = state
            .as_any_mut()
            .downcast_mut::<AtmosphereState>()
            .ok_or_else(|| "invalid atmosphere state".to_string())?;
        s.step_tick(ctx.tick, &ctx.stage.weather, ctx.physics, ctx.poses);
        Ok(())
    }

    fn shift_frame(&self, state: &mut dyn PluginState, delta: [f32; 3]) -> Result<()> {
        let s = state
            .as_any_mut()
            .downcast_mut::<AtmosphereState>()
            .ok_or_else(|| "invalid atmosphere state".to_string())?;
        s.shift(delta);
        Ok(())
    }

    fn atmosphere_field<'a>(
        &self,
        state: &'a dyn PluginState,
    ) -> Option<&'a dyn AtmosphereField> {
        state
            .as_any()
            .downcast_ref::<AtmosphereState>()
            .map(|s| s as &dyn AtmosphereField)
    }

    fn light_feed<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn LightFeed> {
        state
            .as_any()
            .downcast_ref::<AtmosphereState>()
            .map(|s| s as &dyn LightFeed)
    }

    fn carry(
        &self,
        prev: &dyn PluginState,
        next: &mut dyn PluginState,
        carry: &world::levels::Carry,
    ) -> Result<()> {
        if !(carry.weather || carry.extensions.contains("atmosphere")) {
            return Ok(());
        }
        let Some(src) = prev.as_any().downcast_ref::<AtmosphereState>() else {
            return Ok(());
        };
        let Some(dst) = next.as_any_mut().downcast_mut::<AtmosphereState>() else {
            return Ok(());
        };
        let bytes = src.snapshot();
        dst.restore(&bytes)
    }

    fn script_schema(&self) -> PluginScriptSchema {
        build_script_schema()
    }

    fn script_query(
        &self,
        state: &dyn PluginState,
        method: &str,
        args: &Value,
        _ctx: &QueryCtx<'_>,
    ) -> Result<Value> {
        let s = state
            .as_any()
            .downcast_ref::<AtmosphereState>()
            .ok_or_else(|| "invalid atmosphere state".to_string())?;
        s.query_json(method, args)
    }

    fn script_command(
        &self,
        state: &mut dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &mut TickCtx<'_>,
    ) -> Result<Value> {
        let s = state
            .as_any_mut()
            .downcast_mut::<AtmosphereState>()
            .ok_or_else(|| "invalid atmosphere state".to_string())?;
        Ok(s.execute_command(method, args, ctx.tick, ctx.physics, ctx.poses))
    }
}

// ============================================================================
// Psychoscript Schema (27 Methods + 4 Entity Components)
// ============================================================================

fn receipt_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "accepted": {"type": "boolean"},
            "code": {"type": "u32"},
            "field": {"type": "u32"},
            "limit": {"type": "u32"}
        },
        "required": ["accepted", "code", "field", "limit"]
    })
}

fn build_script_schema() -> PluginScriptSchema {
    let ack = receipt_schema();
    let vec3 = json!({"type": "vec3"});
    let quat = json!({"type": "quat"});
    let num = json!({"type": "number"});
    let boolean = json!({"type": "boolean"});
    let entity = json!({"type": "entity"});
    let vec3x4 = json!({"type": "array", "items": {"type": "vec3"}, "minItems": 4, "maxItems": 4});
    let numx4 = json!({"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4});
    let boolx4 = json!({"type": "array", "items": {"type": "boolean"}, "minItems": 4, "maxItems": 4});

    PluginScriptSchema {
        components: vec![
            ComponentSchemaDesc {
                name: WeatherRegionComponent::COMPONENT_NAME,
                summary: WeatherRegionComponent::COMPONENT_SUMMARY,
                schema: WeatherRegionComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: CloudVolumeComponent::COMPONENT_NAME,
                summary: CloudVolumeComponent::COMPONENT_SUMMARY,
                schema: CloudVolumeComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: SurfaceReceiverComponent::COMPONENT_NAME,
                summary: SurfaceReceiverComponent::COMPONENT_SUMMARY,
                schema: SurfaceReceiverComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: LightningAnchorComponent::COMPONENT_NAME,
                summary: LightningAnchorComponent::COMPONENT_SUMMARY,
                schema: LightningAnchorComponent::component_schema(),
            },
        ],
        methods: vec![
            // --- 14 Commands ---
            ScriptMethodDesc::command(
                "configure",
                "Initialize or reset the atmosphere domain, projected climate grid, effects, and seed.",
                json!({
                    "type": "object",
                    "properties": {
                        "seed": num, "center": vec3, "span": vec3, "resolution": vec3,
                        "fade": num, "lanes": num, "windAxis": vec3,
                        "effects": num, "flashGain": num, "layers": num
                    }
                }),
                ack.clone(),
            ),
            ScriptMethodDesc::command(
                "attach",
                "Attach or detach a region (kind=1), cloud (kind=2), or surface (kind=3) to a live actor.",
                json!({
                    "type": "object",
                    "properties": {
                        "id": num, "kind": num, "target": entity, "offset": vec3, "orient": boolean
                    }
                }),
                ack.clone(),
            ),
            ScriptMethodDesc::command(
                "enabled",
                "Enable or pause atmosphere evaluation and GPU presentation.",
                json!({"type": "object", "properties": {"active": boolean}}),
                ack.clone(),
            ),
            ScriptMethodDesc::command(
                "effects",
                "Update presentation effect bitmask (0..63), flashGain (0..1), and active cloud layers (1..2).",
                json!({"type": "object", "properties": {"effects": num, "flashGain": num, "layers": num}}),
                ack.clone(),
            ),
            ScriptMethodDesc::command(
                "setRegion",
                "Create or patch the global region (id=0) or a local weather region (id>=1) using a field bitmask.",
                json!({
                    "type": "object",
                    "properties": {
                        "id": num, "mask": num, "clear": num, "center": vec3, "radii": vec3,
                        "rotation": quat, "shape": num, "priority": num, "fade": num,
                        "density": num, "extinction": num, "wind": vec3, "coverage": num,
                        "rain": num, "snow": num, "direct": num, "ambient": num, "hail": num,
                        "gust": vec3, "turbulence": num, "scale": num, "period": num
                    }
                }),
                ack.clone(),
            ),
            ScriptMethodDesc::command(
                "removeRegion",
                "Remove a local weather region by ID and cancel its transitions and attachment.",
                json!({"type": "object", "properties": {"id": num}}),
                ack.clone(),
            ),
            ScriptMethodDesc::command(
                "setFlow",
                "Configure finite-core radial and swirl flow on an existing local weather region.",
                json!({
                    "type": "object",
                    "properties": {
                        "id": num, "axis": vec3, "radius": num, "radial": num, "swirl": num, "falloff": num
                    }
                }),
                ack.clone(),
            ),
            ScriptMethodDesc::command(
                "setPrecip",
                "Configure rain/snow/hail droplet size, fall speed, wind response, impact, and splash on a region.",
                json!({
                    "type": "object",
                    "properties": {
                        "id": num, "size": vec3, "speed": vec3, "response": vec3, "impact": num, "splash": num
                    }
                }),
                ack.clone(),
            ),
            ScriptMethodDesc::command(
                "setCloud",
                "Create or patch a seeded volumetric storm cloud bank.",
                json!({
                    "type": "object",
                    "properties": {
                        "id": num, "mask": num, "center": vec3, "extent": vec3, "shape": num,
                        "seed": num, "coverage": num, "density": num, "anvil": num, "erosion": num,
                        "softness": num, "deformation": num, "drift": vec3, "shadow": num,
                        "procedural": boolean, "layer": num
                    }
                }),
                ack.clone(),
            ),
            ScriptMethodDesc::command(
                "removeCloud",
                "Remove a cloud volume by ID and cancel its transitions and attachment.",
                json!({"type": "object", "properties": {"id": num}}),
                ack.clone(),
            ),
            ScriptMethodDesc::command(
                "setSurface",
                "Create or patch a surface wetness, puddle, snow-cover, or shelter volume.",
                json!({
                    "type": "object",
                    "properties": {
                        "id": num, "mask": num, "center": vec3, "radii": vec3, "rotation": quat,
                        "wetness": num, "standing": num, "snowCover": num, "shelter": boolean
                    }
                }),
                ack.clone(),
            ),
            ScriptMethodDesc::command(
                "removeSurface",
                "Remove a surface receiver by ID and cancel its attachment.",
                json!({"type": "object", "properties": {"id": num}}),
                ack.clone(),
            ),
            ScriptMethodDesc::command(
                "transition",
                "Schedule a deterministic linear/smoothstep ramp or discrete switch on a region or cloud field.",
                json!({
                    "type": "object",
                    "properties": {
                        "id": num, "cloud": boolean, "field": num, "value": vec3,
                        "duration": num, "easing": num, "switchTick": num
                    }
                }),
                ack.clone(),
            ),
            ScriptMethodDesc::command(
                "strike",
                "Schedule a lightning strike with branched bolt geometry, thunder delay, and optional dynamic point light.",
                json!({
                    "type": "object",
                    "properties": {
                        "id": num, "startTick": num, "point": vec3, "height": num, "intensity": num,
                        "attack": num, "decay": num, "seed": num, "listener": vec3, "speed": num,
                        "cue": num, "lightLumens": num, "lightRadius": num
                    }
                }),
                ack,
            ),
            // --- 13 Queries ---
            ScriptMethodDesc::query(
                "attachment",
                "Inspect actor attachment state for a region, cloud, or surface.",
                json!({"type": "object", "properties": {"id": num, "kind": num}}),
                json!({
                    "type": "object",
                    "properties": {
                        "attached": boolean, "available": boolean, "found": boolean, "id": num,
                        "kind": num, "offset": vec3, "orient": boolean, "target": entity, "tick": num
                    },
                    "required": ["attached", "available", "found", "id", "kind", "offset", "orient", "target", "tick"]
                }),
            ),
            ScriptMethodDesc::query(
                "branch",
                "Query the deterministic branch ID for a lightning strike and branch index.",
                json!({"type": "object", "properties": {"id": num, "index": num}}),
                json!({
                    "type": "object",
                    "properties": {"branchId": num, "found": boolean, "id": num, "seed": num, "tick": num},
                    "required": ["branchId", "found", "id", "seed", "tick"]
                }),
            ),
            ScriptMethodDesc::query(
                "budget",
                "Query simulation work, published buffer sizes, rebuild counts, and active transition counts.",
                json!({"type": "object", "properties": {}}),
                json!({
                    "type": "object",
                    "properties": {
                        "activeTransitions": num, "cells": num, "climateBytes": num, "hostCalls": num,
                        "lightBytes": num, "limited": boolean, "rebuilds": num,
                        "rendererCostAvailable": boolean, "steps": num, "stormBytes": num,
                        "tick": num, "travelBytes": num, "updates": num, "work": num
                    },
                    "required": [
                        "activeTransitions", "cells", "climateBytes", "hostCalls", "lightBytes",
                        "limited", "rebuilds", "rendererCostAvailable", "steps", "stormBytes",
                        "tick", "travelBytes", "updates", "work"
                    ]
                }),
            ),
            ScriptMethodDesc::query(
                "cloud",
                "Inspect a cloud bank by ID or paginate with cursor.",
                json!({"type": "object", "properties": {"id": num, "cursor": num}}),
                json!({
                    "type": "object",
                    "properties": {
                        "anvil": num, "center": vec3, "coverage": num, "deformation": num,
                        "density": num, "drift": vec3, "erosion": num, "extent": vec3,
                        "featureSeed": num, "found": boolean, "id": num, "layer": num,
                        "more": boolean, "next": num, "procedural": boolean, "rebuilds": num,
                        "seed": num, "shadow": num, "shape": num, "softness": num, "tick": num
                    },
                    "required": ["found", "id", "more", "next", "tick"]
                }),
            ),
            ScriptMethodDesc::query(
                "contribution",
                "Paginate contributing regions, clouds, or surfaces at a world XYZ point.",
                json!({"type": "object", "properties": {"point": vec3, "kind": num, "cursor": num}}),
                json!({
                    "type": "object",
                    "properties": {
                        "cloud": num, "flow": vec3, "found": boolean, "hail": num, "id": num,
                        "kind": num, "mask": num, "mean": vec3, "more": boolean, "next": num,
                        "priority": num, "rain": num, "seed": num, "shadow": num,
                        "sheltered": boolean, "snow": num, "snowCover": num, "standing": num,
                        "tick": num, "weight": num, "wetness": num
                    },
                    "required": ["found", "id", "kind", "more", "next", "tick", "weight"]
                }),
            ),
            ScriptMethodDesc::query(
                "events",
                "Paginate scheduled lightning strike events within tick range [from, to].",
                json!({"type": "object", "properties": {"from": num, "to": num, "cursor": num}}),
                json!({
                    "type": "object",
                    "properties": {
                        "attack": num, "branchId": num, "cue": num, "decay": num,
                        "emittedLumens": num, "flash": num, "flashId": num, "found": boolean,
                        "height": num, "id": num, "intensity": num, "lightLumens": num,
                        "lightRadius": num, "more": boolean, "next": num, "point": vec3,
                        "seed": num, "soundId": num, "thunderTick": num, "tick": num
                    },
                    "required": ["found", "id", "more", "next", "tick"]
                }),
            ),
            ScriptMethodDesc::query(
                "field",
                "Sample the projected climate field v1 grid at a world XYZ point.",
                json!({"type": "object", "properties": {"point": vec3}}),
                json!({
                    "type": "object",
                    "properties": {
                        "ambient": num, "clipped": num, "clouds": num, "density": num,
                        "direct": num, "extinction": num, "inside": boolean, "mask": num,
                        "rain": num, "snow": num, "tick": num, "weight": num, "wind": num
                    },
                    "required": [
                        "ambient", "clipped", "clouds", "density", "direct", "extinction",
                        "inside", "mask", "rain", "snow", "tick", "weight", "wind"
                    ]
                }),
            ),
            ScriptMethodDesc::query(
                "inspect",
                "Inspect a weather region by ID or paginate with cursor.",
                json!({"type": "object", "properties": {"id": num, "cursor": num}}),
                json!({
                    "type": "object",
                    "properties": {
                        "ambient": num, "axis": vec3, "center": vec3, "coverage": num,
                        "density": num, "direct": num, "extinction": num, "fade": num,
                        "falloff": num, "found": boolean, "gust": vec3, "hail": num, "id": num,
                        "mask": num, "more": boolean, "next": num, "period": num, "priority": num,
                        "radial": num, "radii": vec3, "radius": num, "rain": num, "rotation": quat,
                        "scale": num, "seed": num, "shape": num, "snow": num, "swirl": num,
                        "tick": num, "turbulence": num, "wind": vec3
                    },
                    "required": ["found", "id", "more", "next", "tick"]
                }),
            ),
            ScriptMethodDesc::query(
                "profile",
                "Inspect a region's precipitation profile by ID or paginate with cursor.",
                json!({"type": "object", "properties": {"id": num, "cursor": num}}),
                json!({
                    "type": "object",
                    "properties": {
                        "authored": boolean, "found": boolean, "id": num, "impact": num,
                        "more": boolean, "next": num, "response": vec3, "size": vec3,
                        "speed": vec3, "splash": num, "tick": num
                    },
                    "required": ["authored", "found", "id", "more", "next", "tick"]
                }),
            ),
            ScriptMethodDesc::query(
                "sample",
                "Evaluate exact continuous world-space atmosphere weather, wind, clouds, and surface masks.",
                json!({"type": "object", "properties": {"point": vec3}}),
                json!({
                    "type": "object",
                    "properties": {
                        "active": boolean, "ambient": num, "clipped": num, "cloud": num,
                        "coverage": num, "density": num, "direct": num, "extinction": num,
                        "flow": vec3, "gust": vec3, "hail": num, "mean": vec3, "rain": num,
                        "scriptWind": num, "seed": num, "shadow": num, "sheltered": boolean,
                        "snow": num, "snowCover": num, "standing": num,
                        "surfaceAvailable": boolean, "tick": num, "unsupported": num,
                        "version": num, "wetness": num, "wind": vec3, "windAvailable": boolean
                    },
                    "required": ["active", "rain", "snow", "wind", "tick"]
                }),
            ),
            ScriptMethodDesc::query(
                "sampleBatch",
                "Evaluate up to 4 world-space XYZ points in a single batch call.",
                json!({"type": "object", "properties": {"points": vec3x4, "size": num}}),
                json!({
                    "type": "object",
                    "properties": {
                        "active": boolean, "ambient": numx4, "clipped": numx4, "cloud": numx4,
                        "coverage": numx4, "density": numx4, "direct": numx4, "extinction": numx4,
                        "flow": vec3x4, "gust": vec3x4, "hail": numx4, "mean": vec3x4,
                        "rain": numx4, "shadow": numx4, "sheltered": boolx4, "size": num,
                        "snow": numx4, "snowCover": numx4, "standing": numx4,
                        "surfaceAvailable": boolx4, "tick": num, "wetness": numx4,
                        "wind": vec3x4, "windAvailable": boolx4
                    },
                    "required": ["active", "size", "tick"]
                }),
            ),
            ScriptMethodDesc::query(
                "status",
                "Query overall atmosphere domain status, active counts, grid resolution, and script baseline.",
                json!({"type": "object", "properties": {}}),
                json!({
                    "type": "object",
                    "properties": {
                        "active": boolean, "cells": num, "center": vec3, "clipped": num,
                        "clouds": num, "effects": num, "events": num, "fade": num,
                        "flashGain": num, "layers": num, "mask": num, "owner": num,
                        "published": num, "rebuilds": num, "regions": num, "requested": vec3,
                        "resolution": vec3, "script": quat, "seed": num, "spacing": vec3,
                        "span": vec3, "surfaces": num, "tick": num, "unsupported": num,
                        "version": num, "windAxis": vec3
                    },
                    "required": ["active", "cells", "clouds", "events", "regions", "surfaces", "tick"]
                }),
            ),
            ScriptMethodDesc::query(
                "surface",
                "Inspect a surface receiver by ID or paginate with cursor.",
                json!({"type": "object", "properties": {"id": num, "cursor": num}}),
                json!({
                    "type": "object",
                    "properties": {
                        "center": vec3, "found": boolean, "id": num, "more": boolean,
                        "next": num, "radii": vec3, "rotation": quat, "shelter": boolean,
                        "snowCover": num, "standing": num, "tick": num, "wetness": num
                    },
                    "required": ["found", "id", "more", "next", "tick"]
                }),
            ),
        ],
    }
}
