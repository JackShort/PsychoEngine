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
        let tile = &self.0[slot as usize];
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
                (upper + (lower - upper) * f.y).round().clamp(0., 255.) as u8
            })
        };
        (channel(&tile.color), channel(&tile.response))
    }
}
