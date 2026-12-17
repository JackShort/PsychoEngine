use super::*;
use sound::{Clip, Loop, Marker, Marks};
use std::f64::consts::TAU;

fn tone(n: usize, hz: f64) -> Clip {
    Clip::new(
        (0..n)
            .map(|i| {
                let x = (0.52 * libm::sin(TAU * i as f64 * hz / RATE as f64)) as f32;
                [x, -x]
            })
            .collect(),
        Marks::default(),
    )
}
fn encoded(mut a: Clip) -> Vec<u8> {
    wav::quantize(&mut a);
    wav::encode(&a)
}
fn decoded(bytes: &[u8]) -> Clip {
    wav::Input::read(bytes, None).unwrap().decode().unwrap()
}
fn test_args(steps: Value) -> Value {
    json!({"revision":"test","images":false,"steps":steps})
}
fn edit(bytes: &[u8], steps: Value) -> Clip {
    let (report, files) = handler(
        "edit",
        &test_args(steps),
        &Files::from([("take".into(), bytes)]),
    )
    .unwrap();
    assert_eq!(report["sources"]["take"]["sha256"], hash(bytes));
    decoded(&files.iter().find(|a| a.id == "result").unwrap().data)
}
fn close(a: f64, b: f64, eps: f64) {
    assert!((a - b).abs() <= eps, "{a} vs {b}, tolerance {eps}")
}

#[test]
fn ranges_and_branches_preserve_samples_and_metadata() {
    let mut original = tone(1600, 120.);
    original.marks.markers = vec![
        Marker {
            frame: 304,
            name: "cue α".into(),
        },
        Marker {
            frame: 831,
            name: "edge".into(),
        },
    ];
    original.marks.loops = vec![Loop {
        start: 251,
        end: 391,
    }];
    let bytes = encoded(original);
    let src = decoded(&bytes);
    assert_eq!(encoded(src.clone()), bytes);
    let swapped = edit(
        &bytes,
        json!([
            {"id":"full","op":"concat","inputs":["b","a"]},
            {"id":"a","op":"split","input":"take","at":831,"right":"b"},
            {"id":"end","op":"reverse","input":"full"}
        ]),
    );
    let mut expected = src.data.clone();
    expected.rotate_left(831);
    expected.reverse();
    assert_eq!(expected, swapped.data);
    assert_eq!(
        swapped.marks.markers[0],
        Marker {
            frame: 830 - 304,
            name: "cue α".into()
        }
    );
    assert_eq!(swapped.marks.markers[1].frame, 1599);
    assert_eq!(
        swapped.marks.loops,
        vec![Loop {
            start: 831 - 391,
            end: 831 - 251
        }]
    );

    let cut = edit(
        &bytes,
        json!([
            {"id":"new","op":"trim","input":"take","start":640,"end":681},
            {"id":"cut","op":"splice","input":"take","start":270,"end":310,"insert":"new"}
        ]),
    );
    let expected = [&src.data[..270], &src.data[640..681], &src.data[310..]].concat();
    assert_eq!(cut.data, expected);
    assert_eq!(
        cut.marks.loops,
        vec![Loop {
            start: 251,
            end: 392
        }]
    );
    assert_eq!(cut.marks.markers[0].frame, 832);
    let mut args = test_args(json!([]));
    args["sources"] = json!({"take":{"range":{"start":100,"end":700}}});
    let files = Files::from([("take".into(), bytes.as_slice())]);
    let (report, products) = handler("edit", &args, &files).unwrap();
    assert_eq!(report["sources"]["take"]["frames"], 1600);
    assert_eq!(report["sources"]["take"]["editFrames"], 600);
    let clip = decoded(&products[1].data);
    assert_eq!(clip.data, &src.data[100..700]);
    assert_eq!(clip.marks.markers[0].frame, 204);
}

#[test]
fn fades_crossfades_layers_and_marker_wrapping_are_sample_accurate() {
    let src = Clip::new(vec![[0.5, 0.5]; 64], Marks::default());
    let bytes = encoded(src);
    let a = edit(
        &bytes,
        json!([
            {"id":"fade","op":"fade","input":"take","fadeIn":5,"fadeOut":8,"curve":"linear"},
            {"id":"double","op":"crossfade","left":"fade","right":"fade","frames":8}
        ]),
    );
    assert_eq!(a.len(), 120);
    assert_eq!(a.data[0], [0.; 2]);
    assert_eq!(a.data[1], [0.125; 2]);
    assert_eq!(a.data[56], [0.5; 2]);
    assert_eq!(a.data[63], [0.5; 2]);
    assert_eq!(a.data[119], [0.; 2]);
    let a = edit(
        &bytes,
        json!([
            {"id":"layered","op":"layer","frames":128,"layers":[{"input":"take","at":3,"pan":-1.0},{"input":"take","at":57,"pan":1.0}]}
        ]),
    );
    close(a.data[4][0] as f64, 0.5_f64.sqrt(), 0.00002);
    assert_eq!(a.data[4][1], 0.);
    assert_eq!(a.data[58][0], a.data[58][1]);
    assert_eq!(a.data[121], [0.; 2]);
    let b = encoded(tone(4859, 325.));
    let out = edit(
        &b,
        json!([
            {"id":"mark","op":"markers","input":"take","markers":[{"frame":4,"name":"faded"},{"frame":1030,"name":"land"}]},
            {"id":"wrap","op":"loop","input":"mark","crossfade":1024}
        ]),
    );
    let src = decoded(&b);
    assert_eq!(out.len(), 3835);
    assert_eq!(out.data[0], src.data[1024]);
    assert_eq!(out.data[3834], src.data[1023]);
    assert_eq!(
        out.marks.loops,
        [Loop {
            start: 0,
            end: 3835
        }]
    );
    assert_eq!(out.marks.markers[0].frame, 6);
    assert_eq!(out.marks.markers[1].frame, 2815);
}

fn pitch_hz(sig: &Clip) -> f64 {
    let mut zeroes = vec![];
    let edge = sig.len() / 10;
    for (index, x) in sig.data[edge..sig.len() - edge].windows(2).enumerate() {
        let (a, b) = (x[0][0], x[1][0]);
        if a <= 0. && b > 0. {
            zeroes.push(index as f64 - f64::from(a / (b - a)))
        }
    }
    assert!(zeroes.len() > 7);
    RATE as f64 * (zeroes.len() - 1) as f64 / (zeroes.last().unwrap() - zeroes[0])
}
#[test]
fn duration_and_pitch_are_independent_and_channels_stay_linked() {
    let src = encoded(tone(24000, 440.));
    for s in [-24., -12., -7., -3., 3., 7., 12., 24.] {
        let clip = edit(
            &src,
            json!([{"id":"p","op":"pitch","input":"take","semitones":s}]),
        );
        let target = 440. * libm::exp2(s / 12.);
        assert_eq!(clip.len(), 24000);
        assert!(clip.data.iter().all(|v| v[0] == -v[1]));
        close(pitch_hz(&clip), target, 1.0)
    }
    for k in [0.25, 0.5, 0.85, 1.4, 2., 4.] {
        let clip = edit(
            &src,
            json!([{"id":"s","op":"stretch","input":"take","factor":k}]),
        );
        assert_eq!(clip.len(), (24000. * k) as usize);
        assert!(clip.data.iter().all(|v| v[0] == -v[1]));
        close(pitch_hz(&clip), 440., 1.)
    }
}

fn rms(samples: &[[f32; 2]]) -> f64 {
    let energy: f64 = samples
        .iter()
        .flatten()
        .map(|&x| f64::from(x).powi(2))
        .sum();
    (energy / (2 * samples.len()) as f64).sqrt()
}
#[test]
fn dynamics_filters_and_tails_have_measurable_effects() {
    let x = tone(6400, 1000.);
    let input = encoded(x.clone());
    let base = rms(&x.data);
    let delta = |row: Value| {
        let c = edit(&input, json!([row]));
        20. * libm::log10(rms(&c.data[1000..]) / base)
    };
    for kind in ["lowpass", "highpass", "bandpass", "notch"] {
        let db = delta(json!({"id":"f","input":"take","op":"filter","kind":kind,"hz":1000}));
        match kind {
            "bandpass" => close(db, 0., 0.02),
            "notch" => assert!(db < -60.),
            _ => close(db, -3., 0.04),
        }
    }
    for (kind, hz) in [("peak", 1000), ("lowShelf", 8000), ("highShelf", 100)] {
        close(
            delta(json!({"id":"eq","input":"take","op":"eq","kind":kind,"db":-6,"hz":hz})),
            -6.,
            0.02,
        )
    }
    let db = delta(
        json!({"id":"c","input":"take","op":"compress","ratio":4,"thresholdDb":-24,
                         "attackMs":0,"kneeDb":0,"releaseMs":600}),
    );
    close(db, -13.74, 0.1);
    assert!(delta(json!({"id":"d","input":"take","op":"distort","driveDb":12})) > 5.);
    close(
        delta(json!({"id":"n","input":"take","op":"normalize","targetDbfs":-8})),
        -2.32,
        0.02,
    );

    let impulse = encoded(Clip::new(vec![[0.5; 2]; 1], Marks::default()));
    let echo = edit(
        &impulse,
        json!([{"id":"d","input":"take","op":"delay","delayMs":2,
        "feedback":0.5,"mix":1,"pingPong":true,"tailFrames":384}]),
    );
    assert_eq!(echo.data[96], [0.5, 0.]);
    assert_eq!(echo.data[192], [0., 0.25]);
    assert_eq!(echo.data[384], [0., 0.0625]);
    let wet = edit(
        &impulse,
        json!([{"id":"r","input":"take","op":"reverb","decaySeconds":0.35,
        "predelayMs":10,"mix":1,"tailFrames":48000}]),
    );
    assert_eq!(wet.len(), 48001);
    assert_eq!(rms(&wet.data[..480 + 319]), 0.);
    assert!(rms(&wet.data[480 + 319..16000]) > 0.0003);
    assert!(rms(&wet.data[32000..]) < 0.0001)
}

#[test]
fn packed_spectrum_never_cancels_side_only_content() {
    let input = encoded(tone(48000, 1000.));
    let files = Files::from([("tone".into(), input.as_slice())]);
    let (report, _) = handler("analyze", &json!({"images":false}), &files).unwrap();
    let a = &report["after"];
    close(a["spectrum"]["dominantHz"].as_f64().unwrap(), 1000., 0.25);
    close(a["stereoCorrelation"].as_f64().unwrap(), -1., 1e-9);
    close(a["loudness"]["lufs"].as_f64().unwrap(), -5.72, 0.1);
    assert_eq!(a["loudness"]["accepted"], 7);
    close(a["rmsDbfs"].as_f64().unwrap(), -8.69, 0.05);
    let silent = encoded(Clip::new(vec![[0.; 2]; 128], Marks::default()));
    let (quiet, _) = handler(
        "analyze",
        &json!({"images":false}),
        &Files::from([("pause".into(), silent.as_slice())]),
    )
    .unwrap();
    assert!(quiet["after"]["spectrum"]["dominantHz"].is_null());
    assert_eq!(quiet["after"]["loudness"]["status"], "shorterThanWindow");
    let (pegged, _) = handler(
        "edit",
        &test_args(json!([{"op":"gain","input":"tone","id":"hot","db":12}])),
        &files,
    )
    .unwrap();
    assert!(pegged["after"]["clippedSamples"].as_u64().unwrap() > 24000);
    assert_eq!(pegged["after"]["peak"], 1.0)
}

#[test]
fn generated_sources_are_seeded_editable_and_replayable() {
    let mut settings = test_args(json!([{"op":"synth","id":"chord","frames":8192,"seed":19,
    "voices":[
        {"wave":"sine","hz":{"keys":[[0,220],[4096,330]]},"fadeOut":512,"pan":-0.3},
        {"wave":"sawtooth","hz":625,"fadeIn":500,"fadeOut":300,"gain":0.03},
        {"wave":"triangle","hz":850,"fm":{"hz":20,"depth":60},"gain":0.08},
        {"wave":"square","hz":700,"phase":0.21,"gain":0.04},
        {"wave":"brown","gain":0.025},{"wave":"pink","gain":0.04},
        {"wave":"white","gain":{"keys":[[0,0.12],[2400,0.0]]}}
    ]}]));
    let (report, products) = handler("edit", &settings, &Files::new()).unwrap();
    let docs = Files::from([("recipe".to_owned(), products[0].data.as_slice())]);
    assert_eq!(report["after"]["frames"], 8192);
    assert_eq!(report["after"]["clippedSamples"], 0);
    let (copy, replay) = handler("edit", &json!({}), &docs).unwrap();
    assert_eq!(copy, report);
    assert_eq!(replay[1].data, products[1].data);
    let branch =
        json!({"revision":"mirror","append":[{"id":"backwards","op":"reverse","input":"chord"}]});
    let (variant, bakes) = handler("edit", &branch, &docs).unwrap();
    assert_eq!(variant["parentHash"], hash(&products[0].data));
    let mut expected = decoded(&products[1].data).data;
    expected.reverse();
    assert_eq!(expected, decoded(&bakes[1].data).data);
    settings["steps"][0]["seed"] = json!(20);
    let (_, fresh) = handler("edit", &settings, &Files::new()).unwrap();
    assert_ne!(fresh[1].data, products[1].data);
}

#[test]
fn invalid_inputs_boundaries_and_overruns_are_atomic() {
    let raw = encoded(tone(1000, 110.));
    let orig = hash(&raw);
    let files = Files::from([("take".into(), raw.as_slice())]);
    for steps in [
        json!([{"op":"reverse","id":"v","input":"missing"}]),
        json!([{"op":"reverse","id":"a","input":"b"},{"op":"gain","id":"b","input":"a","db":0}]),
        json!([{"op":"trim","id":"outside","input":"take","start":1,"end":1001}]),
        json!([{"op":"gain","id":"b","input":"take","db":0,"typo":1}]),
        json!([{"op":"loop","id":"v","input":"take","crossfade":501}]),
        json!([{"op":"filter","id":"v","input":"take","kind":"highpass","hz":25100}]),
        json!([{"op":"synth","id":"v","frames":5000,"voices":[{"wave":"sine","hz":{"keys":[[1,220]]}}]}]),
        json!([{"op":"markers","id":"v","input":"take","markers":[{"frame":1000,"name":"past"}]}]),
        json!([{"op":"layer","id":"v","layers":[{"input":"take","at":2880000}]}]),
        json!([{"op":"synth","id":"v","frames":2880000,"voices":vec![json!({"wave":"sine","hz":200});5]}]),
    ] {
        assert!(
            handler("edit", &test_args(steps.clone()), &files).is_err(),
            "{steps}"
        );
    }
    for meta in [
        json!({"sha256":"1".repeat(64)}),
        json!({"bits":32}),
        json!({"range":{"start":100,"end":1050}}),
        json!({"layout":"mono"}),
    ] {
        let mut args = test_args(json!([]));
        args["sources"] = json!({"take":meta});
        assert!(handler("edit", &args, &files).is_err())
    }
    assert_eq!(hash(&raw), orig);
}

/// mono impulse payload with an odd-length ancillary chunk and padding
fn mono(bits: u16, float: bool, hz: u32, code: &[u8]) -> Vec<u8> {
    let stride = bits / 8;
    let mut b = vec![];
    b.extend_from_slice(b"RIFF\0\0\0\0WAVEJUNK\x01\0\0\0X\0fmt \x10\0\0\0");
    b.extend_from_slice(&(if float { 3u16 } else { 1 }).to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&hz.to_le_bytes());
    b.extend_from_slice(&(hz * stride as u32).to_le_bytes());
    b.extend_from_slice(&stride.to_le_bytes());
    b.extend_from_slice(&bits.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(code.len() as u32).to_le_bytes());
    b.extend_from_slice(code);
    if code.len() % 2 != 0 {
        b.push(0)
    }
    let n = b.len() as u32 - 8;
    b[4..8].copy_from_slice(&n.to_le_bytes());
    b
}
#[test]
fn native_pcm_floats_resampling_and_partial_file_refusal() {
    for (float, bits, raw) in [
        (false, 8, vec![192]),
        (false, 16, vec![0, 64]),
        (false, 24, vec![0, 0, 64]),
        (false, 32, vec![0, 0, 0, 64]),
        (true, 32, 0.5f32.to_le_bytes().to_vec()),
        (true, 64, 0.5f64.to_le_bytes().to_vec()),
    ] {
        let wav = mono(bits, float, 44100, &raw.repeat(441));
        let clip = decoded(&wav);
        assert_eq!(clip.len(), 480);
        assert!(
            clip.data
                .iter()
                .flatten()
                .all(|v| (0.5 - *v).abs() < 0.00001)
        );
        for n in [0, 1, 4, 12, 33, wav.len() - 1] {
            assert!(wav::Input::read(&wav[..n], None).is_err())
        }
    }
    let invalid = mono(32, true, 48000, &f32::NAN.to_le_bytes());
    assert!(wav::Input::read(&invalid, None).unwrap().decode().is_err())
}

#[test]
fn arrangement_branches_retire_but_never_substitute_sample_pins() {
    let music = json!({"bpm":120.0,"initial":"quiet","sections":{"quiet":{"s":0.7}},
        "stems":{"s":{"source":{"type":"sample","file":"score","beats":1}}}});
    let source = json!({"version":1,"name":"hall","revision":"a","music":music});
    let clip = encoded(tone(24000, 640.));
    let other = encoded(tone(24000, 1280.));
    let mut files = Files::from([("score".into(), clip.as_slice())]);
    let (r, p) = handler("arrange", &source, &files).unwrap();
    assert_eq!(r["budget"]["unitsPerSample"], 7);
    assert_eq!(r["samples"]["score"]["sha256"], hash(&clip));
    files.insert("recipe".into(), p[0].data.as_slice());
    assert_eq!(r, handler("arrange", &json!({}), &files).unwrap().0);
    files.insert("score".into(), other.as_slice());
    assert!(
        handler("arrange", &json!({}), &files)
            .err()
            .unwrap()
            .contains("pin")
    );
    assert!(
        handler("arrange", &json!({"revision":"b"}), &files)
            .err()
            .unwrap()
            .contains("pin")
    );
    files.remove("score");
    files.insert("variation".into(), other.as_slice());
    let mut branch = json!({"revision":"b","music":music});
    branch["music"]["stems"]["s"]["source"]["file"] = json!("variation");
    let (new, _) = handler("arrange", &branch, &files).unwrap();
    assert_eq!(new["parentHash"], r["recipeSha256"]);
    assert_eq!(new["samples"]["variation"]["sha256"], hash(&other));
    assert!(new["samples"].get("score").is_none());
    assert_eq!(
        new["install"]["audio"]["graphs"]["hall_m_s"]["nodes"][0]["loop"],
        true
    );
}

#[test]
fn arrangement_rejects_bad_routing_unsupported_sources_and_excessive_work() {
    let hall: Value = serde_json::from_str(include_str!("../../examples/hall.json")).unwrap();
    let deny = |doc: Value, msg: &str| {
        let reason = handler("arrange", &doc, &Files::new()).err().unwrap();
        assert!(reason.contains(msg), "{reason} missing {msg}")
    };
    let (r, _) = handler("arrange", &hall, &Files::new()).unwrap();
    assert_eq!(r["budget"]["maxQueries"], 17);
    let mut bad = hall.clone();
    bad["parentHash"] = json!("xyz");
    deny(bad, "parent");
    let mut bad = hall.clone();
    bad["music"]["bpm"] = json!(97.1234);
    deny(bad, "three decimals");
    let mut bad = hall.clone();
    bad["name"] = json!("constructor");
    deny(bad, "letters");
    let mut bad = hall.clone();
    bad["music"]["stems"]["drone"]["source"]["controls"]["foo"] = json!(1.0);
    deny(bad, "unknown DSP control");
    let mut bad = hall.clone();
    bad["acoustics"]["portals"]["gate"]["to"] = json!("street");
    deny(bad, "different declared rooms");
    let mut bad = hall.clone();
    for i in 1..4 {
        bad["acoustics"]["portals"][format!("gate{i}")] =
            hall["acoustics"]["portals"]["gate"].clone()
    }
    deny(bad, "alternative paths");
    let mut bad = hall.clone();
    for key in ["one", "two", "three"] {
        bad["music"]["stems"][key] = hall["music"]["stems"]["drone"].clone()
    }
    for key in ["organ2", "organ3"] {
        bad["acoustics"]["emitters"][key] = hall["acoustics"]["emitters"]["organ"].clone();
    }
    deny(bad, "processor units");
    let files = Files::from_iter((0..9).map(|i| (format!("clip{i}"), &[] as &[u8])));
    assert!(
        handler("arrange", &hall, &files)
            .err()
            .unwrap()
            .contains("too many inputs")
    );
}
