//! Put levels of detail that were made elsewhere into a finished model. The
//! coarsest becomes the stream that is always there, and the others follow the
//! finest on the detail page. Rig, clips and textures stay as they are.
use super::*;
use art::visual::{ModelVertex, MorphSpan, Step};
use image::RgbaImage;

/// A piece of a level.
#[derive(Clone, Debug, Default)]
pub struct Low {
    pub vertices: Vec<ModelVertex>,
    pub indices: Vec<u32>,
    /// For each vertex, the one of the finest level that it is nearest to, by
    /// its place in that stream. Blend shapes come from there.
    pub from: Vec<u32>,
    /// Its texture coordinates belong to this one of the level's own sheets,
    /// and not to the maps that the piece wears at the finest level.
    pub sheet: Option<usize>,
    /// Instead of a sheet, a material without maps, for a mesh that has its
    /// colours in its vertices.
    pub finish: Option<Finish>,
}
impl Low {
    /// What it wears in place of `old`. `sheets` has a material for each sheet
    /// of the level.
    fn wears(&self, sheets: &[Finish], old: &Finish) -> Result<Option<Finish>> {
        let Some(sheet) = self.sheet else { return Ok(self.finish.as_ref().map(|f| f.over(old))) };
        Ok(Some(sheets.get(sheet).context("a mesh names a sheet that its level does not have")?.over(old)))
    }
}
/// Maps for one level alone. Four bytes for each texel, row by row.
#[derive(Clone, Debug, Default)]
pub struct Sheet {
    /// Texels along each side: 512, 1024 or 2048.
    pub edge: u32,
    /// Colour as it is stored, which the player squares.
    pub color: Vec<u8>,
    /// The normal, X in red and Y up the image in green, 128 for zero.
    pub normal: Vec<u8>,
    /// Open sky in red, roughness in green, metal in blue.
    pub response: Vec<u8>,
    /// Emitted light, stored as the colour is, and what it is times.
    pub glow: Option<(Vec<u8>, f32)>,
}
#[derive(Clone, Debug, Default)]
pub struct Level {
    /// Pixels across the model below which this level will do.
    pub below: f32,
    /// One for each piece of the model. A piece without a new form keeps the
    /// coarse one that it has.
    pub pieces: Vec<Option<Low>>,
    pub sheets: Vec<Sheet>,
}
impl Sheet {
    /// The layers of the model, and what a piece wears with them.
    fn layers(&self) -> Result<(Vec<Vec<u8>>, Finish)> {
        let picture = |bytes: &Vec<u8>| RgbaImage::from_raw(self.edge, self.edge, bytes.clone()).context("a sheet needs four bytes for each texel");
        let options = json!({"roughness":1.,"metallic":1.,"textureEdge":self.edge});
        let color = picture(&self.color)?;
        let average = maps::average(color.as_raw(), true);
        let sheet = surfaces::Maps { color: Some(color), normal: Some(picture(&self.normal)?), orm: Some(picture(&self.response)?), ..Default::default() };
        let mut layers = vec![sheet.encode(0, material::MODEL, &options)?];
        let mut finish = Finish { texture: Some(0), roughness: 1., metallic: 1., average, ..Finish::default() };
        if let Some((glow, times)) = &self.glow {
            let glow = picture(glow)?;
            finish.emissive_average = Some(maps::average(glow.as_raw(), false));
            finish.emissive_map = Some(1);
            finish.glow = [*times; 3];
            layers.push(surfaces::Maps { color: Some(glow), ..Default::default() }.encode(0, material::MODEL, &options)?);
        }
        Ok((layers, finish))
    }
}

/// The finest stream of a model, and the indices of each piece in it.
pub fn finest(model: &Imported) -> (&Stream, Vec<&[u32]>) {
    let list: Vec<_> = (0..model.model.pieces.len()).map(|i| geometry(model, true, i).1).collect();
    (if model.model.detail.is_some() { &model.detail } else { &model.stream }, list)
}

/// The file with these levels in place of its own, from fine to coarse, after
/// the finest, which stays.
pub fn with_levels(asset: &Asset, bytes: &[u8], levels: &[Level]) -> Result<Vec<u8>> {
    let mut package = decode(asset, bytes)?;
    replace(&mut package.imported, levels)?;
    wear(&mut package, levels)?;
    package.encode()
}
/// Give the levels their own maps, in place of those that older levels had.
fn wear(package: &mut Package, levels: &[Level]) -> Result<()> {
    let pieces = &mut package.imported.model.pieces;
    drop_unused(&mut package.maps, pieces)?;
    for (at, level) in levels.iter().enumerate() {
        let wears = add(&mut package.maps, &level.sheets)?;
        for (piece, low) in pieces.iter_mut().zip(&level.pieces) {
            // Blend shapes keep the finest vertices on the middle levels, and
            // so the texture coordinates of those.
            let shaped = piece.detail_morph.is_some() && at + 1 < levels.len();
            let Some(low) = low else { continue };
            if let Some(finish) = low.wears(&wears, &piece.material)? {
                ensure!(!shaped, "a middle level of a part with blend shapes cannot have maps of its own");
                piece.level_materials.resize(levels.len(), None);
                piece.level_materials[at] = Some(finish);
            }
        }
    }
    let model = &package.imported.model;
    model.validate_for(&package.imported.stream, true).map_err(anyhow::Error::msg)
}
/// Add the layers of sheets, and say what a piece wears with each sheet.
fn add(maps: &mut Vec<Vec<u8>>, sheets: &[Sheet]) -> Result<Vec<Finish>> {
    let one = |sheet: &Sheet| -> Result<Finish> {
        let (layers, mut finish) = sheet.layers()?;
        let first = maps.len() as u32;
        ensure!(maps.len() + layers.len() <= MAX_TEXTURES, "with maps of its own the model exceeds {MAX_TEXTURES} unique material layers");
        maps.extend(layers);
        finish.layers_mut().for_each(|l| *l += first);
        Ok(finish)
    };
    sheets.iter().map(one).collect()
}
/// Remove the layers that no piece reads.
fn drop_unused(maps: &mut Vec<Vec<u8>>, pieces: &mut [Piece]) -> Result<()> {
    let used: BTreeSet<u32> = pieces.iter().flat_map(Piece::materials).flat_map(Finish::layers).collect();
    let new: BTreeMap<u32, u32> = used.iter().copied().zip(0..).collect();
    let mut at = 0..;
    maps.retain(|_| at.next().is_some_and(|i| used.contains(&i)));
    for layer in pieces.iter_mut().flat_map(Piece::materials_mut).flat_map(Finish::layers_mut) {
        *layer = *new.get(layer).context("unknown source material")?;
    }
    Ok(())
}

/// Write a piece into the stream that is always there. `from` names the vertex
/// of `source` that the blend shapes of each come from.
fn lay(stream: &mut Stream, piece: &mut Piece, vertices: &[ModelVertex], indices: &[u32], span: Option<MorphSpan>, source: &Stream, from: &[u32]) {
    let (base, start) = (stream.vertices.len() as u32, stream.deltas.len() as u32);
    piece.first = stream.indices.len() as u32;
    piece.count = indices.len() as u32;
    stream.vertices.extend(vertices);
    stream.indices.extend(indices.iter().map(|v| v + base));
    piece.morph = span.map(|span| {
        for t in 0..span.scales.len() {
            stream.deltas.extend(from.iter().map(|&v| span.delta(source, t, v)));
        }
        MorphSpan { vertex: base, vertices: from.len() as u32, first: start, scales: span.scales, blocks: vec![], ends: vec![] }
    });
    for v in vertices {
        for k in 0..3 {
            piece.min[k] = piece.min[k].min(v.pos[k]);
            piece.max[k] = piece.max[k].max(v.pos[k]);
        }
    }
}
/// The same with vertices of another stream as they are.
fn copy(stream: &mut Stream, piece: &mut Piece, source: &Stream, indices: &[u32], span: Option<MorphSpan>) {
    let (mut own, mut new) = (vec![], BTreeMap::new());
    let local: Vec<u32> = indices.iter().map(|&v| *new.entry(v).or_insert_with(|| { own.push(v); own.len() as u32 - 1 })).collect();
    let vertices: Vec<ModelVertex> = own.iter().map(|&v| source.vertices[v as usize]).collect();
    lay(stream, piece, &vertices, &local, span, source, &own);
}

/// The file with one of its levels alone, which is drawn at every distance.
/// Number 0 is the finest.
pub fn only(asset: &Asset, bytes: &[u8], level: usize) -> Result<Vec<u8>> {
    let mut package = decode(asset, bytes)?;
    let im = &mut package.imported;
    let last = if im.model.detail.is_some() { im.model.steps.len() + 1 } else { 0 };
    ensure!(level <= last, "the model has {} levels, numbered from 0", last + 1);
    if level < last {
        let mut stream = Stream { keys: std::mem::take(&mut im.stream.keys), ..Stream::default() };
        for i in 0..im.model.pieces.len() {
            let [first, count] = im.model.range(level as u8, i);
            let span = im.model.pieces[i].detail_morph.clone();
            copy(&mut stream, &mut im.model.pieces[i], &im.detail, &im.detail.indices[first as usize..][..count as usize], span);
        }
        im.stream = stream;
    }
    for p in &mut im.model.pieces {
        p.material = p.material_at(level).clone();
        p.level_materials.clear();
    }
    im.detail = Stream::default();
    im.model.detail = None;
    im.model.steps.clear();
    im.model.pieces.iter_mut().for_each(|p| p.detail_morph = None);
    im.compact_morphs().map_err(anyhow::Error::msg)?;
    im.stream.validate_for(true).map_err(anyhow::Error::msg)?;
    im.model.validate_for(&im.stream, true).map_err(anyhow::Error::msg)?;
    drop_unused(&mut package.maps, &mut package.imported.model.pieces)?;
    package.encode()
}

/// A model of one level with these meshes and maps in place of its own. Rig,
/// clips and blend shapes stay.
pub fn worn(asset: &Asset, bytes: &[u8], level: &Level) -> Result<Vec<u8>> {
    let mut package = decode(asset, bytes)?;
    let im = &mut package.imported;
    ensure!(im.model.detail.is_none() && level.pieces.len() == im.model.pieces.len(), "only a model of one level can change all that it wears");
    let old = std::mem::take(&mut im.stream);
    let mut new = Stream::default();
    for (piece, low) in im.model.pieces.iter_mut().zip(&level.pieces) {
        let (indices, span) = (&old.indices[piece.first as usize..][..piece.count as usize], piece.morph.clone());
        match low {
            Some(low) => lay(&mut new, piece, &low.vertices, &low.indices, span, &old, &low.from),
            None => copy(&mut new, piece, &old, indices, span),
        }
    }
    im.stream = Stream { keys: old.keys, ..new };
    let wears = add(&mut package.maps, &level.sheets)?;
    for (piece, low) in im.model.pieces.iter_mut().zip(&level.pieces) {
        let Some(low) = low else { continue };
        if let Some(finish) = low.wears(&wears, &piece.material)? {
            piece.material = finish;
        }
    }
    im.compact_morphs().map_err(anyhow::Error::msg)?;
    im.stream.validate_for(true).map_err(anyhow::Error::msg)?;
    im.model.validate_for(&im.stream, true).map_err(anyhow::Error::msg)?;
    drop_unused(&mut package.maps, &mut package.imported.model.pieces)?;
    package.encode()
}

fn replace(im: &mut Imported, levels: &[Level]) -> Result<()> {
    let Some((last, middle)) = levels.split_last() else { bail!("give at least one level") };
    ensure!(levels.iter().all(|l| l.pieces.len() == im.model.pieces.len()), "every level must cover every piece");
    let old = Stream { vertices: im.stream.vertices.clone(), indices: im.stream.indices.clone(), deltas: im.stream.deltas.clone(), ..Stream::default() };
    let before: Vec<(u32, u32, Option<MorphSpan>)> = im.model.pieces.iter().map(|p| (p.first, p.count, p.morph.clone())).collect();
    if im.model.detail.is_none() {
        // The only level becomes the finest of several.
        im.detail = Stream { vertices: old.vertices.clone(), indices: vec![], deltas: old.deltas.clone(), ..Stream::default() };
        let mut ranges = vec![];
        for p in &mut im.model.pieces {
            ranges.push([im.detail.indices.len() as u32, p.count]);
            im.detail.indices.extend(&old.indices[p.first as usize..][..p.count as usize]);
            p.detail_morph = p.morph.clone();
        }
        im.model.detail = Some(Detail { page: 0, threshold: 1., ranges });
    } else {
        let end = im.model.detail.iter().flat_map(|d| &d.ranges).map(|r| r[0] + r[1]).max().unwrap_or(0);
        if !im.model.steps.is_empty() {
            im.detail.indices.truncate(end as usize);
            let used = im.detail.indices.iter().max().map_or(0, |&i| i as usize + 1);
            let shapes = im.model.pieces.iter().filter_map(|p| p.detail_morph.as_ref()).map(|m| (m.vertex + m.vertices) as usize).max().unwrap_or(0);
            im.detail.vertices.truncate(used.max(shapes));
        }
    }
    let ranges = im.model.detail.as_ref().map(|d| d.ranges.clone()).unwrap_or_default();
    im.model.steps.clear();
    im.model.pieces.iter_mut().for_each(|p| p.level_materials.clear());
    for level in middle {
        let mut own = vec![];
        for (i, low) in level.pieces.iter().enumerate() {
            let first = im.detail.indices.len();
            match low {
                Some(low) if im.model.pieces[i].detail_morph.is_none() => {
                    let base = im.detail.vertices.len() as u32;
                    im.detail.vertices.extend(&low.vertices);
                    im.detail.indices.extend(low.indices.iter().map(|v| v + base));
                    let piece = &mut im.model.pieces[i];
                    for v in &low.vertices {
                        for k in 0..3 {
                            piece.min[k] = piece.min[k].min(v.pos[k]);
                            piece.max[k] = piece.max[k].max(v.pos[k]);
                        }
                    }
                }
                // Blend shapes belong to the vertices of the finest level.
                Some(low) => {
                    let flat = low.indices.chunks_exact(3).map(|t| [0, 1, 2].map(|k| low.from[t[k] as usize]));
                    let mut some: Vec<u32> = flat.filter(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0]).flatten().collect();
                    if some.is_empty() {
                        some = low.from.iter().copied().cycle().take(3).collect();
                    }
                    let piece = &mut im.model.pieces[i];
                    for &v in &some {
                        if let Some(vert) = im.detail.vertices.get(v as usize) {
                            for k in 0..3 {
                                piece.min[k] = piece.min[k].min(vert.pos[k]);
                                piece.max[k] = piece.max[k].max(vert.pos[k]);
                            }
                        }
                    }
                    im.detail.indices.extend(some);
                }
                None => im.detail.indices.extend_from_within(ranges[i][0] as usize..(ranges[i][0] + ranges[i][1]) as usize),
            }
            own.push([first as u32, (im.detail.indices.len() - first) as u32]);
        }
        im.model.steps.push(Step { below: level.below.clamp(1., 8192.), ranges: own });
    }
    let keys = std::mem::take(&mut im.stream.keys);
    im.stream = Stream { keys, ..Stream::default() };
    for (i, low) in last.pieces.iter().enumerate() {
        let piece = &mut im.model.pieces[i];
        match low {
            Some(low) => {
                let span = piece.detail_morph.clone();
                lay(&mut im.stream, piece, &low.vertices, &low.indices, span, &im.detail, &low.from);
            }
            None => {
                let (first, count, span) = &before[i];
                copy(&mut im.stream, piece, &old, &old.indices[*first as usize..][..*count as usize], span.clone());
            }
        }
    }
    if let Some(detail) = &mut im.model.detail {
        detail.threshold = last.below.clamp(1., 8192.);
    }
    // Two levels may be good to the same size. The coarser one then wins.
    let mut above = im.model.detail.as_ref().map_or(1., |d| d.threshold);
    for step in im.model.steps.iter_mut().rev() {
        step.below = step.below.max(above.next_up());
        above = step.below;
    }
    // Several may be good to any size, and there is a largest.
    let mut most = 8192f32;
    for below in im.model.steps.iter_mut().map(|s| &mut s.below).chain(im.model.detail.iter_mut().map(|d| &mut d.threshold)) {
        *below = below.min(most);
        most = below.next_down();
    }
    im.compact_morphs().map_err(anyhow::Error::msg)?;
    im.stream.validate_for(true).map_err(anyhow::Error::msg)?;
    im.detail.validate_for(true).map_err(anyhow::Error::msg)?;
    im.model.validate_detail_for(&im.detail, true).map_err(anyhow::Error::msg)?;
    im.model.validate_for(&im.stream, true).map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vert(pos: [f32; 3]) -> ModelVertex {
        ModelVertex {
            pos,
            normal: [0, 127, 0, 0],
            color: [255; 4],
            joints: [0; 4],
            uv: [0., 0.],
            weights: [255, 0, 0, 0],
            tangent: [127, 0, 0, 127],
        }
    }

    #[test]
    fn middle_level_extends_piece_culling_bounds() {
        let fine_verts = vec![vert([0., 0., 0.]), vert([1., 0., 0.]), vert([0., 1., 0.])];
        let mut im = Imported {
            model: Model {
                pieces: vec![Piece {
                    first: 0,
                    count: 3,
                    min: [0., 0., 0.],
                    max: [1., 1., 0.],
                    ..Piece::default()
                }],
                ..Model::default()
            },
            stream: Stream {
                vertices: fine_verts,
                indices: vec![0, 1, 2],
                ..Stream::default()
            },
            ..Imported::default()
        };
        let middle_verts = vec![
            vert([-0.5, -0.25, -0.1]),
            vert([1.75, 0.25, 0.4]),
            vert([0.5, 1.5, 1.25]),
        ];
        let coarse_verts = vec![vert([0.1, 0.1, 0.]), vert([0.9, 0.1, 0.]), vert([0.5, 0.9, 0.])];
        let levels = vec![
            Level {
                below: 200.,
                pieces: vec![Some(Low {
                    vertices: middle_verts.clone(),
                    indices: vec![0, 1, 2],
                    from: vec![0, 1, 2],
                    sheet: None,
                    finish: None,
                })],
                sheets: vec![],
            },
            Level {
                below: 64.,
                pieces: vec![Some(Low {
                    vertices: coarse_verts,
                    indices: vec![0, 1, 2],
                    from: vec![0, 1, 2],
                    sheet: None,
                    finish: None,
                })],
                sheets: vec![],
            },
        ];
        replace(&mut im, &levels).unwrap();
        let piece = &im.model.pieces[0];
        assert_eq!(piece.min, [-0.5, -0.25, -0.1]);
        assert_eq!(piece.max, [1.75, 1.5, 1.25]);
        // Zero culling-bound overshoot across finest (detail 0), middle step (detail 1), and coarsest (base stream).
        let checks = [
            (0u8, &im.detail, im.model.range(0, 0)),
            (1u8, &im.detail, im.model.range(1, 0)),
            (2u8, &im.stream, [piece.first, piece.count]),
        ];
        for (level_idx, stream, [first, count]) in checks {
            for &idx in &stream.indices[first as usize..(first + count) as usize] {
                let p = stream.vertices[idx as usize].pos;
                for k in 0..3 {
                    assert!(
                        p[k] >= piece.min[k] && p[k] <= piece.max[k],
                        "level {level_idx} vertex {idx} axis {k} overshot bounds: {p:?} vs {:?}..{:?}",
                        piece.min,
                        piece.max
                    );
                }
            }
        }
    }
}
