//! Compare the decoded stereo waveform to the actual master. Matching
//! container timestamps alone would not catch a delayed or empty soundtrack.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::path::Path;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

type Stereo = [i16; 2];
const BLOCK: usize = 2048;

fn energy(samples: &[Stereo]) -> f64 {
    samples
        .iter()
        .map(|&[l, r]| f64::from(l).powi(2) + f64::from(r).powi(2))
        .sum()
}
fn read_frames(reader: &mut impl Read, n: usize) -> Result<Vec<Stereo>> {
    let mut bytes = vec![0; 4 * n];
    reader.read_exact(&mut bytes)?;
    Ok(bytes
        .chunks_exact(4)
        .map(|b| {
            [
                i16::from_le_bytes([b[0], b[1]]),
                i16::from_le_bytes([b[2], b[3]]),
            ]
        })
        .collect())
}

/// Return signed decoder delay in samples per channel and normalized stereo
/// correlation. Prefer the smaller lag when a periodic signal is ambiguous.
fn best_window(source: &[Stereo], candidate: &[Stereo], origin: usize) -> (i32, f64, f64, f64) {
    let x = energy(source);
    let mut prefix = Vec::with_capacity(candidate.len() + 1);
    prefix.push(0.);
    for [l, r] in candidate {
        prefix.push(prefix.last().unwrap() + f64::from(*l).powi(2) + f64::from(*r).powi(2));
    }
    let score = |k: usize| -> (f64, f64) {
        let y = prefix[k + source.len()] - prefix[k];
        if x <= 0. || y <= 0. {
            return (0., 0.);
        }
        let dot: i64 = source
            .iter()
            .zip(&candidate[k..])
            .map(|(a, b)| i64::from(a[0]) * i64::from(b[0]) + i64::from(a[1]) * i64::from(b[1]))
            .sum();
        ((dot as f64 / (x * y).sqrt()).clamp(-1., 1.), y / x)
    };
    let (zero, level) = score(origin);
    let mut best = (0i32, zero, level);
    if zero < 0.999999 {
        for k in 0..=candidate.len() - source.len() {
            let shift = k as i32 - origin as i32;
            let (coefficient, power) = score(k);
            if coefficient > best.1 + 1e-5
                || (coefficient - best.1).abs() <= 1e-5 && shift.abs() < best.0.abs()
            {
                best = (shift, coefficient, power)
            }
        }
    }
    (best.0, best.1, zero, best.2)
}
pub(super) fn compare(
    wav: &Path,
    raw: &Path,
    expected: u64,
    decoded: u64,
    frame: u32,
) -> Result<Value> {
    let mut source = File::open(wav)?;
    let mut movie = File::open(raw)?;
    ensure!(
        source.metadata()?.len() == 44 + 4 * expected && movie.metadata()?.len() == 4 * decoded,
        "audio comparison needs stereo PCM16"
    );
    let length = expected.min(decoded) as usize;
    ensure!(length > 0, "cannot compare an empty track");
    source.seek(SeekFrom::Start(44))?;
    let count = length.div_ceil(48000).min(12);
    let radius = (frame as usize * 2).clamp(512, 4096);
    let mut rows = Vec::new();
    let mut peak = 0;
    let mut weakest = 1.0_f64;
    let mut quiet = 0;
    for n in 0..count {
        let mut i = n * length / count;
        let end = (n + 1) * length / count;
        let mut chosen = (i, 0., Vec::new());
        while i < end {
            let samples = read_frames(&mut source, BLOCK.min(end - i))?;
            let strength = energy(&samples);
            if chosen.2.is_empty() || strength > chosen.1 {
                chosen = (i, strength, samples);
            }
            i += BLOCK.min(end - i);
        }
        let (index, strength, window) = chosen;
        let rms = (strength / (2 * window.len()) as f64).sqrt();
        let offset = index.saturating_sub(radius);
        let bound = (index + window.len() + radius).min(decoded as usize);
        movie.seek(SeekFrom::Start(4 * offset as u64))?;
        let excerpt = read_frames(&mut movie, bound - offset)?;
        if rms < 8. {
            quiet += 1;
            let first = index - offset;
            let rms =
                (energy(&excerpt[first..first + window.len()]) / (2 * window.len()) as f64).sqrt();
            ensure!(rms < 500., "unexpected signal in silent delivery");
            continue;
        }
        let (lag, correlation, zero, relative) = best_window(&window, &excerpt, index - offset);
        ensure!(
            relative > 1e-6 || rms < 64.,
            "decoded soundtrack is silent at sample {index}"
        );
        ensure!(
            lag.unsigned_abs() <= frame || correlation < 0.8 || correlation - zero < 0.05,
            "decoded waveform delayed by {lag} samples at {index}, exceeding a video frame"
        );
        weakest = weakest.min(correlation);
        peak = peak.max(lag.unsigned_abs());
        rows.push(json!({"sample":index,"length":window.len(),"offsetSamples":lag,
            "correlation":correlation,"atZero":zero,"relativePower":relative,"referenceDbFs":20.*(rms/32768.).log10()}));
    }
    Ok(
        json!({"status":if rows.is_empty(){"quiet"}else if weakest<0.8{"lowConfidence"}else{"compared"},
        "method":"normalized stereo cross-correlation on energetic PCM windows",
        "toleranceSamples":frame,"searchRadiusSamples":radius,"sampleRate":48000,"quietIntervals":quiet,
        "peakOffsetSamples":(!rows.is_empty()).then_some(peak),"minimumCorrelation":(!rows.is_empty()).then_some(weakest),
        "anchors":rows}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_delay_is_measured_after_level_changes() {
        let source = (0..1024)
            .map(|i| [world::mix(i) as i16, world::mix(i + 77) as i16])
            .collect::<Vec<_>>();
        for lag in [-81, 0, 94] {
            let mut shifted = vec![[0, 0]; 1408];
            for (i, frame) in source.iter().enumerate() {
                shifted[(i as i32 + 192 + lag) as usize] = [frame[0] / 2, frame[1] / 2];
            }
            let (found, score, _, power) = best_window(&source, &shifted, 192);
            assert_eq!(found, lag);
            assert!(score > 0.9999 && (power - 0.25).abs() < 0.001);
        }
    }
}
