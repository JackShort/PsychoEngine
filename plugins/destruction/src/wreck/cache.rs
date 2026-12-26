//! Deterministic destruction cache: record breakable simulations into
//! compact sparse tracks and play them back or scrub forward/backward at arbitrary speed with zero
//! rigid-body physics overhead.
use super::*;

const CACHE_VERSION: u8 = 1;
const MAX_CACHE_FRAMES: usize = 60 * 600;
const MAX_CACHES: usize = 64;

/// One recorded `Break` event stored in entity-local coordinates so a cached collapse can even be
/// replayed on an entity placed elsewhere in the scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheEvent {
    pub tick: u32,
    pub kind: Kind,
    pub point: [f32; 3],
    pub size: f32,
    pub volume: f32,
    pub speed: f32,
    pub cause: u32,
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub material: u16,
    #[serde(default, skip_serializing_if = "is_zero_vec3")]
    pub color: [f32; 3],
    #[serde(default, skip_serializing_if = "is_zero_vec3")]
    pub dir: [f32; 3],
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub water: bool,
}

/// Sparse snapshot of every non-standing piece and non-empty rubble heap on a single recorded tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheFrame {
    pub tick: u32,
    pub broken: bool,
    /// `(part_index, entity_local_motion)` sorted by `part_index`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moved: Vec<(u32, Motion)>,
    /// `(part_index, remaining_crumble_ticks, entity_local_motion)` sorted by `part_index`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crumbling: Vec<(u32, u32, Motion)>,
    /// Indices of vanished (`Place::Gone`) parts, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gone: Vec<u32>,
    /// `(mound_index, shows_height_ratio)` for active rubble mounds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub heaps: Vec<(u32, f32)>,
}

/// Self-contained deterministic destruction cache track exportable/importable as JSON.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheTrack {
    pub version: u8,
    pub parts: u32,
    pub mounds: u32,
    pub length: u32,
    pub frames: Vec<CacheFrame>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<CacheEvent>,
}

impl CacheTrack {
    pub fn validate(&self) -> Result<()> {
        if self.version != CACHE_VERSION {
            return Err(format!("unsupported destruction cache version {}", self.version));
        }
        if self.frames.len() > MAX_CACHE_FRAMES {
            return Err(format!("destruction cache exceeds {MAX_CACHE_FRAMES} frames"));
        }
        let mut prev_tick: Option<u32> = None;
        for f in &self.frames {
            if prev_tick.is_some_and(|pt| f.tick <= pt) {
                return Err("destruction cache frames must have strictly increasing ticks".into());
            }
            prev_tick = Some(f.tick);
            for (p, m) in &f.moved {
                if *p >= self.parts || !m.t.iter().all(|v| v.is_finite()) || !m.q.iter().all(|v| v.is_finite()) {
                    return Err("destruction cache contains invalid moved piece".into());
                }
            }
            for (p, _, m) in &f.crumbling {
                if *p >= self.parts || !m.t.iter().all(|v| v.is_finite()) || !m.q.iter().all(|v| v.is_finite()) {
                    return Err("destruction cache contains invalid crumbling piece".into());
                }
            }
            if f.gone.iter().any(|&p| p >= self.parts) {
                return Err("destruction cache contains out-of-range gone piece".into());
            }
            if f.heaps.iter().any(|&(m, h)| m >= self.mounds || !h.is_finite() || !(0.0..=1.5).contains(&h)) {
                return Err("destruction cache contains invalid mound height".into());
            }
        }
        Ok(())
    }

    pub fn fits(&self, t: &Table) -> bool {
        self.parts as usize == t.parts.len() && self.mounds as usize == t.mounds.len()
    }

    /// Capture one sparse `CacheFrame` from an optional live `Wreck`.
    fn capture(tick: u32, t: &Table, wreck: Option<&Wreck>) -> CacheFrame {
        let Some(w) = wreck else {
            return CacheFrame {
                tick,
                broken: false,
                moved: Vec::new(),
                crumbling: Vec::new(),
                gone: Vec::new(),
                heaps: Vec::new(),
            };
        };
        let mut moved: BTreeMap<u32, Motion> = BTreeMap::new();
        for g in &w.groups {
            let m = g.motion(&g.at);
            for &p in g.parts.iter() {
                moved.insert(p, m);
            }
        }
        let mut crumbling = Vec::new();
        let mut gone = Vec::new();
        for (i, place) in w.place.iter().enumerate() {
            let p = i as u32;
            match *place {
                Place::Rests => {
                    if let Some(&m) = w.lies.get(&p) {
                        moved.insert(p, m);
                    }
                }
                Place::Crumbles(left) => {
                    moved.remove(&p);
                    let m = w.lies.get(&p).copied().unwrap_or(Motion::STILL);
                    crumbling.push((p, left, m));
                }
                Place::Gone => {
                    moved.remove(&p);
                    gone.push(p);
                }
                Place::Stands | Place::Loose => {}
            }
        }
        let heaps: Vec<(u32, f32)> = w
            .heaps
            .iter()
            .enumerate()
            .filter_map(|(i, h)| (h.shows > 1e-4).then_some((i as u32, h.shows)))
            .collect();
        let _ = t;
        CacheFrame {
            tick,
            broken: w.broken,
            moved: moved.into_iter().collect(),
            crumbling,
            gone,
            heaps,
        }
    }

    /// Evaluate the cached joint palette at any continuous tick cursor `tick_f`, returning
    /// `(broken, joints)`. When `broken == false`, callers show the intact `Form::Whole` model.
    pub(super) fn joints(&self, t: &Table, tick_f: f32) -> (bool, Arc<[Mat4]>) {
        if self.frames.is_empty() {
            return (false, Arc::from([]));
        }
        let clamped = tick_f.clamp(0.0, self.length.saturating_sub(1) as f32);
        let t0 = clamped.floor() as u32;
        let sub = (clamped - t0 as f32).clamp(0.0, 1.0);
        // Binary search for the last frame with `frame.tick <= t0`.
        let idx0 = self.frames.partition_point(|f| f.tick <= t0).saturating_sub(1);
        let f0 = &self.frames[idx0];
        if !f0.broken {
            return (false, Arc::from([]));
        }
        let f1 = self
            .frames
            .get(idx0 + 1)
            .filter(|f| f.tick == t0.saturating_add(1))
            .unwrap_or(f0);

        let mut own = vec![Mat4::IDENTITY; t.parts.len() + t.mounds.len()];
        for &(p, m0) in &f0.moved {
            let m = if sub > 1e-5 && !std::ptr::eq(f0, f1) {
                if let Ok(k) = f1.moved.binary_search_by_key(&p, |&(id, _)| id) {
                    m0.mix(&f1.moved[k].1, sub)
                } else {
                    m0.mix(&m0, 0.0)
                }
            } else {
                m0.mix(&m0, 0.0)
            };
            own[p as usize] = m;
        }
        for &(p, left, m0) in &f0.crumbling {
            let part = &t.parts[p as usize];
            let size = ((left as f32 - sub) / CRUMBLE as f32).clamp(0.02, 1.0);
            let foot = part.center - Vec3::Y * part.half.y;
            own[p as usize] = m0.mix(&m0, 0.0)
                * Mat4::from_translation(foot)
                * Mat4::from_scale(Vec3::new(0.5 + 0.5 * size, size, 0.5 + 0.5 * size))
                * Mat4::from_translation(-foot);
        }
        for &p in &f0.gone {
            own[p as usize] = Mat4::ZERO;
        }
        let mut h0 = vec![0.0f32; t.mounds.len()];
        let mut h1 = vec![0.0f32; t.mounds.len()];
        for &(m, v) in &f0.heaps {
            h0[m as usize] = v;
        }
        for &(m, v) in &f1.heaps {
            h1[m as usize] = v;
        }
        for (i, m) in t.mounds.iter().enumerate() {
            let full = h0[i] + (h1[i] - h0[i]) * sub;
            own[t.parts.len() + i] = if full <= 0.0 {
                Mat4::ZERO
            } else {
                let wide = 0.4 + 0.6 * full.sqrt();
                Mat4::from_translation(m.at)
                    * Mat4::from_scale(Vec3::new(wide, full, wide))
                    * Mat4::from_translation(-m.at)
            };
        }
        if let Some([place, back]) = &t.place {
            own.iter_mut()
                .for_each(|m| *m = if *m == Mat4::ZERO { *m } else { *back * *m * *place });
        }
        (true, own.into())
    }
}

/// Active recorder capturing a breakable entity's live collapse into a `CacheTrack`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Recorder {
    pub name: String,
    pub start_tick: u32,
    pub last_log_seq: u32,
    pub last_version: Option<u32>,
    pub was_moving: bool,
    pub track: CacheTrack,
}

/// Zero-physics deterministic playback cursor over a named `CacheTrack`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Playback {
    pub name: String,
    pub prev_tick_f: f32,
    pub tick_f: f32,
    pub rate: f32,
    pub looping: bool,
    pub paused: bool,
    pub emit_events: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_emitted: Option<u32>,
    pub version: u32,
}

impl Wrecks {
    /// Start recording a breakable entity into cache `name`.
    pub fn cache_record_start(&mut self, ctx: &TickCtx<'_>, target: &str, name: &str) -> Result<bool> {
        let Some(def) = self.defs.get(target) else {
            return Ok(false);
        };
        if !self.caches.contains_key(name) && self.caches.len() >= MAX_CACHES {
            return Err(format!("too many destruction caches (limit {MAX_CACHES})"));
        }
        let initial = CacheTrack::capture(0, &def.table, self.live.get(target).map(|w| &**w));
        let track = CacheTrack {
            version: CACHE_VERSION,
            parts: def.table.parts.len() as u32,
            mounds: def.table.mounds.len() as u32,
            length: 1,
            frames: vec![initial],
            events: Vec::new(),
        };
        let last_version = self.live.get(target).map(|w| w.version);
        let was_moving = self.live.get(target).is_some_and(|w| w.moves());
        self.recorders.insert(
            target.to_owned(),
            Recorder {
                name: name.to_owned(),
                start_tick: ctx.tick,
                last_log_seq: self.log.sequence,
                last_version,
                was_moving,
                track,
            },
        );
        Ok(true)
    }

    /// Stop recording `target` and commit the finished track to `self.caches`.
    pub fn cache_record_stop(&mut self, target: &str) -> Option<String> {
        let rec = self.recorders.remove(target)?;
        let name = rec.name.clone();
        self.caches.insert(rec.name, rec.track);
        Some(name)
    }

    /// Load an externally supplied `CacheTrack` under `name`.
    pub fn cache_load(&mut self, name: &str, track: CacheTrack) -> Result<()> {
        if !self.caches.contains_key(name) && self.caches.len() >= MAX_CACHES {
            return Err(format!("too many destruction caches (limit {MAX_CACHES})"));
        }
        track.validate()?;
        self.caches.insert(name.to_owned(), track);
        Ok(())
    }

    /// Start zero-physics deterministic playback of cached track `name` on `target`.
    #[allow(clippy::too_many_arguments)]
    pub fn cache_play(
        &mut self,
        ctx: &mut TickCtx<'_>,
        target: &str,
        name: &str,
        tick: f32,
        rate: f32,
        looping: bool,
        paused: bool,
        emit_events: bool,
    ) -> Result<bool> {
        let Some(def) = self.defs.get(target) else {
            return Ok(false);
        };
        let Some(track) = self.caches.get(name) else {
            return Ok(false);
        };
        if !track.fits(&def.table) {
            return Err(format!("cache '{name}' does not match pieces of '{target}'"));
        }
        // Remove any live loose physics bodies so playback runs with zero rigid-body overhead.
        if let Some(w) = self.live.remove(target) {
            let gone: BTreeSet<String> = w
                .groups
                .iter()
                .map(|g| g.body(target))
                .filter(|b| ctx.physics.piece_owner(b).is_some())
                .collect();
            if !gone.is_empty() {
                ctx.physics.remove_pieces(&gone)?;
            }
        }
        self.recorders.remove(target);
        let max_t = track.length.saturating_sub(1) as f32;
        let t = tick.clamp(0.0, max_t);
        let version = self.playbacks.get(target).map_or(1, |p| p.version.wrapping_add(1).max(1));
        self.playbacks.insert(
            target.to_owned(),
            Playback {
                name: name.to_owned(),
                prev_tick_f: t,
                tick_f: t,
                rate: rate.clamp(-16.0, 16.0),
                looping,
                paused,
                emit_events,
                last_emitted: None,
                version,
            },
        );
        Ok(true)
    }

    /// Scrub an active playback cursor instantaneously to `tick` (forward or backward).
    pub fn cache_seek(&mut self, target: &str, tick: f32, paused: Option<bool>) -> bool {
        let Some(pb) = self.playbacks.get_mut(target) else {
            return false;
        };
        let Some(track) = self.caches.get(&pb.name) else {
            return false;
        };
        let t = tick.clamp(0.0, track.length.saturating_sub(1) as f32);
        pb.prev_tick_f = t;
        pb.tick_f = t;
        pb.last_emitted = None;
        if let Some(p) = paused {
            pb.paused = p;
        }
        pb.version = pb.version.wrapping_add(1).max(1);
        true
    }

    /// Stop active playback on `target` and restore its authored static body if replaced.
    pub fn cache_stop(&mut self, ctx: &mut TickCtx<'_>, target: &str) -> Result<bool> {
        if self.playbacks.remove(target).is_none() {
            return Ok(false);
        }
        if let (Some(def), Some(base)) = (self.defs.get(target), stand(ctx, target))
            && def.traits.collision
            && ctx.physics.piece_owner(target).is_some()
        {
            ctx.physics.return_own(target, def.body.as_ref(), base.t, base.q)?;
        }
        Ok(true)
    }

    pub fn cache_track(&self, name: &str) -> Option<&CacheTrack> {
        self.caches
            .get(name)
            .or_else(|| self.recorders.values().find(|r| r.name == name).map(|r| &r.track))
    }

    /// Advance active cache playbacks and sample active cache recorders once per simulation tick.
    pub(super) fn tick_caches(&mut self, ctx: &TickCtx<'_>) {
        // 1. Sample active recorders.
        if !self.recorders.is_empty() {
            let defs = self.defs.clone();
            for (target, rec) in &mut self.recorders {
                let Some(def) = defs.get(target) else { continue };
                let rel = ctx.tick.saturating_sub(rec.start_tick);
                rec.track.length = rec.track.length.max(rel.saturating_add(1));
                let w = self.live.get(target);
                let cur_ver = w.map(|w| w.version);
                let moving = w.is_some_and(|w| w.moves());
                let changed = cur_ver != rec.last_version || moving || rec.was_moving;
                if changed && rec.track.frames.len() < MAX_CACHE_FRAMES {
                    let frame = CacheTrack::capture(rel, &def.table, w.map(|w| &**w));
                    if rec.track.frames.last().is_some_and(|last| last.tick == rel) {
                        *rec.track.frames.last_mut().unwrap() = frame;
                    } else {
                        rec.track.frames.push(frame);
                    }
                }
                rec.last_version = cur_ver;
                rec.was_moving = moving;
                // Record any new break events emitted by this entity in entity-local space.
                let base = stand(ctx, target).unwrap_or(Motion::STILL);
                let home_rot = base.turn().conjugate();
                for row in self.log.rows.iter().filter(|r| r.sequence > rec.last_log_seq && r.target == *target) {
                    let local_pt = base.back(Vec3::from_array(row.point));
                    let local_dir = (home_rot * Vec3::from_array(row.dir).as_dvec3()).as_vec3();
                    rec.track.events.push(CacheEvent {
                        tick: rel,
                        kind: row.kind,
                        point: local_pt.to_array(),
                        size: row.size,
                        volume: row.volume,
                        speed: row.speed,
                        cause: row.cause,
                        material: row.material,
                        color: row.color,
                        dir: local_dir.to_array(),
                        water: row.water,
                    });
                }
                rec.last_log_seq = self.log.sequence;
            }
        }

        // 2. Step active playbacks and optionally replay cached break events for GPU debris/audio.
        if !self.playbacks.is_empty() {
            let mut replay_events: Vec<Break> = Vec::new();
            for (target, pb) in &mut self.playbacks {
                let Some(track) = self.caches.get(&pb.name) else { continue };
                let max_t = track.length.saturating_sub(1) as f32;
                pb.prev_tick_f = pb.tick_f;
                if !pb.paused && pb.rate != 0.0 && max_t > 0.0 {
                    let mut next = pb.tick_f + pb.rate;
                    let mut wrapped = false;
                    if pb.looping {
                        let span = track.length as f32;
                        if next >= span || next < 0.0 {
                            next = next.rem_euclid(span).min(max_t);
                            wrapped = true;
                        }
                    } else {
                        next = next.clamp(0.0, max_t);
                    }
                    if wrapped {
                        pb.prev_tick_f = next;
                        pb.last_emitted = None;
                    }
                    pb.tick_f = next;
                    if (pb.tick_f - pb.prev_tick_f).abs() > 1e-6 || wrapped {
                        pb.version = pb.version.wrapping_add(1).max(1);
                    }
                }
                if pb.emit_events && !pb.paused && pb.rate > 0.0 {
                    let cur_tick = pb.tick_f.floor() as u32;
                    let base = stand(ctx, target).unwrap_or(Motion::STILL);
                    let def = self.defs.get(target);
                    let from_tick = pb.last_emitted.map_or(0, |t| t.saturating_add(1));
                    if cur_tick >= from_tick {
                        for ev in track.events.iter().filter(|e| e.tick >= from_tick && e.tick <= cur_tick) {
                            let wp = base.at(Vec3::from_array(ev.point));
                            let wdir = (base.turn() * Vec3::from_array(ev.dir).as_dvec3()).as_vec3();
                            let floor = ctx.stage.terrain.height(wp.x, wp.z).max(
                                base.t[1] + def.map_or(0.0, |d| d.table.floor),
                            );
                            replay_events.push(Break {
                                sequence: 0,
                                tick: ctx.tick,
                                target: target.clone(),
                                kind: ev.kind,
                                point: wp.to_array(),
                                size: ev.size,
                                volume: ev.volume,
                                speed: ev.speed,
                                cause: ev.cause,
                                material: ev.material,
                                floor,
                                color: ev.color,
                                dir: wdir.to_array(),
                                water: ev.water,
                            });
                        }
                        pb.last_emitted = Some(cur_tick);
                    }
                }
            }
            for row in replay_events {
                self.log.add(row);
            }
        }
    }

    pub(super) fn playback_pieces(&self, entity: &str, alpha: f32) -> Option<Option<Pieces>> {
        let pb = self.playbacks.get(entity)?;
        let def = self.defs.get(entity)?;
        let track = self.caches.get(&pb.name)?;
        let moving = (pb.tick_f - pb.prev_tick_f).abs() > 1e-6;
        let eval_tick = if moving {
            pb.prev_tick_f + (pb.tick_f - pb.prev_tick_f) * alpha
        } else {
            pb.tick_f
        };
        let (broken, joints) = track.joints(&def.table, eval_tick);
        if !broken {
            return Some(None);
        }
        let high = u64::from(pb.version) << 32;
        let version = if moving {
            high | u64::from(eval_tick.to_bits()) | 1
        } else {
            high | 1
        };
        Some(Some(Pieces { version, joints }))
    }
}
