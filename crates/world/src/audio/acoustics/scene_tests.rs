//! A headless two-room scene. Colliders form the dividing wall, the probe
//! measures each voice against them and the mix is measured in decibels.
//!
//! ```text
//!          z = -4 ┌───────────────┬─┬───────────────┐
//!                 │ hall          │█│         vault │   █ wall, 1 m thick
//!   listener  L → │               │█│      B        │   L at (1, 1.5, -3) faces +X, +Z on its right
//!          z = -1 │               └─┘               │   B at (10, 1.5, -3), dead ahead behind the wall
//!                 │                 door            │   V at (8, 1.5, 3), in view through the doorway
//!          z =  1 │               ┌─┐               │
//!                 │               │█│   V           │
//!          z =  4 └───────────────┴─┴───────────────┘
//!               x = -4.5          4 5             13.5
//! ```
use super::tests::{band, channel, rms};
use super::*;
use crate::{Body, BodyKind, Landform, Physics, Shape, Terrain};

fn world(door: bool) -> Physics {
    let mut w = Physics::default();
    let mut put = |id: &str, at: [f32; 3], half: [f32; 3]| {
        let body = Body { kind: BodyKind::Static, shape: Shape::Box { half_extents: half }, ..Default::default() };
        w.insert(id, &body, at, [0., 0., 0., 1.]).unwrap()
    };
    put("wall-north", [4.5, 1.5, -2.5], [0.5, 1.5, 1.5]);
    put("wall-south", [4.5, 1.5, 2.5], [0.5, 1.5, 1.5]);
    if door {
        put("door", [4.5, 1.5, 0.], [0.05, 1.5, 1.]);
    }
    w
}
fn config(portal: bool, vault_send: f32) -> Value {
    let mut spatial = json!({
        "distance":{"model":"inverse","min":1,"max":60,"rolloff":1},
        "occlusion":{"materials":{"masonry":{"transmission":0.08,"lowpass":700},"oak":{"transmission":0.3,"lowpass":1800}},
            "surfaces":{"wall-north":"masonry","wall-south":"masonry","door":"oak"}}
    });
    if portal {
        spatial["portals"] = json!([{"id":"doorway","zones":["hall","vault"],"center":[4.5,1.5,0],"halfExtents":[0.5,1.5,1]}]);
    }
    json!({
        "graphs":{
            "hiss":{"duration":1,"gain":0.5,"fade":0,"nodes":[{"id":"n","type":"noise","seed":3}]},
            "clap":{"duration":0.06,"gain":0.9,"nodes":[{"id":"n","type":"noise","seed":8}]},
            "tone":{"duration":1,"gain":0.5,"fade":0,"nodes":[{"id":"n","type":"oscillator","hz":440}]}
        },
        "graphMix":{"spatial":spatial,"zones":[
            {"id":"hall","center":[0,1.5,0],"halfExtents":[4.5,1.5,4],"fade":0.5,"send":0.15,"room":0.2,"damping":0.7},
            {"id":"vault","center":[9,1.5,0],"halfExtents":[4.5,1.5,4],"fade":0.5,"send":vault_send,"room":0.95,"damping":0.15}
        ]}
    })
}
const EAR: [f32; 3] = [1., 1.5, -3.];
fn listen(bank: &mut Bank, physics: &Physics, mut request: Request) -> (Mix, Value) {
    let terrain = Terrain { form: Landform::Void, ..Default::default() };
    let mut probe = Probe::new(bank, &request).unwrap().unwrap();
    let keys = request.listeners.clone();
    for tick in 0..request.samples.div_ceil(TICK) {
        // The camera of this tick, as a replay would read it.
        let eye = match keys.as_slice() {
            [a, b] => {
                let t = (tick as f32 * TICK as f32 / b.sample.unwrap() as f32).min(1.);
                std::array::from_fn(|i| a.eye[i] + (b.eye[i] - a.eye[i]) * t)
            }
            _ => EAR,
        };
        probe.tick(u64::from(tick) * u64::from(TICK), eye, physics, &terrain).unwrap();
    }
    let stats = probe.finish(&mut request);
    (render(bank, &request).unwrap(), stats)
}
fn steady(at: [f32; 3]) -> Request {
    serde_json::from_value(json!({
        "samples":72000,
        "listeners":[{"sample":0,"eye":EAR,"target":[2,1.5,-3]}],
        "events":[{"id":"s","cue":"hiss","at":at,"window":{"sourceSample":0,"rate":1,"loop":true,"untilSample":72000}}]
    }))
    .unwrap()
}
struct Reading {
    level: f64,
    low: f64,
    high: f64,
    right: f64,
}
fn measure(mix: &Mix, from: usize, to: usize) -> Reading {
    let (l, r) = (channel(&mix.frames[from..to], false), channel(&mix.frames[from..to], true));
    let both: Vec<f32> = l.iter().zip(&r).map(|(a, b)| (a + b) * 0.5).collect();
    Reading {
        level: 10. * ((10f64.powf(rms(&l) / 10.) + 10f64.powf(rms(&r) / 10.)) / 2.).log10(),
        low: band(&both, 150., 400.),
        high: band(&both, 4000., 8000.),
        right: rms(&r) - rms(&l),
    }
}

#[test]
fn occlusion_and_zone_propagation_in_a_two_room_scene() {
    let (open, shut) = (world(false), world(true));
    // The vault's reverb is off for the first table so that it shows the
    // direct and bent paths alone.
    let mut bank = Bank::compile(&config(true, 0.)).unwrap();
    let mut sealed = Bank::compile(&config(false, 0.)).unwrap();
    let mut live = Bank::compile(&config(true, 0.6)).unwrap();
    let (through, behind) = ([8., 1.5, 3.], [10., 1.5, -3.]);
    let hall = [3., 1.5, -3.];

    let rows = [
        ("same room", listen(&mut bank, &open, steady(hall))),
        ("next room, in view through the doorway", listen(&mut bank, &open, steady(through))),
        ("next room, behind the wall", listen(&mut bank, &open, steady(behind))),
        ("behind the wall, no portal declared", listen(&mut sealed, &open, steady(behind))),
        ("in view, oak door closed", listen(&mut bank, &shut, steady(through))),
        ("behind the wall, oak door closed", listen(&mut bank, &shut, steady(behind))),
        ("behind the wall, vault reverb on", listen(&mut live, &open, steady(behind))),
    ];
    println!("{:<38} {:>8} {:>10} {:>10} {:>8} {:>7} {:>7}", "case", "level", "150-400", "4k-8k", "R-L", "direct", "bent");
    let mut m = vec![];
    for (name, (mix, _)) in &rows {
        let r = measure(mix, 24000, 72000);
        let placed = mix.report.voices[0].spatial.clone().unwrap();
        println!(
            "{name:<38} {:>7.1}  {:>9.1}  {:>9.1}  {:>7.1}  {:>6.2}  {:>6.3}",
            r.level, r.low, r.high, r.right, placed.transmission, placed.routed
        );
        m.push((r, placed));
    }
    let [near, door, wall, sealed_wall, closed, closed_wall, wet_wall] = &m[..] else { unreachable!() };

    // Line of sight through the doorway is clear. The level follows distance.
    assert_eq!(door.1.transmission, 1.);
    assert_eq!(door.1.routed, 0.);
    assert!(near.0.level - door.0.level > 6., "{:.1}", near.0.level - door.0.level);
    // Behind the wall the direct path keeps 8 % through masonry. What is
    // heard comes round through the doorway: quieter, duller and from the
    // side the door is on, although the source is dead ahead.
    assert!((wall.1.transmission - 0.08).abs() < 1e-3, "{}", wall.1.transmission);
    assert!(wall.1.routed > 0.01);
    let (drop, dulled) = (door.0.level - wall.0.level, (door.0.high - wall.0.high) - (door.0.low - wall.0.low));
    assert!(drop > 4. && drop < 20., "{drop:.1}");
    assert!(dulled > 3., "{dulled:.1}");
    assert!(wall.0.right > 3., "{:.1}", wall.0.right);
    // Without a declared portal only the wall's transmission remains, with
    // no cue to the doorway.
    assert_eq!(sealed_wall.1.routed, 0.);
    assert!(wall.0.level - sealed_wall.0.level > 10., "{:.1}", wall.0.level - sealed_wall.0.level);
    assert!(sealed_wall.0.right.abs() < 1.5, "{:.1}", sealed_wall.0.right);
    // A closed oak door passes 30 %: about 10 dB down and duller.
    assert!((closed.1.transmission - 0.3).abs() < 1e-3);
    let through_door = door.0.low - closed.0.low;
    assert!(through_door > 5. && through_door < 12., "{through_door:.1}");
    assert!((door.0.high - closed.0.high) > through_door + 8.);
    // The same door stands in the bent path of the hidden source.
    assert!(closed_wall.0.level < wall.0.level - 2.);
    // With the vault's reverb on, the hidden source is louder again: its
    // room radiates from the doorway.
    assert!(wet_wall.0.level > wall.0.level + 1. && wet_wall.0.right > 3.);

    // The vault's own long, bright reverb follows a clap through the doorway
    // into the hall. With the vault's send at zero the tail is gone.
    let clap = |bank: &mut Bank| {
        let r: Request = serde_json::from_value(json!({
            "samples":72000,
            "listeners":[{"sample":0,"eye":EAR,"target":[2,1.5,-3]}],
            "events":[{"id":"c","cue":"clap","at":behind}]
        }))
        .unwrap();
        listen(bank, &open, r).0
    };
    let wet = clap(&mut live);
    let dry = clap(&mut bank);
    let (tail, bare) = (measure(&wet, 14400, 48000), measure(&dry, 14400, 48000));
    let struck = measure(&wet, 0, 4800);
    println!("clap behind the wall: strike {:.1} dB, tail 0.3-1.0 s {:.1} dB (R-L {:.1}), vault send 0: {:.1} dB", struck.level, tail.level, tail.right, bare.level);
    assert!(tail.level > -75. && tail.level > bare.level + 30., "{:.1} vs {:.1}", tail.level, bare.level);
    assert!(tail.right > 2., "{:.1}", tail.right);
    // The same clap in the hall excites the hall's short, damped room instead.
    let local: Request = serde_json::from_value(json!({
        "samples":72000,"listeners":[{"sample":0,"eye":EAR,"target":[2,1.5,-3]}],
        "events":[{"id":"c","cue":"clap","at":hall}]
    }))
    .unwrap();
    let here = listen(&mut live, &open, local).0;
    let (early, late) = (measure(&here, 4800, 14400).level, measure(&here, 24000, 48000).level);
    let (far_early, far_late) = (measure(&wet, 4800, 14400).level, measure(&wet, 24000, 48000).level);
    println!("decay from 0.1-0.3 s to 0.5-1.0 s: hall {:.1} dB, vault {:.1} dB", early - late, far_early - far_late);
    assert!(early - late > far_early - far_late + 6.);
}

#[test]
fn walking_past_the_doorway_changes_smoothly_under_a_ray_budget() {
    let physics = world(false);
    let mut bank = Bank::compile(&config(true, 0.3)).unwrap();
    // The listener walks the length of the hall while a tone plays beyond
    // the doorway. The line of sight opens and closes on the door jambs.
    let request: Request = serde_json::from_value(json!({
        "samples":144000,
        "listeners":[{"sample":0,"eye":[1,1.5,-3.5],"target":[2,1.5,-3.5]},{"sample":144000,"eye":[1,1.5,3.5],"target":[2,1.5,3.5]}],
        "events":[{"id":"t","cue":"tone","at":[8,1.5,0],"spatial":{"doppler":0,"panning":"pan"},
            "window":{"sourceSample":0,"rate":1,"loop":true,"untilSample":144000}}]
    }))
    .unwrap();
    let (mix, stats) = listen(&mut bank, &physics, request);
    let placed = mix.report.voices[0].spatial.clone().unwrap();
    assert!(placed.transmission < 0.1 && placed.routed > 0.01, "{placed:?}");
    let mono: Vec<f32> = mix.frames.iter().map(|f| (f.x + f.y) * 0.5).collect();
    let envelope: Vec<f32> = mono[960..].chunks(480).map(|c| c.iter().fold(0f32, |m, v| m.max(v.abs()))).collect();
    let (peak, floor) = (envelope.iter().fold(0f32, |m, v| m.max(*v)), envelope.iter().fold(1f32, |m, v| m.min(*v)));
    let step = envelope.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max);
    println!("walk past the doorway: peak {peak:.4}, floor {floor:.4}, largest 10 ms envelope step {:.1} % of peak, {stats}", 100. * step / peak);
    // Hidden, the tone is carried by the bent path: quieter, never gone.
    assert!(peak > 1.2 * floor && floor > 0.3 * peak, "{peak} {floor}");
    assert!(step < 0.12 * peak, "{step} of {peak}");
    // No sample-to-sample jump beyond the slope of the loudest clear tone.
    let slope = mono.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max);
    assert!(slope < peak * 0.0576 * 1.05, "{slope} at peak {peak}");

    // Thirty-two voices behind the wall share 40 rays a tick at five each.
    let mut crowd = config(true, 0.3);
    crowd["graphMix"]["spatial"]["occlusion"]["budget"] = json!(40);
    let mut bank = Bank::compile(&crowd).unwrap();
    let events: Vec<Value> = (0..32)
        .map(|i| json!({"id":format!("v{i}"),"cue":"hiss","gain":0.1,"tick":i % 3,"at":[6.5 + (i % 8) as f32 * 0.8, 1.5, -3.5 + (i / 8) as f32 * 2.]}))
        .collect();
    let request: Request = serde_json::from_value(json!({"samples":48000,"listeners":[{"sample":0,"eye":EAR,"target":[2,1.5,-3]}],"events":events})).unwrap();
    let started = std::time::Instant::now();
    let (mix, stats) = listen(&mut bank, &physics, request.clone());
    println!("32 voices: {stats}, probe and mix {:?}", started.elapsed());
    assert_eq!(mix.report.max_active, 32);
    assert!(stats["peakRaysPerTick"].as_u64().unwrap() <= 40 && stats["deferred"].as_u64().unwrap() > 0);
    // The row dead ahead sits behind masonry. Some of the far rows are in view.
    let passed = |v: &Voice| v.spatial.as_ref().unwrap().transmission;
    assert!(mix.report.voices.iter().filter(|v| v.at.unwrap()[2] == -3.5).all(|v| (passed(v) - 0.08).abs() < 1e-3));
    assert!(mix.report.voices.iter().any(|v| passed(v) == 1.));
    // Every voice is measured soon after it starts, then again within eight ticks.
    let mut probe = Probe::new(&bank, &request).unwrap().unwrap();
    let terrain = Terrain { form: Landform::Void, ..Default::default() };
    let started = std::time::Instant::now();
    for tick in 0..60u32 {
        probe.tick(u64::from(tick) * u64::from(TICK), EAR, &physics, &terrain).unwrap()
    }
    let probing = started.elapsed();
    let mut measured = request.clone();
    probe.finish(&mut measured);
    let started = std::time::Instant::now();
    let again = render(&mut bank, &measured).unwrap();
    println!("32 voices for one second: probing 60 ticks {probing:?}, mixing {:?}", started.elapsed());
    for i in 0..32 {
        let id = format!("v{i}");
        let at: Vec<u32> = measured.acoustics.iter().filter(|r| r.voice == id).map(|r| (r.sample.unwrap() / u64::from(TICK)) as u32).collect();
        assert!(at[0] <= 7 && at.windows(2).all(|w| w[1] - w[0] <= 8) && at.len() >= 7, "{id}: {at:?}");
    }
    // The mix of the same request and measurements is the same samples.
    assert_eq!(again.report.digest, mix.report.digest);
}
