//! What a stored model shows at any place, as a baker reads it, and the sheet
//! that baked maps become.
use crate::kernel::{
    bake::{Baked, Look, Map},
    finish::ray::{self, Scene},
    mesh::Mesh,
};
use anyhow::Result;
use art::visual::{Finish, Imported, Piece};
use glam::Vec3;
use pe_importers::model::pipeline::prep::{Textures, levels::Sheet};
use world::{Asset, shading::Family};

/// Why a piece cannot have its maps from a baker.
pub fn bound(p: &Piece) -> Option<&'static str> {
    let m = &p.material;
    match () {
        () if m.blend || m.cutoff > 0. || m.shading.is_some_and(|s| s.transmission() > 0.) => Some("light passes through it"),
        () if m.material_ref.is_some() => Some("it wears a material of the project"),
        () if m.wind.is_some() => Some("wind moves it"),
        () if p.tress.is_some() => Some("it is hair"),
        () if m.shading.is_some_and(|s| s.family == Family::Eye) => Some("it is an eye"),
        () if m.layer_map.is_some() => Some("it has a second layer"),
        () if m.stretched_map.is_some() || m.compressed_map.is_some() => Some("it has wrinkles"),
        () => None,
    }
}

/// Whether light passes through a piece and nothing else keeps it from having
/// its maps from a baker.
pub fn clear(p: &Piece) -> bool {
    let m = &p.material;
    let plain = m.cutoff <= 0. && m.material_ref.is_none() && m.wind.is_none() && p.tress.is_none() && m.layer_map.is_none();
    plain && (m.blend || m.shading.is_some_and(|s| s.transmission() > 0.))
}
/// All that light does not pass through, to look for behind glass.
pub struct Behind {
    scene: Scene,
    /// The triangle of the mesh that each one is.
    of: Vec<u32>,
    lift: f32,
}
impl Behind {
    pub fn new(mesh: &Mesh, solid: impl Fn(u32) -> bool) -> Self {
        let of: Vec<u32> = (0..mesh.triangles.len() as u32).filter(|&t| solid(mesh.material(t as usize))).collect();
        let scene = Scene::new(&of.iter().map(|&t| mesh.triangles[t as usize].map(|i| mesh.positions[i as usize])).collect::<Vec<_>>());
        Self { scene, of, lift: mesh.bounds().map_or(1., |b| b.size().length()) as f32 * 1e-5 }
    }
    /// The triangle that a look from `p` meets, where, and how far off.
    fn look(&self, p: Vec3, way: Vec3) -> Option<(usize, [f32; 2], f32)> {
        self.scene.first(p + way * self.lift, way, f32::INFINITY, |_, _| true).map(|h| (self.of[h.triangle as usize] as usize, h.at, h.distance))
    }
    /// How much of what one sees through a triangle is something. None for one
    /// that hardly shows from outside, such as the inner side of a pane.
    pub fn backs(&self, mesh: &Mesh, t: usize) -> Option<f32> {
        let [a, b, c] = mesh.corners(t).map(|p| p.as_vec3());
        let (p, n) = ((a + b + c) / 3., mesh.cross(t).normalize_or_zero().as_vec3());
        (self.open(p, n) > 0.5).then(|| 1. - self.open(p, -n))
    }
    /// How much of the sky a place sees.
    fn open(&self, p: Vec3, n: Vec3) -> f32 {
        ray::open(&self.scene, &[(p, n)], 24, self.lift * 1e9, self.lift)[0]
    }
}

/// The materials of a model, which its triangles name by piece.
pub struct Skin {
    list: Vec<Finish>,
    textures: Option<Textures>,
}
impl Skin {
    pub fn read(asset: &Asset, bytes: &[u8], model: &Imported, level: usize) -> Result<Self> {
        Ok(Self { list: model.model.pieces.iter().map(|p| p.material_at(level).clone()).collect(), textures: Textures::read(asset, bytes)? })
    }
    /// For a mesh that has nothing but the colours of its vertices.
    pub fn plain() -> Self {
        Self { list: vec![], textures: None }
    }
    pub fn is_plain(&self) -> bool {
        self.list.is_empty()
    }
    /// The brightest light that any of these materials gives, which white
    /// stands for in a map.
    pub fn bright(&self, some: impl Iterator<Item = u32>) -> f32 {
        some.filter_map(|k| self.list.get(k as usize)).flat_map(|m| m.glow).fold(0., f32::max)
    }
    /// What each triangle shows, as the player reads its material.
    pub fn paint<'a>(&'a self, mesh: &'a Mesh, bright: f32) -> impl Fn(usize, [f32; 2], f32) -> Look + Sync + 'a {
        // How many copies of a texture lie on a metre.
        let dense: Vec<f32> = (0..mesh.triangles.len())
            .map(|t| {
                let Some(uv) = mesh.uvs.first() else { return 0. };
                let [a, b, c] = mesh.triangles[t].map(|i| uv.at[i as usize]);
                ((b - a).perp_dot(c - a).abs() / (mesh.cross(t).length() as f32).max(1e-12)).sqrt()
            })
            .collect();
        let none = Finish::default();
        move |t, at, span| {
            let m = self.list.get(mesh.material(t) as usize).unwrap_or(&none);
            let tri = mesh.triangles[t].map(|i| i as usize);
            let w = [1. - at[0] - at[1], at[0], at[1]];
            let tint = if mesh.colors.is_empty() { Vec3::ONE } else { (0..3).map(|k| Vec3::from_slice(&mesh.colors[tri[k]][..3]) * w[k]).sum() };
            let mut out = Look {
                color: Vec3::from_slice(&m.color[..3]) * tint * tint,
                rough: m.roughness,
                metal: m.metallic,
                glow: Vec3::from_array(m.glow) / bright.max(1e-6),
                ..Look::default()
            };
            let (Some(maps), Some(uv)) = (&self.textures, mesh.uvs.first()) else { return out };
            let uv = (uv.at[tri[0]] * w[0] + uv.at[tri[1]] * w[1] + uv.at[tri[2]] * w[2]) * m.repeat;
            let read = |slot: Option<u32>| slot.map(|s| maps.at(s, uv.to_array(), span * dense[t] * m.repeat));
            let square = |c: [f32; 4]| Vec3::new(c[0] * c[0], c[1] * c[1], c[2] * c[2]);
            if let Some((color, response)) = read(m.texture) {
                out.color *= square(color);
                out.tilt = [response[0], response[1]].map(|x| (x * 255. - 128.) / 127.);
                out.rough *= response[2];
                out.metal *= response[3];
            }
            if let Some((color, _)) = read(m.emissive_map) {
                out.glow *= square(color);
            }
            // Skin keeps something else there.
            if let Some((color, _)) = read(m.relief_map.filter(|_| m.shading.is_none_or(|s| s.family != Family::Skin))) {
                out.open = color[0] * color[0];
            }
            out
        }
    }
    /// The same for a surface that takes the place of glass: what lies behind
    /// it shows through, in the little light that comes in there.
    pub fn glazed<'a>(&'a self, mesh: &'a Mesh, bright: f32, behind: &'a Behind) -> impl Fn(usize, [f32; 2], f32) -> Look + Sync + 'a {
        let paint = self.paint(mesh, bright);
        let none = Finish::default();
        move |t, at, span| {
            let mut own = paint(t, at, span);
            let m = self.list.get(mesh.material(t) as usize).unwrap_or(&none);
            let through = m.shading.map_or(0., |s| s.transmission()).max(if m.blend { 1. - m.color[3] } else { 0. });
            if through <= 0. {
                return own;
            }
            let place = |t: usize, at: [f32; 2]| {
                let [a, b, c] = mesh.corners(t).map(|p| p.as_vec3());
                a + (b - a) * at[0] + (c - a) * at[1]
            };
            let n = mesh.cross(t).normalize_or_zero().as_vec3();
            let seen = behind.look(place(t, at), -n).map(|(o, w, _)| {
                let face = mesh.cross(o).normalize_or_zero().as_vec3();
                let look = paint(o, w, span);
                (look, behind.open(place(o, w), if face.dot(n) < 0. { -face } else { face }))
            });
            let tint = if m.blend { Vec3::ONE } else { own.color };
            let (color, glow) = seen.map_or((Vec3::ZERO, Vec3::ZERO), |(l, open)| (l.color * tint * open, l.glow * tint));
            // What part of it is no glass has a colour of its own.
            let solid = m.shading.filter(|s| s.transmission() > 0.).map_or(1. - through, |s| 1. - s.weight.clamp(0., 1.));
            own.color = own.color * solid + color * through;
            own.glow = own.glow * (1. - through) + glow * through;
            own.metal *= 1. - through;
            own
        }
    }
}

/// The maps that a material can hold, as a sheet for the importer. `bright` is
/// what white stands for in the map of emitted light.
pub fn sheet(baked: &Baked, edge: usize, bright: f32) -> Sheet {
    let plane = |m: Map| baked.maps.get(&m).map(|p| (p.channels, p.bytes()));
    let open = match (plane(Map::Occlusion), plane(Map::Ao)) {
        // What the detailed maps shade and what its shape shades add up.
        (Some((n, a)), Some((_, b))) => Some((n, a.iter().zip(&b).map(|(a, b)| ((u16::from(*a) * u16::from(*b) + 127) / 255) as u8).collect())),
        (a, b) => a.or(b),
    };
    type Plane = Option<(usize, Vec<u8>)>;
    let four = |list: [(&Plane, usize, u8); 4]| -> Vec<u8> {
        (0..edge * edge).flat_map(|i| list.map(|(p, c, other)| p.as_ref().filter(|(n, _)| c < *n).map_or(other, |(n, l)| l[i * n + c]))).collect()
    };
    let rgb = |m: Map| {
        let p = plane(m);
        four([(&p, 0, 128), (&p, 1, 128), (&p, 2, 255), (&None, 0, 255)])
    };
    let (rough, metal) = (plane(Map::Roughness), plane(Map::Metallic));
    Sheet {
        edge: edge as u32,
        color: rgb(Map::Albedo),
        normal: rgb(Map::Normal),
        response: four([(&open, 0, 255), (&rough, 0, 255), (&metal, 0, 0), (&None, 0, 255)]),
        glow: (bright > 0. && baked.maps.contains_key(&Map::Emission)).then(|| (rgb(Map::Emission), bright)),
    }
}
