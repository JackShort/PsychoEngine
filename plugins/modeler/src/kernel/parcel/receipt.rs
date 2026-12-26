//! What is in a file: how much of everything, what takes the bytes, and what
//! may trouble a program that reads it.
use super::{Parcel, images, index};
use crate::kernel::{check::tri, solid::Bounds};
use glam::{DAffine3, DMat4, DQuat, DVec2, DVec3};
use rayon::prelude::*;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A triangle this much narrower than it is long covers nothing.
const NARROW: f64 = 1e-6;
/// Faces closer than this flicker, in metres and as a share of the model.
const CLOSE: f64 = 2e-5;
const CLOSE_SHARE: f64 = 2e-6;
/// Texels along a side of the grid that finds what covers what.
const GRID: usize = 1024;

/// Everything counts what the scene shows, each time that it is shown, unless
/// it says otherwise. Lengths are metres.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub triangles: usize,
    pub vertices: usize,
    /// Meshes that are shown several times count once here, and so do the
    /// cheaper levels.
    pub stored: Stored,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub levels: Vec<Cost>,
    pub min: [f64; 3],
    pub max: [f64; 3],
    pub materials: usize,
    pub bones: usize,
    pub bytes: Bytes,
    pub mesh: Faults,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uv: Option<Layout>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub texels: Option<Texels>,
    /// The parts that the scene shows, by their triangles.
    #[serde(skip)]
    pub parts: Vec<Cost>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Stored {
    pub triangles: usize,
    pub vertices: usize,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Cost {
    pub name: String,
    pub triangles: usize,
    pub vertices: usize,
    /// In the file. A mesh that several parts share counts for each of them.
    pub bytes: usize,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct Bytes {
    pub all: usize,
    pub geometry: usize,
    pub levels: usize,
    pub textures: usize,
    pub animation: usize,
    /// Names, materials and all else that is text, and the rests of skins.
    pub other: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<Picture>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Picture {
    pub name: String,
    pub size: [u32; 2],
    pub bytes: usize,
}
/// Faults of the meshes at the finest level. None of them breaks a rule.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Faults {
    /// Triangles without area.
    pub flat: usize,
    /// Edges with one face, where a mesh is open.
    pub open: usize,
    /// Edges with more than two faces.
    pub crowded: usize,
    /// Triangles that lie on another one and face the same way, which
    /// flickers.
    pub doubled: usize,
    /// The parts with the most of each.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub worst: BTreeMap<&'static str, String>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Layout {
    /// Triangles that reach out of the image, where it does not repeat on
    /// purpose.
    pub outside: usize,
    /// Share of the used image that several triangles show, for materials
    /// whose shadows are painted into an image of their own.
    pub shared: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub of: Vec<String>,
}
/// Texels for a metre of surface: all but a twentieth of it has more than
/// `least`, half has more than `middle`, and a twentieth more than `most`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Texels {
    pub least: f64,
    pub middle: f64,
    pub most: f64,
    /// The material with the fewest, at its middle.
    pub coarsest: String,
}

/// A primitive as the scene shows it.
struct Piece {
    points: Vec<DVec3>,
    uvs: Vec<DVec2>,
    triangles: Vec<[u32; 3]>,
    material: Option<usize>,
}
struct Shown {
    name: String,
    mesh: usize,
    place: DAffine3,
    skin: Option<usize>,
}

fn list<const N: usize>(v: &Value) -> Option<[f64; N]> {
    let x: Vec<f64> = v.as_array()?.iter().filter_map(Value::as_f64).collect();
    x.try_into().ok()
}
fn place(node: &Value) -> DAffine3 {
    if let Some(m) = list::<16>(&node["matrix"]) {
        return DAffine3::from_mat4(DMat4::from_cols_array(&m));
    }
    DAffine3::from_scale_rotation_translation(
        list(&node["scale"]).map_or(DVec3::ONE, DVec3::from_array),
        list(&node["rotation"]).map_or(DQuat::IDENTITY, DQuat::from_array),
        list(&node["translation"]).map_or(DVec3::ZERO, DVec3::from_array),
    )
}
fn cross([a, b, c]: tri::Tri) -> DVec3 {
    (b - a).cross(c - a)
}
fn flat(t: tri::Tri) -> bool {
    let long = (0..3).map(|k| t[k].distance_squared(t[(k + 1) % 3])).fold(0., f64::max);
    // Written so that a number that is none counts as flat.
    !(cross(t).length() > long * NARROW)
}
fn round(x: f64, by: f64) -> f64 {
    (x * by).round() / by
}

impl Parcel {
    /// `sizes` has the bytes of each view in the file, which has `all`. They
    /// differ from the views here if the file is packed.
    pub fn receipt(&self, sizes: &[usize], all: usize) -> Receipt {
        let (shown, world) = self.scene();
        let mut out = Receipt { materials: self.list("materials").len(), ..Receipt::default() };
        out.bones = self.list("skins").iter().flat_map(|s| s["joints"].as_array().into_iter().flatten()).filter_map(index).collect::<BTreeSet<_>>().len();

        let costs: Vec<Cost> = (0..self.list("meshes").len()).map(|m| self.cost(m, sizes)).collect();
        let own: BTreeSet<usize> = shown.iter().map(|s| s.mesh).collect();
        for s in &shown {
            let cost = Cost { name: s.name.clone(), ..costs[s.mesh].clone() };
            out.triangles += cost.triangles;
            out.vertices += cost.vertices;
            out.parts.push(cost);
        }
        out.parts.sort_by(|a, b| b.triangles.cmp(&a.triangles).then_with(|| a.name.cmp(&b.name)));
        out.stored = Stored { triangles: costs.iter().map(|c| c.triangles).sum(), vertices: costs.iter().map(|c| c.vertices).sum() };
        out.levels = self.levels(&costs, &own);
        self.weigh(&mut out.bytes, sizes, all, &own);

        // Each mesh once where it was modelled, and all of them in the scene.
        let mut worst: BTreeMap<&'static str, (usize, String)> = BTreeMap::new();
        let mut note = |what: &'static str, n: usize, name: &str| {
            let best = worst.entry(what).or_default();
            if n > best.0 {
                *best = (n, name.to_owned());
            }
        };
        let pieces: Vec<Vec<Piece>> = shown.par_iter().map(|s| self.pieces(s, &world)).collect();
        let mut seen = BTreeSet::new();
        for (s, pieces) in shown.iter().zip(&pieces).filter(|(s, _)| seen.insert(s.mesh)) {
            let [flat, open, crowded] = edges(pieces);
            out.mesh.flat += flat;
            out.mesh.open += open;
            out.mesh.crowded += crowded;
            note("flat", flat, &s.name);
            note("open", open, &s.name);
            note("crowded", crowded, &s.name);
        }
        if let Some(b) = Bounds::of(pieces.iter().flatten().flat_map(|p| p.triangles.iter().flatten().map(|&i| p.points[i as usize]))) {
            (out.min, out.max) = (b.min.to_array().map(|x| round(x, 1e4)), b.max.to_array().map(|x| round(x, 1e4)));
            let soup: Vec<(usize, tri::Tri)> =
                pieces.iter().enumerate().flat_map(|(i, p)| p.iter().flat_map(move |p| p.triangles.iter().map(move |t| (i, t.map(|k| p.points[k as usize]))))).collect();
            let on = doubled(&soup, CLOSE + b.size().length() * CLOSE_SHARE);
            out.mesh.doubled = on.values().sum();
            for (&i, &n) in &on {
                note("doubled", n, &shown[i].name);
            }
        }
        out.mesh.worst = worst.into_iter().filter(|w| w.1.0 > 0).map(|(k, w)| (k, w.1)).collect();
        self.textured(&mut out, &shown, &pieces);
        out
    }

    /// What the scene shows, and where all of its nodes are.
    fn scene(&self) -> (Vec<Shown>, HashMap<usize, DAffine3>) {
        let nodes = self.list("nodes");
        let scene = &self.doc["scenes"][index(&self.doc["scene"]).unwrap_or(0)];
        let mut open: Vec<(usize, DAffine3)> = scene["nodes"].as_array().into_iter().flatten().rev().filter_map(index).map(|n| (n, DAffine3::IDENTITY)).collect();
        let (mut shown, mut world) = (vec![], HashMap::new());
        while let Some((i, above)) = open.pop() {
            let Some(node) = nodes.get(i).filter(|_| !world.contains_key(&i)) else { continue };
            let at = above * place(node);
            world.insert(i, at);
            if let Some(mesh) = index(&node["mesh"]).filter(|&m| m < self.list("meshes").len()) {
                let name = node["name"].as_str().map_or_else(|| format!("node {i}"), str::to_owned);
                shown.push(Shown { name, mesh, place: at, skin: index(&node["skin"]) });
            }
            open.extend(node["children"].as_array().into_iter().flatten().rev().filter_map(index).map(|c| (c, at)));
        }
        (shown, world)
    }
    fn primitives(&self, mesh: usize) -> &[Value] {
        self.list("meshes")[mesh]["primitives"].as_array().map_or(&[], Vec::as_slice)
    }
    /// The views that a mesh is made of.
    fn views_of(&self, mesh: usize) -> BTreeSet<usize> {
        let of = |p: &Value| {
            let maps = [&p["attributes"]].into_iter().chain(p["targets"].as_array().into_iter().flatten());
            maps.flat_map(|m| m.as_object().into_iter().flat_map(|m| m.values().cloned())).chain([p["indices"].clone()]).collect::<Vec<_>>()
        };
        self.primitives(mesh).iter().flat_map(of).filter_map(|a| self.view_of(&a)).collect()
    }
    fn view_of(&self, accessor: &Value) -> Option<usize> {
        index(&self.list("accessors").get(index(accessor)?)?["bufferView"])
    }
    fn cost(&self, mesh: usize, sizes: &[usize]) -> Cost {
        let count = |a: &Value| index(a).and_then(|a| index(&self.list("accessors").get(a)?["count"])).unwrap_or(0);
        let mut out = Cost { name: self.list("meshes")[mesh]["name"].as_str().unwrap_or_default().to_owned(), ..Cost::default() };
        for p in self.primitives(mesh) {
            let vertices = count(&p["attributes"]["POSITION"]);
            out.vertices += vertices;
            out.triangles += if p["indices"].is_null() { vertices } else { count(&p["indices"]) } / 3;
        }
        out.bytes = self.views_of(mesh).iter().map(|&v| sizes[v]).sum();
        out
    }
    /// The cheaper versions, from fine to coarse, each for the whole model.
    fn levels(&self, costs: &[Cost], own: &BTreeSet<usize>) -> Vec<Cost> {
        let mut out: Vec<Cost> = vec![];
        for node in self.list("nodes") {
            for (k, low) in node["extensions"]["MSFT_lod"]["ids"].as_array().into_iter().flatten().filter_map(index).enumerate() {
                let Some(mesh) = self.list("nodes").get(low).and_then(|n| index(&n["mesh"])).filter(|m| !own.contains(m)) else { continue };
                if out.len() <= k {
                    out.resize_with(k + 1, Cost::default);
                    out[k].name = format!("level {}", k + 1);
                }
                out[k].triangles += costs[mesh].triangles;
                out[k].vertices += costs[mesh].vertices;
                out[k].bytes += costs[mesh].bytes;
            }
        }
        out
    }
    fn weigh(&self, out: &mut Bytes, sizes: &[usize], all: usize, own: &BTreeSet<usize>) {
        let mut left: BTreeSet<usize> = (0..self.views.len()).collect();
        let mut take = |views: BTreeSet<usize>| -> usize { views.into_iter().filter(|v| left.remove(v)).map(|v| sizes[v]).sum() };
        out.geometry = take(own.iter().flat_map(|&m| self.views_of(m)).collect());
        out.levels = take((0..self.list("meshes").len()).flat_map(|m| self.views_of(m)).collect());
        let uses = self.uses();
        for (i, image) in self.list("images").iter().enumerate() {
            let Some(v) = index(&image["bufferView"]) else { continue };
            let bytes = take([v].into());
            out.textures += bytes;
            out.images.push(Picture { name: self.image_name(i, &uses), size: images::size(&self.views[v]).unwrap_or_default(), bytes });
        }
        out.images.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
        let tracks = self.list("animations").iter().flat_map(|a| a["samplers"].as_array().into_iter().flatten()).flat_map(|s| [&s["input"], &s["output"]]);
        out.animation = take(tracks.filter_map(|a| self.view_of(a)).collect());
        out.all = all;
        out.other = all.saturating_sub(out.geometry + out.levels + out.textures + out.animation);
    }

    /// The primitives of a node at rest, in the space of the scene.
    fn pieces(&self, s: &Shown, world: &HashMap<usize, DAffine3>) -> Vec<Piece> {
        let bones: Option<Vec<DAffine3>> = s.skin.and_then(|k| self.list("skins").get(k)).map(|skin| {
            let inverse = self.table(&skin["inverseBindMatrices"]);
            let inverse: Vec<[f32; 16]> = inverse.iter().flat_map(|t| t.rows()).collect();
            let joints = skin["joints"].as_array().into_iter().flatten().filter_map(index).enumerate();
            let one = |(i, j): (usize, usize)| {
                let bind = inverse.get(i).map_or(DAffine3::IDENTITY, |m| DAffine3::from_mat4(DMat4::from_cols_array(&m.map(f64::from))));
                world.get(&j).copied().unwrap_or(DAffine3::IDENTITY) * bind
            };
            joints.map(one).collect()
        });
        let read = |p: &Value| {
            let a = &p["attributes"];
            let points = self.table(&a["POSITION"])?.rows().map(|x: [f32; 3]| DVec3::from_array(x.map(f64::from))).collect::<Vec<_>>();
            let points = match (&bones, self.whole(&a["JOINTS_0"]), self.table(&a["WEIGHTS_0"])) {
                (Some(bones), Some(joints), Some(weights)) => points
                    .iter()
                    .zip(joints.chunks_exact(4))
                    .zip(weights.rows::<4>())
                    .map(|((p, j), w)| (0..4).filter(|&k| w[k] > 0.).filter_map(|k| Some(bones.get(j[k] as usize)?.transform_point3(*p) * f64::from(w[k]))).sum())
                    .collect(),
                _ => points.iter().map(|p| s.place.transform_point3(*p)).collect(),
            };
            let uvs = self.table(&a["TEXCOORD_0"]).map_or_else(Vec::new, |t| t.rows().map(|x: [f32; 2]| DVec2::from_array(x.map(f64::from))).collect());
            Some(Piece { points, uvs, triangles: self.triangles(p)?, material: index(&p["material"]) })
        };
        self.primitives(s.mesh).iter().filter_map(read).collect()
    }

    /// How the images lie on the surface.
    fn textured(&self, out: &mut Receipt, shown: &[Shown], pieces: &[Vec<Piece>]) {
        let mut edge: BTreeMap<usize, [u32; 2]> = BTreeMap::new();
        for u in self.uses() {
            let size = index(&self.list("images")[u.image]["bufferView"]).and_then(|v| images::size(&self.views[v]));
            // Nothing else reads its pixels by the metre.
            if let Some(size) = size.filter(|_| u.slot != "masks") {
                let most = edge.entry(u.material).or_default();
                if size[0] > most[0] {
                    *most = size;
                }
            }
        }
        if edge.is_empty() {
            return;
        }
        let name = |m: usize| self.list("materials")[m]["name"].as_str().unwrap_or("material").to_owned();
        let mut dense: BTreeMap<usize, Vec<(f64, f64)>> = BTreeMap::new();
        let mut layout = Layout::default();
        let mut odd = BTreeSet::new();
        let mut cover: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for (s, list) in shown.iter().zip(pieces) {
            let first = seen.insert(s.mesh);
            for p in list {
                let Some((m, size)) = p.material.and_then(|m| Some((m, edge.get(&m)?))).filter(|_| !p.uvs.is_empty()) else { continue };
                let texels = f64::from(size[0]) * f64::from(size[1]);
                let material = &self.list("materials")[m];
                let repeats = !material["extras"]["modeler"]["repeats"].is_null();
                let baked = !material["occlusionTexture"].is_null();
                for t in &p.triangles {
                    let (at, uv) = (t.map(|i| p.points[i as usize]), t.map(|i| p.uvs[i as usize]));
                    let area = cross(at).length() / 2.;
                    if area > 0. {
                        let flat = (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]).abs() / 2.;
                        dense.entry(m).or_default().push(((flat * texels / area).sqrt(), area));
                    }
                    if !first || repeats {
                        continue;
                    }
                    if uv.iter().any(|x| x.min_element() < -1e-4 || x.max_element() > 1. + 1e-4) {
                        layout.outside += 1;
                        odd.insert(m);
                    } else if baked {
                        paint(cover.entry(m).or_insert_with(|| vec![0; GRID * GRID]), uv);
                    }
                }
            }
        }
        // An image that repeats somewhere has no place of its own for shadows.
        cover.retain(|m, _| !odd.contains(m));
        let (mut used, mut shared) = (0, 0);
        for (m, grid) in &cover {
            let twice = grid.iter().filter(|x| **x > 1).count();
            used += grid.iter().filter(|x| **x > 0).count();
            shared += twice;
            if twice * 1000 > GRID * GRID {
                odd.insert(*m);
            }
        }
        layout.shared = round(shared as f64 / used.max(1) as f64, 1e3);
        layout.of = odd.into_iter().map(name).collect();
        out.uv = Some(layout);
        let at = |list: &mut Vec<(f64, f64)>, share: f64| {
            list.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (whole, mut sum) = (list.iter().map(|x| x.1).sum::<f64>() * share, 0.);
            round(list.iter().find(|x| { sum += x.1; sum >= whole }).map_or(0., |x| x.0), 10.)
        };
        let coarsest = dense.iter_mut().map(|(m, l)| (at(l, 0.5), *m)).min_by(|a, b| a.0.total_cmp(&b.0));
        let mut whole: Vec<(f64, f64)> = dense.into_values().flatten().collect();
        out.texels = coarsest.map(|c| Texels { least: at(&mut whole, 0.05), middle: at(&mut whole, 0.5), most: at(&mut whole, 0.95), coarsest: name(c.1) });
    }
}

/// Triangles without area, edges with one face and edges with more than two.
/// Corners at the same place are one, whatever their normals are.
fn edges(pieces: &[Piece]) -> [usize; 3] {
    let mut points: HashMap<[u64; 3], u32> = HashMap::new();
    let mut at: HashMap<[u32; 2], u32> = HashMap::new();
    let mut thin = 0;
    for p in pieces {
        let of: Vec<u32> = p
            .points
            .iter()
            .map(|p| {
                let next = points.len() as u32;
                *points.entry(p.to_array().map(|x| (x + 0.).to_bits())).or_insert(next)
            })
            .collect();
        for t in &p.triangles {
            thin += usize::from(flat(t.map(|i| p.points[i as usize])));
            let t = t.map(|i| of[i as usize]);
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                if a != b {
                    *at.entry([a.min(b), a.max(b)]).or_default() += 1;
                }
            }
        }
    }
    [thin, at.values().filter(|n| **n == 1).count(), at.values().filter(|n| **n > 2).count()]
}

/// For each part, its triangles that lie on another triangle and face the same
/// way. Faces that touch back to back do not flicker.
fn doubled(soup: &[(usize, tri::Tri)], close: f64) -> BTreeMap<usize, usize> {
    /// Cells of the grid for each unit of a normal.
    const FINE: f64 = 128.;
    /// How far a normal may lean.
    const LEAN: f64 = 2e-3;
    struct Face {
        n: DVec3,
        min: DVec3,
        max: DVec3,
        area: f64,
    }
    let faces: Vec<Option<Face>> = soup
        .par_iter()
        .map(|(_, t)| {
            let c = cross(*t);
            (!flat(*t)).then(|| Face { n: c.normalize(), min: t[0].min(t[1]).min(t[2]) - close, max: t[0].max(t[1]).max(t[2]) + close, area: c.length() / 2. })
        })
        .collect();
    // Faces that may lie in one plane meet in a cell, by normal and by how far
    // the plane is from the origin along the longest axis of the normal.
    let mut cells: HashMap<([i32; 3], i64), Vec<u32>> = HashMap::new();
    let wide = close * 64.;
    for (i, (f, (_, t))) in faces.iter().zip(soup).enumerate() {
        let Some(f) = f else { continue };
        let near = |x: f64, by: f64, slack: f64| {
            let (a, b) = (((x - slack) * by).floor() as i64, ((x + slack) * by).floor() as i64);
            a..=b
        };
        // A leaning plane drifts away from its twin by the size of the face.
        let d = f.n.dot((t[0] + t[1] + t[2]) / 3.);
        for x in near(f.n.x, FINE, LEAN) {
            for y in near(f.n.y, FINE, LEAN) {
                for z in near(f.n.z, FINE, LEAN) {
                    for k in near(d, 1. / wide, close * 2.) {
                        cells.entry(([x as i32, y as i32, z as i32], k)).or_default().push(i as u32);
                    }
                }
            }
        }
    }
    let hits: BTreeSet<u32> = cells
        .into_par_iter()
        .flat_map_iter(|(_, mut list)| {
            let mut hits = vec![];
            // Along the axis on which the faces spread the most.
            let n = faces[list[0] as usize].as_ref().map_or(DVec3::X, |f| f.n.abs());
            let axis = if n.x <= n.y && n.x <= n.z { 0 } else if n.y <= n.z { 1 } else { 2 };
            let face = |i: u32| faces[i as usize].as_ref();
            list.sort_by(|&a, &b| face(a).map_or(0., |f| f.min[axis]).total_cmp(&face(b).map_or(0., |f| f.min[axis])).then(a.cmp(&b)));
            for (k, &i) in list.iter().enumerate() {
                let Some(a) = face(i) else { continue };
                for &j in &list[k + 1..] {
                    let Some(b) = face(j) else { continue };
                    if b.min[axis] > a.max[axis] {
                        break;
                    }
                    if a.min.cmpgt(b.max).any() || b.min.cmpgt(a.max).any() || a.n.dot(b.n) < 1. - LEAN * LEAN {
                        continue;
                    }
                    let (s, t) = (soup[i as usize].1, soup[j as usize].1);
                    let Some((area, middle)) = tri::shared(s, t, b.n) else { continue };
                    if area > 1e-3 * a.area.min(b.area) && ((middle - s[0]).dot(a.n) - (middle - t[0]).dot(b.n)).abs() <= close {
                        hits.extend([i, j]);
                    }
                }
            }
            hits
        })
        .collect();
    let mut out = BTreeMap::new();
    for i in hits {
        *out.entry(soup[i as usize].0).or_default() += 1;
    }
    out
}

/// Count the triangle at each texel whose middle it covers. A middle on an
/// edge belongs to nobody, so neighbours never seem to overlap.
fn paint(grid: &mut [u8], uv: [DVec2; 3]) {
    let at = uv.map(|x| x * GRID as f64 - 0.5);
    let whole = (at[1] - at[0]).perp_dot(at[2] - at[0]);
    if whole.abs() < 1e-9 {
        return;
    }
    let span = |k: usize| {
        let (a, b) = at.iter().map(|p| p[k]).fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(x), b.max(x)));
        (a.ceil().max(0.) as usize)..(b.floor().min(GRID as f64 - 1.) + 1.).max(0.) as usize
    };
    for y in span(1) {
        for x in span(0) {
            let p = DVec2::new(x as f64, y as f64);
            if (0..3).all(|k| (at[(k + 1) % 3] - at[k]).perp_dot(p - at[k]) * whole.signum() > 1e-6) {
                let cell = &mut grid[y * GRID + x];
                *cell = cell.saturating_add(1);
            }
        }
    }
}
