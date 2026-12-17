use super::*;
use crate::visual::evaluator::Local;
use crate::visual::joints::{Blend, Influence, Layers};

fn mount() -> Animation {
    let mut rest = vec![[0., MOUNT, 0.]; 32];
    for (i, k) in [8, 13, 18, 23].into_iter().enumerate() {
        for j in 0..5 {
            let z = if i < 2 { 0.59 } else { -0.72 };
            rest[k + j] = [
                if i % 2 == 0 { 0.35 } else { -0.35 },
                [1.1, 0.65, 0.25, 0.099, 0.03][j],
                z + [0., 0.2, -0.045, 0., 0.04][j],
            ];
        }
    }
    let info = Info {
        kind: "horse".into(),
        names: (0..32).map(|i| format!("node{i}")).collect(),
        rest,
        clips: vec![ClipInfo {
            name: "idle".into(),
            length: 1.,
            samples: 2,
            stride: 0.,
        }],
        vertices: [0; 3],
        indices: [0; 3],
    };
    Animation {
        info,
        clips: vec![vec![Key::new(Mat4::IDENTITY); 64]],
    }
}

#[test]
fn late_control_does_not_change_earlier_contact_chains() {
    let rig = mount();
    let mut drive = Drive::default();
    drive.motion.speed = 1.3;
    drive.motion.cycle = 0.42;
    drive.ride = true;
    let terrain = crate::Terrain::default();
    let core = drive.mount(&terrain, Some(&rig), Blend::default());

    let mut layer = Layers::default();
    let tip = 31;
    layer.after.insert(
        tip,
        Influence {
            owner: 17,
            weights: [1., 0., 0.],
            target: Local {
                translation: [0., 0.1, 0.2],
                ..Default::default()
            },
        },
    );
    let moved = drive.mount(&terrain, Some(&rig), Blend::exact(Some(&layer), false));
    for (i, (a, b)) in core.into_iter().zip(moved).enumerate() {
        if i == 16 + tip as usize {
            assert_ne!(a, b)
        } else {
            assert_eq!(a, b, "unrelated node {i}");
        }
    }
}

#[test]
fn sparse_late_root_matches_full_solver_and_preserves_input_pose() {
    let terrain = crate::Terrain::default();
    let rig = mount();
    let mut drive = Drive::default();
    drive.base = [1.1, 0.2, 3.];
    drive.ride = true;
    drive.size = 1.;
    drive.motion.heading = 1.24;
    drive.motion.cycle = 0.14;
    drive.motion.speed = 0.86;
    let mut controls = Layers::default();
    for (i, w) in [(0, 0.5), (7, 0.01), (19, 0.86), (23, 0.35)] {
        controls.after.insert(
            i,
            Influence {
                owner: 3,
                weights: [w, w, w],
                target: Local {
                    translation: [0.03, 0.021, -0.033],
                    rotation: Quat::from_rotation_z(0.05).to_array(),
                    scale: [1.02, 0.99, 0.98],
                },
            },
        );
    }
    let exact = Blend::exact(Some(&controls), false);
    let core = drive.mount(&terrain, Some(&rig), Blend::default());
    let mut late = core;
    drive.late(&rig, &mut late, exact);
    let full = drive.mount(&terrain, Some(&rig), exact);
    assert_ne!(full, core);
    assert_eq!(full, late);
    assert_eq!(drive.mount(&terrain, Some(&rig), Blend::default()), core);
    for i in 0..32 {
        let (world, local) = drive.record(&rig, &late, i).unwrap();
        assert!(world.is_finite() && local.matrix().is_finite())
    }
}

fn pedestrian() -> Animation {
    let mut rest = vec![[0., 1., 0.]; HUMAN_LINKS.len()];
    for (i, side) in [(-0.14, 16), (0.14, 20)] {
        for (joint, (y, z)) in [(0.98, 0.), (0.55, 0.12), (0.109, 0.), (0.047, 0.16)]
            .into_iter()
            .enumerate()
        {
            rest[side + joint] = [i, y, z];
        }
    }
    let mut clips = Vec::new();
    let mut keys = Vec::new();
    for i in 0..4 {
        let mut frames = Vec::new();
        for frame in 0..9 {
            for joint in 0..rest.len() {
                let swing = sin((frame as f32 / 9. + (joint / 4) as f32 * 0.5) * TAU);
                frames.push(Key::new(
                    tr(0., 0.061 * swing.max(0.), swing * (0.1 + i as f32 * 0.028))
                        * rot(swing * 0.02),
                ))
            }
        }
        keys.push(frames);
        clips.push(ClipInfo {
            name: format!("clip{i}"),
            length: 1.3 + i as f32 * 0.01,
            samples: 9,
            stride: 0.,
        })
    }
    Animation {
        info: Info {
            kind: "human".into(),
            names: (0..rest.len()).map(|i| format!("joint{i}")).collect(),
            rest,
            clips,
            vertices: [0; 3],
            indices: [0; 3],
        },
        clips: keys,
    }
}

#[test]
fn support_projection_matches_full_pose_at_every_sample() {
    let terrain = [
        crate::Terrain::default(),
        crate::Terrain::valley(),
        crate::Terrain {
            form: crate::Landform::Hills,
            ..Default::default()
        },
        crate::Terrain {
            field: Some(crate::terrain::HeightField {
                origin: [-2., -2.],
                spacing: 2.,
                columns: 3,
                rows: 3,
                cm: vec![0, 9, 18, 23, 11, 2, 1, -10, -12],
            }),
            ..Default::default()
        },
    ];
    for rig in [pedestrian(), mount()] {
        for t in &terrain {
            let mut drive = Drive {
                ride: rig.info.kind == "horse",
                seed: 0.73,
                size: 1.,
                ..Default::default()
            };
            for tick in 0..144 {
                let a = tick as f32 * 0.039;
                drive.seconds = tick as f32 / 60.;
                drive.base = t.position(1.9 * sin(a), 1.84 * sin(a * 0.41)).to_array();
                drive.motion.heading = a * 1.71;
                drive.motion.guard = 0.5 + 0.5 * sin(a);
                drive.motion.speed = [0., 0.7, 1.5, 2.4, 3.1, 5.9][(tick / 8) % 6];
                drive.motion.cycle = (a * 0.87).fract();
                drive.motion.clip = (tick / 6) % 8;
                let projected = drive.advance_contacts(t, &rig).unwrap();
                let full = if drive.ride {
                    drive.mount(t, Some(&rig), Blend::default())
                } else {
                    drive.person(t, Some(&rig), Blend::default(), None)
                };
                let points = drive.contacts(&rig, &full).unwrap();
                let bits = |v: [[f32; 3]; 4]| v.map(|row| row.map(f32::to_bits));
                assert_eq!(
                    bits(points),
                    bits(projected),
                    "{} {:?} tick {tick}",
                    rig.info.kind,
                    t.form
                );
                drive.supports = Some(projected);
            }
        }
    }
}
