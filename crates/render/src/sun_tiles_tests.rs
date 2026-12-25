//! Whatever comes, goes or moves, the maps show what one drawn afresh would.
use super::*;
use crate::gpu::{z_attach_shadow, z_load};
use w::util::DeviceExt;

fn still(place: u64, detail: u32, rect: Rect) -> Still {
    Still { place, detail, rect }
}
fn tiles(rects: &[Rect]) -> Tiles {
    let mut t = Tiles::default();
    rects.iter().for_each(|&r| t.add(r));
    t
}
/// The rectangle of some tiles, counted from the lower corner.
fn at(x0: usize, y0: usize, x1: usize, y1: usize) -> Rect {
    [x0, y0, x1, y1].map(|v| v as f32 * 2. / SIDE as f32 - 1.)
}

#[test]
fn tiles_cover_what_touches_them() {
    let t = tiles(&[[-0.01, -0.01, 0.01, 0.01], [-3., 0.999, -1.5, 2.], [0.999, -1., 5., -0.999]]);
    // Four around the middle and one in a corner. The second lies beside the map.
    assert_eq!(t.count(), 5);
    assert!(t.touches([0., 0., 0.001, 0.001]) && t.touches([-9., -9., 9., 9.]) && t.touches([0.99, -1., 1., -0.99]));
    assert!(!t.touches([0.1, 0.1, 0.9, 0.9]) && !t.touches([1.1, -1., 1.2, 1.]) && !t.touches([f32::NAN; 4]));
    assert_eq!(tiles(&[[-1., -1., 1., 1.]]).count(), SIDE * SIDE);
    // Equal rows join, and all of it is covered once.
    let t = tiles(&[[-1., -1., 1., 1.]]);
    assert_eq!(t.rects(), [[-1., -1., 1., 1.]]);
    let inner = |r: Rect| [r[0] + 1e-4, r[1] + 1e-4, r[2] - 1e-4, r[3] - 1e-4];
    let mut t = tiles(&[inner(at(3, 5, 9, 8)), inner(at(12, 5, 14, 8)), inner(at(60, 63, 64, 64))]);
    assert_eq!(t.rects(), [at(3, 5, 9, 8), at(12, 5, 14, 8), at(60, 63, 64, 64)]);
    // Taken in turn, each comes once.
    let (whole, mut row, mut seen) = (t, 7, Tiles::default());
    while !t.is_empty() {
        let (some, next) = t.take(row, 5);
        assert!(some.count() <= 5 && !some.is_empty());
        assert_eq!(seen.count() + some.count(), { seen.join(&some); seen.count() });
        row = next;
    }
    assert_eq!(seen, whole);
}

#[test]
fn only_what_differs_is_due() {
    let list = |skip: &[u64]| (0..60u64).filter(|k| !skip.contains(k)).map(|k| still(k, 0, at(k as usize, 10, k as usize + 1, 11).map(|v| v + 1e-3))).collect::<Vec<_>>();
    let mut sun = SunTiles::default();
    assert!(sun.look(1, &list(&[])).is_none(), "nothing is known yet");
    sun.build(1, &list(&[]));
    assert!(sun.look(1, &list(&[])).unwrap().tiles.is_empty() && sun.look(0, &list(&[])).is_none());
    // One goes, then comes back while another goes. Those next to them stay.
    let of = |k: usize| tiles(&[at(k, 10, k + 1, 11).map(|v| v + 1e-3)]);
    let turn = sun.look(1, &list(&[20])).unwrap();
    assert_eq!(turn.tiles, of(20));
    sun.renew(1, turn);
    let mut both = of(20);
    both.join(&of(40));
    assert_eq!(sun.look(1, &list(&[40])).unwrap().tiles, both);
    // One takes the place of another, and the last ones go.
    let mut now = list(&[20, 57, 58, 59]);
    now[3] = still(900, 0, now[3].rect);
    let mut three = of(3);
    [57, 58, 59].iter().for_each(|&k| three.join(&of(k)));
    assert_eq!(sun.look(1, &now).unwrap().tiles, three);
    // Everything elsewhere is another map.
    let moved: Vec<_> = (0..60).map(|k| still(k + 100, 0, [-1., -1., 1., 1.])).collect();
    assert!(sun.look(1, &moved).is_none());
}

#[test]
fn another_level_of_detail_waits_for_its_share() {
    let list = |detail| (0..64u64).map(|k| still(k, detail, at(k as usize, 0, k as usize + 1, 64).map(|v| v + 1e-4))).collect::<Vec<_>>();
    let mut sun = SunTiles::default();
    sun.build(0, &list(1));
    let (mut turns, mut seen) = (0, Tiles::default());
    loop {
        let turn = sun.look(0, &list(2)).unwrap();
        if turn.tiles.is_empty() {
            break;
        }
        assert!(turn.tiles.count() <= SHARE);
        seen.join(&turn.tiles);
        turns += 1;
        sun.renew(0, turn);
    }
    assert_eq!((seen.count(), turns), (SIDE * SIDE, SIDE * SIDE / SHARE));
}

const TEXELS: u32 = 256;
struct Rig {
    d: w::Device,
    q: w::Queue,
    parts: Programs,
    casters: w::RenderPipeline,
}
/// Something flat in the map: where, and how deep.
type Card = (Rect, f32);
impl Rig {
    fn new() -> Option<Self> {
        let (d, q) = crate::test_card::device()?;
        let module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: None,
            source: w::ShaderSource::Wgsl("@vertex fn card(@builtin(vertex_index) i:u32,@location(0) r:vec4f,@location(1) z:f32)->@builtin(position) vec4f{return vec4f(mix(r.xy,r.zw,vec2f(vec2u(i&1u,i>>1u))),z,1.);}".into()),
        });
        let casters = d.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: w::VertexState {
                module: &module,
                entry_point: None,
                compilation_options: Default::default(),
                buffers: &[Some(w::VertexBufferLayout { array_stride: 20, step_mode: w::VertexStepMode::Instance, attributes: &w::vertex_attr_array![0 => Float32x4, 1 => Float32] })],
            },
            fragment: None,
            primitive: w::PrimitiveState { topology: w::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: Some(w::DepthStencilState { format: DEPTH, depth_write_enabled: Some(true), depth_compare: Some(w::CompareFunction::LessEqual), stencil: Default::default(), bias: Default::default() }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        Some(Self { parts: Programs::new(&d), casters, d, q })
    }
    fn map(&self) -> (w::Texture, w::TextureView) {
        let t = self.d.create_texture(&w::TextureDescriptor {
            label: None,
            size: w::Extent3d { width: TEXELS, height: TEXELS, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: DEPTH,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC | w::TextureUsages::COPY_DST | w::TextureUsages::TEXTURE_BINDING,
            view_formats: &[], texture_binding_view_dimension: None,
        });
        let v = t.create_view(&Default::default());
        (t, v)
    }
    fn pass(&self, e: &mut w::CommandEncoder, view: &w::TextureView, clear: bool, before: impl FnOnce(&mut w::RenderPass<'_>), cards: &[Card]) {
        let rows: Vec<f32> = cards.iter().flat_map(|(r, z)| r.iter().copied().chain([*z])).collect();
        let rows = self.d.create_buffer_init(&w::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(if rows.is_empty() { &[0.; 5] } else { &rows }), usage: w::BufferUsages::VERTEX });
        let mut pass = e.begin_render_pass(&w::RenderPassDescriptor { depth_stencil_attachment: if clear { z_attach_shadow(view) } else { z_load(view) }, ..Default::default() });
        before(&mut pass);
        pass.set_pipeline(&self.casters);
        pass.set_vertex_buffer(0, rows.slice(..));
        pass.draw(0..4, 0..cards.len() as u32);
    }
    fn copy(&self, e: &mut w::CommandEncoder, a: &w::Texture, b: &w::Texture) {
        e.copy_texture_to_texture(a.as_image_copy(), b.as_image_copy(), a.size());
    }
    fn read(&self, mut e: w::CommandEncoder, t: &w::Texture) -> Vec<u32> {
        let to = self.d.create_buffer(&w::BufferDescriptor { label: None, size: u64::from(TEXELS * TEXELS * 4), usage: w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ, mapped_at_creation: false });
        let layout = w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(TEXELS * 4), rows_per_image: None };
        e.copy_texture_to_buffer(t.as_image_copy(), w::TexelCopyBufferInfo { buffer: &to, layout }, t.size());
        self.q.submit([e.finish()]);
        to.map_async(w::MapMode::Read, .., |r| r.unwrap());
        self.d.poll(w::PollType::wait_indefinitely()).unwrap();
        bytemuck::pod_collect_to_vec(&to.get_mapped_range(..).unwrap())
    }
}

#[test]
fn maps_drawn_in_parts_are_those_drawn_whole() {
    let Some(rig) = Rig::new() else { return };
    let mut seed = 0x9e37_79b9u32;
    let mut roll = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % n
    };
    // Mostly small ones, some that reach over the edge and a large one now and then.
    let card = |roll: &mut dyn FnMut(usize) -> usize| -> Card {
        let size = if roll(20) == 0 { 0.4 } else { 0.01 + roll(100) as f32 * 0.0006 };
        let (x, y) = (roll(2200) as f32 / 1000. - 1.1, roll(2200) as f32 / 1000. - 1.1);
        ([x, y, x + size, y + size * 0.7], roll(1000) as f32 / 1000.)
    };
    let mut houses: Vec<(u64, Card)> = (0..400).map(|k| (k, card(&mut roll))).collect();
    let (kept, live, whole) = (rig.map(), rig.map(), rig.map());
    let (mut sun, mut next) = (SunTiles::default(), 400);
    let (mut drawn, mut places) = (0, 0);
    for frame in 0..60 {
        let mut e = rig.d.create_command_encoder(&Default::default());
        // Houses change on every second frame, and that is when the map has its turn.
        let turn = frame % 2 == 0;
        if turn && frame > 0 {
            for _ in 0..roll(4) {
                houses.remove(roll(houses.len()));
            }
            for _ in 0..roll(4) {
                next += 1;
                houses.insert(roll(houses.len()), (next, card(&mut roll)));
            }
        }
        let movers: Vec<Card> = (0..roll(12)).map(|_| card(&mut roll)).collect();
        let stills: Vec<_> = houses.iter().map(|&(place, (rect, _))| still(place, 0, rect)).collect();
        let cards: Vec<Card> = houses.iter().map(|h| h.1).collect();
        sun.begin();
        let look = if turn { sun.look(0, &stills) } else { None };
        if turn {
            if let Some(look) = look {
                if let Some(p) = Parts::new(&rig.d, &rig.parts, &look.tiles.rects(), TEXELS, None) {
                    let some: Vec<Card> = cards.iter().copied().filter(|c| look.tiles.touches(c.0)).collect();
                    drawn += some.len();
                    rig.pass(&mut e, &kept.1, false, |pass| p.clear(pass, &rig.parts), &some);
                }
                sun.renew(0, look);
            } else {
                assert_eq!(frame, 0);
                rig.pass(&mut e, &kept.1, true, |_| {}, &cards);
                sun.build(0, &stills);
            }
        }
        sun.lay(0, movers.iter().map(|m| m.0).collect());
        let back = sun.back[0].as_ref().map(|rects| Parts::new(&rig.d, &rig.parts, rects, TEXELS, Some(&kept.1)));
        if back.is_none() {
            rig.copy(&mut e, &kept.0, &live.0);
        }
        places += usize::from(back.is_some());
        let back = back.flatten();
        rig.pass(&mut e, &live.1, false, |pass| back.iter().for_each(|b| b.restore(pass, &rig.parts)), &movers);
        rig.pass(&mut e, &whole.1, true, |_| {}, &cards.iter().chain(&movers).copied().collect::<Vec<_>>());
        rig.q.submit([e.finish()]);
        let [a, b] = [&live.0, &whole.0].map(|t| rig.read(rig.d.create_command_encoder(&Default::default()), t));
        let off = a.iter().zip(&b).filter(|(a, b)| a != b).count();
        assert_eq!(off, 0, "frame {frame}: {off} texels differ");
    }
    assert!(places > 40, "the depth was mostly put back in places: {places}");
    assert!(drawn < 29 * 400 / 3, "a turn draws few of the houses: {drawn}");
}
