use super::*;

/// A chain with turning, moving, scaling and still tracks, and five weights.
pub(crate) fn figure() -> (Rig, Vec<Key>) {
    let node = |parent, y: f32| Node {
        parent,
        rest: Local { translation: [0., y, 0.], ..Default::default() },
        ..Default::default()
    };
    let mut rig = Rig { nodes: vec![node(None, 1.), node(Some(0), 0.5), node(Some(1), 0.4)], ..Default::default() };
    let shape = |i: usize| MorphTarget { name: format!("shape{i}"), weight: 0.25, wrinkle: [0.; 4] };
    rig.morphs.insert(2, (0..5).map(shape).collect());
    let mut keys = vec![];
    let mut channels = vec![];
    let mut track = |node, path, count: usize, value: &dyn Fn(f32) -> [f32; 4]| {
        channels.push(Channel { node, path, curve: Curve::Linear, first: keys.len() as u32, count: count as u32 });
        keys.extend((0..count).map(|k| Key { time: k as f32 / 30., value: value(k as f32 / 30.) }));
    };
    // A parabola needs no platform function to build.
    let swing = |t: f32| (t - 0.6) * (t - 0.6) * 2. - 0.4;
    let turn = |x: f32, y: f32| Quat::from_xyzw(x, y, 0.1, 1.).normalize().to_array();
    track(0, Path::Translation, 41, &|t| [swing(t), 1. + t * 0.1, 0., 0.]);
    track(0, Path::Rotation, 41, &|t| turn(swing(t), 0.3));
    track(1, Path::Rotation, 41, &|t| turn(0.2, 0.7 - swing(t)));
    track(1, Path::Translation, 1, &|_| [0., 0.5, 0., 0.]);
    track(2, Path::Rotation, 1, &|_| turn(0.5, 0.));
    track(2, Path::Scale, 41, &|t| [1. + t * 0.2, 1., 1., 0.]);
    track(2, Path::Weights(0), 41, &|t| [t * 0.7, 0., 1. - t * 0.5, 0.25]);
    track(2, Path::Weights(4), 1, &|_| [0.25, 0., 0., 0.]);
    rig.clips.push(Clip { name: "move".into(), length: 40. / 30., channels });
    (rig, keys)
}
/// Pack every channel with the same bits. A single key becomes a still track.
pub(crate) fn pack(rig: &Rig, keys: &[Key], count: u8) -> (Rig, Vec<u32>) {
    pack_with(rig, keys, &[count])
}
/// The same with bits for every moving track of each segment in turn.
fn pack_with(rig: &Rig, keys: &[Key], counts: &[u8]) -> (Rig, Vec<u32>) {
    let mut draft = Draft { steps: 40, ..Default::default() };
    for c in &rig.clips[0].channels {
        let own = &keys[c.first as usize..][..c.count as usize];
        if own.len() > 1 {
            draft.moving.push(Moving::new(c.node, c.path, own.iter().map(|k| k.value).collect()));
        } else if own[0].value == rig.rest_value(c.node, c.path).to_array() {
            draft.rest.push((c.node, c.path));
        } else {
            draft.still.push((c.node, c.path, own[0].value));
        }
    }
    draft.sort();
    let all = draft.moving.len() * draft.segments();
    let words = draft.write(&(0..all).map(|i| counts[i % counts.len()]).collect::<Vec<_>>());
    let clip = Clip { name: "move".into(), length: rig.clips[0].length, channels: vec![] };
    let nodes = rig.nodes.iter().map(|n| Node { parent: n.parent, rest: n.rest, ..Default::default() }).collect();
    let out = Rig { nodes, clips: vec![clip], packed: vec![[0, words.len() as u32]], morphs: rig.morphs.clone(), ..Default::default() };
    (out, words)
}
fn play(animation: Option<&crate::visual::Animation>, clip: Option<usize>, seconds: f32) -> Playback<'_> {
    Playback { clip, seconds, speed: 1., looping: false, animation, model: Mat4::IDENTITY }
}

#[test]
fn packed_tracks_follow_the_keys_and_more_bits_follow_them_closer() {
    let (rig, keys) = figure();
    rig.validate(&keys).unwrap();
    let mut worst = vec![];
    for count in [6, 10, 14, 18] {
        let (small, packed) = pack(&rig, &keys, count);
        let source = Keys { exact: &[], packed: &packed };
        small.validate(source).unwrap();
        assert_eq!(small.track_count(0, source), 8);
        let (mut a, mut b) = (Pose::default(), Pose::default());
        let mut most = 0f32;
        for k in 0..=160 {
            let t = k as f32 / 120.;
            rig.sample(&keys, Some(0), t, false, &mut a);
            small.sample(source, Some(0), t, false, &mut b);
            for (x, y) in a.world.iter().zip(&b.world) {
                most = most.max((*x - *y).to_cols_array().iter().fold(0., |m, v| m.max(v.abs())));
            }
            for (x, y) in a.morphs[&2].iter().zip(&b.morphs[&2]) {
                most = most.max((x - y).abs());
            }
        }
        worst.push(most);
    }
    assert!(worst.windows(2).all(|w| w[1] < w[0] * 0.3), "{worst:?}");
    assert!(worst[3] < 2e-5, "{worst:?}");
}

/// Every track may hold still in the last segment, which then has no samples,
/// and samples may end exactly at a word with a still track behind them.
#[test]
fn a_clip_may_end_in_tracks_without_bits() {
    let (rig, keys) = figure();
    let moving = rig.clips[0].channels.iter().filter(|c| c.count > 1).count();
    let last = |t: f32, counts: &[u8]| {
        let (small, words) = pack_with(&rig, &keys, counts);
        let source = Keys { exact: &[], packed: &words };
        small.validate(source).unwrap();
        let mut pose = Pose::default();
        small.sample(source, Some(0), t, false, &mut pose);
        assert!(pose.world.iter().all(|m| m.is_finite()), "{t} {counts:?}");
    };
    for bits in 0..=8 {
        // The first track of the last segment has `bits`, the others none.
        let mut counts = vec![8; moving * 3];
        counts[moving * 2..].fill(0);
        counts[moving * 2] = bits;
        for k in 0..=160 {
            last(k as f32 / 120., &counts);
        }
    }
}

/// The bits are the same on every system, in WebAssembly and at any number of
/// threads. A change here changes what recorded games of pinned models show.
#[test]
fn a_packed_pose_has_fixed_bits() {
    let (rig, keys) = figure();
    let (small, packed) = pack(&rig, &keys, 11);
    assert_eq!(crate::digest(bytemuck::cast_slice(&packed))[..16], *"9398da4addd1c2b7");
    let source = Keys { exact: &[], packed: &packed };
    let times: Vec<f32> = (0..64).map(|k| k as f32 * 0.021).collect();
    let run = |threads| {
        crate::parallel::with_threads(threads, || {
            let plays: Vec<_> = times.iter().map(|&t| play(None, Some(0), t)).collect();
            let mut poses: Vec<Pose> = times.iter().map(|_| Pose::default()).collect();
            small.evaluate_batch(source, &plays, &mut poses);
            let mut bytes = vec![];
            for p in &poses {
                bytes.extend_from_slice(bytemuck::cast_slice(&p.world));
                bytes.extend_from_slice(bytemuck::cast_slice(&p.morphs[&2]));
            }
            crate::digest(&bytes)
        })
    };
    assert_eq!(run(1), run(4));
    assert_eq!(run(1)[..16], *"5bcbe12140213524");
}

#[test]
fn layers_and_masks_treat_packed_tracks_like_keys() {
    let (rig, keys) = figure();
    let (small, packed) = pack(&rig, &keys, 18);
    let source = Keys { exact: &[], packed: &packed };
    for (additive, mask) in [(false, None), (true, None), (false, Some("#1")), (true, Some("#1"))] {
        let layer = crate::visual::Layer {
            clip: "move".into(),
            seconds: 0.7,
            looping: false,
            weight: 0.6,
            additive,
            mask: mask.map(str::to_owned),
            ..Default::default()
        };
        let animation = crate::visual::Animation { layers: vec![layer], ..Default::default() };
        let (mut a, mut b) = (Pose::default(), Pose::default());
        rig.controlled(&keys, play(Some(&animation), Some(0), 0.2), &mut a);
        small.controlled(source, play(Some(&animation), Some(0), 0.2), &mut b);
        for (x, y) in a.world.iter().zip(&b.world) {
            assert!(x.abs_diff_eq(*y, 5e-5), "{additive} {mask:?} {x} {y}");
        }
        for (x, y) in a.morphs[&2].iter().zip(&b.morphs[&2]) {
            assert!((x - y).abs() < 1e-5);
        }
    }
}

/// Bounce light keeps what no clip moves in one tree.
#[test]
fn a_rig_knows_which_nodes_its_clips_move() {
    for (tracks, moved) in [
        (&[0usize][..], [true; 3]),
        (&[2], [false, true, true]),
        (&[3, 5], [false, false, true]),
        // One key away from rest poses the node as well. Weights do not.
        (&[4], [false, false, true]),
        (&[3, 6, 7], [false; 3]),
    ] {
        let (mut rig, keys) = figure();
        let mut index = 0..;
        rig.clips[0].channels.retain(|_| tracks.contains(&index.next().unwrap()));
        assert_eq!(rig.moved_by_clips(&keys), moved, "{tracks:?}");
        let (small, packed) = pack(&rig, &keys, 11);
        assert_eq!(small.moved_by_clips(Keys { exact: &[], packed: &packed }), moved, "{tracks:?} packed");
    }
}

#[test]
fn a_damaged_block_is_refused() {
    let (rig, keys) = figure();
    let (mut small, packed) = pack(&rig, &keys, 9);
    let refused = |rig: &Rig, words: &[u32]| rig.validate(Keys { exact: &[], packed: words }).is_err();
    assert!(!refused(&small, &packed));
    assert!(refused(&small, &packed[..packed.len() - 1]));
    // Every header, track, start and first segment word matters or is a value.
    for i in 0..4 {
        for flip in [1, 1 << 16, 1 << 31] {
            let mut bad = packed.clone();
            bad[i] ^= flip;
            assert!(refused(&small, &bad), "word {i} {flip}");
        }
    }
    let starts = packed.iter().position(|&w| packed.get(w as usize).is_some() && w > 4 && packed[w as usize] == 9 * 16);
    let start = packed[starts.expect("the first segment")] as usize;
    let mut bad = packed.clone();
    bad[start] += 1;
    assert!(refused(&small, &bad));
    let mut twice = packed.clone();
    twice[4] = packed[5];
    assert!(refused(&small, &twice));
    small.packed = vec![[0, packed.len() as u32 + 1]];
    assert!(refused(&small, &packed));
    small.packed = vec![[u32::MAX, u32::MAX]];
    assert!(refused(&small, &packed));
}

#[test]
fn widths_cover_what_they_must() {
    for k in 1..4000 {
        let need = k as f32 / 4000.;
        let got = width(width_code(need));
        assert!(got >= need && got <= (need * 1.07).max(2e-5), "{need} {got}");
    }
    assert_eq!(width(width_code(1.)), 1.);
    assert!(width(width_code(0.)) < 2e-5);
}

#[test]
fn the_blend_turns_at_an_even_speed() {
    for degrees in [5f32, 30., 60.] {
        let end = Quat::from_rotation_x(degrees.to_radians());
        for k in 0..=20 {
            let f = k as f32 / 20.;
            let [x, y, z, w] = rotation([0., 0., 0.], [end.x, end.y, end.z], 3, f);
            let want = Quat::IDENTITY.slerp(end, f);
            assert!((x - want.x).abs().max((w - want.w).abs()) < 2e-5, "{degrees} {f}");
            assert_eq!([y, z], [0.; 2]);
        }
    }
}
