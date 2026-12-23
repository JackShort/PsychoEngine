use super::*;

#[test]
fn oscillator_has_sample_accurate_start_and_frequency() {
    let mut bank = Bank::compile(
        &json!({"graphs":{"tone":{"duration":0.1,"gain":0.5,"fade":0.,
       "nodes":[{"id":"n","type":"oscillator","hz":1000}]}}}),
    )
    .unwrap();
    let m = render(
        &mut bank,
        &Request {
            samples: 6000,
            events: vec![Trigger {
                cue: "tone".into(),
                tick: Some(1),
                offset_samples: 13,
                ..Default::default()
            }],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(m.report.first_signal, Some(814));
    assert_eq!(m.frames[825], Vec2::splat(0.5));
    assert_eq!(m.frames[849], Vec2::splat(-0.5));
    assert_eq!(m.report.voices[0].end, 5613);
    assert_eq!(m.report.clipped, 0);
    assert_eq!(m.wav().len(), 24044);
}

fn source(nodes: Value, duration: f32) -> Arc<Clip> {
    let mut b = Bank::compile(
        &json!({"graphs":{"p":{"duration":duration,"nodes":nodes,"gain":1.,"fade":0.}}}),
    )
    .unwrap();
    b.clip("p").unwrap()
}
use std::sync::Arc;
fn request(v: Value) -> Request {
    serde_json::from_value(v).unwrap()
}
fn constant() -> Value {
    json!({"id":"dc","type":"oscillator","hz":0,"phase":0.25})
}

#[test]
fn envelopes_controls_and_ping_pong_delay_have_exact_boundaries() {
    let v = source(
        json!([constant(),
            {"id":"shape","type":"envelope","input":"dc","attack":0.01,"decay":0.01,"sustain":0.5,"release":0.01}
        ]),
        0.04,
    );
    for (i, expected) in [
        (0, 0.),
        (240, 0.5),
        (480, 1.),
        (960, 0.5),
        (1440, 0.5),
        (1680, 0.25),
    ] {
        assert_eq!(v.samples[i], Vec2::splat(expected))
    }
    let v = source(
        json!([constant(),{"id":"ramp","type":"gain","input":"dc","gain":{"keys":[[0,0],[0.01,1],[0.02,0.5]]}}]),
        0.04,
    );
    assert_eq!(v.samples[240], Vec2::splat(0.5));
    assert_eq!(v.samples[480], Vec2::ONE);
    assert_eq!(v.samples[720], Vec2::splat(0.75));
    assert_eq!(v.samples[1700], Vec2::splat(0.5));
    let d = source(
        json!([constant(),
          {"id":"gate","type":"envelope","input":"dc","start":0.001,"duration":0.002,"attack":0,"decay":0,"release":0,"sustain":1},
          {"id":"left","type":"gain","input":"gate","pan":-1},
          {"id":"echo","type":"delay","seconds":0.01,"input":"left","mix":0.5,"feedback":0.5,"pingPong":true}
        ]),
        0.04,
    );
    assert_eq!(d.samples[47], Vec2::ZERO);
    assert!(d.samples[48].x > 0.7 && d.samples[48].y == 0.);
    assert_eq!(d.samples[528], d.samples[48]);
    assert_eq!(d.samples[1008], vec2(0., d.samples[48].x * 0.5));
}

#[test]
fn filters_attenuate_the_expected_band_without_instability() {
    let tone = |mode: &str, hz: f32| {
        source(
            json!([
                {"id":"n","type":"oscillator","hz":hz},
                {"id":"f","type":"filter","mode":mode,"input":"n","hz":1000.,"q":0.7}
            ]),
            0.1,
        )
        .levels
        .rms
    };
    assert!(tone("lowpass", 100.) > 0.68 && tone("lowpass", 9000.) < 0.02);
    assert!(tone("highpass", 100.) < 0.02 && tone("highpass", 9000.) > 0.68);
    assert!(tone("bandpass", 1000.) > 0.66);
    assert!(tone("notch", 1000.) < 0.06);
    let v = source(
        json!([
            {"id":"n","type":"noise","color":"pink"},
            {"id":"f","type":"filter","input":"n","hz":{"keys":[[0,10],[0.02,21600],[0.05,10]]},"q":16}
        ]),
        0.05,
    );
    assert!(v.levels.peak.is_finite() && v.levels.rms > 0.01);
}

#[test]
fn seeded_fanout_modulation_and_effects_are_independent_of_declaration_order() {
    let nodes = json!([
        {"id":"a","type":"noise","color":"brown"},
        {"id":"b","type":"oscillator","hz":12,"wave":"triangle"},
        {"id":"c","type":"oscillator","hz":714,"wave":"sawtooth","modulator":"b","depth":61},
        {"id":"d","type":"oscillator","hz":183,"wave":"square"},
        {"id":"e","type":"multiply","a":"d","b":"b"},
        {"id":"f","type":"mix","inputs":["e","a","c"]},
        {"id":"g","type":"drive","input":"f","amount":4},
        {"id":"h","type":"reverb","input":"g","room":0.6,"damping":0.3}
    ]);
    let mut graph = json!({"duration":0.25,"output":"h","seed":96,"nodes":nodes});
    let bake = |g: &Value| {
        let mut b = Bank::compile(&json!({"graphs":{"synth":g}})).unwrap();
        let c = b.clip("synth").unwrap();
        assert!(Arc::ptr_eq(&c, &b.clip("synth").unwrap()));
        c.digest.clone()
    };
    let first = bake(&graph);
    graph["nodes"].as_array_mut().unwrap().reverse();
    assert_eq!(first, bake(&graph));
    graph["seed"] = json!(97);
    assert_ne!(first, bake(&graph));
}

#[test]
fn duplicate_limit_and_steal_have_stable_diagnostics() {
    let cfg = json!({"graphs":{"n":{"duration":0.1,"gain":2,"fade":0,"nodes":[constant()]}},
        "graphMix":{"voices":1},"cues":{"word":{"graph":"n","bus":"dialogue","priority":5}}});
    let mut bank = Bank::compile(&cfg).unwrap();
    let req = request(json!({"samples":4000,"events":[
        {"cue":"n","id":"a","sample":0},{"cue":"n","id":"a","sample":1},
        {"cue":"n","id":"b","sample":2},{"cue":"word","id":"c","sample":1000}
    ]}));
    let out = render(&mut bank, &req).unwrap();
    assert_eq!(out.report.max_active, 1);
    assert_eq!(out.report.active_at_end, 1);
    assert_eq!(out.report.dropped, 3);
    assert_eq!(
        out.report
            .drops
            .iter()
            .map(|x| x.reason)
            .collect::<Vec<_>>(),
        ["duplicate", "voiceLimit", "stolen"]
    );
    assert_eq!(out.report.voices[0].end, 1000);
    assert_eq!(out.report.voices[1].start, 1000);
    assert_eq!(out.report.voices[1].bus, Bus::Dialogue);
    assert_eq!(out.report.voices[0].levels.clipped, 2000);
    assert_eq!(out.report.clipped, 8000);
    assert_eq!(&out.wav()[44..48], &[255, 127, 255, 127]);
    assert_eq!(out.report, render(&mut bank, &req).unwrap().report);
}

#[test]
fn gain_automation_ducking_spatial_cuts_stems_and_pre_roll_match() {
    let mut bank = Bank::compile(&json!({"graphs":{
       "bed":{"duration":0.01,"gain":0.1,"nodes":[constant()],"fade":0},
       "fx":{"duration":0.09,"gain":0.2,"nodes":[constant()],"fade":0,"bus":"dialogue"}
    },"music":{"graph":"bed","rise":0},"graphMix":{"gains":{"music":0.5},"duck":0.2}}))
    .unwrap();
    let mut req = request(
        json!({"samples":9600,"events":[{"cue":"fx","sample":960,"at":[2,0,-1],"pitch":1.25}],
      "listeners":[{"eye":[0,0,0],"target":[0,0,-1]},
                   {"sample":2700,"cut":true,"eye":[4,0,0],"target":[4,0,-1]},
                   {"sample":9000,"eye":[4,0,0],"target":[4,0,-1],"gains":{"master":0.4}}]}),
    );
    let full = render(&mut bank, &req).unwrap();
    assert_eq!(full.frames[0], vec2(0.05, 0.05));
    assert!(full.frames[1800].x < full.frames[1800].y);
    assert!(full.frames[3600].x > full.frames[3600].y);
    assert!(full.report.voices[1].initial_pan > 0.8);
    assert!(full.report.voices[1].initial_attenuation > 0.95);
    assert_eq!(full.report.voices[1].end, 4416);
    req.stem = Some(Bus::Music);
    let bed = render(&mut bank, &req).unwrap();
    assert!(bed.frames[2400].x < bed.frames[0].x * 0.7);
    req.stem = Some(Bus::Dialogue);
    let words = render(&mut bank, &req).unwrap();
    for i in 0..full.frames.len() {
        assert!(
            (bed.frames[i] + words.frames[i] - full.frames[i])
                .abs()
                .max_element()
                < 1e-6
        )
    }
    req.stem = None;
    req.offset = 3000;
    req.samples = 4000;
    let part = render(&mut bank, &req).unwrap();
    assert_eq!(part.frames, &full.frames[3000..7000]);
}

#[test]
fn a_bed_swells_with_the_tension_as_in_play() {
    let mut bank = Bank::compile(&json!({"graphs":{
       "bed":{"duration":0.01,"gain":0.1,"nodes":[constant()],"fade":0}
    },"music":{"graph":"bed","rise":1}}))
    .unwrap();
    let mut level = |listeners: Value| {
        let mix = render(&mut bank, &request(json!({"samples":48000,"listeners":listeners}))).unwrap();
        move |i: usize| mix.frames[i].x / 0.1
    };
    let calm = level(json!([{}]));
    let tense = level(json!([{"tension":0.5},{"sample":800,"tension":0.5}]));
    for i in [0, 700, 900, 47999] {
        assert_eq!((calm(i), tense(i)), (calm(0), calm(0) * 1.5));
    }
    // Nothing changes before the key that brings the new tension.
    let up = level(json!([{},{"sample":800},{"sample":1600,"tension":1},{"sample":2400,"tension":1,"cut":true}]));
    assert_eq!(up(1599), calm(0));
    for i in [1600, 2400, 16480, 47999] {
        let want = 2. - (-(i as f32 - 1599.) / (0.31 * HZ)).exp();
        assert!((up(i) / calm(0) - want).abs() < 1e-3, "{i}: {} {want}", up(i) / calm(0));
    }
}

#[test]
fn malformed_graphs_limits_and_unsafe_schedules_are_rejected() {
    for nodes in [
        json!([]),
        json!([constant(), constant()]),
        json!([constant(),{"id":"other","type":"noise"}]),
        json!([{"id":"osc","type":"oscillator","hz":99999}]),
        json!([{"id":"osc","type":"oscillator","wave":"pulse","hz":10}]),
        json!([{"id":"noise","type":"noise","url":"invalid"}]),
        json!([{"id":"a","type":"gain","input":"missing"}]),
        json!([{"id":"a","type":"gain","input":"b"},{"id":"b","type":"gain","input":"a"}]),
        json!([constant(),{"id":"a","type":"gain","input":"dc","gain":{"keys":[[0.01,0],[0.01,1]]}}]),
        json!([constant(),{"id":"a","type":"delay","input":"dc","seconds":0.1,"feedback":1}]),
        json!([constant(),{"id":"a","type":"envelope","input":"dc","release":1.5}]),
        json!([constant(),{"id":"a","type":"filter","input":"dc","hz":400,"q":0}]),
    ] {
        let audio = json!({"graphs":{"bad":{"duration":1,"nodes":nodes}}});
        assert!(validate(&audio).is_err(), "accepted {audio}");
    }
    for bad in [
        json!({"cues":{"alias":{"graph":"missing"}}}),
        json!({"ambient":{"graph":"missing"}}),
        json!({"graphs":{"s":{"duration":0.1,"nodes":[constant()]}},"cues":{"s":{"file":"other"}}}),
        json!({"graphMix":{"voices":0}}),
        json!({"graphMix":{"gains":{"master":6}}}),
    ] {
        assert!(validate(&bad).is_err(), "accepted {bad}");
    }
    let mut big = json!({"graphs":{}});
    for i in 0..7 {
        big["graphs"][format!("v{i}")] = json!({"duration":8,"nodes":[constant()]})
    }
    assert!(validate(&big).is_ok());
    let mut bank =
        Bank::compile(&json!({"graphs":{"v":{"duration":0.05,"nodes":[constant()]}}})).unwrap();
    for bad in [
        json!({"events":[{"cue":"v","tick":1,"sample":0}]}),
        json!({"events":[{"cue":"v","sample":90000}]}),
        json!({"events":[{"cue":"v","offsetSamples":800}]}),
        json!({"events":[{"cue":"gone"}]}),
        json!({"events":[{"cue":"v","pitch":0}]}),
        json!({"listeners":[{"eye":[0,1,0],"target":[0,1,0]}]}),
        json!({"listeners":[{"sample":10},{"sample":1}]}),
        json!({"samples":0}),
        json!({"offset":4294967295_u32}),
    ] {
        assert!(
            render(&mut bank, &request(bad.clone())).is_err(),
            "accepted {bad}"
        )
    }
    assert!(validate(&json!({"cues":{"theme":{"file":"theme","preset":"chime"}}})).is_ok());
}

#[test]
fn listener_zones_fade_overlap_retain_tails_and_preserve_stems() {
    let cfg = json!({
    "graphs":{"ping":{"duration":0.01,"gain":0.2,"fade":0.,"nodes":[constant()]}},
    "graphMix":{"zones":[
      {"id":"hall","center":[0,0,0],"halfExtents":[2,2,2],"fade":2,"send":0.8},
      {"id":"vault","center":[0,0,0],"halfExtents":[1,1,1],"send":0.6}
    ]}});
    let mut bank = Bank::compile(&cfg).unwrap();
    let base = &bank.routing.zones[0];
    assert_eq!(base.amount([3., 0., 0.]), 0.4);
    let mut mix = request(json!({
      "samples":6400,"events":[{"cue":"ping"},{"cue":"ping","bus":"music","sample":100}],
      "listeners":[{"sample":0},{"sample":1000,"eye":[6,0,0],"cut":true}]
    }));
    let full = render(&mut bank, &mix).unwrap();
    assert_eq!(
        full.report.reverb,
        Some(Reverb {
            initial_send: 0.8,
            peak_send: 0.8,
            final_send: 0.
        })
    );
    assert_eq!(full.frames[0], Vec2::splat(0.2));
    assert!(full.frames[580..1499].iter().all(|v| *v == Vec2::ZERO));
    assert!(full.frames[1499].x > 0.01);
    mix.stem = Some(Bus::Effects);
    let a = render(&mut bank, &mix).unwrap();
    mix.stem = Some(Bus::Music);
    let b = render(&mut bank, &mix).unwrap();
    for i in 0..full.frames.len() {
        assert_eq!(full.frames[i], a.frames[i] + b.frames[i]);
    }
    mix.stem = None;
    mix.offset = 1200;
    mix.samples -= 1200;
    assert_eq!(
        render(&mut bank, &mix).unwrap().frames,
        &full.frames[1200..]
    );
    mix.listeners[0].eye = [12., 0., 0.];
    assert_eq!(render(&mut bank, &mix).unwrap().report.peak, 0.);
    let response = zone_impulse();
    assert_eq!(response.len(), 96000 * 4);
    assert!(response[..1499 * 4].iter().all(|x| *x == 0.));
    assert!(response[1499 * 4] > 0.05);
    assert!(response[94000 * 4..].iter().all(|x| x.abs() < 0.00001));
    for (field, value) in [
        ("send", json!(1.1)),
        ("fade", json!(-1)),
        ("halfExtents", json!([0, 1, 1])),
        ("id", json!("hall")),
    ] {
        let mut invalid = cfg.clone();
        invalid["graphMix"]["zones"][1][field] = value;
        assert!(validate(&invalid).is_err(), "{field}");
    }
}
