//! Cosmetic LOD quality tier switching (`QualityRange`) with zero global mutable state.

use crate::indexed::{DeformationPacket, Sheet};
use crate::records::{Data, EntityClothRecords};
use crate::schema::{QualityRangeComponent, pack_vec4, sqrt_f32, vec_len};
use glam::Vec3;
use world::Result;
use world::budgets::SAFE_MAX_COUNT;

pub fn select(qr: Option<&QualityRangeComponent>, resolving: bool) -> Result<u32> {
    let Some(qr) = qr else {
        return Ok(0);
    };
    if qr.near >= qr.far {
        return Err("cloth QualityRange requires near < far".into());
    }
    if !resolving {
        return Ok(1 + u32::from(qr.selected));
    }
    let lower = if !qr.selected {
        qr.distance >= qr.far
    } else {
        qr.distance > qr.near
    };
    Ok(1 + u32::from(lower))
}

pub fn validate(rec: &EntityClothRecords, d: &mut Data) -> Result<()> {
    if d.level == 0 {
        return Ok(());
    }
    let qr = rec
        .quality_range
        .as_ref()
        .ok_or("cloth QualityRange missing during level validation")?;
    let high_curves = rec.edge_curves.as_ref();
    let low_curves = rec.lower_edge_curves.as_ref();
    let count = qr.reconstruct;
    if count > 0 {
        let (Some(hc), Some(lc), Some(us), Some(ls)) = (
            high_curves,
            low_curves,
            rec.surface.as_ref(),
            rec.lower_surface.as_ref(),
        ) else {
            return Err("cloth QualityRange reconstruct requires EdgeCurves, LowerEdgeCurves, Surface, and LowerSurface".into());
        };
        if hc.vertices != lc.vertices
            || hc.vertices != d.render.vertices
            || count != us.vertices
            || ls.vertices >= count
        {
            return Err("cloth QualityRange reconstruct vertex count mismatch".into());
        }
        if d.level == 2 {
            d.display = count;
        }
    } else if high_curves.is_some() || low_curves.is_some() {
        return Err("cloth QualityRange with EdgeCurves requires reconstruct > 0".into());
    }

    let (Some(us), Some(ls)) = (rec.surface.as_ref(), rec.lower_surface.as_ref()) else {
        return Err("cloth QualityRange requires both Surface and LowerSurface".into());
    };
    if us.authority
        || ls.authority
        || d.surface.authority
        || d.small
        || (d.playback.enabled && !crate::distance::enabled(Some(qr)))
    {
        return Err("cloth QualityRange requires cosmetic-only full-layout surfaces".into());
    }
    let k = 2 * (d.level - 1) as usize;
    if qr.identity[k] != d.surface.topology
        || qr.identity[k + 1] != d.surface.binding
        || qr.identity[0] == qr.identity[2]
        || d.surface.quality != d.level - 1
    {
        return Err("cloth QualityRange identity/quality mismatch".into());
    }
    Ok(())
}

fn project_triple(
    old: &Sheet,
    triple: [u32; 3],
    [b, c, h]: [f32; 3],
) -> Result<(Vec3, Vec3, Option<usize>)> {
    let [i, k, l] = triple.map(|x| x as usize);
    let a = 1.0 - b - c;
    if i.max(k).max(l) >= old.n as usize
        || a.abs() > 2.0
        || b.abs() > 2.0
        || c.abs() > 2.0
        || h.abs() > 0.1
    {
        return Err("cloth QualityRange projection weights or indices out of bounds".into());
    }
    if i == k && k == l {
        if b != 0.0 || c != 0.0 || h != 0.0 {
            return Err("cloth QualityRange direct vertex copy must have zero barycentric offsets".into());
        }
        return Ok((old.x[i], old.v[i], Some(i)));
    }
    if i == k || k == l || l == i {
        return Err("cloth QualityRange degenerate projection triangle".into());
    }
    let mix = |v: &[Vec3]| v[i] * a + v[k] * b + v[l] * c;
    let (mut x, mut v) = (mix(&old.x), mix(&old.v));
    if h != 0.0 && old.tick != 0 {
        let (u, w) = (old.x[k] - old.x[i], old.x[l] - old.x[i]);
        let n = u.cross(w);
        let length = vec_len(n);
        if length <= 1e-8 {
            return Err("cloth QualityRange degenerate projection normal".into());
        }
        let unit = n * (1.0 / length);
        let dn = (old.v[k] - old.v[i]).cross(w) + u.cross(old.v[l] - old.v[i]);
        x += unit * h;
        v += (dn - unit * unit.dot(dn)) * (h / length);
    }
    if x.length_squared() > 1e10 || v.length_squared() > 1e8 {
        return Err("cloth QualityRange projected state out of bounds".into());
    }
    Ok((x, v, None))
}

pub fn restore(
    p: &mut Sheet,
    old: &Sheet,
    d: &Data,
    qr: &QualityRangeComponent,
) -> Result<()> {
    let reducing = d.level == 2;
    let from = if reducing { 0 } else { 2 };
    if old.owner != p.owner
        || old.authority
        || old.topology != qr.identity[from]
        || old.binding != qr.identity[from + 1]
        || old.mounts != p.mounts
        || old.seams != p.seams
        || old.rv != p.rv
        || old.rf != p.rf
        || old.n == p.n
        || (old.n > p.n) != reducing
    {
        return Err("cloth QualityRange incompatible tier transfer".into());
    }
    let map_len = if reducing {
        qr.outward_len()
    } else {
        qr.inward_len()
    };
    let weights = if reducing { &qr.to_lower } else { &qr.to_upper };
    if map_len < p.n as usize || weights.len() < p.n as usize {
        return Err("cloth QualityRange transfer map shorter than target vertex count".into());
    }
    for j in 0..p.n as usize {
        let triple = if reducing {
            qr.outward_triple(j)?
        } else {
            qr.inward_triple(j)?
        };
        let (x, v, source) = project_triple(old, triple, weights[j])?;
        p.x[j] = x;
        p.v[j] = v;
        if let Some(i) = source {
            p.target[j] = old.target[i];
            p.pinned[j] = old.pinned[i];
        } else {
            if reducing || d.anchors.slots[j] != 0 {
                return Err("cloth QualityRange cannot interpolate anchored or reduced vertex".into());
            }
            p.target[j] = x;
        }
    }
    for edit in &old.edits {
        if edit.property != 0 && !crate::surface::material_target(d, edit.region, edit.property) {
            return Err("cloth QualityRange material edit target missing on destination tier".into());
        }
    }
    for i in 0..p.mounts as usize {
        if p.bind[i].id != old.bind[i].id {
            return Err("cloth QualityRange attachment ID mismatch across tiers".into());
        }
        p.bind[i] = old.bind[i].clone();
    }
    for i in 0..p.seams as usize {
        let (seam, prev) = (p.weld[i], old.weld[i]);
        if seam.id != prev.id || seam.segment != prev.segment || seam.duration != prev.duration {
            return Err("cloth QualityRange stitch mismatch across tiers".into());
        }
        let exact = |dest: u32, src: u32| -> Result<bool> {
            let triple = if reducing {
                qr.outward_triple(dest as usize)?
            } else {
                qr.inward_triple(dest as usize)?
            };
            Ok(triple == [src, src, src])
        };
        if !exact(seam.a, prev.a)? || !exact(seam.b, prev.b)? {
            return Err("cloth QualityRange stitch vertex mapping mismatch".into());
        }
        p.weld[i] = crate::indexed::Stitch {
            a: seam.a,
            b: seam.b,
            ..prev
        };
    }
    p.events = old.events;
    p.history = old.history.clone();
    p.broken = old.broken;
    p.previous = old.previous.clone();
    p.m = old.m;
    p.edits = old.edits.clone();
    p.origin = old.origin;
    p.rebase = old.rebase;
    p.active = old.active;
    p.tick = old.tick;
    p.restart = old.restart;
    Ok(())
}

/// Optional quality transition trace collected per tick.
#[derive(Clone, Debug, Default)]
pub struct Trace {
    pub rows: Vec<[[u32; 4]; 4]>,
    pub errors: Vec<[[u32; 4]; 3]>,
}

impl Trace {
    pub fn commit(
        &mut self,
        p: &Sheet,
        old: Option<&Sheet>,
        d: &Data,
        qr: Option<&mut QualityRangeComponent>,
        tick: u32,
        prev: u32,
    ) -> Result<()> {
        if d.level == 0 {
            return Ok(());
        }
        let qr = qr.ok_or("cloth QualityRange missing during commit")?;
        let owner_tok = crate::schema::fnv1a_32(&p.owner);
        let mut err_row = [[0u32; 4]; 3];
        err_row[0] = [tick, owner_tok, prev, p.topology];
        if prev != 0 && prev != p.topology {
            if let Some(old_sheet) = old {
                measure(p, old_sheet, d, qr, &mut err_row)?;
            }
        }
        let level = d.level - 1;
        let marker = qr.marker[level as usize];
        if marker >= p.n {
            return Err("cloth QualityRange marker index out of bounds".into());
        }
        qr.selected = level != 0;
        let j = marker as usize;
        let mut pins = 0u32;
        for (i, item) in p.bind[..p.mounts as usize].iter().enumerate().take(32) {
            pins |= u32::from(item.attached) << i;
        }
        let mut fingerprint = 0u32;
        let mut edits = 0u32;
        for item in &p.edits {
            if item.property == 0 {
                continue;
            }
            edits += 1;
            for k in [item.region, item.property, item.value.to_bits()] {
                fingerprint = (fingerprint ^ k).wrapping_mul(16_777_619);
            }
        }
        let mut opening = 0u32;
        for &idx in p.history.iter().take(p.events as usize) {
            let event = p.weld[idx as usize];
            for k in [event.id, event.segment, event.at, event.cause] {
                opening = (opening ^ k).wrapping_mul(16_777_619);
            }
        }
        let mut row = [[0u32; 4]; 4];
        row[0] = [tick, owner_tok, p.topology, p.binding];
        row[1] = [
            p.n,
            level,
            pins,
            edits | (p.events << 8) | (p.pinned[j] << 16),
        ];
        row[2] = pack_vec4(p.x[j], 0.0).map(f32::to_bits);
        row[2][3] = fingerprint;
        row[3] = pack_vec4(p.v[j], 0.0).map(f32::to_bits);
        row[3][3] = opening;
        self.rows.push(row);
        self.errors.push(err_row);
        Ok(())
    }
}

fn measure(
    p: &Sheet,
    old: &Sheet,
    d: &Data,
    qr: &QualityRangeComponent,
    row: &mut [[u32; 4]; 3],
) -> Result<()> {
    let reducing = d.level == 2;
    let map_len = if reducing {
        qr.inward_len()
    } else {
        qr.outward_len()
    };
    let weights = if reducing { &qr.to_upper } else { &qr.to_lower };
    if map_len < old.n as usize || weights.len() < old.n as usize {
        return Err("cloth QualityRange inverse map too short".into());
    }
    let mut sum = [0.0f32; 2];
    let mut peak = [0.0f32; 2];
    let mut worst = [0u32; 2];
    let mut kept = 0u32;
    for i in 0..old.n as usize {
        let triple = if reducing {
            qr.inward_triple(i)?
        } else {
            qr.outward_triple(i)?
        };
        let (x, v, direct) = project_triple(p, triple, weights[i])?;
        let error = [(x - old.x[i]).length_squared(), (v - old.v[i]).length_squared()];
        if direct.is_some() {
            if error != [0.0, 0.0] {
                return Err("cloth QualityRange direct copy error nonzero".into());
            }
            kept += 1;
        }
        for k in 0..2 {
            sum[k] += error[k];
            if error[k] > peak[k] {
                peak[k] = error[k];
                worst[k] = i as u32;
            }
        }
    }
    row[1] = [old.n, kept, worst[0], worst[1]];
    row[2] = [
        peak[0],
        peak[1],
        sum[0] / (old.n as f32),
        sum[1] / (old.n as f32),
    ]
    .map(|x| sqrt_f32(x).to_bits());
    Ok(())
}

/// Resolve the 3 display-mesh vertex indices `[a, b, c]` for a render vertex when
/// `d.display > 0` (reconstructed QualityRange LOD tier 2).
///
/// Prefers explicit 32-bit `d.render.display_faces` indexed by `tri as u32` (arbitrary
/// display vertex counts up to `SAFE_MAX_COUNT` with zero precision loss), while
/// preserving backwards-compatible decoding of legacy base-96 `256 + a + 96*b + 9216*c`
/// codes for existing `<= 96`-vertex scenes when `display_faces` is empty.
#[inline]
pub fn resolve_display_triangle(d: &Data, tri: f32) -> Option<[u32; 3]> {
    if d.display == 0 || !tri.is_finite() || tri < 0.0 {
        return None;
    }
    let raw = tri as u32;
    if (raw as f32) != tri {
        return None;
    }
    if !d.render.display_faces.is_empty() {
        let [a, b, c] = *d.render.display_faces.get(raw as usize)?;
        if a.max(b).max(c) < d.display && a != b && b != c && c != a {
            return Some([a, b, c]);
        }
        return None;
    }
    if !(256..256 + 96 * 96 * 96).contains(&raw) {
        return None;
    }
    let word = raw - 256;
    let (a, b, c) = (word % 96, (word / 96) % 96, word / (96 * 96));
    if a.max(b).max(c) < d.display && a != b && b != c && c != a {
        Some([a, b, c])
    } else {
        None
    }
}

#[inline(always)]
pub fn valid_triangle(d: &Data, tri: f32) -> bool {
    if d.display == 0 {
        return tri.is_finite() && tri >= 0.0 && tri < d.surface.triangles as f32;
    }
    resolve_display_triangle(d, tri).is_some()
}

fn old_point(out: &DeformationPacket, off_before: usize, i: usize) -> Vec3 {
    let row = out[off_before + i];
    Vec3::new(
        f32::from_bits(row[0]),
        f32::from_bits(row[1]),
        f32::from_bits(row[2]),
    )
}

pub fn presentation(
    p: &Sheet,
    old: Option<&Sheet>,
    d: &Data,
    qr: Option<&QualityRangeComponent>,
    prior_topology: u32,
    out: &mut DeformationPacket,
    normal: &[Vec3],
) -> Result<()> {
    if d.display == 0 {
        return Ok(());
    }
    if p.n >= d.display || (d.display as usize) > SAFE_MAX_COUNT {
        return Err("cloth QualityRange invalid reconstruct display count".into());
    }
    let qr = qr.ok_or("cloth QualityRange missing for presentation reconstruct")?;
    if qr.inward_len() < d.display as usize
        || qr.outward_len() < p.n as usize
        || qr.to_upper.len() < d.display as usize
    {
        return Err("cloth QualityRange reconstruct tables too short".into());
    }
    let transferred = prior_topology != 0 && prior_topology != p.topology;
    let before = if transferred {
        let previous = old.ok_or("cloth QualityRange missing previous high-tier sheet")?;
        if previous.owner != p.owner
            || previous.n != d.display
            || previous.topology != prior_topology
        {
            return Err("cloth QualityRange previous sheet topology mismatch".into());
        }
        Some(previous)
    } else {
        None
    };
    let off_now = out[8][0] as usize;
    let off_before = out[8][1] as usize;
    let off_normal = out[8][2] as usize;
    let reset = f32::from_bits(out[7][3]) < 0.0;
    let mut next = p.n as usize;
    for k in 0..d.display as usize {
        let triple = qr.inward_triple(k)?;
        let (now, _, source) = project_triple(p, triple, qr.to_upper[k])?;
        if let Some(low) = source {
            if qr.outward_triple(low)? != [k as u32; 3] {
                return Err("cloth QualityRange outward mapping mismatch".into());
            }
            continue;
        }
        if next >= d.display as usize {
            return Err("cloth QualityRange reconstructed vertex overflow".into());
        }
        let [i, j, l] = triple.map(|v| v as usize);
        let [b, c, h] = qr.to_upper[k];
        let a = 1.0 - b - c;
        let prior = if reset {
            now
        } else if let Some(prev) = before {
            prev.x[k]
        } else {
            let (u, v, w) = (
                old_point(out, off_before, i),
                old_point(out, off_before, j),
                old_point(out, off_before, l),
            );
            let n = (v - u).cross(w - u);
            u * a + v * b + w * c + (n * (1.0 / vec_len(n).max(1e-8))) * h
        };
        let mut n = normal[i] * a + normal[j] * b + normal[l] * c;
        if n.length_squared() < 1e-10 {
            n = (p.x[j] - p.x[i]).cross(p.x[l] - p.x[i]);
        }
        n *= 1.0 / vec_len(n).max(1e-8);
        let depth = (p.depth[i] * a + p.depth[j] * b + p.depth[l] * c).max(0.0);
        let strain = (p.strain[i] * a + p.strain[j] * b + p.strain[l] * c).max(0.0);
        out[off_now + next] = pack_vec4(now, 0.0).map(f32::to_bits);
        out[off_before + next] = pack_vec4(prior, depth).map(f32::to_bits);
        out[off_normal + next] = pack_vec4(n, strain).map(f32::to_bits);
        next += 1;
    }
    if next != d.display as usize {
        return Err("cloth QualityRange incomplete display reconstruction".into());
    }
    out[4][3] = 2 | (d.display << 8);
    Ok(())
}
