//! The two runs of a frame's cut. The first is drawn into the depth buffer, the
//! second leaves out what that depth hides, and colours are drawn from it. A
//! placement that changed its detail in between would fail against its own depth.
use super::tests::{gpu, read};
use super::*;
use art::{
    refinement::{Apex, Node},
    vec3, vec4,
};

const LEAF: u32 = 96;
const PAGE: u32 = 32;

/// A row of eight leaves along x, one metre each, over one root.
fn row(slot: u32, from: f32, apex: Vec<Apex>) -> Group {
    let root = Node { min: [from, 0., 0.], max: [from + 8., 1., 1.], geometry: [0, 0, LEAF], children: [1, 8], error: 5. };
    let leaves = (0..8).map(|i| {
        let x = from + i as f32;
        Node { min: [x, 0., 0.], max: [x + 1., 1., 1.], geometry: [PAGE, i * LEAF, LEAF], children: [0; 2], error: 0. }
    });
    Group { slot, nodes: std::iter::once(root).chain(leaves).collect(), roots: 1, pixels: 1.25, apex, ..Default::default() }
}

#[test]
fn what_is_hidden_changes_no_detail_of_the_rest() {
    let Some((d, q)) = gpu() else { return };
    // One is drawn as a simple whole and one of those stands behind the wall. The
    // others are drawn by their leaves, as many as the output has room for.
    let simple = vec![Apex { first: LEAF, count: 500, error: 0.001, ..Default::default() }];
    let groups = [row(0, -4., simple.clone()), row(1, -9., simple), row(2, -4., vec![])];
    let mut jobs = Jobs::default();
    for (n, (g, z)) in [(0, 12.), (1, 12.), (2, 10.), (2, 16.), (2, 25.), (2, 40.)].into_iter().enumerate() {
        let index = jobs.add(g, n as u32);
        jobs.submit(index, n, Mat4::from_translation(vec3(0., 0., -z)));
    }
    let mut cuts = Cuts::new(&d, &groups, &jobs, &[], false, 3000, false).unwrap().unwrap();
    let source = empty(&d, "source", B::STORAGE | B::COPY_DST, 4096 * 4);
    cuts.install(&q, PAGE, 1000, 8 * LEAF);
    cuts.prepare(&q, &jobs, -1., false, 1.);
    let frame = crate::lighting::Frame {
        clip: Mat4::perspective_infinite_reverse_rh(90f32.to_radians(), 1., 0.07),
        screen: vec4(128., 128., 0., 0.),
        lens: vec4(64., 0., 0., 0.),
        ..Default::default()
    };
    let uniform = upload(&d, "frame", B::UNIFORM, &[frame]);
    // A wall right in front of the camera covers the left half of the picture.
    let tiles = |n: u32| {
        let t = d.create_texture(&w::TextureDescriptor {
            label: Some("tiles"),
            size: w::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::R32Float,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let texels = (0..n * n).map(|i| if i % n < n / 2 { 1f32 } else { 0. }).collect::<Vec<_>>();
        q.write_texture(t.as_image_copy(), bytemuck::cast_slice(&texels), w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(n * 4), rows_per_image: None }, t.size());
        t.create_view(&Default::default())
    };
    let (near, wide) = (tiles(16), tiles(2));
    let run = |again: bool| {
        let mut e = d.create_command_encoder(&Default::default());
        cuts.clear(&mut e, again);
        let mut pass = e.begin_compute_pass(&Default::default());
        cuts.encode(&d, &mut pass, &uniform, (&near, &wide), &source, None, again, 0);
        drop(pass);
        q.submit([e.finish()]);
        let grants = read::<[u32; 8]>(&d, &q, &cuts.grants);
        let drawn = read::<[u32; 5]>(&d, &q, &cuts.commands).iter().map(|c| c[0]).collect::<Vec<_>>();
        let nodes = read::<[u32; 4]>(&d, &q, &cuts.status).iter().map(|c| (1..=3).contains(&c[2])).collect::<Vec<_>>();
        (grants.iter().map(|g| g[3] & (APEX | SHED | 7 << 13)).collect::<Vec<_>>(), drawn, nodes, read::<u32>(&d, &q, &cuts.feedback))
    };
    let whole = 8 * LEAF;
    let (modes, drawn, nodes, asked) = run(false);
    assert_eq!(modes, [APEX, APEX, 0, 0, SHED, SHED]);
    assert_eq!(drawn, [500, 500, whole, whole, LEAF, LEAF]);
    assert_eq!(asked[18..20], [1000 + 4 * whole, asked[19]]);
    let (again, left, still, told) = run(true);
    // Hidden leaves made room for all the rest, and it stays as it was drawn.
    assert_eq!(again, [APEX, 0, 0, 0, SHED, SHED]);
    assert_eq!([left[0], left[1], left[4], left[5]], [500, 0, LEAF, LEAF]);
    assert!((LEAF..whole).contains(&left[2]) && (LEAF..whole).contains(&left[3]), "{left:?}");
    assert!(still.iter().zip(&nodes).all(|(now, before)| !now || *before));
    assert!(told[18..20] == asked[18..20] && told[7] == 0 && told[17] == 2);
}
