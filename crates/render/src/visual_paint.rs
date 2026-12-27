//! How a piece looks wherever it stands: its colours, maps and flags, put
//! together from its material, its part, its actor and what a script lays over
//! them. An actor that moves looks the same from frame to frame, so its pieces
//! keep their paint. Pieces at rest keep even more, see `rest`.
//!
//! A kept paint is made again when
//! - the `Dress` of its actor changes,
//! - its part changes to another level of detail,
//! - the program or a parameter of its material has changed,
//! - `Planner::forget` runs: materials were read again or a mesh has loaded.
use super::*;
use crate::materials::custom::{CustomMaterials, Parameters, FALLBACK_ZERO_SLOT, UNBOUND_SURFACE_SLOT};
use world::materials::BlendMode;
use world::shading::{CoatSlab, Family, SheenSlab};

/// All of an actor's state that the paint of its pieces goes by.
pub(super) struct Dress {
    values: Values,
    materials: world::visual::MaterialOverrides,
}
#[derive(Clone, Copy, PartialEq)]
struct Values {
    tint: [f32; 3],
    emission: f32,
    opacity: f32,
    roughness: Option<f32>,
    metallic: Option<f32>,
    wetness: Option<f32>,
    wetness_direct: Option<bool>,
    layer_blend: Option<f32>,
    layer_blend_offset: Option<f32>,
}
impl Values {
    fn of(state: &world::Presentation) -> Self {
        Self {
            tint: state.tint,
            emission: state.emission,
            opacity: state.opacity,
            roughness: state.roughness,
            metallic: state.metallic,
            wetness: state.wetness,
            wetness_direct: state.wetness_direct,
            layer_blend: state.layer_blend,
            layer_blend_offset: state.layer_blend_offset,
        }
    }
}
impl Dress {
    pub fn matches(&self, state: &world::Presentation) -> bool {
        self.values == Values::of(state) && self.materials == state.materials
    }
    /// A lone override bound to this piece and confined to shader parameters
    /// changes only the custom row. Be exhaustive so a new built-in field
    /// cannot silently stop invalidating the paint.
    pub fn parameters<'a>(&self, state: &'a world::Presentation, name: Option<&str>) -> Option<&'a world::MaterialOverride> {
        if self.values != Values::of(state) || self.materials.len() != 1 || state.materials.len() != 1 {
            return None;
        }
        let (key, over) = state.materials.first_key_value()?;
        if !matches!(key.as_str(), "*" | "0") && name != Some(key.as_str()) {
            return None;
        }
        let only = |o: &world::MaterialOverride| matches!(o, world::MaterialOverride {
            tint: None, emission: None, emission_color: None, opacity: None, roughness: None, metallic: None,
            wetness: None, wetness_direct: None, layer_blend: None, layer_blend_offset: None, uv_offset: None,
            uv_scale: None, render_target: None, coat_weight: None, coat_roughness: None,
            sheen_weight: None, sheen_roughness: None, params: _,
        });
        (only(over) && only(self.materials.get(key)?)).then_some(over)
    }
    /// Note what the actor wears now. Keep the shared material allocation
    /// when only a tint, fade or other scalar changes.
    pub fn worn(kept: &mut Option<Self>, state: &world::Presentation) -> bool {
        let values = Values::of(state);
        if let Some(previous) = kept {
            let same = previous.values == values && previous.materials == state.materials;
            if !same {
                previous.values = values;
                if !previous.materials.shares(&state.materials) {
                    previous.materials = state.materials.clone();
                }
            }
            return same;
        }
        *kept = Some(Self { values, materials: state.materials.clone() });
        false
    }
}
/// The tables of a level that a material looks things up in.
#[derive(Clone, Copy)]
pub(super) struct Tables<'a> {
    pub surfaces: &'a BTreeMap<String, u32>,
    pub screens: &'a BTreeMap<String, u32>,
    pub coverage: &'a [f32],
    pub leaves: &'a [bool],
    pub relief: &'a [Option<u32>],
    pub second: &'a [Option<u32>],
    pub lightmapped: &'a [bool],
}
#[derive(Clone, Copy)]
pub(super) struct Paint {
    /// Nothing of it can be seen at all.
    pub unseen: bool,
    pub color: Vec3,
    pub opacity: f32,
    pub glow: Vec3,
    pub cutoff: f32,
    pub roughness: f32,
    pub metallic: f32,
    pub wetness: f32,
    pub repeat: f32,
    pub uv: Vec4,
    pub flags: u32,
    pub blend: bool,
    pub texture: Option<u32>,
    /// Lit by the picture of a camera in the game.
    pub screen: bool,
    pub emissive: Option<u32>,
    pub glow_map: u32,
    pub relief: Option<u32>,
    pub second: Option<u32>,
    /// Its row in the table of custom materials, and of what is in there.
    pub custom: [u32; 4],
    pub params: u64,
    /// Its material moves its vertices, or cuts holes with a mask.
    pub bulges: bool,
    pub custom_masked: bool,
    pub masked_blend: bool,
    pub family: Family,
    pub weight: f32,
    pub lobe: f32,
    /// The shading as the shaders read it, with the wind.
    pub bits: u32,
    pub wind: bool,
    pub slab: Option<[u32; 4]>,
    pub program: Program,
    pub deferred: bool,
    pub transmission: f32,
    pub shadowless: bool,
    /// How much of a shadow it casts.
    pub shade: f32,
    /// In the bounce light: how much of it is there, what it gives off and the
    /// colour of that or of what it reflects.
    pub coverage: f32,
    pub power: f32,
    pub albedo: Vec3,
    pub sheer: bool,
    /// Its thin leaves let light through.
    pub leafy: bool,
}
impl Paint {
    /// `tint` is that of the part and the actor.
    pub fn of(part: &Part, i: usize, piece: &art::visual::Piece, volume: &Volume, state: &world::Presentation, tint: Vec3, tables: Tables, custom: Option<&mut CustomMaterials>) -> Self {
        let from = if !part.imported {
            &part.finish
        } else if part.high {
            // Read together with the range that is drawn.
            piece.material_at(part.step.into())
        } else {
            piece.coarse_material()
        };
        let (mut texture, mut average, mut cutoff, mut blend) = (from.texture, from.average, from.cutoff, from.blend);
        let (mut own_color, mut roughness, mut metallic, mut wetness) = (from.color, from.roughness, from.metallic, from.wetness);
        if let Some(layer) = part.override_layer {
            (texture, average, cutoff) = (Some(layer), part.finish.average, part.finish.cutoff);
            (roughness, metallic) = (1., 1.);
        }
        let mut mat_color = Vec3::ONE;
        let mut mat_opacity = 1.0_f32;
        let (mut mat_emission, mut mat_repeat, mut mat_shading) = (None, None, None);
        let mut custom_masked = false;
        let mat = part.piece_materials.get(i).and_then(Option::as_ref);
        if let Some(pm) = mat {
            if let Some((slot, avg, surf_cutoff)) = pm.surface_layer {
                (texture, average) = (Some(slot), avg);
                (roughness, metallic) = (1., 1.);
                if surf_cutoff > 0. {
                    cutoff = surf_cutoff;
                }
            } else if pm.from_slot_map && part.override_layer.is_some() {
                (texture, cutoff) = (None, 0.);
            }
            if let Some(c) = pm.color {
                if part.imported {
                    own_color[..3].copy_from_slice(&c);
                } else {
                    mat_color = Vec3::from_array(c);
                }
            }
            if let Some(r) = pm.roughness && (part.imported || !part.explicit_roughness) {
                roughness = r.clamp(0., 1.);
            }
            if let Some(m) = pm.metallic && (part.imported || !part.explicit_metallic) {
                metallic = m.clamp(0., 1.);
            }
            if let Some(w) = pm.wetness && part.wetness.is_none() {
                wetness = w.clamp(0., 1.);
            }
            if let Some(o) = pm.opacity {
                mat_opacity = o.clamp(0., 1.);
            }
            mat_emission = pm.emission.filter(|_| !part.explicit_emission);
            mat_repeat = pm.repeat.filter(|_| !part.explicit_repeat);
            mat_shading = pm.shading;
            match pm.blend {
                None => {}
                Some(BlendMode::Opaque) => blend = false,
                Some(BlendMode::Masked) => {
                    (blend, cutoff) = (false, pm.cutoff.max(0.001));
                    custom_masked = true;
                }
                Some(BlendMode::Translucent) => (blend, cutoff) = (true, 0.),
            }
        }
        if let Some(w) = part.wetness {
            wetness = w;
        }
        let over = resolve_material_override(&state.materials, i, piece.material_name.as_deref()).unwrap_or_default();
        let mut slot = [0u32; 4];
        let mut params = 0u64;
        if let Some(pm) = mat && pm.programmable {
            if let Some(cm) = custom
                && let Some(id) = pm.id.as_deref()
                && let Some(row) = cm.resolve_slot(id, Some(&over.params), |surface| {
                    tables.surfaces.get(surface).copied().unwrap_or(UNBOUND_SURFACE_SLOT)
                })
            {
                slot = row;
                // Only vertex displacement and masks read this hash when
                // computing the shadow stamp (bulges and custom_masked).
                if row[2] & (16 | 2) != 0 {
                    params = cm.slot_hash(row[0], row[1]);
                }
            } else if pm.fallback_master_id != 0 {
                slot = [pm.fallback_master_id, FALLBACK_ZERO_SLOT, pm.flags, pm.max_displacement.to_bits()];
            }
        }
        let says = |bit: u32| slot[0] != 0 && slot[2] & bit != 0;
        let over_roughness = over.roughness.or(state.roughness);
        let over_metallic = over.metallic.or(state.metallic);
        let over_wetness = over.wetness.or(state.wetness);
        let over_direct = over.wetness_direct.or(state.wetness_direct).or(over.wetness.map(|_| true));
        let (layer, layer_offset) = match (over.layer_blend, over.layer_blend_offset) {
            (Some(w), _) => (Some(w), None),
            (None, Some(by)) => (None, Some(by)),
            (None, None) => (state.layer_blend, state.layer_blend_offset),
        };
        let screen = over.render_target.as_deref().and_then(|id| tables.screens.get(id).copied()).or(part.rtt_slot);
        for (to, with) in [(&mut roughness, over_roughness), (&mut metallic, over_metallic), (&mut wetness, over_wetness)] {
            if let Some(v) = with {
                *to = v.clamp(0., 1.);
            }
        }
        let mut shading = part.finish.shading.or(mat_shading).or(from.shading).unwrap_or_default();
        lay_coat(&mut shading, &over);
        lay_sheen(&mut shading, &over);
        let transmission = shading.transmission();
        let own_tint = over.tint.map_or(Vec3::ONE, Vec3::from_array);
        let color = tint * if part.imported { Vec3::from_slice(&own_color[..3]) } else { mat_color } * own_tint;
        // MASK multiplies material, vertex and texture alpha before
        // thresholding. Keep the separate actor fade continuous.
        let mask = part.imported && cutoff > 0. && !blend;
        if mask && !custom_masked {
            cutoff /= own_color[3].max(1e-8);
        }
        let opacity = state.opacity
            * part.finish.color[3]
            * mat_opacity
            * if part.imported && !mask { own_color[3] } else { 1. }
            * over.opacity.unwrap_or(1.);
        let strength = over.emission.unwrap_or(1.);
        let part_emission = mat_emission.unwrap_or(part.emission);
        let glow = if let Some(c) = over.emission_color {
            Vec3::from_array(c) * strength * state.emission
        } else if screen.is_some() {
            tint * own_tint * (if part_emission > 0. { part_emission } else { 1. }) * state.emission * strength
        } else {
            (tint * own_tint * Vec3::from_array(from.glow) + color * part_emission) * state.emission * strength
        };
        let ([u, v], [x, y]) = (over.uv_scale.unwrap_or([1., 1.]), over.uv_offset.unwrap_or([0., 0.]));
        // A strand has no holes, see where its cutoff is set.
        let holes = piece.tress != Some(Tress::Strands) && cutoff > 0. || blend;
        let coverage = texture.filter(|_| holes).and_then(|t| tables.coverage.get(t as usize)).copied().unwrap_or(1.);
        let seen = color * volume.paint * Vec3::from_array(average);
        // A procedural material can apply a layer a box ray never evaluates.
        // Its cooked mean replaces vertex and texture paint together. Swapping
        // out that surface also swaps its mean. Keep shadow opacity unchanged.
        let diffuse = match from.proxy_albedo {
            Some(rgb) if part.override_layer.is_none() && mat.is_none_or(|m| m.surface_layer.is_none()) => color * Vec3::from_array(rgb),
            _ => seen,
        };
        let emitted = if screen.is_some() {
            color * part.emission * state.emission * strength
        } else {
            glow * Vec3::from_array(from.emissive_average.unwrap_or([1.; 3]))
        };
        let power = emitted.max_element();
        let shadowless = shading.casts_shadow == Some(false);
        let look_up = |table: &[Option<u32>]| texture.and_then(|t| table.get(t as usize).copied().flatten());
        let (relief, second) = (look_up(tables.relief), look_up(tables.second));
        let wind = from.wind.filter(|_| matches!(shading.family, Family::Standard | Family::Foliage));
        let mut bits = shading.packed() << 8;
        if shading.family == Family::Foliage {
            // Foliage does not read roughness/IOR bits (18..32); reserve them for wind.
            bits &= 0x0003_ffff;
        }
        #[cfg(not(fault = "foliage_wind_skip_pack"))]
        {
            bits |= wind.map_or(0, |w| w.pack());
        }
        // A material program has its own shader, which can hold a coat.
        let program = Program::of(shading.family as usize, relief.is_some(), slot[0] == 0 && shading.coated());
        let lightmapped = from.emissive_map.is_some_and(|m| tables.lightmapped.get(m as usize).copied().unwrap_or(false));
        Self {
            unseen: opacity <= 0. || cutoff > 1.,
            color,
            opacity,
            glow,
            cutoff,
            roughness,
            metallic,
            wetness,
            repeat: mat_repeat.unwrap_or_else(|| part.finish.repeat * if part.imported { from.repeat } else { 1. }),
            uv: vec4(u, v, x, y),
            flags: pack_material_flags(over_roughness, over_metallic, over_direct, layer, layer_offset),
            blend,
            texture,
            screen: screen.is_some(),
            emissive: from.emissive_map,
            glow_map: screen.map_or_else(|| from.emissive_map.unwrap_or(NO_LAYER), |s| RTT_SLOT_BASE + s),
            relief,
            second,
            custom: slot,
            params,
            bulges: says(16),
            custom_masked: says(2),
            masked_blend: custom_masked,
            family: shading.family,
            weight: shading.weight,
            lobe: shading.roughness,
            bits,
            wind: wind.is_some(),
            slab: shading.has_slab().then(|| shading.pack_slab()),
            program,
            deferred: slot[0] != 0
                && program == Program::Plain
                && !has_non_deferred_slab(shading)
                && !lightmapped
                && screen.is_none()
                && second.is_none()
                && !(shading.family == Family::Glass && shading.weight > 0.),
            transmission,
            shadowless,
            shade: if shadowless { 0. } else { shading.shade(seen.to_array()) },
            coverage: coverage * shading.blocked(seen.to_array()),
            power,
            albedo: if power > 0.02 { emitted / power } else { diffuse * (1. - metallic * 0.25) },
            sheer: mat.is_some_and(PieceMaterial::sheer) && power <= 0.02,
            leafy: shading.family == Family::Foliage || texture.is_some_and(|t| tables.leaves.get(t as usize) == Some(&true)),
        }
    }
}
fn lay_coat(shading: &mut world::shading::Shading, over: &world::MaterialOverride) {
    let (weight, roughness) = (over.coat_weight.map(|w| w.clamp(0., 1.)), over.coat_roughness.map(|r| r.clamp(0., 1.)));
    if let Some(coat) = &mut shading.coat {
        coat.weight = weight.unwrap_or(coat.weight);
        coat.roughness = roughness.unwrap_or(coat.roughness);
    } else if shading.family == Family::Clearcoat {
        shading.weight = weight.unwrap_or(shading.weight);
        shading.roughness = roughness.unwrap_or(shading.roughness);
    } else if let Some(weight) = weight.filter(|&w| w > 0.) {
        shading.coat = Some(CoatSlab { weight, roughness: roughness.unwrap_or(0.12), ..Default::default() });
    }
}
fn lay_sheen(shading: &mut world::shading::Shading, over: &world::MaterialOverride) {
    let (weight, roughness) = (over.sheen_weight.map(|w| w.clamp(0., 1.)), over.sheen_roughness.map(|r| r.clamp(0., 1.)));
    if let Some(sheen) = &mut shading.sheen {
        sheen.weight = weight.unwrap_or(sheen.weight);
        sheen.roughness = roughness.unwrap_or(sheen.roughness);
    } else if let Some(weight) = weight.filter(|&w| w > 0.) {
        shading.sheen = Some(SheenSlab { weight, roughness: roughness.unwrap_or(0.5), ..Default::default() });
    }
}
/// The paints of a part's pieces, as far as they are known.
#[derive(Default)]
pub(super) struct Paints {
    pub moving: Option<Box<lists::Moving>>,
    /// The level of detail they were made for.
    level: (bool, u8),
    rows: Vec<Option<(Paint, rest::Stamp)>>,
}
impl Paints {
    /// Forget them when they were made for something else. `None` for the level
    /// keeps nothing from now on.
    pub fn fit(&mut self, level: Option<(bool, u8)>, pieces: usize) {
        let Some(level) = level else {
            self.rows = vec![];
            return;
        };
        if self.level != level || self.rows.len() != pieces {
            self.level = level;
            self.rows.clear();
            self.rows.resize_with(pieces, || None);
        }
    }
    /// The paint of a piece whose material has the program `id`, if it has one.
    pub fn get(&mut self, i: usize, custom: Option<&Parameters>, id: Option<Option<&str>>) -> Option<&Paint> {
        let (paint, stamp) = self.rows.get_mut(i)?.as_mut()?;
        stamp.holds(custom, id.flatten()).then_some(&*paint)
    }
    /// A worker must not claim a dynamic shader slot out of order.
    pub(super) fn fixed(&self, level: (bool, u8), i: usize, custom: Option<&Parameters>) -> Option<&Paint> {
        if self.level != level { return None; }
        let (paint, stamp) = self.rows.get(i)?.as_ref()?;
        if stamp.stationary()?.is_some_and(|epoch| custom.map(Parameters::epoch) != Some(epoch)) {
            return None;
        }
        Some(paint)
    }
    #[cfg(test)]
    pub fn known(&self) -> usize {
        self.rows.iter().flatten().count()
    }
    pub fn keep(&mut self, i: usize, paint: &Paint, stamp: impl FnOnce() -> rest::Stamp) {
        if let Some(row) = self.rows.get_mut(i) {
            *row = Some((*paint, stamp()));
        }
    }
}
