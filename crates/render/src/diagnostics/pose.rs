//! CPU measurements of the submitted vertex lists. A request reads only the
//! selected index spans and the corresponding ranges from resident GPU buffers.
//! Posed points use exactly the weights, palettes and per-instance matrices
//! supplied to the last vertex stage, before any shader-only wind deformation.
use super::overlay::Sketch;
use super::*;
use crate::visual::{MeasuredBatch, PosedJoint, VertexPayload};
use art::visual::{ModelVertex, pack};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};
use world::physics::{PhysicsQuery, QueryFilter};
use world::{Landform, Terrain};
const MAX_SAMPLES: usize = 2_400_000;
const MAX_BYTES: usize = 96 * 1024 * 1024;
pub(super) const MAX_JOINTS: usize = 65_536;
const MAX_SPANS: usize = 65_536;

#[derive(Default)]
struct Budget {
    bytes: usize,
    vertices: usize,
}
async fn gather(
    r: &Renderer,
    src: &Buffer,
    spans: &[Range<u32>],
    stride: usize,
    budget: &mut Budget,
) -> Result<Vec<u8>, String> {
    let count = spans.iter().map(|span| span.len()).sum::<usize>();
    let required = count
        .checked_mul(stride)
        .ok_or("diagnostic range overflow")?;
    if required == 0 {
        return Ok(vec![]);
    }
    budget.bytes = budget.bytes.saturating_add(required);
    if budget.bytes > MAX_BYTES || spans.len() > MAX_SPANS {
        return Err(format!(
            "selected geometry exceeds the 96 MiB or {MAX_SPANS} span observation budget"
        ));
    }
    let staging = r.staging(required);
    let mut e = r.device.create_command_encoder(&Default::default());
    let mut output = 0;
    for span in spans {
        let pos = u64::from(span.start) * stride as u64;
        let size = span.len() as u64 * stride as u64;
        if pos + size > src.size() {
            return Err("diagnostic GPU range out of bounds".into());
        }
        if size > 0 {
            e.copy_buffer_to_buffer(src, pos, &staging, output, size);
        }
        output += size;
    }
    r.queue.submit([e.finish()]);
    mapped(&staging)
        .await
        .map_err(|_| "diagnostic geometry readback failed".into())
}
/// The packed vertices of some ranges of plain model indices, each with its
/// number in the scene.
async fn model_vertices(r: &Renderer, vertices: &Buffer, indices: &Buffer, ranges: &[Range<u32>], budget: &mut Budget) -> Result<Vec<Vec<(u32, ModelVertex)>>, String> {
    let raw = gather(r, indices, ranges, 4, budget).await?;
    let mut raw = raw.chunks_exact(4).map(|v| u32::from_le_bytes(v.try_into().unwrap()));
    let lists = ranges
        .iter()
        .map(|s| {
            let mut ids = raw.by_ref().take(s.len()).collect::<Vec<_>>();
            ids.sort_unstable();
            ids.dedup();
            ids
        })
        .collect::<Vec<_>>();
    let words = |bytes: Vec<u8>| bytemuck::pod_collect_to_vec::<u8, u32>(&bytes);
    let groups = lists.iter().flatten().map(|id| id >> pack::LOCAL_BITS).collect::<BTreeSet<_>>();
    // The first block of a group says how many there are.
    let spans = groups.iter().map(|&b| b..b + 1).collect::<Vec<_>>();
    let heads = words(gather(r, vertices, &spans, pack::BLOCK * 4, budget).await?);
    let spans = groups.iter().zip(heads.chunks_exact(pack::BLOCK)).map(|(&b, head)| b..b + (head[15] >> 16)).collect::<Vec<_>>();
    let data = words(gather(r, vertices, &spans, pack::BLOCK * 4, budget).await?);
    let mut at = 0;
    let mut heads = BTreeMap::new();
    for (span, group) in spans.iter().zip(groups) {
        let head = pack::Head::read(&data[at..]).ok_or("damaged vertex group on the graphics card")?;
        at += span.len() * pack::BLOCK;
        let mut vertices = vec![];
        head.unpack(&mut vertices);
        heads.insert(group, (head.first, vertices));
    }
    lists
        .into_iter()
        .map(|ids| {
            ids.into_iter()
                .map(|id| {
                    let ((first, vertices), k) = (&heads[&(id >> pack::LOCAL_BITS)], id & (pack::GROUP as u32 - 1));
                    vertices.get(k as usize).map(|v| (first + k, *v)).ok_or_else(|| "damaged model index".to_owned())
                })
                .collect()
        })
        .collect()
}
async fn vertices<V: bytemuck::Pod>(
    r: &Renderer,
    vertices: &Buffer,
    indices: &Buffer,
    ranges: &[Range<u32>],
    budget: &mut Budget,
) -> Result<Vec<Vec<(u32, V)>>, String> {
    if ranges.is_empty() {
        return Ok(vec![]);
    }
    let raw = gather(r, indices, ranges, 4, budget).await?;
    let mut index_list = vec![];
    let mut spans = vec![];
    let mut offset = 0;
    for s in ranges {
        let bytes = 4 * s.len();
        let mut entries = raw[offset..offset + bytes]
            .chunks_exact(4)
            .map(|v| u32::from_le_bytes(v.try_into().unwrap()))
            .collect::<Vec<_>>();
        offset += bytes;
        entries.sort_unstable();
        entries.dedup();
        let lo = entries.first().copied().unwrap_or(0);
        let end = entries.last().copied().map_or(0, |v| v.saturating_add(1));
        spans.push(lo..end);
        index_list.push(entries);
    }
    let stride = std::mem::size_of::<V>();
    let raw = gather(r, vertices, &spans, stride, budget).await?;
    let mut out = vec![];
    let mut offset = 0;
    for (ids, span) in index_list.into_iter().zip(spans) {
        let mut values = Vec::with_capacity(ids.len());
        for id in ids {
            let start = offset + (id - span.start) as usize * stride;
            values.push((
                id,
                bytemuck::pod_read_unaligned(&raw[start..start + stride]),
            ));
        }
        offset += span.len() * stride;
        out.push(values);
    }
    Ok(out)
}

struct Extents {
    lo: Vec3,
    hi: Vec3,
    min_gap: f32,
    closest: Vec3,
    lowest: Vec3,
    samples: usize,
    triangles: usize,
    draws: usize,
    layers: BTreeSet<u32>,
    source: &'static str,
}
impl Default for Extents {
    fn default() -> Self {
        Self {
            lo: Vec3::splat(f32::MAX),
            hi: Vec3::splat(-f32::MAX),
            min_gap: f32::INFINITY,
            closest: Vec3::ZERO,
            lowest: Vec3::ZERO,
            samples: 0,
            triangles: 0,
            draws: 0,
            layers: BTreeSet::new(),
            source: "",
        }
    }
}
impl Extents {
    fn add(&mut self, p: Vec3, t: &Terrain, ground_y: Option<f32>) -> Result<(), String> {
        if !p.is_finite() {
            return Err("nonfinite posed vertex".into());
        }
        if p.y < self.lo.y {
            self.lowest = p
        }
        self.lo = self.lo.min(p);
        self.hi = self.hi.max(p);
        self.samples += 1;
        if let Some(h) = ground_y.or_else(|| (t.form != Landform::Void).then(|| t.height(p.x, p.z)))
        {
            let gap = p.y - h;
            if gap < self.min_gap {
                self.min_gap = gap;
                self.closest = p
            }
        }
        Ok(())
    }
    fn finish(
        &self,
        tag: u32,
        sketch: &mut Sketch,
        frame: &Frame,
        game: &Game,
        options: &Options,
        entity: Option<&str>,
    ) -> Value {
        sketch.cube("bounds", Mat4::IDENTITY, self.lo, self.hi, 0x69efff);
        let gap = if self.min_gap.is_finite() {
            let base = self.closest - Vec3::Y * self.min_gap;
            let color = if self.min_gap < 0. {
                0xff573b
            } else {
                0xffda75
            };
            sketch.line("bounds", self.closest, base, color, 2.);
            sketch.line("bounds", self.closest, self.closest, color, 3.);
            json!({"metres":self.min_gap,"point":self.closest.to_array(),"ground":base.to_array(),
                "pixel":spatial::project(frame,self.closest),"reference":if options.ground_y.is_some(){"plane"}else{"terrain"}})
        } else {
            json!({"metres":null,"reason":"No terrain in this world. Supply groundY for a reference plane."})
        };
        let support=game.run.state.play.as_ref().and_then(|play|{
            let filter=QueryFilter{ignore:entity.map(str::to_string),terrain:false,limit:1,..Default::default()};
            let query=PhysicsQuery::Ray{origin:(self.lowest+Vec3::Y*0.12).to_array(),
                direction:Vec3::NEG_Y.to_array(),distance:100.,filter};
            let hit=play.physics.query(game.project.game.terrain(),&query).ok()?.into_iter().next()?;
            Some(json!({"entity":hit.id,"point":hit.point,"from":self.lowest.to_array(),"metres":self.lowest.y-hit.point[1]}))
        });
        json!({"tag":tag,"entity":entity,"source":self.source,"min":self.lo.to_array(),"max":self.hi.to_array(),
            "size":(self.hi-self.lo).to_array(),"drawGroups":self.draws,"submittedTriangles":self.triangles,
            "vertexSamples":self.samples,"layers":self.layers,"groundGap":gap,"rigidSupportRay":support})
    }
}

type Measurements = BTreeMap<u32, Extents>;
fn charge(budget: &mut Budget, n: usize) -> Result<(), String> {
    budget.vertices += n;
    if budget.vertices > MAX_SAMPLES {
        return Err("selected geometry exceeds 2.4 million posed samples".into());
    }
    Ok(())
}

async fn visual_bounds(
    r: &Renderer,
    terrain: &Terrain,
    o: &Options,
    output: &mut Measurements,
    budget: &mut Budget,
    lists:&raster::Lists,
) -> Result<(), String> {
    let Some(v) = &r.steady.world.visuals else {
        return Ok(());
    };
    let batches: Vec<MeasuredBatch<'_>> = v.posed_batches(o.low, o.high, &lists.models)?;
    let ranges = batches
        .iter()
        .map(|entry| entry.range.clone())
        .collect::<Vec<_>>();
    let Some(indices) = &lists.model_indices else {
        return Ok(());
    };
    let data = model_vertices(r, &v.vertices, indices, &ranges, budget).await?;
    // Both tick streams and morphs share the model delta buffer. Gather
    // only the addressed words, even if their backing allocations are far apart.
    let words = u32::try_from(v.deltas.size() / 4).unwrap_or(u32::MAX);
    let mut spans = Vec::new();
    for (batch, vertices) in batches.iter().zip(&data) {
        if let (Some((first, _)), Some((last, _))) = (vertices.first(), vertices.last()) {
            for placed in &batch.placements {
                charge(budget, vertices.len())?;
                placed.spans(*first, *last, words, &mut spans)?;
            }
        }
    }
    VertexPayload::merge(&mut spans);
    let bytes = gather(r, &v.deltas, &spans, 4, budget).await?;
    let payload = VertexPayload::new(spans, bytes)?;
    for (span, vertices) in batches.iter().zip(&data) {
        for placed in &span.placements {
            let b = output.entry(placed.tag).or_default();
            b.source = "visual";
            b.draws += 1;
            b.triangles += span.range.len() / 3;
            if let Some(layer) = placed.layer {
                b.layers.insert(layer);
            }
            for (id, vertex) in vertices {
                b.add(
                    placed.apply(vertex, *id, &payload)?,
                    terrain,
                    o.ground_y,
                )?
            }
        }
    }
    Ok(())
}

async fn scenery_bounds(
    r: &Renderer,
    terrain: &Terrain,
    o: &Options,
    output: &mut Measurements,
    budget: &mut Budget,
    lists: &raster::Lists,
) -> Result<(), String> {
    let geo = &r.steady.world;
    let draws = geo.instances.selected(o.low, o.high,&lists.instances);
    let ranges = draws
        .iter()
        .map(|(span, _)| span.clone())
        .collect::<Vec<_>>();
    let data = vertices::<Vertex>(r, &geo.fixed, &geo.source, &ranges, budget).await?;
    for ((span, placements), vertices) in draws.iter().zip(&data) {
        for &(tag, matrix) in placements {
            charge(budget, vertices.len())?;
            let b = output.entry(tag).or_default();
            b.source = "prototype";
            b.draws += 1;
            b.triangles += span.len() / 3;
            for (_, vertex) in vertices {
                b.add(
                    matrix.transform_point3(Vec3::from_array(vertex.pos)),
                    terrain,
                    o.ground_y,
                )?
            }
        }
    }
    if !output.is_empty() || lists.sorted == 0 {
        return Ok(());
    }
    let ranges = [0..lists.sorted];
    let data = vertices::<Vertex>(r, &geo.fixed, &geo.sorted, &ranges, budget).await?;
    for (_, v) in &data[0] {
        if (o.low..=o.high).contains(&v.tag) {
            charge(budget, 1)?;
            let b = output.entry(v.tag).or_default();
            b.source = "static";
            b.draws = 1;
            b.add(Vec3::from_array(v.pos), terrain, o.ground_y)?
        }
    }
    Ok(())
}

pub(super) fn joint_rows(rows: &[PosedJoint], f: &Frame, sketch: &mut Sketch) -> Vec<Value> {
    let all = rows
        .iter()
        .map(|j| ((j.tag, j.part, j.node), j.world.w_axis.truncate()))
        .collect::<BTreeMap<_, _>>();
    let mut records = Vec::with_capacity(rows.len());
    for j in rows {
        let p = j.world.w_axis.truncate();
        let parent = j
            .parent
            .and_then(|parent| all.get(&(j.tag, j.part, parent)));
        if let Some(&a) = parent {
            sketch.line("skeleton", a, p, 0x6cf9eb, 1.55)
        }
        let socket=if j.skin{None}else{j.name.strip_prefix("socket.")};
        let color = if socket.is_some(){0x89fc87}else if parent.is_none() { 0xff7a50 } else { 0xffdf75 };
        sketch.line("skeleton", p, p, color, 2.6);
        sketch.line("joints", p, p, color, 3.4);
        records.push(json!({"tag":j.tag,"part":j.part,"node":j.node,"name":j.name,"skin":j.skin,"parent":j.parent,
            "world":p.to_array(),"projected":spatial::project(f,p),"length":parent.map(|a|p.distance(*a))}));
        if let (Some(name),Some(row))=(socket,records.last_mut()) {
            row["socket"]=json!(name);
            row["matrix"]=json!(j.world.to_cols_array());
        }
    }
    records
}

pub(super) async fn observe(
    r: &Renderer,
    game: &Game,
    o: &Options,
    lists: &raster::Lists,
    sketch: &mut Sketch,
) -> JsResult<Value> {
    if o.low == 0 {
        return Ok(
            json!({"available":false,"reason":"Choose an entity for posed geometry measurements","joints":[],"bounds":[]}),
        );
    }
    let g = &r.steady.world;
    let (joints, total) = if let Some(v) = &g.visuals {
        v.posed_joints(&g.manifest.visuals, o.low, o.high, MAX_JOINTS)
            .map_err(err)?
    } else {
        (vec![], 0)
    };
    let records = joint_rows(&joints, &r.frame, sketch);
    let mut budget = Budget::default();
    let mut measured = Measurements::default();
    let terrain = game.project.game.terrain();
    let result = async {
        visual_bounds(r, terrain, o, &mut measured, &mut budget, lists).await?;
        if measured.is_empty() {
            scenery_bounds(r, terrain, o, &mut measured, &mut budget, lists).await?
        }
        Ok::<_, String>(())
    }
    .await;
    // Partial geometry bounds would make a reported ground distance unsound.
    let reason = if let Err(e) = result {
        measured.clear();
        Some(e)
    } else if measured.is_empty() {
        Some("No submitted matching vertices. Check visibility and residency.".into())
    } else {
        None
    };
    let bounds = measured
        .iter()
        .map(|(&tag, b)| {
            let name = g.manifest.labels.get(&tag).map(String::as_str);
            let mut data = b.finish(tag, sketch, &r.frame, game, o, name);
            if b.source == "static" {
                data["submittedTriangles"] = Value::Null
            }
            data
        })
        .collect::<Vec<_>>();
    Ok(
        json!({"available":!bounds.is_empty(),"reason":reason,"bounds":bounds,
        "source":"submitted LOD vertices, blend shapes and current skin matrices before shader-only wind and opacity",
        "geometryReadBytes":budget.bytes,"vertexSamples":budget.vertices,
        "joints":records,"jointCount":total,"jointRowsOmitted":total.saturating_sub(records.len()),
        "jointSource":"sampled visual hierarchy",
        "jointUnavailable":(total==0).then_some("No active rig for this subject")}),
    )
}
