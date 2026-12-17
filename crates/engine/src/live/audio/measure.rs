//! Bounded same-axis visual evidence from the captured float samples.
use super::*;
mod labels;
use std::f64::consts::{PI, TAU};

const N: usize = 1024;
const BINS: usize = N / 2;
const WIDTH: usize = 768;
const HEIGHT: usize = 384;
const FLOOR: f64 = -96.;

fn db(power: f64) -> Option<f64> {
    if power > 0. {
        Some(10. * power.log10())
    } else {
        None
    }
}

// High shelf and high pass in the captured sample rate. Keep the loudness
// label explicit about the ungated interval, including any silent lead-in.
struct Section {
    b: [f64; 3],
    a: [f64; 2],
    d: [f64; 2],
}
impl Section {
    fn shelf(rate: f64) -> Self {
        let k = (PI * 1681.974450955533 / rate).tan();
        let u = k / 0.7071752369554196;
        let h = 10f64.powf(3.999843853973347 / 20.);
        let m = h.powf(0.4996667741545416);
        let g = 1. / (1. + u + k * k);
        Self {
            b: [
                (h + m * u + k * k) * g,
                2. * (k * k - h) * g,
                (h - m * u + k * k) * g,
            ],
            a: [2. * (k * k - 1.) * g, (1. - u + k * k) * g],
            d: [0.; 2],
        }
    }
    fn highpass(rate: f64) -> Self {
        let k = (PI * 38.13547087602444 / rate).tan();
        let u = k / 0.5003270373238773;
        let g = 1. / (1. + u + k * k);
        Self {
            b: [1., -2., 1.],
            a: [2. * (k * k - 1.) * g, (1. - u + k * k) * g],
            d: [0.; 2],
        }
    }
    fn tick(&mut self, x: f64) -> f64 {
        let y = x * self.b[0] + self.d[0];
        self.d = [
            x * self.b[1] + self.d[1] - self.a[0] * y,
            x * self.b[2] - self.a[1] * y,
        ];
        y
    }
}

fn wav(pcm: &[[f64; 2]], rate: u32) -> Vec<u8> {
    let n = pcm.len() as u32 * 4;
    let mut out = Vec::with_capacity(n as usize + 44);
    out.extend(b"RIFF");
    out.extend((n + 36).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * 4).to_le_bytes());
    out.extend(4u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(n.to_le_bytes());
    for x in pcm.iter().flatten() {
        let v = (x * 32768.).round().clamp(-32768., 32767.) as i16;
        out.extend(v.to_le_bytes());
    }
    out
}

fn fft(signal: &mut [[f64; 2]; N], table: &[[f64; 2]; BINS]) {
    let mut size = 2;
    while size <= N {
        let half = size / 2;
        for block in signal.chunks_exact_mut(size) {
            for j in 0..half {
                let [wr, wi] = table[j * (N / size)];
                let [r, i] = block[half + j];
                let (u, v) = (r * wr - i * wi, r * wi + i * wr);
                let [a, b] = block[j];
                block[j] = [a + u, b + v];
                block[j + half] = [a - u, b - v];
            }
        }
        size *= 2;
    }
}

// Two real transforms in one complex pass. Averaging both frequency signs
// keeps anti-phase stereo content in the measurement.
fn window(pcm: &[[f64; 2]], center: usize, table: &[[f64; 2]; BINS]) -> [f64; BINS] {
    let mut buf = [[0.; 2]; N];
    for i in 0..N {
        if center + i < BINS {
            continue;
        }
        let Some([l, r]) = pcm.get(center + i - BINS) else {
            break;
        };
        let h = if i == BINS {
            1.
        } else {
            0.5 - 0.5 * table[i.min(N - i)][0]
        };
        buf[i.reverse_bits() >> (usize::BITS - N.ilog2())] = [l * h, r * h];
    }
    fft(&mut buf, table);
    let power = |i: usize| buf[i][0].powi(2) + buf[i][1].powi(2);
    std::array::from_fn(|k| {
        let factor = if k == 0 { 0.5 } else { 1. };
        (power(k) + power((N - k) % N)) * factor * factor * 4. / (N * N) as f64
    })
}

fn color(x: f64) -> [u8; 3] {
    const STOPS: [[f64; 3]; 5] = [
        [9., 16., 31.],
        [27., 41., 86.],
        [32., 145., 168.],
        [251., 193., 88.],
        [255., 250., 212.],
    ];
    let f = 4. * x.clamp(0., 1.);
    let i = (f as usize).min(3);
    std::array::from_fn(|c| {
        (STOPS[i][c] + (STOPS[i + 1][c] - STOPS[i][c]) * (f - i as f64)).round() as u8
    })
}

fn inspect(pcm: &[[f64; 2]], rate: u32) -> Result<(Value, Vec<u8>)> {
    const SPECTRAL: usize = 208;
    let top = (rate as f64 * 0.5).min(20000.);
    let bottom = 40.;
    let freq = |y: usize| bottom * f64::powf(top / bottom, y as f64 / (SPECTRAL - 1) as f64);
    let max_bin = |f: f64| ((f * N as f64 / (rate as f64)).round() as usize).clamp(1, BINS - 1);
    let mut image = vec![0; WIDTH * HEIGHT * 3];
    let table = std::array::from_fn(|i| {
        let phase = TAU * i as f64 / N as f64;
        [phase.cos(), -phase.sin()]
    });
    let mut average = [0.; BINS];
    let bins: [usize; SPECTRAL] = std::array::from_fn(|y| max_bin(freq(y)));
    let mut pixel = |x: usize, y: usize, rgb: [u8; 3]| {
        let base = (y * WIDTH + x) * 3;
        image[base..base + 3].copy_from_slice(&rgb);
    };
    for x in 0..WIDTH {
        let start = x * pcm.len() / WIDTH;
        let end = ((x + 1) * pcm.len()).div_ceil(WIDTH);
        let spectrum = window(pcm, (start + end) / 2, &table);
        for (avg, amplitude) in average.iter_mut().zip(spectrum) {
            *avg += amplitude / WIDTH as f64
        }
        for y in 0..SPECTRAL {
            let first = bins[y];
            let last = bins[(y + 1).min(SPECTRAL - 1)].max(first + 1);
            let value = spectrum[first..last].iter().copied().fold(0., f64::max);
            let unit = (db(value).unwrap_or(FLOOR) - FLOOR) / -FLOOR;
            pixel(x, HEIGHT - 1 - y, color(unit));
        }
        for c in 0..2 {
            let mut lo = 1f64;
            let mut hi = -1f64;
            for row in &pcm[start..end] {
                lo = lo.min(row[c]);
                hi = hi.max(row[c]);
            }
            let ymid = 44 + c * 88;
            let y = |amp: f64| (ymid as f64 - amp.clamp(-1., 1.) * 38.).round() as usize;
            for j in c * 88..(c + 1) * 88 {
                pixel(
                    x,
                    j,
                    if j == ymid {
                        [93, 119, 143]
                    } else if x % 96 == 0 {
                        [31, 49, 74]
                    } else {
                        [11, 21, 36]
                    },
                );
            }
            let tint = if lo <= -1. || hi >= 1. {
                [255, 102, 95]
            } else if c == 0 {
                [108, 226, 201]
            } else {
                [104, 184, 254]
            };
            for y in y(hi)..=y(lo) {
                pixel(x, y, tint)
            }
        }
    }
    let bins_hz = rate as f64 / N as f64;
    let k = (1..BINS)
        .max_by(|a, b| average[*a].total_cmp(&average[*b]))
        .unwrap();
    let peak = (average[k] > 1e-14).then_some(k as f64 * bins_hz);
    let bands=(0..24).map(|i|{
        let edge=|j:u32|bottom*f64::powf(top/bottom,j as f64/24.);
        let (f,g)=(edge(i),edge(i+1));
        let mut power:Option<f64>=None;
        for (n,&value)in average.iter().enumerate().skip(1){
            let hz=n as f64*bins_hz;
            if hz>=f && hz<g {power=Some(power.unwrap_or(0.).max(value))}
        }
        json!({"rangeHz":[f,g],"available":power.is_some(),"strongestBinDbfs":power.and_then(db)})
    }).collect::<Vec<_>>();
    let (axes, png) = labels::finish(&image, pcm.len(), rate, bottom, top)?;
    Ok((
        json!({"axes":axes,"spectrum":{"resolutionHz":bins_hz,
        "dominantBinHz":peak,"bands":bands}}),
        png,
    ))
}

pub(super) fn analyze(bytes: &[u8], rate: u32) -> Result<(Value, Vec<u8>, Vec<u8>)> {
    let started = Instant::now();
    ensure!(
        bytes.len() % 8 == 0 && !bytes.is_empty(),
        "invalid stereo PCM"
    );
    let mut shelf: [Section; 2] = std::array::from_fn(|_| Section::shelf(rate as f64));
    let mut high: [Section; 2] = std::array::from_fn(|_| Section::highpass(rate as f64));
    let mut peaks = [0f64; 2];
    let mut sums = [0.; 2];
    let mut clipped = [0u32; 2];
    let mut weight = 0.;
    let mut pcm = Vec::with_capacity(bytes.len() / 8);
    for pair in bytes.chunks_exact(8) {
        let mut frame = [0.; 2];
        for (c, chunk) in pair.chunks_exact(4).enumerate() {
            let v = f32::from_le_bytes(chunk.try_into().unwrap()) as f64;
            ensure!(v.is_finite(), "non-finite live audio sample");
            peaks[c] = peaks[c].max(v.abs());
            sums[c] += v * v;
            if v.abs() >= 1. {
                clipped[c] += 1
            }
            weight += high[c].tick(shelf[c].tick(v)).powi(2);
            frame[c] = v;
        }
        pcm.push(frame)
    }
    let n = pcm.len() as f64;
    let (mut report, visual) = inspect(&pcm, rate)?;
    let wave = wav(&pcm, rate);
    let peak = peaks[0].max(peaks[1]);
    report["levels"] = json!({
        "frames":pcm.len(),"seconds":n/rate as f64,"samplePeak":peak,"peakByChannel":peaks,
        "peakDbfs":db(peak*peak),"atOrAboveFullScale":clipped,
        "rmsDbfs":db((sums[0]+sums[1])/(2.*n)),
        "rmsDbfsByChannel":sums.map(|s|db(s/n)),
        "loudnessLkfs":db(weight/n).map(|v|v-0.691),
        "loudnessWindow":"full captured interval, K-weighted stereo sum, ungated",
        "zeroEnergy":"null logarithmic readings indicate silence"});
    report["analysisMs"] = json!(started.elapsed().as_secs_f64() * 1000.);
    Ok((report, wave, visual))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn antiphase_sine_preserves_spectrum_and_clock() {
        let mut samples = vec![];
        for k in 0..48000 {
            let x = (0.5 * (TAU * 1000. * k as f64 / 48000.).sin()) as f32;
            samples.extend(x.to_le_bytes());
            samples.extend((-x).to_le_bytes());
        }
        let (r, w, p) = analyze(&samples, 48000).unwrap();
        assert!((r["levels"]["rmsDbfs"].as_f64().unwrap() + 9.03).abs() < 0.01);
        assert!((r["levels"]["loudnessLkfs"].as_f64().unwrap() + 6.02).abs() < 0.15);
        assert!((r["spectrum"]["dominantBinHz"].as_f64().unwrap() - 1000.).abs() < 24.);
        assert_eq!(w.len(), 44 + 192000);
        assert!(p.starts_with(b"\x89PNG"));
        assert_eq!(
            r["axes"]["size"][0],
            u32::from_be_bytes(p[16..20].try_into().unwrap())
        );
        assert_eq!(
            r["axes"]["size"][1],
            u32::from_be_bytes(p[20..24].try_into().unwrap())
        );
        assert_eq!(r["axes"]["xSeconds"], json!([0., 1.]));
        assert!(analyze(&f64::NAN.to_le_bytes(), 44100).is_err());
    }
}
