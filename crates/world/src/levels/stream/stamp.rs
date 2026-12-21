//! Deterministic per-cell placement of a prefab. A stamp is part of the
//! source catalog. Its entities exist only while their cell is projected,
//! so a world of many thousands of cells stays small in `world.json` and
//! needs no per-entity scene rows. Every value comes from the integer cell
//! address, the stamp seed and the instance index.
use super::*;
use crate::{Entity, mix};

fn one() -> f32 {
    1.
}
fn unit_scale() -> [f32; 2] {
    [1., 1.]
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Stamp {
    /// Prefix of every generated entity ID, `id.cX_Y_Z.k`.
    pub id: String,
    /// Key in scene.prefabs.
    pub prefab: String,
    /// Restrict to these cells. Defaults to every cell of the catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cells: Option<Extent>,
    /// Instances per stamped cell, 1–64.
    pub count: u32,
    /// Probability that a cell receives this stamp at all.
    #[serde(default = "one")]
    pub chance: f32,
    #[serde(default)]
    pub seed: u32,
    /// Distance kept from the cell edge, in metres.
    #[serde(default)]
    pub margin: f32,
    /// Minimum horizontal distance between instances of this stamp.
    #[serde(default)]
    pub spacing: f32,
    /// Uniform scale range.
    #[serde(default = "unit_scale")]
    pub scale: [f32; 2],
    /// Random rotation about Y.
    #[serde(default)]
    pub yaw: bool,
    /// Height above the ground.
    #[serde(default)]
    pub lift: f32,
    /// Keep the cell holding the opening level free of this stamp.
    #[serde(default)]
    pub skip_initial: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}
fn key(c: Cell) -> u32 {
    mix(c[0] as u32 ^ mix(c[1] as u32 ^ mix(c[2] as u32).rotate_left(11)).rotate_left(7))
}
fn unit(h: u32) -> f32 {
    (h >> 8) as f32 / 16_777_216.
}
impl Stamp {
    pub(super) fn validate(&self, p: &Project, g: &Grid) -> Result<()> {
        let size = g.size as f32;
        let ok = valid_id(&self.id)
            && self.id.len() <= 24
            && !self.id.contains('.')
            && (1..=64).contains(&self.count)
            && (0.0..=1.).contains(&self.chance)
            && (0.0..size * 0.5).contains(&self.margin)
            && (0.0..=size).contains(&self.spacing)
            && (0.01..=100.).contains(&self.scale[0])
            && (self.scale[0]..=100.).contains(&self.scale[1])
            && self.lift.abs() <= 100.
            && self.tags.len() <= 16
            && self.tags.iter().all(|t| label(t));
        if !ok {
            return Err(format!(
                "stamp {}: use an ID of up to 24 characters without dots, count 1–64, chance 0–1, margin below half a cell, spacing up to a cell, scale 0.01–100 and lift ±100 m",
                self.id
            ));
        }
        let prefab = p
            .scene
            .prefabs
            .get(&self.prefab)
            .ok_or_else(|| format!("stamp {}: unknown prefab {}", self.id, self.prefab))?;
        let sdk = p.game.play.as_ref().and_then(|play| play.sdk.as_ref());
        let check_node = |c: &crate::Components| -> Result<()> {
            if !c.extensions.is_empty() || c.camera.is_some() || c.player.is_some() || c.formation.is_some() {
                return Err(format!("stamp {}: a stamped prefab cannot hold extensions, a camera, a player or a formation", self.id));
            }
            if let (Some(sdk), Some(d)) = (sdk, &c.driver) {
                if d.pool.is_some() {
                    return Err(format!("stamp {}: stamped prefabs cannot belong to a spawn pool", self.id));
                }
                if d.bindings.len() > 16 || d.components.len() > 64 {
                    return Err(format!("stamp {}: binding or component budget exceeded", self.id));
                }
                for (id, b) in &d.bindings {
                    let m = sdk.behaviors.get(&b.module).ok_or_else(|| format!("stamp {}/{id}: unknown behavior {}", self.id, b.module))?;
                    m.params.value(&format!("stamp.{}.{id}.params", self.id), &b.params)?;
                    m.state.value(&format!("stamp.{}.{id}.state", self.id), &b.state)?;
                    if !b.controls.is_empty() {
                        return Err(format!("stamp {}/{id}: stamped prefab bindings cannot declare external controls", self.id));
                    }
                }
                for (k, v) in &d.components {
                    sdk.components
                        .get(k)
                        .ok_or_else(|| format!("stamp {}: missing component schema {k}", self.id))?
                        .value(&format!("stamp.{}.{k}", self.id), v)?;
                }
            }
            Ok(())
        };
        if p.scene.is_tree_prefab(&self.prefab) {
            let expanded = p.scene.expand_prefab(&self.prefab)?;
            if expanded.len() > 1 && self.scale != [1., 1.] {
                return Err(format!("stamp {}: nested prefab trees require unit scale [1,1]", self.id));
            }
            for node in &expanded {
                check_node(&node.components)?;
            }
        } else {
            check_node(prefab)?;
        }
        Ok(())
    }
    /// The generated roots of one cell, in cell-local metres. Translation Y
    /// is measured from the ground, like any other root.
    pub(super) fn entities(&self, p: &Project, cell: Cell, size: u32, out: &mut Vec<Entity>) {
        if self.cells.as_ref().is_some_and(|e| !e.contains(cell)) {
            return;
        }
        let Some(prefab) = p.scene.prefabs.get(&self.prefab) else {
            return;
        };
        let salt = self.id.bytes().fold(0x811c_9dc5u32, |a, b| (a ^ u32::from(b)).wrapping_mul(0x0100_0193));
        let mut h = mix(key(cell) ^ mix(self.seed) ^ salt);
        let mut next = || {
            h = mix(h.wrapping_add(0x9e37_79b9));
            unit(h)
        };
        if self.chance < 1. && next() >= self.chance {
            return;
        }
        let half = size as f32 * 0.5 - self.margin;
        let cell_name = name(cell);
        let mut placed: Vec<[f32; 2]> = vec![];
        for k in 0..self.count {
            let mut spot = None;
            for _ in 0..6 {
                let x = (next() * 2. - 1.) * half;
                let z = (next() * 2. - 1.) * half;
                let clear = placed
                    .iter()
                    .all(|q| (q[0] - x).powi(2) + (q[1] - z).powi(2) >= self.spacing * self.spacing);
                if clear {
                    spot = Some([x, z]);
                    break;
                }
            }
            let yaw = if self.yaw { next() * std::f32::consts::TAU } else { 0. };
            let s = self.scale[0] + (self.scale[1] - self.scale[0]) * next();
            let Some([x, z]) = spot else { continue };
            placed.push([x, z]);
            let root_id = format!("{}.{cell_name}.{k}", self.id);
            let rot = { let h = glam::Vec2::from_angle(yaw * 0.5); [0., h.y, 0., h.x] };
            if p.scene.is_tree_prefab(&self.prefab)
                && let Ok(expanded) = p.scene.expand_prefab(&self.prefab)
            {
                let mut ids = Map::new();
                for node in &expanded {
                    let eid = if node.path.is_empty() {
                        root_id.clone()
                    } else {
                        let cand = format!("{root_id}--{}", node.path.replace('/', "--"));
                        if cand.len() <= 96 && valid_id(&cand) {
                            cand
                        } else {
                            format!("{root_id}--n_{}", &crate::fingerprint(&(&root_id, &node.path))[..16])
                        }
                    };
                    let mut components = node.components.clone();
                    let parent = if node.path.is_empty() {
                        let base = components.transform.clone();
                        components.transform = crate::Transform {
                            translation: [x, self.lift + base.translation[1], z],
                            rotation: rot,
                            scale: base.scale.map(|v| v * s),
                        };
                        None
                    } else {
                        node.parent.as_deref().and_then(|pp| ids.get(pp)).cloned()
                    };
                    let mut tags = node.tags.clone();
                    if node.path.is_empty() {
                        for t in &self.tags {
                            if !tags.contains(t) { tags.push(t.clone()); }
                        }
                    }
                    ids.insert(node.path.clone(), eid.clone());
                    out.push(Entity {
                        id: eid,
                        name: node.name.clone(),
                        parent,
                        tags,
                        components,
                    });
                }
            } else {
                let mut components = prefab.clone();
                let base = components.transform.clone();
                components.transform = crate::Transform {
                    translation: [x, self.lift + base.translation[1], z],
                    // glam's scalar path is identical natively and under Wasm.
                    rotation: rot,
                    scale: base.scale.map(|v| v * s),
                };
                out.push(Entity {
                    id: root_id,
                    name: self.prefab.clone(),
                    parent: None,
                    tags: self.tags.clone(),
                    components,
                });
            }
        }
    }
}
/// Cell of a stamped entity ID (root or `--child` descendant).
pub fn home(id: &str) -> Option<Cell> {
    let base = id.split("--").next()?;
    let mut parts = base.split('.');
    let (_, cell, k) = (parts.next()?, parts.next()?, parts.next()?);
    (parts.next().is_none() && k.parse::<u32>().is_ok()).then_some(())?;
    parse(cell)
}
