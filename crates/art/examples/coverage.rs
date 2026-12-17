//! Measure opaque mask coverage on an unpacked static prototype while every
//! child page is late. No camera samples from this tool enter the cooker.
//! cargo run -p art --release --example coverage -- APP SLOT PIECE SEED [N]
use art::{
    Vec2, Vec3,
    scene::{Geometry, Manifest},
    vec2, vec3,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};
const W: usize = 512;
const H: usize = 320;
const INSET: u8 = 5;

#[derive(Default)]
struct Meshes {
    points: Vec<Vec3>,
    parent: Vec<usize>,
    leaves: Vec<usize>,
}
fn read(app: &Path, slot: u32, piece: u32) -> Result<Meshes, String> {
    let index: Manifest =
        serde_json::from_slice(&fs::read(app.join("scenery.json")).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let group = index
        .prototype_hierarchy
        .iter()
        .find(|g| g.slot == slot && g.piece == piece)
        .ok_or("unknown prototype group")?;
    let folder = app
        .join("scenery")
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let mut out = Meshes::default();
    let mut pages = BTreeMap::new();
    let mut map = BTreeMap::new();
    let mut add = |[id, start, count]: [u32; 3], dst: &mut Vec<usize>| -> Result<(), String> {
        if let std::collections::btree_map::Entry::Vacant(v) = pages.entry(id) {
            let page = index.pages.iter().find(|p| p.id == id).ok_or("no page")?;
            let path = folder
                .join(format!("{}.mesh", page.name))
                .canonicalize()
                .map_err(|e| e.to_string())?;
            if path.parent() != Some(&folder) {
                return Err("page outside scenery".into());
            }
            v.insert(Geometry::decode(page, &fs::read(path).map_err(|e| e.to_string())?)?.mesh);
        }
        let mesh = &pages[&id];
        if !count.is_multiple_of(3) {
            return Err("expected triangle list".into());
        }
        for &v in mesh
            .indices
            .get(start as usize..start as usize + count as usize)
            .ok_or("invalid page span")?
        {
            let p = mesh.verts[v as usize].pos;
            dst.push(*map.entry(p.map(f32::to_bits)).or_insert_with(|| {
                out.points.push(Vec3::from_array(p));
                out.points.len() - 1
            }));
        }
        Ok(())
    };
    for (i, node) in group.nodes.iter().enumerate() {
        if i < group.roots as usize {
            add(node.geometry, &mut out.parent)?
        }
        if node.children[1] == 0 {
            add(node.geometry, &mut out.leaves)?
        }
    }
    for &[first, count] in &group.support {
        if count > 0 {
            add([0, first, count], &mut out.parent)?
        }
    }
    if out.leaves.is_empty() || out.parent.is_empty() || out.points.iter().any(|p| !p.is_finite()) {
        return Err("invalid surface".into());
    }
    Ok(out)
}
// Pixel-centre scanlines and a two-pass Chebyshev distance transform.
// This is deliberately independent of the section sampler used at cook time.
fn raster(mask: &mut [u8], triangles: &[usize], points: &[Vec2]) {
    mask.fill(0);
    for t in triangles.chunks_exact(3) {
        let (mut a, mut b, mut c) = (points[t[0]], points[t[1]], points[t[2]]);
        if a.y > b.y {
            std::mem::swap(&mut a, &mut b)
        }
        if a.y > c.y {
            std::mem::swap(&mut a, &mut c)
        }
        if b.y > c.y {
            std::mem::swap(&mut b, &mut c)
        }
        let cut = |p: Vec2, q: Vec2, y: f32| p.x + (q.x - p.x) * ((y - p.y) / (q.y - p.y));
        for y in a.y.round() as usize..(c.y.round() as usize).min(H) {
            let v = y as f32 + 0.5;
            let x0 = cut(a, c, v);
            let x1 = if v < b.y { cut(a, b, v) } else { cut(b, c, v) };
            let first = (x0.min(x1).round() as usize).min(W);
            let end = (x0.max(x1).round() as usize).min(W);
            mask[W * y + first..W * y + end].fill(1)
        }
    }
}
fn inset(f: &mut [u8]) {
    for y in 1..H - 1 {
        for i in y * W + 1..(y + 1) * W - 1 {
            if f[i] != 0 {
                f[i] = 1 + f[i - 1].min(f[i - W]).min(f[i - W - 1]).min(f[i - W + 1])
            }
        }
    }
    for y in (1..H - 1).rev() {
        for i in (y * W + 1..(y + 1) * W - 1).rev() {
            if f[i] != 0 {
                f[i] = f[i].min(1 + f[i + 1].min(f[i + W]).min(f[i + W - 1]).min(f[i + W + 1]))
            }
        }
    }
}
fn sweep(mesh: Meshes, seed: u32, n: u32) -> Result<Value, String> {
    let low = mesh
        .points
        .iter()
        .copied()
        .fold(Vec3::splat(f32::MAX), Vec3::min);
    let high = mesh
        .points
        .iter()
        .copied()
        .fold(Vec3::splat(-f32::MAX), Vec3::max);
    let center = (low + high) * 0.5;
    let radius = mesh
        .points
        .iter()
        .map(|p| p.distance(center))
        .fold(0f32, f32::max);
    if !radius.is_finite() || radius <= 0. {
        return Err("invalid prototype radius".into());
    }
    let mut p = vec![Vec2::ZERO; mesh.points.len()];
    let mut parent = vec![0; W * H];
    let mut terminal = vec![0; W * H];
    let mut rand = seed;
    let mut random = || {
        rand = rand.wrapping_mul(1664525).wrapping_add(1013904223);
        rand as f32 / u32::MAX as f32
    };
    let mut series = Vec::new();
    let mut cases = Vec::new();
    for name in ["rolling", "low", "near", "all"] {
        let (mut protected, mut missing, mut deep) = (0u64, 0u64, 0u64);
        for i in 0..n {
            let theta = random() * std::f32::consts::TAU;
            let pitch = if name == "all" {
                (random() * 2. - 1.).asin()
            } else {
                (random() - 0.5) * if name == "low" { 0.14 } else { 0.66 }
            };
            let r = if name == "near" {
                2.28 + random() * 0.4
            } else {
                2.45 + random() * 1.6
            };
            let f = H as f32 * 0.5 / (21.5 + random() * 7.).to_radians().tan();
            let eye = center
                + vec3(
                    pitch.cos() * theta.sin(),
                    pitch.sin(),
                    pitch.cos() * theta.cos(),
                ) * radius
                    * r;
            let z = (center - eye).normalize();
            let u = z.cross(Vec3::Y).normalize_or(Vec3::X);
            let v = u.cross(z);
            let (sn, cs) = if name == "rolling" {
                (random() * std::f32::consts::TAU).sin_cos()
            } else {
                (0., 1.)
            };
            let x = u * cs + v * sn;
            let y = x.cross(z);
            let offset = vec2(255.5 + random(), 159.5 + random());
            for (out, v) in p.iter_mut().zip(&mesh.points) {
                let d = *v - eye;
                let q = f / d.dot(z);
                *out = vec2(offset.x + q * x.dot(d), offset.y - q * y.dot(d))
            }
            raster(&mut parent, &mesh.parent, &p);
            raster(&mut terminal, &mesh.leaves, &p);
            inset(&mut terminal);
            for (k, (&distance, &covered)) in terminal.iter().zip(&parent).enumerate() {
                if distance <= INSET {
                    continue;
                }
                protected += 1;
                if covered == 0 {
                    missing += 1;
                    deep += u64::from(distance > 9);
                    if cases.len() < 128 {
                        cases.push(json!({"series":name,"index":i,"track":"coverage","inset":distance,
                            "pixel":[k%W,k/W],"center":offset.to_array(),"focalPixels":f,"eye":eye.to_array(),
                            "right":x.to_array(),"up":y.to_array(),"forward":z.to_array()}))
                    }
                }
            }
        }
        series.push(
            json!({"name":name,"views":n,"protected":protected,"missing":missing,"deep":deep}),
        );
    }
    Ok(
        json!({"version":1,"width":W,"height":H,"seed":seed,"series":series,"cases":cases,"maxCases":128,
        "triangles":{"fallback":mesh.parent.len()/3,"terminal":mesh.leaves.len()/3}}),
    )
}
fn main() -> Result<(), String> {
    let args = std::env::args().collect::<Vec<_>>();
    let number = |i: usize| -> Result<u32, String> {
        let s = args
            .get(i)
            .ok_or("usage: coverage APP SLOT PIECE SEED [VIEWS_PER_SERIES]")?;
        match s.strip_prefix("0x") {
            Some(v) => u32::from_str_radix(v, 16),
            None => s.parse(),
        }
        .map_err(|e| e.to_string())
    };
    let n = if args.len() > 5 { number(5)? } else { 2048 };
    if !(1..=65536).contains(&n) {
        return Err("views must be 1..65536".into());
    }
    let mut report = sweep(
        read(
            Path::new(args.get(1).ok_or("expected APP")?),
            number(2)?,
            number(3)?,
        )?,
        number(4)?,
        n,
    )?;
    report["slot"] = number(2)?.into();
    report["piece"] = number(3)?.into();
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    Ok(())
}
#[test]
fn interior_only() {
    let mut image = vec![0u8; W * H];
    raster(
        &mut image,
        &[0, 1, 2, 2, 1, 3],
        &[vec2(1., 1.), vec2(14., 1.), vec2(1., 14.), vec2(14., 14.)],
    );
    inset(&mut image);
    assert_eq!(image.iter().filter(|&&v| v > INSET).count(), 9);
    assert_eq!(image[7 * W + 7], 7);
}
