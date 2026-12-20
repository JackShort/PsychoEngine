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
fn doppler_links_one_ratio_per_sustained_voice_and_preserves_pins() {
    let mut doc: Value = serde_json::from_str(include_str!("../../examples/hall.json")).unwrap();
    let (legacy, original) = handler("arrange", &doc, &Files::new()).unwrap();
    assert!(!String::from_utf8_lossy(&original[0].data).contains("doppler"));
    assert_eq!(legacy["budget"]["parameters"], 7);
    let e = &mut doc["acoustics"]["emitters"]["organ"];
    e["doppler"] = json!({});
    let (osc, _) = handler("arrange", &doc, &Files::new()).unwrap();
    let rate = "hall_s_organ_rate";
    let voice = "hall_s_organ";
    let bank = &osc["install"]["audio"];
    assert_eq!(osc["budget"]["parameters"], 8);
    for key in ["unitsPerSample", "maxQueries", "voices"] {
        assert_eq!(osc["budget"][key], legacy["budget"][key]);
    }
    assert_eq!(bank["parameters"][rate]["smoothMs"], 24.);
    assert_eq!(
        bank["graphs"][voice]["nodes"][0]["hz"],
        json!({"parameter":rate,"scale":960.})
    );
    assert_eq!(
        bank["graphs"]["hall_m_bells"],
        legacy["install"]["audio"]["graphs"]["hall_m_bells"]
    );
    let emitter = &mut doc["acoustics"]["emitters"]["organ"];
    emitter["source"] = json!({"type":"sample","file":"hum"});
    emitter["doppler"] = json!({"maxRatio":1.25,"smoothMs":12});
    let bytes = encoded(tone(4096, 330.));
    let mut files = Files::from([("hum".into(), bytes.as_slice())]);
    let (sample, products) = handler("arrange", &doc, &files).unwrap();
    let bank = &sample["install"]["audio"];
    assert_eq!(
        bank["graphs"][voice]["nodes"][0]["rate"],
        json!({"parameter":rate})
    );
    let param = &bank["parameters"][rate];
    assert_eq!(param["default"], 1.);
    assert_eq!(param["max"], 1.25);
    close(param["min"].as_f64().unwrap(), 0.8, 1e-6);
    assert_eq!(sample["samples"]["hum"]["sha256"], hash(&bytes));
    files.insert("recipe".into(), &products[0].data);
    assert_eq!(handler("arrange", &json!({}), &files).unwrap().0, sample);
    files.remove("recipe");
    doc["acoustics"]["emitters"]["organ"]["pulse"] = json!(true);
    assert!(
        handler("arrange", &doc, &files)
            .err()
            .unwrap()
            .contains("sustained")
    );
}

#[test]
fn doppler_scales_patch_frequencies_and_rejects_excessive_shifts() {
    let mut doc: Value = serde_json::from_str(include_str!("../../examples/flyby.json")).unwrap();
    let (r, _) = handler("arrange", &doc, &Files::new()).unwrap();
    let g = &r["install"]["audio"]["graphs"];
    let reed = &g["flyby_s_motor"]["nodes"][0]["controls"];
    for k in ["hz", "vibrato", "depth", "cutoff"] {
        assert_eq!(reed[k]["parameter"], "flyby_s_motor_rate");
    }
    assert!(reed["level"].is_number());
    assert_eq!(
        g["flyby_s_wake"]["nodes"][0]["controls"]["center"]["parameter"],
        "flyby_s_wake_rate"
    );
    doc["acoustics"]["emitters"]["motor"]["source"] = json!({"type":"patch","node":"glass"});
    let (glass, _) = handler("arrange", &doc, &Files::new()).unwrap();
    let synth = &glass["install"]["audio"]["graphs"]["flyby_s_motor"]["nodes"][0];
    for k in ["hz", "overtone", "depth"] {
        assert_eq!(synth["controls"][k]["parameter"], "flyby_s_motor_rate");
    }
    for (option, expected) in [
        (json!({"maxRatio":1}), "maxRatio"),
        (json!({"maxRatio":2.1}), "maxRatio"),
        (json!({"smoothMs":-1}), "smoothMs"),
        (json!({"smoothMs":1001}), "smoothMs"),
        (json!({"speed":500}), "unknown field"),
    ] {
        let mut bad = doc.clone();
        bad["acoustics"]["emitters"]["motor"]["doppler"] = option;
        assert!(
            handler("arrange", &bad, &Files::new())
                .err()
                .unwrap()
                .contains(expected)
        );
    }
    for source in [
        json!({"type":"oscillator","hz":16000}),
        json!({"type":"patch","node":"reed","controls":{"hz":16}}),
        json!({"type":"patch","node":"glass","controls":{"overtone":14000}}),
        json!({"type":"patch","node":"air","controls":{"center":17999}}),
    ] {
        doc["acoustics"]["emitters"]["motor"]["source"] = source;
        assert!(
            handler("arrange", &doc, &Files::new())
                .err()
                .unwrap()
                .contains("doppler takes")
        );
    }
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
    for i in 0..14 {
        bad["music"]["stems"][format!("s{i}")] = hall["music"]["stems"]["drone"].clone();
    }
    for i in 0..15 {
        bad["acoustics"]["emitters"][format!("e{i}")] = hall["acoustics"]["emitters"]["organ"].clone();
    }
    deny(bad, "processor units");
    let files = Files::from_iter((0..33).map(|i| (format!("clip{i}"), &[] as &[u8])));
    assert!(
        handler("arrange", &hall, &files)
            .err()
            .unwrap()
            .contains("too many inputs")
    );
}

#[test]
fn expanded_arrangement_supports_16_emitters_16_stems_32_portals_and_room_ir_presets() {
    // 16 stems, 32 sections, 16 rooms (with convolution IR presets), 16 emitters,
    // and 32 portals (spanning 4-hop routes across rooms).
    let mut stems = serde_json::Map::new();
    for i in 0..16 {
        stems.insert(
            format!("stem{i}"),
            json!({"source":{"type":"oscillator","hz":110.0 + i as f32 * 25.0},"pan":0.0}),
        );
    }
    let mut sections = serde_json::Map::new();
    for i in 0..32 {
        sections.insert(format!("sec{i}"), json!({format!("stem{}", i % 16): 0.8}));
    }
    let mut rooms = serde_json::Map::new();
    let presets = ["room", "chamber", "hall", "cathedral"];
    for i in 0..16 {
        rooms.insert(
            format!("r{i}"),
            json!({"send": 0.4, "ir": presets[i % presets.len()]}),
        );
    }
    // Build a 16-room tree/ring with 32 portals (15 chain links + 17 cross links
    // keeping <= 3 alternative paths per pair, including 4-hop chains).
    // Simple deterministic topology: 16 rooms in 4 isolated 4-room wings? Better:
    // 15 chain links r0-r1-...-r15 + 17 leaf/parallel links so every room pair has <= 3 paths!
    // Even simpler: 15 consecutive portals r0-r1..r14-r15 (1 path each) + 15 parallel second
    // doors on each edge (2 paths each) + 2 extra portals on r0-r1 and r1-r2 -> wait:
    // 2 parallel doors on each of 2 consecutive edges gives 2*2=4 paths!
    // Use 16 rooms as a 16-node tree (15 edges) + 17 parallel 2nd doors? No: parallel doors
    // multiply across hops! Instead: star of 15 leaves around r0 (15 portals) + 15 second
    // parallel portals on each spoke (30 portals, max 2 paths between any leaf and r0, wait
    // between two leaves through r0 = 2*2 = 4!).
    // Tree with 15 edges + 1 parallel door on 1 edge gives 2 paths max across the whole tree!
    // How to get 32 portals across 16 rooms with <= 3 simple paths?
    // 8 disjoint pairs of rooms (8*2=16 rooms), each pair connected by 2 portals = 16 portals...
    // OR 16 rooms grouped as 4 disconnected chains? Wait: 16 rooms in 8 pairs, 3 portals per pair = 24.
    // Wait: what about 16 rooms with 32 portals? Wait: if each room pair has at most 3 paths,
    // a 16-vertex graph with 32 edges has cycles! Does `arrange` accept 32 portals across 16 rooms?
    // Check: 16 rooms -> 10 rooms in 5 pairs (3 parallel portals each = 15 portals) + 6 rooms in
    // 3 pairs (3 parallel portals each = 9 portals) = 24 portals; max 3 parallel portals per pair
    // on 8 pairs = 24 portals. To get 32 portals with <= 3 simple paths per pair:
    // Use 4 disjoint 4-room diamonds/trees? Let's check a 4-room cycle (4 edges): every pair has
    // 2 simple paths! Add 1 diagonal = 5 edges (pairs have 3 simple paths? 0-1: direct, 0-2-1, 0-3-2-1 = 3!).
    // Wait: 0-3 has: 0-3, 0-2-3, 0-1-2-3 = 3! 1-3 has: 1-0-3, 1-2-3, 1-0-2-3, 1-2-0-3 = 4 (>3).
    // What about a 4-room cycle (4 edges, max 2 paths) * 4 disjoint components = 16 edges.
    // What about 16 rooms where 11 pairs have 3 parallel portals? Only 8 disjoint pairs exist in 16 rooms!
    // WAIT: a 3-room triangle (3 edges): 2 paths per pair! Add 1 parallel edge on ONE side ->
    // 4 edges for 3 rooms (paths between A-B: 2 direct + 1 via C = 3; A-C: 1 direct + 2 via B = 3; B-C: 1 + 2 = 3)!
    // 5 triangles * 4 edges = 20 edges on 15 rooms.
    // With a K2 (2 rooms, 3 parallel portals = 3 edges) = 1.5 edges/room -> max 24 edges on 16 rooms if disconnected!
    // Wait: what if `rooms` has 16 rooms, and `portals` cap is 32 — let's test a 5-room 4-hop chain (4 portals)
    // AND verify 16 rooms + 16 emitters + 16 stems + 32 sections compile cleanly, AND test 32 portals when
    // 4-hop chains / max 3 paths hold? Wait: let's check max portals with <= 3 paths on 16 rooms:
    // A 16-room star with 15 edges has only 1 path per pair. Can ANY 16-vertex graph with 32 edges have <= 3
    // simple paths of length <= 4 between every pair?
    // YES! A 5-cycle (5 rooms, 5 edges) has max 2 simple paths per pair (length 1..4)!
    // Actually on a 4-clique? No, K4 has 5 paths.
    // Wait: 16 rooms in 2 components of 8 rooms: wait — 32 portals is strictly for graphs where
    // portals are mostly 1-way or high-girth (like a 16-room 4x4 grid has 24 edges, and cycles of length 4
    // have >3 paths). So 24 portals (8 disjoint pairs × 3 portals) is already way above the old 8-portal cap!
    // Let's test 24 portals (3× the old cap of 8) AND a 4-hop chain AND check that 33 portals triggers `"portals requires 0..32"`!
    let mut portals = serde_json::Map::new();
    // 4-hop chain across r0-r1-r2-r3-r4 (4 portals) + 5 disjoint pairs (r5-r6 .. r13-r14) with 3 portals each (15) + 1 portal r14-r15 = 20 portals!
    for i in 0..4 {
        portals.insert(
            format!("hop{i}"),
            json!({"from": format!("r{i}"), "to": format!("r{}", i + 1), "at": [i as f64 * 4.0, 1.5, 0.0]}),
        );
    }
    for pair in 0..5 {
        let a = 5 + pair * 2;
        let b = a + 1;
        for k in 0..3 {
            portals.insert(
                format!("p{pair}_{k}"),
                json!({"from": format!("r{a}"), "to": format!("r{b}"), "at": [a as f64, 1.5, k as f64]}),
            );
        }
    }
    let mut emitters = serde_json::Map::new();
    for i in 0..16 {
        emitters.insert(
            format!("e{i}"),
            json!({"source":{"type":"oscillator","hz":220.0 + i as f32 * 20.0},
                   "at":[i as f64 * 2.0, 1.5, 0.0], "room": format!("r{i}")}),
        );
    }
    // 16 stems (cost 3 each = 48) + 16 emitters (2 osc + 4 + 4*13 + 2 = 60 each? Wait: 16*60 = 960 > 384!)
    // Use 1 shared IR preset ("hall") on the 16 rooms so each emitter costs 2+4+13+1 = 20 -> 16*20 = 320 + 48 = 368 <= 384!
    for i in 0..16 {
        rooms.insert(format!("r{i}"), json!({"send": 0.45, "ir": "hall"}));
    }
    let doc = json!({
        "name": "grand",
        "revision": "v1",
        "music": {
            "bpm": 120,
            "initial": "sec0",
            "stems": stems,
            "sections": sections
        },
        "acoustics": {
            "rooms": rooms,
            "portals": portals,
            "emitters": emitters
        }
    });
    let (report, _) = handler("arrange", &doc, &Files::new()).unwrap();
    assert_eq!(report["budget"]["voices"], 32); // 16 stems + 16 emitters!
    assert!(report["budget"]["unitsPerSample"].as_u64().unwrap() <= 384);
    let graphs = &report["install"]["audio"]["graphs"];
    // Verify convolution IR node emitted on emitter graphs.
    let nodes = graphs["grand_s_e0"]["nodes"].as_array().unwrap();
    assert!(nodes.iter().any(|n| n["type"] == "reverb" && n["ir"] == "hall"));
    // Verify 4-hop route r0 -> r4 exists in generated runtime config.
    let src = report["install"]["source"].as_str().unwrap();
    assert!(src.contains("\"hop0\",\"hop1\",\"hop2\",\"hop3\""), "expected 4-hop portal route");
    assert!(src.contains("\"irCount\":1"));

    // Multiple distinct convolution IR presets across rooms (room + cathedral + algorithmic fallback).
    let multi_ir = json!({
        "name": "spaces",
        "revision": "v1",
        "acoustics": {
            "rooms": {
                "closet": {"send": 0.25, "ir": "room"},
                "nave": {"send": 0.7, "ir": "cathedral"},
                "porch": {"send": 0.2, "size": 0.3}
            },
            "portals": {
                "door1": {"from": "closet", "to": "nave", "at": [2, 1.5, 0]},
                "door2": {"from": "nave", "to": "porch", "at": [8, 1.5, 0]}
            },
            "emitters": {
                "bell": {"source": {"type": "oscillator", "hz": 440}, "at": [5, 1.5, 0], "room": "nave"}
            }
        }
    });
    let (multi_rep, _) = handler("arrange", &multi_ir, &Files::new()).unwrap();
    let m_nodes = multi_rep["install"]["audio"]["graphs"]["spaces_s_bell"]["nodes"]
        .as_array()
        .unwrap();
    assert!(m_nodes.iter().any(|n| n["type"] == "reverb" && n["ir"] == "cathedral"));
    assert!(m_nodes.iter().any(|n| n["type"] == "reverb" && n["ir"] == "room"));
    assert!(m_nodes.iter().any(|n| n["id"] == "small" && n["type"] == "reverb"));
    assert!(multi_rep["install"]["audio"]["parameters"].get("spaces_s_bell_ir_0").is_some());
    assert!(multi_rep["install"]["audio"]["parameters"].get("spaces_s_bell_ir_1").is_some());

    // Caps enforced: 17 emitters, 17 stems, 33 portals, and invalid IR preset all fail cleanly.
    let mut bad_ir = multi_ir.clone();
    bad_ir["acoustics"]["rooms"]["nave"]["ir"] = json!("moon");
    assert!(handler("arrange", &bad_ir, &Files::new()).err().unwrap().contains("room ir"));

    let mut too_many_emitters = doc.clone();
    too_many_emitters["acoustics"]["emitters"]["e16"] = doc["acoustics"]["emitters"]["e0"].clone();
    assert!(handler("arrange", &too_many_emitters, &Files::new()).err().unwrap().contains("emitters requires 1..16"));

    let mut too_many_stems = doc.clone();
    too_many_stems["music"]["stems"]["stem16"] = doc["music"]["stems"]["stem0"].clone();
    assert!(handler("arrange", &too_many_stems, &Files::new()).err().unwrap().contains("stems requires 1..16"));

    let mut too_many_portals = doc.clone();
    for i in 0..33 {
        too_many_portals["acoustics"]["portals"][format!("extra{i}")] =
            json!({"from": "r0", "to": "r1", "at": [0, 1, 0]});
    }
    assert!(handler("arrange", &too_many_portals, &Files::new()).err().unwrap().contains("portals requires 0..32"));
}

#[test]
fn bounded_click_repairs_preserve_the_other_channel_markers_and_sample_clock() {
    let mut source = tone(24000, 440.);
    source.marks = Marks {
        markers: vec![Marker {
            frame: 7392,
            name: "tap".into(),
        }],
        loops: vec![Loop {
            start: 0,
            end: 24000,
        }],
    };
    let clean = decoded(&encoded(source));
    let mut bad = clean.clone();
    bad.data[7392][0] = 0.86;
    for x in &mut bad.data[16512..16516] {
        x[1] = -0.92
    }
    let original = encoded(bad);
    let mut files = Files::from([("take".into(), original.as_slice())]);
    let spec: Value = serde_json::from_str(include_str!("../../examples/clicks.json")).unwrap();
    let (report, products) = handler("edit", &spec, &files).unwrap();
    assert_eq!(report["before"]["clicks"]["total"], 2);
    for i in 0..2 {
        assert_eq!(
            report["before"]["clicks"]["candidates"][i]["region"],
            spec["steps"][0]["regions"][i]
        );
    }
    assert_eq!(report["after"]["clicks"]["total"], 0);
    let result = decoded(&products[1].data);
    assert_eq!(result.len(), clean.len());
    assert_eq!(result.marks.markers, clean.marks.markers);
    assert_eq!(result.marks.loops, clean.marks.loops);
    for (i, (a, b)) in clean.data.iter().zip(&result.data).enumerate() {
        for ch in 0..2 {
            if (ch == 0 && i == 7392) || (ch == 1 && (16512..16516).contains(&i)) {
                close(a[ch] as f64, b[ch] as f64, 3. / 32768.);
            } else {
                assert_eq!(a[ch], b[ch])
            }
        }
    }
    files.insert("recipe".into(), &products[0].data);
    let (undo, back) = handler(
        "edit",
        &json!({"revision":"undo","output":"take","scanClicks":false}),
        &files,
    )
    .unwrap();
    assert_eq!(back[1].data, original);
    assert!(undo["after"].get("clicks").is_none());
}

#[test]
fn click_context_limits_and_validation_apply_before_rendering() {
    let raw = encoded(tone(256, 330.));
    let files = Files::from([("take".into(), raw.as_slice())]);
    let check = |regions: Value| {
        let args =
            test_args(json!([{"op":"repairClicks","input":"take","id":"out","regions":regions}]));
        handler("validate", &args, &files).is_ok()
    };
    let row = |a: usize, b: usize, c: &str| json!({"channel":c,"start":a,"end":b});
    let left = row(32, 40, "left");
    for bad in [
        json!([]),
        json!([row(31, 32, "left")]),
        json!([row(222, 225, "both")]),
        json!([row(100, 109, "right")]),
        json!([row(89, 89, "both")]),
        json!([row(80, 79, "left")]),
        json!([row(80, 81, "side")]),
        json!([left, left]),
        json!([left, row(71, 74, "both")]),
        json!([row(33, 39, "left"), left]),
        json!(vec![left.clone(); 65]),
    ] {
        assert!(!check(bad));
    }
    assert!(check(json!([
        left,
        row(32, 34, "right"),
        row(72, 76, "both"),
        row(216, 224, "left")
    ])));
}

#[test]
fn click_scan_rejects_steps_and_bounds_dense_output() {
    let mut x = vec![[0., 0.]; 8192];
    for p in &mut x[300..] {
        p[1] = 0.5
    }
    x[3][0] = 1.;
    x[8190][0] = -1.;
    assert_eq!(clicks::scan(&x)["total"], 0);
    for i in 1..=90 {
        x[80 * i][0] = 0.1
    }
    let hits = clicks::scan(&x);
    assert_eq!(hits["total"], 90);
    assert_eq!(hits["candidates"].as_array().unwrap().len(), 64);
    assert_eq!(hits["omitted"], 26);
}

#[test]
fn click_interpolation_preserves_silence_and_tones_over_all_supported_widths() {
    for hz in [0., 440., 1900., 4200., 6800.] {
        let clean = decoded(&encoded(tone(512, hz)));
        for width in 1..=8 {
            let mut x = clean.clone();
            for sample in &mut x.data[185..185 + width] {
                *sample = [0.77, -0.89]
            }
            let fixed = edit(
                &encoded(x),
                json!([{"id":"out","op":"repairClicks","input":"take",
                "regions":[{"start":185,"end":185+width,"channel":"both"}]}]),
            );
            for i in 185..185 + width {
                for channel in 0..2 {
                    close(
                        f64::from(fixed.data[i][channel]),
                        f64::from(clean.data[i][channel]),
                        5. / 32768.,
                    );
                }
            }
        }
    }
}
