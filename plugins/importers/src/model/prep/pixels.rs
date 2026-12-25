use super::*;

pub(super) struct Maps(Vec<material::Tile>);
impl Maps {
    pub(super) fn read(maps: &[Vec<u8>], edge: u32) -> Result<Self> {
        maps.iter()
            .map(|raw| {
                let tiles = material::parse(raw).map_err(anyhow::Error::msg)?;
                tiles
                    .iter()
                    .find(|t| t.edge == edge)
                    .context("missing texture level")?
                    .decode()
                    .map_err(anyhow::Error::msg)
            })
            .collect::<Result<Vec<_>>>()
            .map(Self)
    }
    pub(super) fn average(&self, index: u32) -> [f32; 3] {
        maps::average(&self.0[index as usize].color, true)
    }
    /// Bilinear repeat sampling matches the WebGPU material atlas.
    pub(super) fn sample(&self, index: Option<u32>, uv: Vec2) -> ([u8; 4], [u8; 4]) {
        let Some(slot) = index else {
            return ([255; 4], [128, 128, 255, 255]);
        };
        let (color, response) = filtered(&self.0[slot as usize], uv);
        let bytes = |c: [f32; 4]| c.map(|x| (x * 255.).round().clamp(0., 255.) as u8);
        (bytes(color), bytes(response))
    }
}
/// Colour and response at a place of a texture that repeats, 0 to 1.
pub(super) fn filtered(tile: &material::Tile, uv: Vec2) -> ([f32; 4], [f32; 4]) {
    let n = tile.edge as i32;
    let p = (uv - uv.floor()) * n as f32 - Vec2::splat(0.5);
    let f = p - p.floor();
    let x = p.x.floor() as i32;
    let y = p.y.floor() as i32;
    let at = |i: i32, j: i32| (i.rem_euclid(n) + n * j.rem_euclid(n)) as usize * 4;
    let indices = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
    let channel = |src: &[u8]| {
        std::array::from_fn(|i| {
            let [a, b, c, d] = indices.map(|k| src[k + i] as f32);
            let upper = a + (b - a) * f.x;
            let lower = c + (d - c) * f.x;
            (upper + (lower - upper) * f.y) / 255.
        })
    };
    (channel(&tile.color), channel(&tile.response))
}
/// The largest tile of a texture, and smaller copies of it down to one texel.
pub(super) fn every(raw: &[u8]) -> Result<Vec<material::Tile>> {
    let tiles = material::parse(raw).map_err(anyhow::Error::msg)?;
    let mut tile = tiles.iter().max_by_key(|t| t.edge).context("empty texture")?.decode().map_err(anyhow::Error::msg)?;
    let mut out = vec![];
    while tile.edge > 1 {
        let n = tile.edge as usize;
        let (mut color, mut response) = (tile.color.clone(), tile.response.clone());
        material::downsample(&mut color, n, true);
        material::downsample(&mut response, n, false);
        let next = material::Tile { slot: 0, edge: tile.edge / 2, flags: tile.flags, color, response };
        out.push(std::mem::replace(&mut tile, next));
    }
    out.push(tile);
    Ok(out)
}
