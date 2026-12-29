//! Comprehensive unit test suite for `pe-audio`:
//! 1. Embedded DSP library, schema validation, entity components, ER-85 play.audio checks
//! 2. Dormant activation, optional sibling dependencies, Psychoscript API & `.d.ts`
//! 3. Adaptive milli-BPM score clock & quantized section transitions
//! 4. Geometric room/portal/5-ray occlusion, propagation delay, Doppler, ER-78 restart identity
//! 5. Spatial acoustic zones & `AtmosphereField`/`WaterField` coupling via `ServiceLookup`
//! 6. Canonical `PEAU` binary `snapshot`/`restore` bit-exact replay & corruption guards
//! 7. Core DSP/synth/WAV/charts/clicks tests in default headless mode
//! 8. All 13 ported cooker/synthesis tests from `plugins/audio/cook/src/tests.rs` + `AuthorPlugin`
//! 9. `RenderPlugin` dormancy and zero-GPU-allocation verification

use crate::AudioPlugin;
use crate::acoustics::{evaluate_zones};
use crate::schema::{
    AcousticZoneConfig, AudioPluginConfig, BarrierComponent, EmitterComponent, ListenerComponent,
    PortalComponent, ZoneComponent,
};
use crate::score::{AudioCommand, beat_at, boundary, sample_at};
use crate::sim::AudioState;
use crate::dsp_library;
use glam::Vec3;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::physics::{Body as Rigid, BodyKind, Shape as Collider};
use world::plugin::services::{
    AtmosphereField, AtmosphereSample, WaterField, WaterSurfaceSample,
};
use world::plugin::{
    InitCtx, PluginId, PluginRegistry, PluginState, QueryCtx, SimPlugin, TickCtx,
    typescript_declarations,
};
use world::{Landform, Physics, Project, Stage, Terrain, Water};

fn close_f64(a: f64, b: f64, eps: f64) {
    assert!((a - b).abs() <= eps, "{a} vs {b}, tolerance {eps}");
}

fn close_f32(a: f32, b: f32, eps: f32) {
    assert!((a - b).abs() <= eps, "{a} vs {b}, tolerance {eps}");
}

fn make_entity(id: &str) -> world::Entity {
    world::Entity {
        id: id.into(),
        name: id.into(),
        parent: None,
        tags: Vec::new(),
        components: world::Components::default(),
    }
}

fn blank_project() -> Project {
    let mut p = world::fixtures::example();
    p.scene.entities.clear();
    p.game.plugin_configs.clear();
    p.game.terrain = Some(Terrain {
        form: Landform::Void,
        water: Water::Dry,
        ..Default::default()
    });
    p
}

fn make_hall_config() -> Value {
    json!({
        "revision": "gate-v1",
        "music": {
            "bpm": 120.0,
            "beatsPerBar": 4,
            "quantizeBeats": 1,
            "fadeBeats": 0.25,
            "offsetSamples": 117,
            "initial": "waiting",
            "stems": {
                "drone": {"voice": "hall_m_drone"},
                "bells": {"voice": "hall_m_bells"}
            },
            "sections": {
                "waiting": {"drone": 0.52},
                "crossing": {"drone": 0.22, "bells": 0.57},
                "end": {}
            }
        },
        "acoustics": {
            "speedMps": 343.0,
            "roomMs": 180.0,
            "motionMs": 20.0,
            "rays": 5,
            "everyTicks": 3,
            "mask": 1,
            "terrain": false,
            "rooms": {
                "street": {"size": 0.12, "send": 0.03},
                "nave": {"size": 0.94, "send": 0.62}
            },
            "portals": {
                "gate": {
                    "from": "street",
                    "to": "nave",
                    "at": [0.0, 1.0, 3.0],
                    "open": false,
                    "lossDb": 1.4
                }
            },
            "barriers": {
                "partition": {"lossDb": 26.0, "cutoffHz": 530.0}
            },
            "emitters": {
                "organ": {
                    "voice": "hall_s_organ",
                    "at": [4.0, 1.0, 0.0],
                    "room": "nave",
                    "gain": 0.32,
                    "radius": 0.25,
                    "range": 40.0,
                    "reference": 2.0
                }
            }
        }
    })
}

// ============================================================================
// 1. Embedded DSP Library, Schema Validation, Components & ER-85 Diagnostics
// ============================================================================

#[test]
fn embedded_dsp_library_validates_and_links_glass_example() {
    let lib = dsp_library();
    let nodes = lib["nodes"].as_object().unwrap();
    for name in ["reed", "glass", "air", "echo", "bloom", "tremolo"] {
        assert!(nodes.contains_key(name), "missing DSP node {name}");
    }

    let glass: Value = serde_json::from_str(include_str!("../examples/glass.json")).unwrap();
    let libs = BTreeMap::from([("audio".to_string(), lib)]);
    let linked = world::audio::link_libraries(&glass, &libs).unwrap();
    world::audio::validate(&linked).unwrap();

    // The same graph in play.audio, with nothing in pluginConfigs.
    crate::register_sim();
    let bank = world::audio::Bank::compile(&glass).unwrap();
    assert!(bank.is_continuous("chime"));
    assert_eq!(*world::audio::linked_config(&glass).unwrap(), linked);
    let mut proj = blank_project();
    assert!(!AudioPlugin.is_used(&proj));
    proj.game.play.get_or_insert_default().audio = glass;
    assert!(!AudioPlugin.is_active(&proj) && AudioPlugin.is_used(&proj));
    world::audio::validate_play(proj.game.play.as_ref().unwrap()).unwrap();
}

#[test]
fn schema_validation_and_er85_play_audio_size_diagnostics() {
    let mut proj = blank_project();
    proj.game.plugin_configs.insert("audio".into(), make_hall_config());
    assert!(AudioPlugin.validate_project(&proj).is_empty());

    // Inline graphs referencing embedded DSP library nodes validate cleanly.
    let mut cfg_with_dsp = make_hall_config();
    cfg_with_dsp["presets"] = json!({
        "warmReed": {"node": "reed", "controls": {"hz": 220.0, "cutoff": 1200.0}, "bus": "music"}
    });
    cfg_with_dsp["parameters"] = json!({
        "toneHz": {"min": 75, "max": 1200, "default": 220, "smoothMs": 20}
    });
    cfg_with_dsp["graphs"] = json!({
        "chime": {
            "bus": "effects",
            "continuous": true,
            "nodes": [
                {"id": "body", "type": "plugin", "plugin": "audio", "node": "glass",
                 "controls": {"hz": {"parameter": "toneHz"}}}
            ]
        }
    });
    proj.game.plugin_configs.insert("audio".into(), cfg_with_dsp);
    assert!(AudioPlugin.validate_project(&proj).is_empty());

    // Reject unknown preset node, pulse+doppler conflict, and invalid IR preset.
    for mut bad in [
        json!({"presets": {"x": {"node": "nonexistent"}}}),
        json!({"zones": [{"id": "z", "center": [0, 0, 0], "halfExtents": [2, 2, 2], "ir": "moon"}]}),
        json!({"music": {"bpm": 97.1234, "initial": "a", "stems": {"s": {}}, "sections": {"a": {"s": 1.0}}}}),
        json!({"acoustics": {
            "rooms": {"r": {"size": 0.5, "send": 0.2}},
            "emitters": {"e": {"at": [0,0,0], "room": "r", "pulse": true, "doppler": {}}}
        }}),
    ] {
        if bad.is_object() {
            let parsed = AudioPluginConfig::from_value(&bad);
            assert!(
                parsed.is_err() || parsed.unwrap().validate().is_err(),
                "expected failure for {bad}"
            );
        }
        bad = Value::Null;
        let _ = bad;
    }

    // ER-85: Default unconstrained budgets allow >32 KiB play.audio;
    // opt-in `profile: "web"` enforces the 32 KiB / 128 KiB ceiling.
    let mut big_proj = blank_project();
    big_proj.game.plugin_configs.insert("audio".into(), json!({}));
    if let Some(play) = big_proj.game.play.as_mut() {
        play.audio = json!({"music": {"preset": "x".repeat(33_000)}});
        assert!(
            AudioPlugin.validate_project(&big_proj).is_empty(),
            "default unconstrained project should not enforce 32 KiB play.audio cap"
        );
        big_proj.game.budgets = Some(serde_json::from_value(json!({"profile": "web"})).unwrap());
        let issues = AudioPlugin.validate_project(&big_proj);
        assert!(
            issues.iter().any(|i| i.rule == "audio.play_size" && i.message.contains("32 KiB")),
            "expected ER-85 play.audio size issue under web profile, got {issues:?}"
        );
    }
}

#[test]
fn lifted_caps_support_over_16_rooms_over_64_emitters_and_over_16_stems() {
    let mut stems = serde_json::Map::new();
    let mut sec_a = serde_json::Map::new();
    let mut sec_b = serde_json::Map::new();
    for i in 0..24 {
        let name = format!("stem_{i}");
        stems.insert(name.clone(), json!({"voice": format!("v_{i}")}));
        sec_a.insert(name.clone(), json!(0.5));
        sec_b.insert(name, json!(if i % 2 == 0 { 0.8 } else { 0.2 }));
    }
    let mut sections = serde_json::Map::new();
    sections.insert("intro".into(), Value::Object(sec_a));
    for i in 0..47 {
        sections.insert(format!("sec_{i}"), Value::Object(sec_b.clone()));
    }

    let mut rooms = serde_json::Map::new();
    for i in 0..28 {
        rooms.insert(
            format!("room_{i}"),
            json!({
                "size": 0.4,
                "send": 0.25,
                "center": [i as f32 * 20.0, 0.0, 0.0],
                "halfExtents": [8.0, 4.0, 8.0]
            }),
        );
    }
    // 14 disjoint room pairs with 3 parallel portals each = 42 portals (> old 32 cap)
    // while keeping <= 3 alternative routes between every room pair.
    let mut portals = serde_json::Map::new();
    for pair in 0..14 {
        let a = pair * 2;
        let b = a + 1;
        for k in 0..3 {
            portals.insert(
                format!("door_{pair}_{k}"),
                json!({
                    "from": format!("room_{a}"),
                    "to": format!("room_{b}"),
                    "at": [a as f32 * 20.0 + 10.0, 1.0 + k as f32, 0.0],
                    "open": true
                }),
            );
        }
    }
    let mut barriers = serde_json::Map::new();
    for i in 0..80 {
        barriers.insert(format!("wall_{i}"), json!({"lossDb": 18.0, "cutoffHz": 1200.0}));
    }
    let mut emitters = serde_json::Map::new();
    for i in 0..80 {
        let r = i % 28;
        emitters.insert(
            format!("em_{i}"),
            json!({
                "voice": format!("em_voice_{i}"),
                "at": [r as f32 * 20.0, 1.0, (i / 28) as f32 * 2.0],
                "room": format!("room_{r}"),
                "gain": 0.5
            }),
        );
    }
    let mut zones = Vec::new();
    for i in 0..40 {
        zones.push(json!({
            "id": format!("zone_{i}"),
            "center": [i as f32 * 15.0, 0.0, 0.0],
            "halfExtents": [5.0, 5.0, 5.0],
            "send": 0.3
        }));
    }
    let mut soundscapes = Vec::new();
    for i in 0..24 {
        soundscapes.push(json!({
            "id": format!("sc_{i}"),
            "cue": format!("amb_{i}"),
            "baseGain": 0.1
        }));
    }
    let mut presets = serde_json::Map::new();
    for i in 0..80 {
        presets.insert(
            format!("preset_{i}"),
            json!({"node": "glass", "controls": {"hz": 220.0 + i as f32 * 10.0}}),
        );
    }

    let mut proj = blank_project();
    proj.game.plugin_configs.insert(
        "audio".into(),
        json!({
            "mix": {"commandBudget": 4096},
            "music": {
                "bpm": 120.0,
                "initial": "intro",
                "stems": stems,
                "sections": sections
            },
            "acoustics": {
                "rooms": rooms,
                "portals": portals,
                "barriers": barriers,
                "emitters": emitters,
                "rays": 1,
                "terrain": false
            },
            "zones": zones,
            "soundscapes": soundscapes,
            "presets": presets
        }),
    );

    // Also attach >4 Listener entities and a pulse Emitter with >60s (90s) pulseFrames.
    for i in 0..8 {
        let mut l = make_entity(&format!("listener_{i}"));
        l.components
            .plugin_data
            .insert("audio.Listener".into(), json!({"active": i == 0}));
        proj.scene.entities.push(l);
    }
    let mut long_pulse = make_entity("long_pulse_emitter");
    long_pulse.components.plugin_data.insert(
        "audio.Emitter".into(),
        json!({
            "cue": "horn",
            "pulse": true,
            "pulseFrames": crate::RATE * 90,
            "room": "room_0"
        }),
    );
    proj.scene.entities.push(long_pulse);

    let issues = AudioPlugin.validate_project(&proj);
    assert!(issues.is_empty(), "unexpected validation issues: {issues:?}");

    let reg = PluginRegistry::new();
    let mut state = AudioPlugin
        .init(&InitCtx {
            project: &proj,
            config: &proj.game.plugin_configs["audio"],
            seed: 77,
        })
        .unwrap();
    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(Default::default()).unwrap();
    let mut poses = BTreeMap::new();
    let other = BTreeMap::new();

    for tick in 1..=2u32 {
        let mut ctx = TickCtx {
            tick,
            dt: 1.0 / 60.0,
            seed: 77,
            stage: &stage,
            physics: &mut physics,
            poses: &mut poses,
            other_states: &other,
            registry: &reg,
        };
        AudioPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
        AudioPlugin
            .script_command(
                state.as_mut(),
                "step",
                &json!({"listener": {"at": [0.0, 1.0, 0.0], "room": "room_0"}}),
                &mut ctx,
            )
            .unwrap();
        AudioPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
        if tick == 1 {
            let audio = state.as_any().downcast_ref::<AudioState>().unwrap();
            assert!(audio.last_commands.len() > 128);
        }
    }

    let audio = state.as_any().downcast_ref::<AudioState>().unwrap();
    assert_eq!(audio.rooms.len(), 28);
    assert_eq!(audio.portals.len(), 42);
    assert_eq!(audio.barriers.len(), 80);
    assert_eq!(audio.emitters.len(), 81);
    assert_eq!(audio.zones.len(), 40);
    assert_eq!(audio.score.as_ref().unwrap().active_voices, 24);
    assert!(audio.total_commands > 128);

    // Snapshot / restore round-trip must preserve the full large state bit-exactly.
    let snap = state.snapshot();
    let mut restored = AudioPlugin
        .init(&InitCtx {
            project: &proj,
            config: &json!({}),
            seed: 0,
        })
        .unwrap();
    restored.restore(&snap).unwrap();
    assert_eq!(restored.snapshot(), snap);
    assert_eq!(restored.digest(), state.digest());
}

#[test]
fn entity_components_plugin_data_and_legacy_extensions_fallback() {
    // Verify all 5 PluginComponent derive schemas.
    for (name, schema) in [
        (EmitterComponent::COMPONENT_NAME, EmitterComponent::component_schema()),
        (ZoneComponent::COMPONENT_NAME, ZoneComponent::component_schema()),
        (PortalComponent::COMPONENT_NAME, PortalComponent::component_schema()),
        (BarrierComponent::COMPONENT_NAME, BarrierComponent::component_schema()),
        (ListenerComponent::COMPONENT_NAME, ListenerComponent::component_schema()),
    ] {
        assert!(name.starts_with("audio."));
        assert_eq!(schema["type"], "object");
        assert!(schema["properties"].is_object());
    }

    let mut proj = blank_project();
    assert!(!AudioPlugin.is_active(&proj));

    // Add entities with native PluginData["audio.*"] components.
    let mut e1 = make_entity("hall_zone");
    e1.components.plugin_data.insert(
        "audio.Zone".into(),
        json!({"halfExtents": [10.0, 5.0, 10.0], "send": 0.5, "ir": "hall"}),
    );
    let mut e2 = make_entity("bell_ent");
    e2.components.plugin_data.insert(
        "audio.Emitter".into(),
        json!({"cue": "bell_voice", "gain": 0.8, "range": 50.0}),
    );
    let mut e3 = make_entity("wall_ent");
    e3.components.plugin_data.insert(
        "audio.Barrier".into(),
        json!({"lossDb": 24.0, "cutoffHz": 600.0}),
    );
    let mut e4 = make_entity("player_ear");
    e4.components.plugin_data.insert(
        "audio.Listener".into(),
        json!({"offset": [0.0, 1.7, 0.0]}),
    );
    proj.scene.entities = vec![e1, e2, e3, e4];

    // Entity audio components activate the plugin even without pluginConfigs["audio"]!
    assert!(AudioPlugin.is_active(&proj));
    assert!(AudioPlugin.validate_project(&proj).is_empty());

    let state = AudioState::from_project(&proj, AudioPluginConfig::default(), 42).unwrap();
    assert!(state.rooms.contains_key("hall_zone"));
    assert_eq!(state.zones.len(), 1);
    assert!(state.emitters.contains_key("bell_ent"));
    assert_eq!(state.emitters["bell_ent"].voice, "bell_voice");
    assert_eq!(state.emitters["bell_ent"].room, "hall_zone");
    assert!(state.barriers.contains_key("wall_ent"));
    assert_eq!(state.listener.entity.as_deref(), Some("player_ear"));
    assert_eq!(state.ir_presets, vec!["hall"]);

    // An emitter's room is the one around it where it stands, on high ground too.
    proj.game.terrain = Some(Terrain {
        form: Landform::Flat,
        elevation: 20.0,
        ..Default::default()
    });
    let rooms = json!({"acoustics": {"rooms": {
        "cellar": {"size": 0.5, "center": [0.0, 0.0, 0.0], "halfExtents": [10.0, 5.0, 10.0]},
        "tower": {"size": 0.5, "center": [0.0, 20.0, 0.0], "halfExtents": [10.0, 5.0, 10.0]}
    }}});
    proj.scene.entities.retain(|e| e.id != "hall_zone");
    let state = AudioState::from_project(&proj, serde_json::from_value(rooms).unwrap(), 42).unwrap();
    assert_eq!(state.emitters["bell_ent"].room, "tower");
    assert_eq!((state.listener.room.as_str(), state.listener.at[1]), ("tower", 21.7));
}

// ============================================================================
// 2. Dormancy, Registration Ordering & Psychoscript `.d.ts`
// ============================================================================

#[test]
fn dormancy_optional_dependencies_and_typescript_declarations() {
    let mut proj = blank_project();
    assert!(!AudioPlugin.is_active(&proj));

    proj.game.plugin_configs.insert("audio".into(), json!(false));
    assert!(!AudioPlugin.is_active(&proj));

    proj.game
        .plugin_configs
        .insert("audio".into(), json!({"enabled": false}));
    assert!(!AudioPlugin.is_active(&proj));

    proj.game.plugin_configs.insert("audio".into(), json!({}));
    assert!(AudioPlugin.is_active(&proj));

    assert_eq!(AudioPlugin.id(), "audio");
    assert!(AudioPlugin.dependencies().is_empty());
    assert_eq!(AudioPlugin.optional_dependencies(), &["atmosphere", "ocean"]);

    let mut reg = PluginRegistry::new();
    reg.register(AudioPlugin).unwrap();
    let dts = typescript_declarations(&reg);
    assert!(dts.contains("plugin(id: \"audio\")"));
    for method in [
        "step(",
        "setListener(",
        "setPortal(",
        "setSection(",
        "trigger(",
        "sampleAt(",
        "boundary(",
        "environment(",
        "dspLibrary(",
    ] {
        assert!(dts.contains(method), "missing method {method} in .d.ts");
    }
    for comp in [
        "AudioAudioEmitterData",
        "AudioAudioZoneData",
        "AudioAudioPortalData",
        "AudioAudioBarrierData",
        "AudioAudioListenerData",
    ] {
        assert!(dts.contains(comp), "missing component type {comp} in .d.ts");
    }
}

// ============================================================================
// 3. Adaptive Milli-BPM Score Clock & Quantized Transitions
// ============================================================================

#[test]
fn score_clock_and_quantized_transitions_match_arrangements_spec() {
    // Spec from arrangements.md: 120 BPM, offset 117 on tick 1 -> anchor = 917,
    // next beat boundary at 24,917. Request on tick 8 triggers on tick 31 offset 117.
    let milli_bpm = 120_000;
    assert_eq!(sample_at(milli_bpm, 0, 917).unwrap(), 917);
    assert_eq!(sample_at(milli_bpm, 1, 917).unwrap(), 24_917);
    assert_eq!(beat_at(milli_bpm, 24_916, 917), 0);
    assert_eq!(beat_at(milli_bpm, 24_917, 917), 1);
    assert_eq!(boundary(milli_bpm, 6400, 917, 1).unwrap(), (1, 24_917));

    // Also test non-trivial milli-BPM long-session precision (zero drift at 1,000,000 beats).
    let s = sample_at(123_456, 1_000_000, 0).unwrap();
    assert_eq!(beat_at(123_456, s, 0), 1_000_000);
    assert_eq!(beat_at(123_456, s - 1, 0), 999_999);

    let mut proj = blank_project();
    proj.game.plugin_configs.insert("audio".into(), make_hall_config());
    let reg = PluginRegistry::new();
    let mut state = AudioPlugin
        .init(&InitCtx {
            project: &proj,
            config: &proj.game.plugin_configs["audio"],
            seed: 7,
        })
        .unwrap();
    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(Default::default()).unwrap();
    let mut poses = BTreeMap::new();
    let other = BTreeMap::new();

    for tick in 1..=35u32 {
        let mut ctx = TickCtx {
            tick,
            dt: 1.0 / 60.0,
            seed: 7,
            stage: &stage,
            physics: &mut physics,
            poses: &mut poses,
            other_states: &other,
            registry: &reg,
        };
        AudioPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
        let mut step_args = json!({
            "listener": {"at": [-2.0, 1.0, 0.0], "room": "street"}
        });
        if tick == 8 {
            step_args["section"] = json!("crossing");
        }
        AudioPlugin
            .script_command(state.as_mut(), "step", &step_args, &mut ctx)
            .unwrap();
        AudioPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();

        let audio = state.as_any().downcast_ref::<AudioState>().unwrap();
        if tick == 1 {
            let sc = audio.score.as_ref().unwrap();
            assert_eq!(sc.anchor, 917);
            assert!(sc.playing);
            assert_eq!(sc.active_voices, 2);
        }
        if tick == 8 {
            let pend = audio.score.as_ref().unwrap().pending.as_ref().unwrap();
            assert_eq!(pend.section, "crossing");
            assert_eq!(pend.beat, 1);
            assert_eq!(pend.sample, 24_917);
        }
        if tick == 31 {
            // Tick 31 spans samples [24800, 25600) -> 24917 fires at offset 117!
            let sc = audio.score.as_ref().unwrap();
            assert_eq!(sc.current, "crossing");
            assert!(sc.pending.is_none());
            let last = sc.last.as_ref().unwrap();
            assert_eq!(last.sample, 24_917);
            assert_eq!(last.end, 30_917);
            assert!(audio.last_commands.iter().any(|c| matches!(
                c,
                AudioCommand::SoundParameter { id, offset_samples: 117, .. } if id == "hall_m_bells_amp"
            )));
        }
    }
}

// ============================================================================
// 4. Geometric Occlusion, Portal Routing, Doppler & ER-78 Restart Identity
// ============================================================================

#[test]
fn ray_fan_occlusion_portal_bypass_and_doppler_flyby() {
    let mut proj = blank_project();
    proj.game.plugin_configs.insert("audio".into(), make_hall_config());
    let reg = PluginRegistry::new();
    let mut state = AudioPlugin
        .init(&InitCtx {
            project: &proj,
            config: &proj.game.plugin_configs["audio"],
            seed: 1,
        })
        .unwrap();
    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(Default::default()).unwrap();
    // Place a solid wall at x=0 between street (-2,1,0) and organ in nave (4,1,0),
    // leaving portal at (0,1,3) clear!
    let mut wall = Rigid::default();
    wall.kind = BodyKind::Static;
    wall.shape = Collider::Box {
        half_extents: [0.2, 3.0, 2.0],
    };
    wall.layer = 1;
    wall.mask = u32::MAX;
    physics
        .insert("partition", &wall, [0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0])
        .unwrap();

    let mut poses = BTreeMap::new();
    let other = BTreeMap::new();

    // Tick 1: portal closed -> blocked by partition!
    {
        let mut ctx = TickCtx {
            tick: 1,
            dt: 1.0 / 60.0,
            seed: 1,
            stage: &stage,
            physics: &mut physics,
            poses: &mut poses,
            other_states: &other,
            registry: &reg,
        };
        AudioPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
        AudioPlugin
            .script_command(
                state.as_mut(),
                "step",
                &json!({
                    "listener": {"at": [-2.0, 1.0, 0.0], "room": "street"},
                    "portals": {"gate": false}
                }),
                &mut ctx,
            )
            .unwrap();
        AudioPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
    }

    let closed_amp;
    {
        let audio = state.as_any().downcast_ref::<AudioState>().unwrap();
        let facts = audio.emitters["organ"].facts.as_ref().unwrap();
        assert_eq!(facts.obstruction, 1.0);
        assert!(facts.hits.contains(&"partition".to_string()));
        assert!(facts.path.is_empty());
        assert_eq!(facts.controls["tone"], 530.0);
        closed_amp = facts.controls["amp"];
    }

    // Tick 2: open portal "gate" -> bypasses wall via gate at (0,1,3)!
    {
        let mut ctx = TickCtx {
            tick: 2,
            dt: 1.0 / 60.0,
            seed: 1,
            stage: &stage,
            physics: &mut physics,
            poses: &mut poses,
            other_states: &other,
            registry: &reg,
        };
        AudioPlugin.pre_physics(state.as_mut(), &mut ctx).unwrap();
        AudioPlugin
            .script_command(
                state.as_mut(),
                "step",
                &json!({
                    "listener": {"at": [-2.0, 1.0, 0.0], "room": "street"},
                    "portals": {"gate": true}
                }),
                &mut ctx,
            )
            .unwrap();
        AudioPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
    }

    {
        let audio = state.as_any().downcast_ref::<AudioState>().unwrap();
        let facts = audio.emitters["organ"].facts.as_ref().unwrap();
        assert_eq!(facts.path, vec!["gate".to_string()]);
        assert!(
            facts.controls["amp"] > closed_amp * 5.0,
            "open portal must be much louder than 26 dB wall"
        );
        assert!(facts.controls["tone"] > 10_000.0);
    }

    // Now test Doppler approach, departure, and teleport cut on a 69 m/s flyby!
    let mut flyby_proj = blank_project();
    flyby_proj.game.plugin_configs.insert(
        "audio".into(),
        json!({
            "acoustics": {
                "speedMps": 343.0,
                "everyTicks": 2,
                "rays": 1,
                "terrain": false,
                "rooms": {"terrace": {"size": 0.38, "send": 0.08}},
                "emitters": {
                    "motor": {
                        "room": "terrace",
                        "at": [-69.0, 1.0, 0.0],
                        "range": 200.0,
                        "reference": 10.0,
                        "doppler": {"maxRatio": 1.5, "smoothMs": 24.0}
                    }
                }
            }
        }),
    );
    let mut fstate = AudioPlugin
        .init(&InitCtx {
            project: &flyby_proj,
            config: &flyby_proj.game.plugin_configs["audio"],
            seed: 2,
        })
        .unwrap();
    let fstage = Stage::from_project(&flyby_proj);
    let mut fphys = Physics::new(Default::default()).unwrap();

    // Approach: moves +1.15 m/tick (= +69 m/s toward listener at origin)
    for (tick, x, cut) in [
        (1, -69.0f32, false),
        (2, -67.85, false),
        (3, 67.85, true), // teleport cut!
        (4, 69.0, false), // receding at +69 m/s away from origin!
    ] {
        let mut ctx = TickCtx {
            tick,
            dt: 1.0 / 60.0,
            seed: 2,
            stage: &fstage,
            physics: &mut fphys,
            poses: &mut poses,
            other_states: &other,
            registry: &reg,
        };
        AudioPlugin.pre_physics(fstate.as_mut(), &mut ctx).unwrap();
        AudioPlugin
            .script_command(
                fstate.as_mut(),
                "step",
                &json!({
                    "listener": {"at": [0.0, 1.0, 0.0], "room": "terrace"},
                    "sources": {"motor": {"at": [x, 1.0, 0.0], "cut": cut}}
                }),
                &mut ctx,
            )
            .unwrap();
        AudioPlugin.post_physics(fstate.as_mut(), &mut ctx).unwrap();

        let audio = fstate.as_any().downcast_ref::<AudioState>().unwrap();
        let d = audio.emitters["motor"].doppler.as_ref().unwrap();
        match tick {
            1 => assert_eq!(d.reason, "initial"),
            2 => {
                assert_eq!(d.reason, "direct");
                close_f64(d.ratio, 343.0 / (343.0 - 69.0), 1e-4);
            }
            3 => {
                assert_eq!(d.reason, "cut");
                assert_eq!(d.ratio, 1.0);
            }
            4 => {
                assert_eq!(d.reason, "direct");
                close_f64(d.ratio, 343.0 / (343.0 + 69.0), 1e-4);
            }
            _ => unreachable!(),
        }
    }

    // ER-78 sustained sound restart identity test:
    let mut ctx = TickCtx {
        tick: 5,
        dt: 1.0 / 60.0,
        seed: 2,
        stage: &fstage,
        physics: &mut fphys,
        poses: &mut poses,
        other_states: &other,
        registry: &reg,
    };
    let s1 = AudioPlugin
        .script_command(
            fstate.as_mut(),
            "trigger",
            &json!({"id": "chime", "instance": "voiceA", "offsetSamples": 10}),
            &mut ctx,
        )
        .unwrap();
    AudioPlugin
        .script_command(
            fstate.as_mut(),
            "stop",
            &json!({"id": "voiceA", "offsetSamples": 20}),
            &mut ctx,
        )
        .unwrap();
    let s2 = AudioPlugin
        .script_command(
            fstate.as_mut(),
            "trigger",
            &json!({"id": "chime", "instance": "voiceA", "offsetSamples": 30}),
            &mut ctx,
        )
        .unwrap();
    assert!(s2["startId"].as_u64().unwrap() > s1["startId"].as_u64().unwrap());
    let audio = fstate.as_any().downcast_ref::<AudioState>().unwrap();
    assert_eq!(audio.active_cues["voiceA"].restarts, 1);
    assert!(audio.active_cues["voiceA"].playing);
}

// ============================================================================
// 5. Spatial Acoustic Zones & AtmosphereField / WaterField Coupling
// ============================================================================

#[derive(Clone)]
struct MockAtmoState {
    wind: Vec3,
    rain: f32,
}
impl PluginState for MockAtmoState {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn clone_box(&self) -> Box<dyn PluginState> {
        Box::new(self.clone())
    }
    fn snapshot(&self) -> Vec<u8> {
        vec![]
    }
    fn restore(&mut self, _: &[u8]) -> world::Result<()> {
        Ok(())
    }
}
impl AtmosphereField for MockAtmoState {
    fn sample(&self, _point: Vec3, _seconds: f32) -> AtmosphereSample {
        AtmosphereSample {
            wind: self.wind,
            rain: self.rain,
            wetness: self.rain,
            ..Default::default()
        }
    }
}
struct MockAtmoPlugin;
impl SimPlugin for MockAtmoPlugin {
    fn id(&self) -> PluginId {
        "atmosphere"
    }
    fn init(&self, _: &InitCtx<'_>) -> world::Result<Box<dyn PluginState>> {
        Ok(Box::new(MockAtmoState {
            wind: Vec3::new(15.0, 0.0, 0.0),
            rain: 0.75,
        }))
    }
    fn atmosphere_field<'a>(
        &self,
        state: &'a dyn PluginState,
    ) -> Option<&'a dyn AtmosphereField> {
        state
            .as_any()
            .downcast_ref::<MockAtmoState>()
            .map(|s| s as &dyn AtmosphereField)
    }
}

#[derive(Clone)]
struct MockWaterState {
    height: f32,
    foam: f32,
}
impl PluginState for MockWaterState {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn clone_box(&self) -> Box<dyn PluginState> {
        Box::new(self.clone())
    }
    fn snapshot(&self) -> Vec<u8> {
        vec![]
    }
    fn restore(&mut self, _: &[u8]) -> world::Result<()> {
        Ok(())
    }
}
impl WaterField for MockWaterState {
    fn sample(&self, _point: Vec3, _seconds: f32) -> Option<WaterSurfaceSample> {
        Some(WaterSurfaceSample {
            height: self.height,
            normal: Vec3::Y,
            velocity: Vec3::new(2.0, 0.0, 0.0),
            foam: self.foam,
            wake: 0.0,
            edge: 100.0,
            density: 1.0,
            drag: 2.5,
            is_waterfall: false,
            kind: 1,
        })
    }
}
struct MockWaterPlugin;
impl SimPlugin for MockWaterPlugin {
    fn id(&self) -> PluginId {
        "ocean"
    }
    fn init(&self, _: &InitCtx<'_>) -> world::Result<Box<dyn PluginState>> {
        Ok(Box::new(MockWaterState {
            height: 2.0,
            foam: 0.6,
        }))
    }
    fn water_field<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn WaterField> {
        state
            .as_any()
            .downcast_ref::<MockWaterState>()
            .map(|s| s as &dyn WaterField)
    }
}

#[test]
fn zones_and_atmosphere_water_service_coupling() {
    // Equal-power L2 normalization across two overlapping zones.
    let zones = vec![
        AcousticZoneConfig {
            id: "a".into(),
            center: [0.0, 0.0, 0.0],
            half_extents: [4.0, 4.0, 4.0],
            fade: 2.0,
            send: 0.8,
            room: Some(0.5),
            damping: None,
            ir: None,
            lowpass_hz: None,
            soundscape: Some("storm".into()),
            priority: 1,
        },
        AcousticZoneConfig {
            id: "b".into(),
            center: [2.0, 0.0, 0.0],
            half_extents: [4.0, 4.0, 4.0],
            fade: 2.0,
            send: 0.8,
            room: Some(0.9),
            damping: None,
            ir: None,
            lowpass_hz: None,
            soundscape: None,
            priority: 0,
        },
    ];
    let eval = evaluate_zones(&zones, [1.0, 0.0, 0.0]);
    assert_eq!(eval.active_zone.as_deref(), Some("a"));
    close_f32(eval.sends["a"], 0.8 * std::f32::consts::FRAC_1_SQRT_2, 1e-4);
    close_f32(eval.sends["b"], 0.8 * std::f32::consts::FRAC_1_SQRT_2, 1e-4);

    // Register Atmosphere + Ocean + Audio and verify topological ordering & live coupling!
    let mut reg = PluginRegistry::new();
    reg.register(AudioPlugin).unwrap();
    reg.register(MockAtmoPlugin).unwrap();
    reg.register(MockWaterPlugin).unwrap();
    let order: Vec<&str> = reg.iter().map(|p| p.id()).collect();
    let pos_audio = order.iter().position(|&id| id == "audio").unwrap();
    let pos_atmo = order.iter().position(|&id| id == "atmosphere").unwrap();
    let pos_ocean = order.iter().position(|&id| id == "ocean").unwrap();
    assert!(pos_audio > pos_atmo && pos_audio > pos_ocean);

    let mut proj = blank_project();
    proj.game.plugin_configs.insert(
        "audio".into(),
        json!({
            "soundscapes": [
                {
                    "id": "weatherBed",
                    "cue": "storm_amb",
                    "windGain": 0.6,
                    "rainGain": 0.8,
                    "waterGain": 0.4
                },
                {
                    "id": "diveBed",
                    "cue": "underwater_amb",
                    "underwaterGain": 1.0
                }
            ]
        }),
    );

    let mut state = AudioPlugin
        .init(&InitCtx {
            project: &proj,
            config: &proj.game.plugin_configs["audio"],
            seed: 9,
        })
        .unwrap();
    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(Default::default()).unwrap();
    let mut poses = BTreeMap::new();
    let mut other: BTreeMap<PluginId, Box<dyn PluginState>> = BTreeMap::new();
    other.insert(
        "atmosphere",
        Box::new(MockAtmoState {
            wind: Vec3::new(15.0, 0.0, 0.0),
            rain: 0.75,
        }),
    );
    other.insert(
        "ocean",
        Box::new(MockWaterState {
            height: 2.0,
            foam: 0.6,
        }),
    );

    // Above water (y = 5.0 vs water height 2.0)
    {
        let mut ctx = TickCtx {
            tick: 1,
            dt: 1.0 / 60.0,
            seed: 9,
            stage: &stage,
            physics: &mut physics,
            poses: &mut poses,
            other_states: &other,
            registry: &reg,
        };
        AudioPlugin
            .script_command(
                state.as_mut(),
                "setListener",
                &json!({"at": [0.0, 5.0, 0.0]}),
                &mut ctx,
            )
            .unwrap();
        AudioPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
    }
    {
        let audio = state.as_any().downcast_ref::<AudioState>().unwrap();
        assert!(!audio.environment.submerged);
        close_f32(audio.environment.wind_speed, 15.0, 1e-4);
        close_f32(audio.environment.rain, 0.75, 1e-4);
        assert!(audio.environment.water_proximity > 0.8);
        assert!(audio.environment.soundscape_gains["weatherBed"] > 1.0);
        assert_eq!(audio.environment.soundscape_gains["diveBed"], 0.0);
        assert_eq!(audio.environment.underwater_cutoff_hz, 20_000.0);
    }

    // Submerged underwater (y = 0.5 vs water height 2.0)
    {
        let mut ctx = TickCtx {
            tick: 2,
            dt: 1.0 / 60.0,
            seed: 9,
            stage: &stage,
            physics: &mut physics,
            poses: &mut poses,
            other_states: &other,
            registry: &reg,
        };
        AudioPlugin
            .script_command(
                state.as_mut(),
                "setListener",
                &json!({"at": [0.0, 0.5, 0.0]}),
                &mut ctx,
            )
            .unwrap();
        AudioPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
    }
    {
        let audio = state.as_any().downcast_ref::<AudioState>().unwrap();
        assert!(audio.environment.submerged);
        close_f32(audio.environment.submersion_depth, 1.5, 1e-4);
        assert_eq!(audio.environment.underwater_cutoff_hz, 420.0);
        assert_eq!(audio.environment.soundscape_gains["diveBed"], 1.0);
    }
}

/// Zones, rooms, portals and emitters stay where they are when the origin of a streamed world
/// moves, and are heard as before.
#[test]
fn sounds_keep_their_place_when_the_frame_origin_moves() {
    let source = r#"function step(f) {
        const v = f.plugin("audio"), o = f.level.stream.origin, at = (x, y, z) => [x - o[0] * 64, y, z - o[2] * 64]
        if (f.tick === 2) {
            v.setListener("ear", { at: at(-2, 1, 0), room: "street" })
            v.setPortal("gate", { id: "gate", open: true })
        }
        if (f.tick % 4 === 0) v.trigger("bell" + f.tick, { id: "bell", cue: "bell", at: at(3, 1, 1) })
        if (f.tick === 48) v.setEmitter("organ", { id: "organ", at: at(5, 1, 0) })
        const { controls, facts } = v.emitter({ id: "organ" })
        return { state: { controls, facts, zone: v.zone({ point: at(1, 0, 0) }) } }
    }
    return { step }"#;
    let mut hall = make_hall_config();
    hall["zones"] = json!([
        {"id": "porch", "center": [0, 0, 0], "halfExtents": [4, 4, 4], "fade": 2, "send": 0.8, "room": 0.5},
        {"id": "aisle", "center": [2, 0, 0], "halfExtents": [4, 4, 4], "fade": 2, "send": 0.8, "room": 0.9}
    ]);
    hall["acoustics"]["emitters"]["organ"]["doppler"] = json!({});
    hall["acoustics"]["rooms"]["nave"]["center"] = json!([4, 1, 0]);
    hall["acoustics"]["rooms"]["nave"]["halfExtents"] = json!([3, 3, 3]);
    let mut proj = blank_project();
    proj.game.terrain.as_mut().unwrap().form = Landform::Flat;
    proj.game.plugin_configs.insert("audio".into(), hall);
    let mut wall = make_entity("partition");
    wall.components.transform.translation = [0.0, 1.0, 0.0];
    wall.components.body = Some(Rigid { kind: BodyKind::Static, shape: Collider::Box { half_extents: [0.2, 3.0, 2.0] }, layer: 1, mask: u32::MAX, ..Rigid::default() });
    proj.scene.entities.push(wall);
    let mut registry = PluginRegistry::new();
    registry.register(AudioPlugin).unwrap();
    world::fixtures::streamed(proj, source, registry, 180, |run| {
        let state = run.plugin_state("audio").unwrap().as_any().downcast_ref::<AudioState>().unwrap();
        let mut places: Vec<_> = state.zones.iter().map(|z| z.center).chain(state.portals.values().map(|p| p.at)).collect();
        places.extend(state.rooms.values().filter_map(|r| r.center).chain(state.active_cues.values().filter_map(|c| c.at)));
        for emitter in state.emitters.values() {
            places.push(emitter.at);
            places.extend(emitter.doppler.iter().flat_map(|d| [d.at, d.ear]));
        }
        // It is nowhere until the script places it.
        places.extend((run.state.tick > 2).then_some(state.listener.at));
        places
    });
}

// ============================================================================
// 6. Canonical `PEAU` Binary Snapshot / Restore Bit-Exact Replay & Carry
// ============================================================================

#[test]
fn snapshot_restore_peau_is_bit_exact_and_rejects_corruption() {
    let mut proj = blank_project();
    proj.game.plugin_configs.insert("audio".into(), make_hall_config());
    let reg = PluginRegistry::new();
    let stage = Stage::from_project(&proj);
    let mut physics = Physics::new(Default::default()).unwrap();
    let mut poses = BTreeMap::new();
    let other = BTreeMap::new();

    let mut state_a = AudioPlugin
        .init(&InitCtx {
            project: &proj,
            config: &proj.game.plugin_configs["audio"],
            seed: 123,
        })
        .unwrap();

    // Advance 10 ticks with section schedule & portal update.
    for tick in 1..=10u32 {
        let mut ctx = TickCtx {
            tick,
            dt: 1.0 / 60.0,
            seed: 123,
            stage: &stage,
            physics: &mut physics,
            poses: &mut poses,
            other_states: &other,
            registry: &reg,
        };
        AudioPlugin.pre_physics(state_a.as_mut(), &mut ctx).unwrap();
        let mut args = json!({
            "listener": {"at": [-2.0 + tick as f32 * 0.1, 1.0, -0.0], "room": "street"},
            "portals": {"gate": tick >= 5}
        });
        if tick == 8 {
            args["section"] = json!("crossing");
        }
        AudioPlugin
            .script_command(state_a.as_mut(), "step", &args, &mut ctx)
            .unwrap();
        AudioPlugin.post_physics(state_a.as_mut(), &mut ctx).unwrap();
    }

    let snap = state_a.snapshot();
    assert_eq!(&snap[..4], b"PEAU");
    assert_eq!(u32::from_le_bytes(snap[4..8].try_into().unwrap()), 1);

    // Verify -0.0 normalization produces identical bytes and digest.
    let mut neg_zero_state = state_a.clone_box();
    neg_zero_state
        .as_any_mut()
        .downcast_mut::<AudioState>()
        .unwrap()
        .listener
        .at[2] = -0.0;
    assert_eq!(neg_zero_state.snapshot(), snap);
    assert_eq!(neg_zero_state.digest(), state_a.digest());

    // Restore into a fresh AudioState and continue 25 more ticks on both -> bit-identical!
    let mut state_b = AudioPlugin
        .init(&InitCtx {
            project: &proj,
            config: &json!({}),
            seed: 0,
        })
        .unwrap();
    state_b.restore(&snap).unwrap();
    assert_eq!(state_b.snapshot(), snap);
    assert_eq!(state_b.digest(), state_a.digest());

    for tick in 11..=35u32 {
        for s in [&mut state_a, &mut state_b] {
            let mut ctx = TickCtx {
                tick,
                dt: 1.0 / 60.0,
                seed: 123,
                stage: &stage,
                physics: &mut physics,
                poses: &mut poses,
                other_states: &other,
                registry: &reg,
            };
            AudioPlugin.pre_physics(s.as_mut(), &mut ctx).unwrap();
            AudioPlugin
                .script_command(
                    s.as_mut(),
                    "step",
                    &json!({"listener": {"at": [2.0, 1.0, 0.0], "room": "nave"}}),
                    &mut ctx,
                )
                .unwrap();
            AudioPlugin.post_physics(s.as_mut(), &mut ctx).unwrap();
        }
    }
    assert_eq!(state_a.snapshot(), state_b.snapshot());
    assert_eq!(state_a.digest(), state_b.digest());

    // Corruption guards: bad magic, bad version, truncated, trailing byte.
    let mut bad_magic = snap.clone();
    bad_magic[0] = b'X';
    assert!(state_b.restore(&bad_magic).is_err());

    let mut bad_ver = snap.clone();
    bad_ver[4..8].copy_from_slice(&99u32.to_le_bytes());
    assert!(state_b.restore(&bad_ver).is_err());

    assert!(state_b.restore(&snap[..snap.len() - 5]).is_err());

    let mut trailing = snap.clone();
    trailing.push(0);
    assert!(state_b.restore(&trailing).is_err());

    // Test script_query methods cleanly.
    let q_ctx = QueryCtx {
        tick: 35,
        seed: 123,
        stage: &stage,
        physics: &physics,
        poses: &poses,
        states: &other,
        registry: &reg,
    };
    let status = AudioPlugin
        .script_query(state_a.as_ref(), "status", &json!({}), &q_ctx)
        .unwrap();
    assert_eq!(status["tick"], 35);
    assert_eq!(status["score"]["current"], "crossing");
    let em = AudioPlugin
        .script_query(state_a.as_ref(), "emitter", &json!({"id": "organ"}), &q_ctx)
        .unwrap();
    assert_eq!(em["id"], "organ");
    let lib = AudioPlugin
        .script_query(state_a.as_ref(), "dspLibrary", &json!({}), &q_ctx)
        .unwrap();
    assert!(lib["nodes"]["reed"].is_object());
    let probe = AudioPlugin
        .script_query(
            state_a.as_ref(),
            "probe",
            &json!({"point": [4.0, 1.0, 0.0], "room": "nave"}),
            &q_ctx,
        )
        .unwrap();
    assert!(probe["controls"]["amp"].as_f64().unwrap() > 0.0);

    // Test carry across level handoff.
    let mut next_state = AudioPlugin
        .init(&InitCtx {
            project: &proj,
            config: &proj.game.plugin_configs["audio"],
            seed: 123,
        })
        .unwrap();
    let carry = world::levels::Carry {
        extensions: std::collections::BTreeSet::from(["audio".to_string()]),
        entities: std::collections::BTreeSet::from(["organ".to_string()]),
        ..Default::default()
    };
    AudioPlugin
        .carry(state_a.as_ref(), next_state.as_mut(), &carry)
        .unwrap();
    let carried = next_state.as_any().downcast_ref::<AudioState>().unwrap();
    assert_eq!(carried.score.as_ref().unwrap().current, "crossing");
    assert!(carried.emitters["organ"].queue.is_empty());
}

// ============================================================================
// 7. Headless Core Synthesis / DSP / WAV / Charts / Clicks Smoke Test (Default)
// ============================================================================

#[test]
fn headless_synth_dsp_wav_analysis_and_charts_work_without_author_feature() {
    use crate::{analysis, charts, clicks, dsp, synth, wav};

    let voices: Vec<synth::Voice> = serde_json::from_value(json!([
        {"wave": "sine", "hz": 440.0, "gain": 0.4, "pan": -0.25},
        {"wave": "pink", "gain": 0.02, "fadeIn": 64, "fadeOut": 128}
    ]))
    .unwrap();
    synth::validate(4800, &voices).unwrap();
    let mut clip = synth::render(4800, 99, &voices);
    dsp::reverb(&mut clip.data, 0.4, 0.45, 5.0, 0.25);
    dsp::normalize(&mut clip.data, -3.0);
    let bake = wav::quantize(&mut clip);
    assert_eq!(bake.clipped, 0);
    let wav_bytes = wav::encode(&clip);
    let round = wav::Input::read(&wav_bytes, None).unwrap().decode().unwrap();
    assert_eq!(round.data, clip.data);

    let kernel = analysis::Kernel::new();
    let m = analysis::measure(&kernel, &round, bake, true);
    close_f64(m.report["spectrum"]["dominantHz"].as_f64().unwrap(), 440.0, 3.0);

    let wf_png = charts::draw(&[(&round, &m)], false);
    let sp_png = charts::draw(&[(&round, &m)], true);
    assert_eq!(&wf_png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&sp_png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(clicks::scan(&round.data)["total"], 0);
}

// ============================================================================
// 8. Ported Cooker & AuthorPlugin Tests (`feature = "author"`)
// ============================================================================

#[cfg(feature = "author")]
mod author_and_cooker_tests {
    use super::*;
    use crate::author::{
        apply_audio_edit, base64_decode, base64_encode, cook_handle, probe_authored,
        register_audio_commands,
    };
    use crate::cook::{Files, handler, hash};
    use crate::sound::{Clip, Loop, Marker, Marks};
    use crate::{RATE, clicks, wav};
    use engine::plugin::{AuthorPlugin, CommandRegistry, SchemaRegistry};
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
        json!({"revision": "test", "images": false, "steps": steps})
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
                {"id": "full", "op": "concat", "inputs": ["b", "a"]},
                {"id": "a", "op": "split", "input": "take", "at": 831, "right": "b"},
                {"id": "end", "op": "reverse", "input": "full"}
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
                {"id": "new", "op": "trim", "input": "take", "start": 640, "end": 681},
                {"id": "cut", "op": "splice", "input": "take", "start": 270, "end": 310, "insert": "new"}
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
        args["sources"] = json!({"take": {"range": {"start": 100, "end": 700}}});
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
                {"id": "fade", "op": "fade", "input": "take", "fadeIn": 5, "fadeOut": 8, "curve": "linear"},
                {"id": "double", "op": "crossfade", "left": "fade", "right": "fade", "frames": 8}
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
                {"id": "layered", "op": "layer", "frames": 128, "layers": [{"input": "take", "at": 3, "pan": -1.0}, {"input": "take", "at": 57, "pan": 1.0}]}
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
                {"id": "mark", "op": "markers", "input": "take", "markers": [{"frame": 4, "name": "faded"}, {"frame": 1030, "name": "land"}]},
                {"id": "wrap", "op": "loop", "input": "mark", "crossfade": 1024}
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
                zeroes.push(index as f64 - f64::from(a / (b - a)));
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
                json!([{"id": "p", "op": "pitch", "input": "take", "semitones": s}]),
            );
            let target = 440. * libm::exp2(s / 12.);
            assert_eq!(clip.len(), 24000);
            assert!(clip.data.iter().all(|v| v[0] == -v[1]));
            close(pitch_hz(&clip), target, 1.0);
        }
        for k in [0.25, 0.5, 0.85, 1.4, 2., 4.] {
            let clip = edit(
                &src,
                json!([{"id": "s", "op": "stretch", "input": "take", "factor": k}]),
            );
            assert_eq!(clip.len(), (24000. * k) as usize);
            assert!(clip.data.iter().all(|v| v[0] == -v[1]));
            close(pitch_hz(&clip), 440., 1.);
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
            let db = delta(json!({"id": "f", "input": "take", "op": "filter", "kind": kind, "hz": 1000}));
            match kind {
                "bandpass" => close(db, 0., 0.02),
                "notch" => assert!(db < -60.),
                _ => close(db, -3., 0.04),
            }
        }
        for (kind, hz) in [("peak", 1000), ("lowShelf", 8000), ("highShelf", 100)] {
            close(
                delta(json!({"id": "eq", "input": "take", "op": "eq", "kind": kind, "db": -6, "hz": hz})),
                -6.,
                0.02,
            );
        }
        let db = delta(json!({
            "id": "c", "input": "take", "op": "compress", "ratio": 4, "thresholdDb": -24,
            "attackMs": 0, "kneeDb": 0, "releaseMs": 600
        }));
        close(db, -13.74, 0.1);
        assert!(delta(json!({"id": "d", "input": "take", "op": "distort", "driveDb": 12})) > 5.);
        close(
            delta(json!({"id": "n", "input": "take", "op": "normalize", "targetDbfs": -8})),
            -2.32,
            0.02,
        );

        let impulse = encoded(Clip::new(vec![[0.5; 2]; 1], Marks::default()));
        let echo = edit(
            &impulse,
            json!([{"id": "d", "input": "take", "op": "delay", "delayMs": 2,
                "feedback": 0.5, "mix": 1, "pingPong": true, "tailFrames": 384}]),
        );
        assert_eq!(echo.data[96], [0.5, 0.]);
        assert_eq!(echo.data[192], [0., 0.25]);
        assert_eq!(echo.data[384], [0., 0.0625]);
        let wet = edit(
            &impulse,
            json!([{"id": "r", "input": "take", "op": "reverb", "decaySeconds": 0.35,
                "predelayMs": 10, "mix": 1, "tailFrames": 48000}]),
        );
        assert_eq!(wet.len(), 48001);
        assert_eq!(rms(&wet.data[..480 + 319]), 0.);
        assert!(rms(&wet.data[480 + 319..16000]) > 0.0003);
        assert!(rms(&wet.data[32000..]) < 0.0001);
    }

    #[test]
    fn packed_spectrum_never_cancels_side_only_content() {
        let input = encoded(tone(48000, 1000.));
        let files = Files::from([("tone".into(), input.as_slice())]);
        let (report, _) = handler("analyze", &json!({"images": false}), &files).unwrap();
        let a = &report["after"];
        close(a["spectrum"]["dominantHz"].as_f64().unwrap(), 1000., 0.25);
        close(a["stereoCorrelation"].as_f64().unwrap(), -1., 1e-9);
        close(a["loudness"]["lufs"].as_f64().unwrap(), -5.72, 0.1);
        assert_eq!(a["loudness"]["accepted"], 7);
        close(a["rmsDbfs"].as_f64().unwrap(), -8.69, 0.05);
        let silent = encoded(Clip::new(vec![[0.; 2]; 128], Marks::default()));
        let (quiet, _) = handler(
            "analyze",
            &json!({"images": false}),
            &Files::from([("pause".into(), silent.as_slice())]),
        )
        .unwrap();
        assert!(quiet["after"]["spectrum"]["dominantHz"].is_null());
        assert_eq!(quiet["after"]["loudness"]["status"], "shorterThanWindow");
        let (pegged, _) = handler(
            "edit",
            &test_args(json!([{"op": "gain", "input": "tone", "id": "hot", "db": 12}])),
            &files,
        )
        .unwrap();
        assert!(pegged["after"]["clippedSamples"].as_u64().unwrap() > 24000);
        assert_eq!(pegged["after"]["peak"], 1.0);
    }

    #[test]
    fn generated_sources_are_seeded_editable_and_replayable() {
        let mut settings = test_args(json!([{"op": "synth", "id": "chord", "frames": 8192, "seed": 19,
            "voices": [
                {"wave": "sine", "hz": {"keys": [[0, 220], [4096, 330]]}, "fadeOut": 512, "pan": -0.3},
                {"wave": "sawtooth", "hz": 625, "fadeIn": 500, "fadeOut": 300, "gain": 0.03},
                {"wave": "triangle", "hz": 850, "fm": {"hz": 20, "depth": 60}, "gain": 0.08},
                {"wave": "square", "hz": 700, "phase": 0.21, "gain": 0.04},
                {"wave": "brown", "gain": 0.025}, {"wave": "pink", "gain": 0.04},
                {"wave": "white", "gain": {"keys": [[0, 0.12], [2400, 0.0]]}}
            ]}]));
        let (report, products) = handler("edit", &settings, &Files::new()).unwrap();
        let docs = Files::from([("recipe".to_owned(), products[0].data.as_slice())]);
        assert_eq!(report["after"]["frames"], 8192);
        assert_eq!(report["after"]["clippedSamples"], 0);
        let (copy, replay) = handler("edit", &json!({}), &docs).unwrap();
        assert_eq!(copy, report);
        assert_eq!(replay[1].data, products[1].data);
        let branch = json!({"revision": "mirror", "append": [{"id": "backwards", "op": "reverse", "input": "chord"}]});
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
            json!([{"op": "reverse", "id": "v", "input": "missing"}]),
            json!([{"op": "reverse", "id": "a", "input": "b"}, {"op": "gain", "id": "b", "input": "a", "db": 0}]),
            json!([{"op": "trim", "id": "outside", "input": "take", "start": 1, "end": 1001}]),
            json!([{"op": "gain", "id": "b", "input": "take", "db": 0, "typo": 1}]),
            json!([{"op": "loop", "id": "v", "input": "take", "crossfade": 501}]),
            json!([{"op": "filter", "id": "v", "input": "take", "kind": "highpass", "hz": 25100}]),
            json!([{"op": "synth", "id": "v", "frames": 5000, "voices": [{"wave": "sine", "hz": {"keys": [[1, 220]]}}]}]),
            json!([{"op": "markers", "id": "v", "input": "take", "markers": [{"frame": 1000, "name": "past"}]}]),
            json!([{"op": "layer", "id": "v", "layers": [{"input": "take", "at": crate::MAX_FRAMES}]}]),
            json!([{"op": "synth", "id": "v", "frames": crate::MAX_FRAMES, "voices": vec![json!({"wave": "sine", "hz": 200}); 8]}]),
        ] {
            assert!(
                handler("edit", &test_args(steps.clone()), &files).is_err(),
                "{steps}"
            );
        }
        for meta in [
            json!({"sha256": "1".repeat(64)}),
            json!({"bits": 32}),
            json!({"range": {"start": 100, "end": 1050}}),
            json!({"layout": "mono"}),
        ] {
            let mut args = test_args(json!([]));
            args["sources"] = json!({"take": meta});
            assert!(handler("edit", &args, &files).is_err());
        }
        assert_eq!(hash(&raw), orig);
    }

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
            b.push(0);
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
                assert!(wav::Input::read(&wav[..n], None).is_err());
            }
        }
        let invalid = mono(32, true, 48000, &f32::NAN.to_le_bytes());
        assert!(wav::Input::read(&invalid, None).unwrap().decode().is_err());
    }

    #[test]
    fn arrangement_branches_retire_but_never_substitute_sample_pins() {
        let music = json!({"bpm": 120.0, "initial": "quiet", "sections": {"quiet": {"s": 0.7}},
            "stems": {"s": {"source": {"type": "sample", "file": "score", "beats": 1}}}});
        let source = json!({"version": 1, "name": "hall", "revision": "a", "music": music});
        let clip = encoded(tone(24000, 640.));
        let other = encoded(tone(24000, 1280.));
        let mut files = Files::from([("score".into(), clip.as_slice())]);
        let (r, p) = handler("arrange", &source, &files).unwrap();
        assert_eq!(r["budget"]["unitsPerSample"], 7);
        assert_eq!(r["samples"]["score"]["sha256"], hash(&clip));
        files.insert("recipe".into(), p[0].data.as_slice());
        assert_eq!(r, handler("arrange", &json!({}), &files).unwrap().0);
        files.insert("score".into(), other.as_slice());
        assert!(handler("arrange", &json!({}), &files).err().unwrap().contains("pin"));
        assert!(handler("arrange", &json!({"revision": "b"}), &files).err().unwrap().contains("pin"));
        files.remove("score");
        files.insert("variation".into(), other.as_slice());
        let mut branch = json!({"revision": "b", "music": music});
        branch["music"]["stems"]["s"]["source"]["file"] = json!("variation");
        let (new, _) = handler("arrange", &branch, &files).unwrap();
        assert_eq!(new["parentHash"], r["recipeSha256"]);
        assert_eq!(new["samples"]["variation"]["sha256"], hash(&other));
        assert!(new["samples"].get("score").is_none());
        assert_eq!(new["install"]["audio"]["graphs"]["hall_m_s"]["nodes"][0]["loop"], true);
    }

    #[test]
    fn doppler_links_one_ratio_per_sustained_voice_and_preserves_pins() {
        let mut doc: Value = serde_json::from_str(include_str!("../examples/hall.json")).unwrap();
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
            json!({"parameter": rate, "scale": 960.})
        );
        let emitter = &mut doc["acoustics"]["emitters"]["organ"];
        emitter["source"] = json!({"type": "sample", "file": "hum"});
        emitter["doppler"] = json!({"maxRatio": 1.25, "smoothMs": 12});
        let bytes = encoded(tone(4096, 330.));
        let mut files = Files::from([("hum".into(), bytes.as_slice())]);
        let (sample, products) = handler("arrange", &doc, &files).unwrap();
        let bank = &sample["install"]["audio"];
        assert_eq!(bank["graphs"][voice]["nodes"][0]["rate"], json!({"parameter": rate}));
        let param = &bank["parameters"][rate];
        assert_eq!(param["default"], 1.);
        assert_eq!(param["max"], 1.25);
        close(param["min"].as_f64().unwrap(), 0.8, 1e-6);
        assert_eq!(sample["samples"]["hum"]["sha256"], hash(&bytes));
        files.insert("recipe".into(), &products[0].data);
        assert_eq!(handler("arrange", &json!({}), &files).unwrap().0, sample);
        files.remove("recipe");
        doc["acoustics"]["emitters"]["organ"]["pulse"] = json!(true);
        assert!(handler("arrange", &doc, &files).err().unwrap().contains("sustained"));
    }

    #[test]
    fn doppler_scales_patch_frequencies_and_rejects_excessive_shifts() {
        let mut doc: Value = serde_json::from_str(include_str!("../examples/flyby.json")).unwrap();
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
        doc["acoustics"]["emitters"]["motor"]["source"] = json!({"type": "patch", "node": "glass"});
        let (glass, _) = handler("arrange", &doc, &Files::new()).unwrap();
        let synth = &glass["install"]["audio"]["graphs"]["flyby_s_motor"]["nodes"][0];
        for k in ["hz", "overtone", "depth"] {
            assert_eq!(synth["controls"][k]["parameter"], "flyby_s_motor_rate");
        }
        for (option, expected) in [
            (json!({"maxRatio": 1}), "maxRatio"),
            (json!({"maxRatio": 2.1}), "maxRatio"),
            (json!({"smoothMs": -1}), "smoothMs"),
            (json!({"smoothMs": 1001}), "smoothMs"),
            (json!({"speed": 500}), "unknown field"),
        ] {
            let mut bad = doc.clone();
            bad["acoustics"]["emitters"]["motor"]["doppler"] = option;
            assert!(handler("arrange", &bad, &Files::new()).err().unwrap().contains(expected));
        }
        for source in [
            json!({"type": "oscillator", "hz": 16000}),
            json!({"type": "patch", "node": "reed", "controls": {"hz": 16}}),
            json!({"type": "patch", "node": "glass", "controls": {"overtone": 14000}}),
            json!({"type": "patch", "node": "air", "controls": {"center": 17999}}),
        ] {
            doc["acoustics"]["emitters"]["motor"]["source"] = source;
            assert!(handler("arrange", &doc, &Files::new()).err().unwrap().contains("doppler takes"));
        }
    }

    #[test]
    fn arrangement_rejects_bad_routing_unsupported_sources_and_excessive_work() {
        let hall: Value = serde_json::from_str(include_str!("../examples/hall.json")).unwrap();
        let deny = |doc: Value, msg: &str| {
            let reason = handler("arrange", &doc, &Files::new()).err().unwrap();
            assert!(reason.contains(msg), "{reason} missing {msg}");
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
        let mut multi_path = hall.clone();
        for i in 1..4 {
            multi_path["acoustics"]["portals"][format!("gate{i}")] =
                hall["acoustics"]["portals"]["gate"].clone();
        }
        let (mp_report, _) = handler("arrange", &multi_path, &Files::new()).unwrap();
        let mp_routes = mp_report["install"]["audio"]["acoustics"]["routes"]["street"]["nave"]
            .as_array()
            .or_else(|| mp_report["acoustics"]["routes"]["street"]["nave"].as_array());
        if let Some(arr) = mp_routes {
            assert_eq!(arr.len(), 3);
        }
        let mut larger = hall.clone();
        for i in 0..14 {
            larger["music"]["stems"][format!("s{i}")] = hall["music"]["stems"]["drone"].clone();
        }
        for i in 0..15 {
            larger["acoustics"]["emitters"][format!("e{i}")] = hall["acoustics"]["emitters"]["organ"].clone();
        }
        assert!(handler("arrange", &larger, &Files::new()).is_ok());
        let files = Files::from_iter((0..=crate::cook::MAX_FILES).map(|i| (format!("clip{i}"), &[] as &[u8])));
        assert!(handler("arrange", &hall, &files).err().unwrap().contains("too many inputs"));
    }

    #[test]
    fn expanded_arrangement_supports_16_emitters_16_stems_32_portals_and_room_ir_presets() {
        let mut stems = serde_json::Map::new();
        for i in 0..16 {
            stems.insert(
                format!("stem{i}"),
                json!({"source": {"type": "oscillator", "hz": 110.0 + i as f32 * 25.0}, "pan": 0.0}),
            );
        }
        let mut sections = serde_json::Map::new();
        for i in 0..32 {
            sections.insert(format!("sec{i}"), json!({format!("stem{}", i % 16): 0.8}));
        }
        let mut rooms = serde_json::Map::new();
        for i in 0..16 {
            rooms.insert(format!("r{i}"), json!({"send": 0.45, "ir": "hall"}));
        }
        let mut portals = serde_json::Map::new();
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
                json!({"source": {"type": "oscillator", "hz": 220.0 + i as f32 * 20.0},
                       "at": [i as f64 * 2.0, 1.5, 0.0], "room": format!("r{i}")}),
            );
        }
        let doc = json!({
            "name": "grand",
            "revision": "v1",
            "music": {"bpm": 120, "initial": "sec0", "stems": stems, "sections": sections},
            "acoustics": {"rooms": rooms, "portals": portals, "emitters": emitters}
        });
        let (report, _) = handler("arrange", &doc, &Files::new()).unwrap();
        assert_eq!(report["budget"]["voices"], 32);
        assert!(report["budget"]["unitsPerSample"].as_u64().unwrap() <= 384);
        let graphs = &report["install"]["audio"]["graphs"];
        let nodes = graphs["grand_s_e0"]["nodes"].as_array().unwrap();
        assert!(nodes.iter().any(|n| n["type"] == "reverb" && n["ir"] == "hall"));
        let src = report["install"]["source"].as_str().unwrap();
        assert!(src.contains("\"hop0\",\"hop1\",\"hop2\",\"hop3\""));
        assert!(src.contains("\"irCount\":1"));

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

        let mut bad_ir = multi_ir.clone();
        bad_ir["acoustics"]["rooms"]["nave"]["ir"] = json!("moon");
        assert!(handler("arrange", &bad_ir, &Files::new()).err().unwrap().contains("room ir"));

        let mut more_emitters = doc.clone();
        more_emitters["acoustics"]["emitters"]["e16"] = doc["acoustics"]["emitters"]["e0"].clone();
        assert!(handler("arrange", &more_emitters, &Files::new()).is_ok());

        let mut more_stems = doc.clone();
        more_stems["music"]["stems"]["stem16"] = doc["music"]["stems"]["stem0"].clone();
        assert!(handler("arrange", &more_stems, &Files::new()).is_ok());

        let mut too_many_stems = doc.clone();
        for i in 16..=crate::schema::MAX_STEMS {
            too_many_stems["music"]["stems"][format!("stem{i}")] = doc["music"]["stems"]["stem0"].clone();
        }
        assert!(handler("arrange", &too_many_stems, &Files::new())
            .err()
            .unwrap()
            .contains(&format!("stems requires 1..{}", crate::schema::MAX_STEMS)));

        let mut too_many_portals = doc.clone();
        for i in 0..=crate::schema::MAX_PORTALS {
            too_many_portals["acoustics"]["portals"][format!("extra{i}")] =
                json!({"from": "r0", "to": "r1", "at": [0, 1, 0]});
        }
        assert!(handler("arrange", &too_many_portals, &Files::new())
            .err()
            .unwrap()
            .contains(&format!("portals requires 0..{}", crate::schema::MAX_PORTALS)));
    }

    #[test]
    fn lifted_cooker_caps_support_over_60s_clip_over_96_steps_and_large_arrangement() {
        // 1. >60s clip (90 seconds = 4,320,000 frames) validates cleanly without allocating PCM.
        let ninety_sec = RATE * 90;
        let (val_rep, _) = handler(
            "validate",
            &test_args(json!([
                {"id": "long_pad", "op": "synth", "frames": ninety_sec, "voices": [{"wave": "sine", "hz": 110.0}]}
            ])),
            &Files::new(),
        )
        .unwrap();
        assert_eq!(val_rep["plan"]["frames"]["long_pad"], ninety_sec);
        assert_eq!(val_rep["plan"]["clipFrameLimit"], crate::MAX_FRAMES);

        // 2. >96 steps (120 chained steps) validates cleanly.
        let mut steps = vec![json!({"id": "s0", "op": "synth", "frames": 512, "voices": [{"wave": "sine", "hz": 220.0}]})];
        for i in 1..120 {
            steps.push(json!({"id": format!("s{i}"), "op": "gain", "input": format!("s{}", i - 1), "db": 0.0}));
        }
        let (steps_rep, _) = handler("validate", &test_args(Value::Array(steps)), &Files::new()).unwrap();
        assert_eq!(steps_rep["plan"]["processed"].as_array().unwrap().len(), 120);

        // 3. Arrangement with >16 stems (24), >16 rooms (28), >32 portals (42), >64 emitters (80).
        let mut stems = serde_json::Map::new();
        for i in 0..24 {
            stems.insert(
                format!("stem{i}"),
                json!({"source": {"type": "oscillator", "hz": 110.0 + i as f32 * 10.0}}),
            );
        }
        let mut rooms = serde_json::Map::new();
        for i in 0..28 {
            rooms.insert(format!("r{i}"), json!({"send": 0.35, "ir": "hall"}));
        }
        let mut portals = serde_json::Map::new();
        for pair in 0..14 {
            let a = pair * 2;
            let b = a + 1;
            for k in 0..3 {
                portals.insert(
                    format!("p{pair}_{k}"),
                    json!({"from": format!("r{a}"), "to": format!("r{b}"), "at": [a as f64 * 4.0, 1.5 + k as f64, 0.0]}),
                );
            }
        }
        let mut emitters = serde_json::Map::new();
        for i in 0..80 {
            emitters.insert(
                format!("e{i}"),
                json!({
                    "source": {"type": "oscillator", "hz": 200.0 + i as f32 * 5.0},
                    "at": [i as f64, 1.5, 0.0],
                    "room": format!("r{}", i % 28)
                }),
            );
        }
        let big_arr = json!({
            "name": "orchestra",
            "revision": "v1",
            "music": {"bpm": 120, "initial": "main", "stems": stems, "sections": {"main": {"stem0": 0.8}}},
            "acoustics": {"rooms": rooms, "portals": portals, "emitters": emitters}
        });
        let (arr_rep, _) = handler("arrange", &big_arr, &Files::new()).unwrap();
        assert_eq!(arr_rep["budget"]["voices"], 104);

        // 4. describe reports lifted limits.
        let (desc, _) = handler("describe", &json!({}), &Files::new()).unwrap();
        assert_eq!(desc["limits"]["files"], crate::cook::MAX_FILES);
        assert_eq!(desc["limits"]["steps"], crate::recipe::MAX_STEPS);
        assert_eq!(desc["limits"]["clipFrames"], crate::MAX_FRAMES);
        assert_eq!(desc["limits"]["liveFrames"], crate::MAX_LIVE);
        assert_eq!(desc["limits"]["workUnits"], crate::MAX_WORK);
        assert_eq!(desc["limits"]["documentBytes"], crate::cook::MAX_DOCUMENT_BYTES);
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
            x[1] = -0.92;
        }
        let original = encoded(bad);
        let mut files = Files::from([("take".into(), original.as_slice())]);
        let spec: Value = serde_json::from_str(include_str!("../examples/clicks.json")).unwrap();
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
                    assert_eq!(a[ch], b[ch]);
                }
            }
        }
        files.insert("recipe".into(), &products[0].data);
        let (undo, back) = handler(
            "edit",
            &json!({"revision": "undo", "output": "take", "scanClicks": false}),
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
                test_args(json!([{"op": "repairClicks", "input": "take", "id": "out", "regions": regions}]));
            handler("validate", &args, &files).is_ok()
        };
        let row = |a: usize, b: usize, c: &str| json!({"channel": c, "start": a, "end": b});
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
            json!(vec![left.clone(); clicks::LIMIT + 1]),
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
            p[1] = 0.5;
        }
        x[3][0] = 1.;
        x[8190][0] = -1.;
        assert_eq!(clicks::scan(&x)["total"], 0);
        for i in 1..=90 {
            x[80 * i][0] = 0.1;
        }
        let hits = clicks::scan(&x);
        assert_eq!(hits["total"], 90);
        assert_eq!(hits["candidates"].as_array().unwrap().len(), 90);
        assert_eq!(hits["omitted"], 0);

        let over = clicks::LIMIT + 24;
        let mut big = vec![[0., 0.]; 80 * (over + 2)];
        for i in 1..=over {
            big[80 * i][0] = 0.1;
        }
        let big_hits = clicks::scan(&big);
        assert_eq!(big_hits["total"], over);
        assert_eq!(big_hits["candidates"].as_array().unwrap().len(), clicks::LIMIT);
        assert_eq!(big_hits["omitted"], 24);
    }

    #[test]
    fn click_interpolation_preserves_silence_and_tones_over_all_supported_widths() {
        for hz in [0., 440., 1900., 4200., 6800.] {
            let clean = decoded(&encoded(tone(512, hz)));
            for width in 1..=8 {
                let mut x = clean.clone();
                for sample in &mut x.data[185..185 + width] {
                    *sample = [0.77, -0.89];
                }
                let fixed = edit(
                    &encoded(x),
                    json!([{"id": "out", "op": "repairClicks", "input": "take",
                        "regions": [{"start": 185, "end": 185 + width, "channel": "both"}]}]),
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

    #[test]
    fn author_plugin_commands_schemas_patch_op_and_base64() {
        // Base64 roundtrip
        for sample in [b"" as &[u8], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar", &[0, 255, 128, 64, 1]] {
            let enc = base64_encode(sample);
            assert_eq!(base64_decode(&enc).unwrap(), sample);
        }

        // Register all 5 component schemas with zero built-in collision.
        let mut schemas = SchemaRegistry::new();
        AudioPlugin.register_schemas(&mut schemas).unwrap();
        assert_eq!(schemas.len(), 5);
        for name in [
            "audio.Emitter",
            "audio.Zone",
            "audio.Portal",
            "audio.Barrier",
            "audio.Listener",
        ] {
            assert!(schemas.get(name).is_some(), "missing schema {name}");
        }

        // Register all 8 audio.* commands with zero collision against engine built-ins!
        let mut cmds = CommandRegistry::new();
        register_audio_commands(&mut cmds).unwrap();
        assert_eq!(cmds.len(), 8);
        for name in [
            "audio.describe",
            "audio.validate",
            "audio.edit",
            "audio.analyze",
            "audio.arrange",
            "audio.configure",
            "audio.clear",
            "audio.probe",
        ] {
            assert!(cmds.get(name).is_some(), "missing command {name}");
        }

        // Verify describe returns all 22 operators, 7 waves, 6 examples, and 6 DSP nodes.
        let (about, _) = cook_handle("describe", &json!({}), &Files::new()).unwrap();
        assert_eq!(about["operators"].as_array().unwrap().len(), 22);
        assert_eq!(about["waves"].as_array().unwrap().len(), 7);
        assert_eq!(about["dsp"]["nodes"].as_object().unwrap().len(), 6);

        // Verify audio.configure / audio.probe / audio.clear + patch_op.
        let mut proj = blank_project();
        let cfg_val = json!({
            "value": {
                "mix": {"master": 0.9, "music": 0.8},
                "zones": [{"id": "cave", "center": [0, 0, 0], "halfExtents": [5, 5, 5], "send": 0.6, "ir": "cavern"}]
            }
        });
        AudioPlugin
            .patch_op("audio.configure", &cfg_val, &mut proj)
            .unwrap()
            .unwrap();
        assert!(proj.game.plugin_configs.contains_key("audio"));

        let probed = probe_authored(
            &proj,
            "rev1",
            &json!({"points": [[0.0, 0.0, 0.0], [50.0, 0.0, 0.0]]}),
        )
        .unwrap();
        assert_eq!(probed["configured"], true);
        assert_eq!(probed["zones"][0]["activeZone"], "cave");
        assert!(probed["zones"][1]["activeZone"].is_null());
        assert_eq!(probed["dspNodes"].as_array().unwrap().len(), 6);

        // Clear via patch_op & verify repeat clear errors.
        AudioPlugin
            .patch_op("audio.clear", &json!({}), &mut proj)
            .unwrap()
            .unwrap();
        assert!(!proj.game.plugin_configs.contains_key("audio"));
        assert!(apply_audio_edit(&mut proj, "audio.clear", &json!({})).is_err());

        // End-to-end sessionless CommandDef handler invocations via AuthorCtx:
        let service = engine::service::Service::local();
        let ctx = engine::plugin::AuthorCtx::new(&service, None);

        // 1. audio.describe
        let desc = (cmds.get("audio.describe").unwrap().handler)(&ctx, &json!({})).unwrap();
        assert_eq!(desc["version"], 1);
        assert!(desc["dsp"]["nodes"]["bloom"].is_object());

        // 2. audio.validate (chord example)
        let chord: Value = serde_json::from_str(include_str!("../examples/chord.json")).unwrap();
        let val = (cmds.get("audio.validate").unwrap().handler)(&ctx, &json!({"args": chord})).unwrap();
        assert_eq!(val["stage"], "preflight");
        assert_eq!(val["rendered"], false);

        // 3. audio.edit (synth + base64 WAV output)
        let edit_res = (cmds.get("audio.edit").unwrap().handler)(
            &ctx,
            &json!({
                "includeBase64": true,
                "args": {
                    "revision": "cmd-v1",
                    "images": false,
                    "steps": [{"id": "s", "op": "synth", "frames": 2400, "voices": [{"wave": "sine", "hz": 440.0}]}]
                }
            }),
        )
        .unwrap();
        let wav_b64 = edit_res["products"]["result"]["base64"].as_str().unwrap();
        let wav_bytes = base64_decode(wav_b64).unwrap();
        assert_eq!(&wav_bytes[..4], b"RIFF");

        // 4. audio.analyze (inline base64 WAV input)
        let ana_res = (cmds.get("audio.analyze").unwrap().handler)(
            &ctx,
            &json!({
                "args": {"images": false},
                "files": [{"id": "take", "base64": wav_b64}]
            }),
        )
        .unwrap();
        close(
            ana_res["report"]["after"]["spectrum"]["dominantHz"]
                .as_f64()
                .unwrap(),
            440.0,
            2.0,
        );

        // 5. audio.arrange (hall example)
        let hall: Value = serde_json::from_str(include_str!("../examples/hall.json")).unwrap();
        let arr_res = (cmds.get("audio.arrange").unwrap().handler)(&ctx, &json!({"args": hall})).unwrap();
        assert_eq!(arr_res["report"]["install"]["library"], "hall");
        assert!(arr_res["products"]["source"]["json"].is_object());
        // A project takes the graphs as they are, with the DSP nodes of this plugin.
        crate::register_sim();
        let ready = &arr_res["report"]["install"]["audio"];
        assert!(ready.to_string().contains(r#""type":"plugin""#));
        world::audio::validate(ready).unwrap();
    }
}

// ============================================================================
// 9. RenderPlugin Dormancy & Zero-GPU-Bytes Verification (`feature = "render"`)
// ============================================================================

#[cfg(feature = "render")]
#[test]
fn render_plugin_is_dormant_and_allocates_zero_gpu_resources() {
    use crate::render::AudioRenderInstance;
    use render::plugin::{RenderPlugin, RenderPluginInstance, RenderPluginRegistry};

    let mut proj = blank_project();
    proj.game.plugin_configs.insert("audio".into(), make_hall_config());

    assert_eq!(RenderPlugin::id(&AudioPlugin), "audio");
    assert!(RenderPlugin::stages(&AudioPlugin).is_empty());
    assert!(!RenderPlugin::is_active(&AudioPlugin, &proj));

    let mut reg = RenderPluginRegistry::new();
    reg.register(AudioPlugin).unwrap();
    assert!(reg.active_plugins(&proj).is_empty());

    let inst = AudioRenderInstance;
    assert_eq!(inst.id(), "audio");
    assert!(inst.stages().is_empty());
    assert_eq!(inst.report(), json!({"gpuBytes": 0, "passes": 0}));

    // Idempotent global registration.
    crate::register_render();
    crate::register_render();
}

#[test]
fn acoustics_four_plus_alternative_paths_retain_top_three_lowest_attenuation() {
    use crate::acoustics::compile_routes;
    use crate::schema::{PortalConfig, RoomConfig};

    let mut rooms = BTreeMap::new();
    for name in ["lobby", "atrium", "wing_a", "wing_b", "wing_c", "hall"] {
        rooms.insert(
            name.to_string(),
            RoomConfig {
                size: Some(0.5),
                send: 0.3,
                ..Default::default()
            },
        );
    }
    let mut portals = BTreeMap::new();
    // 1) Direct low-loss open portal (best)
    portals.insert(
        "p_direct_low".into(),
        PortalConfig {
            from: "lobby".into(),
            to: "hall".into(),
            at: [0.0, 1.5, 0.0],
            open: true,
            loss_db: 1.0,
            cutoff_hz: 16_000.0,
        },
    );
    // 2) Direct medium-loss open portal (2nd)
    portals.insert(
        "p_direct_mid".into(),
        PortalConfig {
            from: "lobby".into(),
            to: "hall".into(),
            at: [2.0, 1.5, 0.0],
            open: true,
            loss_db: 3.0,
            cutoff_hz: 12_000.0,
        },
    );
    // 3) 2-hop short atrium route (3rd: 1.0 + 1.0 + dist 2.0 + 1.0 = 5.0)
    portals.insert(
        "p_atrium_in".into(),
        PortalConfig {
            from: "lobby".into(),
            to: "atrium".into(),
            at: [0.0, 1.5, 2.0],
            open: true,
            loss_db: 1.0,
            cutoff_hz: 16_000.0,
        },
    );
    portals.insert(
        "p_atrium_out".into(),
        PortalConfig {
            from: "atrium".into(),
            to: "hall".into(),
            at: [0.0, 1.5, 4.0],
            open: true,
            loss_db: 1.0,
            cutoff_hz: 16_000.0,
        },
    );
    // 4) Direct high-loss portal (4th -> dropped, loss 14 dB)
    portals.insert(
        "p_direct_heavy".into(),
        PortalConfig {
            from: "lobby".into(),
            to: "hall".into(),
            at: [4.0, 1.5, 0.0],
            open: true,
            loss_db: 14.0,
            cutoff_hz: 4_000.0,
        },
    );
    // 5) Closed portal & longer multi-hop corridor loop (dropped)
    portals.insert(
        "p_closed".into(),
        PortalConfig {
            from: "lobby".into(),
            to: "hall".into(),
            at: [6.0, 1.5, 0.0],
            open: false,
            loss_db: 2.0,
            cutoff_hz: 8_000.0,
        },
    );
    portals.insert(
        "p_loop_1".into(),
        PortalConfig {
            from: "lobby".into(),
            to: "wing_a".into(),
            at: [10.0, 1.5, 0.0],
            open: true,
            loss_db: 2.0,
            cutoff_hz: 12_000.0,
        },
    );
    portals.insert(
        "p_loop_2".into(),
        PortalConfig {
            from: "wing_a".into(),
            to: "wing_b".into(),
            at: [20.0, 1.5, 0.0],
            open: true,
            loss_db: 2.0,
            cutoff_hz: 12_000.0,
        },
    );
    portals.insert(
        "p_loop_3".into(),
        PortalConfig {
            from: "wing_b".into(),
            to: "wing_c".into(),
            at: [30.0, 1.5, 0.0],
            open: true,
            loss_db: 2.0,
            cutoff_hz: 12_000.0,
        },
    );
    portals.insert(
        "p_loop_4".into(),
        PortalConfig {
            from: "wing_c".into(),
            to: "hall".into(),
            at: [40.0, 1.5, 0.0],
            open: true,
            loss_db: 2.0,
            cutoff_hz: 12_000.0,
        },
    );
    // Cycle portal between wing_b and atrium
    portals.insert(
        "p_cycle".into(),
        PortalConfig {
            from: "wing_b".into(),
            to: "atrium".into(),
            at: [20.0, 1.5, 4.0],
            open: true,
            loss_db: 2.0,
            cutoff_hz: 12_000.0,
        },
    );

    let routes = compile_routes(&rooms, &portals).unwrap();
    let best = &routes["lobby"]["hall"];
    assert_eq!(best.len(), 3);
    assert_eq!(best[0], vec!["p_direct_low".to_string()]);
    assert_eq!(best[1], vec!["p_direct_mid".to_string()]);
    assert_eq!(best[2], vec!["p_atrium_in".to_string(), "p_atrium_out".to_string()]);
}

#[test]
fn probe_emitter_skips_missing_portal_without_wasted_raycasts() {
    use crate::acoustics::{ListenerState, ProbeContext, compile_rooms, probe_emitter};
    use crate::schema::{AcousticsConfig, BarrierMaterial, PortalConfig, RoomConfig};

    let mut physics = Physics::new(Default::default()).unwrap();
    // Solid wall between listener at (0, 1, 0) and emitter at (6, 1, 0) so direct path is blocked.
    let mut wall = Rigid::default();
    wall.kind = BodyKind::Static;
    wall.shape = Collider::Box {
        half_extents: [0.5, 4.0, 4.0],
    };
    wall.layer = 1;
    wall.mask = u32::MAX;
    physics
        .insert("wall", &wall, [3.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0])
        .unwrap();
    let terrain = Terrain {
        form: Landform::Void,
        water: Water::Dry,
        ..Default::default()
    };

    let ac = AcousticsConfig {
        rays: 5,
        terrain: false,
        ..AcousticsConfig::default()
    };
    let mut rooms_cfg = BTreeMap::new();
    rooms_cfg.insert("street".to_string(), RoomConfig::default());
    rooms_cfg.insert("nave".to_string(), RoomConfig::default());
    let (compiled_rooms, ir_presets, _) = compile_rooms(&rooms_cfg);

    let mut barriers = BTreeMap::new();
    barriers.insert(
        "wall".to_string(),
        BarrierMaterial {
            loss_db: 40.0,
            cutoff_hz: 400.0,
        },
    );

    // One valid portal + one missing portal referenced by routes and marked open in portal_open.
    let mut portals = BTreeMap::new();
    portals.insert(
        "real_portal".to_string(),
        PortalConfig {
            from: "street".into(),
            to: "mid".into(),
            at: [0.0, 1.0, 6.0],
            open: true,
            loss_db: 1.0,
            cutoff_hz: 14_000.0,
        },
    );
    let mut portal_open = BTreeMap::new();
    portal_open.insert("real_portal".to_string(), true);
    portal_open.insert("ghost_portal".to_string(), true);

    let mut routes = BTreeMap::new();
    let mut to_map = BTreeMap::new();
    to_map.insert(
        "nave".to_string(),
        vec![
            vec!["ghost_portal".to_string()],
            vec!["real_portal".to_string(), "ghost_portal".to_string()],
        ],
    );
    routes.insert("street".to_string(), to_map);

    let ctx = ProbeContext {
        acoustics: &ac,
        barriers: &barriers,
        portals: &portals,
        portal_open: &portal_open,
        routes: &routes,
        rooms: &compiled_rooms,
        ir_count: ir_presets.len(),
        physics: &physics,
        terrain: &terrain,
    };
    let listener = ListenerState {
        at: [0.0, 1.0, 0.0],
        right: [1.0, 0.0, 0.0],
        room: "street".into(),
        ..ListenerState::default()
    };

    let facts = probe_emitter(&ctx, [6.0, 1.0, 0.0], "nave", None, 0.25, 40.0, 1.0, 1.0, &listener);
    assert!(facts.obstruction > 0.0, "direct ray fan must be blocked by wall");
    assert_eq!(
        facts.queries, ac.rays,
        "missing portal routes must not fire any portal raycasts"
    );
    assert!(facts.path.is_empty());
}
