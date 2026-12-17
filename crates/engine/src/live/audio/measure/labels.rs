//! Draw a calibrated border around the plots with the portable UI face.
//! Labels and color keys stay off sample-bearing pixels.
use super::*;
use interface::{layout::Text, text::Fonts};

const LEFT: usize = 92;
const TOP: usize = 58;
const W: usize = LEFT + WIDTH + 104;
const H: usize = TOP + HEIGHT + 58;
const X: usize = LEFT + WIDTH;
const Y: usize = TOP + HEIGHT;
const BG: [u8; 3] = [16, 27, 45];
const MUTE: [u8; 3] = [158, 182, 206];
const RULE: [u8; 3] = [71, 94, 120];
const WHITE: [u8; 3] = [235, 244, 250];
const MINT: [u8; 3] = [108, 226, 201];
const BLUE: [u8; 3] = [104, 184, 254];

struct Panel {
    rgb: Vec<u8>,
    fonts: Fonts,
}
impl Panel {
    fn dot(&mut self, x: usize, y: usize, rgb: [u8; 3]) {
        let i = (y * W + x) * 3;
        self.rgb[i..i + 3].copy_from_slice(&rgb)
    }
    fn text(&mut self, x: usize, y: usize, align: f32, px: f32, c: [u8; 3], s: &str) {
        let style = Text {
            size: px,
            line: px * 1.3,
            family: "system".into(),
            lang: "en".into(),
            wrap: false,
            ..Default::default()
        };
        let p = self.fonts.paragraph(s, &style, W as f32);
        let ox = x as f32 - align * p.size[0];
        let oy = y as f32 - p.size[1] * 0.5;
        let Some(line) = p.lines.first() else { return };

        for glyph in &line.glyphs {
            let (m, mask) = self.fonts.faces[glyph.font]
                .raster
                .rasterize_indexed(glyph.index, px);
            let left = (ox + glyph.pos[0]).round() as i32 + m.xmin;
            let top = (oy + glyph.pos[1]).round() as i32 - (m.height as i32 + m.ymin);
            for (i, alpha) in mask.into_iter().enumerate().filter(|(_, a)| *a != 0) {
                let x = left + (i % m.width) as i32;
                let y = top + (i / m.width) as i32;
                if !(0..W as i32).contains(&x) || !(0..H as i32).contains(&y) {
                    continue;
                }
                let at = (y as usize * W + x as usize) * 3;
                for (p, v) in self.rgb[at..at + 3].iter_mut().zip(c) {
                    let a = u32::from(alpha);
                    *p = ((a * u32::from(v) + (255 - a) * u32::from(*p) + 127) / 255) as u8
                }
            }
        }
    }
}
pub(super) fn finish(
    plot: &[u8],
    frames: usize,
    rate: u32,
    low: f64,
    high: f64,
) -> Result<(Value, Vec<u8>)> {
    let mut p = Panel {
        rgb: BG.repeat(W * H),
        fonts: Fonts::portable().map_err(anyhow::Error::msg)?,
    };
    p.text(LEFT, 29, 0., 20., WHITE, "Live stereo mix");
    p.text(
        X,
        29,
        1.,
        15.,
        MUTE,
        &format!("{frames} frames    /    {rate} Hz"),
    );

    for (line, ink, name) in [(0, MINT, "Left"), (88, BLUE, "Right")] {
        p.text(LEFT - 16, TOP + line + 44, 1., 15., ink, name);
        for (j, label) in [(6, "+1"), (44, "0"), (82, "-1")] {
            p.text(X + 24, TOP + line + j, 0., 12., MUTE, label);
            for i in X..X + 9 {
                p.dot(i, TOP + line + j, RULE)
            }
        }
    }
    let mut last = None;
    for hz in [high, 10000., 5000., 2000., 1000., 500., 200., 100., low] {
        if hz > high {
            continue;
        }
        let y = Y - 1 - (207. * (hz / low).ln() / (high / low).ln()).round() as usize;
        if last.is_some_and(|j| y < j + 16) {
            continue;
        }
        let label = if hz >= 1000. {
            format!("{:.1} kHz", hz / 1000.)
        } else {
            format!("{hz:.0} Hz")
        };
        p.text(LEFT - 16, y, 1., 12., MUTE, &label);
        for i in LEFT - 8..LEFT {
            p.dot(i, y, RULE)
        }
        last = Some(y)
    }
    p.text(X + 24, Y - 189, 0., 13., WHITE, "dBFS");
    for j in 0..=168 {
        for x in X + 24..X + 36 {
            p.dot(x, Y - 1 - j, color(j as f64 / 168.))
        }
    }
    for j in 0..=4 {
        p.text(
            X + 43,
            Y - 1 - 42 * j,
            0.,
            12.,
            MUTE,
            &format!("{}", -96 + 24 * j as i32),
        );
    }

    let seconds = frames as f64 / rate as f64;
    for step in 0..=4 {
        let t = seconds * step as f64 / 4.;
        let label = if seconds < 0.001 {
            format!("{:.2} us", t * 1e6)
        } else if seconds < 1. {
            format!("{:.2} ms", t * 1000.)
        } else {
            format!("{t:.3} s")
        };
        let x = LEFT + WIDTH * step / 4;
        for j in Y..Y + 8 {
            p.dot(x, j, RULE)
        }
        p.text(x, Y + 27, 0.5, 14., MUTE, &label)
    }
    for (y, row) in plot.chunks_exact(3 * WIDTH).enumerate() {
        let i = 3 * ((TOP + y) * W + LEFT);
        p.rgb[i..i + row.len()].copy_from_slice(row);
    }
    let mut png = vec![];
    {
        let mut encoder = png::Encoder::new(&mut png, W as u32, H as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&p.rgb)?;
    }
    let axes = json!({"size":[W,H],"columns":[LEFT,X],"xSeconds":[0.,seconds],
        "leftRows":[TOP,TOP+88],"rightRows":[TOP+88,TOP+176],"waveformAmplitude":[-1.,1.],
        "waveformZero":[TOP+44,TOP+132],"pixelsPerUnit":38,
        "spectrumRows":[TOP+176,Y],"frequencyLogHz":[low,high],"displayDbfs":[FLOOR,0.],
        "transform":"1024-point Hann, centered windows, stereo mean power"});
    Ok((axes, png))
}
