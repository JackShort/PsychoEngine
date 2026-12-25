use super::head::{Binaural, Shadow, ears};
use super::*;
use crate::{Body, BodyKind, Landform, Physics, Shape, Terrain};
use std::f32::consts::{FRAC_PI_2, PI};

const A: f32 = 0.0875;
const C: f32 = 343.;

/// Power of one frequency in a mono signal, by the Goertzel recurrence.
pub(in crate::audio) fn power(x: &[f32], hz: f32) -> f64 {
    let w = 2. * std::f64::consts::PI * f64::from(hz) / f64::from(RATE);
    let k = 2. * w.cos();
    let (mut a, mut b) = (0., 0.);
    for &v in x {
        (a, b) = (f64::from(v) + k * a - b, a);
    }
    (a * a + b * b - k * a * b) / (x.len() as f64 * x.len() as f64)
}
/// Mean power of a band, in decibels.
pub(in crate::audio) fn band(x: &[f32], from: f32, to: f32) -> f64 {
    let steps = 24;
    let sum: f64 = (0..steps)
        .map(|i| power(x, from + (to - from) * (i as f32 + 0.5) / steps as f32))
        .sum();
    10. * (sum / f64::from(steps)).max(1e-30).log10()
}
pub(in crate::audio) fn rms(x: &[f32]) -> f64 {
    10. * (x.iter().map(|v| f64::from(*v) * f64::from(*v)).sum::<f64>() / x.len() as f64)
        .max(1e-30)
        .log10()
}
pub(in crate::audio) fn channel(frames: &[Vec2], right: bool) -> Vec<f32> {
    frames.iter().map(|f| if right { f.y } else { f.x }).collect()
}
fn hiss(n: usize) -> Vec<f32> {
    let mut state = 0x2545_f491u32;
    (0..n)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 8) as f32 * (1. / 8388608.) - 1.
        })
        .collect()
}
/// Direction at an azimuth to the right and an elevation, in degrees.
fn toward(azimuth: f32, elevation: f32) -> (f32, f32, f32) {
    let (az, el) = (Vec2::from_angle(azimuth.to_radians()), Vec2::from_angle(elevation.to_radians()));
    (az.y * el.x, el.y, az.x * el.x)
}
fn binaural(azimuth: f32, elevation: f32, input: &[f32]) -> Vec<Vec2> {
    let (x, y, z) = toward(azimuth, elevation);
    let (e, k) = (ears(x, y, z, A, C), Shadow::new(A, C));
    let mut head = Binaural::new();
    input.iter().map(|&v| head.process(v, &e, &k)).collect()
}
/// Lag in samples by which the left ear trails the right.
fn lag(frames: &[Vec2]) -> i32 {
    let (l, r) = (channel(frames, false), channel(frames, true));
    (-48i32..=48)
        .max_by(|a, b| {
            let at = |d: i32| -> f64 {
                (64..l.len() - 64)
                    .map(|i| f64::from(l[(i as i32 + d) as usize]) * f64::from(r[i]))
                    .sum()
            };
            at(*a).total_cmp(&at(*b))
        })
        .unwrap()
}

#[test]
fn distance_models_clamp_and_match_their_definitions() {
    let d = |model, min, max, rolloff| Distance { model, min, max, rolloff };
    let inverse = d(Model::Inverse, 2., 50., 1.);
    assert_eq!(inverse.gain(0.5, 20.), 1.);
    assert_eq!(inverse.gain(2., 20.), 1.);
    assert_eq!(inverse.gain(4., 20.), 0.5);
    assert_eq!(inverse.gain(50., 20.), 2. / 50.);
    assert_eq!(inverse.gain(900., 20.), 2. / 50.);
    assert_eq!(d(Model::Inverse, 1., 100., 3.).gain(3., 20.), 1. / 7.);
    let linear = d(Model::Linear, 1., 11., 1.);
    assert_eq!(linear.gain(1., 20.), 1.);
    assert_eq!(linear.gain(6., 20.), 0.5);
    assert_eq!(linear.gain(11., 20.), 0.);
    assert_eq!(linear.gain(40., 20.), 0.);
    assert_eq!(d(Model::Linear, 1., 11., 0.25).gain(11., 20.), 0.75);
    let exponential = d(Model::Exponential, 1., 100., 2.);
    assert!((exponential.gain(4., 20.) - 1. / 16.).abs() < 1e-6);
    assert!((exponential.gain(1000., 20.) - 1e-4).abs() < 1e-8);
    assert_eq!(exponential.gain(0.2, 20.), 1.);
    // The original range curve ignores min and max.
    let range = d(Model::Range, 1., 2., 1.);
    assert_eq!(range.gain(20., 20.), 0.5);
    assert_eq!(range.gain(60., 20.), 0.1);
    for model in [Model::Inverse, Model::Linear, Model::Exponential] {
        let m = d(model, 1., 80., 1.);
        let mut last = 1.;
        for step in 0..200 {
            let g = m.gain(step as f32 * 0.5, 20.);
            assert!(g <= last && (0.0..=1.).contains(&g));
            last = g;
        }
    }
    assert!(!d(Model::Linear, 1., 10., 1.5).valid());
    assert!(!d(Model::Inverse, 5., 5., 1.).valid());
    assert!(!d(Model::Inverse, 0., 5., 1.).valid());
}

#[test]
fn air_absorption_follows_the_iso_9613_loss_at_distance() {
    assert_eq!(air::cutoff(1., 1.), OPEN);
    assert_eq!(air::cutoff(100., 0.), OPEN);
    let corner = air::cutoff(100., 1.);
    assert!((corner - 4041.).abs() < 2., "{corner}");
    assert!(air::cutoff(400., 1.) < 0.51 * corner && air::cutoff(100., 4.) < 0.51 * corner);
    assert_eq!(air::series(OPEN, 3000.), 3000.);
    assert!((air::series(3000., 3000.) - 3000. / 2f32.sqrt()).abs() < 0.01);

    // A mix at 100 and 300 metres against the same mix with dry air.
    let render = |metres: f32, air: f32| {
        let mut bank = Bank::compile(&json!({
            "graphs":{"hiss":{"duration":1,"gain":1,"fade":0,"nodes":[{"id":"n","type":"noise","seed":5}]}},
            "graphMix":{"spatial":{"panning":"pan","air":air,"doppler":0,
                "distance":{"model":"linear","min":1,"max":10000,"rolloff":0}}}
        }))
        .unwrap();
        let request = Request {
            events: vec![Trigger { cue: "hiss".into(), at: Some([0., 0., -metres]), ..Default::default() }],
            ..Default::default()
        };
        channel(&render(&mut bank, &request).unwrap().frames, false)
    };
    // ISO 9613-1, 20 °C, 50 % relative humidity, decibels per kilometre.
    for (metres, hz, iso) in [(100., 2000., 9.86), (100., 4000., 29.4), (100., 8000., 104.), (300., 2000., 9.86), (300., 4000., 29.4)] {
        let loss = band(&render(metres, 0.), hz * 0.94, hz * 1.06) - band(&render(metres, 1.), hz * 0.94, hz * 1.06);
        let expected = f64::from(iso * metres / 1000.);
        assert!((loss - expected).abs() < 0.2 * expected + 0.8, "{metres} m {hz} Hz: {loss:.2} dB, ISO {expected:.2} dB");
    }
}

#[test]
fn doppler_ratio_follows_the_line_of_sight_velocities() {
    let toward = Vec3::X;
    let ratio = |source: Vec3, listener: Vec3, scale| doppler::ratio(C, scale, toward, source, listener, [0.5, 2.]);
    assert_eq!(ratio(Vec3::ZERO, Vec3::ZERO, 1.), 1.);
    assert!((ratio(Vec3::X * 34.3, Vec3::ZERO, 1.) - 1. / 0.9).abs() < 1e-6);
    assert!((ratio(Vec3::X * -34.3, Vec3::ZERO, 1.) - 1. / 1.1).abs() < 1e-6);
    assert!((ratio(Vec3::ZERO, Vec3::X * -34.3, 1.) - 1.1).abs() < 1e-6);
    assert!((ratio(Vec3::ZERO, Vec3::X * 34.3, 1.) - 0.9).abs() < 1e-6);
    // Motion across the line of sight has no effect, and scale exaggerates.
    assert_eq!(ratio(Vec3::Z * 90., Vec3::Y * 20., 1.), 1.);
    assert_eq!(ratio(Vec3::X * 34.3, Vec3::ZERO, 0.), 1.);
    assert!((ratio(Vec3::X * 34.3, Vec3::ZERO, 2.) - 1. / 0.8).abs() < 1e-6);
    assert_eq!(ratio(Vec3::X * 5000., Vec3::ZERO, 1.), 2.);
    assert_eq!(ratio(Vec3::X * -5000., Vec3::X * 5000., 1.), 0.5);
}

#[test]
fn head_model_matches_the_rigid_sphere_delay_and_shadow() {
    // Woodworth's interaural delay for a rigid sphere, (a / c)(θ + sin θ).
    for degrees in [0., 15., 30., 45., 60., 75., 90.] {
        let (x, y, z) = toward(degrees, 0.);
        let e = ears(x, y, z, A, C);
        let theta = degrees.to_radians();
        let expected = A / C * HZ * (theta + Vec2::from_angle(theta).y);
        assert!((e.delay[0] - e.delay[1] - expected).abs() < 2e-3, "{degrees}°: {:?} vs {expected}", e.delay);
        // The other side mirrors it.
        let m = ears(-x, y, z, A, C);
        for ear in 0..2 {
            assert!((m.delay[ear] - e.delay[1 - ear]).abs() < 1e-3 && (m.alpha[ear] - e.alpha[1 - ear]).abs() < 1e-5);
        }
        assert_eq!(m.pinna.map(|v| (v * 1e3).round()), e.pinna.map(|v| (v * 1e3).round()));
    }
    // The greatest delay is 0.656 ms, at the side. It is the same on a cone.
    let side = ears(1., 0., 0., A, C);
    assert!(((side.delay[0] - side.delay[1]) / HZ - 0.000656).abs() < 2e-6);
    let (x, y, z) = toward(40., 0.);
    let level = ears(x, y, z, A, C);
    let raised = ears(x, (1. - x * x).sqrt() * 0.6, (1. - x * x).sqrt() * 0.8, A, C);
    assert!((level.delay[0] - raised.delay[0]).abs() < 1e-3 && (level.alpha[1] - raised.alpha[1]).abs() < 1e-5);

    let noise = hiss(24000);
    let mut previous = -2.;
    for degrees in [0., 20., 40., 60., 80., 90.] {
        let out = binaural(degrees, 0., &noise);
        // The measured lag is the model's delay to the nearest sample.
        let theta = degrees.to_radians();
        let expected = A / C * HZ * (theta + Vec2::from_angle(theta).y);
        assert!((lag(&out) as f32 - expected).abs() <= 1., "{degrees}°: lag {} vs {expected}", lag(&out));
        // Level difference grows toward the side, mostly at high frequency.
        // It is deepest where the far ear sits 150° round the sphere, at 60°,
        // and eases at the side where the waves meet again behind the head.
        let (l, r) = (channel(&out, false), channel(&out, true));
        let high = band(&r, 5000., 8000.) - band(&l, 5000., 8000.);
        let low = band(&r, 150., 400.) - band(&l, 150., 400.);
        if degrees <= 60. {
            assert!(high > previous + 1., "{degrees}°: {high:.2} after {previous:.2}");
        }
        assert!(low < 3. && low <= high + 0.1, "{degrees}°: low {low:.2}, high {high:.2}");
        assert!(degrees < 40. || high > 12., "{degrees}°: {high:.2}");
        previous = high;
    }
    let front = binaural(0., 0., &noise);
    assert_eq!(channel(&front, false), channel(&front, true));
    // Unit gain at low frequency: a centred source is neither louder nor quieter.
    assert!((band(&channel(&front, false), 100., 300.) - band(&noise, 100., 300.)).abs() < 0.6);
}

#[test]
fn head_model_separates_front_from_back_and_tracks_elevation() {
    let noise = hiss(24000);
    let (front, back) = (binaural(30., 0., &noise), binaural(150., 0., &noise));
    // Same cone, same delay. The rear is duller in both ears.
    assert_eq!(lag(&front), lag(&back));
    for right in [false, true] {
        let dull = band(&channel(&front, right), 6000., 12000.) - band(&channel(&back, right), 6000., 12000.);
        assert!(dull > 1.5, "{dull}");
    }
    // The deepest pinna notch between 8 and 17.5 kHz climbs with elevation,
    // as measured notches do.
    let mut impulse = vec![0.; 512];
    impulse[0] = 1.;
    let mut previous = 0.;
    let mut last = [0.; head::TAPS];
    for elevation in [-30., 0., 30., 60.] {
        let (x, y, z) = toward(0., elevation);
        let e = ears(x, y, z, A, C);
        if elevation > -30. {
            assert!(e.pinna.iter().zip(last).skip(1).all(|(now, was)| *now < was), "{elevation}");
        }
        last = e.pinna;
        let response = channel(&binaural(0., elevation, &impulse), false);
        let notch = (80..=175)
            .map(|i| i as f32 * 100.)
            .min_by(|a, b| power(&response, *a).total_cmp(&power(&response, *b)))
            .unwrap();
        assert!(notch > previous, "{elevation}°: {notch} Hz after {previous} Hz");
        previous = notch;
    }
    // Straight up and straight down are finite and distinct.
    let (up, down) = (ears(0., 1., 0., A, C), ears(0., -1., 0., A, C));
    assert!(up.pinna.iter().chain(&up.delay).chain(&down.pinna).all(|v| v.is_finite() && *v >= 0.));
    assert_ne!(up.pinna, down.pinna);
    assert!((arc(-1.) - PI).abs() < 1e-6 && (arc(0.) - FRAC_PI_2).abs() < 1e-6 && arc(1.) == 0.);
}

fn tone_bank(spatial: Value) -> Bank {
    Bank::compile(&json!({
        "graphs":{
            "tone":{"duration":1,"gain":0.5,"fade":0.01,"nodes":[{"id":"n","type":"oscillator","hz":1000}]},
            "hiss":{"duration":1,"gain":0.5,"fade":0.01,"nodes":[{"id":"n","type":"noise","seed":9}]},
            "hum":{"continuous":true,"gain":0.4,"nodes":[{"id":"n","type":"oscillator","hz":500}]}
        },
        "graphMix":{"spatial":spatial}
    }))
    .unwrap()
}
fn request(v: Value) -> Request {
    serde_json::from_value(v).unwrap()
}
/// Mean frequency of a tone from its positive-going zero crossings.
fn pitch(x: &[f32]) -> f32 {
    let crossings = x.windows(2).filter(|w| w[0] <= 0. && w[1] > 0.).count();
    crossings as f32 * HZ / x.len() as f32
}

#[test]
fn doppler_shifts_a_passing_tone_and_reserves_its_longer_voice() {
    let mut bank = tone_bank(json!({"panning":"pan","air":0}));
    // 34.3 m/s along the line of sight, toward and then away.
    let mut heard = |velocity: [f32; 3], listener: Value| {
        let mut r = request(json!({"samples":72000,"events":[{"cue":"tone","at":[0,0,-200],"id":"a"}],"listeners":listener}));
        r.events[0].velocity = Some(velocity);
        let mix = render(&mut bank, &r).unwrap();
        let v = mix.report.voices[0].clone();
        (pitch(&channel(&mix.frames[4800..38400], false)), v)
    };
    let still = json!([]);
    let (hz, v) = heard([0.; 3], still.clone());
    assert!((hz - 1000.).abs() < 1.5, "{hz}");
    assert_eq!(v.end, 48000);
    let (hz, v) = heard([0., 0., 34.3], still.clone());
    assert!((hz - 1000. / 0.9).abs() < 2., "{hz}");
    assert!(v.spatial.as_ref().unwrap().rate.iter().all(|r| (r - 1. / 0.9).abs() < 1e-6));
    // A receding source plays slower. Its slot is held for the stretched clip.
    assert!(v.end.abs_diff(52800) <= 1, "{}", v.end);
    let (hz, _) = heard([0., 0., -34.3], still);
    assert!((hz - 1000. / 1.1).abs() < 2., "{hz}");
    // A listener closing at the same speed, from its keys or stated outright.
    let moving = json!([{"sample":0,"eye":[0,0,0],"target":[0,0,-1]},{"sample":48000,"eye":[0,0,-34.3],"target":[0,0,-35.3]}]);
    let (hz, v) = heard([0.; 3], moving);
    assert!((hz - 1100.).abs() < 2., "{hz}");
    assert!(v.end > 48000);
    let stated = json!([{"sample":0,"eye":[0,0,0],"target":[0,0,-1],"velocity":[0,0,-34.3]}]);
    assert!((heard([0.; 3], stated).0 - 1100.).abs() < 2.);
    // Off for this source alone.
    let mut r = request(json!({"samples":48000,"events":[{"cue":"tone","at":[0,0,-200],"velocity":[0,0,34.3],"spatial":{"doppler":0}}]}));
    let hz = pitch(&channel(&render(&mut bank, &r).unwrap().frames[4800..38400], false));
    assert!((hz - 1000.).abs() < 1.5, "{hz}");
    r.events[0].velocity = Some([0., 2000., 0.]);
    assert!(render(&mut bank, &r).is_err());
}

#[test]
fn spatial_mix_is_reproducible_across_runs_crops_stems_and_blocks() {
    let config = json!({
        "graphs":{
            "tone":{"duration":0.6,"gain":0.5,"nodes":[{"id":"n","type":"oscillator","hz":700,"wave":"sawtooth"}]},
            "hiss":{"duration":0.5,"gain":0.4,"bus":"dialogue","nodes":[{"id":"n","type":"noise","seed":9}]},
            "hum":{"continuous":true,"gain":0.4,"bus":"ambient","nodes":[{"id":"n","type":"oscillator","hz":300}]}
        },
        "graphMix":{
            "spatial":{"occlusion":{"smoothMs":40},"distance":{"model":"inverse","min":1,"max":60},
                "portals":[{"id":"door","zones":["hall","cell"],"center":[4.5,1,-6],"halfExtents":[0.6,1,0.6]}]},
            "zones":[{"id":"hall","center":[0,1,-6],"halfExtents":[4,3,4],"room":0.8,"wall":0.1},
                     {"id":"cell","center":[9,1,-6],"halfExtents":[4,3,4],"send":0.5}]}
    });
    let r = request(json!({
        "samples":60000,
        "listeners":[{"sample":0,"eye":[0,1,0],"target":[0,1,-1]},
                     {"sample":30000,"eye":[3,1,-5],"target":[9,1,-6],"roll":0.2},
                     {"sample":30400,"eye":[9,1,-8],"target":[0,1,-6],"cut":true}],
        "events":[
            {"id":"a","cue":"tone","sample":100,"at":[10,1,-6],"velocity":[-4,0,0]},
            {"id":"b","cue":"hiss","sample":9000,"at":[-2,2,-7],"spatial":{"panning":"pan","doppler":0}},
            {"id":"c","cue":"tone","sample":20000,"at":[0,6,-3],"pitch":1.3,"spatial":{"distance":{"model":"exponential","min":2,"max":40,"rolloff":1.5}}},
            {"cue":"hum","instance":"h","sample":4000,"at":[9,1,-5],"velocity":[0,0,3]},
            {"move":"h","sample":20000,"at":[8,1,-4],"velocity":[-6,0,0]},
            {"stop":"h","sample":50000},
            {"id":"flat","cue":"hiss","sample":12000}
        ],
        "acoustics":[
            {"voice":"a","sample":100,"transmission":0.3,"lowpass":1200,"portalTransmission":0.8},
            {"voice":"a","sample":16000,"transmission":1},
            {"voice":"h","sample":8000,"transmission":0.2,"lowpass":700},
            {"voice":"h","sample":30000}
        ]
    }));
    let mut bank = Bank::compile(&config).unwrap();
    let first = render(&mut bank, &r).unwrap();
    assert!(first.report.rms > 0.01 && first.report.voices.iter().filter(|v| v.spatial.is_some()).count() == 3);
    // The same inputs give the same samples, from a warm or a fresh bank.
    let again = render(&mut bank, &r).unwrap();
    let fresh = render(&mut Bank::compile(&config).unwrap(), &r).unwrap();
    assert_eq!(first.frames, again.frames);
    assert_eq!(first.report.digest, fresh.report.digest);
    // A pre-roll reproduces the tail exactly, with every filter, delay line,
    // room and smoothed obstruction carried across the crop.
    let mut cropped = r.clone();
    cropped.offset = 23117;
    cropped.samples -= cropped.offset;
    assert_eq!(render(&mut bank, &cropped).unwrap().frames.as_slice(), &first.frames[23117..]);
    // Stems keep their own room lanes and sum back to the mix.
    let mut sum = vec![Vec2::ZERO; first.frames.len()];
    for bus in Bus::ALL {
        let mut stem = r.clone();
        stem.stem = Some(bus);
        for (acc, v) in sum.iter_mut().zip(render(&mut bank, &stem).unwrap().frames) {
            *acc += v
        }
    }
    let worst = sum.iter().zip(&first.frames).map(|(a, b)| (*a - *b).abs().max_element()).fold(0., f32::max);
    assert!(worst < 2e-6, "{worst}");

    // A live stream renders the same samples whatever its packet sizes.
    let events: Vec<StreamEvent> = serde_json::from_value(json!([
        {"sample":0,"listener":{"eye":[0,1,0],"target":[0,1,-1]}},
        {"sample":37,"cue":"hum","instance":"h","at":[9,1,-5],"velocity":[0,0,3]},
        {"sample":900,"listener":{"eye":[0.5,1,-0.4],"target":[9,1,-6]}},
        {"sample":1500,"instance":"h","obstruction":[0.2,700,1,20000]},
        {"sample":1700,"listener":{"eye":[1,1,-0.8],"target":[9,1,-6]}},
        {"sample":2100,"move":"h","at":[8,1,-4],"velocity":[-6,0,0]},
        {"sample":3000,"listener":{"eye":[9,1,-8],"target":[0,1,-6],"cut":true}},
        {"sample":3900,"stop":"h"}
    ]))
    .unwrap();
    let mut whole = Stream::new(&bank);
    whole.schedule(&events).unwrap();
    let reference = whole.render(4096, false).unwrap();
    assert!(reference.iter().any(|v| v.abs() > 0.01) && reference.iter().all(|v| v.is_finite()));
    let mut split = Stream::new(&bank);
    split.schedule(&events).unwrap();
    let mut packets = Vec::new();
    for size in [1, 255, 256, 257, 1000, 77, 2250] {
        packets.extend(split.render(size, false).unwrap())
    }
    assert_eq!(packets, reference);
    assert!(Stream::new(&bank)
        .schedule(&serde_json::from_value::<Vec<StreamEvent>>(json!([{"sample":0,"instance":"h","obstruction":[2,700,1,20000]}])).unwrap())
        .is_err());
}

#[test]
fn a_long_battle_mixes_whole_and_an_endless_one_is_refused() {
    let mut bank = Bank::compile(&json!({
        "graphs":{"shot":{"duration":2.06,"gain":0.5,"nodes":[{"id":"n","type":"oscillator","hz":330}]}},
        "graphMix":{"spatial":{}}
    }))
    .unwrap();
    let battle = |first: u32, count: u32, samples: u32| {
        let events = (0..count)
            .map(|i| json!({"id":format!("s{}",first+i),"cue":"shot","sample":i*16000,"at":[2,1,-20],"pitch":1.01,"gain":0.075}))
            .collect::<Vec<_>>();
        request(json!({"samples":samples,"loops":false,"events":events}))
    };
    // 60 overlapping shots over 23 seconds, seven at once at most.
    let whole = battle(0, 60, 1_104_000);
    let mix = render(&mut bank, &whole).unwrap();
    assert_eq!((mix.report.scheduled, mix.report.dropped, mix.report.max_active), (60, 0, 7));
    assert_eq!(mix.report.digest, render(&mut bank, &whole).unwrap().report.digest);
    // Its start equals a short take, and so does its end once the shots from
    // before that take have ended.
    let head = render(&mut bank, &battle(0, 10, 160_000)).unwrap().frames;
    assert!(mix.frames[..160_000] == head[..]);
    let from = 50 * 16_000;
    let tail = render(&mut bank, &battle(50, 10, 1_104_000 - from)).unwrap().frames;
    let ended = mix.report.voices[49].end as usize;
    assert!(ended < from as usize + 100_000);
    assert!(mix.frames[ended..] == tail[ended - from as usize..]);
    // Nothing in the long mix steps further than the short takes do.
    let step = |v: &[Vec2]| v.windows(2).map(|w| (w[1] - w[0]).abs().max_element()).fold(0., f32::max);
    assert!(step(&mix.frames) <= step(&tail).max(step(&head)) * 1.001);
    // Offline mixes also accept >4096 listener keys (no 68-second hard cap).
    let keys = (0..4100)
        .map(|i| json!({"sample": i * 800, "eye": [0, 1.6, 0], "target": [0, 1.6, -1]}))
        .collect::<Vec<_>>();
    let long_listeners = render(
        &mut bank,
        &request(json!({"samples": 4800, "loops": false, "listeners": keys, "events": [{"cue": "shot", "sample": 0, "at": [2, 1, -20]}]})),
    );
    assert!(long_listeners.is_ok(), "{:?}", long_listeners.err());
}
#[test]
fn panning_modes_place_a_source_and_the_legacy_mix_is_untouched() {
    let events = json!([{"id":"a","cue":"hiss","at":[6,0,-2]}]);
    let level = |panning: &str, right: bool| {
        let mut bank = tone_bank(json!({"panning":panning}));
        let mix = render(&mut bank, &request(json!({"events":events}))).unwrap();
        (rms(&channel(&mix.frames, right)), mix.report.voices[0].clone())
    };
    for mode in ["binaural", "pan"] {
        let ((l, _), (r, v)) = (level(mode, false), level(mode, true));
        assert!(r - l > 6., "{mode}: {l:.1} dB left, {r:.1} dB right");
        let placed = v.spatial.unwrap();
        assert!((placed.azimuth - 71.565).abs() < 0.01 && placed.elevation.abs() < 1e-4, "{placed:?}");
        assert!((placed.distance - 40f32.sqrt()).abs() < 1e-5 && (v.initial_pan - 0.9487).abs() < 1e-3);
    }
    // One source can keep the stereo fold under a binaural listener.
    let mut bank = tone_bank(json!({}));
    let mut r = request(json!({"events":events}));
    let binaural = render(&mut bank, &r).unwrap();
    r.events[0].spatial = Some(Emitter { panning: Some(Panning::Pan), ..Default::default() });
    let folded = render(&mut bank, &r).unwrap();
    assert_eq!(folded.report.voices[0].spatial.as_ref().unwrap().panning, Panning::Pan);
    assert_ne!(binaural.frames, folded.frames);
    // A source with no position is not spatialized at all.
    r.events[0].at = None;
    let flat = render(&mut bank, &r).unwrap();
    assert!(flat.report.voices[0].spatial.is_none());
    assert!(flat.frames.iter().all(|f| f.x == f.y));
    // Without the block nothing changes, including the report's shape.
    let mut legacy = Bank::compile(&json!({"graphs":{"hiss":{"duration":1,"gain":0.5,"fade":0.01,"nodes":[{"id":"n","type":"noise","seed":9}]}}})).unwrap();
    let old = render(&mut legacy, &request(json!({"events":events}))).unwrap();
    let report = serde_json::to_value(&old.report).unwrap();
    assert!(report["voices"][0].get("spatial").is_none());
    assert!(legacy.inspect()["graphMix"].get("spatial").is_none());
    assert!(serde_json::to_value(Request::default()).unwrap().get("acoustics").is_none());
    assert!(render(&mut legacy, &request(json!({"events":events,"acoustics":[{"voice":"a","sample":0}]}))).is_err());
    for invalid in [
        json!({"headRadius":0.5}),
        json!({"air":-1}),
        json!({"distance":{"model":"linear","rolloff":2}}),
        json!({"occlusion":{"rays":65}}),
        json!({"occlusion":{"surfaces":{"wall":"brick"}}}),
        json!({"portals":[{"id":"door","zones":["nowhere"],"center":[0,0,0],"halfExtents":[1,1,1]}]}),
        json!({"unknown":1}),
    ] {
        let config = json!({"graphs":{"t":{"duration":0.1,"nodes":[{"id":"n","type":"noise"}]}},"graphMix":{"spatial":invalid}});
        assert!(Bank::compile(&config).is_err(), "{invalid}");
    }
}

#[test]
fn measured_obstruction_attenuates_dulls_and_never_steps() {
    let mut bank = tone_bank(json!({"panning":"pan","air":0,"occlusion":{"smoothMs":60}}));
    let mut r = request(json!({"samples":96000,"events":[
        {"id":"n","cue":"hiss","at":[0,0,-3],"window":{"sourceSample":0,"rate":1,"loop":true,"untilSample":96000}}]}));
    let open = channel(&render(&mut bank, &r).unwrap().frames, false);
    r.acoustics = serde_json::from_value(json!([
        {"voice":"n","sample":0},
        {"voice":"n","sample":24000},
        {"voice":"n","sample":24800,"transmission":0.1,"lowpass":800}
    ]))
    .unwrap();
    let shut = channel(&render(&mut bank, &r).unwrap().frames, false);
    // Identical until the wall arrives.
    assert_eq!(open[..23800], shut[..23800]);
    let (a, b) = (&open[60000..], &shut[60000..]);
    let (low, high) = (band(a, 150., 350.) - band(b, 150., 350.), band(a, 4000., 6000.) - band(b, 4000., 6000.));
    assert!((low - 20.).abs() < 1.5, "{low}");
    assert!(high > 45., "{high}");
    // A source that ignores obstruction, and one that takes half of it.
    r.events[0].spatial = Some(Emitter { occlusion: Some(0.), ..Default::default() });
    assert_eq!(channel(&render(&mut bank, &r).unwrap().frames, false), open);
    r.events[0].spatial = Some(Emitter { occlusion: Some(0.5), ..Default::default() });
    let half = channel(&render(&mut bank, &r).unwrap().frames, false);
    let drop = band(a, 150., 350.) - band(&half[60000..], 150., 350.);
    assert!((drop + 20. * f64::from(0.55f32.log10())).abs() < 0.8, "{drop}");

    // A steady tone through the same closing wall: the envelope glides.
    let mut r = request(json!({"samples":72000,"events":[
        {"id":"t","cue":"tone","at":[0,0,-3],"window":{"sourceSample":0,"rate":1,"loop":true,"untilSample":72000}}],
        "acoustics":[{"voice":"t","sample":0},{"voice":"t","sample":24000},{"voice":"t","sample":24800,"transmission":0.05,"lowpass":500}]}));
    let tone = channel(&render(&mut bank, &r).unwrap().frames, false);
    let envelope: Vec<f32> = tone[480..].chunks(48).map(|c| c.iter().fold(0f32, |m, v| m.max(v.abs()))).collect();
    let step = envelope.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max);
    assert!(envelope[100] > 0.04 && envelope[1400] < 0.1 * envelope[100], "{} then {}", envelope[100], envelope[1400]);
    assert!(step < 0.04 * envelope[100], "largest 1 ms envelope step {step}");
    // And no sample jumps further than the open tone itself does.
    let slope = |x: &[f32]| x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max);
    assert!(slope(&tone[23000..40000]) <= slope(&tone[4800..20000]) * 1.001);
    r.acoustics[2].sample = Some(24000);
    assert!(render(&mut bank, &r).is_err());
}

fn wall(w: &mut Physics, id: &str, at: [f32; 3], half: [f32; 3], layer: u32) {
    let body = Body { kind: BodyKind::Static, shape: Shape::Box { half_extents: half }, layer, ..Default::default() };
    w.insert(id, &body, at, [0., 0., 0., 1.]).unwrap()
}
fn void() -> Terrain {
    Terrain { form: Landform::Void, ..Default::default() }
}

#[test]
fn tracer_folds_materials_softens_edges_and_respects_filters() {
    let config: Occlusion = serde_json::from_value(json!({
        "materials":{"glass":{"transmission":0.6,"lowpass":6000},"curtain":{"transmission":0.8,"lowpass":3000}},
        "surfaces":{"window":"glass"},"layers":[{"mask":4,"material":"curtain"}],
        "default":{"transmission":0.1,"lowpass":900},"ignore":["player"],"rays":1
    }))
    .unwrap();
    config.validate().unwrap();
    let mut w = Physics::default();
    wall(&mut w, "brick", [0., 1., -4.], [3., 2., 0.1], 1);
    wall(&mut w, "window", [10., 1., -4.], [3., 2., 0.05], 1);
    wall(&mut w, "drape", [10., 1., -6.], [3., 2., 0.05], 4);
    wall(&mut w, "player", [20., 1., -1.], [0.4, 1., 0.4], 1);
    wall(&mut w, "speaker", [30., 1., -8.], [0.3, 0.3, 0.3], 1);
    let terrain = void();
    let mut t = Tracer::new(&w, &terrain, &config);
    let path = |t: &mut Tracer, x: f32, rays| t.path(vec3(x, 1., 0.), vec3(x, 1., -8.), rays).unwrap();
    use glam::vec3;
    assert_eq!(path(&mut t, 0., 1), Obstruction { transmission: 0.1, lowpass: 900. });
    // Two obstacles multiply and the lower corner wins.
    let both = path(&mut t, 10., 1);
    assert!((both.transmission - 0.48).abs() < 1e-6 && both.lowpass == 3000.);
    // Ignored bodies, the source's own collider and open air do not block.
    assert_eq!(path(&mut t, 20., 1), Obstruction::CLEAR);
    assert_eq!(path(&mut t, 30., 1), Obstruction::CLEAR);
    assert_eq!(path(&mut t, -20., 5), Obstruction::CLEAR);
    assert_eq!(t.rays, 9);
    // Sliding a source out from behind the wall's edge at x = 3 opens it in
    // steps of one ray, never all at once.
    let mut last = 0.;
    let mut levels = vec![];
    for step in 0..=40 {
        let x = 2.4 + step as f32 * 0.03;
        let o = t.path(vec3(x, 1., 0.), vec3(x, 1., -4.6), 9).unwrap();
        assert!(o.transmission >= last - 1e-6 && o.transmission - last <= 0.31, "{x}: {} after {last}", o.transmission);
        last = o.transmission;
        levels.push(o.transmission);
    }
    assert!((levels[0] - 0.1).abs() < 1e-6 && levels[40] == 1.);
    assert!(levels.iter().filter(|v| **v > 0.11 && **v < 0.99).count() >= 8, "{levels:?}");
    // A collision mask can leave a layer out of the acoustics entirely.
    let mut masked = config.clone();
    masked.mask = !4;
    let mut t = Tracer::new(&w, &terrain, &masked);
    assert_eq!(path(&mut t, 10., 1).transmission, 0.6);
    // The ground blocks, and a source resting on it is not buried.
    let ground = Terrain::default();
    let mut t = Tracer::new(&w, &ground, &config);
    assert_eq!(t.path(vec3(50., 2., 0.), vec3(50., 0., -8.), 5).unwrap(), Obstruction::CLEAR);
    assert_eq!(t.path(vec3(50., 2., 0.), vec3(50., -3., -8.), 1).unwrap(), Obstruction { transmission: 0.03, lowpass: 500. });
    // Under a static floor slab with an opening, sounds inside the room below
    // hear each other cleanly and pass through the opening, while the slab blocks above.
    wall(&mut w, "ceiling", [19., 0., 14.], [10., 0.05, 10.], 1);
    let mut t = Tracer::new(&w, &terrain, &config);
    let (ear, speaker) = (vec3(24., -0.8, 14.), vec3(14., -0.3, 14.));
    assert_eq!(t.path(ear, speaker, 1).unwrap(), Obstruction::CLEAR);
    assert_eq!(t.path(speaker, ear, 1).unwrap(), Obstruction::CLEAR);
    assert_eq!(t.path(vec3(0., 2., 14.), vec3(0., -1., 14.), 1).unwrap(), Obstruction::CLEAR);
    assert_eq!(t.path(vec3(19., 2., 14.), ear, 1).unwrap(), Obstruction { transmission: 0.1, lowpass: 900. });
}

/// The same file is mixed by the Wasm player in tests/e2e/spatial-audio-wasm.mjs.
/// Both must reach these digests of the floating point samples.
#[test]
fn spatial_mix_matches_the_digest_pinned_for_native_and_wasm() {
    let v: Value = serde_json::from_str(include_str!("../../../../../tests/fixtures/spatial-audio.json")).unwrap();
    let mut bank = Bank::compile(&v["config"]).unwrap();
    let mut got_mix = String::new();
    let mut got_effects = String::new();
    for (stem, key) in [(Value::Null, "mix"), (json!("effects"), "effects")] {
        let mut request = v["mix"].clone();
        request["stem"] = stem;
        let m = render(&mut bank, &serde_json::from_value(request).unwrap()).unwrap();
        assert_eq!(m.report.voices.iter().filter(|v| v.spatial.is_some()).count(), 6);
        if key == "mix" {
            got_mix = m.report.digest;
        } else {
            got_effects = m.report.digest;
        }
    }
    // The live stream as the audio worklet drives it: five buses for the
    // host's room send, then five of 3D voices and zone returns.
    let mut stream = Stream::new(&bank);
    stream.schedule(&serde_json::from_value::<Vec<StreamEvent>>(v["stream"]["events"].clone()).unwrap()).unwrap();
    let mut pcm: Vec<f32> = vec![];
    for n in v["stream"]["packets"].as_array().unwrap() {
        pcm.extend(stream.render(n.as_u64().unwrap() as usize, true).unwrap())
    }
    assert!(pcm.len() == 401540 && pcm.iter().any(|x| x.abs() > 0.01));
    assert_eq!(stream.report()["starts"], 4);
    // FNV-1a over the little-endian sample bytes, which the script can also compute.
    let fnv = bytemuck::cast_slice::<_, u8>(&pcm).iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100000001b3));
    let got_fnv = format!("{fnv:016x}");
    assert_eq!(
        (got_mix.as_str(), got_effects.as_str(), got_fnv.as_str()),
        (
            v["digest"]["mix"].as_str().unwrap(),
            v["digest"]["effects"].as_str().unwrap(),
            v["stream"]["fnv"].as_str().unwrap()
        )
    );

    // Area 6 parity: FLAC streaming sample node + partitioned convolution
    // reverb (procedural preset + imported stereo WAV IR spanning direct,
    // short FFT and long FFT stages) + seamless convolution zone crossfade +
    // acoustic edge diffraction, verified bit-identically across native and Wasm.
    let a6 = &v["area6"];
    let hex = a6["flacHex"].as_str().unwrap().as_bytes();
    let flac: Vec<u8> = hex
        .chunks_exact(2)
        .map(|pair| {
            let nibble = |c: u8| match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                b'A'..=b'F' => c - b'A' + 10,
                _ => panic!("invalid hex byte {c}"),
            };
            (nibble(pair[0]) << 4) | nibble(pair[1])
        })
        .collect();
    let ir_frames = a6["ir"]["frames"].as_u64().unwrap() as usize;
    let data_bytes = (ir_frames * 4) as u32;
    let mut ir_wav = Vec::with_capacity(44 + data_bytes as usize);
    ir_wav.extend_from_slice(b"RIFF");
    ir_wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    ir_wav.extend_from_slice(b"WAVEfmt ");
    ir_wav.extend_from_slice(&16u32.to_le_bytes());
    ir_wav.extend_from_slice(&1u16.to_le_bytes());
    ir_wav.extend_from_slice(&2u16.to_le_bytes());
    ir_wav.extend_from_slice(&48000u32.to_le_bytes());
    ir_wav.extend_from_slice(&(48000u32 * 4).to_le_bytes());
    ir_wav.extend_from_slice(&4u16.to_le_bytes());
    ir_wav.extend_from_slice(&16u16.to_le_bytes());
    ir_wav.extend_from_slice(b"data");
    ir_wav.extend_from_slice(&data_bytes.to_le_bytes());
    ir_wav.resize(44 + data_bytes as usize, 0);
    for tap in a6["ir"]["taps"].as_array().unwrap() {
        let idx = tap[0].as_u64().unwrap() as usize;
        let l = tap[1].as_i64().unwrap() as i16;
        let r = tap[2].as_i64().unwrap() as i16;
        let off = 44 + idx * 4;
        ir_wav[off..off + 2].copy_from_slice(&l.to_le_bytes());
        ir_wav[off + 2..off + 4].copy_from_slice(&r.to_le_bytes());
    }
    let mut a6_bank = Bank::compile(&a6["config"]).unwrap();
    // Create the live stream BEFORE bind_sample (mirroring Wasm SoundBank::new)
    // to verify file-backed zone and graph IRs become visible immediately.
    let mut a6_stream = Stream::new(&a6_bank);
    a6_bank.bind_sample("clip_flac", &flac).unwrap();
    a6_bank.bind_sample("ir_wav", &ir_wav).unwrap();
    let a6_mix = render(&mut a6_bank, &serde_json::from_value(a6["mix"].clone()).unwrap()).unwrap();
    assert!(a6_mix.report.peak > 0.05 && a6_mix.frames.iter().all(|f| f.is_finite()));
    a6_stream
        .schedule(&serde_json::from_value::<Vec<StreamEvent>>(a6["stream"]["events"].clone()).unwrap())
        .unwrap();
    let mut a6_pcm: Vec<f32> = vec![];
    for n in a6["stream"]["packets"].as_array().unwrap() {
        a6_pcm.extend(a6_stream.render(n.as_u64().unwrap() as usize, true).unwrap());
    }
    assert!(a6_pcm.iter().all(|x| x.is_finite()) && a6_pcm.iter().any(|x| x.abs() > 0.01));
    let a6_fnv = bytemuck::cast_slice::<_, u8>(&a6_pcm)
        .iter()
        .fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
        });
    let got_a6_fnv = format!("{a6_fnv:016x}");
    assert_eq!(
        (a6_mix.report.digest.as_str(), got_a6_fnv.as_str()),
        (
            a6["digest"]["mix"].as_str().unwrap(),
            a6["stream"]["fnv"].as_str().unwrap()
        )
    );
}

/// A positional trigger of a finite cue plays once in the live stream. With
/// the listener still and Doppler off it is the offline mix sample for sample.
#[test]
fn stream_plays_a_finite_cue_once_as_the_offline_mixer_renders_it() {
    let config = json!({
        "graphs":{
            "hiss":{"duration":0.25,"gain":0.5,"fade":0.01,"nodes":[{"id":"n","type":"noise","seed":9}]},
            "tone":{"duration":0.25,"gain":0.5,"fade":0.01,"bus":"dialogue","nodes":[{"id":"n","type":"oscillator","hz":700}]},
            "ping":{"duration":0.4,"gain":0.5,"nodes":[{"id":"n","type":"oscillator","hz":900},{"id":"e","type":"gain","input":"n","gain":{"keys":[[0,1],[0.05,0.0002]]}}]},
            "hum":{"continuous":true,"gain":0.4,"nodes":[{"id":"n","type":"oscillator","hz":500}]}
        },
        "cues":{"low":{"graph":"hiss","pitch":0.8,"gain":0.7,"spatial":{"panning":"pan"}}},
        "graphMix":{"voices":4,"spatial":{"doppler":0,"distance":{"model":"inverse","min":1,"max":50},
            "portals":[{"id":"door","zones":["a","b"],"center":[4,1,0],"halfExtents":[0.5,1,1]}]},
          "zones":[{"id":"a","center":[0,1,0],"halfExtents":[4,2,4],"send":0.3,"wall":0.3},
                   {"id":"b","center":[8,1,0],"halfExtents":[4,2,4],"send":0.6,"room":0.8}]}
    });
    let mut bank = Bank::compile(&config).unwrap();
    let listener = json!({"eye":[1,1,-2],"target":[2,1,-2.5]});
    let shots = json!([
        {"sample":40,"cue":"hiss","at":[9,1,-3]},
        {"sample":3000,"cue":"low","at":[-2,1.5,1],"gain":0.9},
        {"sample":5000,"cue":"tone","instance":"line","at":[2,1,3],"pitch":1.3}
    ]);
    let mut offline = request(json!({"samples":24000,"listeners":[listener.clone()],"events":shots.clone()}));
    offline.acoustics = serde_json::from_value(json!([{"voice":"voice-0","sample":40,"transmission":0.2,"lowpass":900,"portalTransmission":0.6,"portalLowpass":5000}])).unwrap();
    let expected = render(&mut bank, &offline).unwrap();
    assert_eq!(expected.report.voices.len(), 3, "{:?}", expected.report.voices.iter().map(|v| (&v.cue, v.start, v.end, v.at)).collect::<Vec<_>>());

    let mut events = vec![json!({"sample":0,"listener":listener})];
    events.extend(shots.as_array().unwrap().iter().cloned());
    events[1]["instance"] = json!("first");
    events.push(json!({"sample":40,"instance":"first","obstruction":[0.2,900,0.6,5000]}));
    let events: Vec<StreamEvent> = serde_json::from_value(Value::Array(events)).unwrap();
    let mut stream = Stream::new(&bank);
    stream.schedule(&events).unwrap();
    let mut live = vec![];
    for size in [100, 4096, 4096, 3000, 4096, 4096, 4096, 420] {
        live.extend(stream.render(size, false).unwrap())
    }
    assert_eq!(stream.report()["starts"], 3);
    assert_eq!(stream.active(), 0);
    let live: Vec<Vec2> = live.chunks(2).map(|p| vec2(p[0], p[1])).collect();
    let worst = live.iter().zip(&expected.frames).map(|(a, b)| (*a - *b).abs().max_element()).fold(0., f32::max);
    assert!(expected.report.peak > 0.02 && worst == 0., "peak {}, worst difference {worst}", expected.report.peak);

    // One shot that nobody hears from its start, and one with a tail that
    // nobody hears. Both mixes leave out the same samples.
    // A film mixes everything 432 samples later, and hears the same.
    let far = json!([{"sample":60,"cue":"hiss","at":[9000,1,0]},{"sample":80,"cue":"ping","at":[30,1,0]}]);
    let expected = render(&mut bank, &request(json!({"samples":20480,"listeners":[listener.clone()],"events":far.clone()}))).unwrap();
    for guard in [0, 432] {
        let mut far: Vec<StreamEvent> = serde_json::from_value(far.clone()).unwrap();
        far.iter_mut().for_each(|e| e.sample += guard);
        let mut stream = Stream::new(&bank);
        stream.schedule(&events[..1]).unwrap();
        stream.schedule(&far).unwrap();
        if guard > 0 {
            stream.render(guard as usize, false).unwrap();
        }
        let (mut apart, mut asleep) = (vec![], 0);
        for _ in 0..5 {
            apart.extend(stream.render(4096, false).unwrap());
            asleep = asleep.max(stream.report()["active"].as_array().unwrap().iter().filter(|v| v["quiet"] == "asleep").count());
        }
        assert!(expected.report.peak > 1e-3 && asleep == 1, "peak {}, {asleep} asleep", expected.report.peak);
        assert!(bytemuck::cast_slice::<_, f32>(&expected.frames) == apart, "{guard}");
    }

    // The wide form keeps the 3D voices and zone returns apart from the
    // lanes a host sends to its own listener room.
    let mut stream = Stream::new(&bank);
    stream.schedule(&events).unwrap();
    assert_eq!(stream.lanes(), 10);
    let wide = stream.render(4096, true).unwrap();
    assert_eq!(wide.len(), 4096 * 20);
    assert!(wide.chunks(20).all(|f| f[..10].iter().all(|x| *x == 0.)));
    assert!(wide.chunks(20).any(|f| f[14].abs() > 0.01) && wide.chunks(20).skip(3100).any(|f| f[14] != f[15]));
    for (i, f) in wide.chunks(20).enumerate() {
        let sum = vec2(f[10..].iter().step_by(2).sum(), f[11..].iter().step_by(2).sum());
        assert!((sum - live[i]).abs().max_element() < 1e-6, "{i}");
    }

    // With Doppler on and nothing moving the one-shots are still exact. A
    // moving source keeps the offline mixer's pitch within its resampler.
    let mut moving = config.clone();
    moving["graphMix"]["spatial"]["doppler"] = json!(1);
    let mut doppler = Bank::compile(&moving).unwrap();
    let still = render(&mut doppler, &offline).unwrap();
    let mut stream = Stream::new(&doppler);
    stream.schedule(&events).unwrap();
    let live: Vec<f32> = (0..6).flat_map(|_| stream.render(4000, false).unwrap()).collect();
    assert_eq!(bytemuck::cast_slice::<_, f32>(&still.frames), &live[..]);
    let pass = json!([{"sample":0,"cue":"tone","at":[-6,1,3],"velocity":[30,0,0]}]);
    let flown = render(&mut doppler, &request(json!({"samples":14000,"listeners":[listener.clone()],"events":pass.clone()}))).unwrap();
    let mut stream = Stream::new(&doppler);
    let mut fly = vec![json!({"sample":0,"listener":listener})];
    fly.extend(pass.as_array().unwrap().iter().cloned());
    stream.schedule(&serde_json::from_value::<Vec<StreamEvent>>(Value::Array(fly)).unwrap()).unwrap();
    let live: Vec<f32> = (0..7).flat_map(|_| stream.render(2000, false).unwrap()).collect();
    let near = bytemuck::cast_slice::<_, f32>(&flown.frames).iter().zip(&live).map(|(a, b)| (a - b).abs()).fold(0., f32::max);
    assert!(flown.report.peak > 0.02 && near < 0.02 * flown.report.peak, "{near} of {}", flown.report.peak);

    // A bank that is handed the clips never bakes, and plays the same samples.
    let handed = Bank::compile(&config).unwrap();
    for graph in ["hiss", "tone"] {
        let pcm = bank.clip(graph).unwrap().interleaved().to_vec();
        assert!(handed.adopt(graph, &pcm[2..]).is_err() && handed.plans[graph].baked.get().is_none());
        handed.adopt(graph, &pcm).unwrap();
        assert_eq!(handed.plans[graph].clip().unwrap().report(), bank.clip(graph).unwrap().report());
    }
    assert!(handed.adopt("hum", &[]).is_err());
    let mut stream = Stream::new(&handed);
    stream.schedule(&events).unwrap();
    let again = stream.render(4096, true).unwrap();
    assert_eq!(again, wide);
    // The report shows what the voice now hears: the measured row through
    // the wall of zone a, which passes 0.3.
    let heard = stream.report()["active"][0]["obstruction"].clone();
    assert!((heard[0].as_f64().unwrap() - 0.06).abs() < 1e-6 && heard[2] == json!(0.6f32) && heard[3] == 5000., "{heard}");

    // Finite cues stay out of a stream with no position or no spatial block,
    // a stop ends a one-shot early and priorities bound the voices. The
    // sixth, more important shot takes the place of the oldest.
    let reject = |stream: &mut Stream, e: Value| stream.schedule(&serde_json::from_value::<Vec<StreamEvent>>(json!([e])).unwrap()).is_err();
    assert!(reject(&mut Stream::new(&bank), json!({"sample":0,"cue":"hiss"})));
    assert!(reject(&mut Stream::new(&bank), json!({"sample":0,"cue":"hiss","at":[0,0,0],"pitch":9})));
    let mut plain = config.clone();
    plain["graphMix"] = json!({});
    assert!(reject(&mut Stream::new(&Bank::compile(&plain).unwrap()), json!({"sample":0,"cue":"hiss","at":[0,0,0]})));
    let mut stream = Stream::new(&bank);
    let burst: Vec<Value> = (0..6).map(|i| json!({"sample":i,"cue":"hiss","at":[1,1,0],"priority":if i == 5 { 3 } else { 1 }})).collect();
    stream.schedule(&serde_json::from_value::<Vec<StreamEvent>>(Value::Array(burst)).unwrap()).unwrap();
    stream.schedule(&serde_json::from_value::<Vec<StreamEvent>>(json!([{"sample":900,"stop":"shot-1"}])).unwrap()).unwrap();
    stream.render(800, false).unwrap();
    let report = stream.report();
    assert_eq!((report["starts"].as_u64(), report["dropped"].as_u64(), report["stolen"].as_u64()), (Some(5), Some(1), Some(1)), "{report}");
    assert!(report["active"].as_array().unwrap().iter().all(|v| v["once"] == true && v["cost"] == 2));
    stream.render(2000, false).unwrap();
    assert_eq!(stream.active(), 3);
}

/// A live host names its voices as they start. The probe follows their
/// moves and stops, shares the rays and hands back each tick's rows.
#[test]
fn live_probe_follows_started_moved_and_stopped_voices() {
    let mut bank = tone_bank(json!({"occlusion":{"rays":1,"budget":2,"default":{"transmission":0.25,"lowpass":800}}}));
    bank.clip("hiss").unwrap();
    let mut physics = Physics::default();
    wall(&mut physics, "slab", [5., 1., 0.], [0.2, 3., 3.], 1);
    let terrain = void();
    let eye = [0., 1., 0.];
    let mut probe = Probe::live(&bank).unwrap();
    assert!(Probe::live(&tone_bank(json!({"occlusion":{"enabled":false}}))).is_none());
    let trigger = |v: Value| serde_json::from_value::<Trigger>(v).unwrap();
    assert!(probe.track(&bank, "a", &trigger(json!({"cue":"hiss","at":[10,1,0]})), 800));
    assert!(probe.track(&bank, "engine", &trigger(json!({"cue":"hum","at":[10,1,8],"velocity":[0,0,-240]})), 800));
    assert!(!probe.track(&bank, "flat", &trigger(json!({"cue":"hiss"})), 800));
    assert!(!probe.track(&bank, "deaf", &trigger(json!({"cue":"hiss","at":[10,1,0],"spatial":{"occlusion":0}})), 800));
    probe.tick(800, eye, &physics, &terrain).unwrap();
    let rows = probe.drain(800);
    // Both are new. The clip is behind the slab, the engine starts beside it.
    assert_eq!(rows.iter().map(|r| (r.voice.as_str(), r.sample, r.transmission)).collect::<Vec<_>>(), [("a", Some(800), 0.25), ("engine", Some(800), 1.)]);
    // One tick on, the engine has driven 4 m and is behind the slab too.
    probe.track(&bank, "late", &trigger(json!({"cue":"hiss","at":[10,1,1]})), 1700);
    probe.tick(1600, eye, &physics, &terrain).unwrap();
    let rows = probe.drain(1600);
    // The budget is two rays: the voice about to start, then the one measured longest ago.
    assert_eq!(rows.iter().map(|r| r.voice.as_str()).collect::<Vec<_>>(), ["late", "a"]);
    probe.tick(2400, eye, &physics, &terrain).unwrap();
    assert_eq!(probe.drain(2400).iter().map(|r| (r.voice.as_str(), r.transmission)).collect::<Vec<_>>(), [("engine", 0.25), ("a", 0.25)]);
    // Moved back into the open and parked, it is clear again.
    probe.moved("engine", Some([10., 1., 9.]), [0.; 3], 3000);
    probe.halt("late", 3000);
    for tick in 4..8 {
        probe.tick(tick * 800, eye, &physics, &terrain).unwrap()
    }
    let rows = probe.drain(6400);
    assert!(rows.iter().filter(|r| r.voice == "engine").all(|r| r.transmission == 1.));
    // The one-second clip and the stopped voice have ended. The engine plays on.
    for tick in 8..140 {
        probe.tick(tick * 800, eye, &physics, &terrain).unwrap()
    }
    probe.drain(140 * 800);
    assert_eq!(probe.following(), 1);
    probe.halt("engine", 140 * 800);
    assert_eq!((probe.drain(141 * 800).len(), probe.following()), (0, 1));
    assert_eq!((probe.drain(201 * 800).len(), probe.following()), (0, 0));
    // The frame of a streamed level moves its colliders, and what a voice hears stays the same.
    let bank = tone_bank(json!({"occlusion":{"default":{"transmission":0.25,"lowpass":800},
        "diffraction":{"enabled":true,"margin":0.2,"maxDetour":16,"maxEdges":4}}}));
    let measure = |shift: [f32; 3]| {
        let mut physics = Physics::default();
        wall(&mut physics, "slab", [5. + shift[0], 1., shift[2]], [0.2, 3., 3.], 1);
        let mut probe = Probe::live(&bank).unwrap();
        probe.frame(shift);
        probe.track(&bank, "engine", &trigger(json!({"cue":"hum","at":[10,1,1]})), 0);
        probe.tick(0, eye, &physics, &terrain).unwrap();
        let row = probe.drain(0).remove(0);
        (row.transmission, Vec3::from(row.diffraction.unwrap().edge))
    };
    let (still, moved) = (measure([0.; 3]), measure([-512., 0., 256.]));
    assert!(still.0 < 0.3 && still.0 == moved.0 && still.1.distance(moved.1) < 1e-3, "{still:?} {moved:?}");
}

/// A sound that starts again under its own name sounds as it would under a
/// new one: the release stays where it was, with its own measurements, and
/// the next move and stop reach the new start. A live host agrees with the
/// offline mix.
#[test]
fn a_restarted_sound_keeps_its_release_and_takes_the_next_controls() {
    let terrain = void();
    let mut worlds = [Physics::default(), Physics::default(), Physics::default()];
    wall(&mut worlds[1], "west", [-3., 1., 0.], [0.2, 3., 3.], 1);
    wall(&mut worlds[2], "east", [3., 1., 0.], [0.2, 3., 3.], 1);
    // Walls come and go while releases sound.
    let scene = |tick: u64| &worlds[(tick / 4 % 3) as usize];
    let eye = [0., 1., 0.];
    for fade in [0.005, 1.] {
        let mut bank = Bank::compile(&json!({
            "graphs":{"hum":{"continuous":true,"fade":fade,"gain":0.4,"nodes":[{"id":"n","type":"noise","seed":5}]}},
            "graphMix":{"voices":16,"spatial":{"distance":{"min":1,"max":50}}}
        })).unwrap();
        for gap in [1, 3, 59, 60, 61] {
            let events = |same: bool| {
                let (mut rows, mut tick) = (vec![], 1);
                for i in 0..4 {
                    let name = if same { "a".to_string() } else { format!("a{i}") };
                    let x = if i % 2 == 0 { -6. } else { 6. };
                    rows.push(json!({"tick":tick,"offsetSamples":7 * i,"cue":"hum","instance":name,"at":[x,1,0]}));
                    rows.push(json!({"tick":tick + 2,"move":name,"at":[x,1,2],"velocity":[0,0,-3]}));
                    rows.push(json!({"tick":tick + 4,"offsetSamples":100,"stop":name}));
                    tick += 4 + gap;
                }
                Value::Array(rows)
            };
            let samples = 800 * (4 * (4 + gap) + 62);
            let offline = |bank: &mut Bank, same: bool| {
                let mut r = request(json!({"samples":samples,"events":events(same),
                    "listeners":[{"tick":0,"eye":eye,"target":[0,1,-1]}]}));
                let mut probe = Probe::new(bank, &r).unwrap().unwrap();
                for tick in 0..u64::from(samples / TICK) {
                    probe.tick(tick * u64::from(TICK), eye, scene(tick), &terrain).unwrap()
                }
                probe.finish(&mut r);
                (render(bank, &r).unwrap(), r)
            };
            let (one, measured) = offline(&mut bank, true);
            let (apart, _) = offline(&mut bank, false);
            assert!(one.report.rms > 0.005);
            assert_eq!(one.report.digest, apart.report.digest, "fade {fade}, gap {gap}");
            let stream = one.report.continuous.as_ref().unwrap();
            assert_eq!((&stream["starts"], &stream["stops"]), (&json!(4), &json!(4)));
            assert!(measured.acoustics.iter().any(|r| r.start == Some(0) && r.transmission < 1.));

            // A game that plays the same packets, one tick at a time.
            let mut probe = Probe::live(&bank).unwrap();
            let mut live = Stream::new(&bank);
            live.schedule(&serde_json::from_value::<Vec<_>>(json!([{"sample":0,"listener":{"eye":eye,"target":[0,1,-1]}}])).unwrap()).unwrap();
            let mut heard = vec![];
            let packets: Vec<Trigger> = serde_json::from_value(events(true)).unwrap();
            for tick in 0..u64::from(samples / TICK) {
                let now = tick * u64::from(TICK);
                let mut rows = vec![];
                for (i, e) in packets.iter().enumerate().filter(|(_, e)| e.tick == Some(tick as u32)) {
                    let mut row = e.stream_event(&bank).unwrap().unwrap();
                    let name = format!("v{i}");
                    probe.observe(&bank, e.at.filter(|_| e.moved.is_none()).map(|_| name.as_str()), e, row.sample);
                    if row.cue.is_some() {
                        row.voice = Some(name)
                    }
                    rows.push(row)
                }
                probe.tick(now, eye, scene(tick), &terrain).unwrap();
                rows.extend(probe.drain(now).into_iter().map(|r| StreamEvent {
                    sample: r.sample.unwrap(),
                    obstruction: Some(r.row().unwrap()),
                    voice: Some(r.voice),
                    ..Default::default()
                }));
                live.schedule(&rows).unwrap();
                heard.extend(live.render(TICK as usize, false).unwrap())
            }
            let worst = one.interleaved().iter().zip(&heard).map(|(a, b)| (a - b).abs()).fold(0., f32::max);
            assert!(worst < 1e-6, "fade {fade}, gap {gap}: {worst}");
        }
    }

    // One start still takes one row per sample, however the row names it.
    let mut bank = tone_bank(json!({}));
    let mut r = request(json!({"samples":4800,"events":[
        {"tick":0,"cue":"hum","at":[-6,1,0]},{"tick":1,"stop":"hum"},{"tick":2,"cue":"hum","at":[6,1,0]}]}));
    let mut mix = |rows: Value| {
        r.acoustics = serde_json::from_value(rows).unwrap();
        render(&mut bank, &r).map(|_| ())
    };
    mix(json!([{"voice":"hum","start":0,"tick":2},{"voice":"hum","start":1,"tick":2}])).unwrap();
    mix(json!([{"voice":"hum","start":0,"tick":2},{"voice":"hum","tick":2}])).unwrap();
    for rows in [json!([{"voice":"hum","tick":2},{"voice":"hum","tick":2}]),
        json!([{"voice":"hum","start":1,"tick":2},{"voice":"hum","sample":1600}]),
        json!([{"voice":"hum","start":0,"tick":2},{"voice":"hum","start":0,"tick":2}])] {
        assert_eq!(mix(rows).unwrap_err(), "mix.acoustics repeats a sample for one voice");
    }
    assert!(mix(json!([{"voice":"hum","start":2,"tick":2}])).unwrap_err().contains("starts 2 times"));
}

#[test]
fn multi_hop_portal_legs_measure_intermediate_obstacles() {
    use glam::vec3;
    let config = json!({
        "graphs":{"hiss":{"duration":0.5,"gain":0.8,"fade":0,"nodes":[{"id":"n","type":"noise","seed":17}]}},
        "graphMix":{
            "zones":[
                {"id":"a","center":[0,1.5,0],"halfExtents":[4,2,4],"send":0,"wall":0.05},
                {"id":"b","center":[8,1.5,0],"halfExtents":[4,2,4],"send":0,"wall":0.05},
                {"id":"c","center":[16,1.5,0],"halfExtents":[4,2,4],"send":0,"wall":0.05}
            ],
            "spatial":{
                "occlusion":{
                    "rays":1,
                    "materials":{"shutter":{"transmission":0.2,"lowpass":1100}},
                    "surfaces":{"mid-barrier":"shutter"}
                },
                "portals":[
                    {"id":"p1","zones":["a","b"],"center":[4,1.5,0],"halfExtents":[0.2,1.5,1]},
                    {"id":"p2","zones":["b","c"],"center":[12,1.5,0],"halfExtents":[0.2,1.5,1]}
                ]
            }
        }
    });
    let bank = Bank::compile(&config).unwrap();
    let scene = Scene::new(&bank.routing).unwrap();
    let route = scene.route(vec3(16., 1.5, 0.), vec3(0., 1.5, 0.)).unwrap();
    assert_eq!(route.hops, 2);
    assert_eq!(route.legs[0], vec3(12., 1.5, 0.));
    assert_eq!(route.legs[1], vec3(4., 1.5, 0.));

    // Clear middle corridor: bent path is unobstructed.
    let mut clear_world = Physics::default();
    let terrain = void();
    let mut tracer = Tracer::new(&clear_world, &terrain, &scene.spatial.occlusion);
    let clear = tracer.bent(vec3(0., 1.5, 0.), vec3(16., 1.5, 0.), &route).unwrap();
    assert_eq!(clear, Obstruction::CLEAR);
    assert_eq!(tracer.rays, 3); // source->p2, p2->p1, p1->listener

    // Place a barrier across room `b` between openings `p1` and `p2`.
    wall(&mut clear_world, "mid-barrier", [8., 1.5, 0.], [0.3, 2., 3.], 1);
    let mut blocked_tracer = Tracer::new(&clear_world, &terrain, &scene.spatial.occlusion);
    let blocked = blocked_tracer
        .bent(vec3(0., 1.5, 0.), vec3(16., 1.5, 0.), &route)
        .unwrap();
    assert!((blocked.transmission - 0.2).abs() < 1e-6, "{blocked:?}");
    assert!((blocked.lowpass - 1100.).abs() < 1e-3, "{blocked:?}");
    assert_eq!(blocked_tracer.rays, 3);
}

#[test]
fn obstacle_edge_diffraction_attenuates_dulls_and_steers_around_corners() {
    let make_bank = |diff_enabled: bool| {
        Bank::compile(&json!({
            "graphs":{
                "hiss":{"duration":1.0,"gain":0.8,"fade":0,"nodes":[{"id":"n","type":"noise","seed":29}]},
                "tone":{"continuous":true,"gain":0.6,"fade":0,"nodes":[{"id":"o","type":"oscillator","hz":440}]}
            },
            "graphMix":{
                "spatial":{
                    "distance":{"model":"inverse","min":1,"max":60,"rolloff":1},
                    "occlusion":{
                        "rays":3,
                        "budget":64,
                        "smoothMs":40,
                        "default":{"transmission":0.04,"lowpass":600},
                        "diffraction":{"enabled":diff_enabled,"margin":0.2,"maxDetour":16,"maxEdges":4}
                    }
                }
            }
        }))
        .unwrap()
    };

    // Wall extends from z = -5.5 to z = +0.5 (open corner at +Z = right of listener facing +X).
    let mut right_corner = Physics::default();
    wall(&mut right_corner, "corner-wall", [5., 1.5, -2.5], [0.4, 3.0, 3.0], 1);
    let terrain = void();
    let eye = [1.0, 1.5, -1.5];
    let target = [2.0, 1.5, -1.5];
    let source_at = [9.0, 1.5, -1.5];

    let measure_run = |bank: &mut Bank, physics: &Physics| {
        let mut req: Request = serde_json::from_value(json!({
            "samples": 48000,
            "listeners": [{"sample": 0, "eye": eye, "target": target}],
            "events": [{"id": "s", "cue": "hiss", "at": source_at}]
        }))
        .unwrap();
        let mut probe = Probe::new(bank, &req).unwrap().unwrap();
        for tick in 0..60u32 {
            probe.tick(u64::from(tick) * u64::from(TICK), eye, physics, &terrain).unwrap();
        }
        probe.finish(&mut req);
        let diff = req.acoustics.iter().find_map(|a| a.diffraction);
        let mix = render(bank, &req).unwrap();
        let l = channel(&mix.frames[12000..44000], false);
        let r = channel(&mix.frames[12000..44000], true);
        let mono: Vec<f32> = mix.frames[12000..44000]
            .iter()
            .map(|f| (f.x + f.y) * 0.5)
            .collect();
        let level = rms(&mono);
        let low = band(&mono, 150., 600.);
        let high = band(&mono, 3000., 8000.);
        let right_db = rms(&r) - rms(&l);
        let ear_lag = lag(&mix.frames[12000..44000]);
        let placed = mix.report.voices[0].spatial.clone().unwrap();
        (level, low, high, right_db, ear_lag, placed, diff, mix.report.digest)
    };

    let open_world = Physics::default();
    let mut bank_open = make_bank(true);
    let (open_lvl, open_low, open_high, _, _, _, _, _) = measure_run(&mut bank_open, &open_world);

    let mut bank_off = make_bank(false);
    let (off_lvl, _, _, off_right, _, off_placed, off_diff, _) =
        measure_run(&mut bank_off, &right_corner);

    let mut bank_on = make_bank(true);
    let (on_lvl, on_low, on_high, on_right, on_lag, on_placed, on_diff, digest_a) =
        measure_run(&mut bank_on, &right_corner);
    let (_, _, _, _, _, _, _, digest_b) = measure_run(&mut bank_on, &right_corner);

    // Deterministic replay produces identical digest.
    assert_eq!(digest_a, digest_b);
    // Disabled diffraction matches legacy sealed wall (no routed path, centered).
    assert!(off_diff.is_none());
    assert_eq!(off_placed.routed, 0.0);
    assert!(off_right.abs() < 1.5, "sealed wall right={off_right:.2}");

    // Enabled diffraction finds the +Z corner edge, increases audibility over the
    // sealed wall, dulls highs relative to open sight, and steers apparent direction RIGHT!
    let dp = on_diff.expect("expected a diffracted path around the wall corner");
    assert!(dp.edge[2] > 0.5, "expected diffracting edge near +Z corner, got {:?}", dp.edge);
    assert!(dp.length > 8.0 && dp.gain > 0.05 && dp.lowpass < 15000.0, "{dp:?}");
    assert!(on_placed.routed > 0.01, "{on_placed:?}");
    assert!(on_lvl > off_lvl + 3.0, "diffraction should carry around corner: {on_lvl:.1} vs {off_lvl:.1}");
    assert!(on_lvl < open_lvl - 2.0, "diffraction must still attenuate vs open sight: {on_lvl:.1} vs {open_lvl:.1}");
    let dulled = (open_high - on_high) - (open_low - on_low);
    assert!(dulled > 3.0, "diffraction should low-pass highs more than lows: {dulled:.1} dB");
    assert!(on_right > 1.2 && on_lag >= 5, "apparent direction must shift right toward +Z edge: right={on_right:.2} dB lag={on_lag}");

    // Mirror wall so the open corner is on the LEFT (-Z): apparent direction flips LEFT!
    let mut left_corner = Physics::default();
    wall(&mut left_corner, "corner-wall", [5., 1.5, -0.5], [0.4, 3.0, 3.0], 1);
    let mut bank_left = make_bank(true);
    let (_, _, _, left_right, left_lag, _, left_diff, _) = measure_run(&mut bank_left, &left_corner);
    let ldp = left_diff.expect("expected left-corner diffraction");
    assert!(ldp.edge[2] < -3.5, "expected edge near -Z corner, got {:?}", ldp.edge);
    assert!(left_right < -1.2 && left_lag <= -5, "apparent direction must flip left toward -Z edge: right={left_right:.2} dB lag={left_lag}");

    // Continuous source walking from clear sight around the corner stays click-free.
    let mut walk_req: Request = serde_json::from_value(json!({
        "samples": 48000,
        "listeners": [{"sample": 0, "eye": [1, 1.5, -1.5], "target": [2, 1.5, -1.5]}],
        "events": [
            {"sample": 0, "cue": "tone", "instance": "w", "at": [9, 1.5, 2.5], "velocity": [0, 0, -5]},
            {"sample": 46000, "stop": "w"}
        ]
    }))
    .unwrap();
    let mut walk_bank = make_bank(true);
    let mut probe = Probe::new(&walk_bank, &walk_req).unwrap().unwrap();
    for tick in 0..60u32 {
        probe.tick(u64::from(tick) * u64::from(TICK), [1., 1.5, -1.5], &right_corner, &terrain).unwrap();
    }
    probe.finish(&mut walk_req);
    assert!(walk_req.acoustics.iter().any(|a| a.diffraction.is_some()));
    let walk_mix = render(&mut walk_bank, &walk_req).unwrap();
    let mono: Vec<f32> = walk_mix.frames[1000..44000]
        .iter()
        .map(|f| (f.x + f.y) * 0.5)
        .collect();
    let peak = mono.iter().fold(0f32, |m, v| m.max(v.abs()));
    let max_step = mono.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
    assert!(peak > 0.02 && max_step < peak * 0.12, "corner walk click: step={max_step} peak={peak}");
}

#[test]
fn live_probe_operates_past_u32_sample_clock_boundary() {
    let mut bank = tone_bank(json!({"occlusion":{"rays":1,"budget":4,"default":{"transmission":0.25,"lowpass":800}}}));
    bank.clip("hiss").unwrap();
    let mut physics = Physics::default();
    wall(&mut physics, "slab", [5., 1., 0.], [0.2, 3., 3.], 1);
    let terrain = void();
    let mut probe = Probe::live(&bank).unwrap();
    let eye = [0., 1., 0.];
    // Start well past the old 24.85-hour u32::MAX sample wraparound (~28.9 hours).
    let origin: u64 = 5_000_000_000;
    let trigger = |v: Value| serde_json::from_value::<Trigger>(v).unwrap();
    assert!(probe.track(&bank, "a", &trigger(json!({"cue": "hiss", "at": [10, 1, 0]})), origin));
    assert!(probe.track(&bank, "engine", &trigger(json!({"cue": "hum", "at": [10, 1, 8], "velocity": [0, 0, -240]})), origin));
    probe.tick(origin, eye, &physics, &terrain).unwrap();
    let rows = probe.drain(origin);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.sample == Some(origin)));
    assert_eq!(rows.iter().find(|r| r.voice == "a").unwrap().transmission, 0.25);
    assert_eq!(rows.iter().find(|r| r.voice == "engine").unwrap().transmission, 1.0);
    // Moving and halting past u32::MAX preserves exact 64-bit timestamps and cleans up voices cleanly.
    let later = origin + 2 * u64::from(TICK);
    probe.moved("engine", Some([10., 1., 0.]), [0.; 3], later);
    probe.tick(later, eye, &physics, &terrain).unwrap();
    let rows = probe.drain(later);
    assert_eq!(rows.iter().find(|r| r.voice == "engine").unwrap().transmission, 0.25);
    probe.halt("engine", later);
    assert_eq!(probe.following(), 2);
    let after_release = later + 140 * u64::from(TICK);
    let _ = probe.drain(after_release);
    assert_eq!(probe.following(), 0);
}

/// A clinic whose zone and door are given in the space of its entity, and a
/// fixed station 200 m away.
fn clinic(tied: bool, spatial: bool) -> Value {
    let mut zone = json!({"id":"clinic","entity":"clinic-7","center":[0,1.5,0],"halfExtents":[4,1.5,3],"fade":1,"send":0.4,"room":0.7,"damping":0.3,"wall":0.2});
    if !tied {
        zone.as_object_mut().unwrap().remove("entity");
    }
    let mut mix = json!({"zones":[zone,
        {"id":"station","center":[-200,1.5,0],"halfExtents":[4,1.5,3],"fade":1,"send":0.4}]});
    if spatial {
        mix["spatial"] = json!({"distance":{"model":"inverse","min":1,"max":300,"rolloff":1},"occlusion":{"enabled":false},
            "portals":[{"id":"door","zones":["clinic"],"center":[4,1.5,0],"halfExtents":[0.3,1.5,0.6]}]});
    }
    json!({"graphs":{"clap":{"duration":0.05,"gain":0.9,"nodes":[{"id":"n","type":"noise","seed":8}]}},"graphMix":mix})
}
/// Root mean square of both channels over a range of ticks.
fn heard(mix: &Mix, from: usize, to: usize) -> f32 {
    let part = &mix.frames[from * TICK as usize..to * TICK as usize];
    (part.iter().map(|v| v.length_squared()).sum::<f32>() / part.len() as f32).sqrt()
}
fn play(audio: &Value, request: Value) -> Mix {
    render(&mut Bank::compile(audio).unwrap(), &serde_json::from_value(request).unwrap()).unwrap()
}
const TURN: [f32; 4] = [0., 0.38268343, 0., 0.9238795];
/// A point of the clinic's own space, in a world where it stands turned.
fn site(p: [f32; 3], at: [f32; 3]) -> [f32; 3] {
    (Vec3::from(at) + glam::Quat::from_array(TURN).normalize() * Vec3::from(p)).to_array()
}

#[test]
fn a_tied_zone_is_the_fixed_zone_wherever_its_entity_stands() {
    let (inside, door, outside) = ([1., 1.6, 1.], [4.3, 1.6, 0.], [9., 1.6, 0.]);
    for spatial in [false, true] {
        for (source, ear) in [(inside, inside), (inside, door), (inside, outside), (outside, inside), (outside, outside), (door, door)] {
            let source = [source[0] - 0.5, source[1], source[2] - 1.];
            let take = |tied: bool, at: Option<[f32; 3]>| {
                let put = |p| at.map_or(p, |at| site(p, at));
                let mut request = json!({"samples":48000,"loops":false,"events":[{"cue":"clap","tick":3}],
                    "listeners":[{"eye":put(ear),"target":put([ear[0], ear[1], ear[2] - 5.])}]});
                if spatial {
                    request["events"][0]["at"] = json!(put(source));
                }
                if tied {
                    let pose = at.map_or(json!({"zone":"clinic","at":[0,0,0]}), |at| json!({"zone":"clinic","at":at,"rotation":TURN}));
                    request["rooms"] = json!([{"tick":0,"rooms":[pose]}]);
                }
                play(&clinic(tied, spatial), request)
            };
            let fixed = take(false, None);
            for at in [None, Some([731., 12., -903.])] {
                let moved = take(true, at);
                let apart = fixed.frames.iter().zip(&moved.frames).map(|(a, b)| (*a - *b).length()).fold(0., f32::max);
                // Coordinates near 1000 m hold a tenth of a millimetre.
                assert!(apart < 2e-3, "{spatial} {source:?} {ear:?} {at:?}: {apart}");
                let (a, b) = (heard(&fixed, 12, 40), heard(&moved, 12, 40));
                assert!((a - b).abs() <= 1e-3 * a.max(1e-6), "{spatial} {source:?} {ear:?} {at:?}: tail {a} {b}");
            }
        }
    }
}

#[test]
fn a_room_that_is_away_leaves_the_fixed_zones_and_every_dry_sound_alone() {
    for spatial in [false, true] {
        for eye in [[-200., 1.6, 0.], [1., 1.6, 1.]] {
            let request = json!({"samples":48000,"loops":false,"listeners":[{"eye":eye,"target":[eye[0],1.6,-9]},
                {"tick":40,"eye":[eye[0]+6.,1.6,0],"target":[eye[0],1.6,-9]}],
                "events":[{"cue":"clap","tick":2,"at":[eye[0]+1.,1.6,-2]},{"cue":"clap","tick":20}]});
            let with = play(&clinic(true, spatial), request.clone());
            let mut alone = clinic(true, spatial);
            alone["graphMix"]["zones"].as_array_mut().unwrap().remove(0);
            if spatial {
                alone["graphMix"]["spatial"].as_object_mut().unwrap().remove("portals");
            }
            assert_eq!(with.report.digest, play(&alone, request).report.digest, "{spatial} {eye:?}");
        }
    }
}

#[test]
fn a_tail_outlives_its_room_and_a_frame_shift() {
    let inside = [1., 1.6, 1.];
    for (spatial, ear) in [(false, inside), (true, inside), (true, [7., 1.6, 0.])] {
        // `gone` is the tick the room starts to leave in, over the 15 ticks a tracker takes.
        let take = |gone: Option<u32>, shift: bool, claps: Value| {
            let mut rooms = vec![json!({"tick":0,"rooms":[{"zone":"clinic","at":[0,0,0]}]})];
            let mut listeners = vec![json!({"eye":ear,"target":[ear[0],1.6,-9]})];
            for n in 0..if gone.is_some() { 15 } else { 0 } {
                let level = 1. - (n + 1) as f32 / 15.;
                let left = if level > 1e-4 { json!([{"zone":"clinic","at":[0,0,0],"level":level}]) } else { json!([]) };
                rooms.push(json!({"tick":gone.unwrap() + n,"rooms":left}));
            }
            if shift {
                rooms.push(json!({"tick":8,"rooms":[{"zone":"clinic","at":[-512,0,512]}]}));
                listeners.push(json!({"tick":8,"cut":true,"eye":[ear[0]-512.,1.6,ear[2]+512.],"target":[ear[0]-512.,1.6,503]}));
            }
            play(&clinic(true, spatial), json!({"samples":96000,"loops":false,"events":claps,"rooms":rooms,"listeners":listeners}))
        };
        let clap = |tick: u32| if spatial { json!({"cue":"clap","tick":tick,"at":[0.5,1.6,0]}) } else { json!({"cue":"clap","tick":tick}) };
        let stays = take(None, false, json!([clap(1)]));
        let tail = heard(&stays, 24, 60);
        assert!(tail > 1e-4 && heard(&stays, 24, 30) > heard(&stays, 60, 66), "{spatial} {ear:?}: {tail}");
        // Unloaded, or moved to another frame, while only the tail sounds.
        let leaves = take(Some(8), false, json!([clap(1)]));
        assert!((heard(&leaves, 24, 60) / tail - 1.).abs() < 0.01, "{spatial} {ear:?}: {} {tail}", heard(&leaves, 24, 60));
        let shifted = take(None, true, json!([clap(1)]));
        assert!((heard(&shifted, 24, 60) / tail - 1.).abs() < 0.01, "{spatial} {ear:?}: {} {tail}", heard(&shifted, 24, 60));
        // Tick 8 lies within a control block. The mix doesn't notice it.
        let apart = stays.frames.iter().zip(&shifted.frames).map(|(a, b)| (*a - *b).length()).fold(0., f32::max);
        assert!(apart < tail * 0.02, "{spatial} {ear:?}: {apart} {tail}");
        // No step at the moment of either.
        let step = |m: &Mix| m.frames[7 * 800..].windows(2).map(|w| (w[1] - w[0]).length()).fold(0., f32::max);
        assert!(step(&leaves) <= step(&stays) * 1.05 && step(&shifted) <= step(&stays) * 1.05, "{} {} {}", step(&leaves), step(&shifted), step(&stays));
        // A clap after the room has gone has no tail. One on the way out has part of it.
        let late = take(Some(8), false, json!([clap(40)]));
        assert!(heard(&late, 63, 99) < tail * 1e-3, "{spatial} {ear:?}: {}", heard(&late, 63, 99));
        let half = take(Some(8), false, json!([clap(15)]));
        let whole = take(None, false, json!([clap(15)]));
        let part = heard(&half, 38, 74) / heard(&whole, 38, 74);
        assert!((0.2..0.8).contains(&part), "{spatial} {ear:?}: {part}");
    }
}

#[test]
fn a_live_listener_jumps_with_the_rooms_when_the_frame_shifts() {
    let mut bank = Bank::compile(&clinic(true, true)).unwrap();
    bank.clip("clap").unwrap();
    // `rooms` comes before or after the listener of its sample.
    let play = |shift: Option<usize>, cut: bool, first: bool| {
        let mut live = Stream::new(&bank);
        let mut out = vec![];
        for tick in 0..60usize {
            let sample = tick * TICK as usize;
            let by = if shift.is_some_and(|t| tick >= t) { [-512., 0., 256.] } else { [0.; 3] };
            let put = |p: [f32; 3]| (Vec3::from(p) + Vec3::from(by)).to_array();
            let mut rows = vec![json!({"sample":sample,"listener":{"eye":put([1.,1.6,1.]),"target":put([1.,1.6,-9.])}})];
            if tick == 0 || shift == Some(tick) {
                let row = json!({"sample":sample,"cut":cut && tick > 0,"rooms":[{"zone":"clinic","at":by}]});
                rows.insert(usize::from(!first), row)
            }
            if tick == 1 {
                rows.push(json!({"sample":sample,"cue":"clap","at":[0.5,1.6,0]}))
            }
            live.schedule(&serde_json::from_value::<Vec<StreamEvent>>(json!(rows)).unwrap()).unwrap();
            out.extend(live.render(TICK as usize, false).unwrap())
        }
        out
    };
    let level = |v: &[f32]| (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt();
    let still = play(None, false, true);
    let part = 2 * TICK as usize * 12..2 * TICK as usize * 14;
    assert!(level(&still[part.clone()]) > 1e-4);
    let apart = |other: Vec<f32>| {
        let d: Vec<f32> = still.iter().zip(&other).map(|(a, b)| a - b).collect();
        level(&d[part.clone()]) / level(&still[part.clone()])
    };
    for first in [true, false] {
        let (jumps, glides) = (apart(play(Some(12), true, first)), apart(play(Some(12), false, first)));
        assert!(jumps < 0.1 && glides > 0.3, "{first}: {jumps} {glides}");
    }
}

#[test]
fn occlusion_probe_traces_up_to_64_rays_without_disc_panic() {
    let config: Occlusion = serde_json::from_value(json!({
        "rays": 32,
        "radius": 0.5,
        "budget": 10000
    }))
    .unwrap();
    config.validate().unwrap();
    let physics = crate::Physics::new(crate::PhysicsConfig::default()).unwrap();
    let terrain = crate::Terrain::default();
    let mut tracer = Tracer::new(&physics, &terrain, &config);
    let obs = tracer.path(glam::vec3(0., 2., 0.), glam::vec3(0., 2., -10.), 32).unwrap();
    assert_eq!(tracer.rays, 32);
    assert_eq!(obs, Obstruction::CLEAR);
}
