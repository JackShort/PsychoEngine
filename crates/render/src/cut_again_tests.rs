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

fn frame(eye: art::Vec3) -> crate::lighting::Frame {
    crate::lighting::Frame {
        clip: Mat4::perspective_infinite_reverse_rh(90f32.to_radians(), 1., 0.07) * Mat4::from_translation(-eye),
        eye: eye.extend(1.),
        screen: vec4(128., 128., 0., 0.),
        lens: vec4(64., 0., 0., 0.),
        ..Default::default()
    }
}

#[test]
fn a_cut_that_skips_what_is_out_of_view_chooses_as_one_that_visits_all() {
    let Some((d, q)) = gpu() else { return };
    let simple = vec![Apex { first: LEAF, count: 500, error: 0.001, ..Default::default() }];
    let groups = [row(0, -4., vec![]), row(1, -9., simple)];
    // Nine nodes each, so most blocks belong to several.
    let places = (0..40).map(|n| (n % 5 / 4, Mat4::from_translation(vec3(n as f32 * 9. - 180., 0., -6. - (n % 7) as f32 * 5.)))).collect::<Vec<_>>();
    let mut jobs = Jobs::default();
    for (n, (g, _)) in places.iter().enumerate() {
        jobs.add(*g, n as u32);
    }
    let [mut lists, mut all] = [(); 2].map(|_| {
        let mut c = Cuts::new(&d, &groups, &jobs, &[], false, 3000, false).unwrap().unwrap();
        c.install(&q, PAGE, 1000, 8 * LEAF);
        c
    });
    let source = upload(&d, "source", B::STORAGE, &(0..8192u32).collect::<Vec<_>>());
    let depth = d
        .create_texture(&w::TextureDescriptor {
            label: Some("tiles"),
            size: w::Extent3d { width: 16, height: 16, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::R32Float,
            usage: w::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&Default::default());
    let uniform = upload(&d, "frame", B::UNIFORM | B::COPY_DST, &[frame(vec3(0., 0., 0.))]);
    let (mut visited, mut drawn, mut shadows) = ([0; 2], 0, 0);
    for n in 0..24 {
        // The camera passes along the row. What it sees takes part, and more of it casts.
        let x = -190. + n as f32 * 17.;
        let near = |at: &Mat4, reach: f32| (at.w_axis.x - x).abs() < reach;
        jobs.reset();
        for (row, (_, at)) in places.iter().enumerate().filter(|(_, p)| near(&p.1, 30.)) {
            jobs.submit(row, row, *at);
        }
        q.write_buffer(&uniform, 0, bytemuck::bytes_of(&frame(vec3(x, 1., 0.))));
        let made = [(&mut lists, false), (&mut all, true)].map(|(c, whole)| {
            // A row whose nodes are new is visited wherever it stands.
            for row in (0..places.len()).filter(|_| whole) {
                c.walk.touch(row);
                c.casters.iter_mut().for_each(|c| c.walk.touch(row));
            }
            c.prepare(&q, &jobs, -1., false, 1.);
            let casts = places.iter().enumerate().filter(|(_, p)| near(&p.1, 70.));
            let casts = casts.map(|(job, p)| Cast { job, drawn: n % 3 != 1, matrix: p.1, wind: false }).collect::<Vec<_>>();
            c.cast(&d, &q, &casts);
            let blocks = c.walk.blocks().len() + c.casters.as_ref().unwrap().walk.blocks().len();
            let mut e = d.create_command_encoder(&Default::default());
            c.encode_casters(&d, &mut e, &uniform, &source, None, None);
            let casters = c.casters.as_ref().unwrap();
            let kept = [&casters.compacted, &casters.feedback, &casters.grants, &casters.commands].map(|b| {
                let copy = empty(&d, "kept", B::COPY_DST | B::COPY_SRC, b.size() as usize);
                e.copy_buffer_to_buffer(b, 0, &copy, 0, b.size());
                copy
            });
            for again in [false, true] {
                c.clear(&mut e, again);
                let mut pass = e.begin_compute_pass(&Default::default());
                c.encode(&d, &mut pass, &uniform, (&depth, &depth), &source, None, again, 0);
            }
            q.submit([e.finish()]);
            let mut out = kept.map(|b| read::<u32>(&d, &q, &b)).to_vec();
            out.extend([&c.compacted, &c.feedback, &c.grants, &c.commands].map(|b| read::<u32>(&d, &q, b)));
            // What lies behind the indices of a cut is left from an earlier one.
            for k in [0, 4] {
                let end = out[k + 3].chunks_exact(5).map(|c| c[2] + c[0]).max().unwrap();
                out[k].truncate(end as usize);
            }
            let choices = read::<[u32; 4]>(&d, &q, &c.status);
            let chosen = c.elements.iter().filter(|e| e.instance.is_some()).flat_map(|e| choices[e.nodes[0] as usize..][..e.nodes[1] as usize].to_vec()).collect::<Vec<_>>();
            (out, chosen, blocks)
        });
        let [(a, a_chosen, few), (b, b_chosen, many)] = made;
        assert_eq!(a_chosen, b_chosen, "frame {n}");
        for (k, (a, b)) in a.iter().zip(&b).enumerate() {
            assert!(a == b, "frame {n}, table {k}: {:?}", a.iter().zip(b).enumerate().find(|(_, (a, b))| a != b));
        }
        drawn += b[4].len();
        shadows += b[0].len();
        visited = [visited[0] + few, visited[1] + many];
    }
    assert!(drawn > 20_000 && shadows > 20_000, "{drawn} {shadows}");
    assert!(visited[0] * 3 < visited[1] * 2, "{visited:?}");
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
    let uniform = upload(&d, "frame", B::UNIFORM, &[frame(vec3(0., 0., 0.))]);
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
        let drawn = read::<[u32; 5]>(&d, &q, &cuts.commands).iter().take(jobs.rows.len()).map(|c| c[0]).collect::<Vec<_>>();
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
