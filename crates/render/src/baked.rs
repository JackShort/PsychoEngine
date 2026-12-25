//! Baked light in a running game: the atlas, and where the vertices of lit
//! parts lie in it. A level without a bake makes nothing of this.
//! See docs/baked-light.md.
use art::visual::light::{Air, Light, Mirror, PROBE};
use wgpu::{self as w, BufferUsages as B};

pub struct Baked {
    pub light: Light,
    /// First vertex, vertices and layers, then two 16-bit numbers for each
    /// lit vertex. All 0 until its page arrives.
    pub uv: w::Buffer,
    pub atlas: w::TextureView,
    /// Probes of the air behind a record that says where they stand.
    pub probes: w::Buffer,
    /// The pictures of the reflection volumes, in the form of the live ones.
    cubes: Option<(w::Texture, w::TextureView)>,
    /// Whether that record says that they hold.
    holds: bool,
    texture: w::Texture,
    /// Its page has arrived.
    pub ready: bool,
    /// What the bake works from.
    #[cfg(any(test, feature = "path-tracer"))]
    pub coordinates: Vec<u32>,
    /// The block at which each group of vertices starts that is always there.
    #[cfg(any(test, feature = "path-tracer"))]
    pub starts: Vec<u32>,
}
/// Whether a level brings any light, and not only room for it.
pub fn holds(models: &art::visual::Catalog) -> bool {
    models.light.as_ref().is_some_and(|l| l.layers > 0)
}
impl Baked {
    /// What stands in where the programs know baked light and a level has none.
    pub fn none(d: &w::Device) -> Self {
        Self::new(d, &Light { size: [1, 1], pages: 1, ..Default::default() }).unwrap()
    }
    pub fn new(d: &w::Device, light: &Light) -> Result<Self, String> {
        let limits = d.limits();
        let ([width, height], layers) = (light.size, light.pages * light.layers);
        if width > limits.max_texture_dimension_2d || height > limits.max_texture_dimension_2d || layers > limits.max_texture_array_layers {
            return Err(format!("baked light of {width}x{height} in {layers} layers is more than this device can hold"));
        }
        // Room without light yet still has its vertices, for the bake.
        let size = if light.layers == 0 { [1, 1, 1] } else { [width, height, layers] };
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some("baked light"),
            size: w::Extent3d { width: size[0], height: size[1], depth_or_array_layers: size[2] },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgb9e5Ufloat,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let atlas = texture.create_view(&w::TextureViewDescriptor { dimension: Some(w::TextureViewDimension::D2Array), ..Default::default() });
        let uv = d.create_buffer(&w::BufferDescriptor { label: Some("baked light coordinates"), size: 16 + u64::from(light.count) * 4, usage: B::STORAGE | B::COPY_DST, mapped_at_creation: false });
        let count = if light.layers == 0 { 0 } else { light.air.map_or(0, |a| a.count()) };
        let probes = d.create_buffer(&w::BufferDescriptor { label: Some("baked probes"), size: ((count + 1) * PROBE * 4) as u64, usage: B::STORAGE | B::COPY_DST, mapped_at_creation: false });
        Ok(Self {
            light: light.clone(),
            uv,
            atlas,
            probes,
            cubes: light.mirror.as_ref().filter(|m| light.layers > 0 && 6 * m.captures.len() as u32 <= limits.max_texture_array_layers).map(|m| cubes(d, m)),
            holds: false,
            texture,
            ready: false,
            #[cfg(any(test, feature = "path-tracer"))]
            coordinates: vec![],
            #[cfg(any(test, feature = "path-tracer"))]
            starts: vec![],
        })
    }
    /// Whether the page with its light is still to come.
    pub fn wants(&self) -> Option<u32> {
        (!self.ready).then_some(self.light.page)
    }
    pub fn install(&mut self, q: &w::Queue, bytes: &[u8]) -> Result<(), String> {
        let sheet = self.light.read(bytes)?;
        if self.light.layers > 0 {
            q.write_buffer(&self.uv, 0, bytemuck::cast_slice(&[self.light.first, self.light.count, self.light.layers, 0]));
            q.write_buffer(&self.uv, 16, bytemuck::cast_slice(&sheet.coordinates));
            let [width, height] = self.light.size;
            q.write_texture(
                self.texture.as_image_copy(),
                bytemuck::cast_slice(&sheet.texels),
                w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) },
                self.texture.size(),
            );
            if let (Some((texture, _)), Some(mirror)) = (&self.cubes, &self.light.mirror) {
                fill(q, texture, mirror, &sheet.mirror);
            }
            if !sheet.air.is_empty() {
                q.write_buffer(&self.probes, (PROBE * 4) as u64, bytemuck::cast_slice(&sheet.air));
            }
        }
        #[cfg(any(test, feature = "path-tracer"))]
        {
            self.coordinates = sheet.coordinates;
        }
        self.ready = true;
        Ok(())
    }
    /// Where the vertex of an index lies in the atlas.
    #[cfg(any(test, feature = "path-tracer"))]
    pub fn coordinate(&self, index: u32) -> Option<u32> {
        use art::visual::pack::{GROUP, LOCAL_BITS};
        let group = self.starts.binary_search(&(index >> LOCAL_BITS)).ok()?;
        let vertex = ((group * GROUP) as u32 + index % GROUP as u32).checked_sub(self.light.first)?;
        self.coordinates.get(vertex as usize).copied()
    }
    pub fn bytes(&self) -> usize {
        (self.uv.size() + self.probes.size()) as usize + (self.light.texels() + self.light.mirror.as_ref().map_or(0, Mirror::texels)) * 4
    }
    /// Under another sun the live probes light the air.
    pub fn hold(&mut self, q: &w::Queue, holds: bool) {
        let Some(air) = self.light.air.filter(|_| self.holds != holds) else { return };
        q.write_buffer(&self.probes, 0, bytemuck::cast_slice(&head(&air, holds)));
        self.holds = holds;
    }
    /// The pictures for the volumes of an environment, if they were taken there.
    pub fn reflections(&self, volumes: &[world::reflections::ReflectionProbe]) -> Option<w::TextureView> {
        let mirror = self.light.mirror.as_ref().filter(|_| self.ready)?;
        let same = mirror.captures.len() == volumes.len() && mirror.captures.iter().zip(volumes).all(|(a, b)| art::Vec3::from_array(*a).abs_diff_eq(b.origin(), 1e-3));
        self.cubes.as_ref().filter(|_| same).map(|c| c.1.clone())
    }
    /// Whether the light holds under this sun: its direction and strength.
    pub fn fits(&self, sun: [f32; 4]) -> bool {
        self.ready && self.light.layers > 0 && (0..4).all(|k| (sun[k] - self.light.sun[k]).abs() <= 0.02 * self.light.sun[3].max(1.))
    }
}
fn cubes(d: &w::Device, mirror: &Mirror) -> (w::Texture, w::TextureView) {
    let texture = d.create_texture(&w::TextureDescriptor {
        label: Some("baked reflections"),
        size: w::Extent3d { width: mirror.side, height: mirror.side, depth_or_array_layers: 6 * mirror.captures.len() as u32 },
        mip_level_count: mirror.levels,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: w::TextureFormat::Rgb9e5Ufloat,
        usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(w::TextureViewDimension::CubeArray),
    });
    let view = texture.create_view(&w::TextureViewDescriptor { dimension: Some(w::TextureViewDimension::CubeArray), ..Default::default() });
    (texture, view)
}
fn fill(q: &w::Queue, texture: &w::Texture, mirror: &Mirror, texels: &[u32]) {
    let mut rest = texels;
    for volume in 0..mirror.captures.len() as u32 {
        for level in 0..mirror.levels {
            let side = mirror.side >> level;
            let (now, after) = rest.split_at(mirror.level(level));
            rest = after;
            q.write_texture(
                w::TexelCopyTextureInfo { texture, mip_level: level, origin: w::Origin3d { x: 0, y: 0, z: volume * 6 }, aspect: w::TextureAspect::All },
                bytemuck::cast_slice(now),
                w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 4), rows_per_image: Some(side) },
                w::Extent3d { width: side, height: side, depth_or_array_layers: 6 },
            );
        }
    }
}
/// The record before the probes: `baked_air` in baked.wgsl.
fn head(air: &Air, holds: bool) -> [u32; PROBE] {
    let mut out = [0; PROBE];
    out[..3].copy_from_slice(&air.origin.map(f32::to_bits));
    out[3] = u32::from(holds);
    out[4..7].copy_from_slice(&air.dims);
    out[8..11].copy_from_slice(&air.step.map(f32::to_bits));
    out
}
/// The sun of a frame, as baked light remembers it: direction and strength.
pub fn sun(f: &crate::lighting::Frame) -> [f32; 4] {
    [f.sun.x, f.sun.y, f.sun.z, f.direct.truncate().dot(art::vec3(0.2126, 0.7152, 0.0722))]
}
