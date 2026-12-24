use super::*;

fn stage(config: Value) -> crate::Stage {
    let p:crate::Project=serde_json::from_value(json!({
      "game":{"schema":1,"id":"echo","name":"Audio","scene":"main","seed":7,
        "tickLimit":600,"rules":"game","environment":{},"terrain":{"form":"flat","water":"dry"},
        "play":{"sdk":{"version":1},"audio":config}},
      "scene":{"schema":1,"scene":"main","entities":[]},"scripts":{"game":"return {step(f){}}"}
    })).unwrap();
    crate::Stage::from_project(&p)
}

fn plan() -> crate::Stage {
    stage(json!({
        "parameters":{"speed":{"default":0,"min":0,"max":1,"smoothMs":10}},
        "cues":{"a":{"preset":"tap"},"b":{"preset":"thump"},"extra":{"preset":"hiss"}},
        "graphs":{"air":{"continuous":true}},
        "soundEvents":{"step":{"layers":[
            {"noRepeat":true,"variants":[{"cue":"a","weight":7,"gainSpread":0.1},{"cue":"b","pitchSpread":0.06}]},
            {"afterSamples":780,"when":{"parameter":"speed","min":0.5},"variants":[{"cue":"extra"}]}
        ]}}
    }))
}
fn tick(
    state: &mut SoundTimeline,
    p: &crate::Stage,
    n: u32,
    commands: Vec<Value>,
) -> Result<Vec<Value>> {
    state.tick(p, &mut Transport::default(), n, 128, false, commands)
}

#[test]
fn delayed_layers_and_dedup_restore_both_rng_and_time() {
    let p = plan();
    let mut state = SoundTimeline::default();
    let call = json!({"event":"step","offsetSamples":100,"id":"shoe","bus":"ui","at":[1,2,3]});
    let first = tick(
        &mut state,
        &p,
        1,
        vec![
            call.clone(),
            call.clone(),
            json!({"parameter":"speed","value":1,"offsetSamples":210}),
        ],
    )
    .unwrap();
    assert_eq!(first.len(), 2);
    assert_eq!(first[0]["bus"], "ui");
    assert_eq!(first[0]["offsetSamples"], 100);
    assert_eq!(first[0]["id"], "shoe/0");
    let mut clone = serde_json::from_value(json!(state)).unwrap();
    let commands = vec![call, json!({"event":"step","sample":1800})];
    let second = tick(&mut state, &p, 2, commands.clone()).unwrap();
    assert_eq!(second, tick(&mut clone, &p, 2, commands).unwrap());
    assert_eq!(second.len(), 2);
    assert_eq!(second[0]["cue"], "extra");
    assert_eq!(second[0]["offsetSamples"], 80);
    assert_eq!(second[1]["offsetSamples"], 200);
    assert_ne!(first[0]["cue"], second[1]["cue"]);
    assert_eq!(clone, state);
    assert_eq!(
        tick(&mut state, &p, 3, vec![]).unwrap()[0]["offsetSamples"],
        180
    );
}
#[test]
fn interrupted_parameter_ramps_and_control_order() {
    let p = plan();
    let bank = p.sound_bank.as_ref().unwrap();
    let mut state = SoundTimeline::default();
    let events = tick(
        &mut state,
        &p,
        1,
        vec![
            json!({"parameter":"speed","value":0,"offsetSamples":360}),
            json!({"parameter":"speed","value":1,"offsetSamples":120}),
            json!({"cue":"air","instance":"wind","offsetSamples":25}),
            json!({"stop":"wind","offsetSamples":25}),
        ],
    )
    .unwrap();
    assert_eq!(events[0]["instance"], "wind");
    assert_eq!(events[1]["stop"], "wind");
    assert_eq!(events[2]["value"], 1.);
    assert_eq!(state.value(bank, "speed", 1160), 0.5);
    assert_eq!(state.value(bank, "speed", 1400), 0.25);
    assert_eq!(state.value(bank, "speed", 1640), 0.);
    assert_eq!(state.parameters(bank, 3)["speed"], 0.);
    let quiet = tick(&mut state, &p, 2, vec![json!({"event":"step"})]).unwrap();
    assert_eq!(quiet.len(), 1);
}

#[test]
fn moves_reach_a_playing_stream_in_order_and_reject_the_rest() {
    let p = plan();
    let mut state = SoundTimeline::default();
    let events = tick(
        &mut state,
        &p,
        1,
        vec![
            json!({"move":"wind","at":[4,1,0],"velocity":[6,0,0],"offsetSamples":300}),
            json!({"cue":"air","instance":"wind","at":[0,1,0],"velocity":[6,0,0],"spatial":{"doppler":0.5}}),
        ],
    )
    .unwrap();
    assert_eq!(events[0]["instance"], "wind");
    assert_eq!(events[0]["spatial"]["doppler"], 0.5);
    assert_eq!(events[1], json!({"move":"wind","at":[4,1,0],"velocity":[6,0,0],"offsetSamples":300}));
    for v in [
        json!({"move":"gone","at":[0,0,0]}),
        json!({"move":"wind","at":[0,0,0],"gain":2}),
        json!({"move":"wind","at":[0,20000000,0]}),
        json!({"move":"wind","velocity":[0,2000,0]}),
        json!({"cue":"a","velocity":[0,2000,0]}),
        json!({"cue":"a","spatial":{"doppler":9}}),
        json!({"cue":"a","spatial":{"panning":"surround"}}),
    ] {
        assert!(tick(&mut state.clone(), &p, 2, vec![v.clone()]).is_err(), "{v}")
    }
    // A finite cue may carry a velocity and its own spatial settings.
    let cue = json!({"cue":"a","at":[1,0,0],"velocity":[0,0,3],"spatial":{"panning":"pan","occlusion":0}});
    assert_eq!(tick(&mut state, &p, 2, vec![cue.clone()]).unwrap().len(), 1);
}

#[test]
fn future_start_pauses_with_game_and_survives_save() {
    let p = plan();
    let mut state = SoundTimeline::default();
    assert!(
        tick(&mut state, &p, 1, vec![json!({"cue":"b","sample":1655})])
            .unwrap()
            .is_empty()
    );
    state
        .tick(&p, &mut Transport::default(), 2, 128, true, vec![])
        .unwrap();
    let mut restored = serde_json::from_value(json!(state)).unwrap();
    assert_eq!(
        tick(&mut restored, &p, 3, vec![]).unwrap(),
        vec![json!({"cue":"b","offsetSamples":55})]
    );
    assert!(restored.is_empty());
}

#[test]
fn reject_ambiguous_controls_and_excessive_work() {
    let p = plan();
    for v in [
        json!({"event":"step","sample":799}),
        json!({"cue":"a","sample":800,"offsetSamples":1}),
        json!({"event":"step","offsetSamples":800}),
        json!({"parameter":"speed","value":1.1}),
        json!({"event":"step","pitch":-1}),
        json!({"event":"unknown"}),
        json!({"cue":"air"}),
        json!({"stop":"missing"}),
        json!({"cue":"a","sample":2000000}),
        json!({"cue":"a","cursor":null}),
    ] {
        assert!(
            tick(&mut SoundTimeline::default(), &p, 1, vec![v.clone()]).is_err(),
            "{v}"
        )
    }
    assert!(
        tick(
            &mut SoundTimeline::default(),
            &p,
            1,
            vec![json!({"event":"step"}); 17]
        )
        .is_err()
    );
    for v in [
        json!({"weight":0}),
        json!({"cue":"nope"}),
        json!({"cue":"a","when":{"parameter":"missing","min":0}}),
    ] {
        let mut c =
            json!({"cues":{"a":{}},"soundEvents":{"x":{"layers":[{"variants":[{"cue":"a"}]}]}}});
        c["soundEvents"]["x"]["layers"][0]["variants"][0]
            .as_object_mut()
            .unwrap()
            .extend(v.as_object().unwrap().clone());
        assert!(EventBank::compile(&c).is_err())
    }
}

#[test]
fn voice_limits_accept_up_to_max_voices_and_preserve_defaults() {
    assert_eq!(DEFAULT_TRACKED_VOICES, 32);
    assert_eq!(DEFAULT_ACTIVE_VOICES, 44);
    for ok in [
        json!({"voiceLimits": {"tracked": 32, "active": 44}}),
        json!({"voiceLimits": {"tracked": 128, "active": 256}}),
        json!({"voiceLimits": {"tracked": MAX_VOICES, "active": MAX_VOICES}}),
    ] {
        assert!(EventBank::compile(&ok).is_ok(), "rejected {ok}");
    }
    for bad in [
        json!({"voiceLimits": []}),
        json!({"voiceLimits": {"tracked": 0}}),
        json!({"voiceLimits": {"active": 0}}),
        json!({"voiceLimits": {"tracked": MAX_VOICES + 1}}),
        json!({"voiceLimits": {"active": MAX_VOICES + 1}}),
        json!({"voiceLimits": {"tracked": 12.5}}),
        json!({"voiceLimits": {"unknown": 16}}),
    ] {
        assert!(EventBank::compile(&bad).is_err(), "accepted {bad}");
    }
}
