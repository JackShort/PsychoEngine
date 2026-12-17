use super::*;

fn plate() -> Value {
    json!({
        "kind":"drape","width":0.45,"hem":0.71,"length":0.82,"segments":[12,10],
        "depth":0.015,"wrap":0.021,"trail":0.114,
        "fabric":"silk","color":"#89323d","trim":{"color":"#ebbc74","width":0.022},
        "motion":{"name":"flow","seconds":1.6,"samples":12,"wind":[0.,0.,-1.8],"gust":[4.,0.,-1.]},
        "supports":[{"a":[0.,-0.23,0.128],"b":[0.,-0.52,0.127],"radius":0.172}]
    })
}

#[test]
fn motion_is_periodic_pinned_and_repeatable() {
    let (source, report) = create(&plate(), None).unwrap();
    let q = &report["quality"];
    assert!(q["contactProjections"].as_u64().unwrap() > 0);
    assert!(q["peakPinError"].as_f64().unwrap() < 1e-6);
    assert!(q["peakDisplacement"].as_f64().unwrap() > 0.015);
    assert!(q["peakSupportPenetration"].as_f64().unwrap() < 0.01);
    let repeat = create(&plate(), None).unwrap().1;
    assert_eq!(report, repeat);
    let capsule = source
        .finish("garment", &json!({"coarseTriangles":76,"threshold":125}))
        .unwrap();
    let i = &capsule.imported;
    let clip = &i.model.rig.clips[0];
    assert_eq!(clip.name, "flow");
    let mut pose = Pose::default();
    let mut sample = |t: f32| {
        i.model
            .rig
            .sample(&i.stream.keys, Some(0), t, false, &mut pose);
        let w = pose.weights(Some(0));
        assert_eq!(w.len(), 12);
        assert!((w.iter().sum::<f32>() - 1.).abs() < 1e-5);
        assert!(w.iter().all(|&v| (-1e-6..=1.).contains(&v)));
        assert!(w.iter().filter(|&&v| v > 1e-6).count() <= 4);
        w.to_vec()
    };
    assert_eq!(sample(0.), sample(clip.length));
    let dt = 0.0001;
    let previous = sample(clip.length - dt);
    let now = sample(0.);
    let next = sample(dt);
    for k in 0..12 {
        let delta = previous[k] - 2. * now[k] + next[k];
        assert!(delta.abs() / dt < 0.025);
    }
    for i in 1..=64 {
        sample(i as f32 * clip.length / 64.);
    }
    assert!(i.model.detail.is_some());
    for fine in [false, true] {
        let (g, ids) = geometry(i, fine, 0);
        let part = &i.model.pieces[0];
        assert_eq!(part.targets(fine).unwrap().scales.len(), 12);
        let mut peak = 0.0f32;
        let mut pins = 0;
        for &id in ids {
            let v = &g.vertices[id as usize];
            let (p, n) = part.deformed(g, fine, id, &pose);
            let d = p.distance(Vec3::from(v.pos));
            if v.uv[1] == 0. {
                assert!(d < 1e-6);
                pins += 1;
            }
            peak = peak.max(d);
            assert!(n.is_finite());
        }
        assert!(pins > 0 && peak > 0.01);
    }
}

#[test]
fn long_panels_restrain_stretch_while_allowing_the_hem_to_lift() {
    let garment = json!({
        "kind":"drape","width":0.364,"hem":0.798,"length":1.082,"segments":[26,18],
        "depth":0.026,"pleats":4.12,"wrap":0.023,"trail":0.218,"fabric":"silk",
        "motion":{"samples":20,"wind":[0.31,0.33,-3.26],"gust":[4.42,0.63,-2.93]},
        "supports":[
            {"a":[0.,-0.246,0.12],"b":[0.,-0.58,0.09],"radius":0.162},
            {"a":[0.,-0.648,0.104],"b":[0.,-0.85,0.166],"radius":0.208}
        ]
    });
    let (_, report) = create(&garment, None).unwrap();
    let q = &report["quality"];
    assert_eq!(q["pinned"], 27);
    assert_eq!(q["solvedPhaseChecks"], 80);
    assert!(q["peakSupportPenetration"].as_f64().unwrap() < 1e-6);
    assert!(q["peakStretch"].as_f64().unwrap() < 0.05);
    assert!(q["peakCompression"].as_f64().unwrap() < 0.05);
    assert!(q["peakDisplacement"].as_f64().unwrap() > 0.2);
}

#[test]
fn fixed_cloth_keeps_its_geometry_without_animation_storage() {
    let (s, r) = create(
        &json!({"kind":"drape","fabric":"wool","segments":[8,5]}),
        None,
    )
    .unwrap();
    assert_eq!(r["samples"], 0);
    assert!(s.rig.clips.is_empty() && s.keys.is_empty() && s.pieces[0].targets.is_empty());
    let layers = material::parse(&s.maps[0]).unwrap();
    assert_eq!(layers.len(), 3);
    assert_eq!(
        s.pieces[0].material.shading.unwrap().family,
        world::shading::Family::Fabric
    );
    for t in layers {
        let sample = t.decode().unwrap();
        assert!(sample.response.chunks_exact(4).all(|xyzm| xyzm[3] == 0));
    }
}

#[test]
fn invalid_supports_and_expensive_panels_fail_before_publication() {
    for v in [
        json!({"segments":[4,0]}),
        json!({"segments":[4,6],"pleats":3.}),
        json!({"depth":0.173}),
        json!({"supports":[{"a":[0.,0.,0.],"b":[0.,0.,0.],"radius":0.14}]}),
        json!({"motion":{"samples":65}}),
        json!({"trim":{"color":"gold","width":0.02}}),
        json!({"motion":{"seconds":8.},"segments":[48,32]}),
        json!({"motion":{"gust":[0.,0.,0.],"friction":5.}}),
    ] {
        assert!(create(&v, None).is_err(), "{v}");
    }
}
