//! ACT1 activation and deterministic source registration. An imported actor
//! keeps the same digest and rig slots across every presented mesh tier.
use super::*;
use crate::visual::{
    ensemble,
    evaluator::{Local, Node, Rig},
};
#[cfg(any(feature = "compiler", test))]
use base64::engine::general_purpose::STANDARD;

fn rig_id(info: &ensemble::Info, bytes: &[u8]) -> Result<String> {
    Ok(crate::fingerprint(&(
        "actor-v1",
        info,
        info.parents()?,
        crate::digest(bytes),
    )))
}

#[cfg(any(feature = "compiler", test))]
pub fn encode(source: &crate::Asset, animation: &ensemble::Animation) -> Result<Value> {
    asset::words(&source.digest)?;
    let data = &animation.info;
    data.parents()?;
    if source.format != "actor" || source.settings["actor"] != data.kind {
        return Err("actor profile kind does not match ACT1 data".into());
    }
    let rig = serde_json::to_vec(data).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    for clip in &animation.clips {
        bytes.extend_from_slice(bytemuck::cast_slice(clip));
    }
    if rig.len() > asset::MAX_RIG_BYTES || bytes.len() > asset::MAX_KEYS_BYTES {
        return Err("ACT1 motion data exceeds animation binding limits".into());
    }
    Ok(
        json!({"version":1,"format":"actor","sourceDigest":source.digest,"meshId":source.digest,
        "rigId":rig_id(data,&bytes)?,"rig":STANDARD.encode(rig),"keys":STANDARD.encode(bytes)}),
    )
}

#[cfg(any(feature = "compiler", test))]
pub fn inspect(binding: &Value) -> Result<Vec<Value>> {
    let info = read_info(binding, &mut 0)?;
    let parents = info.parents()?;
    Ok(info
        .names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            json!({"poseKey":i,"node":i,"name":name,"parent":(i!=0).then_some(parents[i]),
            "rest":info.rest[i],"palette":16+i,"joint":true,"socket":false})
        })
        .collect())
}

fn read_info(v: &Value, total: &mut usize) -> Result<ensemble::Info> {
    let raw = asset::blob(v, "rig", asset::MAX_RIG_BYTES, total)?;
    let info: ensemble::Info =
        crate::parse_json_slice(&raw).map_err(|e| format!("invalid ACT1 profile: {e}"))?;
    info.parents()?;
    if info.rest.len() != info.names.len()
        || info.clips.len() > 32
        || info.rest.iter().flatten().any(|x| !x.is_finite())
        || info.names.iter().any(|s| s.len() > 256)
        || info
            .clips
            .iter()
            .any(|v| !(1..=1024).contains(&v.samples) || !(0.01..=120.).contains(&v.length))
    {
        return Err("invalid ACT1 node or clip counts".into());
    }
    Ok(info)
}

pub(super) fn load(source: &crate::Asset, total: &mut usize) -> Result<asset::Data> {
    let v = &source.settings[asset::FIELD];
    let info = read_info(v, total)?;
    let parents = info.parents()?;
    let n = info.names.len();
    let keys = asset::blob(v, "keys", asset::MAX_KEYS_BYTES, total)?;
    if v["meshId"] != source.digest
        || v["format"] != "actor"
        || source.settings["actor"] != info.kind
        || v["rigId"] != rig_id(&info, &keys)?
    {
        return Err("stale ACT1 mesh or rig pin".into());
    }
    let mut bytes = keys.as_slice();
    let mut clips = vec![];
    for clip in &info.clips {
        let (slice, end) = bytes
            .split_at_checked(clip.samples * n * size_of::<ensemble::Key>())
            .ok_or("short ACT1 keys")?;
        let values = slice
            .chunks_exact(size_of::<ensemble::Key>())
            .map(bytemuck::pod_read_unaligned)
            .collect::<Vec<ensemble::Key>>();
        if values.iter().any(|k| {
            !glam::Quat::from_array(k.rotation).is_normalized()
                || k.translation.iter().any(|x| !x.is_finite())
        }) {
            return Err("nonfinite ACT1 key or invalid quaternion".into());
        }
        clips.push(values);
        bytes = end;
    }
    if !bytes.is_empty() {
        return Err("trailing ACT1 animation bytes".into());
    }
    let nodes = info
        .names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let parent = (i != 0).then_some(parents[i]);
            let origin = parent.map_or([0.; 3], |j| info.rest[j]);
            let translation = std::array::from_fn(|axis| info.rest[i][axis] - origin[axis]);
            Node {
                name: name.clone(),
                parent,
                rest: Local {
                    translation,
                    ..Default::default()
                },
                matrix: None,
            }
        })
        .collect();
    let rig = Rig {
        nodes,
        ..Default::default()
    };
    rig.validate(&[])?;
    Ok(asset::Data {
        rig,
        keys: vec![],
        correction: None,
        mesh: asset::words(&source.digest)?,
        actor: Some(ensemble::Animation { info, clips }),
        flags: vec![wire::BONE_JOINT; n],
        cost: n * 8,
    })
}

impl Builder<'_> {
    pub(super) fn register_ensemble(&mut self) -> Result<()> {
        let placements = ensemble::placements(self.project)?;
        let slots = placements.iter().map(|p| p.slot + 1).max().unwrap_or(0);
        for placement in &placements {
            if placement.asset.is_empty() {
                continue;
            }
            let (asset_id, _) = self
                .project
                .assets
                .get_key_value(&placement.asset)
                .ok_or("missing actor asset")?;
            let asset = self.load(asset_id)?;
            let actor = self
                .catalog
                .actors
                .entry(key(&placement.entity))
                .or_insert_with(|| Actor {
                    direct: false,
                    parts: Map::new(),
                    anchor: placement::Anchor {
                        controller: None,
                        visible: true,
                        relative: Mat4::IDENTITY,
                        fallback: Mat4::IDENTITY,
                    },
                });
            if actor
                .parts
                .insert(
                    key(ensemble::PART),
                    Some(Part {
                        asset,
                        slot: Some(placement.slot),
                        local: Mat4::IDENTITY,
                        clip: None,
                        speed: 1.,
                        looping: true,
                        primary: true,
                        visible: true,
                    }),
                )
                .is_some()
            {
                return Err(format!(
                    "animation entity collision at {}",
                    placement.entity
                ));
            }
            if self.catalog.models[&asset].is_some() {
                if self.catalog.slots.is_empty() {
                    self.catalog.palettes.resize_with(slots, Default::default);
                    self.catalog.slots.resize(slots, Default::default())
                }
                self.catalog.slots[placement.slot].bind(placement);
            }
        }
        Ok(())
    }
}
impl Catalog {
    fn profile(&self, target: ensemble::Binding) -> Option<&ensemble::Animation> {
        self.models.get(&target.asset)?.as_ref()?.actor.as_ref()
    }
    pub(crate) fn supports(
        &self,
        terrain: &crate::Terrain,
        stamp: Option<&Arc<()>>,
        index: usize,
        drive: ensemble::Drive,
    ) -> Result<Option<[[f32; 3]; 4]>> {
        // Riders are seated. Their support history belongs to the paired rig.
        let target = if drive.ride {
            drive.slot.horse
        } else {
            drive.slot.human
        };
        target
            .and_then(|t| self.profile(t))
            .map(|rig| {
                // A reader in the prior tick has already solved this palette.
                // Otherwise only the four supports enter the next checkpoint.
                let palette = &self.palettes[index][usize::from(drive.ride)];
                if let Some(skin) = palette.previous(stamp) {
                    return drive.contacts(rig, &skin);
                }
                drive.advance_contacts(terrain, rig)
            })
            .transpose()
    }
    fn paired<'a>(
        &'a self,
        drive: &ensemble::Drive,
        frame: Option<&'a joints::Frame>,
    ) -> (Option<&'a ensemble::Animation>, Blend<'a>) {
        let Some(target) = drive.slot.horse else {
            return Default::default();
        };
        let edits =
            frame.and_then(|f| joints::layers(f, target.entity, key(ensemble::PART), target.asset));
        // An unedited saddle uses the procedural root. No extra rig solve is
        // needed unless a partner writes controls in the same fixed phase.
        if edits.is_none() {
            return Default::default();
        }
        (self.profile(target), Blend::exact(edits, false))
    }
}

pub(super) fn sample(
    view: guest::View<'_>,
    previous: bool,
    part: &Part,
    rig: &ensemble::Animation,
    layer: Blend<'_>,
    frame: Option<&joints::Frame>,
) -> Result<Sample> {
    let index = part.slot.ok_or("missing fixed placement")?;
    let drive = view
        .ensemble
        .at(index, if previous { 0. } else { 1. })
        .ok_or("missing actor motion sample")?;
    let terrain = &view.stage.terrain;
    let catalog = super::ensemble(view.stage).ok_or("missing actor set")?;
    let horse = rig.info.kind == "horse";
    let (profile, controls) = if !horse && drive.ride {
        catalog.paired(&drive, frame)
    } else {
        Default::default()
    };
    let skin = if layer.base || layer.writes(false) || controls.active() {
        let pose = if horse {
            drive.mount(terrain, Some(rig), layer)
        } else {
            let mount = drive.ride.then(|| drive.mount(terrain, profile, controls));
            drive.person(terrain, Some(rig), layer, mount.as_ref())
        };
        Arc::new(pose)
    } else {
        let mut core = catalog.core(view.ensemble.stamp(previous), index, terrain, drive, rig);
        if layer.writes(true) {
            drive.late(rig, Arc::make_mut(&mut core), layer)
        }
        core
    };
    Ok(Sample {
        nodes: Vec::new(),
        locals: Vec::new(),
        actor: Some(Palette { drive, skin }),
        visible: drive.visible,
    })
}

use ensemble::solver::Pose as Skin;
use std::sync::Mutex;
type Entry = (Arc<()>, Arc<Skin>);

/// Per-placement, two-entry cache. Snapshots hold only a stamp, never a
/// palette. Rewinding, a second run or a cache miss changes no controls.
#[derive(Default)]
pub(super) struct Memo(Mutex<[Option<Entry>; 2]>);
impl Memo {
    fn promote(entries: &mut [Option<Entry>; 2], stamp: &Arc<()>) -> Option<Arc<Skin>> {
        let i = entries
            .iter()
            .position(|e| e.as_ref().is_some_and(|v| Arc::ptr_eq(&v.0, stamp)))?;
        // Readers may ask for the current palette before the previous one.
        // Contact capture must keep the previous tick alive through that miss.
        entries.swap(0, i);
        Some(entries[0].as_ref().unwrap().1.clone())
    }
    fn previous(&self, stamp: Option<&Arc<()>>) -> Option<Arc<Skin>> {
        let stamp = stamp?;
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Self::promote(&mut entries, stamp)
    }
    fn core(&self, stamp: Option<&Arc<()>>, solve: impl FnOnce() -> Skin) -> Arc<Skin> {
        let Some(stamp) = stamp else {
            return Arc::new(solve());
        };
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = Self::promote(&mut entries, stamp) {
            return hit;
        }
        let pose = Arc::new(solve());
        entries[1] = entries[0].take();
        entries[0] = Some((stamp.clone(), pose.clone()));
        pose
    }
}
pub(super) struct Palette {
    drive: ensemble::Drive,
    skin: Arc<Skin>,
}
impl Palette {
    pub(super) fn record(&self, rig: &ensemble::Animation, index: usize) -> Result<(Mat4, Local)> {
        self.drive.record(rig, &self.skin, index)
    }
}
impl Catalog {
    fn core(
        &self,
        stamp: Option<&Arc<()>>,
        index: usize,
        terrain: &crate::Terrain,
        drive: ensemble::Drive,
        rig: &ensemble::Animation,
    ) -> Arc<Skin> {
        let horse = rig.info.kind == "horse";
        self.palettes[index][usize::from(horse)].core(stamp, || {
            if horse {
                return drive.mount(terrain, Some(rig), Blend::default());
            }
            let mount = drive
                .ride
                .then(|| drive.mount(terrain, None, Blend::default()));
            drive.person(terrain, Some(rig), Blend::default(), mount.as_ref())
        })
    }
}

#[test]
fn same_tick_forks_and_eviction_cannot_reuse_another_pose() {
    let memo = Memo::default();
    let a = Arc::new(());
    let b = Arc::new(());
    let c = Arc::new(());
    let tagged = |x: f32| [Mat4::from_translation(glam::vec3(x, 0., 0.)); ensemble::JOINTS];
    let one = memo.core(Some(&a), || tagged(1.));
    let two = memo.core(Some(&b), || tagged(2.));
    assert_ne!(one, two);
    assert!(memo.previous(None).is_none());
    assert!(memo.previous(Some(&c)).is_none());
    let same = memo.previous(Some(&a)).unwrap();
    assert!(Arc::ptr_eq(&one, &same));
    let three = memo.core(Some(&c), || tagged(3.));
    assert_eq!(3., three[0].w_axis.x);
    let prev = memo.core(Some(&a), || {
        unreachable!("support hit must promote prior tick")
    });
    assert!(Arc::ptr_eq(&prev, &one));
    let recomputed = memo.core(Some(&b), || tagged(2.));
    assert_eq!(two, recomputed);
    assert!(!Arc::ptr_eq(&two, &recomputed));
    // A deserialized snapshot has no local stamp. It always recomputes.
    assert_eq!(4., memo.core(None, || tagged(4.))[0].w_axis.x);
    assert_eq!(5., memo.core(None, || tagged(5.))[0].w_axis.x);
}
