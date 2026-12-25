use super::super::tables::tests::{gpu, read};
use super::*;
use art::refinement::Node;

#[test]
fn blocks_are_listed_while_a_row_takes_part_and_once_after() {
    let mut walk = Walk::default();
    // The second row starts in the last block of the first.
    let spans = [[0, 100], [100, 300], [400, 0], [400, 60]];
    let mut frame = |live: [bool; 4]| {
        walk.plan(spans.into_iter().zip(live).map(|(s, l)| (s, l, 0)), 640);
        walk.blocks().to_vec()
    };
    assert!(frame([false; 4]).is_empty());
    assert_eq!(frame([true, false, true, false]), [0, 1]);
    assert_eq!(frame([false, false, false, true]), [0, 1, 6, 7]);
    assert_eq!(frame([false, true, false, true]), [1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(frame([false; 4]), [1, 2, 3, 4, 5, 6, 7]);
    assert!(frame([false; 4]).is_empty());
    walk.touch(3);
    walk.plan(spans.into_iter().map(|s| (s, false, 0)), 640);
    assert_eq!(walk.blocks(), [6, 7]);
}
#[test]
fn roots_that_joints_move_lead_the_list_and_long_lists_fold_into_lines() {
    let mut walk = Walk::default();
    walk.plan([([0, 128], true, 0), ([128, 128], true, 5), ([256, 64], true, 0)].into_iter(), 640);
    assert_eq!(walk.blocks(), [2, 0, 1, 3, 4]);
    assert_eq!((walk.posed(), walk.groups()), ((1, 1), (1, 1)));
    // Places beyond the list name no block.
    assert!(walk.list.len() == 10 && walk.list[5..].iter().all(|&b| b == NONE));
    let blocks = WIDE + 5;
    walk.plan([([0, (blocks * BLOCK) as u32], true, (blocks * BLOCK) as u32)].into_iter(), blocks * BLOCK * 3);
    assert_eq!((walk.posed(), walk.groups()), ((WIDE as u32, 2), (blocks.div_ceil(BLOCK) as u32, 1)));
    assert!(walk.blocks().iter().enumerate().all(|(i, &b)| b == i as u32));
}

/// A flat square of 64 m, halved up to five times over. The roots are what the
/// first `skip` halvings leave. Each node lies on a page of its own depth.
fn plain(slot: u32, skip: u32, apex: Vec<art::refinement::Apex>) -> Group {
    let mut nodes: Vec<Node> = vec![];
    let step = 64. / (1 << skip) as f32;
    let mut depth = (0..1 << (2 * skip)).map(|k| ((k % (1 << skip)) as f32 * step, (k >> skip) as f32 * step)).collect::<Vec<_>>();
    let roots = depth.len() as u32;
    for d in skip..6 {
        let size = 64. / (1 << d) as f32;
        let next = nodes.len() + depth.len();
        let last = d == 5;
        for (k, &(x, z)) in depth.iter().enumerate() {
            nodes.push(Node {
                min: [x, 0., z],
                max: [x + size, 0.2, z + size],
                geometry: [if d == skip { 0 } else { 31 + d }, k as u32 * 3, 3],
                children: if last { [0; 2] } else { [(next + 4 * k) as u32, 4] },
                error: if last { 0. } else { size * 0.02 },
            });
        }
        let half = size / 2.;
        depth = depth.iter().flat_map(|&(x, z)| [(x, z), (x + half, z), (x, z + half), (x + half, z + half)]).collect();
    }
    Group { slot, nodes, roots, pixels: 1.25, apex, ..Default::default() }
}

/// Every cut is the one that a walk through all nodes makes, down to the order
/// of its indices, and goes through few of them. Its levels stand unpacked from
/// the third frame on, which shows nowhere.
#[test]
fn the_sieve_leaves_out_only_what_cannot_be_drawn() {
    let Some((d, q)) = gpu() else { return };
    let levels = [(30, 0.33), (12, 0.45)].map(|(count, error)| art::refinement::Apex { page: 0, first: 30_000 + count, count, error });
    let groups = [plain(0, 0, vec![]), plain(1, 2, levels.to_vec())];
    assert!(groups[0].nodes.len() == 1365 && groups[0].places() == 1408 && groups[1].roots == 16);
    let places = (0..36).map(|n| Mat4::from_translation(Vec3::new((n % 6) as f32 * 64. - 192., 0., (n / 6) as f32 * 64. - 192.)) * Mat4::from_rotation_y((n % 4) as f32 * 0.3)).collect::<Vec<_>>();
    let mut jobs = Jobs::default();
    (0..places.len()).for_each(|n| {
        jobs.add(n / 3 % 2, n as u32);
    });
    let [mut few, mut all] = [(); 2].map(|_| {
        let mut c = Cuts::new(&d, &groups, &jobs, &[], false, 1 << 20, false).unwrap().unwrap();
        for page in 32..37 {
            c.install(&q, page, (page - 31) * 4096, 4096);
        }
        c
    });
    // One takes every block that the CPU lists, and knows nothing beforehand.
    all.slow = true;
    let always = Block { lower: [0., 0., 0., -1.], upper: [0.; 4] };
    q.write_buffer(&all.blocks, 0, bytemuck::cast_slice(&vec![always; all.places() / BLOCK]));
    let source = upload(&d, "source", B::STORAGE, &(0..32_768u32).collect::<Vec<_>>());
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
    let uniform = empty(&d, "frame", B::UNIFORM | B::COPY_DST, size_of::<crate::lighting::Frame>());
    let (mut drawn, mut walked, mut levels_drawn) = (vec![], [0; 2], 0);
    for n in 0..40 {
        // The camera sinks from high above to the ground, turns, and rises.
        let height = [600., 120., 30., 6., 1.5][n / 4 % 5];
        let (eye, turn) = (Vec3::new(n as f32 * 5. - 100., height, 20.), n as f32 * 0.31);
        let to = Vec3::new(turn.sin(), -0.2 - height * 0.004, turn.cos());
        let clip = Mat4::perspective_infinite_reverse_rh(50f32.to_radians(), 1., 0.07) * Mat4::look_to_rh(eye, to, Vec3::Y);
        let frame = crate::lighting::Frame { clip, eye: eye.extend(1.), screen: art::vec4(1024., 1024., 0., 0.), lens: art::vec4(1098., 0., 0., 0.), ..Default::default() };
        q.write_buffer(&uniform, 0, bytemuck::bytes_of(&frame));
        jobs.reset();
        places.iter().enumerate().filter(|(k, _)| n % 7 != 3 || k % 5 != 0).for_each(|(k, at)| {
            jobs.submit(k, k, *at);
        });
        if n > 1 {
            let mut told = few.readback.lock().unwrap();
            (told.frame, told.needed) = (n as u64, vec![n as u64; few.offsets.len() + few.kept.len()]);
        }
        let made = [&mut few, &mut all].map(|c| {
            c.prepare(&q, &jobs, -1., false, 1.);
            let casts = places.iter().enumerate().map(|(job, at)| Cast { job, drawn: true, matrix: *at, wind: false }).collect::<Vec<_>>();
            c.cast(&d, &q, &casts);
            let mut e = d.create_command_encoder(&Default::default());
            c.encode_casters(&d, &mut e, &uniform, &source, None, None);
            let casters = c.casters.as_ref().unwrap();
            let commands = empty(&d, "kept", B::COPY_DST | B::COPY_SRC, c.commands.size() as usize);
            e.copy_buffer_to_buffer(&c.commands, 0, &commands, 0, commands.size());
            for again in [false, true] {
                c.clear(&mut e, again);
                let mut pass = e.begin_compute_pass(&Default::default());
                c.encode(&d, &mut pass, &uniform, (&depth, &depth), &source, None, again, 0);
            }
            q.submit([e.finish()]);
            let cut = |commands: &Buffer, indices: &Buffer, feedback: &Buffer| {
                let commands = read::<[u32; 5]>(&d, &q, commands);
                let indices = read::<u32>(&d, &q, indices);
                let drawn = commands.iter().map(|c| indices[c[2] as usize..][..c[0] as usize].to_vec()).collect::<Vec<_>>();
                let mut told = read::<u32>(&d, &q, feedback);
                // What it says of nodes that draw nothing, or whose place a level took.
                (0..FIELDS).filter(|k| ![7, 10, 13, 16, 17, 18, 19].contains(k)).for_each(|k| told[k] = 0);
                (drawn.concat(), drawn, told)
            };
            let walked = [&casters.sieve, &c.sieve].map(|s| read::<u32>(&d, &q, s.groups())[3]);
            ([cut(&commands, &casters.compacted, &casters.feedback), cut(&c.commands, &c.compacted, &c.feedback)], walked)
        });
        let [(a, some), (b, every)] = made;
        assert!(a == b, "frame {n}");
        assert!(a[1].2[7] == 0 && a[0].2[7] == 0);
        drawn.push(a[1].0.len() / 3);
        levels_drawn += a[1].2[16];
        for k in 0..2 {
            walked[k] += [some, every][k][1];
        }
    }
    assert!(drawn.iter().max() > Some(&2000) && drawn.iter().min() < Some(&200), "{drawn:?}");
    assert!(walked[0] * 2 < walked[1] && levels_drawn > 100, "{walked:?} {levels_drawn}");
    assert!(few.kept.held() == (2, 42) && all.kept.held().0 == 0);
}
