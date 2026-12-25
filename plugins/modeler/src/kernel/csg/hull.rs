//! The smallest convex solid around others. Faces that lie on an input face
//! keep its name, and the ones that bridge between inputs are `hull`.
use super::{
    clean::{self, clean},
    kernel::{self, Pool, Raw, Role},
    mesh,
    snap::{Stage, planes},
};
use crate::kernel::{
    edges::CREASE,
    fault::Result,
    solid::{Solid, Surface, SurfaceKind},
};
use manifold_rust::{linalg::Vec3, manifold::Manifold};
use std::collections::BTreeMap;

pub fn hull(items: &[&Solid]) -> Result<Solid> {
    kernel::accept(items, Role::Item)?;
    let stage = Stage::new(items);
    let points: Vec<Vec3> =
        stage.solids.iter().flat_map(|s| s.triangles.iter().flatten().map(|&i| s.points[i as usize])).map(|p| Vec3::new(p.x, p.y, p.z)).collect();
    let m = Manifold::hull(&points);
    kernel::check(&m)?;
    let mut raw = kernel::export(&m);
    let pool = name(&mut raw, &stage.solids);
    let mut out = clean(&raw, &pool);
    stage.back(&mut out.points);
    Ok(out)
}

/// Give every flat area of the hull a surface.
fn name(raw: &mut Raw, solids: &[Solid]) -> Pool {
    let mut pool = Pool::default();
    // Largest first, so a big face wins over a sliver in the same plane.
    let mut known = vec![];
    for s in solids {
        let base = pool.surfaces.len() as u32;
        pool.surfaces.extend(s.surfaces.iter().cloned());
        known.extend(planes(s).into_iter().map(|p| (p.normal, s.corners(p.triangle)[0], base + s.owner[p.triangle])));
    }
    let material = pool.surfaces.first().and_then(|s| s.material);
    let material = material.filter(|_| pool.surfaces.iter().all(|s| s.material == material));
    raw.face.fill(0);
    let Some(twin) = mesh::twins(&raw.triangles) else { return pool };
    let region = clean::regions(raw, &twin, &raw.face, &raw.face);
    let mut own: BTreeMap<u32, Option<u32>> = BTreeMap::new();
    for &r in &region {
        own.entry(r).or_insert_with(|| {
            let (n, p) = (raw.cross(r as usize).normalize_or_zero(), raw.points[raw.triangles[r as usize][0] as usize]);
            known.iter().find(|k| k.0.dot(n) > 1. - 1e-7 && (k.1 - p).dot(n).abs() < 1e-7).map(|k| k.2)
        });
    }
    // Bridging areas that turn gently into each other are one round surface.
    let mut root: Vec<u32> = (0..region.len() as u32).collect();
    for (h, &w) in twin.iter().enumerate() {
        let (r, q) = (region[h / 3], region[w as usize / 3]);
        let turn = raw.cross(r as usize).normalize_or_zero().dot(raw.cross(q as usize).normalize_or_zero());
        if r != q && own[&r].is_none() && own[&q].is_none() && turn > libm::cos(CREASE) {
            let (r, q) = (mesh::find(&mut root, r), mesh::find(&mut root, q));
            root[r.max(q) as usize] = r.min(q);
        }
    }
    let mut groups: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (&r, _) in own.iter().filter(|o| o.1.is_none()) {
        groups.entry(mesh::find(&mut root, r)).or_default().push(r);
    }
    let single = groups.len() == 1;
    for (i, list) in groups.values().enumerate() {
        let kind = if list.len() == 1 { SurfaceKind::Flat } else { SurfaceKind::Curved };
        let name = if single { "hull".into() } else { format!("hull.{i}") };
        pool.surfaces.push(Surface { material, ..Surface::new(name, kind) });
        for r in list {
            own.insert(*r, Some(pool.surfaces.len() as u32 - 1));
        }
    }
    for (t, r) in region.iter().enumerate() {
        raw.face[t] = own[r].unwrap_or(0);
    }
    pool.faces = (0..pool.surfaces.len() as u32).collect();
    pool
}
