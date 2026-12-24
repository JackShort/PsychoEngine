//! Coarser triangles for rays. The player traces what lies in the resident
//! coarse geometry, which for a model without clusters is the whole model.
//! A few grounds of several hundred thousand triangles then fill the traced
//! scene, and every model after them stays with its boxes. When the models
//! of a project do not fit, the largest get a second, simplified set of
//! triangles that only rays see.
use super::{Coarse, Found, INSTANCE_ROWS, MODEL_TRIANGLES, corners, piece_indices, rigid_piece};
use crate::trace::{Bounds, closed};
use crate::visual::{Catalog, Model, Stream};
use crate::work::{Reader, Shelf, Writer, spread};
use meshopt::{SimplifyOptions as Options, VertexDataAdapter};
use std::collections::BTreeMap;

/// How far the surface may stray, in metres. A ray that leaves a drawn
/// surface starts 3 cm above it, so the bounds past that are for scenes
/// that fit in no other way.
const BOUNDS: [f32; 13] = [0.002, 0.003, 0.004, 0.006, 0.008, 0.011, 0.016, 0.023, 0.032, 0.045, 0.064, 0.09, 0.128];
/// No model strays by more than this share of its size.
const SHARE: f32 = 0.004;
/// Smaller models are not worth a second set.
const LEAST: usize = 256;

/// Rows of a tree over this many triangles. Trees of real models take 1.65
/// to 1.72 rows a triangle.
fn rows(triangles: usize) -> usize {
    triangles + triangles.div_ceil(4) * 3
}

struct Large {
    slot: usize,
    pieces: Vec<bool>,
    /// Trees that the player makes of this model, and its largest scale.
    trees: usize,
    scale: f32,
    /// The furthest that this model may stray, in metres.
    limit: f32,
    triangles: usize,
    /// Names what the coarser versions are made from.
    source: String,
}
/// A model's triangles for rays, per piece. A piece without any is traced
/// as it is drawn.
#[derive(Default)]
struct Version {
    triangles: usize,
    error: f32,
    runs: Vec<Vec<u32>>,
}
impl Version {
    fn write(&self, model: &Model) -> Vec<u8> {
        let mut w = Writer::default();
        w.number(self.triangles as u64);
        w.floats(&[self.error]);
        w.number(self.runs.len() as u64);
        self.runs.iter().for_each(|run| w.run(&relative(run, model.vertex_base)));
        w.0
    }
    fn read(bytes: &[u8], model: &Model) -> Option<Self> {
        let mut r = Reader(bytes);
        let (triangles, [error]) = (usize::try_from(r.number()?).ok()?, r.floats()?);
        let runs = (0..r.count()?)
            .map(|_| Some(r.run(model.vertex_count as usize)?.into_iter().map(|i| i + model.vertex_base).collect()))
            .collect::<Option<Vec<_>>>()?;
        (r.0.is_empty() && (runs.is_empty() || runs.len() == model.pieces.len())).then_some(Self { triangles, error, runs })
    }
}
fn relative(run: &[u32], base: u32) -> Vec<u32> {
    run.iter().map(|i| i - base).collect()
}
impl Large {
    /// More than any scene has room for past the limit of one tree.
    fn rows(&self, triangles: usize) -> usize {
        if triangles > MODEL_TRIANGLES { 1 << 40 } else { self.trees * rows(triangles) }
    }
    fn source(&self, catalog: &Catalog, stream: &Stream) -> String {
        static CODE: std::sync::LazyLock<String> =
            std::sync::LazyLock::new(|| world::digest(concat!(include_str!("coarse.rs"), include_str!("../../../Cargo.toml")).as_bytes()));
        let model = &catalog.models[self.slot];
        let vertices = &stream.vertices[model.vertex_base as usize..][..model.vertex_count as usize];
        let points: Vec<_> = vertices.iter().map(|v| v.pos).collect();
        let runs: Vec<_> = (0..model.pieces.len())
            .filter(|&k| self.pieces[k])
            .filter_map(|k| Some((k, world::digest(bytemuck::cast_slice(&relative(piece_indices(model, k, stream, None)?.0, model.vertex_base))))))
            .collect();
        format!("coarse {} {} {runs:?}", *CODE, world::digest(bytemuck::cast_slice(&points)))
    }
    /// The model within `bound` metres, or as drawn where that saves little.
    fn within(&self, bound: f32, catalog: &Catalog, stream: &Stream, shelf: &dyn Shelf) -> Version {
        if self.triangles < LEAST {
            return Version { triangles: self.triangles, ..Default::default() };
        }
        let model = &catalog.models[self.slot];
        let key = world::digest(format!("{} {} {}", self.source, bound.min(self.limit).to_bits(), self.scale.to_bits()).as_bytes());
        if let Some(ready) = shelf.find(&key).and_then(|b| Version::read(&b, model)) {
            return ready;
        }
        let made = self.simplify(bound, catalog, stream);
        shelf.keep(&key, &made.write(model));
        made
    }
    fn simplify(&self, bound: f32, catalog: &Catalog, stream: &Stream) -> Version {
        let model = &catalog.models[self.slot];
        let mut out = Version { runs: vec![vec![]; model.pieces.len()], ..Default::default() };
        for (k, run) in out.runs.iter_mut().enumerate().filter(|(k, _)| self.pieces[*k]) {
            let Some((indices, _)) = piece_indices(model, k, stream, None) else { continue };
            let made = simplify(indices, stream, bound.min(self.limit) / self.scale);
            out.triangles += made.as_ref().map_or(indices.len(), |(r, _)| r.len()) / 3;
            if let Some((r, lost)) = made {
                out.error = out.error.max(lost * self.scale);
                *run = r;
            }
        }
        if out.triangles + out.triangles / 16 < self.triangles { out } else { Version { triangles: self.triangles, ..Default::default() } }
    }
}

/// One piece with its surface moved by at most `error`, over the same
/// vertices. Its open borders stay, so neighbouring pieces still meet.
fn simplify(indices: &[u32], stream: &Stream, error: f32) -> Option<(Vec<u32>, f32)> {
    let mut seen = BTreeMap::new();
    let mut original = vec![];
    let mut points = vec![];
    let local: Vec<u32> = indices
        .iter()
        .map(|&i| {
            *seen.entry(i).or_insert_with(|| {
                original.push(i);
                points.push(stream.vertices[i as usize].pos);
                original.len() as u32 - 1
            })
        })
        .collect();
    let adapter = VertexDataAdapter::new(bytemuck::cast_slice(&points), 12, 0).ok()?;
    let mut lost = 0.;
    let out = meshopt::simplify(&local, &adapter, 0, error, Options::LockBorder | Options::ErrorAbsolute | Options::Permissive, Some(&mut lost));
    (!out.is_empty() && out.len() < indices.len() && lost.is_finite()).then(|| (out.into_iter().map(|i| original[i as usize]).collect(), lost))
}

/// Coarser triangles for the models when they do not fit `budget` rows as
/// drawn. All of them get the smallest bound with which they fit together.
/// The room left over then goes to finer versions, smallest models first.
/// The triangles are added to the stream.
pub(super) fn fit(catalog: &Catalog, stream: &mut Stream, found: &[Found], budget: usize, shelf: &dyn Shelf) -> Vec<Coarse> {
    let mut models: BTreeMap<u32, Large> = BTreeMap::new();
    let mut placements = 0;
    for f in found {
        let model = &catalog.models[f.slot as usize];
        placements += f.placements;
        let m = models.entry(f.slot).or_insert_with(|| Large {
            slot: f.slot as usize,
            pieces: model.pieces.iter().map(rigid_piece).collect(),
            trees: 0,
            scale: 0.,
            limit: 0.,
            triangles: 0,
            source: String::new(),
        });
        m.trees += f.looks;
        m.scale = m.scale.max(f.scale);
        m.triangles = model.pieces.iter().zip(&m.pieces).filter(|(_, on)| **on).map(|(p, _)| p.count as usize / 3).sum();
    }
    let mut models: Vec<Large> = models.into_values().filter(|m| m.scale > 0. && m.scale.is_finite()).collect();
    for m in &mut models {
        let bounds = catalog.models[m.slot].pieces.iter().fold(Bounds::EMPTY, |b, p| b.union(Bounds { lo: p.min.into(), hi: p.max.into() }));
        m.limit = (bounds.hi - bounds.lo).length() * m.scale * SHARE;
    }
    let spare = budget.saturating_sub(placements * INSTANCE_ROWS);
    if models.iter().map(|m| m.rows(m.triangles)).sum::<usize>() <= spare {
        return vec![];
    }
    let sources = spread(&models, |m| m.triangles, |m| m.source(catalog, stream));
    for (m, source) in models.iter_mut().zip(sources) {
        m.source = source;
    }
    let all = |bound: f32| -> (usize, Vec<Version>) {
        let versions = spread(&models, |m| m.triangles, |m| m.within(bound, catalog, stream, shelf));
        (models.iter().zip(&versions).map(|(m, v)| m.rows(v.triangles)).sum(), versions)
    };
    // The coarsest versions serve when nothing fits: the player takes models
    // until it is full.
    let (mut low, mut high) = (0, BOUNDS.len() - 1);
    let mut best = all(BOUNDS[high]);
    while low < high {
        let middle = (low + high) / 2;
        let next = all(BOUNDS[middle]);
        if next.0 <= spare {
            (best, high) = (next, middle);
        } else {
            low = middle + 1;
        }
    }
    let (total, mut versions) = best;
    let mut room = spare.saturating_sub(total);
    let mut order: Vec<usize> = (0..models.len()).collect();
    order.sort_by_key(|&k| (models[k].rows(versions[k].triangles), models[k].slot));
    for k in order {
        let m = &models[k];
        if m.rows(m.triangles) - m.rows(versions[k].triangles) <= room {
            room -= m.rows(m.triangles) - m.rows(versions[k].triangles);
            versions[k] = Version { triangles: m.triangles, ..Default::default() };
            continue;
        }
        for &bound in BOUNDS[..high].iter().rev() {
            let finer = m.within(bound, catalog, stream, shelf);
            let more = m.rows(finer.triangles).saturating_sub(m.rows(versions[k].triangles));
            if more > room {
                break;
            }
            room -= more;
            versions[k] = finer;
        }
    }
    let mut out = vec![];
    for (m, version) in models.iter().zip(versions).filter(|(_, v)| !v.runs.is_empty()) {
        let model = &catalog.models[m.slot];
        let pieces = version
            .runs
            .iter()
            .enumerate()
            .map(|(k, run)| {
                if run.is_empty() {
                    return [0; 3];
                }
                let solid = piece_indices(model, k, stream, None).is_some_and(|(drawn, _)| closed(&corners(drawn, stream)));
                let first = stream.traced.len() as u32;
                stream.traced.extend(run);
                [first, run.len() as u32, solid as u32]
            })
            .collect();
        out.push(Coarse { slot: m.slot as u32, error: version.error, pieces });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::{Bare, Drawer};
    use crate::visual::{Model, ModelVertex, Piece};
    use crate::{Vec3, vec2, vec3};

    #[test]
    fn models_that_do_not_fit_get_coarser_triangles_for_rays() {
        let mut stream = Stream::default();
        let mut catalog = Catalog::default();
        // A rolling ground of two pieces that share a border, a small slab, and
        // a sheet with more triangles than one tree takes.
        for (name, cells, size, starts) in [("ground", 96u32, 96f32, vec![0f32, 96.]), ("slab", 20, 2., vec![0.]), ("giant", 520, 520., vec![0.])] {
            let mut model = Model { source: name.into(), vertex_base: stream.vertices.len() as u32, ..Default::default() };
            for start in starts {
                let (base, first) = (stream.vertices.len() as u32, stream.indices.len());
                for z in 0..=cells {
                    for x in 0..=cells {
                        let at = vec2(start + x as f32 * size / cells as f32, z as f32 * size / cells as f32);
                        let y = if name == "ground" { (at.x * 0.13).sin() + (at.y * 0.17).cos() } else { 0. };
                        stream.vertices.push(ModelVertex::new(vec3(at.x, y, at.y), Vec3::Y, at));
                    }
                }
                for z in 0..cells {
                    for x in 0..cells {
                        let a = base + z * (cells + 1) + x;
                        stream.indices.extend([a, a + cells + 1, a + 1, a + 1, a + cells + 1, a + cells + 2]);
                    }
                }
                model.pieces.push(Piece::measure(&stream, first).unwrap());
            }
            model.vertex_count = stream.vertices.len() as u32 - model.vertex_base;
            catalog.models.push(model);
        }
        let found: Vec<Found> = (0..2).map(|slot| Found { slot, imported: true, pieces: vec![true; catalog.models[slot as usize].pieces.len()], placements: 1, looks: 1, scale: 1. }).collect();
        let drawn = stream.indices.clone();
        assert!(fit(&catalog, &mut stream, &found, 1 << 20, &Bare).is_empty() && stream.traced.is_empty());
        let giant = Found { slot: 2, imported: true, pieces: vec![true], placements: 1, looks: 1, scale: 1. };
        assert!(fit(&catalog, &mut stream, &[giant], 1 << 22, &Bare)[0].pieces[0][1] as usize / 3 <= MODEL_TRIANGLES);
        stream.traced.clear();

        let budget = 20_000;
        let coarse = fit(&catalog, &mut stream, &found, budget, &Bare);
        assert_eq!(stream.indices, drawn, "what is drawn stays");
        // The next cook takes the same from the shelf.
        let (drawer, first) = (Drawer::default(), (serde_json::to_string(&coarse).unwrap(), stream.traced.clone()));
        for reused in [false, true] {
            stream.traced.clear();
            let coarse = fit(&catalog, &mut stream, &found, budget, &drawer);
            assert!((serde_json::to_string(&coarse).unwrap(), stream.traced.clone()) == first);
            // Two bounds past a model's own limit are one, so the first takes some too.
            let (made, taken) = drawer.count();
            assert!((made == 0) == reused && taken > 0, "{made} made, {taken} taken");
        }
        let triangles = |slot: usize, coarse: Option<&Coarse>| -> usize {
            (0..catalog.models[slot].pieces.len()).map(|k| piece_indices(&catalog.models[slot], k, &stream, coarse).unwrap().0.len() / 3).sum()
        };
        let of = |slot: usize| coarse.iter().find(|c| c.slot as usize == slot);
        assert!(of(1).is_none(), "the small model fits as it is drawn");
        let ground = of(0).unwrap();
        assert!(ground.error > 0. && ground.error <= BOUNDS[BOUNDS.len() - 1]);
        assert!(triangles(0, None) == 36_864 && rows(triangles(0, Some(ground))) + rows(triangles(1, None)) + 2 * INSTANCE_ROWS <= budget);
        // The pieces still meet: each keeps every point of the border between them.
        for k in 0..2 {
            let run = piece_indices(&catalog.models[0], k, &stream, Some(ground)).unwrap();
            let border: std::collections::BTreeSet<u32> = run.0.iter().map(|&i| stream.vertices[i as usize].pos).filter(|p| p[0] == 96.).map(|p| p[2] as u32).collect();
            assert_eq!((border.len(), run.1), (97, Some(false)));
        }
        let mut bytes = vec![];
        stream.write(&mut bytes);
        assert_eq!(bytes.len(), stream.byte_len());
        assert_eq!(Stream::read(&bytes).unwrap().traced, stream.traced);
        bytes.truncate(bytes.len() - 4);
        assert!(Stream::read(&bytes).is_err());
    }
}
