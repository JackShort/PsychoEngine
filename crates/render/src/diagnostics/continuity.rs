//! Inspect the committed cast, fallback ranges and the actual temporal input
//! and output. These observations never render, advance or reset a frame.
use super::*;
use crate::rig::Skin;
use art::cast::{BODY, ENGINE, GUIDON, HORSE, JOINTS, LEVELS, RIDER, SADDLE};
use std::collections::{BTreeMap, BTreeSet};

type Poses = [Mat4; JOINTS];

fn mark(terrain: &world::Terrain, p: Vec3, previous: Vec3, point: &str) -> Value {
    let gap = p.y - terrain.height(p.x, p.z);
    let old_gap = previous.y - terrain.height(previous.x, previous.z);
    let delta = p - previous;
    json!({"point":point,"world":p.to_array(),"previous":previous.to_array(),"support":"@terrain",
        "gap":gap,"previousGap":old_gap,"travel":delta.length(),
        "horizontal":vec2(delta.x,delta.z).length()})
}

fn calibrated(cast: &Cast, kind: usize, skin: &Skin, t: &world::Terrain) -> Vec<Value> {
    let info = cast.inspection_rig(kind);
    let mut points = Vec::with_capacity(4);
    if kind == HORSE {
        for (i, j) in [12usize, 17, 22, 27].into_iter().enumerate() {
            let at = |palette: &Poses| match info {
                Some(meta) => {
                    let mut pivot = Vec3::from_array(meta.rest[j]);
                    // Calibrated bind sole below the last articulated joint.
                    pivot.y = if i < 2 { -0.0048 } else { -0.0038 };
                    palette[16 + j].transform_point3(pivot)
                }
                None => palette[12 + i].transform_point3(Vec3::NEG_Y * 0.109),
            };
            let name = ["frontLeft", "frontRight", "rearLeft", "rearRight"][i];
            points.push(mark(t, at(&skin.current), at(&skin.previous), name))
        }
    } else if kind == BODY {
        if let Some(meta) = info {
            for (j, name) in [
                (18, "leftHeel"),
                (19, "leftToe"),
                (22, "rightHeel"),
                (23, "rightToe"),
            ] {
                let pivot = Vec3::from_array(meta.rest[j]);
                let h = if j % 2 == 0 { 0.109 } else { 0.047 };
                let at = |palette: &Poses| palette[16 + j].transform_point3(pivot) - Vec3::Y * h;
                points.push(mark(t, at(&skin.current), at(&skin.previous), name));
            }
        } else {
            for (j, name) in [(11, "rightHeel"), (12, "leftHeel")] {
                let at = |palette: &Poses| palette[j].transform_point3(Vec3::NEG_Y * 0.109);
                points.push(mark(t, at(&skin.current), at(&skin.previous), name));
            }
        }
    }
    points
}

fn seat(cast: &Cast, rider: &Skin, mount: &Skin) -> Value {
    let info = cast.inspection_rig(RIDER);
    let pelvis = |p: &Poses| match info {
        Some(meta) => p[16].transform_point3(meta.rest[0].into()),
        None => p[0].w_axis.truncate(),
    };
    let socket = |p: &Poses| p[0].transform_point3(SADDLE);
    let a = pelvis(&rider.current);
    let b = socket(&mount.current);
    let previous = pelvis(&rider.previous) - socket(&mount.previous);
    let mut stirrup = 0f32;
    let mut grip = None;
    let mut joins = None;
    if let Some(meta) = info {
        for (j, k) in [(18, 12), (22, 11)] {
            let foot = rider.current[16 + j].transform_point3(meta.rest[j].into());
            stirrup = stirrup.max(foot.distance(rider.current[k].w_axis.truncate()))
        }
        if cast.inspection_rig(HORSE).is_some() {
            // The reins are three independently skinned links on each side.
            // Compare their actual endpoints with the other rig's wrist.
            let hand = rider.current[30].transform_point3(meta.rest[14].into());
            let end = |k: usize| mount.current[k].transform_point3(Vec3::Y);
            let seam = |k: usize| end(k).distance(mount.current[k + 1].w_axis.truncate());
            grip = Some(end(6).distance(hand).max(end(9).distance(hand)));
            joins = Some([4, 5, 7, 8].into_iter().map(seam).fold(0f32, f32::max));
        }
    }
    json!({"pelvis":a.to_array(),"socket":b.to_array(),"drift":a.distance(b),
        "change":(a-b-previous).length(),"stirrup":info.map(|_|stirrup),
        "reinGrip":grip,"reinJoin":joins})
}

fn kind_name(kind: usize) -> &'static str {
    match kind {
        BODY => "body",
        RIDER => "rider",
        HORSE => "mount",
        ENGINE => "vehicle",
        GUIDON => "banner",
        _ => "unknown",
    }
}

fn inventory(r: &Renderer, game: &Game) -> Value {
    let cast = &r.steady.cast;
    let world = &r.steady.world;
    let state = &game.run.state;
    let terrain = game.project.game.terrain();
    let mut lookup = BTreeMap::new();
    let mut batches = Vec::new();
    let mut duplicates = Vec::new();
    for (batch, range) in cast.ranges.iter().enumerate() {
        if range.is_empty() {
            continue;
        }
        let count = range.len();
        let kind = batch / LEVELS;
        let tier = batch % LEVELS;
        for slot in range.clone() {
            let skin = &cast.skins[slot as usize];
            let tag = skin.data.x as u32;
            if lookup.insert(tag, (kind, tier, skin)).is_some() {
                duplicates.push(tag)
            }
        }
        let triangles = world.parts[batch].len() / 3;
        batches.push(json!({"kind":kind_name(kind),"tier":tier,"calls":1,"instances":count,"palettes":count,
            "triangles":triangles*count,"vertices":world.part_vertices[batch]*count,"paletteBytes":count*std::mem::size_of::<Skin>()}));
    }
    let mut roster = vec![];
    let mut expected = BTreeSet::new();
    let mut missing = vec![];
    let marks = cast
        .marks
        .iter()
        .filter_map(|v| v["tag"].as_u64().map(|tag| (tag as u32, v)))
        .collect::<BTreeMap<_, _>>();
    let mut record = |tag: u32,
                      kind: usize,
                      entity: String,
                      reason: Option<&str>,
                      group: usize,
                      owner: u8,
                      owner_role: &str| {
        expected.insert(tag);
        let actual = lookup.get(&tag);
        let correct = actual
            .is_some_and(|(k, tier, _)| kind == *k && !world.parts[k * LEVELS + tier].is_empty());
        let hidden = match reason {
            Some(v) => Some(v),
            None if correct => None,
            _ => {
                missing.push(tag);
                Some("unallocated")
            }
        };
        json!({"tag":tag,"entity":entity,"formation":group,"owner":owner,"role":owner_role,"kind":kind_name(kind),
            "allocated":correct,"tier":actual.map(|(_,tier,_)|tier),"hidden":hidden})
    };
    let mut contacts = vec![];
    for (i, u) in state.units.iter().enumerate() {
        let group = &state.groups[u.group];
        let tag = i as u32 + 1;
        let actor = group.member_id(i);
        let mounted = group.role == world::Role::Cavalry;
        let kind = if mounted { RIDER } else { BODY };
        let mark = marks.get(&tag);
        let reason = if !u.alive() {
            Some("out")
        } else if mark.is_some_and(|m| m["status"] == "frustum") {
            Some("frustum")
        } else {
            None
        };
        let role = if mounted {
            "cavalry"
        } else if group.role == world::Role::Siege {
            "crew"
        } else {
            "infantry"
        };
        let mut row = record(tag, kind, actor.clone(), reason, u.group, group.owner, role);
        if let Some(m) = mark {
            for key in [
                "world",
                "pose",
                "cycle",
                "speed",
                "heading",
                "supportNormal",
            ] {
                row[key] = m[key].clone()
            }
        }
        let support = if mounted { tag + 10000 } else { tag };
        if mounted {
            let mut mount = record(
                support,
                HORSE,
                format!("mount-{actor}"),
                reason,
                u.group,
                group.owner,
                "mount",
            );
            mount["rider"] = json!(tag);
            row["mount"] = json!(support);
            if let (Some((_, _, a)), Some((_, _, b))) = (lookup.get(&tag), lookup.get(&support)) {
                row["seat"] = seat(cast, a, b)
            }
            roster.push(mount)
        }
        if u.alive()
            && let Some((k, _, skin)) = lookup.get(&support)
        {
            contacts.push(json!({"tag":support,"kind":kind_name(*k),"points":calibrated(cast,*k,skin,terrain)}))
        }
        roster.push(row)
    }
    for (i, g) in state.groups.iter().enumerate() {
        if g.role == world::Role::Siege {
            let tag = 30000 + i as u32;
            let retired = (g.active == 0 && g.abandoned.is_none()).then_some("retired");
            let mut vehicle = record(
                tag,
                ENGINE,
                format!("cart-{}", g.id),
                retired,
                i,
                g.owner,
                "vehicle",
            );
            vehicle["crew"] = json!(g.indices().map(|k| k + 1).collect::<Vec<_>>());
            vehicle["ready"] = json!(g.ready_crew());
            vehicle["abandoned"] = json!(g.abandoned.is_some());
            roster.push(vehicle)
        }
        let tag = 40000 + i as u32;
        let mut banner = record(
            tag,
            GUIDON,
            format!("banner-{}", g.id),
            (g.active == 0).then_some("inactive"),
            i,
            g.owner,
            "banner",
        );
        if let Some((_, _, skin)) = lookup.get(&tag) {
            let basis = skin.current[0];
            banner["world"] = json!(basis.w_axis.truncate().to_array());
            banner["cloth"] = json!({"center":basis.transform_point3(vec3(0.72,3.193,0.)).to_array(),
                "normal":basis.transform_vector3(Vec3::Z).normalize_or(Vec3::Z).to_array(),
                "tint":skin.dye.truncate().to_array(),"emblem":skin.dye.w as u32});
        }
        roster.push(banner)
    }
    if state.units.is_empty()
        && let Some(w) = &state.walker
    {
        roster.push(record(1, BODY, w.id.clone(), None, 0, 0, "walker"))
    }
    let unexpected = lookup
        .keys()
        .filter(|k| !expected.contains(*k))
        .collect::<Vec<_>>();
    json!({"roster":roster,"contacts":contacts,"batches":batches,
        "summary":{"expected":expected.len(),"allocated":lookup.len(),"missing":missing,
            "unexpected":unexpected,"duplicates":duplicates,"frame":r.frames,"tick":game.tick(),
            "phase":"submitted palettes before fragment occlusion","palette":"one current and previous palette per submitted instance",
            "points":"calibrated rig pivots relative to terrain, not triangle minima"}})
}

fn regions(r: &Renderer) -> Value {
    let world = &r.steady.world;
    let mut pages = vec![];
    for c in &world.ranges {
        let [start, count, tag, page] = c.coarse;
        if page == 0 && (tag < 2000 || !world.manifest.labels.contains_key(&tag)) {
            continue;
        }
        let instance = c.fine[2] & art::scene::INSTANCE != 0;
        let resident = world.resident.contains(&page);
        let valid =
            |i: u32, n: u32| n >= 3 && n % 3 == 0 && (i as usize + n as usize) <= world.index_count;
        let mut region = json!({"tag":tag,"page":page,"bounds":c.sphere,"threshold":c.fine[3],
            "instanced":instance,"parentTriangles":c.fallback_indices()/3,"available":valid(start,c.fallback_indices()),
            "distantTriangles":count/3,"supportTriangles":c.support_indices()/3,
            "resident":resident,"permanent":page==0,"childTriangles":c.fine[1]/3,"ready":valid(c.fine[0],c.fine[1])});
        if instance && let Some(p) = world.manifest.prototypes.iter().find(|v| v.id == tag) {
            region["instances"] = json!(p.instances.len());
            region["sample"] = json!(p.instances.first().map(|i| {
                let m = Mat4::from_cols_array(&i.matrix);
                let center = m.transform_point3(Vec3::from_slice(&c.sphere[..3]));
                let radius = c.sphere[3]
                    * m.x_axis
                        .length()
                        .max(m.y_axis.length())
                        .max(m.z_axis.length());
                json!({"tag":i.tag,"bounds":center.extend(radius).to_array()})
            }))
        }
        pages.push(region)
    }
    Value::Array(pages)
}

#[wasm_bindgen]
impl Renderer {
    /// Measurements of the last real-time presentation. Audit must have been
    /// enabled for actor visibility reasons, clip labels and phase.
    #[wasm_bindgen(js_name=diagnosticRoster)]
    pub fn diagnostic_roster(&self, game: &Game) -> JsResult<String> {
        if self.frames == 0
            || self.film.is_some()
            || self.last_tick != game.tick()
            || (!game.run.state.units.is_empty() && self.steady.cast.marks.is_empty())
        {
            return Err(err(
                "draw an audited real-time frame at this tick before requesting the roster",
            ));
        }
        let mut data = inventory(self, game);
        data["regions"] = regions(self);
        Ok(data.to_string())
    }
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
impl Renderer {
    /// Post-composition input, motion field and both TAA surfaces as unpadded
    /// RGBA16F rows. The previous surface is invalid after a reset or cut.
    #[wasm_bindgen(js_name=diagnosticHistory)]
    pub async fn diagnostic_history(&self, game: &Game) -> JsResult<JsValue> {
        if self.frames == 0
            || self.film.is_some()
            || self.last_tick != game.tick()
            || self.frame.settings[2] != 0
        {
            return Err(err(
                "draw a real-time colour frame at this tick before reading temporal history",
            ));
        }
        let [w, h, fw, fh] = self.targets.dimensions();
        if (u64::from(w) * u64::from(h) + u64::from(fw) * u64::from(fh)) * 16 > 128 * 1024 * 1024 {
            return Err(err(
                "reduce viewport to fit the 128 MiB history readback budget",
            ));
        }
        let result = js_sys::Object::new();
        let output = ((self.frames - 1) % 2) as usize;
        for (name, image) in [
            ("input", self.targets.resolved()),
            ("motion", &self.targets.motion),
            ("output", &self.targets.history[output]),
            ("previous", &self.targets.history[1 - output]),
        ] {
            put(&result, name, raster::pixels(self, image, 8).await?)?;
        }
        let report = json!({"frame":self.frames,"tick":self.last_tick,"format":"RGBA16F",
            "internal":[w,h],"display":[fw,fh],"reset":self.frame.settings[1]!=0,"jitter":[self.frame.lens.y,self.frame.lens.z],
            "previousJitter":[self.frame.aux.z,self.frame.aux.w],"matrix":self.frame.clip.to_cols_array(),
            "inverse":self.frame.inv_clip.to_cols_array(),"eye":self.frame.eye.to_array(),"fog":self.frame.grade.x,
            "waterY":self.frame.weather.w,"waterType":self.frame.lake.w});
        js_sys::Reflect::set(
            &result,
            &JsValue::from_str("report"),
            &JsValue::from_str(&report.to_string()),
        )?;
        Ok(result.into())
    }
}
