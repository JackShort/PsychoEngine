//! Orthographic scenes share world poses and the portable UI atlas.
//! The same immutable sample drives rendering, picking and headless tests.
use super::*;
use glam::{Mat4, Quat, Vec2, Vec3};
use world::{Presentation, Project, State};
#[derive(Clone, Copy, Default, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    #[default]
    Xy,
    Xz,
}
impl Axis {
    fn direction(self) -> Vec3 {
        match self {
            Self::Xy => Vec3::Z,
            Self::Xz => Vec3::Y,
        }
    }
    fn up(self) -> Vec3 {
        match self {
            Self::Xy => Vec3::Y,
            Self::Xz => Vec3::NEG_Z,
        }
    }
    fn screen(self, p: Vec3) -> Vec2 {
        Vec2::new(p.x, -p.dot(self.up()))
    }
    fn plane(self, p: [f32; 2]) -> Vec2 {
        Vec2::new(p[0], if self == Self::Xy { -p[1] } else { p[1] })
    }
    pub fn hit(self, origin: Vec3, dir: Vec3) -> Option<Vec3> {
        let normal = self.direction();
        let distance = -normal.dot(origin) / normal.dot(dir);
        (distance.is_finite() && distance >= 0.).then(|| origin + dir * distance)
    }
}
fn middle() -> [f32; 2] {
    [0.5; 2]
}
fn first() -> u16 {
    1
}
fn unit() -> [f32; 2] {
    [1.; 2]
}
fn white() -> [f32; 4] {
    [1.; 4]
}
fn height() -> f32 {
    18.
}
fn ink() -> String {
    "#10141c".into()
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sprite {
    pub image: String,
    #[serde(default = "unit")]
    pub size: [f32; 2],
    #[serde(default = "middle")]
    pub anchor: [f32; 2],
    #[serde(default)]
    pub layer: i16,
    #[serde(default)]
    pub region: Option<[u32; 4]>,
    #[serde(default = "first")]
    pub frames: u16,
    #[serde(default)]
    pub fps: f32,
    #[serde(default)]
    pub flip: [bool; 2],
    #[serde(default = "white")]
    pub tint: [f32; 4],
    #[serde(default)]
    pub snap: Option<bool>,
    #[serde(default)]
    pub nearest: Option<bool>,
}
#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Tiles {
    pub image: String,
    pub cell: [u32; 2],
    pub columns: u16,
    /// One-based, in sheet order. Zero is the only empty tile.
    pub cells: Vec<u16>,
    #[serde(default)]
    pub layer: i16,
    #[serde(default)]
    pub origin: [f32; 2],
    #[serde(default = "unit")]
    pub size: [f32; 2],
}
#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Plane {
    #[serde(default)]
    pub axis: Axis,
    #[serde(default)]
    pub center: [f32; 2],
    #[serde(default = "height")]
    pub height: f32,
    #[serde(default)]
    pub follow: Option<String>,
    #[serde(default = "ink")]
    pub clear: String,
    #[serde(default)]
    pub snap: bool,
    #[serde(default)]
    pub nearest: bool,
    #[serde(default)]
    pub sort_y: bool,
    #[serde(default)]
    pub sprites: Map<String, Sprite>,
    #[serde(default)]
    pub tiles: Vec<Tiles>,
}
pub struct Item<'a> {
    pub id: Option<&'a str>,
    pub image: &'a str,
    pub layer: i16,
    pub depth: f32,
    pub source: Option<[u32; 4]>,
    pub anchor: Vec2,
    pub position: Vec2,
    pub size: Vec2,
    pub angle: f32,
    pub flip: [bool; 2],
    pub tint: Color,
    pub nearest: bool,
}
pub struct Batch<'a> {
    pub clip: [f32; 16],
    pub logical: Vec2,
    pub clear: Color,
    pub scale: f32,
    pub center: Vec2,
    pub items: Vec<Item<'a>>,
    pub hidden: usize,
    pub culled: usize,
}
impl Batch<'_> {
    pub fn report(&self) -> Value {
        let visible = self.items.iter().filter(|s| s.id.is_some()).count();
        json!({"projection":"orthographic","center":self.center.to_array(),"logicalPixelsPerUnit":self.scale,
          "visible":visible,"hidden":self.hidden,"culled":self.culled,"tiles":self.items.len()-visible,"draws":1,
          "sprites":self.items.iter().filter(|s|s.id.is_some()).take(256).map(|s|json!({"id":s.id,"layer":s.layer,"at":s.position.to_array(),"size":s.size.to_array(),"angle":s.angle,"source":s.source})).collect::<Vec<_>>(),"truncated":visible>256})
    }
}
fn extent(size: [f32; 2]) -> bool {
    size.into_iter().all(|d| (0.0001..=1e4).contains(&d))
}
fn coordinate(p: [f32; 2]) -> bool {
    p.into_iter().all(|x| x.is_finite() && x.abs() <= 1e6)
}
const MAX_SPRITES: usize = 65_536;
const MAX_TILE_LAYERS: usize = 256;

impl Plane {
    pub fn check(&self, images: &Fields) -> Result<()> {
        let max_edge = crate::package::MAX_IMAGE_EDGE;
        if !(0.01..=1e5).contains(&self.height)
            || !coordinate(self.center)
            || self.sprites.len() > MAX_SPRITES
            || self.tiles.len() > MAX_TILE_LAYERS
        {
            return Err(format!(
                "plane needs finite center, height 0.01–100000, at most {MAX_SPRITES} sprites and {MAX_TILE_LAYERS} tile layers"
            ));
        }
        if css::color(&self.clear)?[3] != 1. {
            return Err("plane clear must be opaque".into());
        }
        for (id, s) in &self.sprites {
            if !world::valid_id(id)
                || !images.contains_key(&s.image)
                || !extent(s.size)
                || !s
                    .anchor
                    .iter()
                    .chain(&s.tint)
                    .all(|x| (0.0..=1.).contains(x))
                || !(1..=4096).contains(&s.frames)
                || !(0.0..=240.).contains(&s.fps)
                || (s.frames > 1 && (s.region.is_none() || s.fps == 0.))
                || s.region.is_some_and(|[x, y, w, h]| {
                    x >= max_edge || y >= max_edge || w == 0 || w > max_edge || h == 0 || h > max_edge
                })
            {
                return Err(format!(
                    "invalid plane sprite {id} or missing image {}",
                    s.image
                ));
            }
        }
        let mut count = self.sprites.len() + 1;
        for grid in &self.tiles {
            let cols = grid.columns as usize;
            count += grid.cells.len();
            if !images.contains_key(&grid.image)
                || !extent(grid.size)
                || !coordinate(grid.origin)
                || !grid.cell.iter().all(|x| (1..=max_edge).contains(x))
                || cols == 0
                || grid.cells.is_empty()
                || !grid.cells.len().is_multiple_of(cols)
                || count > crate::draw::MAX_QUADS
            {
                return Err(format!(
                    "tile layer needs an image, positive cell and size, complete rows and at most {} combined quads including sprites and background",
                    crate::draw::MAX_QUADS
                ));
            }
        }
        Ok(())
    }
    pub fn check_sizes(&self, lookup: impl Fn(&str) -> Option<[u32; 2]>) -> Result<()> {
        for (id, item) in &self.sprites {
            let [w, h] = lookup(&item.image)
                .ok_or_else(|| format!("missing sprite image {}", item.image))?;
            if let Some([x, y, dx, dy]) = item.region
                && (x + dx * item.frames as u32 > w || y + dy > h)
            {
                return Err(format!(
                    "sprite {id} region or horizontal frame strip extends beyond its image"
                ));
            }
        }
        for grid in &self.tiles {
            let [w, h] =
                lookup(&grid.image).ok_or_else(|| format!("missing tile image {}", grid.image))?;
            let [dx, dy] = grid.cell;
            if w % dx != 0
                || h % dy != 0
                || grid
                    .cells
                    .iter()
                    .any(|v| u32::from(*v) > (w / dx) * (h / dy))
            {
                return Err(format!(
                    "sheet {} needs whole tiles and in-range indices",
                    grid.image
                ));
            }
        }
        Ok(())
    }
    pub fn check_project(&self, p: &Project) -> Result<()> {
        if p.game.play.as_ref().is_none_or(|v| v.levels.is_some()) || p.game.gpu.is_some() {
            return Err("planar rendering requires a scripted scene without 3D postprocessing or streamed 3D levels".into());
        }
        for id in self.sprites.keys().chain(&self.follow) {
            let e = p
                .by_id(id)
                .ok_or_else(|| format!("unknown sprite or camera anchor {id}"))?;
            if e.parent.is_some() {
                return Err(format!("plane needs a root transform for {id}"));
            }
        }
        Ok(())
    }
    pub fn sample<'a>(
        &'a self,
        project: &Project,
        state: &State,
        alpha: f32,
        view: &Viewport,
        images: &Map<String, package::Image>,
    ) -> Result<Batch<'a>> {
        view.validate()?;
        let alpha = alpha.clamp(0., 1.);
        if !alpha.is_finite() {
            return Err("invalid interpolation".into());
        }
        let pose = |id: &str| -> Result<Presentation> {
            if let Some(sample) = state.presentation(id, alpha) {
                return Ok(sample);
            }
            let authored = &project
                .by_id(id)
                .ok_or_else(|| format!("missing planar entity {id}"))?
                .components
                .transform;
            Ok(Presentation {
                translation: authored.translation,
                rotation: authored.rotation,
                scale: authored.scale,
                ..Default::default()
            })
        };
        let mut center = self.axis.plane(self.center);
        if let Some(id) = &self.follow {
            center += self.axis.screen(Vec3::from_array(pose(id)?.translation));
        }
        let logical = Vec2::from_array(view.logical());
        let scale = logical.y / self.height;
        let ratio = view.scale * view.pixel_ratio;
        let snap = |x: Vec2| (x * ratio).round() / ratio;
        let mut offset = logical * 0.5 - center * scale;
        if self.snap {
            offset = snap(offset);
            center = (logical * 0.5 - offset) / scale
        }
        let point = Vec3::X * center.x - self.axis.up() * center.y;
        let half = logical * 0.5 / scale;
        let clip = Mat4::orthographic_rh(-half.x, half.x, -half.y, half.y, 0., 32768.)
            * Mat4::look_to_rh(
                point + self.axis.direction() * 16384.,
                -self.axis.direction(),
                self.axis.up(),
            );
        let mut items = Vec::new();
        let mut hidden = 0;
        let mut culled = 0;
        for grid in &self.tiles {
            let [dx, dy] = grid.cell;
            let sheet = images.get(&grid.image).ok_or("missing tile atlas")?.size[0] / dx;
            let origin = self.axis.plane(grid.origin) * scale + offset;
            let cell = Vec2::from_array(grid.size) * scale;
            let cols = usize::from(grid.columns);
            for (i, &tile) in grid.cells.iter().enumerate() {
                if tile == 0 {
                    continue;
                }
                let p = origin + cell * Vec2::new((i % cols) as f32, (i / cols) as f32);
                let q = p + cell;
                if p.cmpge(logical).any() || q.cmple(Vec2::ZERO).any() {
                    continue;
                }
                let (p, q) = if self.snap {
                    (snap(p), snap(q))
                } else {
                    (p, q)
                };
                if p.cmpge(q).any() {
                    continue;
                }
                let k = u32::from(tile) - 1;
                items.push(Item {
                    id: None,
                    image: &grid.image,
                    layer: grid.layer,
                    depth: f32::NEG_INFINITY,
                    source: Some([k % sheet * dx, k / sheet * dy, dx, dy]),
                    anchor: Vec2::ZERO,
                    position: p,
                    size: q - p,
                    angle: 0.,
                    flip: [false; 2],
                    tint: white(),
                    nearest: self.nearest,
                });
            }
        }
        let seconds = (state.tick as f64 + f64::from(alpha) - 1.).max(0.) / 60.;
        for (id, s) in &self.sprites {
            let actor = pose(id)?;
            if !actor.visible || actor.opacity <= 0. {
                hidden += 1;
                continue;
            }
            let v = Vec2::from_array(s.anchor);
            let mut p = self.axis.screen(Vec3::from_array(actor.translation)) * scale + offset;
            let factors = Vec2::new(
                actor.scale[0],
                actor.scale[if self.axis == Axis::Xy { 1 } else { 2 }],
            );
            let size = Vec2::from_array(s.size) * factors.abs() * scale;
            let right = self.axis.screen(Quat::from_array(actor.rotation) * Vec3::X);
            let angle = right.y.atan2(right.x);
            if s.snap.unwrap_or(self.snap) {
                p = if angle.abs() < 0.0001 {
                    snap(p - v * size) + v * size
                } else {
                    snap(p)
                };
            }
            let radius = Vec2::splat(size.length());
            if (p - radius).cmpge(logical).any() || (p + radius).cmple(Vec2::ZERO).any() {
                culled += 1;
                continue;
            }
            let mut tint = s.tint;
            for (c, t) in tint.iter_mut().zip(actor.tint) {
                *c *= t
            }
            tint[3] *= actor.opacity;
            let source = s.region.map(|[x, y, w, h]| {
                let frame = (seconds * f64::from(s.fps)) as u64 % u64::from(s.frames);
                [x + frame as u32 * w, y, w, h]
            });
            items.push(Item {
                id: Some(id),
                image: &s.image,
                layer: s.layer,
                depth: if self.sort_y { p.y } else { 0. },
                source,
                anchor: v,
                position: p,
                size,
                angle,
                flip: [s.flip[0] ^ (factors.x < 0.), s.flip[1] ^ (factors.y < 0.)],
                tint,
                nearest: s.nearest.unwrap_or(self.nearest),
            });
        }
        items.sort_by(|a, b| {
            a.layer
                .cmp(&b.layer)
                .then_with(|| a.depth.total_cmp(&b.depth))
        });
        Ok(Batch {
            clip: clip.to_cols_array(),
            logical,
            center: self.axis.plane(center.to_array()),
            scale,
            clear: css::color(&self.clear)?,
            items,
            hidden,
            culled,
        })
    }
}
