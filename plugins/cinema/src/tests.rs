use super::*;

fn sequence() -> Sequence {
    serde_json::from_value(json!({"version":1,"fps":[30000,1001],"sensorMm":36,
        "shots":[{"id":"a","range":[0,10],"camera":"camera"},
                 {"id":"b","range":[10,18],"camera":"camera"}]}))
    .unwrap()
}
#[test]
fn rational_boundaries_never_accumulate_audio_rounding() {
    let mut seq = sequence();
    let mut total = 0;
    for i in 0..18_000 {
        let width = seq.sample(i + 1) - seq.sample(i);
        assert!([1601, 1602].contains(&width));
        total += width;
    }
    assert_eq!(total, 28_828_800);
    assert_eq!(total, seq.sample(18_000));
    assert_eq!(
        seq.sample(163) - seq.sample(117),
        seq.sample(163) - seq.sample(118) + seq.sample(118) - seq.sample(117)
    );
    seq.fps = [24000, 1001];
    assert_eq!(seq.sample(4), 8008);
    seq.fps = [24, 1];
    assert_eq!(seq.sample(576), 1_152_000);
    assert_eq!(sheet::timecode(364, seq.fps), "00:00:15:04");
}
#[test]
fn cuts_half_open_and_explicit_dissolve_weights() {
    let p = project::template("blank").unwrap();
    let mut seq = sequence();
    seq.validate(&p).unwrap();
    assert_eq!(seq.views(9)[0].0.id, "a");
    assert_eq!(seq.views(10)[0].0.id, "b");
    assert!(seq.views(18).is_empty());
    seq.shots[1].range[0] = 8;
    assert!(seq.validate(&p).is_err());
    seq.shots[1].dissolve = 2;
    seq.validate(&p).unwrap();
    assert_eq!(
        seq.views(8).iter().map(|v| v.1).collect::<Vec<_>>(),
        [0.75, 0.25]
    );
    assert_eq!(
        seq.views(9).iter().map(|v| v.1).collect::<Vec<_>>(),
        [0.25, 0.75]
    );
    seq.shots[1].speed = 0.;
    assert!(seq.validate(&p).is_err());
    seq.shots[1].mute_events = true;
    seq.validate(&p).unwrap();
    assert_eq!(seq.shots[1].time(&seq, 9.), seq.shots[1].time(&seq, 15.));
}
#[test]
fn cubic_deltas_keys_and_shortest_rotations() {
    let track: timeline::Track = serde_json::from_value(json!({"interpolation":"cubic","keys":[
        {"frame":0,"value":1,"outTangent":1},{"frame":4,"value":5,"inTangent":1}],
        "additive":[{"weight":0.25,"keys":[{"frame":0,"value":4}]}]}))
    .unwrap();
    assert_eq!(track.value(-1.).x, 2.);
    assert_eq!(track.value(1.).x, 3.);
    assert_eq!(track.value(4.).x, 6.);
    let spin: timeline::Track = serde_json::from_value(json!({"keys":[
        {"frame":0,"value":[0,0,0,1]},{"frame":4,"value":[0,0,0,-1]}]}))
    .unwrap();
    assert_eq!(spin.value(2.).w.abs(), 1.);
}
#[test]
fn preview_sampling_preserves_order_without_mixing_holes() {
    let seq = sequence();
    let a = json!({"frames":[15,8,15,13],"width":320,"height":180});
    let s = Settings::new(&a, &seq, true).unwrap();
    assert_eq!(s.frames, [8, 13, 15]);
    assert_eq!(s.selection, [15, 8, 15, 13]);
    assert!(!s.has("wav"));
    let mut a = a;
    a["outputs"] = json!(["png", "wav"]);
    assert!(Settings::new(&a, &seq, false).is_err());
    let (_, frames) = plan::select(&seq, &json!({"shot":"b","stride":3}), true).unwrap();
    assert_eq!(frames, [10, 13, 16]);
    assert!(plan::select(&seq, &json!({"stride":0}), true).is_err());
    assert!(plan::select(&seq, &json!({"range":[5,2]}), true).is_err());
}
#[test]
fn pcm_and_display_encodings_are_readable() {
    let wave = media::wav(&[[0., -1.], [1., 0.5]]).unwrap();
    media::validate_wav(&wave, 2).unwrap();
    assert_eq!(wave.len(), 52);
    assert_eq!(&wave[44..], &[0, 0, 0, 128, 255, 127, 0, 64]);
    assert!(media::validate_wav(&wave, 3).is_err());
    assert!(media::validate_wav(&wave[..40], 2).is_err());
    let look = media::Look::from_sample(&json!({"views":[{"weight":1,"camera":{"exposure":1}}]})).unwrap();
    let png = media::display(8, 4, &[[0.2, 0.1, 0.05, 1.]; 32], look, None).unwrap();
    let image = engine::image::Image::decode(&png).unwrap();
    assert_eq!((image.w, image.h), (8, 4));
    assert!(image.pixels.iter().all(|p| p[0] > p[1] && p[1] > p[2]));
}
/// A frame with highlights that glow over their neighbors, and a grade that uses the place.
fn shining(w: u32, h: u32) -> (Vec<[f32; 4]>, media::Look) {
    let data = (0..w * h).map(|i| {
        let [r, g, b] = [1, 2, 3].map(|k| world::mix(i * 3 + k) as f32 / 4294967296.);
        let bright = if i % 97 == 0 { 9. } else { 0.7 };
        [r * bright, g * bright, b * bright, 1.]
    }).collect();
    let grade = json!({"bloom":0.4,"bloomThreshold":0.8,"sharpen":0.5,"grain":2.0,"vignette":0.3});
    (data, media::Look::from_sample(&json!({"views":[{"weight":1,"camera":{"exposure":1.1,"grade":grade}}]})).unwrap())
}
#[test]
fn a_picture_is_the_same_with_any_number_of_threads() {
    // One row, less than a block of the glow, and sizes that no block divides.
    for (w, h) in [(1, 1), (5, 3), (64, 1), (3, 70), (333, 187)] {
        let (data, look) = shining(w, h);
        let make = |threads| world::parallel::with_threads(threads, || media::display(w, h, &data, look, None).unwrap());
        let alone = make(1);
        for threads in [2, 3, 8, 16] {
            assert!(make(threads) == alone, "{w}x{h} with {threads} threads");
        }
    }
}
#[test]
fn settings_validate_structure_and_allow_high_end_mastering() {
    let seq = sequence();
    for args in [
        json!({"width":32}),
        json!({"width":65}),
        json!({"tileSize":0}),
        json!({"spatial":0}),
        json!({"temporal":0}),
        json!({"passes":["depth","depth"]}),
        json!({"contactSheet":{"columns":0}}),
        json!({"contactSheet":{"overlays":["unknown"]}}),
        json!({"shadows":3000}),
    ] {
        assert!(Settings::new(&args, &seq, false).is_err(), "{args}");
    }
    for args in [
        json!({"width":4096,"height":2304}),
        json!({"spatial":32,"temporal":32}),
        json!({"contactSheet":{"columns":9}}),
        json!({"shadows":8192}),
    ] {
        assert!(Settings::new(&args, &seq, false).is_ok(), "{args}");
    }
    let phases = |temporal, spatial, own_times| {
        let args = json!({"temporal":temporal,"spatial":spatial});
        let settings = Settings { own_times, ..Settings::new(&args, &seq, false).unwrap() };
        settings.phases(settings.spatial).collect::<Vec<_>>()
    };
    assert_eq!(phases(2, 2, Some(1)), [-0.375, -0.125, 0.125, 0.375], "one copy per sample");
    assert_eq!(phases(2, 2, Some(1)), phases(4, 1, None));
    assert_eq!(phases(2, 2, None), [-0.25, -0.25, 0.25, 0.25], "older plans keep theirs");
    assert_eq!(phases(1, 3, Some(1)), [0.; 3], "a frozen picture");
}
fn ramp(rate: Value, muted: bool) -> Sequence {
    serde_json::from_value(json!({"version":1,"fps":[24,1],"shots":[
        {"id":"ramp","camera":"camera","range":[0,8],"muteEvents":muted,"tracks":{"speed":rate}}
    ]}))
    .unwrap()
}
#[test]
fn shutter_times_and_pcm_share_one_inverse_rate_map() {
    let p = project::template("blank").unwrap();
    let seq = ramp(
        json!({"keys":[{"frame":0,"value":0.5},{"frame":8,"value":1.5}]}),
        false,
    );
    seq.validate(&p).unwrap();
    let s = &seq.shots[0];
    assert_eq!(seq.take_end(), 20);
    for i in 0..=512 {
        let x = i as f64 / 64.;
        let t = s.time(&seq, x);
        assert!((t - seq.ticks(0.5 * x + x * x / 16.)).abs() < 1e-12);
        assert!((s.event_time(&seq, t) - seq.ticks(x)).abs() < 1e-11);
    }
    let layered = ramp(
        json!({"interpolation":"cubic","keys":[
        {"frame":0,"value":1.0,"outTangent":0.2},{"frame":8,"value":1.6,"inTangent":-0.25}],
        "additive":[{"weight":0.7,"keys":[{"frame":0,"value":0.0},{"frame":3,"value":0.5},
        {"frame":4,"value":1.2,"interpolation":"hold"},{"frame":6,"value":-0.3}]}]}),
        false,
    );
    layered.validate(&p).unwrap();
    let s = &layered.shots[0];
    for i in 0..256 {
        let frame = (i as f64 + 0.5) / 32.;
        let h = 0.00001;
        let velocity =
            (s.time(&layered, frame + h) - s.time(&layered, frame - h)) / layered.ticks(2. * h);
        assert!((velocity - s.number("speed", frame, 0.)).abs() < 1e-7);
        assert!(
            (s.event_time(&layered, s.time(&layered, frame)) - layered.ticks(frame)).abs() < 1e-10
        );
    }
}
#[test]
fn reversal_coverage_includes_interior_extrema() {
    let p = project::template("blank").unwrap();
    let rate = json!({"keys":[{"frame":0,"value":1.0},{"frame":8,"value":-1.0}]});
    assert!(ramp(rate.clone(), false).validate(&p).is_err());
    let seq = ramp(rate, true);
    seq.validate(&p).unwrap();
    assert_eq!(seq.take_end(), 5);
    assert_eq!(seq.shots[0].time(&seq, 8.), 0.);
    let under = ramp(
        json!({"keys":[{"frame":0,"value":-1.0},{"frame":8,"value":1.0}]}),
        true,
    );
    assert!(under.validate(&p).is_err());
    let fast = ramp(
        json!({"interpolation":"cubic","keys":[{"frame":0,"value":1.0,"outTangent":7.},
        {"frame":8,"value":1.0,"inTangent":-7.}]}),
        true,
    );
    assert!(fast.validate(&p).is_err());
}
#[test]
fn grade_layers_dissolve_in_linear_display_space() {
    use world::grading::{Grade,srgb};
    let p = project::template("blank").unwrap();
    let mut seq = sequence();
    let shot = &mut seq.shots[0];
    shot.grade = Some(Grade::default());
    shot.tracks.insert("grade.whiteBalance".into(),
        serde_json::from_value(json!([1,0.75,0.95])).unwrap());
    shot.tracks.insert("grade.stops".into(),
        serde_json::from_value(json!({"keys":[{"frame":0,"value":-1},{"frame":9,"value":1}]})).unwrap());
    seq.validate(&p).unwrap();
    seq.shots[0].tracks.insert("grade.gamma".into(),
        serde_json::from_value(json!([1,1,1])).unwrap());
    assert!(seq.validate(&p).is_err());
    let shot = |gain, weight|json!({"weight":weight,"camera":{"exposure":1,
            "grade":{"curve":"linear","gain":gain,"vignette":0,"sharpen":0,"bloom":0,"grain":0}}});
    let look = media::Look::from_sample(&json!({"views":[
        shot([1,0,0],0.75),shot([0,1,1],0.25)]})).unwrap();
    let png = media::display(16,8,&[[0.5,0.5,0.5,1.];128], look, None).unwrap();
    let image=engine::image::Image::decode(&png).unwrap();
    let channel=|x| (srgb(x)*255.).round() as u8;
    let expected=[channel(0.375),channel(0.125),channel(0.125)];
    assert!(image.pixels.iter().all(|p|p[..3]==expected));
    assert!(media::Look::from_sample(&json!({"views":[shot([1,0,0],0.25)]})).is_err());
}
#[test]
fn shot_param_tracks_validate_and_match_realtime_sequence() {
    let mut p = project::template("blank").unwrap();
    p.game.play.as_mut().unwrap().params.insert(
        "fuse.progress".into(),
        serde_json::from_value(json!({"type":"number","default":0.0,"min":0.0,"max":1.0,"slot":0})).unwrap(),
    );
    let raw = json!({
        "version": 1,
        "title": "Shared Shot",
        "fps": [24, 1],
        "sensorMm": 36,
        "aspect": [16, 9],
        "shots": [{
            "id": "hold",
            "range": [0, 24],
            "startTick": 0,
            "speed": 0,
            "muteEvents": true,
            "tracks": {
                "eye": {"interpolation":"linear","keys":[{"frame":0,"value":[0,2,6]},{"frame":24,"value":[6,2,6]}]},
                "target": [0, 1, 0],
                "focalMm": 35
            },
            "params": {
                "fuse.progress": {"interpolation":"linear","keys":[{"frame":0,"value":0.0},{"frame":24,"value":1.0}]}
            }
        }, {
            // Names for places mean the same in a film, in a page and in a running game.
            "id": "bound",
            "range": [24, 48],
            "startTick": 0,
            "speed": 0,
            "muteEvents": true,
            "follow": "post",
            "lookAt": "face",
            "local": true,
            "focusOn": "face",
            "focusFrom": "post",
            "grade": {"stops": 0.5},
            "tracks": {
                "eye": [0.4, 0.3, 5],
                "target": [0.1, 0.2, 0],
                "aperture": 2,
                "clearance": 9,
                "focusOffset": [0, 0.1, 0.2],
                "focusMix": {"keys":[{"frame":24,"value":0},{"frame":48,"value":1}]},
                "grade.contrast": {"keys":[{"frame":24,"value":1},{"frame":48,"value":1.5}]}
            }
        }, {
            // So do what keeps things in the picture, the horizon and the mix.
            "id": "both",
            "range": [48, 72],
            "startTick": 0,
            "speed": 0,
            "muteEvents": true,
            "follow": "crown",
            "framing": {"subjects": ["block", "crown"], "safe": [0.1, 0.1, 0.9, 0.8], "lensMm": [20, 60], "maxOffset": [2, 1, 4]},
            "stabilization": {"version": 1, "mode": "worldUp", "up": [0.2, 1, 0]},
            "tracks": {
                "eye": {"keys":[{"frame":48,"value":[1,2,5]},{"frame":72,"value":[-3,1,2]}]},
                "target": [3, 0.5, -4],
                "focalMm": 60,
                "roll": 0.2,
                "gain.music": {"keys":[{"frame":48,"value":1},{"frame":72,"value":0.2}]},
                "gain.master": 0.5
            }
        }, {
            "id": "over",
            "range": [72, 96],
            "startTick": 0,
            "speed": 0,
            "muteEvents": true,
            "framing": {"subjects": ["block", "crown"], "locks": ["lens"]},
            "stabilization": {"version": 1, "mode": "transport"},
            "tracks": {
                "eye": {"keys":[{"frame":72,"value":[3,9,0]},{"frame":84,"value":[3.01,9.5,-4]},{"frame":96,"value":[5,9,-9]}]},
                "target": [3, 0.5, -4],
                "focalMm": 40
            }
        }],
        "bindings": {
            "face": {"entity": "hat", "offset": [0.1, 1.2, 0.3]},
            "crown": {"entity": "hat", "socket": "top", "offset": [0, 0.1, 0], "size": [0.6, 0.5, 0.4]},
            "block": {"entity": "post", "socket": "center"}
        }
    });
    for (id, parent, t) in [
        ("post", None, json!({"translation":[3,0,-4],"rotation":[0,0.6,0,0.8]})),
        ("hat", Some("post"), json!({"translation":[0.2,0.5,-2],"rotation":[0.6,0,0,0.8],"scale":[1.5,1.5,1.5]})),
    ] {
        let v = json!({"kind":"box","size":[0.5,1.5,0.7],"translation":[0,0.8,0],"color":"#ffffff"});
        let e = json!({"id":id,"name":id,"parent":parent,"components":{"Transform":t,"Visual":v}});
        p.scene.entities.push(serde_json::from_value(e).unwrap());
    }
    let seq: timeline::Sequence = serde_json::from_value(raw.clone()).unwrap();
    seq.validate(&p).unwrap();

    // Same authored JSON loads and matches in world::sequence::SequencePlayer!
    let rt_seq: world::sequence::Sequence = serde_json::from_value(raw).unwrap();
    let code = world::cook_rules(&engine::kit::program(&p).unwrap()).unwrap();
    let run = world::Run::new(&p, &code, p.game.seed, 0).unwrap();
    let rt_player = world::sequence::SequencePlayer::load(&p, rt_seq).unwrap();
    let rt_sample = rt_player.evaluate(&p, &run, 12.0).unwrap();

    let take = clock::Take::record(&p, &code, &seq, &p, &json!({"recording": run.recording()}), None, None).unwrap();
    let director = clock::Director { p: &p, seq: &seq, take: &take, width: 1280, height: 720 };
    let film_sample = director.describe(12).unwrap();
    let film_cam = &film_sample["views"][0]["camera"];
    assert!((film_cam["eye"][0].as_f64().unwrap() - f64::from(rt_sample.camera.eye[0])).abs() < 1e-4);
    assert!((film_cam["fov"].as_f64().unwrap() - f64::from(rt_sample.camera.fov)).abs() < 1e-3);
    assert!((film_cam["params"]["fuse.progress"].as_f64().unwrap() - 0.5).abs() < 1e-5);
    assert_eq!(rt_sample.params["fuse.progress"], world::ParamValue::Number(0.5));

    // The game's own player reads the same shot without what counts in recorded ticks.
    let mut own = serde_json::to_value(&rt_player.sequence).unwrap();
    for shot in own["shots"].as_array_mut().unwrap() {
        shot["speed"] = json!(1);
    }
    let mut game = p.clone();
    game.game.play.as_mut().unwrap().sequences.insert("own".into(), own);
    let program = &world::cutscene::programs(&game)["own"];
    let see = world::sequence::aim::Sight {
        pose: &|_| None,
        bone: &|_, _| None,
        shift: Default::default(),
        ground: Some(p.game.terrain()),
        grade: Default::default(),
        trail: None,
    };
    for frame in [24, 30, 36, 47] {
        let film = &director.describe(frame).unwrap()["views"][0]["camera"];
        let page = rt_player.evaluate(&p, &run, f64::from(frame)).unwrap().camera;
        let game = program.lens(f64::from(frame), &page, &see);
        assert!(film["terrainCorrectionMeters"].as_f64().unwrap() > 1.);
        for lens in [&page, &game] {
            for (key, at) in [("eye", lens.eye), ("target", lens.target)] {
                for i in 0..3 {
                    let wanted = film[key][i].as_f64().unwrap();
                    assert!((wanted - f64::from(at[i])).abs() < 1e-3, "{key} {at:?} at {frame}, a film has {}", film[key]);
                }
            }
            assert_eq!(json!(lens.grade.unwrap()), film["grade"], "frame {frame}");
        }
        let focus = f64::from(game.optics.unwrap().focus_meters);
        assert!((film["focusMeters"].as_f64().unwrap() - focus).abs() < 2e-3 * focus, "{focus} at {frame}: {}", film["focusMeters"]);
    }
    let own = rt_player.evaluate(&p, &run, 0.).unwrap().camera;
    let mut trail = None;
    let (mut moved, mut wider) = (false, false);
    for frame in 48..96 {
        let film = &director.describe(frame).unwrap()["views"][0]["camera"];
        // A tick for each frame, as the horizon goes on from the one before.
        trail = program.trail(f64::from(frame), trail.as_ref(), 2.5, &own, &see);
        let lens = program.lens(f64::from(frame), &own, &world::sequence::aim::Sight { trail: trail.as_ref(), ..see });
        let near = |key: &Value, at: [f32; 3], what: &str| {
            for i in 0..3 {
                let wanted = key[i].as_f64().unwrap();
                assert!((wanted - f64::from(at[i])).abs() < 1e-4, "{what} {at:?} at {frame}, a film has {key}");
            }
        };
        near(&film["eye"], lens.eye, "eye");
        near(&film["target"], lens.target, "target");
        assert!((film["fov"].as_f64().unwrap() - f64::from(lens.fov)).abs() < 1e-3, "frame {frame}: {} and {}", film["fov"], lens.fov);
        let [eye, target] = [lens.eye, lens.target].map(glam::Vec3::from_array);
        let ahead = (target - eye).normalize();
        let side = ahead.cross(lens.upright()).normalize();
        let up = side.cross(ahead) * lens.roll.cos() - side * lens.roll.sin();
        near(&film["stabilization"]["up"], up.to_array(), "up");
        moved |= film["framing"]["offsetMeters"][2].as_f64().unwrap() > 0.1;
        wider |= film["framing"]["focalMm"] != film["framing"]["authoredFocalMm"];
        if frame < 72 {
            let g = lens.gains.unwrap();
            assert!((film["gains"]["music"].as_f64().unwrap() - f64::from(g.music)).abs() < 1e-6 && g.master == 0.5 && g.ui == 1.);
        } else {
            assert!(lens.gains.is_none());
        }
        // The page knows no frames before, so it can only take over what doesn't need them.
        if frame < 72 {
            let page = rt_player.evaluate(&p, &run, f64::from(frame)).unwrap().camera;
            near(&film["eye"], page.eye, "eye of the page");
            near(&json!(lens.up), page.up.unwrap(), "up of the page");
        }
    }
    assert!(moved && wider);
}
#[test]
fn a_recording_of_another_version_of_the_engine_films_if_it_ends_the_same() {
    let p = project::template("blank").unwrap();
    let code = world::cook_rules(&engine::kit::program(&p).unwrap()).unwrap();
    let mut run = world::Run::new(&p, &code, p.game.seed, 0).unwrap();
    run.advance(120).unwrap();
    let seq: timeline::Sequence = serde_json::from_value(json!({
        "version": 1, "title": "Old", "fps": [24, 1], "sensorMm": 36, "aspect": [16, 9],
        "shots": [{"id": "a", "range": [0, 24], "tracks": {"eye": [0, 3, 8], "target": [0, 1, 0]}}]
    }))
    .unwrap();
    let now = run.recording();
    let film = |r: &world::Recording| clock::Take::record(&p, &code, &seq, &p, &json!({"recording": r}), None, None);
    // Its scripts had another form, so its identity and its seal differ.
    let old = world::Recording { simulation: "0".repeat(64), integrity: "1".repeat(64), ..now.clone() };
    // The film goes on with a recording of this version.
    assert_eq!(film(&old).unwrap().recording, now);
    let other = world::Recording { digest: "2".repeat(64), seen: String::new(), ..old };
    let told = film(&other).err().unwrap().to_string();
    assert!(told.contains("another version of the engine") && told.contains("Record it again"), "{told}");
    // One of this version still has to agree in everything.
    let changed = world::Recording { integrity: "1".repeat(64), ..now };
    assert!(film(&changed).err().unwrap().to_string().contains("recording integrity"));
}
#[test]
fn clearance_lifts_a_camera_from_flat_ground_but_not_in_void_3d_rooms() {
    let sample_eye_y = |p: &world::Project, x: f64, y: f64, look: f64| -> f64 {
        let code = world::cook_rules(&engine::kit::program(p).unwrap()).unwrap();
        let run = world::Run::new(p, &code, p.game.seed, 0).unwrap();
        let seq: timeline::Sequence = serde_json::from_value(json!({
            "version": 1, "title": "Clearance", "fps": [24, 1], "sensorMm": 36, "aspect": [16, 9],
            "shots": [{"id": "hold", "range": [0, 24], "startTick": 0, "speed": 0, "muteEvents": true,
                "tracks": {"eye": [x, y, 0], "target": [x, look, -3], "clearance": 1}}]
        }))
        .unwrap();
        seq.validate(p).unwrap();
        let take = clock::Take::record(p, &code, &seq, p, &json!({"recording": run.recording()}), None, None).unwrap();
        let director = clock::Director { p, seq: &seq, take: &take, width: 1280, height: 720 };
        let sample = director.describe(12).unwrap();
        sample["views"][0]["camera"]["eye"][1].as_f64().unwrap()
    };

    // Flat heightfield at y = 3 lifts a buried camera to elevation + clearance = 4, leaving elevated cameras alone.
    let mut flat = project::template("blank").unwrap();
    flat.game.terrain = Some(serde_json::from_value(json!({"form":"flat","elevation":3})).unwrap());
    assert!((sample_eye_y(&flat, 10., -1., 6.) - 4.).abs() < 1e-3);
    assert!((sample_eye_y(&flat, 10., 6., 6.) - 6.).abs() < 1e-3);

    // On a Void baseline with 3D floor/ceiling slabs, a camera inside an underground room at y = -1 is not falsely lifted.
    let mut room = project::template("blank").unwrap();
    room.game.terrain = Some(serde_json::from_value(json!({"form":"void","water":"dry"})).unwrap());
    for (id, y) in [("lower_floor", -2.5), ("upper_slab", 3.0)] {
        room.scene.entities.push(serde_json::from_value(json!({
            "id": id,
            "name": id,
            "components": {
                "Transform": {"translation": [10.0, y, 0.0]},
                "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [10.0, 0.25, 10.0]}}
            }
        })).unwrap());
    }
    for x in [0., 10.] {
        let eye = sample_eye_y(&room, x, -1., -1.);
        assert!((eye - -1.).abs() < 1e-3, "void 3D room lifted camera at x={x}: {eye}");
    }
}

/// The listener of a film through the game's camera jumps where the game cuts. One at a camera of
/// the film glides on.
#[test]
fn the_listener_of_a_film_jumps_with_the_games_camera() {
    let mut p = world::fixtures::example();
    let source = r#"return {step(f){const x=f.tick<60?f.tick*0.1:200
        return {state:{},camera:{eye:[x,3,40],target:[x,3,0],fov:55,cut:f.tick===60}}}}"#;
    p.scripts.insert(p.game.rules.clone(), source.into());
    p.game.play.get_or_insert_default();
    let code = world::cook_rules(source).unwrap();
    for (shot, wanted) in [(json!({"camera":"game"}), vec![0, 24]), (json!({"tracks":{"eye":[0,3,9],"target":[0,3,0]}}), vec![0])] {
        let mut shot = shot;
        shot["id"] = json!("a");
        shot["range"] = json!([0, 120]);
        let seq: timeline::Sequence = serde_json::from_value(json!({
            "version":1,"title":"Cuts","fps":[24,1],"sensorMm":36,"aspect":[16,9],"shots":[shot]
        }))
        .unwrap();
        let folder = takes_folder();
        // The second take reads the cut from a checkpoint.
        for _ in 0..2 {
            let take = clock::Take::record(&p, &code, &seq, &p, &json!({}), None, Some(&folder)).unwrap();
            let director = clock::Director { p: &p, seq: &seq, take: &take, width: 1280, height: 720 };
            let mix = director.audio(&Settings::new(&json!({"outputs":["png","wav"]}), &seq, false).unwrap()).unwrap();
            let cuts = mix["listeners"].as_array().unwrap().iter().enumerate().filter(|(_, l)| l["cut"] == true).map(|(i, _)| i);
            assert_eq!(cuts.collect::<Vec<_>>(), wanted);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
}

/// The frame of a streamed level moves by whole cells. A shot goes on as if nothing had happened.
#[test]
fn film_cameras_keep_their_place_when_the_frame_origin_moves() {
    let mut p = project::template("blank").unwrap();
    p.game.terrain = Some(serde_json::from_value(json!({"form":"flat","water":"dry"})).unwrap());
    p.game.play = Some(
        serde_json::from_value(json!({"state":{},"physics":{"gravity":[0,0,0]},"levels":{
            "version":1,"initial":"start","shared":["camera","hero"],"references":["hero"],"scenes":{"start":{}},
            "cells":{"size":32,"origins":{"start":[0,0,0]},"focus":"hero",
                "terrain":{"segments":16,"seed":9,"relief":0,"ridges":0},
                "stream":{"extent":{"min":[-20,0,-4],"max":[20,0,4]},"assign":true}}}}))
        .unwrap(),
    );
    p.scene.entities = serde_json::from_value(json!([
        {"id":"camera","name":"Eye","components":{"Transform":{"translation":[40,6,9]},"Camera":{"target":[30,0,0],"fov":55}}},
        {"id":"lamp","name":"Lamp","components":{"Transform":{"translation":[30,2,0]},"Light":{"color":"#ffffff","lumens":900,"radius":9}}},
        {"id":"hero","name":"Hero","components":{"Transform":{"translation":[0,3,0]},
            "Body":{"velocity":[40,0,0],"linearDamping":0,"shape":{"type":"sphere","radius":0.4}},"Driver":{}}}
    ]))
    .unwrap();
    // Two sounds 10 m ahead of the hero, before and after its frame has moved.
    p.game.play.as_mut().unwrap().audio = json!({"cues":{"tap":{"preset":"tap"}}});
    let source = r#"return {step(f){const [x,y,z]=f.actors.hero.translation
        return {state:{},camera:{eye:[x,y+3,z+8],target:[x,y+1,z],fov:55,
            filmLights:[{mode:"add",id:"own",position:[x,y+4,z+1],linearRgb:[1,1,1],lumens:300,radius:5,scattering:0,spot:null}]},sounds:f.tick===70||f.tick===170?[{cue:"tap",at:[x+10,y,z]}]:[]}}}"#;
    p.scripts.insert(p.game.rules.clone(), source.into());
    let code = world::cook_rules(source).unwrap();
    let mut run = world::Run::new(&p, &code, p.game.seed, 0).unwrap();
    run.advance(200).unwrap();
    for (label, shot) in [
        // The lamp stands in a cell, not in the shared scene.
        ("scene", json!({"camera":"camera","lights":{"fade":{"source":"lamp","tracks":{"dimmer":0.5}}}})),
        ("fixed", json!({"tracks":{"eye":[40,6,9],"target":[30,0,0]},
            "lights":{"key":{"tracks":{"position":[35,4,0],"target":[30,0,0],"lumens":900}}}})),
        ("damped", json!({"follow":"hero","lookAt":"hero","dampingFrames":6,"tracks":{"eye":[0,3,8],"target":[0,1,0]}})),
        ("game", json!({"camera":"game"})),
    ] {
        let mut shot = shot;
        shot["id"] = json!("a");
        shot["range"] = json!([0, 48]);
        let seq: timeline::Sequence = serde_json::from_value(json!({
            "version":1,"title":"Shift","fps":[24,1],"sensorMm":36,"aspect":[16,9],"startTick":60,"shots":[shot]
        }))
        .unwrap();
        seq.validate(&p).unwrap();
        let take = clock::Take::record(&p, &code, &seq, &p, &json!({"recording": run.recording()}), None, None).unwrap();
        let director = clock::Director { p: &p, seq: &seq, take: &take, width: 1280, height: 720 };
        let cameras = (0..48).map(|f| director.camera(&seq.shots[0], f64::from(f)).unwrap()).collect::<Vec<_>>();
        // At 40 m/s the hero is a frame further in 1.67 m.
        let step = if matches!(label, "damped" | "game") { 40. / 24. } else { 0. };
        // The damping window is cut off at the ends of the shot.
        let slack = if label == "damped" { step * 0.6 } else { 0. } + 1e-3;
        let mut shifts = 0;
        for pair in cameras.windows(2) {
            let moved = take.moved(pair[0].tick, pair[1].tick);
            shifts += usize::from(moved.x != 0.);
            for (a, b) in [(pair[0].eye, pair[1].eye), (pair[0].target, pair[1].target)] {
                let way = b - (a + moved);
                assert!((way.x - step).abs() <= slack && way.y.abs() < 1e-3, "{label} {}: {way}", pair[1].tick);
            }
        }
        assert!(shifts >= 1, "{label}: the frame never moved");
        // Listener and sounds count from where the level opened, so neither jumps.
        let settings = Settings::new(&json!({"outputs":["png","wav"]}), &seq, false).unwrap();
        let mix = director.audio(&settings).unwrap();
        let ears = mix["listeners"].as_array().unwrap().iter().map(|l| l["eye"][0].as_f64().unwrap()).collect::<Vec<_>>();
        for (i, pair) in ears.windows(2).enumerate().take(46) {
            assert!((pair[1] - pair[0] - step).abs() <= slack, "{label} {i}: {pair:?}");
        }
        assert!(mix["listeners"].as_array().unwrap()[1..].iter().all(|l| l["cut"] == false), "{label}");
        let taps = mix["events"].as_array().unwrap().iter().map(|e| e["at"][0].as_f64().unwrap()).collect::<Vec<_>>();
        assert_eq!(taps.len(), 2, "{label}");
        for (at, tick) in taps.iter().zip([70., 170.]) {
            assert!((at - (40. * tick / 60. + 10.)).abs() < 1., "{label}: {at} at {tick}");
        }
        // The light that the game's own camera has comes along with it, and only with it.
        for c in &cameras {
            let own = c.lighting["filmLights"].as_array().and_then(|v| v.iter().find(|cue| cue["id"] == "own"));
            assert_eq!(own.is_some(), label == "game", "{label}");
            if let Some(cue) = own {
                let lamp: [f64; 3] = serde_json::from_value(cue["position"].clone()).unwrap();
                assert!(glam::DVec3::from(lamp).distance(c.eye + glam::dvec3(0., 1., -7.)) < 1e-3, "{lamp:?} beside {}", c.eye);
            }
        }
        for c in cameras.iter().filter(|_| label == "fixed") {
            let lamp: [f64; 3] = serde_json::from_value(c.lighting["filmLights"][0]["position"].clone()).unwrap();
            let moved = take.moved(cameras[0].tick, c.tick);
            assert_eq!(glam::DVec3::from(lamp), glam::dvec3(35., 4., 0.) + moved);
        }
    }
}

/// Two games whose shots need much of what came before them. One moves its frame, with a room and
/// a sound tied to the hero. The other changes its level twice.
fn histories() -> [Project; 2] {
    let mut streamed = project::template("blank").unwrap();
    streamed.game.terrain = Some(serde_json::from_value(json!({"form":"flat","water":"dry"})).unwrap());
    streamed.game.play = Some(serde_json::from_value(json!({"state":{"x":0},"physics":{"gravity":[0,-9.8,0]},
        "levels":{"version":1,"initial":"start","shared":["camera","hero"],"references":["hero"],"scenes":{"start":{}},
            "cells":{"size":32,"origins":{"start":[0,0,0]},"focus":"hero",
                "terrain":{"segments":16,"seed":9,"relief":0,"ridges":0},
                "stream":{"extent":{"min":[-20,0,-4],"max":[20,0,4]},"assign":true}}},
        "audio":{"graphs":{"hum":{"duration":4,"nodes":[{"id":"n","type":"noise","seed":5}]}},
            "graphMix":{"spatial":{"occlusion":{}},
                "zones":[{"id":"cabin","entity":"hero","center":[0,0,0],"halfExtents":[4,2,3]}]}}}))
        .unwrap());
    let mut tour = project::template("blank").unwrap();
    tour.game.terrain = Some(serde_json::from_value(json!({"form":"flat","water":"dry"})).unwrap());
    tour.game.play = Some(serde_json::from_value(json!({"state":{"x":0},"physics":{"gravity":[0,-9.8,0]},
        "levels":{"version":1,"initial":"dock","shared":["camera","hero"],"references":["hero"],
            "scenes":{"dock":{},"hall":{"tags":["indoors"]}}},
        "audio":{"cues":{"hum":{"preset":"tap"}}}}))
        .unwrap());
    for (p, z) in [(&mut streamed, 0.), (&mut tour, 1.)] {
        p.game.tick_limit = 2000;
        p.scene.entities = serde_json::from_value(json!([
            {"id":"camera","name":"Eye","components":{"Transform":{"translation":[40,6,9]},"Camera":{"target":[30,0,0],"fov":55}}},
            {"id":"hero","name":"Hero","components":{"Transform":{"translation":[0,3,z]},
                "Body":{"kind":"kinematic","shape":{"type":"sphere","radius":0.4}},"Driver":{}}},
            {"id":"crate","name":"Crate","components":{"Transform":{"translation":[9,5,-2]},"Driver":{},
                "Body":{"shape":{"type":"box","halfExtents":[0.5,0.5,0.5]}}}},
            {"id":"desk","name":"Desk","tags":["indoors"],"components":{"Transform":{"translation":[3,1,-2]},
                "Body":{"kind":"static","shape":{"type":"box","halfExtents":[1,1,1]}}}}
        ]))
        .unwrap();
        if z == 0. {
            p.scene.entities.retain(|e| e.id != "desk");
        }
        let source = r#"return {step(f){
            const [x,y,z]=f.actors.hero.translation, step=(f.input.right||0)/2, levels=f.level.id!=="start"
            return {state:{x:f.state.x+step},ui:{tension:(f.tick%200)/200},actors:{hero:{translation:[x+step,y,z]}},
                camera:{eye:[x,6,z+9],target:[x,3,z],fov:50+f.tick%7},
                sounds:f.tick%50===0?[{cue:"hum",at:[x+3,3,z]}]:[],
                ...(levels&&f.tick===130?{level:{to:"hall",carry:{entities:["hero"],state:["x"]}}}:{}),
                ...(levels&&f.tick===200?{level:{to:"dock",carry:{entities:["hero"],state:["x"]}}}:{})}}}"#;
        p.scripts.insert(p.game.rules.clone(), source.into());
    }
    [streamed, tour]
}
fn played(p: &Project, seed: u32, inputs: &[(u32, f32)], ticks: u32) -> (Vec<u8>, Value) {
    let code = world::cook_rules(&engine::kit::program(p).unwrap()).unwrap();
    let mut run = world::Run::new(p, &code, seed, 0).unwrap();
    for (tick, right) in inputs {
        run.enqueue(world::Command { id: format!("go{tick}"), tick: *tick, input: json!({"right":right}), ..Default::default() })
            .unwrap();
    }
    run.advance(ticks).unwrap();
    (code, json!({"recording": run.recording()}))
}
fn late_shot(p: &Project, shot: Value) -> Sequence {
    let mut shot = shot;
    shot["id"] = json!("a");
    shot["range"] = json!([0, 24]);
    let seq: Sequence = serde_json::from_value(json!({
        "version":1,"title":"Late","fps":[24,1],"sensorMm":36,"aspect":[16,9],"startTick":250,"shots":[shot]
    }))
    .unwrap();
    seq.validate(p).unwrap();
    seq
}
/// Everything a film takes from its take, and the stretches replayed for it, before and after.
fn filmed(p: &Project, code: &[u8], seq: &Sequence, a: &Value, folder: Option<&Path>) -> (String, [Vec<usize>; 2]) {
    let take = clock::Take::record(p, code, seq, p, a, None, folder).unwrap();
    let opening = take.replayed();
    let director = clock::Director { p, seq, take: &take, width: 1280, height: 720 };
    director.check().unwrap();
    let settings = Settings::new(&json!({"outputs":["png","wav"]}), seq, false).unwrap();
    let frames = (0..seq.end()).map(|f| director.describe(f).unwrap()).collect::<Vec<_>>();
    let all = json!([take.hashes, take.event_hash, take.recording, take.levels.changes(), frames, director.audio(&settings).unwrap()]);
    (all.to_string(), [opening, take.replayed()])
}
fn takes_folder() -> PathBuf {
    let sql = rusqlite::Connection::open_in_memory().unwrap();
    std::env::temp_dir().join(store::token(&sql, "takes").unwrap())
}
const RIDE: [(u32, f32); 3] = [(1, 1.), (150, -0.5), (380, 1.)];

#[test]
fn checkpoints_spare_the_replay_and_change_nothing_else() {
    for (p, other) in histories().into_iter().zip(["hero", "crate"]) {
        let (code, a) = played(&p, 7, &RIDE, 500);
        let damped = json!({"follow":"hero","lookAt":"hero","dampingFrames":6,"tracks":{"eye":[0,3,8],"target":[0,1,0]}});
        let seq = late_shot(&p, damped);
        let folder = takes_folder();
        let all = (0..=4).collect::<Vec<_>>();
        let (plain, seen) = filmed(&p, &code, &seq, &a, None);
        assert_eq!(seen, [all.clone(), all.clone()]);
        let film: Value = serde_json::from_str(&plain).unwrap();
        if other == "crate" {
            assert_eq!(film[3].as_array().unwrap().len(), 3, "three level visits");
        } else {
            assert!(film[5]["occlusion"]["measured"].as_u64() > Some(0) && film[5]["rooms"] != Value::Null);
        }
        let (first, seen) = filmed(&p, &code, &seq, &a, Some(&folder));
        assert!(first == plain && seen[0] == all, "{seen:?}");
        // The shot lies in the third stretch of two seconds.
        let (second, seen) = filmed(&p, &code, &seq, &a, Some(&folder));
        assert!(second == plain, "{}", p.game.name);
        assert_eq!(seen, [vec![4], vec![2, 4]]);
        // Another shot of the same game asks for other things of the same ticks.
        for shot in [
            json!({"camera":"camera","tracks":{"clearance":1}}),
            json!({"lookAt":other,"tracks":{"eye":[0,9,8],"target":[0,1,0]}}),
        ] {
            let mut p = p.clone();
            p.documents.insert("cut".into(), shot.clone());
            let seq = late_shot(&p, shot);
            let (film, seen) = filmed(&p, &code, &seq, &a, Some(&folder));
            assert_eq!(seen, [vec![4], vec![2, 4]]);
            assert!(film == filmed(&p, &code, &seq, &a, None).0);
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
#[test]
fn a_checkpoint_serves_one_game_seed_and_seat() {
    let [_, p] = histories();
    let folder = takes_folder();
    let seq = late_shot(&p, json!({"camera":"camera"}));
    let (code, a) = played(&p, 7, &RIDE, 500);
    filmed(&p, &code, &seq, &a, Some(&folder));
    // Until an input differs, another take is the same take.
    for (inputs, ticks, from) in [
        ([RIDE[0], RIDE[1], (380, 0.2)], 500, 3),
        ([RIDE[0], RIDE[1], (360, 0.2)], 500, 2),
        ([RIDE[0], (150, -0.4), RIDE[2]], 500, 1),
        (RIDE, 620, 4),
        (RIDE, 400, 3),
    ] {
        let (_, a) = played(&p, 7, &inputs, ticks);
        let (film, seen) = filmed(&p, &code, &seq, &a, Some(&folder));
        assert_eq!(seen[0], (from..=ticks as usize / 120).collect::<Vec<_>>(), "{inputs:?}");
        assert!(film == filmed(&p, &code, &seq, &a, None).0, "{inputs:?}");
    }
    let mut raised = p.clone();
    raised.scene.entities.iter_mut().find(|e| e.id == "crate").unwrap().components.transform.translation[1] = 6.;
    let mut rewritten = p.clone();
    rewritten.scripts.values_mut().for_each(|s| *s = s.replace("f.tick%7", "f.tick%5"));
    let mut renamed = p.clone();
    renamed.scene.entities[2].name = "Box".into();
    for (label, p, seed) in [("content", raised, 7), ("code", rewritten, 7), ("name", renamed, 7), ("seed", p.clone(), 8)] {
        let (code, a) = played(&p, seed, &RIDE, 500);
        let (film, seen) = filmed(&p, &code, &seq, &a, Some(&folder));
        assert_eq!(seen[0].len(), 5, "{label}");
        assert!(film == filmed(&p, &code, &seq, &a, None).0, "{label}");
    }
    let names = |program, seat| {
        let mut run = world::Run::new(&p, &code, 7, 0).unwrap();
        run.initial.player = seat;
        checkpoint::names(program, &p, &run, None, 500).unwrap()
    };
    let own = names("this build", 0);
    for other in [names("another build", 0), names("this build", 1)] {
        assert!(own.len() == 4 && own.iter().zip(&other).all(|(a, b)| a != b));
    }
    fs::remove_dir_all(folder).unwrap();
}
#[test]
fn a_damaged_checkpoint_counts_as_missing() {
    let [_, p] = histories();
    let folder = takes_folder();
    let seq = late_shot(&p, json!({"camera":"camera"}));
    let (code, a) = played(&p, 7, &RIDE, 500);
    let (plain, _) = filmed(&p, &code, &seq, &a, Some(&folder));
    let mut files = fs::read_dir(&folder).unwrap().map(|f| f.unwrap().path()).collect::<Vec<_>>();
    files.sort();
    assert_eq!(files.len(), 4);
    let whole = fs::read(&files[2]).unwrap();
    let mut flipped = whole.clone();
    flipped[whole.len() / 2] ^= 1;
    let neighbor = fs::read(&files[1]).unwrap();
    for (label, bytes) in [("cut off", &whole[..whole.len() - 1]), ("empty", &[]), ("flipped", &flipped), ("misplaced", &neighbor)] {
        fs::write(&files[2], bytes).unwrap();
        let (film, seen) = filmed(&p, &code, &seq, &a, Some(&folder));
        assert_eq!(seen[0], [2, 3, 4], "{label}");
        assert!(film == plain, "{label}");
        assert!(fs::read(&files[2]).unwrap() == whole, "{label}: not written again");
    }
    // A plan uses all files of its take at once, and what is too old to fit goes.
    let past = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    let old = folder.join("00000120-old");
    fs::File::create(&old).unwrap().set_len(checkpoint::LIMIT).unwrap();
    for file in files.iter().chain([&old]) {
        fs::File::options().write(true).open(file).unwrap().set_modified(past).unwrap();
    }
    filmed(&p, &code, &seq, &a, Some(&folder));
    let times = files.iter().map(|f| fs::metadata(f).unwrap().modified().unwrap()).collect::<std::collections::BTreeSet<_>>();
    assert!(!old.exists() && times.len() == 1 && !times.contains(&past));
    // Without a folder to write to, everything is replayed.
    fs::remove_dir_all(&folder).unwrap();
    fs::write(&folder, "a file").unwrap();
    assert!(filmed(&p, &code, &seq, &a, Some(&folder)).0 == plain);
    fs::remove_file(folder).unwrap();
}
/// A long take keeps some of its states, and what it knows of every tick.
#[test]
fn a_take_too_large_for_the_folder_keeps_every_second_state() {
    let [_, p] = histories();
    let folder = takes_folder();
    let seq = late_shot(&p, json!({"camera":"camera"}));
    let (code, a) = played(&p, 7, &RIDE, 500);
    let (plain, _) = filmed(&p, &code, &seq, &a, Some(&folder));
    let mut run = world::Run::new(&p, &code, 7, 0).unwrap();
    for input in a["recording"]["inputs"].as_array().unwrap() {
        run.enqueue(serde_json::from_value(input.clone()).unwrap()).unwrap();
    }
    let mut shelf = checkpoint::Shelf::open(Some(&folder), &p, &run, None, 500).unwrap();
    let mut states = shelf.load().into_iter().map(|m| m.state).collect::<Vec<_>>();
    assert_eq!((states.len(), checkpoint::every(&states)), (4, 1));
    let bytes = |s: &[checkpoint::State]| s.iter().map(|s| s.bytes().len() as u64).collect::<Vec<_>>();
    let whole = bytes(&states);
    for (share, left, every) in [(whole.iter().sum(), [1, 1, 1, 1], 1), (whole[1] + whole[3], [0, 1, 0, 1], 2), (whole[3], [0, 0, 0, 1], 4), (0, [0; 4], 8)] {
        shelf.thin(&mut states, share);
        let kept = whole.iter().zip(left).map(|(n, k)| n * k).collect::<Vec<_>>();
        assert_eq!((bytes(&states), checkpoint::every(&states)), (kept.clone(), every));
        assert_eq!(bytes(&shelf.load().into_iter().map(|m| m.state).collect::<Vec<_>>()), kept);
        // The end and the shot are replayed from the state before, and nothing else is.
        let (film, seen) = filmed(&p, &code, &seq, &a, Some(&folder));
        assert_eq!(seen, [vec![4], vec![2, 4]]);
        assert!(film == plain, "{every}");
    }
    fs::remove_dir_all(folder).unwrap();
}
/// A named take has no digest at its end, so its last stretch is played again to compare.
#[test]
fn a_named_take_proves_its_last_checkpoint() {
    let [_, mut p] = histories();
    let folder = takes_folder();
    let seq = late_shot(&p, json!({"camera":"camera"}));
    let (code, a) = played(&p, 7, &RIDE, 500);
    p.routes.insert("ride".into(), json!({"kind":"input","seed":7,"seat":0,"ticks":500,"commands":a["recording"]["inputs"]}));
    let a = json!({"take":"ride"});
    let (plain, _) = filmed(&p, &code, &seq, &a, None);
    let ends = seq.take_end() as usize / 120;
    for from in [0, ends - 1] {
        let (film, seen) = filmed(&p, &code, &seq, &a, Some(&folder));
        assert_eq!(seen[0], (from..=ends).collect::<Vec<_>>());
        assert!(film == plain);
    }
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn film_and_game_lights_allow_over_1024_local_lights() {
    let p = project::template("blank").unwrap();
    let existing = p
        .scene
        .entities
        .iter()
        .filter(|e| e.components.light.is_some())
        .count();
    let code = world::cook_rules(&engine::kit::program(&p).unwrap()).unwrap();
    let run = world::Run::new(&p, &code, p.game.seed, 0).unwrap();

    let build_seq = |adds: usize| -> Sequence {
        let mut fixtures = serde_json::Map::new();
        for i in 0..adds {
            fixtures.insert(
                format!("lamp_{i}"),
                json!({"tracks": {"position": [i as f64 * 0.5, 2.0, 0.0], "lumens": 120.0}}),
            );
        }
        let seq: Sequence = serde_json::from_value(json!({
            "version": 1,
            "title": "Many Lights",
            "fps": [24, 1],
            "sensorMm": 36,
            "aspect": [16, 9],
            "shots": [{
                "id": "lit",
                "range": [0, 2],
                "startTick": 0,
                "speed": 0,
                "muteEvents": true,
                "camera": "camera",
                "lights": fixtures
            }]
        }))
        .unwrap();
        seq.validate(&p).unwrap();
        seq
    };

    // Both 1,024 and > 1,024 combined local lights are accepted; the renderer prioritizes dynamically.
    for adds in [1024usize.saturating_sub(existing), 1024 - existing + 1, 1200] {
        let seq = build_seq(adds);
        let take = clock::Take::record(
            &p,
            &code,
            &seq,
            &p,
            &json!({"recording": run.recording()}),
            None,
            None,
        )
        .unwrap();
        let director = clock::Director {
            p: &p,
            seq: &seq,
            take: &take,
            width: 1280,
            height: 720,
        };
        let cam = director.camera(&seq.shots[0], 0.0).unwrap();
        assert_eq!(cam.lighting["filmLights"].as_array().unwrap().len(), adds);
    }
}

#[test]
fn a_film_may_light_a_level_with_more_lamps_than_one_picture_shows() {
    let mut p = project::template("blank").unwrap();
    for i in 0..3000 {
        p.scene.entities.push(serde_json::from_value(json!({
            "id": format!("street_{i}"), "name": "lamp",
            "components": {"Transform": {"translation": [(i % 60) * 20, 6, (i / 60) * 20]},
                "Light": {"color": "#ffb878", "lumens": 9000, "radius": 27}}
        })).unwrap());
    }
    let code = world::cook_rules(&engine::kit::program(&p).unwrap()).unwrap();
    let run = world::Run::new(&p, &code, p.game.seed, 0).unwrap();
    for adds in [1usize, 8, 9, 32] {
        let fixtures: serde_json::Map<_, _> = (0..adds)
            .map(|i| (format!("lamp_{i}"), json!({"tracks": {"position": [i, 2.0, 0.0], "lumens": 120.0}})))
            .collect();
        let seq: Sequence = serde_json::from_value(json!({
            "version": 1, "title": "City", "fps": [24, 1], "sensorMm": 36, "aspect": [16, 9],
            "shots": [{"id": "lit", "range": [0, 2], "startTick": 0, "speed": 0, "muteEvents": true, "camera": "camera", "lights": fixtures}]
        })).unwrap();
        seq.validate(&p).unwrap();
        let take = clock::Take::record(&p, &code, &seq, &p, &json!({"recording": run.recording()}), None, None).unwrap();
        let director = clock::Director { p: &p, seq: &seq, take: &take, width: 1280, height: 720 };
        let cam = director.camera(&seq.shots[0], 0.0).expect("film lights should succeed alongside 3,000 scene lamps");
        assert_eq!(cam.lighting["filmLights"].as_array().unwrap().len(), adds);
    }
}

#[test]
fn clearance_and_checkpoint_lifted_budgets_hold() {
    assert!(clearance::MAX_MOVING_SAMPLES > 40_000_000);
    assert_eq!(
        clearance::MAX_MOVING_SAMPLES * std::mem::size_of::<clearance::Extent>(),
        (1usize << 30) - ((1usize << 30) % std::mem::size_of::<clearance::Extent>())
    );
    assert_eq!(checkpoint::SHARE, 1536u64 << 20);
}

/// Parts of an actor below any number of joints still follow it and count as its shape.
#[test]
fn subjects_and_bounds_reach_every_level_of_an_actor() {
    for n in [40, 4096] {
        let mut p = engine::project::template("blank").unwrap();
        p.scene.entities.push(
            serde_json::from_value(json!({"id":"n0","name":"Actor","components":{"Transform":{},"Driver":{}}})).unwrap(),
        );
        let code = world::cook_rules(&p.scripts[&p.game.rules]).unwrap();
        let run = engine::project::run(&p, &code, 7, 0).unwrap();
        for i in 1..n {
            let mut e = json!({"id":format!("n{i}"),"name":"Link","parent":format!("n{}", i - 1),
                "components":{"Transform":{"translation":[0.25,0,0]}}});
            if i == n - 1 {
                e["components"]["Prop"] = json!({"kind":"box","size":[1,1,1]});
            }
            p.scene.entities.push(serde_json::from_value(e).unwrap());
        }
        let subject = clock::Subject::resolve(&p, &run.state, &format!("n{}", n - 1)).unwrap();
        let clock::Subject::Driver(id, local) = &subject else { panic!("the part follows no actor") };
        let away = (n - 1) as f32 * 0.25;
        assert_eq!((id.as_str(), local.w_axis.x), ("n0", away));
        let binding = framing::Binding { entity: "n0".into(), socket: Some("center".into()), ..Default::default() };
        let shape = framing::Shape::resolve(&p, &run.state, &subject, &binding).unwrap();
        assert_eq!(shape.anchor.x, away as f64);
    }
}
