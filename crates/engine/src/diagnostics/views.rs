//! Pictures of what a mesh and its materials hold, in fixed colours that need
//! no legend twice. The numbers stay in the buffers they are drawn from.
use super::buffer::Kind;

/// Views that are one side of another buffer: the player reads back only that.
pub(super) fn buffer_of(view: &str) -> &str {
    match view {
        "roughness" | "metallic" | "ao" => "material",
        "uvChecker" => "uv",
        _ => view,
    }
}
/// Every view of the surface itself, as opposed to its light.
pub(super) const SURFACE: &[&str] = &[
    "normals", "geomNormals", "tangents", "bitangents", "tangentSign", "uv", "uvChecker", "backfaces", "position", "albedo",
    "roughness", "metallic", "ao", "matcap",
];
pub(super) fn description(view: &str) -> Option<&'static str> {
    Some(match view {
        "geomNormals" => "World XYZ × 0.5 + 0.5 of the mesh's own smooth normals, before any normal map",
        "tangents" => "World XYZ × 0.5 + 0.5 of the direction of +U that normal maps are read along",
        "bitangents" => "World XYZ × 0.5 + 0.5 of the direction up the image, −V, that normal maps are read along",
        "tangentSign" => {
            "Blue: the texture lies as painted. Orange: mirrored. Magenta: the mesh's stored sign contradicts its texture coordinates. Grey: the coordinates have no area."
        }
        "uv" => "U in red and V in green, each from 0 to 1 and over again. Blue marks coordinates outside 0 to 1.",
        "uvChecker" => {
            "Eight by eight squares a texture. The digits are column and row from the image's top left, and the arrow points up the image. Plain grey: no coordinates."
        }
        "backfaces" => "Blue: the front of the face. Red: its back.",
        "position" => "World X, Y and Z in red, green and blue, from the lowest to the highest in the picture",
        "roughness" | "metallic" | "ao" => "Linear grey from 0 to 1",
        "matcap" => "Matte clay lit from the camera's upper left, by the mesh's own smooth normals",
        _ => return None,
    })
}

const FRONT: [u8; 3] = [74, 122, 190];
const BACK: [u8; 3] = [222, 58, 44];
const PAINTED: [u8; 3] = [70, 128, 214];
const MIRRORED: [u8; 3] = [240, 150, 48];
const WRONG: [u8; 3] = [232, 32, 168];
const NOTHING: [u8; 3] = [110, 110, 110];

pub(super) fn facing(front: f32) -> [u8; 3] {
    if front > 0.5 { FRONT } else { BACK }
}
pub(super) fn sign([hand, turn, stored]: [f32; 3]) -> [u8; 3] {
    if turn == 0. {
        NOTHING
    } else if stored > 0.5 && hand * turn < 0. {
        WRONG
    } else if hand < 0. {
        MIRRORED
    } else {
        PAINTED
    }
}
pub(super) fn coordinates([u, v]: [f32; 2]) -> [f32; 3] {
    let outside = !(-1e-4..=1.0001).contains(&u) || !(-1e-4..=1.0001).contains(&v);
    let wrap = |x: f32| if (0. ..=1.).contains(&x) { x } else { x.rem_euclid(1.) };
    [wrap(u), wrap(v), if outside { 0.55 } else { 0. }]
}

/// Three by five dots a digit, rows from the top, the left dot highest.
const DIGITS: [[u8; 5]; 8] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 3, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 2, 2, 2],
];
const SQUARES: f32 = 8.;
/// The checker's linear colour at one place of the texture.
fn square(u: f32, v: f32) -> [f32; 3] {
    let (x, y) = (u.rem_euclid(1.) * SQUARES, v.rem_euclid(1.) * SQUARES);
    let (column, row) = ((x as usize).min(7), (y as usize).min(7));
    let light = (column + row) % 2 == 0;
    // A slow change of tint tells the corners of a texture apart.
    let (warm, cool) = (column as f32 / 7., row as f32 / 7.);
    let tone = if light { 0.62 } else { 0.16 };
    let ground = [tone * (0.62 + 0.38 * warm), tone * (0.86 - 0.14 * warm), tone * (0.62 + 0.38 * cool)];
    // Twelve by twelve dots a square: the arrow above, the two digits below.
    let (a, b) = ((x.fract() * 12.) as i32, (y.fract() * 12.) as i32);
    let arrow = match b {
        1..=3 => (2 * a - 11).abs() <= 2 * b - 1,
        4 => a == 5 || a == 6,
        _ => false,
    };
    let digit = |n: usize, left: i32| (6..11).contains(&b) && (0..3).contains(&(a - left)) && DIGITS[n][(b - 6) as usize] >> (2 - (a - left)) & 1 == 1;
    if arrow || digit(column, 2) || digit(row, 7) {
        if light { [0.02; 3] } else { [0.85; 3] }
    } else {
        ground
    }
}
/// The checker over a picture of coordinates. Each pixel is the mean over its
/// own footprint, read from its neighbours on the same face.
pub(super) fn checker(at: impl Fn(usize) -> [f32; 4], width: usize, count: usize) -> Vec<[f32; 3]> {
    const GRID: i32 = 4;
    let step = |i: usize, near: [Option<usize>; 2]| {
        let [u, v, wide, _] = at(i);
        let mut best = [0f32; 2];
        let mut least = f32::MAX;
        for (sign, j) in [(1., near[0]), (-1., near[1])] {
            let Some(other) = j.map(&at).filter(|o| o[3] > 0.) else { continue };
            let d = [(other[0] - u) * sign, (other[1] - v) * sign];
            let long = d[0].hypot(d[1]);
            // A seam jumps farther than the face itself moves in a pixel.
            if long < least && long <= wide * 1.5 + 1e-6 {
                (best, least) = (d, long);
            }
        }
        best
    };
    (0..count)
        .map(|i| {
            let [u, v, wide, seen] = at(i);
            if seen == 0. {
                return [0.; 3];
            }
            // One and the same place of the texture all over.
            if wide < 1e-8 {
                return [0.16; 3];
            }
            let x = i % width;
            let across = step(i, [(x + 1 < width).then_some(i + 1), (x > 0).then(|| i - 1)]);
            let down = step(i, [Some(i + width).filter(|j| *j < count), i.checked_sub(width)]);
            let mut sum = [0f32; 3];
            for k in 0..GRID * GRID {
                let [a, b] = [k % GRID, k / GRID].map(|n| (n as f32 + 0.5) / GRID as f32 - 0.5);
                let c = square(u + across[0] * a + down[0] * b, v + across[1] * a + down[1] * b);
                (0..3).for_each(|n| sum[n] += c[n]);
            }
            sum.map(|c| c / (GRID * GRID) as f32)
        })
        .collect()
}
/// The lowest and highest place that a picture covers.
pub(super) fn extent(raw: &[u8], kind: Kind, shown: impl Fn(usize) -> bool) -> [[f32; 2]; 3] {
    let mut out = [[f32::MAX, f32::MIN]; 3];
    for (i, b) in raw.chunks_exact(kind.stride()).enumerate() {
        let p = kind.float(b);
        if p[3] > 0. && shown(i) {
            for (range, v) in out.iter_mut().zip(p) {
                *range = [range[0].min(v), range[1].max(v)];
            }
        }
    }
    out.map(|[a, b]| if b > a { [a, b] } else { [a, a + 1.] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checker_reads_upright_and_counts_from_the_top_left() {
        let ink = |u: f32, v: f32| {
            let c = square(u / 96., v / 96.);
            c[0] == c[1] && c[1] == c[2]
        };
        // The tip of the arrow is above its foot: lower V, up the image.
        assert!(ink(5.5, 1.5) && !ink(3.5, 1.5) && ink(3.5, 3.5) && ink(5.5, 4.5) && !ink(3.5, 4.5));
        // Column 1, row 0: the 1 has a foot as wide as itself, the 0 a hole.
        assert!(ink(12. + 2.5, 10.5) && ink(12. + 4.5, 10.5) && !ink(12. + 8.5, 8.5));
        // Neighbours differ, and a texture repeats.
        assert_ne!(square(0.002, 0.002)[0] > 0.3, square(0.127, 0.002)[0] > 0.3);
        assert_eq!(square(0.3, 0.7), square(2.3, -0.3 + 1e-7));
    }

    #[test]
    fn a_checker_too_fine_to_see_turns_grey_instead_of_noisy() {
        let raw = |i: usize| [(i % 8) as f32 * 0.5 + 0.01, (i / 8) as f32 * 0.5 + 0.01, 0.5, 1.];
        let out = checker(raw, 8, 64);
        let (low, high) = out.iter().fold((f32::MAX, 0f32), |(a, b), c| (a.min(c[1]), b.max(c[1])));
        assert!(high - low < 0.35, "{low} {high}");
    }

    #[test]
    fn a_wrong_sign_shows_apart_from_a_mirrored_texture() {
        assert_eq!(sign([1., 1., 1.]), PAINTED);
        assert_eq!(sign([-1., -1., 1.]), MIRRORED);
        assert_eq!(sign([1., -1., 1.]), WRONG);
        assert_eq!(sign([1., 0., 0.]), NOTHING);
        assert_eq!(coordinates([1.25, 0.5]), [0.25, 0.5, 0.55]);
        assert_eq!(coordinates([1., 0.]), [1., 0., 0.]);
    }
}
