//! Bounded read-only queries over the committed coarse fluid state.
//!
//! METHODS.md describes them: `validate`, `detailInfo`, `radiation`, `transfer`,
//! `sample`, `sampleBatch`, `volume`, `inspect`, `profile`, `contact`,
//! `visibility`, `flux`, `slice`, and `fieldAt`.

use crate::detail;
use crate::edit::{arg_bool, arg_id, arg_optional_id, arg_u32, arg_vec3};
use crate::math::{
    IDENTITY_Q, V, ZERO, add, cross, dot, len, mul, pack, rot, sat, sub, transmission, unit,
};
use crate::schema::{
    CH_DEPTH, CH_FLOW, CH_POINT, GPU_LIGHT_BYTES, GPU_SLOTS, MODE_VISUAL,
    MaterialProps, SOLVER_FLIP2D, SOLVER_SHALLOW, solver_channels,
};
use crate::sim::FluidsState;
use crate::solve::{Boundary, Diagnostics, Domain, FluidRegion, Ledger};
use serde_json::{Map, Value, json};

#[derive(Copy, Clone, Default)]
struct SamplePoint {
    inside: bool,
    mask: u32,
    wet: bool,
    y: f32,
    depth: f32,
    v: V,
    rho: f32,
    d: f32,
    heat: f32,
    occupancy: f32,
    pressure: f32,
    bed: f32,
    solid: bool,
    clipped: bool,
}

fn sample_region(region: Option<&FluidRegion>, point: V) -> SamplePoint {
    let mut s = SamplePoint::default();
    let Some(r) = region else {
        return s;
    };
    let a = r.domain;
    if a.id == 0 {
        return s;
    }
    let x = a.local(point);
    if !a.inside(x) {
        return s;
    }
    s.inside = true;
    if a.mode == MODE_VISUAL {
        return s;
    }
    let c = r.cells[a.index(x)];
    s.solid = c.solid != 0.0;
    s.clipped = r.stats.clipped != 0;
    s.mask = solver_channels(a.solver);
    if a.solver >= SOLVER_SHALLOW {
        s.rho = r.mat.density;
    }
    if c.solid != 0.0 {
        s.mask = CH_POINT;
        return s;
    }
    s.pressure = c.p;
    if a.solver == SOLVER_SHALLOW {
        s.depth = c.d;
        s.bed = c.bed + a.base();
        s.y = s.bed + s.depth;
        s.v = add(a.frame, rot(a.q, c.v));
        let b = r.boundary;
        if b.provider >= 3 {
            let axis = if b.face < 2 { 0 } else { 2 };
            let distance = if b.face % 2 == 0 {
                x[axis]
            } else {
                a.size[axis] - x[axis]
            };
            let weight = sat(1.0 - distance / a.dx[axis]);
            s.y += (b.height - s.y) * weight;
            s.depth = (s.y - s.bed).max(0.0);
            s.v = add(s.v, mul(sub(b.velocity, s.v), weight));
        }
        s.wet = s.depth > 1e-6 && point[1] >= s.bed && point[1] <= s.y;
    } else {
        let st = a.stencil(x);
        for j in 0..st.n {
            let cell = r.cells[st.i[j]];
            let w = st.w[j];
            if cell.solid == 0.0 {
                s.v = add(s.v, mul(cell.v, w));
                s.d += cell.d * w;
                s.heat += cell.h * w;
            }
        }
        s.v = add(a.frame, rot(a.q, s.v));
        if a.solver >= SOLVER_FLIP2D {
            s.occupancy = s.d;
            s.d = 0.0;
            s.heat = 0.0;
            if a.delay > 0 {
                s.mask |= CH_DEPTH;
                s.bed = a.base();
                s.depth = r.ledger.reservoir as f32 / (a.size[0] * a.size[2]);
                s.y = s.bed + s.depth;
                if s.depth > 0.0 && x[1] <= s.depth {
                    s.occupancy = 1.0;
                    s.mask &= !CH_FLOW;
                    s.v = ZERO;
                }
            }
            s.wet = s.occupancy > 1e-4;
        }
    }
    s
}

fn head_map(a: &Domain, state_tick: u32) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("found".into(), json!(a.id != 0));
    m.insert("region".into(), json!(a.id));
    m.insert("material".into(), json!(a.material));
    m.insert("solver".into(), json!(a.solver));
    m.insert("mode".into(), json!(a.mode));
    m.insert("tick".into(), json!(a.time));
    m.insert("age".into(), json!(state_tick.saturating_sub(a.time)));
    m.insert(
        "resolution".into(),
        json!([a.shape[0] as f32, a.shape[1] as f32, a.shape[2] as f32]),
    );
    m.insert("spacing".into(), json!(a.dx));
    m
}

/// Sizes of `FluidsState`, `GpuDisplaySlot`, `Source`, `Solid` and `Sensor`. A test compares them.
pub(crate) const STATE_BYTES: usize = 320;
pub(crate) const SLOT_BYTES: usize = 24;
pub(crate) const SOURCE_BYTES: usize = 176;
pub(crate) const SOLID_BYTES: usize = 104;
pub(crate) const SENSOR_BYTES: usize = 136;

impl FluidsState {
    pub fn coarse_flow_bytes(&self) -> u32 {
        (self.gpu_flow.len().max(GPU_SLOTS) * self.gpu_flow_stride() as usize * 16) as u32
    }

    pub fn detail_channel_bytes(&self) -> u32 {
        if let Some(packets) = &self.gpu_detail {
            (packets.spec.len()
                * (detail::ROWS * 16 + detail::GRID * detail::GRID * 4)) as u32
        } else if self.has_detail() {
            detail::BYTES
        } else {
            0
        }
    }

    pub fn published_bytes(&self) -> u32 {
        self.coarse_flow_bytes() + GPU_LIGHT_BYTES + self.detail_channel_bytes()
    }

    /// A script may keep this number, and a replay must find the same one in a browser, where
    /// pointers are half as long. So types with pointers count as on a 64-bit machine.
    pub fn estimated_state_bytes(&self) -> u32 {
        let mut total = STATE_BYTES;
        total += self.gpu_flow.iter().map(|s| SLOT_BYTES + s.rows.len() * 16).sum::<usize>();
        total += self.gpu_slot_region_ids.len() * 4;
        if let Some(p) = &self.gpu_detail {
            total += self.detail_channel_bytes() as usize + p.region_ids.len() * 4;
        }
        for r in &self.regions {
            total += r.cells.len() * std::mem::size_of::<crate::solve::Cell>();
            total += r.parcels.len() * std::mem::size_of::<crate::solve::Parcel>();
            total += r.sources.len() * SOURCE_BYTES;
            total += r.colliders.len() * SOLID_BYTES;
            total += r.fields.len() * std::mem::size_of::<crate::solve::Field>();
            total += r.sensors.len() * SENSOR_BYTES;
        }
        total as u32
    }

    /// Execute any of the 14 read-only Psychoscript fluid queries.
    pub fn execute_query(&self, method: &str, args: &Value) -> world::Result<Value> {
        match method {
            "validate" => Ok(self.query_validate(args)),
            "detailInfo" => Ok(self.query_detail_info(args)),
            "radiation" => Ok(self.query_radiation(args)),
            "transfer" => Ok(self.query_transfer(args)),
            "fieldAt" => Ok(self.query_field_at(args)),
            "visibility" => Ok(self.query_visibility(args)),
            "flux" => Ok(self.query_flux(args)),
            "contact" => Ok(self.query_contact(args)),
            "sample" => Ok(self.query_sample(args, false)),
            "sampleBatch" => Ok(self.query_sample(args, true)),
            "slice" => Ok(self.query_slice(args)),
            "volume" => Ok(self.query_volume(args)),
            "inspect" => Ok(self.query_inspect(args)),
            "profile" => Ok(self.query_profile(args)),
            _ => Err(format!("unknown fluids query fluids.{method}")),
        }
    }

    fn query_validate(&self, args: &Value) -> Value {
        let result = self.validate_domain(args);
        let a = result.unwrap_or_default();
        let e = result.err().unwrap_or((0, 0, 0));
        let solver = arg_u32(args, "solver", SOLVER_SHALLOW, 1, 5).unwrap_or(SOLVER_SHALLOW);
        json!({
            "accepted": e.0 == 0,
            "code": e.0,
            "field": e.1,
            "limit": e.2,
            "work": a.work,
            "cells": a.cells as u32,
            "capacity": a.count as u32,
            "substeps": a.substeps,
            "available": solver_channels(solver),
            "stateBytes": self.estimated_state_bytes(),
            "channelBytes": self.published_bytes(),
            "fieldBytes": self.coarse_flow_bytes(),
            "lightBytes": GPU_LIGHT_BYTES,
        })
    }

    fn query_detail_info(&self, args: &Value) -> Value {
        let region_id = arg_id(args, "region", 1).unwrap_or(0);
        let region = self.slot(region_id).map(|i| &self.regions[i]);
        let Some(r) = region else {
            return json!({
                "found": false,
                "enabled": false,
                "liquid": false,
                "generation": 0,
                "share": 0,
                "cells": [0.0, 0.0, 0.0],
                "cellSize": [0.0, 0.0, 0.0],
                "particles": 0,
                "capacityM3": 0.0,
                "compactCells": [0.0, 0.0, 0.0],
                "compactCellSize": [0.0, 0.0, 0.0],
                "compactParticles": 0,
                "compactCapacityM3": 0.0,
                "channelBytes": self.detail_channel_bytes(),
            });
        };
        let d = &r.detail;
        let a = &r.domain;
        let liquid = a.solver >= SOLVER_SHALLOW;
        let profile = |q: usize| -> ([f32; 3], [f32; 3], u32, f32) {
            if !d.on() {
                return ([0.0; 3], [0.0; 3], 0, 0.0);
            }
            let cells = d.dims[q].map(|k| (8 * k) as f32);
            let cell_size = [
                a.size[0] / cells[0].max(1.0),
                a.size[1] / cells[1].max(1.0),
                a.size[2] / cells[2].max(1.0),
            ];
            let particles = if liquid {
                d.particles_for(q) / d.share.max(1)
            } else {
                0
            };
            let cell_vol = cell_size[0] * cell_size[1] * cell_size[2];
            let cap_m3 = cell_vol * particles as f32 / 8.0;
            (cells, cell_size, particles, cap_m3)
        };
        let (cells, cell_size, particles, cap_m3) = profile(0);
        let (c_cells, c_cell_size, c_particles, c_cap_m3) = profile(1);
        json!({
            "found": true,
            "enabled": d.on(),
            "liquid": liquid,
            "generation": d.generation,
            "share": if d.on() { d.share } else { 0 },
            "bricks": if d.on() { d.bricks_for(0) / d.share.max(1) } else { 0 },
            "cells": cells,
            "cellSize": cell_size,
            "particles": particles,
            "capacityM3": cap_m3,
            "compactCells": c_cells,
            "compactCellSize": c_cell_size,
            "compactParticles": c_particles,
            "compactCapacityM3": c_cap_m3,
            "channelBytes": self.detail_channel_bytes(),
        })
    }

    fn query_radiation(&self, args: &Value) -> Value {
        let region_id = arg_id(args, "region", 1).unwrap_or(0);
        let region = self.slot(region_id).map(|i| &self.regions[i]);
        let (found, thermal, e) = match region {
            Some(r) => (true, r.thermal, r.emission),
            None => (
                false,
                crate::radiation::Thermal::default(),
                crate::radiation::Emission::default(),
            ),
        };
        let l = e.light.unwrap_or_default();
        let published = e.light.is_some();
        json!({
            "found": found,
            "enabled": thermal.enabled,
            "published": published,
            "limited": published && e.flux > l.lumens,
            "outOfBounds": e.rejected,
            "lightId": if published { l.id } else { 0 },
            "priority": if published { l.priority } else { thermal.priority },
            "cells": e.contributing,
            "tick": e.tick,
            "lumens": if published { l.lumens } else { 0.0 },
            "rawLumens": e.flux,
            "previousLumens": if published { l.previous_lumens } else { 0.0 },
            "powerW": e.watts,
            "effectiveAreaM2": e.area,
            "peakK": e.kelvin,
            "radius": if published { l.radius } else { 0.0 },
            "scattering": if published { l.scattering } else { thermal.scattering },
            "color": if published { l.color.to_array() } else { ZERO },
            "position": if published { l.position.to_array() } else { ZERO },
            "previous": if published { l.previous_position.to_array() } else { ZERO },
        })
    }

    fn query_transfer(&self, args: &Value) -> Value {
        let id = arg_u32(args, "event", 0, 0, 16_777_215).unwrap_or(0);
        let (r, terms) = self
            .transfers
            .iter()
            .find(|(t, _)| id != 0 && t.event == id)
            .copied()
            .unwrap_or_default();
        json!({
            "found": r.event != 0,
            "event": r.event,
            "source": r.source,
            "destination": r.destination,
            "stamp": r.stamp,
            "tick": r.tick,
            "debited": r.debited,
            "credited": r.credited,
            "spill": r.spill,
            "duplicates": r.duplicates,
            "gate": terms.gate,
            "requested": terms.requested,
            "spillAllowed": terms.spill_allowed,
        })
    }

    fn region_for(&self, args: &Value) -> Option<&FluidRegion> {
        let id = arg_id(args, "region", 1).unwrap_or(0);
        self.slot(id).map(|i| &self.regions[i])
    }

    fn query_field_at(&self, args: &Value) -> Value {
        let region = self.region_for(args);
        let id = arg_optional_id(args, "id").unwrap_or(0);
        let point = arg_vec3(args, "point", ZERO, -10_000.0, 10_000.0).unwrap_or(ZERO);
        let valid = region.is_some_and(|r| {
            r.domain.id != 0
                && r.domain.mode != MODE_VISUAL
                && (id == 0 || r.fields.iter().any(|f| f.id == id))
        });
        let (acc, h, b, time) = if let Some(r) = region
            && valid
        {
            let (a, h, d) = r.isolated(r.domain.local(point), ZERO, r.domain.time, id);
            (rot(r.domain.q, a), h, d, r.domain.time)
        } else {
            (ZERO, 0.0, 0.0, region.map_or(0, |r| r.domain.time))
        };
        json!({
            "found": valid,
            "tick": time,
            "acceleration": acc,
            "heat": h,
            "density": b,
        })
    }

    fn query_visibility(&self, args: &Value) -> Value {
        let region = self.region_for(args);
        let start = arg_vec3(args, "start", ZERO, -10_000.0, 10_000.0).unwrap_or(ZERO);
        let end = arg_vec3(args, "end", ZERO, -10_000.0, 10_000.0).unwrap_or(ZERO);
        let steps = arg_u32(args, "steps", 8, 1, 32).unwrap_or(8);
        let delta = sub(end, start);
        let ds = len(delta) / steps as f32;
        let mut tau = 0.0f32;
        let ok = region.is_some_and(|r| {
            r.domain.id != 0 && r.domain.mode != MODE_VISUAL && r.domain.solver < SOLVER_SHALLOW
        });
        if let Some(r) = region
            && ok
        {
            for i in 0..steps {
                let pt = add(start, mul(delta, (i as f32 + 0.5) / steps as f32));
                tau += sample_region(Some(r), pt).d * r.mat.extinction * ds;
            }
        }
        json!({
            "found": region.is_some(),
            "available": ok,
            "transmittance": transmission(tau),
            "opticalDepth": tau,
            "samples": if ok { steps } else { 0 },
            "tick": region.map_or(0, |r| r.domain.time),
        })
    }

    fn query_flux(&self, args: &Value) -> Value {
        let region = self.region_for(args);
        let axis_raw = arg_vec3(args, "axis", [1.0, 0.0, 0.0], -1.0, 1.0).unwrap_or([1.0, 0.0, 0.0]);
        let axis = unit(axis_raw);
        let extent = arg_vec3(args, "extent", [1.0, 1.0, 0.0], 0.0, 10_000.0).unwrap_or([1.0, 1.0, 0.0]);
        let center = arg_vec3(args, "center", ZERO, -10_000.0, 10_000.0).unwrap_or(ZERO);
        let tangent = unit(cross(
            axis,
            if axis[1].abs() < 0.9 {
                [0.0, 1.0, 0.0]
            } else {
                [1.0, 0.0, 0.0]
            },
        ));
        let other = cross(tangent, axis);
        let area = extent[0] * extent[1];
        let ok = region.is_some_and(|r| r.domain.id != 0 && r.domain.mode != MODE_VISUAL)
            && len(axis) > 0.9;
        let mut rate = 0.0f32;
        if let Some(r) = region
            && ok
        {
            for j in 0..16 {
                let p = add(
                    center,
                    add(
                        mul(tangent, extent[0] * (((j % 4) as f32 + 0.5) * 0.25 - 0.5)),
                        mul(other, extent[1] * (((j / 4) as f32 + 0.5) * 0.25 - 0.5)),
                    ),
                );
                let s = sample_region(Some(r), p);
                let weight = if r.domain.solver < SOLVER_SHALLOW {
                    s.d
                } else if r.domain.solver == SOLVER_SHALLOW {
                    u32::from(s.wet) as f32
                } else {
                    s.occupancy
                };
                rate += dot(axis, s.v) * area / 16.0 * weight;
            }
        }
        json!({
            "found": region.is_some(),
            "available": ok,
            "rate": rate,
            "area": area,
            "samples": if ok { 16u32 } else { 0u32 },
            "tick": region.map_or(0, |r| r.domain.time),
        })
    }

    fn query_contact(&self, args: &Value) -> Value {
        let region = self.region_for(args);
        let id = arg_id(args, "id", 1).unwrap_or(0);
        let valid = region.is_some_and(|r| r.domain.id != 0 && r.domain.mode != MODE_VISUAL);
        let sensor = region
            .filter(|_| valid)
            .and_then(|r| r.sensors.iter().find(|x| x.id == id && !x.geo.missing))
            .cloned()
            .unwrap_or_default();
        let [x, y, z] = sensor.geo.half;
        json!({
            "found": sensor.id != 0,
            "id": sensor.id,
            "tick": region.map_or(0, |r| r.domain.time),
            "fraction": sensor.fraction,
            "displaced": 8.0 * x * y * z * sensor.fraction,
            "area": 8.0 * (x * y + x * z + y * z) * sensor.fraction,
            "active": sensor.active,
            "event": sensor.event,
            "eventTick": sensor.stamp,
            "enters": sensor.enters,
            "exits": sensor.exits,
            "samples": if sensor.id != 0 { 27u32 } else { 0u32 },
        })
    }

    fn query_sample(&self, args: &Value, batch: bool) -> Value {
        let region = self.region_for(args);
        let a = region.map(|r| r.domain).unwrap_or_default();
        let mut m = head_map(&a, self.tick);
        if batch {
            let mut pts = [ZERO; 4];
            if let Some(arr) = args.get("points").and_then(Value::as_array) {
                for (i, item) in arr.iter().take(4).enumerate() {
                    if let Some(v) = item.as_array()
                        && v.len() == 3
                    {
                        pts[i] = [
                            v[0].as_f64().unwrap_or(0.0) as f32,
                            v[1].as_f64().unwrap_or(0.0) as f32,
                            v[2].as_f64().unwrap_or(0.0) as f32,
                        ];
                    }
                }
            }
            let s = pts.map(|p| sample_region(region, p));
            m.insert("inside".into(), json!(s.map(|r| r.inside)));
            m.insert("available".into(), json!(s.map(|r| r.mask)));
            m.insert("wet".into(), json!(s.map(|r| r.wet)));
            m.insert("surfaceY".into(), json!(s.map(|r| r.y)));
            m.insert("depthM".into(), json!(s.map(|r| r.depth)));
            m.insert("flow".into(), json!(s.map(|r| r.v)));
            m.insert("density".into(), json!(s.map(|r| r.rho)));
            m.insert("concentration".into(), json!(s.map(|r| r.d)));
            m.insert("heat".into(), json!(s.map(|r| r.heat)));
            m.insert("occupancy".into(), json!(s.map(|r| r.occupancy)));
            m.insert("pressure".into(), json!(s.map(|r| r.pressure)));
            m.insert("bedY".into(), json!(s.map(|r| r.bed)));
            m.insert("solid".into(), json!(s.map(|r| r.solid)));
            m.insert("clipped".into(), json!(s.map(|r| r.clipped)));
        } else {
            let pt = arg_vec3(args, "point", ZERO, -10_000.0, 10_000.0).unwrap_or(ZERO);
            let s = sample_region(region, pt);
            m.insert("inside".into(), json!(s.inside));
            m.insert("available".into(), json!(s.mask));
            m.insert("wet".into(), json!(s.wet));
            m.insert("surfaceY".into(), json!(s.y));
            m.insert("depthM".into(), json!(s.depth));
            m.insert("flow".into(), json!(s.v));
            m.insert("density".into(), json!(s.rho));
            m.insert("concentration".into(), json!(s.d));
            m.insert("heat".into(), json!(s.heat));
            m.insert("occupancy".into(), json!(s.occupancy));
            m.insert("pressure".into(), json!(s.pressure));
            m.insert("bedY".into(), json!(s.bed));
            m.insert("solid".into(), json!(s.solid));
            m.insert("clipped".into(), json!(s.clipped));
        }
        Value::Object(m)
    }

    fn query_slice(&self, args: &Value) -> Value {
        let region = self.region_for(args);
        let a = region.map(|r| r.domain).unwrap_or_default();
        let mut m = head_map(&a, self.tick);
        let start = arg_u32(args, "start", 0, 0, u32::MAX).unwrap_or(0) as usize;
        let parcels = arg_bool(args, "particles", false).unwrap_or(false);
        let total = if parcels { a.count } else { a.cells };
        let end = (start + 16).min(total);
        let mut values = [[0.0f32; 4]; 16];
        let mut detail_rows = [[0.0f32; 4]; 16];
        if let Some(r) = region {
            for i in start..end {
                let j = i - start;
                if parcels {
                    let p = r.parcels[i];
                    values[j] = pack(p.x, p.m);
                    detail_rows[j] = pack(p.v, p.age);
                } else {
                    let c = r.cells[i];
                    values[j] = pack(c.v, c.d);
                    detail_rows[j] = [c.h, c.p, c.bed, c.solid];
                }
            }
        }
        m.insert("count".into(), json!(end.saturating_sub(start) as u32));
        m.insert("next".into(), json!(end as u32));
        m.insert("more".into(), json!(end < total));
        m.insert("values".into(), json!(values));
        m.insert("detail".into(), json!(detail_rows));
        Value::Object(m)
    }

    fn query_volume(&self, args: &Value) -> Value {
        let region = self.region_for(args);
        let a = region.map(|r| r.domain).unwrap_or_default();
        let stats = region.map(|r| r.stats).unwrap_or_default();
        let valid = a.id != 0 && a.mode != MODE_VISUAL;
        let ok = valid && a.solver >= SOLVER_SHALLOW;
        let b = if let Some(r) = region
            && ok
        {
            r.ledger
        } else {
            Ledger::default()
        };
        let mut m = head_map(&a, self.tick);
        m.insert("liquid".into(), json!(ok));
        m.insert("initial".into(), json!(b.initial as f32));
        m.insert("contained".into(), json!(b.contained as f32));
        m.insert("reservoir".into(), json!(b.reservoir as f32));
        m.insert(
            "transit".into(),
            json!(if a.solver >= SOLVER_FLIP2D {
                (b.contained - b.reservoir) as f32
            } else {
                0.0
            }),
        );
        m.insert("emitted".into(), json!(b.emitted as f32));
        m.insert("returned".into(), json!(b.returned as f32));
        m.insert("requested".into(), json!(b.requested as f32));
        m.insert("admitted".into(), json!(b.admitted as f32));
        m.insert("removed".into(), json!(b.removed as f32));
        m.insert("overflow".into(), json!(b.overflow as f32));
        m.insert("escaped".into(), json!(b.escaped as f32));
        m.insert("displaced".into(), json!(b.displaced as f32));
        m.insert("transferIn".into(), json!(b.transfer_in as f32));
        m.insert("transferOut".into(), json!(b.transfer_out as f32));
        m.insert("numericalLoss".into(), json!(b.loss as f32));
        m.insert(
            "meanDepth".into(),
            json!(if a.solver == SOLVER_SHALLOW && a.size[0] * a.size[2] > 0.0 {
                b.contained as f32 / (a.size[0] * a.size[2])
            } else {
                0.0
            }),
        );
        m.insert("particles".into(), json!(stats.particles));
        m.insert("wetCells".into(), json!(stats.active));
        Value::Object(m)
    }

    fn query_inspect(&self, args: &Value) -> Value {
        let region = self.region_for(args);
        let a = region.map(|r| r.domain).unwrap_or_default();
        let valid = a.id != 0 && a.mode != MODE_VISUAL;
        let source_id = arg_optional_id(args, "source").unwrap_or(0);
        let s = region
            .and_then(|r| {
                if source_id != 0 {
                    r.sources.iter().find(|x| x.id == source_id).cloned()
                } else {
                    None
                }
            })
            .unwrap_or_default();
        let mat = region.map(|r| r.mat).unwrap_or(MaterialProps {
            density: 0.0,
            viscosity: 0.0,
            extinction: 0.0,
            ..MaterialProps::default()
        });
        let b = region.map(|r| r.boundary).unwrap_or(Boundary::default());
        let mut m = head_map(&a, self.tick);
        m.insert("center".into(), json!(a.center));
        m.insert("size".into(), json!(a.size));
        m.insert(
            "rotation".into(),
            json!(if region.is_some() { a.q } else { IDENTITY_Q }),
        );
        m.insert("active".into(), json!(region.is_some()));
        m.insert("particleCapacity".into(), json!(a.count as u32));
        m.insert("iterations".into(), json!(a.iterations));
        m.insert("maxSubsteps".into(), json!(a.max_steps));
        m.insert("interval".into(), json!(a.interval));
        m.insert("maxSpeed".into(), json!(a.limit));
        m.insert("work".into(), json!(a.work));
        m.insert(
            "channels".into(),
            json!(if valid { solver_channels(a.solver) } else { 0 }),
        );
        m.insert("sourceFound".into(), json!(s.id != 0));
        m.insert("flowM3s".into(), json!(s.rate));
        m.insert("sourcePosition".into(), json!(s.geo.center));
        m.insert("sourceVelocity".into(), json!(s.geo.velocity));
        m.insert("sourceActive".into(), json!(s.active));
        m.insert("drain".into(), json!(s.drain));
        m.insert("sourceRequested".into(), json!(s.requested as f32));
        m.insert("sourceAdmitted".into(), json!(s.admitted as f32));
        m.insert("sourceRemoved".into(), json!(s.removed as f32));
        m.insert("sourceOverflow".into(), json!(s.overflow as f32));
        m.insert("density".into(), json!(mat.density));
        m.insert("viscosity".into(), json!(mat.viscosity));
        m.insert("extinction".into(), json!(mat.extinction));
        m.insert("provider".into(), json!(b.provider));
        m.insert("stamp".into(), json!(b.stamp));
        m.insert("wind".into(), json!(b.wind));
        m.insert("openFaces".into(), json!(a.open));
        m.insert("frameVelocity".into(), json!(a.frame));
        m.insert("cached".into(), json!(a.cache_tick != 0));
        m.insert("cacheTick".into(), json!(a.cache_tick));
        m.insert(
            "surfaceOwner".into(),
            json!(if b.provider >= 3 {
                b.provider
            } else if a.solver >= SOLVER_SHALLOW {
                1
            } else {
                0
            }),
        );
        m.insert(
            "buoyancyOwner".into(),
            json!(if b.provider >= 3 { b.provider } else { 0 }),
        );
        Value::Object(m)
    }

    fn query_profile(&self, args: &Value) -> Value {
        let region = self.region_for(args);
        let a = region.map(|r| r.domain).unwrap_or_default();
        let valid = a.id != 0 && a.mode != MODE_VISUAL;
        let stats = region.map(|r| r.stats).unwrap_or(Diagnostics::default());
        let mut m = head_map(&a, self.tick);
        m.insert("activeCells".into(), json!(stats.active));
        m.insert("solidCells".into(), json!(stats.solids));
        m.insert("particleCount".into(), json!(stats.particles));
        m.insert("reseeded".into(), json!(stats.reseeded));
        m.insert("rejected".into(), json!(stats.rejected));
        m.insert("substeps".into(), json!(a.substeps));
        m.insert("clipped".into(), json!(stats.clipped));
        m.insert("saturated".into(), json!(stats.saturated));
        m.insert("residual".into(), json!(stats.residual));
        m.insert("divergence".into(), json!(stats.divergence));
        m.insert("maxVelocity".into(), json!(stats.peak));
        m.insert("work".into(), json!(a.work));
        m.insert("steps".into(), json!(stats.steps));
        m.insert("stateBytes".into(), json!(self.estimated_state_bytes()));
        m.insert("channelBytes".into(), json!(self.published_bytes()));
        m.insert("fieldBytes".into(), json!(self.coarse_flow_bytes()));
        m.insert("lightBytes".into(), json!(GPU_LIGHT_BYTES));
        m.insert("missingBody".into(), json!(stats.missing));
        m.insert(
            "unavailable".into(),
            json!(if valid {
                127 & !solver_channels(a.solver)
            } else {
                127
            }),
        );
        Value::Object(m)
    }
}
