//! Chart UVs use the fitted rest pose in metres. Only seam vertices are
//! duplicated. The original geometry, skin and animation tracks stay intact.
use super::*;
use serde::Deserialize;
use std::collections::HashMap;

mod bake;
mod charts;
mod pack;
use charts::{Chart, Part};

pub(super) const EDGE: usize = 512;
const MAX_CHARTS: usize = 32_768;
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Options {
    mode: String,
    padding: usize,
    max_angle: f32,
    bake: Option<bool>,
    resolution: usize,
    #[serde(alias = "texelsPerMeter")]
    texels_per_metre: Option<f32>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            mode: "atlas".into(),
            padding: 2,
            max_angle: 66.,
            bake: None,
            resolution: EDGE,
            texels_per_metre: None,
        }
    }
}

fn clean(p: &mut RawPiece, m: Mat4, pose: &Pose) -> usize {
    let meta = Piece {
        node: p.node,
        skin: p.skin,
        ..Default::default()
    };
    let points = p
        .vertices
        .iter()
        .enumerate()
        .map(|(i, v)| model_point(m, &meta, pose, v, p.position(i, pose)))
        .collect::<Vec<_>>();
    let mut len = 0;
    for t in (0..p.indices.len()).step_by(3) {
        let [a, b, c] = [0, 1, 2].map(|j| points[p.indices[t + j] as usize]);
        let longest = a
            .distance_squared(b)
            .max(a.distance_squared(c))
            .max(b.distance_squared(c));
        let area = (b - a).cross(c - a).length_squared();
        // Near-collinear edges cannot define a stable f32 tangent frame.
        if area <= (longest * 2e-6).max(2e-16).powi(2) {
            continue;
        }
        p.indices.copy_within(t..t + 3, len);
        len += 3;
    }
    let removed = (p.indices.len() - len) / 3;
    p.indices.truncate(len);
    removed
}

/// Simplify both levels before introducing any new UV seams. Otherwise the
/// simplifier can remove whole disconnected regions of a skinned model, or
/// interpolate through an unrelated chart. Pack reduced islands at a lower
/// texel density on the same texture and reuse unchanged pieces verbatim.
fn prepare_levels(source: &mut Source, settings: &Value) -> Result<(usize, Vec<bool>, f32)> {
    let requested = settings.int("triangles", 32_000)? as usize;
    let coarse = settings.int("coarseTriangles", (requested / 12).clamp(64, 2400) as u32)? as usize;
    ensure!(
        (1..=MAX_TRIANGLES).contains(&requested) && (1..=MAX_TRIANGLES).contains(&coarse),
        "triangles must be in 1..{MAX_TRIANGLES} and coarseTriangles in 1..{MAX_TRIANGLES}"
    );
    let mut removed = 0;
    let mut pose = Pose::default();
    source.rig.sample(&source.keys, None, 0., false, &mut pose);
    let m = source.basis.unwrap_or(Mat4::IDENTITY);
    for p in &mut source.pieces {
        let share = (requested as f64 * (p.indices.len() / 3) as f64 / source.triangles as f64)
            .round() as usize;
        *p = reduce(p, share.max(1), false)?;
        removed += clean(p, m, &pose);
    }
    source.pieces.retain(|p| !p.indices.is_empty());
    source.recount()?;
    let scale = (coarse as f32 / source.triangles as f32)
        .sqrt()
        .clamp(0.2, 0.5);
    let n = source.pieces.len();
    let mut changed = vec![false; n];
    for (i, flag) in changed.iter_mut().enumerate() {
        let p = &source.pieces[i];
        let share = ((coarse as f64 * (p.indices.len() / 3) as f64 / source.triangles as f64)
            .round() as usize)
            .max(1);
        if share * 3 >= p.indices.len() {
            continue;
        }
        let mut low = reduce(p, share, true)?;
        clean(&mut low, m, &pose);
        if low.indices.is_empty() || low.indices.len() >= p.indices.len() {
            continue;
        }
        *flag = true;
        source.pieces.push(low);
    }
    Ok((removed, changed, scale))
}

pub(super) fn generate(source: &mut Source, settings: &Value) -> Result<Value> {
    let request = &settings["uv"];
    let opts = if let Some(mode) = request.as_str() {
        Options {
            mode: mode.into(),
            ..Default::default()
        }
    } else {
        serde_json::from_value(request.clone())?
    };
    ensure!(
        matches!(opts.mode.as_str(), "atlas" | "box")
            && opts.padding <= 16
            && opts.resolution == EDGE
            && (1.0..=85.0).contains(&opts.max_angle)
            && opts
                .texels_per_metre
                .is_none_or(|x| (0.001..=1e8).contains(&x)),
        "uv expects atlas or box, resolution 512, padding 0..16, maxAngle 1..85 and optional positive texelsPerMetre"
    );
    let (removed, changed, coarse_scale) = prepare_levels(source, settings)?;
    let first_coarse = changed.len();
    let mut pose = Pose::default();
    source.rig.sample(&source.keys, None, 0., false, &mut pose);
    let xf = source.basis.unwrap_or(Mat4::IDENTITY);
    let mut parts = source
        .pieces
        .iter()
        .map(|p| Part::new(p, xf, &pose))
        .collect::<Result<Vec<_>>>()?;
    let mut attempts = 0;
    let (charts, detail_charts, layout) = loop {
        let mut charts = vec![];
        for (i, part) in parts.iter().enumerate() {
            part.collect(i, &opts, &mut charts)?;
        }
        let detail_charts = charts.partition_point(|c| c.part < first_coarse);
        for c in &mut charts[detail_charts..] {
            c.density = coarse_scale;
            c.size *= coarse_scale;
        }
        let layout = pack::Layout::new(&charts, &opts)?;
        if charts::unstable(&mut parts, &charts, &layout) == 0 {
            break (charts, detail_charts, layout);
        }
        attempts += 1;
        ensure!(
            attempts <= 5,
            "very thin triangles require a topology repair or lower triangle budget"
        );
    };
    let bake = opts.bake.unwrap_or(!source.maps.is_empty());
    let mut baker = bake.then(|| bake::Baker::new(source)).transpose()?;
    let mut outputs = source
        .pieces
        .iter()
        .map(|p| (Vec::new(), vec![u32::MAX; p.indices.len()], Vec::new()))
        .collect::<Vec<_>>();
    let mut duplicates = 0;
    let mut total = 0;
    let mut area = 0.;
    let mut projected = 0.;
    let mut padded = 0;
    for (i, chart) in charts.iter().enumerate() {
        let mut lookup = HashMap::new();
        let p = &source.pieces[chart.part];
        let part = &parts[chart.part];
        let (vertices, indices, origins) = &mut outputs[chart.part];
        let mut fallback = (Vec2::ZERO, Vec2::ZERO);
        for (n, &face) in chart.faces.iter().enumerate() {
            let points = part.points(face);
            let target = layout.texels(i, chart, points);
            let at = face * 3;
            let original = [p.indices[at], p.indices[at + 1], p.indices[at + 2]];
            for k in 0..3 {
                indices[at + k] = *lookup.entry(original[k]).or_insert_with(|| {
                    let index = vertices.len();
                    let mut v = p.vertices[original[k] as usize];
                    v.uv = (target[k] / EDGE as f32).to_array();
                    // Its tangent follows the atlas, and is made when stored.
                    v.tangent = [0; 4];
                    vertices.push(v);
                    if !p.targets.is_empty() {
                        origins.push(original[k] as usize);
                    }
                    total += 1;
                    index as u32
                });
            }
            if let Some(baker) = &mut baker {
                let uv = original
                    .map(|j| Vec2::from_array(p.vertices[j as usize].uv) * p.material.repeat);
                baker.face(&p.material, points, uv, target)?;
                if n == 0 {
                    fallback = (
                        target.into_iter().sum::<Vec2>() / 3.,
                        uv.into_iter().sum::<Vec2>() / 3.,
                    );
                }
            }
        }
        ensure!(total <= MAX_VERTICES, "too many seam vertices");
        let region = layout.regions[i];
        if let Some(baker) = &mut baker {
            baker.close(region, &p.material, fallback.0, fallback.1);
        }
        if i < detail_charts {
            area += chart.area;
            projected += chart.projected;
        }
        padded += region.width * region.height;
    }
    let mut morph_samples = 0;
    for (p, (vertices, indices, origins)) in source.pieces.iter_mut().zip(outputs) {
        ensure!(!indices.contains(&u32::MAX), "incomplete chart assignment");
        duplicates += vertices.len().saturating_sub(p.vertices.len());
        morph_samples += origins.len() * p.targets.len();
        ensure!(
            morph_samples <= NATIVE_MAX_MORPH_DELTAS,
            "UV seams exceed cooked blend shape budget"
        );
        for target in &mut p.targets {
            *target = origins.iter().map(|&i| target[i]).collect();
        }
        p.vertices = vertices;
        p.indices = indices;
        p.material.repeat = 1.;
    }
    let baking = baker.map(|b| b.finish(source)).transpose()?;
    let mut low = source.pieces.split_off(first_coarse).into_iter();
    source.atlas_coarse = changed
        .into_iter()
        .map(|flag| if flag { low.next() } else { None })
        .collect();
    source.recount()?;
    let density = layout.scale as f64;
    let coverage = projected * density * density / (EDGE * EDGE) as f64;
    Ok(
        json!({"mode":opts.mode,"resolution":EDGE,"charts":detail_charts,"padding":opts.padding,
        "isolatedSubpixelFaces":charts.iter().filter(|c|c.rescue).count(),"additionalCoarseCharts":charts.len()-detail_charts,"coarseDensityScale":coarse_scale,
        "removedDegenerate":removed,"seamVertices":duplicates,"areaSquareMetres":area,"coverage":coverage,
        "packedFraction":padded as f64/(EDGE*EDGE)as f64,"texelsPerMetre":density,
        "effectiveTexelsPerMetre":density*(projected/area).sqrt(),"baked":bake,"baking":baking}),
    )
}

pub use bake::reorient;
pub use charts::intersect;
