//! Find the draws an interface would lose on dense displays.
//!
//! The atlas packs every image before the first glyph. When the images leave
//! too few rows, letters disappear from the screen while layout, labels and the
//! semantic tree stay complete, and a check at one pixel per CSS pixel can pass
//! while the same screen fails at two. This opens the screens a player can
//! reach from the menu and lays each out through the ordinary `Surface` and
//! `Atlas`. The answer is the `dropCount` that `ui.test` reports for it.
use super::{Surface, Viewport, model};
use interface::draw::{Atlas, MAX_QUADS};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use world::Project;

/// Physical pixels per CSS pixel. The web player goes up to 2.
const DENSITIES: [f32; 3] = [1., 2., 3.];
const PHASES: [&str; 5] = ["menu", "loading", "playing", "paused", "result"];
/// Controls opened in one phase, and how many in a row to reach a screen.
const PRESSES: usize = 64;
const DEPTH: usize = 4;
/// Long enough for entry transitions to finish.
const SETTLE: f32 = 5000.;
const LISTED: usize = 8;

struct Screen {
    phase: &'static str,
    id: String,
    path: Vec<String>,
    draws: usize,
    dropped: [usize; DENSITIES.len()],
    /// `Atlas::unfit` at each density.
    unfit: [Option<Value>; DENSITIES.len()],
    quads: bool,
}
impl Screen {
    /// How many densities lose draws.
    fn losing(&self) -> usize {
        self.dropped.iter().filter(|n| **n > 0).count()
    }
    fn target(&self) -> String {
        format!("ui/{}/{}", self.phase, self.id)
    }
    fn sentence(&self) -> String {
        let losses = DENSITIES
            .iter()
            .zip(self.dropped)
            .filter(|(_, n)| *n > 0)
            .map(|(d, n)| format!("{n} at pixel ratio {d}"))
            .collect::<Vec<_>>()
            .join(", ");
        let opened = if self.path.is_empty() {
            String::new()
        } else {
            format!(", opened with {},", self.path.join(" then "))
        };
        // The lowest density that fails is the first to get right.
        let unfit = DENSITIES.iter().zip(&self.unfit).find_map(|(d, u)| Some((d, u.as_ref()?)));
        let unfit = unfit.map_or(String::new(), |(d, u)| {
            format!(
                ". At pixel ratio {d} its largest glyph without room needs {} x {} texels, and the largest free space is {} x {}",
                u["glyph"][0], u["glyph"][1], u["free"][0], u["free"][1]
            )
        });
        format!(
            "Screen '{}' in phase '{}'{opened} loses some of its {} draws: {losses}{unfit}",
            self.id, self.phase, self.draws
        )
    }
}
/// Screens that lose draws, worst first, and what fills the atlas.
pub(crate) struct Report {
    screens: Vec<Screen>,
    cause: String,
    images: Value,
}
pub(crate) const HINT: &str = "Free atlas space for text: shrink, turn or drop interface images, or use fewer and smaller font sizes. Repeat one screen with ui.test, its viewport.pixelRatio and draw.dropCount.";

impl Report {
    /// One warning for a build result.
    pub(crate) fn warning(&self) -> Value {
        let count = self.screens.len();
        let more = match count {
            0 | 1 => String::new(),
            2 => " One more screen loses draws too.".into(),
            _ => format!(" {} more screens lose draws too.", count - 1),
        };
        let first = self.screens.first().map_or(String::new(), |s| s.sentence() + ".");
        let rows = self
            .screens
            .iter()
            .take(LISTED)
            .map(|s| {
                let dropped = DENSITIES
                    .iter()
                    .zip(s.dropped)
                    .map(|(d, n)| (d.to_string(), n))
                    .collect::<BTreeMap<_, _>>();
                let unfit = DENSITIES
                    .iter()
                    .zip(&s.unfit)
                    .filter_map(|(d, u)| Some((d.to_string(), u.as_ref()?)))
                    .collect::<BTreeMap<_, _>>();
                let mut row = json!({"phase":s.phase,"screen":s.id,"opened":s.path,"draws":s.draws,"dropped":dropped});
                if !unfit.is_empty() {
                    row["unfit"] = json!(unfit);
                }
                row
            })
            .collect::<Vec<_>>();
        json!({"severity":"warning","kind":"ui_dropped_draws","target":"ui",
            "message":format!("{first}{more} {}", self.cause).trim(),"hint":HINT,
            "count":count,"screens":rows,"images":self.images})
    }
    /// A target and a message for each screen.
    pub(crate) fn issues(&self) -> Vec<(String, String)> {
        if self.screens.is_empty() {
            return vec![("ui".into(), self.cause.clone())];
        }
        self.screens
            .iter()
            .take(LISTED)
            .map(|s| (s.target(), format!("{}. {}", s.sentence(), self.cause)))
            .collect()
    }
}

fn controls(surface: &Surface) -> Vec<String> {
    let nodes = surface.tree.nodes.iter();
    nodes
        .filter(|n| n.visible && !n.disabled && n.action())
        .map(|n| n.id.clone())
        .collect()
}
struct Check<'a> {
    project: &'a Project,
    surface: Surface,
    atlases: [Atlas; DENSITIES.len()],
    /// Text and size of every node on screens already measured.
    seen: BTreeSet<String>,
    /// Sets of controls that were already tried.
    opened: BTreeSet<String>,
    screens: Vec<Screen>,
}
impl Check<'_> {
    fn view(&self, density: usize) -> Viewport {
        Viewport {
            pixel_ratio: DENSITIES[density],
            ..Default::default()
        }
    }
    /// Let the current screen settle, then prepare it at each density. Returns
    /// a snapshot when its controls are worth trying. An error means the atlas
    /// cannot even hold the images.
    fn measure(
        &mut self,
        phase: &'static str,
        game: &Value,
        time: f32,
        path: &[String],
    ) -> interface::Result<Option<Value>> {
        let dense = DENSITIES.len() - 1;
        if self.surface.update(game, self.view(dense), time, None).is_err() {
            return Ok(None);
        }
        self.surface.take_commands();
        let shown = || self.surface.tree.nodes.iter().filter(|n| n.visible);
        let text = world::fingerprint(
            &shown()
                .map(|n| (&n.id, &n.text, &n.edit_value, n.paint.text.size.to_bits()))
                .collect::<Vec<_>>(),
        );
        if !self.seen.insert(text) {
            return Ok(None);
        }
        let controls = world::fingerprint(&(phase, controls(&self.surface)));
        let id = shown()
            .filter(|n| matches!(n.tag.as_str(), "screen" | "dialog"))
            .last()
            .or_else(|| shown().next())
            .map_or("ui".into(), |n| n.id.clone());
        let next = self.opened.insert(controls).then(|| self.surface.snapshot());
        let mut screen = Screen {
            phase,
            id,
            path: path.to_vec(),
            draws: 0,
            dropped: [0; DENSITIES.len()],
            unfit: Default::default(),
            quads: false,
        };
        for density in (0..DENSITIES.len()).rev() {
            if self.surface.update(game, self.view(density), time, None).is_err() {
                continue;
            }
            let atlas = &mut self.atlases[density];
            atlas.prepare(&self.surface)?;
            // Only a renderer needs the pixels.
            atlas.patches.clear();
            screen.dropped[density] = atlas.dropped;
            screen.unfit[density] = atlas.unfit();
            screen.draws = screen.draws.max(atlas.quads.len() + atlas.dropped);
            screen.quads |= atlas.quads.len() >= MAX_QUADS;
        }
        if screen.losing() == 0 {
            return Ok(next);
        }
        // A switched option is still the same screen. Keep the shortest way
        // to it unless another state fails at more densities.
        match self.screens.iter_mut().find(|s| s.phase == phase && s.id == screen.id) {
            Some(known) if known.losing() < screen.losing() => *known = screen,
            Some(_) => {}
            None => self.screens.push(screen),
        }
        Ok(next)
    }
    fn phase(&mut self, phase: &'static str, fresh: &Value) -> interface::Result<()> {
        let game = model(self.project, phase);
        let mut start = fresh.clone();
        start["model"] = game.clone();
        // qa.check reports a view that throws.
        if self.surface.restore(&start).is_err() {
            return Ok(());
        }
        let mut queue = VecDeque::new();
        queue.extend(self.measure(phase, &game, SETTLE, &[])?.map(|s| (s, vec![])));
        let mut presses = 0;
        while let Some((from, path)) = queue.pop_front() {
            let time = from["timeMs"].as_f64().unwrap_or(0.) as f32;
            if self.surface.restore(&from).is_err() {
                continue;
            }
            for id in controls(&self.surface) {
                if presses == PRESSES {
                    return Ok(());
                }
                presses += 1;
                let press = json!({"type":"activate","node":id,"source":"direct experiment"});
                let dense = self.view(DENSITIES.len() - 1);
                if self.surface.restore(&from).is_err()
                    || self.surface.event(&press).is_err()
                    || self.surface.update(&game, dense, time + 17., None).is_err()
                {
                    continue;
                }
                let mut path = path.clone();
                path.push(id);
                if let Some(next) = self.measure(phase, &game, time + SETTLE, &path)?
                    && path.len() < DEPTH
                {
                    queue.push_back((next, path));
                }
            }
        }
        Ok(())
    }
}

/// Lay the interface out at each density. `None` when every screen keeps all
/// its draws. A view that fails to run is left to `qa.check`.
pub(crate) fn check(project: &Project, packed: &[u8]) -> Option<Report> {
    let surface = Surface::load(packed).ok()?;
    let fresh = surface.snapshot();
    let mut check = Check {
        project,
        surface,
        atlases: Default::default(),
        seen: BTreeSet::new(),
        opened: BTreeSet::new(),
        screens: vec![],
    };
    let fits = PHASES.iter().try_for_each(|phase| check.phase(phase, &fresh));
    if fits.is_ok() && check.screens.is_empty() {
        return None;
    }
    let mut screens = check.screens;
    screens.sort_by_key(|s| std::cmp::Reverse((s.losing(), s.dropped.iter().sum::<usize>())));
    let sizes = check.surface.package.images.iter();
    let mut largest = sizes.map(|(name, i)| (name, i.size)).collect::<Vec<_>>();
    largest.sort_by_key(|(name, [w, h])| (std::cmp::Reverse(w * h), *name));
    let list = largest
        .iter()
        .take(4)
        .map(|(name, [w, h])| format!("{name} {w} x {h}"))
        .collect::<Vec<_>>()
        .join(", ");
    let count = largest.len();
    let edge = check.surface.package.atlas_edge;
    if fits.is_err() {
        return Some(Report {
            screens: vec![],
            cause: format!("The {count} interface images do not fit the {edge} x {edge} atlas, so the interface cannot be drawn. Largest: {list}."),
            images: json!({"count":count}),
        });
    }
    // Glyphs go below the lowest image of each column.
    let mut bottoms = vec![0; edge as usize];
    let mut area = 0;
    for (_, tile) in check.atlases[0].placed() {
        let [x, y, w, h] = tile.coords().map(|v| v as u32);
        bottoms[x as usize - 1..(x + w) as usize + 1].iter_mut().for_each(|b| *b = (y + h + 1).max(*b));
        area += (w + 2) * (h + 2);
    }
    let rows = bottoms.iter().max().copied().unwrap_or(0);
    let percent = |area: u32| area * 100 / (edge * edge);
    let covered = percent(area);
    let open = percent(bottoms.iter().map(|b| edge - b).sum());
    let mut cause = if count == 0 {
        format!("No images are in the {edge} x {edge} atlas, so its text alone is too large.")
    } else {
        format!(
            "The {count} interface images cover {covered}% of the {edge} x {edge} atlas and leave {open}% open for text, with {} full rows. Largest: {list}.",
            edge - rows
        )
    };
    if screens.iter().any(|s| s.quads) {
        cause = format!("At least one screen passes the limit of {MAX_QUADS} draws. {cause}");
    }
    Some(Report {
        screens,
        cause,
        images: json!({"count":count,"atlas":[edge,edge],"rows":rows,"freeRows":edge-rows,"coveredPercent":covered,"openPercent":open}),
    })
}
