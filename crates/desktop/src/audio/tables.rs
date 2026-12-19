//! The built-in cue presets, ambient textures and scores of `web/audio.mjs`,
//! value for value.
#[derive(Clone, Copy)]
pub struct Layer {
    pub wave: &'static str,
    pub hz: f64,
    pub end: f64,
    pub duration: f64,
    pub gain: f64,
    pub start: f64,
    pub attack: f64,
    pub pan: f64,
    pub q: f64,
}
const fn tone(wave: &'static str, hz: f64, end: f64, duration: f64, gain: f64, start: f64, attack: f64, pan: f64) -> Layer {
    Layer { wave, hz, end, duration, gain, start, attack, pan, q: 1. }
}
pub const fn sine(hz: f64, end: f64, duration: f64, gain: f64, start: f64, attack: f64, pan: f64) -> Layer {
    tone("sine", hz, end, duration, gain, start, attack, pan)
}
pub const fn tri(hz: f64, end: f64, duration: f64, gain: f64, start: f64, attack: f64, pan: f64) -> Layer {
    tone("triangle", hz, end, duration, gain, start, attack, pan)
}
pub const fn air(hz: f64, end: f64, duration: f64, gain: f64, start: f64, q: f64, attack: f64) -> Layer {
    Layer { wave: "noise", hz, end, duration, gain, start, attack, pan: 0., q }
}
// Short forms with the page's defaults: start 0, attack 5 ms (3 ms for
// noise), centre pan, Q 0.95.
const fn s(hz: f64, end: f64, duration: f64, gain: f64) -> Layer {
    sine(hz, end, duration, gain, 0., 0.005, 0.)
}
const fn s2(hz: f64, end: f64, duration: f64, gain: f64, start: f64) -> Layer {
    sine(hz, end, duration, gain, start, 0.005, 0.)
}
const fn s3(hz: f64, end: f64, duration: f64, gain: f64, start: f64, attack: f64) -> Layer {
    sine(hz, end, duration, gain, start, attack, 0.)
}
const fn t(hz: f64, end: f64, duration: f64, gain: f64) -> Layer {
    tri(hz, end, duration, gain, 0., 0.005, 0.)
}
const fn t2(hz: f64, end: f64, duration: f64, gain: f64, start: f64) -> Layer {
    tri(hz, end, duration, gain, start, 0.005, 0.)
}
const fn t3(hz: f64, end: f64, duration: f64, gain: f64, start: f64, attack: f64) -> Layer {
    tri(hz, end, duration, gain, start, attack, 0.)
}
const fn a(hz: f64, end: f64, duration: f64, gain: f64) -> Layer {
    air(hz, end, duration, gain, 0., 0.95, 0.003)
}
const fn a2(hz: f64, end: f64, duration: f64, gain: f64, start: f64) -> Layer {
    air(hz, end, duration, gain, start, 0.95, 0.003)
}
const fn a3(hz: f64, end: f64, duration: f64, gain: f64, start: f64, q: f64) -> Layer {
    air(hz, end, duration, gain, start, q, 0.003)
}
const fn a4(hz: f64, end: f64, duration: f64, gain: f64, start: f64, q: f64, attack: f64) -> Layer {
    air(hz, end, duration, gain, start, q, attack)
}

pub fn to_hz(note: f64) -> f64 {
    440. * 2f64.powf((note - 69.) / 12.)
}
pub fn notes(pitches: &[f64], step: f64, power: f64) -> Vec<Layer> {
    pitches
        .iter()
        .enumerate()
        .flat_map(|(i, n)| {
            let f = to_hz(*n);
            let i = i as f64;
            [
                sine(f, f * 0.998, 1.25, power, i * step, 0.008, ((i % 3.) - 1.) * 0.21),
                sine(f * 2.007, f * 2., 0.49, power * 0.27, i * step, 0.013, 0.),
            ]
        })
        .collect()
}

pub fn preset(name: &str) -> Option<Vec<Layer>> {
    Some(match name {
        "zap" => vec![t(928., 91., 0.24, 0.18), s(2050., 222., 0.153, 0.14), a(5200., 440., 0.09, 0.24)],
        "burst" => vec![a(2900., 220., 0.25, 0.5), s(192., 56., 0.27, 0.44), a2(600., 100., 0.4, 0.36, 0.03)],
        "impact" => vec![s(198., 42., 0.34, 0.4), a(374., 183., 0.285, 0.54), a(3120., 690., 0.081, 0.28)],
        "boom" => vec![a(980., 129., 1.52, 0.67), s(104., 27., 1.15, 0.46), a(4260., 230., 0.35, 0.42), a2(346., 110., 1.43, 0.31, 0.186)],
        "boost" => vec![t3(64., 132., 0.86, 0.17, 0., 0.081), s3(123., 246., 0.74, 0.12, 0., 0.13), a4(251., 2330., 1.12, 0.38, 0., 0.72, 0.19)],
        "charge" => vec![t3(126., 620., 0.91, 0.14, 0., 0.45), s3(304., 1230., 0.82, 0.1, 0., 0.31), a4(633., 2360., 0.8, 0.18, 0., 2., 0.43)],
        "shield" => vec![s(670., 310., 0.44, 0.18), s(1000., 344., 0.59, 0.12), a3(1600., 318., 0.27, 0.2, 0., 4.)],
        "warning" => vec![t(675., 617., 0.25, 0.14), t2(675., 617., 0.25, 0.14, 0.24)],
        "beep" => vec![s(748., 785., 0.184, 0.16)],
        "ping" => vec![s(1030., 1030., 0.55, 0.15), s(2055., 2055., 0.2, 0.041)],
        "pickup" => notes(&[76., 81.], 0.07, 0.127),
        "chime" => notes(&[74., 81., 85.], 0.095, 0.17),
        "bell" => vec![s(522., 521., 2.55, 0.18), s(1048., 1048., 1.82, 0.1), s(1422., 1420., 1.05, 0.056), s(2210., 2210., 0.7, 0.03)],
        "score" => notes(&[65., 72., 77., 81.], 0.086, 0.17),
        "win" => notes(&[57., 64., 69., 73., 76.], 0.145, 0.2),
        "lose" => notes(&[55., 51., 48.], 0.23, 0.21),
        "bounce" => vec![s3(181., 93., 0.24, 0.52, 0., 0.002), s(354., 218., 0.155, 0.19), a(1885., 380., 0.109, 0.39), a3(340., 260., 0.17, 0.45, 0.015, 3.4)],
        "swish" => vec![a4(4390., 1630., 0.26, 0.34, 0., 0.86, 0.029), a2(5610., 2206., 0.33, 0.28, 0.078), a2(2240., 990., 0.12, 0.2, 0.153)],
        "rim" => vec![s(496., 491., 0.26, 0.17), s(812., 807., 0.44, 0.1), s(1553., 1551., 0.32, 0.076), a(5200., 2400., 0.082, 0.36)],
        "squeak" => vec![s(1427., 2321., 0.14, 0.108), s2(2192., 1818., 0.126, 0.09, 0.071), a3(3340., 4620., 0.11, 0.14, 0., 3.)],
        "step" => vec![s(124., 49., 0.13, 0.19), a(509., 276., 0.152, 0.32), a2(2188., 993., 0.13, 0.13, 0.042)],
        "breath" => vec![a4(544., 2065., 0.89, 0.19, 0., 0.79, 0.27), a4(1184., 410., 1.14, 0.17, 0.62, 0.64, 0.18)],
        "heartbeat" => vec![s(92., 43., 0.274, 0.33), s2(78., 39., 0.329, 0.32, 0.177), a(278., 115., 0.135, 0.13)],
        "creak" => vec![t3(229., 461., 1.21, 0.095, 0., 0.14), a4(522., 1403., 0.91, 0.16, 0., 7., 0.08), t3(580., 193., 0.81, 0.08, 0.34, 0.048)],
        "door" => vec![a(353., 100., 0.56, 0.34), s(115., 52., 0.467, 0.32), a2(1992., 836., 0.132, 0.26, 0.063)],
        "knock" => vec![s(221., 117., 0.22, 0.29), a(430., 194., 0.164, 0.37), s(887., 616., 0.068, 0.065)],
        "click" => vec![a(3430., 1532., 0.067, 0.168), s(582., 476., 0.091, 0.069)],
        "rumble" => vec![a4(132., 69., 2.69, 0.51, 0., 1.2, 0.48), s3(55., 32., 2.54, 0.24, 0., 0.28), a3(264., 109., 2.29, 0.36, 0.37, 0.35)],
        "whoosh" => vec![a4(1823., 288., 0.43, 0.42, 0., 1.14, 0.11), a4(530., 191., 0.62, 0.32, 0.06, 0.56, 0.112)],
        "rustle" => vec![a(4310., 2100., 0.29, 0.13), a2(3290., 1700., 0.22, 0.14, 0.099), a2(3010., 3890., 0.203, 0.11, 0.178)],
        _ => return None,
    })
}

/// Texture layers are source, centre Hz, gain, pan, movement Hz and depth.
pub type Bed = (&'static str, f64, f64, f64, f64, f64);
pub fn texture(name: &str) -> Option<&'static [Bed]> {
    Some(match name {
        "wind" => &[("noise", 215., 0.24, -0.32, 0.091, 0.54), ("noise", 716., 0.112, 0.42, 0.136, 0.48), ("noise", 1335., 0.034, -0.62, 0.28, 0.28)],
        "rain" => &[("noise", 260., 0.21, -0.18, 0.045, 0.22), ("noise", 1765., 0.137, 0.38, 0.097, 0.22), ("noise", 5414., 0.081, -0.57, 0.21, 0.15)],
        "hum" => &[("sine", 45., 0.093, -0.18, 0.164, 0.012), ("sine", 90.22, 0.048, 0.21, 0.087, 0.009), ("noise", 284., 0.192, 0.04, 0.184, 0.38), ("noise", 947., 0.056, -0.4, 0.23, 0.22)],
        "crowd" => &[("noise", 542., 0.32, -0.48, 0.37, 0.14), ("noise", 784., 0.31, 0.42, 0.62, 0.16), ("noise", 1544., 0.129, -0.16, 1.26, 0.24), ("noise", 2676., 0.056, 0.63, 1.75, 0.27)],
        _ => return None,
    })
}

pub struct Score {
    pub bpm: f64,
    pub roots: &'static [f64],
    pub motif: [Option<f64>; 8],
}
pub fn score(name: &str) -> Option<Score> {
    const N: Option<f64> = None;
    Some(match name {
        "pulse" => Score { bpm: 111., roots: &[38., 34., 41., 36.], motif: [Some(12.), N, Some(19.), Some(24.), N, Some(19.), Some(26.), N] },
        "groove" => Score { bpm: 94., roots: &[41., 43., 38., 36.], motif: [Some(19.), N, Some(22.), N, Some(26.), Some(24.), N, Some(15.)] },
        "cinematic" => Score { bpm: 76., roots: &[38., 34., 41., 36., 38., 41., 43., 36.], motif: [Some(12.), N, Some(19.), N, Some(26.), N, Some(24.), Some(19.)] },
        "tension" => Score { bpm: 58., roots: &[32., 32., 31., 29., 28., 32., 31., 27.], motif: [Some(19.), N, N, N, N, Some(25.), N, N] },
        _ => return None,
    })
}
/// The layers one eighth-note of a built-in score plays.
pub fn score_step(style: &str, beat: u64, tension: f64, transpose: f64) -> Vec<Layer> {
    let Some(Score { roots, motif, .. }) = score(style) else {
        return vec![];
    };
    let (step, bar) = ((beat % 8) as usize, (beat / 8) as usize);
    let root = roots[bar % roots.len()] + transpose;
    let mut out = vec![];
    let soft = style == "cinematic" || style == "tension";
    let (odd, shuffle) = (style == "tension", style == "groove");
    if step == 0 || (!soft && step == 4) {
        let intervals = if odd { [0., 7., 12., 13.] } else { [0., 7., 12., if bar % 4 == 1 { 16. } else { 15. }] };
        for (i, n) in intervals.into_iter().enumerate() {
            let f = to_hz(root + 12. + n);
            let i = i as f64;
            out.push(tri(
                f,
                f * (1. + if i % 2. == 1. { 1. } else { -1. } * 0.003),
                if soft { 5.6 } else { 1.93 },
                0.056 - i * 0.009,
                i * 0.017,
                if soft { 1.1 } else { 0.12 },
                i * 0.34 - 0.5,
            ));
        }
    }
    let p = motif[(step + if bar % 2 == 1 { 4 } else { 0 }) % 8];
    if let Some(p) = p.filter(|_| !odd || bar % 2 == 1 || step == 0) {
        let f = to_hz(root + 12. + p);
        out.push(sine(
            f,
            f,
            if soft { 2.3 } else { 0.84 },
            if odd { 0.035 } else { 0.092 },
            if shuffle && step % 2 == 1 { 0.033 } else { 0. },
            0.012,
            step as f64 * 0.079 - 0.29,
        ));
        out.push(sine(f * 2.003, f * 2., if soft { 1.4 } else { 0.64 }, 0.025, 0., 0.005, -0.32));
    }
    if !soft {
        let kick: &[usize] = if shuffle { &[0, 3, 5] } else { &[0, 4] };
        if kick.contains(&step) || (step == 7 && tension > 0.68) {
            out.extend([s(152., 42., 0.34, 0.32), a(460., 194., 0.123, 0.27)]);
        }
        if [2, 6].contains(&step) {
            out.extend([a(2446., 941., 0.21, 0.21), s(217., 126., 0.172, 0.094)]);
        }
        if step % 2 == 1 || tension > 0.46 {
            out.push(a2(8252., 5817., 0.115, 0.073 + tension * 0.041, if shuffle { 0.026 } else { 0. }));
        }
        if [0, 3, 4, 6].contains(&step) {
            let f = to_hz(root + if step == 6 { 7. } else { 0. });
            out.extend([t(f * 1.01, f, 0.54, 0.113), s(f, f, 0.42, 0.091)]);
        }
    } else if tension > 0.21 && [0, 4].contains(&step) {
        out.extend([s(117., 43., 0.49, 0.24 * tension), a(276., 92., 0.45, 0.25 * tension)]);
    }
    out
}
