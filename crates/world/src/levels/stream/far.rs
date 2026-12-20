//! Visual-only data for streamed worlds. A catalogue page covers 16 x 16
//! cells with far terrain heights on a coarse lattice and a few stand-in
//! boxes per cell. A cell package lists every visual of one cell. Both are
//! pure functions of the catalog and never enter simulation state, so the
//! player can draw whatever has arrived and skip the rest.
use super::*;
use glam::{Quat, Vec3};
use window::{noise, rgb};

/// Cells per catalogue page edge.
pub const PAGE: i32 = 16;
/// Stand-in boxes kept per cell in a page.
pub const PROXIES: usize = 6;
/// Far terrain samples per cell edge in a page.
pub const FAR_SAMPLES: u32 = 4;
/// Floats per proxy: kind, centre, half extents, rotation, rgb.
pub const STRIDE: usize = 12;

/// The page holding a cell, and the cell's index inside it.
pub fn page_of(c: Cell) -> ([i32; 2], usize) {
    let p = [c[0].div_euclid(PAGE), c[2].div_euclid(PAGE)];
    (p, (c[2].rem_euclid(PAGE) * PAGE + c[0].rem_euclid(PAGE)) as usize)
}
pub fn page_name(p: [i32; 2], y: i32) -> String {
    format!("p{}_{}_{}", p[0], y, p[1])
}
fn kind(k: &str) -> f32 {
    match k {
        "sphere" | "ellipsoid" => 1.,
        "cylinder" | "capsule" | "cone" | "tube" | "torus" => 2.,
        _ => 0.,
    }
}
fn round(v: f32) -> f32 {
    (v * 1000.).round() / 1000.
}
/// Proxies for every visual in a cell, in cell-local metres, actors flagged.
pub fn proxies(content: &Content) -> (Vec<f32>, Vec<String>) {
    let mut out = vec![];
    let mut ids = vec![];
    for &(i, end) in &content.trees {
        let tree = &content.entities[i..end];
        let mut frames: Vec<(Vec3, Quat)> = vec![];
        for e in tree {
            let t = &e.components.transform;
            let local = (Vec3::from_array(t.translation), Quat::from_array(t.rotation).normalize());
            let parent = e.parent.as_ref().and_then(|p| tree.iter().position(|x| &x.id == p)).map(|k| frames[k]);
            let (at, rot) = match parent {
                Some((pa, pr)) => (pa + pr * local.0, pr * local.1),
                None => {
                    let mut a = local.0;
                    a.y += content.ground.height(a.x, a.z);
                    (a, local.1)
                }
            };
            frames.push((at, rot));
            let Some(v) = e.components.visual.as_ref().filter(|v| v.visible) else { continue };
            let scale = Vec3::from_array(t.scale) * Vec3::from_array(v.scale);
            let centre = at + rot * Vec3::from_array(v.translation);
            let r = rot * Quat::from_array(v.rotation).normalize();
            let half = Vec3::from_array(v.size) * scale * 0.5;
            let row = [kind(&v.kind), centre.x, centre.y, centre.z, half.x.abs(), half.y.abs(), half.z.abs(), r.x, r.y, r.z, r.w, (rgb(&v.color) & 0xff_ffff) as f32];
            // Colour is an exact 24-bit integer. Rounding it would lose bits.
            out.extend(row.iter().enumerate().map(|(i, &v)| if i == 11 { v } else { round(v) }));
            // Only trees that can move follow live poses. Static bodies draw
            // where they were authored, and serve as far stand-ins.
            ids.push(if super::world::mobile(&tree[0].components) { tree[0].id.clone() } else { String::new() });
        }
    }
    (out, ids)
}
/// The largest static proxies of a cell, merged to at most `PROXIES`.
pub fn standins(content: &Content) -> Vec<f32> {
    let (all, ids) = proxies(content);
    let mut rows = all.chunks(STRIDE).zip(&ids).filter(|(_, id)| id.is_empty()).map(|(r, _)| r).collect::<Vec<_>>();
    rows.sort_by(|a, b| (b[4] * b[5] * b[6]).total_cmp(&(a[4] * a[5] * a[6])));
    rows.truncate(PROXIES);
    rows.into_iter().flatten().copied().collect()
}
/// One catalogue page: far terrain heights and stand-ins for 16 x 16 cells.
pub fn page(w: &World, p: [i32; 2], y: i32) -> Result<Value> {
    let n = i64::from(w.tiles.segments);
    let stride = (n / i64::from(FAR_SAMPLES)).max(1);
    let side = PAGE as i64 * n / stride + 1;
    let base = [i64::from(p[0]) * PAGE as i64, i64::from(p[1]) * PAGE as i64];
    let mut heights = Vec::with_capacity((side * side) as usize);
    let mut colors = Vec::with_capacity((side * side) as usize);
    for j in 0..side {
        for i in 0..side {
            // Lattice point at the south-west corner of each sample slot.
            let gx = base[0] * n - n / 2 + i * stride;
            let gz = base[1] * n - n / 2 + j * stride;
            heights.push(w.lattice(gx, gz, y));
            let c = [(gx + n / 2).div_euclid(n) as i32, y, (gz + n / 2).div_euclid(n) as i32];
            let (turf, beach) = w.source(c).map_or((0x6a7f4a, 0xc8b48a), |(_, t)| (rgb(&t.turf), rgb(&t.beach)));
            let k = noise(gx, gz, 8, w.tiles.seed ^ 151);
            colors.push(if k > 0.82 { beach } else { turf });
        }
    }
    let mut cells = vec![];
    for dz in 0..PAGE {
        for dx in 0..PAGE {
            let c = [p[0] * PAGE + dx, y, p[1] * PAGE + dz];
            if !w.exists(c) {
                continue;
            }
            let content = w.content(c)?;
            cells.push(json!({"cell":c,"name":content.name,"entities":content.entities.len(),"proxies":standins(&content)}));
        }
    }
    Ok(json!({"page":p,"y":y,"size":w.size(),"segments":n,"stride":stride,"side":side,
        "origin":[base[0],base[1]],"heights":heights,"colors":colors,"cells":cells}))
}
/// One cell package: every visual as a proxy, in cell-local metres.
pub fn package(w: &World, c: Cell) -> Result<Value> {
    let content = w.content(c)?;
    let (proxies, ids) = proxies(&content);
    let n = w.tiles.segments as i64;
    let side = n + 1;
    let mut heights = Vec::with_capacity((side * side) as usize);
    for j in 0..side {
        for i in 0..side {
            heights.push(w.lattice(i64::from(c[0]) * n - n / 2 + i, i64::from(c[2]) * n - n / 2 + j, c[1]));
        }
    }
    let roots = ids
        .iter()
        .filter(|id| !id.is_empty())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|id| {
            let t = &content.root(id).unwrap().components.transform;
            let q = Quat::from_array(t.rotation).normalize();
            let y = t.translation[1] + content.ground.height(t.translation[0], t.translation[2]);
            (id.clone(), [t.translation[0], y, t.translation[2], q.x, q.y, q.z, q.w].map(round))
        })
        .collect::<Map<_, _>>();
    let tile = w.tile(c)?.map(|t| json!({"digest":t.digest,"spans":t.spans(),"seams":t.seams()}));
    Ok(json!({"cell":c,"name":content.name,"size":w.size(),"segments":n,"heights":heights,
        "proxies":proxies,"actors":ids,"roots":roots,"entities":content.entities.len(),"navigation":tile}))
}
