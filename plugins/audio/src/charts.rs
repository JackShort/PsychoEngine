//! Fixed-layout comparison charts serialized as plain indexed PNG. All
//! geometry, labels and colours come from the recipe clock and PCM. No
//! embedded scripts, fonts, external resources or private metadata.
use crate::{
    RATE,
    analysis::{FFT, Measurement},
    sound::Clip,
};

const W: usize = 960;
const LEFT: usize = 79;
const PW: usize = 802;
const TOP: usize = 71;
const ROW: usize = 216;
const PH: usize = 162;

const WHITE: u8 = 1;
const MUTED: u8 = 2;
const GRID: u8 = 3;
const PANEL: u8 = 4;
const BEFORE: u8 = 5;
const AFTER: u8 = 6;
const CUE: u8 = 7;
const ZERO: u8 = 8;
const LOOP: u8 = 9;
const CLIP: u8 = 10;

fn palette() -> Vec<u8> {
    let mut pal: Vec<u8> = vec![];
    for rgb in [
        [11, 18, 29],
        [233, 243, 250],
        [145, 168, 190],
        [32, 50, 69],
        [15, 25, 40],
        [241, 174, 103],
        [87, 222, 202],
        [255, 226, 137],
        [58, 84, 106],
        [183, 176, 254],
        [255, 92, 116],
    ] {
        pal.extend_from_slice(&rgb);
    }
    pal.resize(16 * 3, 0);
    let gradient: [[f32; 3]; 7] = [
        [15., 25., 40.],
        [35., 43., 98.],
        [53., 82., 154.],
        [13., 149., 185.],
        [74., 223., 192.],
        [248., 197., 100.],
        [255., 250., 229.],
    ];
    for j in 0..240 {
        let x = (j * 6) as f32 / 239.;
        let i = (x as usize).min(5);
        for k in 0..3 {
            let a = gradient[i][k];
            let b = gradient[i + 1][k];
            pal.push((a + (b - a) * (x - i as f32)).round() as u8);
        }
    }
    pal
}

fn glyph(c: u8) -> [u8; 7] {
    match c {
        b'A' => [14, 17, 17, 31, 17, 17, 17],
        b'B' => [30, 17, 17, 30, 17, 17, 30],
        b'C' => [14, 17, 16, 16, 16, 17, 14],
        b'D' => [30, 17, 17, 17, 17, 17, 30],
        b'E' => [31, 16, 16, 30, 16, 16, 31],
        b'F' => [31, 16, 16, 30, 16, 16, 16],
        b'G' => [14, 17, 16, 23, 17, 17, 14],
        b'H' => [17, 17, 17, 31, 17, 17, 17],
        b'I' => [14, 4, 4, 4, 4, 4, 14],
        b'J' => [7, 2, 2, 2, 2, 18, 12],
        b'K' => [17, 18, 20, 24, 20, 18, 17],
        b'L' => [16, 16, 16, 16, 16, 16, 31],
        b'M' => [17, 27, 21, 21, 17, 17, 17],
        b'N' => [17, 17, 25, 21, 19, 17, 17],
        b'O' => [14, 17, 17, 17, 17, 17, 14],
        b'P' => [30, 17, 17, 30, 16, 16, 16],
        b'Q' => [14, 17, 17, 17, 21, 18, 13],
        b'R' => [30, 17, 17, 30, 20, 18, 17],
        b'S' => [15, 16, 16, 14, 1, 1, 30],
        b'T' => [31, 4, 4, 4, 4, 4, 4],
        b'U' => [17, 17, 17, 17, 17, 17, 14],
        b'V' => [17, 17, 17, 17, 17, 10, 4],
        b'W' => [17, 17, 17, 21, 21, 21, 10],
        b'X' => [17, 17, 10, 4, 10, 17, 17],
        b'Y' => [17, 17, 10, 4, 4, 4, 4],
        b'Z' => [31, 1, 2, 4, 8, 16, 31],
        b'0' => [14, 17, 19, 21, 25, 17, 14],
        b'1' => [4, 12, 4, 4, 4, 4, 14],
        b'2' => [14, 17, 1, 2, 4, 8, 31],
        b'3' => [30, 1, 1, 14, 1, 1, 30],
        b'4' => [2, 6, 10, 18, 31, 2, 2],
        b'5' => [31, 16, 16, 30, 1, 1, 30],
        b'6' => [14, 16, 16, 30, 17, 17, 14],
        b'7' => [31, 1, 2, 4, 8, 8, 8],
        b'8' => [14, 17, 17, 14, 17, 17, 14],
        b'9' => [14, 17, 17, 15, 1, 1, 14],
        b'-' => [0, 0, 0, 14, 0, 0, 0],
        b'+' => [0, 4, 4, 31, 4, 4, 0],
        b'.' => [0, 0, 0, 0, 0, 6, 6],
        b'/' => [1, 1, 2, 4, 8, 16, 16],
        _ => [0; 7],
    }
}

struct Plot {
    pixels: Vec<u8>,
    height: usize,
}

impl Plot {
    fn new(height: usize) -> Self {
        Self {
            pixels: vec![0; W * height],
            height,
        }
    }

    fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: u8) {
        if x >= W {
            return;
        }
        for j in y..(y + h).min(self.height) {
            self.pixels[j * W + x..j * W + (x + w).min(W)].fill(c);
        }
    }

    fn text(&mut self, x: usize, y: usize, size: usize, c: u8, s: &str) {
        for (i, b) in s.bytes().enumerate() {
            for (j, row) in glyph(b).iter().enumerate() {
                for k in 0..5 {
                    if row & (16 >> k) != 0 {
                        self.rect(x + (6 * i + k) * size, y + j * size, size, size, c);
                    }
                }
            }
        }
    }

    fn right(&mut self, x: usize, y: usize, size: usize, c: u8, s: &str) {
        self.text(x.saturating_sub(s.len() * 6 * size), y, size, c, s);
    }
}

const CRC: [u32; 256] = {
    let mut table = [0; 256];
    let mut j = 0;
    while j < 256 {
        let mut q = j as u32;
        let mut b = 0;
        while b < 8 {
            q = if q & 1 == 0 {
                q >> 1
            } else {
                (q >> 1) ^ 0xedb88320
            };
            b += 1;
        }
        table[j] = q;
        j += 1;
    }
    table
};

fn chunk(png: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
    png.extend_from_slice(&(body.len() as u32).to_be_bytes());
    png.extend_from_slice(tag);
    png.extend_from_slice(body);
    let mut rem = !0u32;
    for v in tag.iter().chain(body) {
        rem = CRC[((rem as u8) ^ v) as usize] ^ (rem >> 8);
    }
    png.extend_from_slice(&(!rem).to_be_bytes());
}

fn png(plot: Plot) -> Vec<u8> {
    let mut out = Vec::with_capacity(plot.pixels.len() + 4096);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut header = vec![];
    header.extend_from_slice(&(W as u32).to_be_bytes());
    header.extend_from_slice(&(plot.height as u32).to_be_bytes());
    header.extend_from_slice(&[8, 3, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"PLTE", &palette());
    let mut raw = Vec::with_capacity((W + 1) * plot.height);
    for row in plot.pixels.chunks_exact(W) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut deflate = Vec::with_capacity(raw.len() + 4096);
    deflate.extend_from_slice(&[120, 1]);
    let mut used = 0;
    for block in raw.chunks(65535) {
        used += block.len();
        deflate.push(u8::from(used == raw.len()));
        let n = block.len() as u16;
        deflate.extend_from_slice(&n.to_le_bytes());
        deflate.extend_from_slice(&(!n).to_le_bytes());
        deflate.extend_from_slice(block);
    }
    let mut a = 1u32;
    let mut b = 0u32;
    for block in raw.chunks(5552) {
        for &v in block {
            a += v as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    deflate.extend_from_slice(&((b << 16) + a).to_be_bytes());
    chunk(&mut out, b"IDAT", &deflate);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn coord(frame: usize, total: usize) -> usize {
    LEFT + ((frame as u64 * PW as u64) / total as u64) as usize
}

fn waveform(p: &mut Plot, y: usize, a: &Clip, color: u8, total: usize) {
    let width = (a.len() * PW).div_ceil(total);
    for ch in 0..2 {
        let center = y + ch * PH / 2 + PH / 4;
        p.text(22, center - 7, 2, MUTED, if ch == 0 { "L" } else { "R" });
        p.right(LEFT - 8, center - 40, 1, MUTED, "+1");
        p.right(LEFT - 8, center - 3, 1, MUTED, "0");
        p.right(LEFT - 8, center + 32, 1, MUTED, "-1");
        p.rect(LEFT, center, PW, 1, ZERO);
        let map = |s: f32| ((center as f32) - s * (PH / 4 - 2) as f32).round() as usize;
        let mut prev = None;
        for j in 0..width.max(1) {
            let first = (j * total / PW).min(a.len() - 1);
            let end = ((j + 1) * total / PW).max(first + 1).min(a.len());
            let mut hi = -1.0f32;
            let mut lo = 1.0f32;
            for v in &a.data[first..end] {
                hi = hi.max(v[ch]);
                lo = lo.min(v[ch]);
            }
            let mut start = map(hi);
            let mut stop = map(lo);
            if let Some(py) = prev {
                start = start.min(py);
                stop = stop.max(py);
            }
            p.rect(LEFT + j, start, 1, stop - start + 1, color);
            if hi >= 32767. / 32768. {
                p.rect(LEFT + j, map(hi), 1, 2, CLIP);
            }
            if lo <= -1. {
                p.rect(LEFT + j, map(lo) - 1, 1, 2, CLIP);
            }
            prev = Some(map(a.data[end - 1][ch]));
        }
    }
    p.rect(LEFT, y + PH / 2, PW, 1, GRID);
}

fn frequency(f: f64) -> usize {
    ((PH - 1) as f64 * (1. - libm::log(f / 24.) / libm::log(1000.))).round() as usize
}

/// Map each log row to the loudest stereo bin whose centre falls in it.
/// Sub-bin rows use an interpolated power estimate. X interpolation is
/// display-only, between the reported uniform window centres.
fn spectrum(p: &mut Plot, y: usize, a: &Clip, m: &Measurement, total: usize) {
    let width = (a.len() * PW).div_ceil(total);
    let cols = m.grid.len();
    let mut band = vec![0.0f32; cols];
    for line in 0..PH {
        let bin = |row: f64| {
            24. * libm::pow(1000., 1. - row / (PH - 1) as f64) * FFT as f64 / RATE as f64
        };
        let first = bin(line as f64 + 0.5).ceil() as usize;
        let last = (bin(line as f64 - 0.5).floor() as usize).min(FFT / 2);
        let b = bin(line as f64);
        let k = (b as usize).min(FFT / 2 - 1);
        for (col, e) in band.iter_mut().zip(&m.grid) {
            let v = if first <= last {
                e[first..=last].iter().copied().fold(0.0f32, f32::max)
            } else {
                e[k] + (e[k + 1] - e[k]) * (b - k as f64) as f32
            };
            *col = if v <= 1e-9 {
                0.
            } else {
                (1. + libm::log10f(v) / 9.).min(1.)
            };
        }
        for j in 0..width {
            let c = ((j as f32 + 0.5) * cols as f32 * total as f32 / (PW * a.len()) as f32 - 0.5)
                .clamp(0., (cols - 1) as f32);
            let k = c as usize;
            let v = band[k] + (band[(k + 1).min(cols - 1)] - band[k]) * (c - k as f32);
            p.pixels[(y + line) * W + LEFT + j] = 16 + (239. * v).round() as u8;
        }
    }
    for (hz, label) in [
        (24000, "24K"),
        (10000, "10K"),
        (5000, "5K"),
        (2000, "2K"),
        (1000, "1K"),
        (500, "500"),
        (200, "200"),
        (100, "100"),
        (50, "50"),
        (24, "24"),
    ] {
        let yy = y + frequency(f64::from(hz));
        p.rect(LEFT - 5, yy, 4, 1, ZERO);
        p.right(LEFT - 10, yy - 3, 1, MUTED, label);
    }
    p.text(LEFT - 30, y - 21, 1, MUTED, "HZ");
    for j in 0..PH {
        p.rect(
            LEFT + PW + 14,
            y + j,
            9,
            1,
            255 - (239 * j / (PH - 1)) as u8,
        );
    }
    for j in 0..=6 {
        let yy = y + (PH - 1) * j / 6;
        p.text(
            LEFT + PW + 28,
            yy - 3,
            1,
            MUTED,
            &format!("{}", -15 * (j as i32)),
        );
    }
    p.text(LEFT + PW + 12, y - 21, 1, MUTED, "DBFS");
}

fn fmt(value: &serde_json::Value, key: &str) -> String {
    value
        .pointer(key)
        .and_then(|v| v.as_f64())
        .map_or_else(|| "--".to_owned(), |n| format!("{n:.1}"))
}

pub fn draw(rows: &[(&Clip, &Measurement)], spec: bool) -> Vec<u8> {
    let total = rows.iter().map(|(clip, _)| clip.len()).max().unwrap_or(1);
    let mut p = Plot::new(TOP + ROW * rows.len() + 24);
    let header = if spec {
        "SPECTROGRAM"
    } else {
        "STEREO WAVEFORM"
    };
    p.text(LEFT, 17, 2, WHITE, header);
    p.right(
        LEFT + PW,
        21,
        1,
        MUTED,
        if spec {
            "L + R POWER     HANN 4096     LOG HZ"
        } else {
            "SAMPLE PEAKS     PCM16     48 KHZ"
        },
    );
    p.rect(LEFT, 41, PW, 1, GRID);
    let (unit, scale) = if total < RATE {
        ("MS", 1000.)
    } else {
        ("S", 1.)
    };
    let duration = total as f64 / RATE as f64;
    for (row, &(a, m)) in rows.iter().enumerate() {
        let first = row == 0 && rows.len() > 1;
        let color = if first { BEFORE } else { AFTER };
        let label = if first {
            "A   BEFORE"
        } else if rows.len() > 1 {
            "B   AFTER"
        } else {
            "OUTPUT"
        };
        let y = TOP + row * ROW;
        p.text(LEFT, y - 20, 1, color, label);
        p.text(LEFT + 106, y - 20, 1, MUTED, &format!("{} FRAMES", a.len()));
        let caption = if spec {
            format!(
                "DOMINANT {} HZ      CENTROID {} HZ      {} WINDOWS",
                fmt(&m.report, "/spectrum/dominantHz"),
                fmt(&m.report, "/spectrum/centroidHz"),
                m.grid.len()
            )
        } else {
            format!(
                "PEAK {} DBFS      RMS {} DBFS      {} LUFS      {} CLIPPED",
                fmt(&m.report, "/peakDbfs"),
                fmt(&m.report, "/rmsDbfs"),
                fmt(&m.report, "/loudness/lufs"),
                m.report["clippedSamples"]
            )
        };
        p.right(LEFT + PW, y - 20, 1, WHITE, &caption);
        p.rect(LEFT, y, PW, PH, PANEL);
        let width = (a.len() * PW).div_ceil(total);
        if width < PW {
            p.rect(LEFT + width, y, PW - width, PH, 0);
        }
        for i in 0..=8 {
            let x = LEFT + i * PW / 8;
            p.rect(x, y, 1, PH + 4, GRID);
            let value = duration * scale * i as f64 / 8.;
            let lab = if total < 48 {
                format!("{value:.3}")
            } else {
                format!("{value:.2}")
            };
            p.text(x - lab.len() * 3, y + PH + 9, 1, MUTED, &lab);
        }
        p.text(LEFT + PW + 32, y + PH + 9, 1, MUTED, unit);
        if spec {
            spectrum(&mut p, y, a, m, total);
        } else {
            waveform(&mut p, y, a, color, total);
        }
        for r in &a.marks.loops {
            let (x, z) = (coord(r.start, total), coord(r.end, total));
            p.rect(x, y + PH + 1, (z - x).max(1), 2, LOOP);
            for xx in [x, z] {
                p.rect(xx, y + PH - 5, 2, 8, LOOP);
            }
        }
        for m in &a.marks.markers {
            let x = coord(m.frame, total);
            p.rect(x, y - 5, 1, 12, CUE);
            p.rect(x, y - 5, 5, 3, CUE);
            if !spec {
                for j in (10..PH).step_by(6) {
                    p.rect(x, y + j, 1, 2, CUE);
                }
            }
        }
    }
    let y = p.height - 23;
    for (x, c, s) in [(LEFT, CUE, "CUE"), (LEFT + 56, LOOP, "LOOP")] {
        p.rect(x, y, 7, 7, c);
        p.text(x + 13, y, 1, MUTED, s);
    }
    if !spec {
        p.rect(LEFT + 120, y, 7, 7, CLIP);
        p.text(LEFT + 133, y, 1, MUTED, "FULL SCALE");
    }
    p.right(
        LEFT + PW,
        y,
        1,
        MUTED,
        "COMMON TIME SCALE     48000 FRAMES/S",
    );
    png(p)
}
