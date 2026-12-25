//! Lettering drawn as strokes of one width, in the manner of stencilled and
//! engraved type. The shapes are our own.
use glam::Vec2;

/// Half the width of a stroke, for letters one unit tall.
pub const STROKE: f32 = 0.072;
/// Strokes on a grid four wide and six tall. Points are two digits, x then y
/// up, and `|` lifts the pen.
const SHAPES: &[(char, &str)] = &[
    ('A', "00 04 26 44 40|02 42"),
    ('B', "00 06 36 45 44 33 03|33 42 41 30 00"),
    ('C', "45 36 16 05 01 10 30 41"),
    ('D', "00 06 26 44 42 20 00"),
    ('E', "46 06 00 40|03 33"),
    ('F', "46 06 00|03 33"),
    ('G', "45 36 16 05 01 10 30 41 43 23"),
    ('H', "00 06|40 46|03 43"),
    ('I', "20 26|10 30|16 36"),
    ('J', "46 41 30 10 01"),
    ('K', "00 06|46 02|13 40"),
    ('L', "06 00 40"),
    ('M', "00 06 23 46 40"),
    ('N', "00 06 40 46"),
    ('O', "10 01 05 16 36 45 41 30 10"),
    ('P', "00 06 36 45 44 33 03"),
    ('Q', "10 01 05 16 36 45 41 30 10|22 40"),
    ('R', "00 06 36 45 44 33 03|23 40"),
    ('S', "45 36 16 05 04 13 33 42 41 30 10 01"),
    ('T', "06 46|26 20"),
    ('U', "06 01 10 30 41 46"),
    ('V', "06 20 46"),
    ('W', "06 10 24 30 46"),
    ('X', "00 46|06 40"),
    ('Y', "06 23 46|23 20"),
    ('Z', "06 46 00 40"),
    ('0', "10 01 05 16 36 45 41 30 10"),
    ('1', "04 26 20|00 40"),
    ('2', "05 16 36 45 44 00 40"),
    ('3', "05 16 36 45 44 33 13|33 42 41 30 10 01"),
    ('4', "30 36 02 42"),
    ('5', "46 06 03 33 42 41 30 10 01"),
    ('6', "45 36 16 05 01 10 30 41 42 33 03"),
    ('7', "06 46 10"),
    ('8', "13 04 05 16 36 45 44 33 13 02 01 10 30 41 42 33"),
    ('9', "01 10 30 41 45 36 16 05 04 13 43"),
    ('-', "03 33"),
    ('.', "00"),
    (',', "11 00"),
    (':', "01|04"),
    ('/', "00 46"),
    ('+', "03 43|21 25"),
    ('=', "02 42|04 44"),
    ('!', "06 02|00"),
    ('?', "05 16 36 45 44 23 22|20"),
    ('#', "10 16|30 36|02 42|04 44"),
    ('%', "00 46|06 05|41 40"),
    ('&', "40 04 05 16 25 24 02 01 10 20 42"),
    ('(', "16 04 02 10"),
    (')', "06 14 12 00"),
    ('\'', "06 04"),
    ('*', "21 25|04 42|02 44"),
    ('<', "45 03 41"),
    ('>', "05 43 01"),
    ('_', "00 40"),
];
/// Whether decals can draw this letter.
pub fn knows(c: char) -> bool {
    c == ' ' || SHAPES.iter().any(|s| s.0 == c.to_ascii_uppercase())
}

pub struct Line {
    strokes: Vec<(Vec2, Vec2)>,
    /// Across the whole line, for letters one unit tall.
    pub width: f32,
}
impl Line {
    pub fn new(text: &str) -> Self {
        let (mut strokes, mut x) = (vec![], STROKE);
        let cell = (1. - 2. * STROKE) / 6.;
        for c in text.chars() {
            let c = c.to_ascii_uppercase();
            let Some((_, shape)) = SHAPES.iter().find(|s| s.0 == c) else {
                x += cell * 3.;
                continue;
            };
            let runs: Vec<Vec<Vec2>> = shape
                .split('|')
                .map(|run| {
                    run.split(' ').map(|p| p.as_bytes()).map(|p| Vec2::new(f32::from(p[0] - b'0'), f32::from(p[1] - b'0'))).collect()
                })
                .collect();
            let points = || runs.iter().flatten();
            let low = points().map(|p| p.x).fold(f32::INFINITY, f32::min);
            let high = points().map(|p| p.x).fold(0., f32::max);
            let place = |p: Vec2| Vec2::new(x + (p.x - low) * cell, STROKE + p.y * cell);
            for r in &runs {
                if let [only] = r.as_slice() {
                    strokes.push((place(*only), place(*only)));
                }
                r.windows(2).for_each(|w| strokes.push((place(w[0]), place(w[1]))));
            }
            x += (high - low) * cell + STROKE * 2. + cell * 0.75;
        }
        Self { strokes, width: (x - STROKE - cell * 0.75).max(STROKE * 2.) }
    }
    /// How far a point is outside the strokes, below zero inside.
    pub fn distance(&self, p: Vec2) -> f32 {
        self.strokes
            .iter()
            .map(|&(a, b)| {
                let (q, d) = (p - a, b - a);
                (q - d * (q.dot(d) / d.length_squared().max(1e-12)).clamp(0., 1.)).length_squared()
            })
            .fold(f32::INFINITY, f32::min)
            .sqrt()
            - STROKE
    }
}
