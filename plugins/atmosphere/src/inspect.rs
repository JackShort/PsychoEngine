//! The 13 read-only snapshot queries.
//!
//! Pagination cursors are ordinals in the current committed version, never raw
//! memory offsets.

use crate::edit::{FIELDS, FLOW, PRECIP, arg_u32, arg_vec3};
use crate::field::{
    Reading, Vec3, at, bank, box_distance, flow, hash, id, id_at, key, local, scale, sub, weight,
    xyz,
};
use crate::schema::{CLOUD, EVENT, REGION, SURFACE, U24, UNSUPPORTED_FIELD_V1_BITS};
use crate::sim::AtmosphereState;
use serde_json::{Map, Value, json};

fn insert_page(
    map: &mut Map<String, Value>,
    found: bool,
    item_id: u32,
    tick: u32,
    next: u32,
    more: bool,
) {
    map.insert("found".into(), json!(found));
    map.insert("id".into(), json!(item_id));
    map.insert("tick".into(), json!(tick));
    map.insert("next".into(), json!(next));
    map.insert("more".into(), json!(more));
}

impl AtmosphereState {
    pub fn query_json(&self, method: &str, args: &Value) -> world::Result<Value> {
        match method {
            "attachment" => Ok(self.attachment_query(args)),
            "sample" => Ok(self.sample_query(args, false)),
            "sampleBatch" => Ok(self.sample_query(args, true)),
            "status" => Ok(self.status_query()),
            "budget" => Ok(self.budget_query()),
            "field" => Ok(self.field_query(args)),
            "events" => Ok(self.events_query(args)),
            "branch" => Ok(self.branch_query(args)),
            "inspect" => Ok(self.inspect_query(REGION, false, args)),
            "profile" => Ok(self.inspect_query(REGION, true, args)),
            "cloud" => Ok(self.inspect_query(CLOUD, false, args)),
            "surface" => Ok(self.inspect_query(SURFACE, false, args)),
            "contribution" => Ok(self.contribution_query(args)),
            _ => Err(format!("unknown plugin query atmosphere.{method}")),
        }
    }

    fn sample_query(&self, args: &Value, batch: bool) -> Value {
        let mut map = Map::new();
        map.insert("tick".into(), json!(self.tick));
        map.insert("active".into(), json!(self.active));
        let mut v = [Reading::default(); 4];
        if batch {
            let mut pts = [[0.0f32; 3]; 4];
            if let Some(arr) = args.get("points").and_then(Value::as_array) {
                for (j, item) in arr.iter().take(4).enumerate() {
                    if let Some(p) = item.as_array()
                        && p.len() >= 3
                    {
                        pts[j] = [
                            p[0].as_f64().unwrap_or(0.0) as f32,
                            p[1].as_f64().unwrap_or(0.0) as f32,
                            p[2].as_f64().unwrap_or(0.0) as f32,
                        ];
                    }
                }
            }
            let n = arg_u32(args, "size", 0).min(4);
            for j in 0..n as usize {
                v[j] = self.evaluate(pts[j], false);
            }
            map.insert("size".into(), json!(n));
        } else {
            let pt = arg_vec3(args, "point", [0.0; 3]);
            v[0] = self.evaluate(pt, false);
            map.insert("scriptWind".into(), json!(self.baseline()[0]));
            map.insert("version".into(), json!(self.revision));
            map.insert("seed".into(), json!(self.seed()));
            map.insert("unsupported".into(), json!(UNSUPPORTED_FIELD_V1_BITS));
        }

        macro_rules! item {
            ($name:literal, $member:ident) => {
                if batch {
                    map.insert(
                        $name.into(),
                        json!([v[0].$member, v[1].$member, v[2].$member, v[3].$member]),
                    );
                } else {
                    map.insert($name.into(), json!(v[0].$member));
                }
            };
            (bool $name:literal, $member:ident) => {
                if batch {
                    map.insert(
                        $name.into(),
                        json!([
                            v[0].$member != 0,
                            v[1].$member != 0,
                            v[2].$member != 0,
                            v[3].$member != 0
                        ]),
                    );
                } else {
                    map.insert($name.into(), json!(v[0].$member != 0));
                }
            };
        }

        item!("mean", mean);
        item!("gust", gust);
        item!("flow", flow);
        item!("wind", wind);
        item!(bool "windAvailable", vector);
        item!("rain", rain);
        item!("snow", snow);
        item!("hail", hail);
        item!("coverage", coverage);
        item!("density", density);
        item!("extinction", extinction);
        item!("direct", direct);
        item!("ambient", ambient);
        item!("cloud", cloud);
        item!("shadow", shadow);
        item!("wetness", wet);
        item!("standing", standing);
        item!("snowCover", cover);
        item!(bool "surfaceAvailable", surface);
        item!(bool "sheltered", sheltered);
        item!("clipped", clipped);

        Value::Object(map)
    }

    pub fn status_query(&self) -> Value {
        let n = self.resolution;
        let span = xyz(self.p[1]);
        let spacing: Vec3 = std::array::from_fn(|a| {
            if n[a] <= 1 {
                0.0
            } else {
                span[a] / (n[a] - 1) as f32
            }
        });
        let active_u = u32::from(self.active);
        json!({
            "tick": self.tick,
            "active": self.active,
            "published": self.published * active_u,
            "regions": self.n[0].saturating_sub(1),
            "clouds": self.n[1],
            "surfaces": self.n[2],
            "events": self.n[3],
            "cells": self.cells(),
            "seed": self.seed(),
            "version": self.revision,
            "mask": self.mask * active_u,
            "effects": self.p[3][0] as u32,
            "layers": self.p[3][3] as u32,
            "rebuilds": self.rebuilds,
            "windAxis": self.axis,
            "flashGain": self.p[3][1],
            "resolution": n.map(|i| i as f32),
            "requested": self.requested.map(|i| i as f32),
            "center": xyz(self.p[0]),
            "span": span,
            "spacing": spacing,
            "fade": self.p[5][3],
            "clipped": self.clipped * active_u,
            "script": self.baseline(),
            "unsupported": UNSUPPORTED_FIELD_V1_BITS,
            "owner": key("atmosphere"),
        })
    }

    pub fn budget_query(&self) -> Value {
        let active_u = u32::from(self.active);
        json!({
            "tick": self.tick,
            "steps": self.steps,
            "cells": self.cells(),
            "updates": self.updates,
            "work": self.work,
            "hostCalls": self.calls,
            "climateBytes": 48 * active_u + 32 * self.cells(),
            "stormBytes": if self.active { (self.p.len() * 16) as u32 } else { 0 },
            "travelBytes": self.travel_len * 16,
            "lightBytes": self.light_count * 64,
            "rebuilds": self.rebuilds,
            "rendererCostAvailable": false,
            "limited": self.resolution != self.requested,
            "activeTransitions": self.transitions.iter().filter(|t| t.field != 0).count() as u32,
        })
    }

    fn field_query(&self, args: &Value) -> Value {
        let pt = arg_vec3(args, "point", [0.0; 3]);
        let r = self.sample_grid_field(pt);
        json!({
            "tick": r.tick,
            "weight": r.weight,
            "inside": r.inside,
            "mask": r.mask,
            "clipped": r.clipped,
            "density": r.lanes[0],
            "extinction": r.lanes[1],
            "wind": r.lanes[2],
            "clouds": r.lanes[3],
            "rain": r.lanes[4],
            "snow": r.lanes[5],
            "direct": r.lanes[6],
            "ambient": r.lanes[7],
        })
    }

    fn inspect_query(&self, g: usize, profile: bool, args: &Value) -> Value {
        let k = arg_u32(args, "id", 0);
        let i = if k == 0 {
            arg_u32(args, "cursor", 0) as usize
        } else {
            self.find(g, k).unwrap_or(usize::MAX)
        };
        let found = i < self.n[g] as usize;
        let mut empty = [[0.0; 4]; 13];
        if g == REGION {
            empty[3][3] = 1.0;
        } else if g == SURFACE {
            empty[2][3] = 1.0;
        }
        let r = if found {
            &self.p[at(&self.p, g, i)..]
        } else {
            &empty[..]
        };
        let next = if found { i as u32 + 1 } else { self.n[g] };
        let mut map = Map::new();
        insert_page(
            &mut map,
            found,
            r[0][id_at(g)] as u32,
            self.tick,
            next,
            next < self.n[g],
        );
        if profile {
            map.insert("authored".into(), json!(r[12][3] != 0.0));
            let src = if found && r[12][3] == 0.0 {
                &self.p[12..]
            } else {
                r
            };
            for d in PRECIP {
                d.inspect_to_map(src, &mut map);
            }
        } else {
            for d in FIELDS[g] {
                d.inspect_to_map(r, &mut map);
            }
            if g == REGION {
                map.insert("mask".into(), json!(r[0][2] as u32));
                map.insert("seed".into(), json!(r[2][3] as u32));
                for d in FLOW {
                    d.inspect_to_map(r, &mut map);
                }
            }
            if g == CLOUD {
                map.insert("featureSeed".into(), json!(r[0][2] as u32));
                map.insert("rebuilds".into(), json!(r[5][2] as u32));
            }
        }
        Value::Object(map)
    }

    fn events_query(&self, args: &Value) -> Value {
        let start = arg_u32(args, "from", 0);
        let end = arg_u32(args, "to", U24);
        let cursor = arg_u32(args, "cursor", 0) as usize;
        let matches = |&j: &usize| {
            let t = self.p[at(&self.p, EVENT, j) + 1][0] as u32;
            t >= start && t <= end
        };
        let mut all = (cursor..self.n[EVENT] as usize).filter(matches);
        let found = all.next();
        let more = all.next().is_some();
        let empty = [[0.0; 4]; 5];
        let r = if let Some(i) = found {
            &self.p[at(&self.p, EVENT, i)..]
        } else {
            &empty[..]
        };
        let mut map = Map::new();
        insert_page(
            &mut map,
            found.is_some(),
            r[0][3] as u32,
            r[1][0] as u32,
            found.map_or(self.n[EVENT], |i| i as u32 + 1),
            more,
        );
        map.insert("point".into(), json!(xyz(r[0])));
        map.insert("seed".into(), json!(r[1][1] as u32));
        map.insert("height".into(), json!(r[1][2]));
        map.insert("flash".into(), json!(r[1][3]));
        map.insert("intensity".into(), json!(r[2][0]));
        map.insert("attack".into(), json!(r[2][1] as u32));
        map.insert("decay".into(), json!(r[2][2] as u32));
        map.insert("thunderTick".into(), json!(r[2][3] as u32));
        map.insert("branchId".into(), json!(r[3][0] as u32));
        map.insert("flashId".into(), json!(r[3][1] as u32));
        map.insert("soundId".into(), json!(r[3][2] as u32));
        map.insert("cue".into(), json!(r[3][3] as u32));
        map.insert("lightLumens".into(), json!(r[4][1]));
        map.insert("lightRadius".into(), json!(r[4][2]));
        map.insert("emittedLumens".into(), json!(r[4][3]));
        Value::Object(map)
    }

    fn branch_query(&self, args: &Value) -> Value {
        let k = arg_u32(args, "id", 0);
        let idx = arg_u32(args, "index", 0);
        let found = self.find(EVENT, k);
        let mut seed = 0u32;
        let mut branch = 0u32;
        let mut tick = 0u32;
        if let Some(i) = found {
            let b = at(&self.p, EVENT, i);
            seed = self.p[b + 4][0] as u32;
            tick = self.p[b + 1][0] as u32;
            branch = (hash(seed ^ idx) & U24).max(1);
        }
        json!({
            "found": found.is_some(),
            "id": k,
            "tick": tick,
            "seed": seed,
            "branchId": branch,
        })
    }

    fn contribution_query(&self, args: &Value) -> Value {
        let x = arg_vec3(args, "point", [0.0; 3]);
        let cursor = arg_u32(args, "cursor", 0) as usize;
        let kind = arg_u32(args, "kind", 1).clamp(1, 3);
        let g = (kind - 1) as usize;
        let mut found = None;
        let mut more = false;
        let mut t = 0.0;
        let mut cloud = 0.0;
        let mut shadow = 0.0;
        if self.active {
            for j in cursor..self.n[g] as usize {
                let b = at(&self.p, g, j);
                let mut density = (0.0, 0.0);
                let influence = match g {
                    REGION => weight(&self.p, b, x),
                    CLOUD => {
                        if self.p[b][3] > self.p[3][3] {
                            continue;
                        }
                        density = bank(&self.p, b, x, self.p[3][2]);
                        if density.0 <= 0.0 && density.1 <= 0.0 {
                            continue;
                        }
                        1.0
                    }
                    _ => {
                        let r = &self.p[b..];
                        let p = local(sub(x, xyz(r[0])), r[2]);
                        if box_distance(p, xyz(r[1])) < 0.0 {
                            continue;
                        }
                        1.0
                    }
                };
                if influence == 0.0 {
                    continue;
                }
                if found.is_some() {
                    more = true;
                    break;
                }
                t = influence;
                (cloud, shadow) = density;
                found = Some(j);
            }
        }
        let empty = [[0.0; 4]; 13];
        let mut r = &empty[..];
        let mut surface = &empty[..];
        let mut velocity = [0.0; 3];
        let mut seed = 0u32;
        if let Some(j) = found {
            let b = at(&self.p, g, j);
            if g == REGION {
                r = &self.p[b..];
                velocity = scale(flow(&self.p, b, x), t);
                seed = r[2][3] as u32;
            } else if g == CLOUD {
                seed = self.p[b][2] as u32;
            } else {
                surface = &self.p[b..];
            }
        }
        let mut map = Map::new();
        insert_page(
            &mut map,
            found.is_some(),
            found.map_or(0, |j| id(&self.p, g, j)),
            self.tick,
            found.map_or(self.n[g], |i| i as u32 + 1),
            more,
        );
        map.insert("kind".into(), json!(kind));
        map.insert("weight".into(), json!(t));
        map.insert("mask".into(), json!(r[0][2] as u32));
        map.insert("priority".into(), json!(r[0][3] as i32));
        map.insert("flow".into(), json!(velocity));
        map.insert("mean".into(), json!(xyz(r[4])));
        map.insert("seed".into(), json!(seed));
        map.insert("rain".into(), json!(r[8][0]));
        map.insert("snow".into(), json!(r[8][1]));
        map.insert("hail".into(), json!(r[8][2]));
        map.insert("cloud".into(), json!(cloud));
        map.insert("shadow".into(), json!(shadow));
        map.insert("sheltered".into(), json!(surface[1][3] != 0.0));
        map.insert("wetness".into(), json!(surface[3][0]));
        map.insert("standing".into(), json!(surface[3][1]));
        map.insert("snowCover".into(), json!(surface[3][2]));
        Value::Object(map)
    }
}
