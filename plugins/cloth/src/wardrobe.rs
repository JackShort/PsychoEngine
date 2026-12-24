//! Cosmetic GPU-draped wardrobe garments (`Wardrobe`, `Garment`, `GarmentSet`,
//! plus `ClothConfig.garments`) with dynamic capacity and `PoseProvider` / `AtmosphereField` coupling.

use crate::air::sample_air;
use crate::indexed::Tracked;
use crate::records::EntityClothRecords;
use crate::rig::BoneHistory;
use crate::schema::{
    ClothConfig, DEFAULT_MAX_GARMENTS, EntityPose, fnv1a_32, pack_vec4, quat_mul, rotate_xyzw,
    vec_limit,
};
use world::budgets::SAFE_MAX_COUNT;
use glam::Vec3;
use std::collections::{BTreeMap, BTreeSet};
use world::plugin::services::{AtmosphereField, PoseProvider};
use world::{Result, Stage};

/// 9 vec4f words per cosmetic garment matching `wardrobe.wgsl` and `garments.wgsl`.
pub type GarmentPacket = [[f32; 4]; 9];

#[allow(clippy::too_many_arguments)]
fn emit_garment(
    history: &mut BTreeMap<usize, Tracked>,
    out: &mut [GarmentPacket],
    tick: u32,
    slot: usize,
    actor_id: &str,
    root: Vec3,
    rotation: [f32; 4],
    size: [f32; 4],
    tint: [f32; 3],
    trim: [f32; 3],
    wind: [f32; 3],
    near: f32,
    far: f32,
    motif: u32,
    damage: u32,
) {
    let [width, height, drop, hem] = size;
    let id_hash = fnv1a_32(actor_id);
    let current = Tracked {
        id: Some(actor_id.to_string()),
        center: root,
        rotation,
    };
    let continuous = history.get(&slot).is_some_and(|prev| {
        prev.id.as_deref() == Some(actor_id) && (root - prev.center).length_squared() < 9.0
    });
    let previous = if continuous {
        history.get(&slot).cloned().unwrap_or_else(|| current.clone())
    } else {
        current.clone()
    };
    history.insert(slot, current.clone());
    out[slot] = [
        pack_vec4(root, tick as f32),
        current.rotation,
        pack_vec4(previous.center, (id_hash & 0xffff) as f32),
        previous.rotation,
        [tint[0], tint[1], tint[2], width],
        [trim[0], trim[1], trim[2], height],
        [wind[0], wind[1], wind[2], drop],
        [near, far, motif as f32, damage as f32],
        [
            hem,
            ((id_hash ^ (slot as u32).wrapping_mul(53)) % 128) as f32 * 0.049087385,
            (id_hash >> 16) as f32,
            f32::from(u8::from(continuous)),
        ],
    ];
}

#[inline]
fn resolve_wind(
    authored: [f32; 3],
    root: Vec3,
    seconds: f32,
    config: &ClothConfig,
    stage: &Stage,
    atmo: Option<&dyn AtmosphereField>,
) -> [f32; 3] {
    let mut w = Vec3::from_array(authored) + Vec3::from_array(config.wind);
    if config.wind_coupling > 0.0 {
        let air = sample_air(root, seconds, stage, atmo);
        if let Some(aw) = air.atmosphere_wind {
            w += aw * config.wind_coupling;
        } else {
            w += air.volume_velocity * config.wind_coupling;
        }
    }
    vec_limit(w, 48.0).to_array()
}

fn anchor_joint(
    joint: [u32; 3],
    actor_id: &str,
    tick: u32,
    pose_provider: Option<&dyn PoseProvider>,
    bone_history: &mut BoneHistory,
) -> Result<Option<Vec3>> {
    if joint == [0, 0, 0] {
        return Ok(None);
    }
    let sample = bone_history.sample_joint(pose_provider, actor_id, joint[2], tick)?;
    if !sample.visible {
        return Ok(None);
    }
    Ok(Some(Vec3::new(
        sample.current[12],
        sample.current[13],
        sample.current[14],
    )))
}

#[allow(clippy::too_many_arguments)]
pub fn update(
    history: &mut BTreeMap<usize, Tracked>,
    records: &BTreeMap<String, EntityClothRecords>,
    config: &ClothConfig,
    tick: u32,
    seconds: f32,
    stage: &Stage,
    atmo: Option<&dyn AtmosphereField>,
    pose_provider: Option<&dyn PoseProvider>,
    pose_of: &impl Fn(&str) -> Option<EntityPose>,
    bone_history: &mut BoneHistory,
) -> Result<Vec<GarmentPacket>> {
    let max_garments = config.max_garments;
    let wardrobes: Vec<(&String, &crate::schema::WardrobeComponent)> = records
        .iter()
        .filter_map(|(id, r)| r.wardrobe.as_ref().map(|w| (id, w)))
        .collect();
    let garments: Vec<(&String, &crate::schema::GarmentComponent)> = records
        .iter()
        .filter_map(|(id, r)| r.garment.as_ref().map(|g| (id, g)))
        .collect();
    let groups: Vec<(&String, &crate::schema::GarmentSetComponent)> = records
        .iter()
        .filter_map(|(id, r)| r.garment_set.as_ref().map(|g| (id, g)))
        .collect();

    let mut out: Vec<GarmentPacket> = Vec::new();

    if !wardrobes.is_empty() {
        if wardrobes.len() > 1 || !garments.is_empty() || !groups.is_empty() {
            return Err("cloth Wardrobe cannot be combined with multiple Wardrobes, Garments, or GarmentSets".into());
        }
        let (_, w) = wardrobes[0];
        let count = w.count as usize;
        let requested_total = count.saturating_add(config.garments.len());
        if requested_total > SAFE_MAX_COUNT {
            return Err(format!(
                "cloth Wardrobe count ({requested_total}) exceeds overflow guard ({SAFE_MAX_COUNT})"
            ));
        }
        let effective_max = if max_garments >= DEFAULT_MAX_GARMENTS {
            requested_total
        } else {
            max_garments
        };
        if w.far <= w.near {
            return Err("cloth Wardrobe requires far > near".into());
        }
        let emit_w = count.min(effective_max);
        let emit_cfg = config.garments.len().min(effective_max.saturating_sub(emit_w));
        out.resize(emit_w + emit_cfg, [[0.0; 4]; 9]);
        for i in 0..emit_w {
            let actor = w
                .actors
                .get(i)
                .and_then(|a| a.as_deref())
                .ok_or("cloth Wardrobe actor missing")?;
            let dims = *w.dimensions.get(i).ok_or("cloth Wardrobe dimensions missing")?;
            let off = *w.offset.get(i).ok_or("cloth Wardrobe offset missing")?;
            let tint = *w.tint.get(i).ok_or("cloth Wardrobe tint missing")?;
            let trim = *w.trim.get(i).ok_or("cloth Wardrobe trim missing")?;
            let motif = *w.motif.get(i).unwrap_or(&0);
            let damage = *w.damage.get(i).unwrap_or(&0);
            let [width, height, drop, hem] = dims;
            if width <= 0.0
                || height <= 0.0
                || hem <= 0.0
                || width.max(height).max(hem) > 10.0
                || drop.abs() > 10.0
                || motif > 3
                || damage > 127
            {
                return Err(format!("cloth Wardrobe item {i} out of range"));
            }
            let pose = pose_of(actor)
                .ok_or_else(|| format!("cloth Wardrobe actor {actor:?} has no pose"))?;
            let root = pose.translation + rotate_xyzw(Vec3::from_array(off), pose.rotation);
            let wind = resolve_wind(w.wind, root, seconds, config, stage, atmo);
            emit_garment(
                history,
                &mut out,
                tick,
                i,
                actor,
                root,
                pose.rotation,
                dims,
                tint,
                trim,
                wind,
                w.near,
                w.far,
                motif,
                damage,
            );
        }
        if emit_cfg > 0 {
            append_config_garments(
                history,
                &mut out[..emit_w + emit_cfg],
                emit_w,
                config,
                tick,
                seconds,
                stage,
                atmo,
                pose_provider,
                pose_of,
                bone_history,
            )?;
        }
        history.retain(|&slot, _| slot < out.len());
        return Ok(out);
    }

    // Mix of GarmentSets + individual Garments + ClothConfig.garments
    let group_total: usize = groups.iter().map(|(_, g)| g.count as usize).sum();
    let entity_total = group_total + garments.len();
    let total = entity_total.saturating_add(config.garments.len());
    if total > SAFE_MAX_COUNT {
        return Err(format!(
            "cloth garments total ({total}) exceeds overflow guard ({SAFE_MAX_COUNT})"
        ));
    }
    let effective_max = if max_garments >= DEFAULT_MAX_GARMENTS {
        total
    } else {
        max_garments
    };
    if total == 0 || effective_max == 0 {
        history.clear();
        return Ok(out);
    }

    out.resize(total, [[0.0; 4]; 9]);
    let mut assigned = vec![false; total];
    let mut seen_actors: BTreeSet<String> = BTreeSet::new();

    for (_, gs) in &groups {
        gs.validate()?;
        let n = gs.count as usize;
        for k in 0..n {
            let actor = gs
                .actors
                .get(k)
                .and_then(|a| a.as_deref())
                .ok_or("cloth GarmentSet actor missing")?;
            let slot = *gs.slots.get(k).ok_or("cloth GarmentSet slot missing")? as usize;
            if slot >= entity_total || assigned[slot] {
                return Err(format!("cloth GarmentSet invalid or duplicate slot {slot}"));
            }
            if !seen_actors.insert(actor.to_string()) {
                return Err(format!("cloth duplicate garment actor {actor:?}"));
            }
            assigned[slot] = true;
            let tint = *gs.tint.get(k).ok_or("cloth GarmentSet tint missing")?;
            let motif = *gs.motif.get(k).unwrap_or(&0);
            let damage = *gs.damage.get(k).unwrap_or(&0);
            if motif > 3 || damage > 127 || tint.iter().any(|&v| !(0.0..=4.0).contains(&v)) {
                return Err("cloth GarmentSet item out of range".into());
            }
            let pose = pose_of(actor)
                .ok_or_else(|| format!("cloth GarmentSet actor {actor:?} has no pose"))?;
            let body = if gs.joint != [0, 0, 0] {
                match anchor_joint(gs.joint, actor, tick, pose_provider, bone_history)? {
                    Some(pt) => pt,
                    None => {
                        history.remove(&slot);
                        out[slot] = [[0.0; 4]; 9];
                        continue;
                    }
                }
            } else {
                pose.translation
            };
            let root = body + rotate_xyzw(Vec3::from_array(gs.offset), pose.rotation);
            let rot = quat_mul(pose.rotation, gs.orientation);
            let wind = resolve_wind(gs.wind, root, seconds, config, stage, atmo);
            emit_garment(
                history,
                &mut out,
                tick,
                slot,
                actor,
                root,
                rot,
                gs.dimensions,
                tint,
                gs.trim,
                wind,
                gs.distance[0],
                gs.distance[1],
                motif,
                damage,
            );
        }
    }

    let mut next_slot = 0usize;
    for (id, g) in &garments {
        g.validate()?;
        while next_slot < entity_total && assigned[next_slot] {
            next_slot += 1;
        }
        if next_slot >= entity_total {
            return Err("cloth Garment slot allocation overflow".into());
        }
        if !seen_actors.insert((*id).clone()) {
            return Err(format!("cloth duplicate garment actor {id:?}"));
        }
        let slot = next_slot;
        assigned[slot] = true;
        next_slot += 1;

        let pose = pose_of(id).ok_or_else(|| format!("cloth Garment entity {id:?} has no pose"))?;
        let body = if g.joint != [0, 0, 0] {
            match anchor_joint(g.joint, id, tick, pose_provider, bone_history)? {
                Some(pt) => pt,
                None => {
                    history.remove(&slot);
                    out[slot] = [[0.0; 4]; 9];
                    continue;
                }
            }
        } else {
            pose.translation
        };
        let root = body + rotate_xyzw(Vec3::from_array(g.offset), pose.rotation);
        let rot = quat_mul(pose.rotation, g.orientation);
        let wind = resolve_wind(g.wind, root, seconds, config, stage, atmo);
        emit_garment(
            history,
            &mut out,
            tick,
            slot,
            id,
            root,
            rot,
            g.dimensions,
            g.tint,
            g.trim,
            wind,
            g.distance[0],
            g.distance[1],
            g.motif,
            g.damage,
        );
    }

    append_config_garments(
        history,
        &mut out,
        entity_total,
        config,
        tick,
        seconds,
        stage,
        atmo,
        pose_provider,
        pose_of,
        bone_history,
    )?;

    if out.len() > effective_max {
        out.truncate(effective_max);
    }
    history.retain(|&slot, _| slot < out.len());
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn append_config_garments(
    history: &mut BTreeMap<usize, Tracked>,
    out: &mut [GarmentPacket],
    start_slot: usize,
    config: &ClothConfig,
    tick: u32,
    seconds: f32,
    stage: &Stage,
    atmo: Option<&dyn AtmosphereField>,
    pose_provider: Option<&dyn PoseProvider>,
    pose_of: &impl Fn(&str) -> Option<EntityPose>,
    bone_history: &mut BoneHistory,
) -> Result<()> {
    for (idx, preset) in config.garments.iter().enumerate() {
        let slot = start_slot + idx;
        if slot >= out.len() {
            break;
        }
        let g = &preset.garment;
        let actor_key = preset.actor.as_deref().unwrap_or(preset.id.as_str());
        let pose = preset
            .actor
            .as_deref()
            .and_then(pose_of)
            .unwrap_or(EntityPose {
                translation: Vec3::from_array(preset.position),
                rotation: preset.rotation,
            });
        let body = if g.joint != [0, 0, 0] {
            match anchor_joint(g.joint, actor_key, tick, pose_provider, bone_history)? {
                Some(pt) => pt,
                None => {
                    history.remove(&slot);
                    out[slot] = [[0.0; 4]; 9];
                    continue;
                }
            }
        } else {
            pose.translation
        };
        let root = body + rotate_xyzw(Vec3::from_array(g.offset), pose.rotation);
        let rot = quat_mul(pose.rotation, g.orientation);
        let wind = resolve_wind(g.wind, root, seconds, config, stage, atmo);
        emit_garment(
            history,
            out,
            tick,
            slot,
            actor_key,
            root,
            rot,
            g.dimensions,
            g.tint,
            g.trim,
            wind,
            g.distance[0],
            g.distance[1],
            g.motif,
            g.damage,
        );
    }
    Ok(())
}
