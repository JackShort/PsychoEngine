use super::*;

fn catalog() -> Sources {
    Sources(BTreeMap::from([(
        "line".to_owned(),
        Source {
            rate: 22050,
            frames: 661500,
            speed: 1.,
        },
    )]))
}

#[test]
fn source_clock_keeps_exact_phase_across_save_and_controls() {
    let mut voices = Transport::default();
    let catalog = catalog();
    let play = json!({"instance":"narrator","cue":"line","rate":1.25});
    let mut controls = vec![(
        1,
        voices.command(&catalog, 1, play).unwrap()["cursor"].take(),
    )];
    for tick in 2..=97 {
        if tick == 40 {
            let saved = serde_json::to_vec(&voices).unwrap();
            assert_eq!(voices, serde_json::from_slice::<Transport>(&saved).unwrap());
        }
        for packet in voices.advance(tick, (13..19).contains(&tick)).unwrap() {
            controls.push((tick, packet["cursor"].clone()));
        }
    }
    let end = voices.get("narrator").unwrap();
    assert_eq!(end.source_sample, 41343);
    assert_eq!(end.sample_remainder, 45_000_000);
    assert_eq!(end.tick, 97);
    assert_eq!(end.revision, 3);
    let spans = sound_spans(controls).unwrap();
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0].source_at(2.), Some(459.375));
    assert_eq!(spans[0].source_at(13.), None);
    assert_eq!(spans[1].source_at(19.), Some(5512.5));
    assert_eq!(spans[1].source_at(97.), Some(41343.75));
}

#[test]
fn stop_and_eof_distinct_seeks_and_cap() {
    let mut voices = Transport::default();
    let sources = catalog();
    let play = json!({"instance":"one","cue":"line","sourceSample":661400});
    let seek = json!({"instance":"one","action":"seek","sourceSample":0});
    assert!(voices.command(&sources, 1, seek.clone()).is_err());
    voices.command(&sources, 1, play).unwrap();
    voices.advance(2, false).unwrap();
    assert_eq!(voices.get("one").unwrap().status, Status::Ended);
    voices.command(&sources, 2, seek.clone()).unwrap();
    assert_eq!(voices.get("one").unwrap().status, Status::Playing);
    voices
        .command(&sources, 2, json!({"instance":"one","action":"stop"}))
        .unwrap();
    assert!(voices.command(&sources, 2, seek).is_err());
    for i in 0..32 {
        let play = json!({"instance":format!("instance{i}"),"cue":"line"});
        voices.command(&sources, 2, play).unwrap();
    }
    assert!(voices.get("one").is_none());
    assert_eq!(voices.len(), 32);
    let before = voices.clone();
    for invalid in [
        json!({"instance":"more","cue":"line"}),
        json!({"instance":"instance0","action":"seek","sourceSample":661500}),
        json!({"instance":"instance1","action":"rate","rate":0}),
        json!({"instance":"instance2","cue":"missing"}),
        json!({"instance":"instance2","cue":"line","pitch":-1}),
        json!({"instance":"constructor","cue":"line"}),
    ] {
        assert!(voices.command(&sources, 3, invalid).is_err());
        assert_eq!(voices, before);
    }
}

#[test]
fn graph_window_preserves_source_phase_and_stops_on_sample() {
    let spec = json!({"graphs":{"tone":{"duration":0.01,"gain":0.5,"fade":0.,
       "nodes":[{"id":"n","type":"oscillator","hz":1000}]}}});
    let mut bank = Bank::compile(&spec).unwrap();
    let source = bank.clip("tone").unwrap();
    let mut input: Request = serde_json::from_value(json!({
        "samples":512,
        "events":[{"cue":"tone","sample":3,"window":{
           "sourceSample":471.,"rate":1.,"loop":true,"untilSample":31
        }}]
    }))
    .unwrap();
    let mix = render(&mut bank, &input).unwrap();
    assert_eq!(mix.report.voices[0].end, 31);
    assert_eq!(&mix.frames[3..12], &source.samples[471..480]);
    assert_eq!(&mix.frames[12..31], &source.samples[..19]);
    assert!(mix.frames[31..].iter().all(|&v| v == Vec2::ZERO));
    input.events[0].window.as_mut().unwrap().source_sample = 480.;
    assert!(render(&mut bank, &input).is_err());
}

#[test]
fn streamed_assets_drive_sound_cursors_with_seek_and_eof() {
    let assets = BTreeMap::from([(
        "long_flac".into(),
        crate::Asset {
            source: "assets/data/0.wav".into(),
            digest: "0".repeat(64),
            format: "wav".into(),
            license: "MIT".into(),
            author: "Test".into(),
            distribute: true,
            bytes: 1024,
            settings: json!({
                "cue": "speech",
                "stream": {"sampleRate": 48000, "frames": 5000, "channels": 2, "codec": "flac", "blockFrames": 2048}
            }),
        },
    )]);
    let audio = json!({"cues":{"speech":{"file":"long_flac"}}});
    let sources = Sources::from_parts(&audio, &assets);
    let mut tr = Transport::default();
    tr.command(&sources, 0, json!({"instance":"s1","cue":"speech","rate":1.0}))
        .unwrap();
    tr.advance(1, false).unwrap();
    let c = tr.get("s1").unwrap();
    assert_eq!(c.source_rate, 48000);
    assert_eq!(c.source_sample, 800);
    assert!(c.playing());
    // Seek near the end and advance to EOF.
    tr.command(
        &sources,
        2,
        json!({"instance":"s1","action":"seek","sourceSample":4500}),
    )
    .unwrap();
    tr.advance(3, false).unwrap();
    assert_eq!(tr.get("s1").unwrap().status, Status::Ended);
}
