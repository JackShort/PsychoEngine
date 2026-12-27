//! Keep the model, part index and offending field on the public error path.
//! Proxy boxes only exist during scene cooking. An imported mesh may have
//! passed every other check before a defect is found in one generated box.
use super::{Finish, Model, Piece};
use std::fmt::Display;

impl Model {
    pub(super) fn issue(&self, part: usize, message: impl Display) -> String {
        let node = match self.pieces[part].node {
            None => "unbound".into(),
            Some(i) => match self.rig.nodes.get(i) {
                None => format!("{i} (missing)"),
                Some(n) => format!("{i} {:?}", n.name.chars().take(96).collect::<String>()),
            },
        };
        let source = if self.source.is_empty() {
            "<embedded>".into()
        } else {
            self.source.chars().take(128).collect::<String>()
        };
        format!("invalid model part in asset {source:?}, part {part}, node {node}, {message}")
    }
    pub(super) fn checked_end(
        &self,
        index: usize,
        piece: &Piece,
        total: usize,
    ) -> Result<usize, String> {
        let fault = |msg: String| self.issue(index, msg);
        let end = piece.first.checked_add(piece.count).ok_or_else(|| {
            fault(format!(
                "first {} plus count {} overflows u32",
                piece.first, piece.count
            ))
        })? as usize;
        if piece.count == 0 || piece.count % 3 != 0 || end > total {
            return Err(fault(format!(
                "indices {}..{end} with count {} require complete triangles inside 0..{total}",
                piece.first, piece.count
            )));
        }
        if piece.node.is_some_and(|i| i >= self.rig.nodes.len()) {
            return Err(fault(format!(
                "node index outside 0..{}",
                self.rig.nodes.len()
            )));
        }
        if let Some(s) = piece.skin
            && s >= self.rig.skins.len()
        {
            return Err(fault(format!(
                "skin {s} outside 0..{}",
                self.rig.skins.len()
            )));
        }
        if piece.boxes.len() > super::MAX_PROXY_BOXES {
            return Err(fault(format!(
                "boxes count {} exceeds {}",
                piece.boxes.len(),
                super::MAX_PROXY_BOXES
            )));
        }
        for (b, [lo, hi]) in piece.boxes.iter().enumerate() {
            if let Some((axis, a, z)) = invalid_bounds(lo, hi) {
                return Err(fault(format!(
                    "boxes[{b}].{axis} needs finite ordered bounds, min {a:?}, max {z:?}"
                )));
            }
        }
        if !piece.slopes.is_empty() && piece.slopes.len() != piece.boxes.len() {
            return Err(fault(format!("{} slopes for {} boxes", piece.slopes.len(), piece.boxes.len())));
        }
        for (b, ([lo, hi], s)) in piece.boxes.iter().zip(&piece.slopes).enumerate() {
            let Some(s) = s else { continue };
            // What is left of the height is that of the slanted box.
            let rise = s[0].abs() * (hi[0] - lo[0]) + s[1].abs() * (hi[2] - lo[2]);
            if !rise.is_finite() || rise > (hi[1] - lo[1]) * 1.0001 {
                return Err(fault(format!("slopes[{b}] {s:?} leave the box")));
            }
        }
        piece.materials().try_for_each(Finish::validate_fields).map_err(fault)?;
        if let Some((axis, a, z)) = invalid_bounds(&piece.min, &piece.max) {
            return Err(fault(format!(
                "bounds.{axis} needs finite ordered bounds, min {a:?}, max {z:?}"
            )));
        }
        Ok(end)
    }
}
fn invalid_bounds(lo: &[f32; 3], hi: &[f32; 3]) -> Option<(char, f32, f32)> {
    for (k, label) in ['x', 'y', 'z'].into_iter().enumerate() {
        if !lo[k].is_finite() || !hi[k].is_finite() || lo[k] > hi[k] {
            return Some((label, lo[k], hi[k]));
        }
    }
    None
}
#[cfg(test)]
#[test]
fn proxy_albedo_is_optional_and_linear() {
    let mut finish = Finish::default();
    assert!(serde_json::to_value(&finish).unwrap().get("proxyAlbedo").is_none());
    finish.proxy_albedo = Some([0., 0.35, 1.]);
    assert!(finish.validate_fields().is_ok());
    let json = serde_json::to_value(&finish).unwrap();
    assert!(json.get("proxyAlbedo").is_some());
    assert_eq!(serde_json::from_value::<Finish>(json).unwrap(), finish);
    for v in [f32::NAN, -0.01, 1.01] {
        finish.proxy_albedo = Some([v, 0., 0.]);
        assert!(finish.validate_fields().unwrap_err().contains("proxyAlbedo"));
    }
}
impl Finish {
    fn validate_fields(&self) -> Result<(), String> {
        fn range(field: &str, v: f32, lo: f32, hi: f32) -> Result<(), String> {
            if !(lo..=hi).contains(&v) {
                return Err(format!("material.{field} is {v:?}, expected {lo}..={hi}"));
            }
            Ok(())
        }
        for (field, values, hi) in [
            ("color", &self.color[..], 1.),
            ("average", &self.average[..], 1.),
            ("proxyAlbedo", self.proxy_albedo.as_ref().map_or(&[][..], |c| &c[..]), 1.),
            ("vertexLayers", self.vertex_layers.as_ref().map_or(&[][..], |l| l.as_flattened()), 1.),
            (
                "emissiveAverage",
                self.emissive_average.as_ref().map_or(&[][..], |c| &c[..]),
                1.,
            ),
            ("glow", &self.glow[..], 4096.),
        ] {
            for (i, &v) in values.iter().enumerate() {
                if !(0.0..=hi).contains(&v) {
                    return Err(format!("material.{field}[{i}] is {v:?}, expected 0..={hi}"));
                }
            }
        }
        range("roughness", self.roughness, 0., 1.)?;
        range("metallic", self.metallic, 0., 1.)?;
        range("cutoff", self.cutoff, 0., 1.)?;
        range("wetness", self.wetness, 0., 1.)?;
        if let Some(s) = self.shading
            && !s.valid()
        {
            return Err(format!(
                "material.shading requires weight and roughness in 0..=1, ior in 1..=2.5 and skinSpecular in 0..=1 on skin only, got {s:?}"
            ));
        }
        if !self.repeat.is_finite() {
            return Err(format!(
                "material.repeat is {:?}, expected a finite factor",
                self.repeat
            ));
        }
        if !(0.0..=crate::material::relief::MAX_HEIGHT_M).contains(&self.height) || self.height > 0. && self.relief_map.is_none() {
            return Err(format!("material.height is {:?}, expected 0 to {} m over a relief map", self.height, crate::material::relief::MAX_HEIGHT_M));
        }
        if self.layer_map.is_some() && (self.relief_map.is_none() || self.texture.is_none()) {
            return Err("material.layerMap needs a texture and a relief map that holds its mask".into());
        }
        if (self.stretched_map.is_some() || self.compressed_map.is_some()) && (self.relief_map.is_none() || self.texture.is_none()) {
            return Err("material wrinkle maps need a texture and a relief map that holds their regions".into());
        }
        if !self.layer_edge.iter().all(|v| (0.0..=1.).contains(v)) {
            return Err(format!("material.layerEdge is {:?}, expected two values from 0 to 1", self.layer_edge));
        }
        let layers = crate::material::MAX_LAYERS as u32;
        for (field, slot) in [
            ("texture", self.texture),
            ("emissiveMap", self.emissive_map),
            ("reliefMap", self.relief_map),
            ("layerMap", self.layer_map),
            ("stretchedMap", self.stretched_map),
            ("compressedMap", self.compressed_map),
        ] {
            if let Some(i) = slot
                && i >= layers
            {
                return Err(format!("material.{field} index {i} is outside 0..{layers}"));
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::visual::{Catalog, Detail, ModelVertex, Node, Stream};

    fn fixture() -> (Model, Stream) {
        let mut m = Model {
            source: "arch-lintel".into(),
            ..Default::default()
        };
        m.rig.nodes.push(Node {
            name: "beam".into(),
            ..Default::default()
        });
        for i in 0..2 {
            m.pieces.push(Piece {
                first: i * 3,
                count: 3,
                node: Some(0),
                ..Default::default()
            });
        }
        let stream = Stream {
            vertices: vec![ModelVertex::default(); 3],
            indices: vec![0, 1, 2, 0, 1, 2],
            ..Default::default()
        };
        m.validate(&stream).unwrap();
        (m, stream)
    }
    #[test]
    fn a_generated_proxy_error_identifies_the_asset_node_box_and_axis() {
        let (mut m, s) = fixture();
        let zero = [[0.; 3]; 2];
        m.pieces[1].boxes = vec![zero, zero, zero];
        m.pieces[1].boxes[2][0][1] = 0.32500002;
        m.pieces[1].boxes[2][1][1] = 0.325;
        let error = Catalog {
            models: vec![m],
            slots: vec![0],
            ..Default::default()
        }
        .validate(&s)
        .unwrap_err();
        for key in [
            "arch-lintel",
            "part 1",
            "node 0",
            "beam",
            "boxes[2].y",
            "0.32500002",
            "0.325",
        ] {
            assert!(error.contains(key), "missing {key} in {error}");
        }
    }
    #[test]
    fn malformed_index_material_bounds_and_details_retain_context() {
        let (mut m, s) = fixture();
        let check = |m: &Model, key: &str| {
            let e = m.validate(&s).unwrap_err();
            assert!(
                e.contains("arch-lintel") && e.contains("part 1") && e.contains(key),
                "{e}"
            );
        };
        m.pieces[1].node = Some(3);
        check(&m, "node 3 (missing)");
        m.pieces[1].node = None;
        m.pieces[1].material.color[3] = f32::NAN;
        check(&m, "material.color[3]");
        m.pieces[1].material.color[3] = 1.;
        m.pieces[1].material.texture = Some(500);
        m.pieces[1].material.emissive_map = Some(2015);
        m.pieces[1].material.relief_map = Some(600);
        m.pieces[1].material.layer_map = Some(2014);
        m.validate(&s).unwrap();
        m.pieces[1].material.texture = Some(crate::material::MAX_LAYERS as u32);
        check(&m, "material.texture");
        m.pieces[1].material.texture = None;
        m.pieces[1].material.emissive_map = None;
        m.pieces[1].material.relief_map = None;
        m.pieces[1].material.layer_map = None;
        m.pieces[1].max[2] = -1.;
        check(&m, "bounds.z");
        m.pieces[1].max[2] = 0.;
        m.pieces[1].count = u32::MAX;
        check(&m, "overflows");
        m.pieces[1].count = 2;
        check(&m, "complete triangles");
        m.pieces[1].count = 3;
        m.detail = Some(Detail {
            page: 32,
            threshold: 12.,
            ranges: vec![[0, 3], [1, 3]],
        });
        let e = m.validate_detail(&s).unwrap_err();
        assert!(
            e.contains("detail range") && e.contains("part 1") && e.contains("arch-lintel"),
            "{e}"
        );
    }
    #[test]
    fn levels_between_the_two_meshes_are_checked_and_chosen_by_size() {
        let (mut m, _) = fixture();
        let page = Stream { vertices: vec![ModelVertex::default(); 3], indices: vec![0, 1, 2, 0, 1, 2, 0, 1, 2, 0, 1, 2, 0, 1, 2, 0, 1, 2], ..Default::default() };
        m.detail = Some(Detail { page: 32, threshold: 50., ranges: vec![[0, 3], [3, 3]] });
        let step = |below: f32, first: u32| crate::visual::Step { below, ranges: vec![[first, 3], [first + 3, 3]] };
        m.steps = vec![step(400., 6), step(100., 12)];
        m.validate_detail(&page).unwrap();
        // Coming from the finest a level must be clearly small enough, and
        // going back it must be clearly too small.
        assert_eq!([500., 390., 320., 90., 80.].map(|px| m.step(px, 0)), [0, 0, 1, 1, 2]);
        assert_eq!([90., 110., 390., 410.].map(|px| m.step(px, 2)), [2, 1, 1, 0]);
        assert_eq!((m.range(0, 1), m.range(2, 1)), ([3, 3], [15, 3]));
        for steps in [vec![step(100., 6), step(400., 12)], vec![step(400., 6), step(40., 12)], vec![step(400., 6), step(100., 9)], vec![step(9000., 6), step(100., 12)]] {
            m.steps = steps;
            assert!(m.validate_detail(&page).is_err(), "{:?}", m.steps);
        }
        m.steps = vec![step(400., 6), step(100., 12)];
        let (_, coarse) = fixture();
        let own = |slot: u32| Some(Finish { texture: Some(slot), ..Default::default() });
        m.pieces[1].level_materials = vec![None, own(5), own(6)];
        m.validate(&coarse).unwrap();
        let worn = |p: &Piece| [0, 1, 2, 3].map(|l| p.material_at(l).texture);
        assert_eq!((worn(&m.pieces[1]), worn(&m.pieces[0])), ([None, None, Some(5), Some(6)], [None; 4]));
        assert_eq!((m.pieces[1].coarse_material().texture, m.pieces[0].coarse_material().texture), (Some(6), None));
        m.pieces[1].level_materials = vec![own(5)];
        let e = m.validate(&coarse).unwrap_err();
        assert!(e.contains("1 level materials for 3 levels"), "{e}");
        m.pieces[1].level_materials = vec![None, own(9999), None];
        assert!(m.validate(&coarse).is_err(), "a layer that cannot be");
        m.pieces[1].level_materials.clear();
        // Without the last level its indices belong to nothing.
        m.steps = vec![step(400., 6)];
        assert!(m.validate_detail(&page).is_err());
    }
}
