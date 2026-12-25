//! How large the patterns are. Each one takes its size from here, and so do the
//! guide and the build's notices, so what they say is what the texture shows.
use super::{
    noise::holds,
    surface::{FAMILIES, Family, Recipe, Relief},
};

// All in metres, at `scale: 1`.
pub const DENT: f32 = 0.017;
pub const FLAKE: f32 = 0.028;
pub const PEEL: f32 = 0.0035;
pub const GRAIN: f32 = 0.0011;
pub const BLOOM: f32 = 0.0024;
/// Across one tow of a twill, which repeats after four.
pub const TOW: f32 = 0.0032;
pub const PEBBLE: f32 = 0.0036;
pub const THREAD: f32 = 0.0021;
pub const LINE: f32 = 0.0032;
pub const LEAF: f32 = 0.024;
/// Year rings on a board 12 cm wide.
pub const RINGS: [f32; 3] = [0.0085, 0.0055, 0.0075];
/// Good and lean years go in bands of this many rings, which still show from
/// where single rings do not.
pub const BANDS: f32 = 4.5;
pub const GROOVE: f32 = 0.0045;
pub const POOL: f32 = 0.03;
pub const SAND: f32 = 0.0035;
pub const CHIP: f32 = 0.034;
/// Length, height and width of a brick, and the joint around it.
pub const BRICK: [f32; 3] = [0.215, 0.065, 0.1025];
pub const JOINT: f32 = 0.010;
pub const SWEEP: f32 = 0.16;
/// Width of a roof tile, and how much of its length the next one leaves open.
pub const TILE: [f32; 2] = [0.165, 0.1];
/// Across the finest marks of a brush.
pub fn brushed(family: Family) -> f32 {
    match family {
        Family::Stainless => 0.0005,
        Family::Aluminium => 0.0009,
        Family::Titanium | Family::Gunmetal => 0.0006,
        _ => 0.0007,
    }
}

/// What one sees first of a pattern.
#[derive(Clone, Copy, Debug)]
pub struct Motif {
    /// Many of them.
    pub what: &'static str,
    /// From one to the next, in metres.
    pub size: f32,
    /// A surface without it looks like another material. The others only
    /// lose a little life.
    pub bold: bool,
    /// Drawn up to this many times larger, until the image can show it.
    pub grows: f32,
}
impl Family {
    pub fn motif(self) -> Option<Motif> {
        use Family::*;
        let (what, size, bold, grows) = match self {
            Plain | Glass | Chrome => return None,
            Steel | Stainless | Gunmetal | Aluminium | Titanium | Silver | Brass | Bronze | Copper | Gold => ("brush marks", brushed(self), false, 1.),
            Iron => ("dents", DENT, false, 1.),
            Rust => ("flakes", FLAKE, false, 1.),
            Paint => ("ripples", PEEL, false, 1.),
            Plastic => ("grains", GRAIN, false, 1.),
            Rubber => ("grains", BLOOM, false, 1.),
            Carbon => ("tows", TOW, true, 3.),
            Leather => ("pebbles", PEBBLE, true, 3.),
            Fabric => ("threads", THREAD, true, 3.),
            Skin => ("lines", LINE, false, 3.),
            Foliage => ("leaves", LEAF, true, 3.),
            Wood => ("year rings", RINGS[0], true, 1.),
            Oak => ("year rings", RINGS[1], true, 1.),
            Walnut => ("year rings", RINGS[2], true, 1.),
            Bone => ("grooves", GROOVE, false, 1.),
            Ceramic => ("pools of glaze", POOL, false, 1.),
            Concrete => ("sand grains", SAND, false, 1.),
            Stone => ("chips", CHIP, true, 1.),
            Brick => ("bricks", BRICK[0] + JOINT, true, 1.),
            Plaster => ("trowel sweeps", SWEEP, false, 1.),
            Rooftile => ("tiles", TILE[0], true, 1.),
        };
        Some(Motif { what, size, bold, grows })
    }
}
impl Relief {
    pub fn motif(self) -> Motif {
        let (what, size) = match self {
            Self::Cast => ("cast pebbles", 0.0045),
            Self::Sand => ("sand grains", 0.0018),
            Self::Hammered => ("hammer blows", 0.016),
        };
        Motif { what, size, bold: true, grows: 4. }
    }
}
impl Motif {
    /// How many times larger an image with this texel draws it.
    pub fn growth(&self, size: f32, texel: f32) -> f32 {
        (texel * if self.grows > 3. { 4. } else { 4.4 } / size).clamp(1., self.grows)
    }
}

/// How many of them make the largest thing that still reads as the pattern.
fn band(family: Family) -> f32 {
    if matches!(family, Family::Wood | Family::Oak | Family::Walnut) { BANDS } else { 1. }
}
fn millimetres(x: f32) -> String {
    let x = x * 1000.;
    if x < 10. { format!("{:.1}", x) } else { format!("{x:.0}") }.trim_end_matches(".0").into()
}
/// For the guide: every pattern with its size.
pub fn sizes() -> String {
    let mut rows: Vec<(String, Vec<&str>)> = vec![];
    for (name, family) in FAMILIES {
        let Some(m) = family.motif() else { continue };
        let more = match family {
            Family::Carbon => format!("{} across, and the twill repeats after 4", millimetres(m.size)),
            Family::Brick => format!("{} long and {} high with their joint", millimetres(m.size), millimetres(BRICK[1] + JOINT)),
            Family::Rooftile => format!("{} wide in courses of {}", millimetres(m.size), millimetres(TILE[1])),
            Family::Wood | Family::Oak | Family::Walnut => format!("{} on a board 120 wide", millimetres(m.size)),
            _ => millimetres(m.size),
        };
        let row = format!("{} {more}", m.what);
        match rows.iter_mut().find(|r| r.0 == row) {
            Some(r) => r.1.push(name),
            None => rows.push((row, vec![name])),
        }
    }
    let list: Vec<String> = rows.iter().map(|(row, who)| format!("- {}: {row}", who.join(", "))).collect();
    let relief = [("cast", Relief::Cast), ("sand", Relief::Sand), ("hammered", Relief::Hammered)].map(|(n, r)| format!("`{n}` {}", millimetres(r.motif().size)));
    format!(
        "From one to the next at `scale: 1`, in millimetres. `scale: 2` doubles it.\n\n{}\n\n`relief` has sizes of its own, whatever the `scale`: {}.\n\nA texture shows what is at least four texels large. Threads, tows, pebbles, leaves and the lines of skin grow up to 3 times and a relief up to 4 times until they are. `texture` in the answer of a build says so when they are 1.5 times as large or more, or when a pattern is lost that the material needs or whose `scale` you set.",
        list.join("\n"),
        relief.join(", ")
    )
}

/// What an image with this texel makes of the patterns of one material.
/// `drawn` is the scale that they were drawn at.
pub fn lost(name: &str, r: &Recipe, drawn: f32, texel: f32) -> Vec<String> {
    let texels = millimetres(texel);
    let tell = |m: Motif, life: f32, growth: f32, band: f32, scale: bool| {
        let shown = holds(life * growth * band, texel) >= 0.5;
        if shown && growth < 1.5 {
            return None;
        }
        let large = if growth < 1.05 { "so they hardly show".into() } else { format!("so they are drawn {growth:.1} times as large{}", if shown { "" } else { " and still hardly show" }) };
        let need = (4.4 * texel / (m.size * band) * 10.).ceil() / 10.;
        let fix = if scale && !shown { format!(" `scale: {need}` would show.") } else { String::new() };
        Some(format!("The {} of `{name}` are {} mm, too fine for a texel of {texels} mm, {large}.{fix}", m.what, millimetres(life)))
    };
    let motif = r.family.motif().filter(|m| m.bold || r.scaled);
    let own = motif.and_then(|m| tell(m, m.size * r.scale, drawn / r.scale, band(r.family), true));
    let bumps = r.relief.map(Relief::motif).and_then(|m| tell(m, m.size, m.growth(m.size, texel), 1., false));
    own.into_iter().chain(bumps).collect()
}
