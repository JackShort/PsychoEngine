//! Convert FBX sparse and progressive blend channels into the same explicit
//! per-shape streams and weight curves used by glTF and authored clips.
use super::*;

fn channels<'a>(
    mesh: &'a f::Mesh,
    keep: Option<&'a BTreeSet<String>>,
) -> impl Iterator<Item = &'a f::BlendChannel> {
    mesh.blend_deformers
        .iter()
        .flat_map(|d| d.channels.iter())
        .filter(move |ch| {
            !ch.keyframes.is_empty() && keep.is_none_or(|k| k.contains(ch.element.name.as_ref()))
        })
        .map(|r| &**r)
}

pub(super) fn register(
    source: &mut Source,
    mesh: &f::Mesh,
    node: usize,
    settings: &Value,
) -> Result<()> {
    let keep = source.morph_keep.clone();
    let keep = keep.as_ref();
    let count: usize = channels(mesh, keep).map(|c| c.keyframes.len()).sum();
    if count == 0 {
        return Ok(());
    }
    if settings["morphs"].as_bool() == Some(false) {
        source
            .warnings
            .insert("Morphs disabled by settings. Geometry uses the base shape.".into());
        return Ok(());
    }
    source.check_morph_budget(count, 0)?;
    let mut records = Vec::with_capacity(count);
    for c in channels(mesh, keep) {
        let mut last = f64::NEG_INFINITY;
        for k in &c.keyframes {
            ensure!(
                k.target_weight.is_finite() && k.target_weight > last && k.target_weight != 0.,
                "invalid FBX progressive shape threshold"
            );
            last = k.target_weight;
            let name = if c.keyframes.len() == 1 && !c.element.name.is_empty() {
                &c.element.name
            } else {
                &k.shape.element.name
            };
            records.push((name.as_ref(), k.effective_weight as f32));
        }
    }
    source.register_morphs(node, records.into_iter())
}

pub(super) fn displacements(
    mesh: &f::Mesh,
    corners: &[usize],
    vertices: &[ModelVertex],
    indices: &[u32],
    xf: Mat4,
    keep: Option<&BTreeSet<String>>,
) -> Result<Vec<Vec<RawDelta>>> {
    let normal = xf.inverse().transpose();
    let mut targets = Vec::new();
    for key in channels(mesh, keep).flat_map(|c| c.keyframes.iter()) {
        let s = &key.shape;
        ensure!(
            s.num_offsets == s.offset_vertices.len()
                && s.position_offsets.len() == s.num_offsets
                && (s.normal_offsets.is_empty() || s.normal_offsets.len() == s.num_offsets),
            "invalid FBX blend shape offsets"
        );
        let mut row = Vec::with_capacity(corners.len());
        for &corner in corners {
            let vertex = mesh.vertex_indices[corner];
            let i = f::get_blend_shape_offset_index(s, vertex as usize);
            let mut d = RawDelta::default();
            if i != u32::MAX {
                let i = i as usize;
                let w = s.offset_weights.get(i).copied().unwrap_or(1.) as f32;
                d.position = xf.transform_vector3(vector(s.position_offsets[i])) * w;
                if let Some(&n) = s.normal_offsets.get(i) {
                    let base = vector(mesh.vertex_normal[corner]);
                    let rest = normal.transform_vector3(base).normalize_or(Vec3::Y);
                    let shaped = normal
                        .transform_vector3(base + vector(n) * w)
                        .normalize_or(rest);
                    d.normal = shaped - rest;
                }
            }
            row.push(d);
        }
        if s.normal_offsets.is_empty() && mesh.generated_normals {
            morph::generate_normals(vertices, indices, &mut row);
        }
        targets.push(row);
    }
    Ok(targets)
}

/// Interpolate between progressive targets on the corresponding side of the
/// implicit zero key. Outside the range, extrapolate from the last segment.
fn effective(keys: &[f64], weight: f64, out: &mut [f32]) {
    out.fill(0.);
    if weight == 0. || keys.is_empty() {
        return;
    }
    let zero = keys.partition_point(|&x| x < 0.);
    let (start, step, end) = if weight > 0. {
        (zero as isize, 1, keys.len() as isize)
    } else {
        (zero as isize - 1, -1, -1)
    };
    if start == end {
        let first = if weight > 0. { keys.len() - 1 } else { 0 };
        out[first] = (weight / keys[first]) as f32;
        return;
    }
    let mut to = start;
    while to + step != end && keys[to as usize].abs() <= weight.abs() {
        to += step;
    }
    let a = if to == start {
        0.
    } else {
        keys[(to - step) as usize]
    };
    let t = ((weight - a) / (keys[to as usize] - a)) as f32;
    if to != start {
        out[(to - step) as usize] = 1. - t;
    }
    out[to as usize] = t;
}

pub(super) fn animate(
    source: &mut Source,
    scene: &f::Scene,
    stack: &f::AnimStack,
    baked: &f::BakedAnim,
    mapping: &BTreeMap<u32, usize>,
    clip: &mut Clip,
    rate: u32,
) -> Result<()> {
    if source.rig.morphs.is_empty() {
        return Ok(());
    }
    let props = stack
        .anim
        .layers
        .iter()
        .flat_map(|l| l.anim_props.iter())
        .filter(|p| p.prop_name.as_ref() == "DeformPercent")
        .map(|p| p.element.element_id)
        .collect::<BTreeSet<_>>();
    let tracks = baked
        .elements
        .iter()
        .map(|e| (e.element_id, e))
        .collect::<BTreeMap<_, _>>();
    let start = stack.anim.time_begin.max(0.);
    for n in &scene.nodes {
        let Some(mesh) = n.mesh.as_deref() else {
            continue;
        };
        let Some(&node) = mapping.get(&n.element.typed_id) else {
            continue;
        };
        let Some(rest) = source.rig.morphs.get(&node) else {
            continue;
        };
        let curves = channels(mesh, source.morph_keep.as_ref()).collect::<Vec<_>>();
        if !curves.iter().any(|c| props.contains(&c.element.element_id)) {
            continue;
        }
        let width = rest.len();
        let length = clip.length.max(baked.key_time_max as f32);
        ensure!(
            length.is_finite() && (0.0..=86_400.).contains(&length),
            "invalid FBX blend shape clip duration"
        );
        let steps = (length as f64 * rate as f64).ceil() as usize;
        source.weight_budget(node, steps + 1, Curve::Linear)?;
        let mut times = (0..steps)
            .map(|i| i as f32 / rate as f32)
            .collect::<Vec<_>>();
        times.push(length);
        // Preserve key times between sampling instants including short events.
        for c in &curves {
            if let Some(track) = tracks.get(&c.element.element_id) {
                for p in &track.props {
                    if p.name.as_ref() == "DeformPercent" {
                        ensure!(
                            times.len() + p.keys.len() <= NATIVE_MAX_KEYS,
                            "too many FBX morph keys"
                        );
                        times.extend(
                            p.keys
                                .iter()
                                .map(|k| k.time as f32)
                                .filter(|t| (0.0..=length).contains(t)),
                        );
                    }
                }
            }
        }
        times.sort_by(f32::total_cmp);
        times.dedup();
        let knots = curves
            .iter()
            .map(|c| {
                c.keyframes
                    .iter()
                    .map(|k| k.target_weight)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let mut crossings = Vec::new();
        for (c, thresholds) in curves.iter().zip(&knots) {
            if thresholds.len() < 2 {
                continue;
            }
            let mut old = f::evaluate_blend_weight(&stack.anim, c, start);
            for ab in times.windows(2) {
                let new = f::evaluate_blend_weight(&stack.anim, c, start + ab[1] as f64);
                for &k in thresholds.iter().chain(std::iter::once(&0.)) {
                    if old.min(new) < k && k < old.max(new) {
                        crossings.push(ab[0] + (ab[1] - ab[0]) * ((k - old) / (new - old)) as f32);
                        ensure!(
                            crossings.len() <= NATIVE_MAX_KEYS,
                            "too many progressive shape crossings"
                        );
                    }
                }
                old = new;
            }
        }
        if !crossings.is_empty() {
            times.extend(crossings);
            times.sort_by(f32::total_cmp);
            times.dedup();
        }
        let samples = source.weight_budget(node, times.len(), Curve::Linear)?;
        let mut values = vec![0.; samples];
        for (&time, row) in times.iter().zip(values.chunks_exact_mut(width)) {
            let mut offset = 0;
            for (c, thresholds) in curves.iter().zip(&knots) {
                let weight = f::evaluate_blend_weight(&stack.anim, c, start + time as f64);
                ensure!(weight.is_finite(), "nonfinite FBX blend weight");
                let end = offset + thresholds.len();
                effective(thresholds, weight, &mut row[offset..end]);
                offset = end;
            }
        }
        if values
            .chunks_exact(width)
            .all(|r| r.iter().zip(rest).all(|(&v, t)| v == t.weight))
        {
            continue;
        }
        source.weight_track(clip, node, Curve::Linear, &times, &values)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progressive_fbx_shapes_extrapolate_on_both_sides() {
        let keys = [-1., -0.25, 0.5, 1.];
        for (weight, expected) in [
            (0., [0.; 4]),
            (0.125, [0., 0., 0.25, 0.]),
            (0.875, [0., 0., 0.25, 0.75]),
            (1.5, [0., 0., -1., 2.]),
            (-0.125, [0., 0.5, 0., 0.]),
            (-0.625, [0.5, 0.5, 0., 0.]),
        ] {
            let mut dst = [1.; 4];
            effective(&keys, weight, &mut dst);
            assert_eq!(dst, expected);
        }
    }
}
