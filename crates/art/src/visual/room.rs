//! Find room for baked light: which placed parts get some, a mesh of each that
//! has a second texture coordinate, and a place in the atlas for every part.
//!
//! Parts of the same geometry and nearly the same scale share one mesh. Its
//! charts are laid out in whole texels, so that a chart's edge runs through
//! the middle of its outermost texels. Two walls that meet then read the same
//! points along their edge, and no texel of a flat wall lies outside it.
use super::light::{self, Light, NOWHERE, STEPS};
use super::*;
use glam::{DVec2, DVec3};
use std::collections::{BTreeMap, HashMap};
use unwrap::{CREASE, Chart, Shape, SurfaceKind};
use world::{Entity, Project, Visual, visual::{Form, placement}};

/// Smooth groups with more triangles than this are taken for free forms.
const FREE: usize = 3000;
/// Parts share a mesh when each axis of their scale lies in the same step.
/// Texels are then up to a twelfth larger or smaller than asked for.
const SCALES: f32 = 4.;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Ask {
    pub texels_per_meter: f32,
    /// Texels between two charts.
    pub margin: u32,
    /// Parts with more triangles than this keep the live light.
    pub triangles: u32,
    /// The longest side of an atlas page.
    pub edge: u32,
}
impl Default for Ask {
    fn default() -> Self {
        Self { texels_per_meter: 12., margin: 2, triangles: 65_536, edge: 4096 }
    }
}
impl Ask {
    pub fn check(&self) -> Result<(), String> {
        if !(0.05..=512.).contains(&self.texels_per_meter) || !(1..=16).contains(&self.margin) || !(256..=8192).contains(&self.edge) || self.triangles == 0 {
            return Err("baked light takes texelsPerMeter from 0.05 to 512, margin from 1 to 16, edge from 256 to 8192 and at least one triangle".into());
        }
        Ok(())
    }
}

/// A placed part that has room in the atlas.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Block {
    pub entity: String,
    /// The part's place among the parts of its entity, counted in order.
    pub part: u32,
    /// Its number among the catalog's slots.
    pub slot: u32,
    pub place: u32,
    /// Texels, with a margin on the right and below.
    pub size: [u32; 2],
    pub charts: u32,
    pub texels_per_meter: f32,
    /// Of its geometry, charts and place in the world.
    pub digest: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Left {
    pub entity: String,
    pub part: u32,
    pub why: String,
}
#[derive(Clone, Debug, Default)]
pub struct Room {
    pub blocks: Vec<Block>,
    pub left: Vec<Left>,
    /// See `light::Sheet`.
    pub coordinates: Vec<u32>,
}

/// One part as the scene places it.
pub struct Placed<'a> {
    pub entity: &'a str,
    pub part: u32,
    pub visual: &'a Visual,
    /// What stands before the fit to its size, or why it has no baked light.
    pub world: Result<Mat4, String>,
}
/// Whether something moves the entity, itself or from above.
pub fn moves<'a>(p: &'a Project, mut e: &'a Entity) -> bool {
    loop {
        let c = &e.components;
        if c.driver.is_some() || c.body.as_ref().is_some_and(|b| b.kind != world::physics::BodyKind::Static) {
            return true;
        }
        match e.parent.as_deref().and_then(|id| p.by_id(id)) {
            Some(parent) => e = parent,
            None => return false,
        }
    }
}
/// Every part of the scene in the order of the catalog's slots.
pub fn placed(p: &Project) -> Result<Vec<Placed<'_>>, String> {
    let mut out = vec![];
    for e in &p.scene.entities {
        let Some(v) = &e.components.visual else { continue };
        let anchor = placement::Anchor::new(p, e)?;
        let still = if moves(p, e) {
            Err("it can move")
        } else if world::levels::stream::enabled(p) {
            Err("the world is streamed in cells")
        } else {
            Ok(())
        };
        walk(&mut out, &e.id, v, anchor.fallback, still, None, &mut 0);
    }
    Ok(out)
}
fn walk<'a>(out: &mut Vec<Placed<'a>>, entity: &'a str, v: &'a Visual, parent: Mat4, still: Result<(), &str>, form: Option<Form>, count: &mut u32) {
    let form = v.form.or(form);
    let still = still.and_then(|()| {
        if form == Some(Form::Broken) {
            Err("it is a piece of what can break")
        } else if v.viewmodel {
            Err("it is held")
        } else if v.opacity < 1. {
            Err("it is transparent")
        } else if v.shadow_only {
            Err("only its shadow shows")
        } else if v.render_target.is_some() {
            Err("it shows a live picture")
        } else if v.clip.is_some() {
            Err("it plays a clip")
        } else {
            Ok(())
        }
    });
    let local = placement::local(parent, v);
    if v.kind != "group" {
        out.push(Placed { entity, part: *count, visual: v, world: still.map(|()| local).map_err(Into::into) });
        *count += 1;
    }
    for child in &v.parts {
        walk(out, entity, child, local, still, form, count);
    }
}

/// A mesh with charts, for all parts of one shape and scale.
pub struct Lit {
    pub data: Imported,
    pub coordinates: Vec<u32>,
    size: [u32; 2],
    charts: u32,
    density: f32,
    digest: String,
}
fn step(s: f32) -> i32 {
    (s.max(1e-6).log2() * SCALES).round() as i32
}
/// The scale of a part, in steps along each axis of its mesh.
pub fn scale(world: Mat4, v: &Visual, correction: Option<&[f32; 16]>) -> [i32; 3] {
    let m = placement::fit(world, v.size, correction);
    [m.x_axis, m.y_axis, m.z_axis].map(|c| step(c.truncate().length()))
}
pub const CLUSTERED: &str = "its model is drawn as clusters, which only live light reaches. Set clustered to false to bake it";
const PASSES: &str = "it is glass, leaves or another surface that light passes";
/// A part's own surface or material goes before what its mesh says.
pub fn covered(p: &Project, v: &Visual) -> Result<(), String> {
    use world::{materials::BlendMode, shading::Family};
    let worn = v.material.as_deref().and_then(|id| world::materials::resolve(p, id));
    let family = v.shading.or(worn.as_ref().and_then(|m| m.shading)).map_or(Family::Standard, |s| s.family);
    let solid = worn.is_none_or(|m| m.blend == BlendMode::Opaque && m.opacity.unwrap_or(1.) >= 1.);
    if solid && matches!(family, Family::Standard | Family::Clearcoat | Family::Fabric) { Ok(()) } else { Err(PASSES.into()) }
}
fn takes_light(p: &Piece) -> bool {
    use world::shading::Family;
    let m = &p.material;
    let family = m.shading.as_ref().map_or(Family::Standard, |s| s.family);
    !m.blend && m.cutoff == 0. && m.color[3] >= 1. && m.wind.is_none() && matches!(family, Family::Standard | Family::Clearcoat | Family::Fabric)
}

pub fn lit(data: &Imported, steps: [i32; 3], ask: &Ask) -> Result<Lit, String> {
    let model = &data.model;
    if model.pieces.iter().any(|p| p.skin.is_some()) {
        return Err("it has a skin".into());
    }
    if model.pieces.iter().any(|p| p.morph.is_some() || p.detail_morph.is_some()) {
        return Err("it changes its shape".into());
    }
    if !model.pieces.iter().any(takes_light) {
        return Err(PASSES.into());
    }
    let (mesh, ranges): (&Stream, Vec<[u32; 2]>) = match &model.detail {
        Some(d) => (&data.detail, d.ranges.clone()),
        None => (&data.stream, model.pieces.iter().map(|p| [p.first, p.count]).collect()),
    };
    let total: u32 = ranges.iter().map(|r| r[1] / 3).sum();
    if total > ask.triangles {
        return Err(format!("it has {total} triangles, more than {}", ask.triangles));
    }
    let size = DVec3::from_array(steps.map(|s| libm_exp2(f64::from(s) / f64::from(SCALES))));
    let rest = model.rig.rest();
    // The mesh in metres, welded, of the pieces that take light.
    let mut points: Vec<DVec3> = vec![];
    let mut known: HashMap<[i64; 3], u32> = HashMap::new();
    let (mut triangles, mut corners, mut piece_of) = (vec![], vec![], vec![]);
    for (i, (piece, &[start, count])) in model.pieces.iter().zip(&ranges).enumerate() {
        if !takes_light(piece) {
            continue;
        }
        let m = piece.node.and_then(|n| rest.get(n).copied()).unwrap_or(Mat4::IDENTITY).as_dmat4();
        for t in mesh.indices[start as usize..(start + count) as usize].chunks_exact(3) {
            let at = [t[0], t[1], t[2]].map(|v| {
                let p = m.transform_point3(Vec3::from_array(mesh.vertices[v as usize].pos).as_dvec3()) * size;
                *known.entry((p * 1e5).round().to_array().map(|x| x as i64)).or_insert_with(|| {
                    points.push(p);
                    points.len() as u32 - 1
                })
            });
            if at[0] != at[1] && at[1] != at[2] && at[2] != at[0] {
                triangles.push(at);
                corners.push([t[0], t[1], t[2]]);
                piece_of.push(i as u32);
            }
        }
    }
    if triangles.is_empty() {
        return Err("it has no surface".into());
    }
    let (owner, kinds) = groups(&points, &triangles, &piece_of);
    let shape = Shape { points: &points, triangles: &triangles, owner: &owner, kinds: &kinds };
    let side = ask.edge.min(NOWHERE >> 16 / STEPS).min(4095);
    let mut density = f64::from(ask.texels_per_meter);
    let mut charts = unwrap::charts(shape, &|_| true, f64::from(side) * 0.5 / density);
    charts.iter_mut().for_each(|c| lie(c));
    let ends: Vec<DVec2> = charts.iter().map(|c| c.outline.iter().flatten().fold(DVec2::ZERO, |m, &p| m.max(p))).collect();
    let most = side - ask.margin;
    let (block, texels, places) = loop {
        let texels: Vec<[u32; 2]> = ends.iter().map(|e| (*e * density).round().to_array().map(|x| (x as u32 + 1).clamp(2, most))).collect();
        let sizes: Vec<[u32; 2]> = texels.iter().map(|t| t.map(|x| x + ask.margin)).collect();
        let whole = ends.iter().all(|e| e.max_element() * density <= f64::from(most));
        match unwrap::rects::squarish(&sizes, 1, side).filter(|(s, _)| whole && s[1] <= side) {
            Some((block, places)) => break (block, texels, places),
            None => density *= 0.84,
        }
    };
    // Vertices part where charts do.
    let mut at: Vec<[u32; 3]> = vec![[NOWHERE; 3]; triangles.len()];
    for (((chart, end), n), corner) in charts.iter().zip(&ends).zip(&texels).zip(&places) {
        let scale = DVec2::from_array(n.map(|x| f64::from(x - 1))) / end.max(DVec2::splat(1e-9));
        let from = DVec2::from_array(corner.map(f64::from)) + 0.5;
        for (&t, uv) in chart.triangles.iter().zip(&chart.uv) {
            at[t as usize] = uv.map(|p| {
                let q = ((from + p * scale) * f64::from(STEPS)).round().to_array().map(|x| x as u32);
                q[0] | q[1] << 16
            });
        }
    }
    let mut out = Imported::default();
    let mut coordinates = vec![];
    let mut made: HashMap<(u32, u32), u32> = HashMap::new();
    let mut next = 0;
    for (i, (piece, &[start, count])) in model.pieces.iter().zip(&ranges).enumerate() {
        let first = out.stream.indices.len();
        let mut put = |v: u32, uv: u32| {
            let index = *made.entry((v, uv)).or_insert_with(|| {
                out.stream.vertices.push(mesh.vertices[v as usize]);
                coordinates.push(uv);
                coordinates.len() as u32 - 1
            });
            out.stream.indices.push(index);
        };
        for t in mesh.indices[start as usize..(start + count) as usize].chunks_exact(3) {
            // Triangles without a surface were left out above.
            let found = piece_of.get(next) == Some(&(i as u32)) && corners[next] == [t[0], t[1], t[2]];
            let uv = if found { at[next] } else { [NOWHERE; 3] };
            next += usize::from(found);
            (0..3).for_each(|k| put(t[k], uv[k]));
        }
        let measured = Piece::measure(&out.stream, first)?;
        out.model.pieces.push(Piece { node: piece.node, material: piece.material.clone(), material_name: piece.material_name.clone(), ..measured });
    }
    out.model.source = model.source.clone();
    out.model.correction = model.correction;
    out.model.rig.nodes = model
        .rig
        .nodes
        .iter()
        .map(|n| world::visual::evaluator::Node { name: n.name.clone(), parent: n.parent, rest: n.rest, matrix: n.matrix })
        .collect();
    let mut bytes: Vec<u8> = coordinates.iter().flat_map(|c| c.to_le_bytes()).collect();
    bytes.extend_from_slice(bytemuck::cast_slice(&out.stream.vertices));
    bytes.extend_from_slice(bytemuck::cast_slice(&out.stream.indices));
    Ok(Lit { data: out, coordinates, size: block, charts: charts.len() as u32, density: density as f32, digest: world::digest(&bytes) })
}
fn libm_exp2(x: f64) -> f64 {
    // `powf` may differ between machines in its last digits. Scales are only
    // rounded to texels later, so narrow it to what all of them agree on.
    f64::from(2f64.powf(x) as f32)
}
/// Lay a chart down with its longer side across.
fn lie(chart: &mut Chart) {
    chart.settle(1.);
    let end = chart.outline.iter().flatten().fold(DVec2::ZERO, |m, &p| m.max(p));
    if end.y > end.x {
        chart.uv.iter_mut().flatten().chain(chart.outline.iter_mut().flatten()).for_each(|p| *p = DVec2::new(p.y, end.x - p.x));
    }
}
/// Surfaces of a mesh that knows none: triangles of one piece that meet
/// without a crease belong together.
fn groups(points: &[DVec3], triangles: &[[u32; 3]], piece: &[u32]) -> (Vec<u32>, Vec<SurfaceKind>) {
    let kinds = [SurfaceKind::Free];
    let zero = vec![0; triangles.len()];
    let shape = Shape { points, triangles, owner: &zero, kinds: &kinds };
    let mates = unwrap::mates(shape);
    let normals: Vec<DVec3> = (0..triangles.len()).map(|t| shape.normal(t)).collect();
    let mut owner = vec![u32::MAX; triangles.len()];
    let mut out = vec![];
    for seed in 0..triangles.len() {
        if owner[seed] != u32::MAX {
            continue;
        }
        let id = out.len() as u32;
        owner[seed] = id;
        let mut list = vec![seed];
        let mut i = 0;
        while i < list.len() {
            let t = list[i];
            i += 1;
            for k in 0..3 {
                let Some(u) = mates.get(t * 3 + k).filter(|m| **m != u32::MAX).map(|m| *m as usize / 3) else { continue };
                if owner[u] == u32::MAX && piece[u] == piece[t] && normals[u].dot(normals[t]) > CREASE.cos() {
                    owner[u] = id;
                    list.push(u);
                }
            }
        }
        let mean = list.iter().map(|&t| shape.cross(t)).sum::<DVec3>().normalize_or_zero();
        let flat = list.iter().all(|&t| normals[t].dot(mean) > 1. - 1e-5);
        out.push(if flat {
            SurfaceKind::Flat
        } else if list.len() <= FREE {
            SurfaceKind::Curved
        } else {
            SurfaceKind::Free
        });
    }
    (owner, out)
}

/// Give every part its corner of the atlas. `parts` has each part with its
/// slot, its matrix and the mesh it uses.
pub fn arrange(parts: &[(u32, &Placed, Mat4, usize)], meshes: &[Lit], slots: usize, ask: &Ask) -> Result<(Light, Vec<Block>), String> {
    let sizes: Vec<[u32; 2]> = parts.iter().map(|p| meshes[p.3].size).collect();
    let area: u64 = sizes.iter().map(|s| u64::from(s[0]) * u64::from(s[1])).sum();
    let mut left: Vec<usize> = (0..parts.len()).collect();
    left.sort_by_key(|&i| (std::cmp::Reverse(sizes[i][1]), std::cmp::Reverse(sizes[i][0]), i));
    let mut corners = vec![(0, [0; 2]); parts.len()];
    let mut size = [0, 0];
    let mut pages = 0;
    if area * 10 / 9 < u64::from(ask.edge) * u64::from(ask.edge)
        && let Some((s, at)) = unwrap::rects::squarish(&sizes, 4, ask.edge).filter(|(s, _)| s[1] <= ask.edge)
    {
        size = [s[0], s[1].next_multiple_of(4)];
        pages = 1;
        corners = at.into_iter().map(|c| (0, c)).collect();
        left.clear();
    }
    while !left.is_empty() {
        // As many of the rest as a full page holds, largest first.
        let fits = |n: usize| {
            let some: Vec<[u32; 2]> = left[..n].iter().map(|&i| sizes[i]).collect();
            unwrap::rects::rects(&some, ask.edge).filter(|r| r.0 <= ask.edge).map(|r| r.1)
        };
        let (mut low, mut high) = (1, left.len());
        while low < high {
            let middle = (low + high).div_ceil(2);
            if fits(middle).is_some() { low = middle } else { high = middle - 1 }
        }
        let at = fits(low).ok_or("a part is larger than a page of baked light")?;
        left.drain(..low).zip(at).for_each(|(i, c)| corners[i] = (pages, c));
        size = [ask.edge; 2];
        pages += 1;
        if pages > light::MAX_PAGES {
            let share = (f64::from(light::MAX_PAGES) * f64::from(ask.edge).powi(2) * 0.8 / area as f64).sqrt();
            return Err(format!("baked light at {} texels a metre needs more than {} pages of {}. About {:.2} texels a metre would fit", ask.texels_per_meter, light::MAX_PAGES, ask.edge, f64::from(ask.texels_per_meter) * share));
        }
    }
    let mut out = Light { size, pages, places: vec![0; slots], ..Default::default() };
    let blocks = parts
        .iter()
        .zip(corners)
        .map(|((slot, part, world, mesh), (page, corner))| {
            let m = &meshes[*mesh];
            let place = light::place(page, corner);
            out.places[*slot as usize] = place;
            let mut bytes = m.digest.clone().into_bytes();
            world.to_cols_array().iter().for_each(|x| bytes.extend(x.to_le_bytes()));
            Block { entity: part.entity.into(), part: part.part, slot: *slot, place, size: m.size, charts: m.charts, texels_per_meter: m.density, digest: world::digest(&bytes) }
        })
        .collect();
    Ok((out, blocks))
}

/// The key of the mesh that a part shares, among those of lit parts.
pub fn key(v: &Visual, steps: [i32; 3]) -> String {
    format!("lit/{}/{steps:?}", v.geometry_key())
}
/// Lit meshes by key, or why a part of that key has none.
pub type Meshes = BTreeMap<String, Result<usize, String>>;

#[cfg(test)]
#[path = "room_tests.rs"]
mod room_tests;
