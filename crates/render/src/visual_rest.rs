//! What the planner keeps of an actor that rests. Working out how a piece
//! looks takes most of the time that it costs, and gives the same answer in
//! every frame. Culling, drawing and the wind still ask about every frame.
//!
//! A kept piece is made again when
//! - the `Look` or `Dress` of its actor differs from the last frame: it moved,
//!   changed its colour, faded, was hidden, has other overrides or an animation,
//! - its part changes to another level of detail, or leaves the traced scene,
//! - the page of its model has moved in the index buffer,
//! - the program or a parameter of its material has changed,
//! - `Planner::forget` runs: the origin of the world moved, materials were
//!   read again or a detailed mesh or the page of a model has loaded.
use super::*;

/// Placement and visibility. Together with the paint in root.dress this
/// identifies a resting actor. Keep only one copy of the material overrides.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Look {
    pub parent: Mat4,
    tag: u32,
    section_mask: Option<u32>,
    beyond: bool,
    /// Where the pieces of a broken model are.
    pieces: Option<u64>,
}
impl Look {
    /// `None` for an actor with an animation.
    pub fn new(root: &Root, state: &world::Presentation, parent: Mat4, driven: bool) -> Option<Self> {
        (state.animation.is_none() && state.staged.is_none()).then(|| Self {
            parent,
            tag: root.tag,
            section_mask: driven.then_some(state.section_mask),
            beyond: root.home.as_ref().is_some_and(|h| h.far),
            pieces: state.pieces.as_ref().map(|p| p.version),
        })
    }
    /// Check both halves of the cache without cloning the overrides.
    pub fn rests(root: &Root, state: &world::Presentation, parent: Mat4, driven: bool) -> bool {
        root.look.is_some() && root.look == Self::new(root, state, parent, driven)
            && root.dress.as_ref().is_some_and(|dress| dress.matches(state))
    }
}
/// A box of the bounce light and the planes that tighten it.
pub(super) type Leaf = (BoxProxy, Option<BoxProxy>);
/// How a piece stands in the bounce light: as one box, or as several while
/// there is room for them.
#[derive(Default)]
pub(super) struct Leaves {
    whole: Option<BoxProxy>,
    whole_plane: Option<(usize, BoxProxy)>,
    split: Vec<BoxProxy>,
    /// Each with the place of its box in `split`.
    split_planes: Vec<(usize, BoxProxy)>,
    /// The room that the split ones ask for. The largest number keeps it whole.
    pub count: usize,
    /// Compact groups assume each fixed prop takes at most one proxy. Large
    /// tiles use the ordered pass so they can honor the global split budget.
    pub large_tile: bool,
}
impl Leaves {
    pub fn new(whole: Option<Leaf>, split: Vec<Leaf>, count: usize) -> Self {
        Self {
            whole: whole.map(|l| l.0),
            whole_plane: whole.and_then(|l| l.1).map(|p| (0, p)),
            split_planes: split.iter().enumerate().filter_map(|(i, l)| Some((i, l.1?))).collect(),
            split: split.into_iter().map(|l| l.0).collect(),
            count,
            large_tile: false,
        }
    }
    /// How many boxes and planes that are while it is whole, and while it is split.
    pub fn takes(&self) -> [[u32; 2]; 2] {
        [false, true].map(|split| [self.boxes(split).len(), self.planes(split).len()].map(|n| n as u32))
    }
    /// Whether there is room for the split ones after `len` boxes.
    pub fn splits(&self, len: usize, limit: usize) -> bool {
        self.count.checked_add(len).is_some_and(|n| n <= limit)
    }
    pub fn boxes(&self, split: bool) -> &[BoxProxy] {
        if split { &self.split } else { self.whole.as_slice() }
    }
    /// The planes, each with the place of its box.
    pub fn planes(&self, split: bool) -> &[(usize, BoxProxy)] {
        if split { &self.split_planes } else { self.whole_plane.as_slice() }
    }
}
/// A piece as it is drawn, whether it is in view or not.
#[derive(Clone, Copy)]
pub(super) struct Made {
    /// With its place as that of the last frame, and glowing steadily.
    pub object: Object,
    /// Where its baked light lies while it stands like this, or 0. Whether
    /// that light holds under the sun of a frame is asked when it is drawn.
    pub light: u32,
    pub start: u32,
    pub count: u32,
    pub program: Program,
    pub masked: bool,
    pub deferred: bool,
    /// Drawn after everything solid.
    pub clear: bool,
    /// Gathers in the map of soft shadows.
    pub haze: bool,
    /// Glass whose thin panes may draw one side for both.
    pub flat: bool,
    pub foliage: bool,
    pub strand: bool,
    pub slab: bool,
    pub wind: bool,
    /// Its material moves its vertices.
    pub bulges: bool,
    pub custom_masked: bool,
    pub shadow_masked: bool,
    pub shadow_master: u32,
    /// Whether it casts a shadow in a traced picture.
    #[cfg(any(test, feature = "path-tracer"))]
    pub traced: bool,
    #[cfg(any(test, feature = "path-tracer"))]
    pub blend: bool,
    pub family: usize,
    pub weight: f32,
    pub roughness: f32,
    /// How much of a shadow it casts. Clear glass casts none, nor does what
    /// its material keeps from it.
    pub shade: f32,
    pub glow_map: u32,
    pub texture: Option<u32>,
    pub emissive: Option<u32>,
    pub relief: Option<u32>,
    pub second: Option<u32>,
    /// Of all that shapes its shadow, but for the wind and what bends it.
    /// `place` also leaves out the mesh of its detail level.
    pub place: u64,
    pub stamp: u64,
}
/// Where a piece is seen this frame.
#[derive(Clone, Copy, Default)]
pub(super) struct Hits {
    pub visible: bool,
    /// By the shadow maps of lamps.
    pub near: bool,
    pub cascades: [bool; crate::cascades::CASCADES],
    /// By the map of soft shadows.
    pub haze: bool,
}
impl Hits {
    pub fn sun(&self) -> bool {
        self.cascades.contains(&true)
    }
    pub fn any(&self) -> bool {
        self.visible || self.near || self.haze || self.sun()
    }
}
/// A piece on its way to the lists of this frame.
pub(super) struct Sent {
    pub made: Made,
    pub hits: Hits,
    pub matrix: Mat4,
    pub old: Mat4,
    pub bounds: Bounds,
    /// The bounds with the plants pressed down.
    pub reach: Bounds,
    pub joints: u32,
    pub morph: u32,
    pub sim: bool,
}
/// A piece worked out in this frame that nobody keeps. One that is out of
/// view still stands in the bounce light.
pub(super) struct Fresh {
    pub index: usize,
    pub leaves: Option<Leaves>,
    /// Whether its boxes are those that its part holds, see `beat::Held`.
    pub held: bool,
    pub made: Option<Sent>,
}
/// For a material with a program of its own, the epoch of the materials that it
/// was last compared in, the stamp of what was made from it, and the rows of the
/// values that the actor lays over it.
#[derive(Default)]
pub(super) struct Stamp(Option<(u64, Option<u64>)>, Option<(u32, u64)>);
impl Stamp {
    /// `program`: that of the material, if it has one, by its name. Its values are in the rows from `base` on.
    pub fn of(custom: Option<&crate::materials::custom::Parameters>, program: Option<Option<&str>>, base: u32) -> Self {
        let stamp = program.map(|id| custom.map_or((0, None), |c| (c.epoch(), id.and_then(|id| c.stamp(id)))));
        Self(stamp, program.and(custom).and_then(|c| c.own(base)))
    }
    /// A change of actor parameters can reuse its master without retaining
    /// its old dynamic allocation. A material reload takes the full path.
    pub fn current(&self, custom: &crate::materials::custom::Parameters, id: &str) -> bool {
        // holds() advances the epoch even on a failed lookup. The
        // original stamp is authoritative on an ordered retry.
        matches!(self.0, Some((epoch, Some(stamp))) if epoch == custom.epoch() && custom.stamp(id) == Some(stamp))
    }
    /// Dynamic rows must be visited every picture to keep their own slots alive.
    /// Static slots are stable within a material epoch.
    pub fn stationary(&self) -> Option<Option<u64>> {
        self.1.is_none().then_some(self.0.map(|(epoch, _)| epoch))
    }
    /// Whether the material has not changed since.
    pub fn holds(&mut self, custom: Option<&crate::materials::custom::Parameters>, id: Option<&str>) -> bool {
        let Some((epoch, stamp)) = &mut self.0 else { return true };
        let Some(custom) = custom else { return false };
        let before = std::mem::replace(epoch, custom.epoch());
        self.1.is_none_or(|own| custom.keeps(own)) && (before == *epoch || *stamp == id.and_then(|id| custom.stamp(id)))
    }
}
/// What stays unchanged in a prepared row, shared with single-worker prop traversal.
pub(super) struct Prepared {
    pub made: Made,
    pub leaves: Option<Leaves>,
}
pub(super) struct Row {
    /// The box of a piece that sways, in still air.
    still: Option<(Bounds, art::visual::wind::Wind)>,
    /// In the world and in the wind of this frame, without and with the bends.
    pub bounds: Bounds,
    pub reach: Bounds,
    /// What it fills in the bounce light, which is less than it may reach.
    pub solid: Bounds,
    /// Whether the rest of the row is known.
    pub ready: bool,
    pub program: Stamp,
    /// `None` for a piece that cannot be seen at all.
    pub prepared: Option<std::sync::Arc<Prepared>>,
}
impl Row {
    pub fn leaves(&self) -> Option<&Leaves> {
        self.prepared.as_ref()?.leaves.as_ref()
    }
    /// Whether the row is known and its material has not changed since.
    pub fn holds(&mut self, custom: Option<&crate::materials::custom::Parameters>, id: Option<&str>) -> bool {
        self.ready = self.ready && self.program.holds(custom, id);
        self.ready
    }
    /// Its one box in the bounce light, which leans with the wind.
    pub fn whole(&self, mut proxy: BoxProxy) -> BoxProxy {
        if self.still.is_some() {
            let (lo, hi) = thick(self.solid);
            proxy.min[..3].copy_from_slice(&lo.to_array());
            proxy.max[..3].copy_from_slice(&hi.to_array());
        }
        proxy
    }
}
/// The corners of a box that the bounce light cannot miss.
pub(super) fn thick(b: Bounds) -> (Vec3, Vec3) {
    let half = ((b.hi - b.lo) * 0.5).max(Vec3::splat(0.015));
    (b.center() - half, b.center() + half)
}
/// The pieces of a rigid part, including fragments whose joint addresses
/// stay valid for every frame of the same fracture version.
pub(super) struct Rest {
    bounds: Bounds,
    pub sways: bool,
    /// What the rows were made for: where the model starts, where the detailed
    /// mesh does and which of its levels is drawn, if one is, and whether the
    /// traced scene holds the part.
    made_for: (u32, Option<(u32, u8)>, bool),
    pub rows: Vec<Row>,
}
impl Rest {
    /// Keep the boxes of a part whose pieces stay as they are for as long as
    /// its actor does. `now` has them as they are in this wind.
    pub fn new(model: &Model, volume: &[Volume], place: Mat4, now: &[(Mat4, Bounds, Option<Bounds>, Bounds, Bounds)], wind: f32, settled: bool) -> Option<Self> {
        let suits = model.strand_pixels <= 0. && (settled || model.rig.is_empty())
            && model.pieces.iter().all(|p| p.morph.is_none() && p.tress.is_none()
                && if settled { p.skin.is_some() && p.material.wind.is_none() } else { p.skin.is_none() && p.node.is_none() });
        let rows: Vec<Row> = model.pieces.iter().zip(volume).zip(now).filter(|_| suits).map(|((piece, volume), &(_, bounds, _, reach, solid))| Row {
            still: piece.material.wind.map(|w| (volume.in_world(place, None, None), w)),
            bounds, reach, solid, ready: false, program: Stamp::default(), prepared: None,
        }).collect();
        let sways = rows.iter().any(|r| r.still.is_some());
        let mut all = Bounds::default();
        rows.iter().for_each(|r| all.union(r.bounds));
        // More than the wind moves a piece that this does not lead back to.
        // One that small may be too small for the bounce light at times.
        let holds = rows.iter().all(|r| r.still.is_none_or(|(b, w)| b.radius() > 0.015 && blown(b, w, wind) == r.bounds));
        (suits && holds).then_some(Self { bounds: all, sways, made_for: (0, None, false), rows })
    }
    /// Move the plants to this wind. Returns the bounds without and with the bends.
    pub fn blow(&mut self, wind: f32, bends: &[crate::bends::Row]) -> (Bounds, Bounds) {
        if !self.sways {
            return (self.bounds, self.bounds);
        }
        let (mut all, mut seen) = (Bounds::default(), Bounds::default());
        for row in &mut self.rows {
            if let Some((still, w)) = row.still {
                row.bounds = blown(still, w, wind);
                row.solid = swept(still, w, wind);
                let (lo, hi) = crate::bends::pad(bends, row.bounds.lo, row.bounds.hi);
                row.reach = Bounds { lo, hi };
            }
            all.union(row.bounds);
            seen.union(row.reach);
        }
        (all, seen)
    }
    /// A single rigid piece has the same box as its part. Both stay put.
    pub fn fixed(&self) -> Option<Bounds> {
        (!self.sways && self.rows.len() == 1).then_some(self.bounds)
    }
    pub fn fits(&self, base: u32, high: Option<(u32, u8)>, traced: bool) -> bool {
        self.made_for == (base, high, traced)
    }
    /// Forget the rows when they were made for something else.
    pub fn fit(&mut self, base: u32, high: Option<(u32, u8)>, traced: bool) {
        let now = (base, high, traced);
        if std::mem::replace(&mut self.made_for, now) != now {
            self.rows.iter_mut().for_each(|r| r.ready = false);
        }
    }
}
/// The box of a piece in still air and where this wind leans it on average. The
/// wind is a little different in every frame. Whole steps let the box stay the
/// same in most of them, and with it the light that meets it.
pub(super) fn swept(mut still: Bounds, by: art::visual::wind::Wind, wind: f32) -> Bounds {
    let lean = (by.mean_lean(wind) * 64.).round() / 64.;
    still.union(Bounds { lo: still.lo + lean, hi: still.hi + lean });
    still
}
/// The box of a piece in still air, as far as this wind can move it.
pub(super) fn blown(mut still: Bounds, by: art::visual::wind::Wind, wind: f32) -> Bounds {
    let reach = by.max_displacement(wind);
    if reach > 0. {
        still.lo -= Vec3::splat(reach);
        still.hi += Vec3::splat(reach);
    }
    still
}
