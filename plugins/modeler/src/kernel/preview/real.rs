//! The same shots for the engine's own renderer. This side decides what it has
//! to draw and from where, and puts the label and the ruler of the quick
//! preview on what comes back, so both can be laid side by side.
use super::{
    Lens, Picture, Shot,
    camera::{Camera, Frame},
    overlay, rows,
    scene::Stock,
    studio::{self, Subject},
};
use crate::kernel::{
    fault::{Fault, Result},
    model::Model,
    solid::Bounds,
};
use glam::{DAffine3, DVec2, DVec3};
use std::sync::Arc;

/// The renderer's narrowest lens is 5 degrees. A lens this long stands in for
/// the parallel views: a cube's far edge is 5 percent shorter than its near one.
const LONG: f64 = 9.5;

/// The model in one pose.
pub struct Stand {
    /// Where each part is, without those that the shot leaves out.
    pub parts: Vec<Option<DAffine3>>,
    pub bounds: Bounds,
    /// The shape itself has changed, by a clip or a bent bone.
    bent: Option<Model>,
}
/// A camera of the renderer, in model space.
pub struct Eye {
    /// Index into the stands.
    pub stand: usize,
    pub eye: DVec3,
    pub target: DVec3,
    /// Degrees from the top of the picture to the bottom.
    pub fov: f64,
    /// Radians about the line of sight.
    pub roll: f64,
    pub(super) camera: Camera,
    /// The scene's middle, which that camera counts from.
    pub(super) center: DVec3,
    label: String,
    depth: f64,
    under: bool,
}
/// Everything the renderer needs for some shots.
pub struct Plan {
    pub stands: Vec<Stand>,
    pub eyes: Vec<Eye>,
    pub tile: [u32; 2],
}

/// Work out poses and cameras. A focus on parts leaves the others out, as the
/// renderer cannot draw them faintly.
pub fn plan(model: &Model, shots: &[Shot], tile: [u32; 2]) -> Result<Plan> {
    if let Some(shot) = shots.iter().find(|s| s.section.is_some() || s.wireframe) {
        let what = if shot.wireframe { "`wireframe`" } else { "`section`" };
        return Err(Fault::new("quick_only", format!("The game never shows {what}, so its renderer cannot draw it."))
            .fix("Leave `look` out for that view. The quick preview draws it."));
    }
    let of = studio::admit(model, shots, tile)?;
    // One stand serves close-ups of different places.
    let same = |a: &Shot, b: &Shot| a.pose == b.pose && a.bones == b.bones && a.clip == b.clip && a.focus == b.focus;
    let mut out = Plan { stands: vec![], eyes: vec![], tile };
    let mut subjects: Vec<(usize, Subject)> = vec![];
    for (i, shot) in shots.iter().enumerate() {
        let known = shots[..i].iter().position(|s| same(s, shot)).map(|e| out.eyes[e].stand);
        if of[i] == i {
            let bent = studio::moved(model, shot)?;
            let from = bent.as_ref().unwrap_or(model);
            let subject = Subject::new(from, &Stock::of(from), shot, None)?;
            if known.is_none() {
                let shown = |(i, m): (usize, DAffine3)| subject.solid[i].then_some(m);
                let parts = from.world(&shot.pose).into_iter().enumerate().map(shown).collect();
                let points = subject.scene.points(|i| subject.solid[i]);
                let bounds = Bounds::of(points.into_iter().map(|p| p + subject.scene.center));
                let bounds = bounds.unwrap_or(Bounds { min: DVec3::ZERO, max: DVec3::ZERO });
                out.stands.push(Stand { parts, bounds, bent });
            }
            subjects.push((i, subject));
        }
        let stand = known.unwrap_or(out.stands.len() - 1);
        if let Some((_, subject)) = subjects.iter().find(|(lead, _)| *lead == of[i]) {
            let mut eye = Eye::new(subject, stand, shot, tile);
            // One that stands on the ground and looks up still sees the ground.
            if matches!(shot.lens, Lens::Camera(_)) {
                eye.under = eye.eye.y < out.stands[stand].bounds.min.y;
            }
            out.eyes.push(eye);
        }
    }
    Ok(out)
}

impl Stand {
    /// Whether moving whole parts gives this pose.
    pub fn rigid(&self) -> bool {
        self.bent.is_none()
    }
    /// The pose as a model with nothing left to move. `model` is the one that
    /// the plan was made for, by now perhaps with its textures.
    pub fn still(&self, model: &Model) -> Model {
        let mut out = self.bent.as_ref().unwrap_or(model).clone();
        out.finish.clone_from(&model.finish);
        out.eyes = Some(crate::kernel::eye::places(&out));
        for (p, m) in out.parts.iter_mut().zip(&self.parts) {
            p.pelts = m.map_or(vec![], |m| crate::kernel::coat::carry(&p.pelts, m));
            p.solid = match m {
                Some(m) if *m == DAffine3::IDENTITY => p.solid.clone(),
                Some(m) => {
                    let mut moved = (*p.solid).clone();
                    moved.transform(*m);
                    Arc::new(moved)
                }
                None => Arc::default(),
            };
            (p.parent, p.origin, p.joint) = (None, DVec3::ZERO, None);
            // What a decal shows is in the textures by now.
            p.decals.clear();
            p.sockets.clear();
            p.colliders.clear();
        }
        out.skeleton = None;
        out.clips.clear();
        out
    }
}

impl Eye {
    /// Below the subject, so that ground would hide it.
    pub fn under(&self) -> bool {
        self.under
    }
    pub(super) fn depth(&self) -> f64 {
        self.depth
    }
    fn new(subject: &Subject, stand: usize, shot: &Shot, tile: [u32; 2]) -> Self {
        let [w, h] = tile.map(f64::from);
        // The renderer's lens looks through the middle of the picture, so the
        // free rows are as high above as below.
        let row = overlay::margins(tile).into_iter().fold(0., f64::max) + h * 0.02;
        let frame = Frame { min: DVec2::new(w * 0.05, row), max: DVec2::new(w * 0.95, h - row) };
        let lens = subject.lens(&shot.lens);
        let center = subject.scene.center;
        let camera = if lens.perspective() {
            Camera::fit(&lens, &subject.points, h, frame)
        } else {
            Camera::through(&lens, &subject.points, h, frame, Some(LONG))
        };
        let mut camera = subject.framed(&lens, tile, camera);
        let fov = 2. * libm::atan(h * 0.5 / camera.scale).to_degrees();
        let depth = match &lens {
            Lens::Camera(c) => c.eye.distance(c.target),
            _ => camera.depth(overlay::around(&subject.points).0.as_dvec3()).max(1e-3),
        };
        let label = subject.label(shot, &camera, tile, !lens.perspective());
        let dir = -camera.back;
        // The renderer's upright camera has -Z at the top when it looks
        // straight up or down.
        let up = if dir.y.abs() > 0.99995 { DVec3::NEG_Z } else { DVec3::Y };
        let side = dir.cross(up).normalize();
        let roll = -libm::atan2(camera.up.dot(side), camera.up.dot(side.cross(dir)));
        // A ruler in the middle of a parallel view was exact.
        camera.perspective = true;
        let (eye, target) = (center + camera.eye, center + camera.eye + dir * depth);
        let under = eye.y < target.y - 1e-3 * depth;
        Self { stand, eye, target, fov, roll, camera, center, label, depth, under }
    }
}

impl Plan {
    /// Label what the renderer drew, one picture for each eye, and lay it out
    /// as the quick preview does. `look` names the renderer on each. With
    /// `passes` there is one picture for each of them, eye by eye.
    pub fn sheet(&self, mut tiles: Vec<Picture>, look: &str, passes: &[String]) -> Result<Picture> {
        let each = passes.len().max(1);
        if tiles.len() != self.eyes.len() * each || tiles.iter().any(|t| [t.width, t.height] != self.tile) {
            return Err(Fault::new("wrong_pictures", "The renderer returned other pictures than it was asked for."));
        }
        for (i, tile) in tiles.iter_mut().enumerate() {
            let eye = &self.eyes[i / each];
            overlay::scale_bar(tile, &eye.camera, eye.depth, true);
            let of = passes.get(i % each).map_or(String::new(), |p| format!(" {p}"));
            tile.plate(0, 0, overlay::letters(self.tile), &format!("{look}{of}: {}", eye.label));
        }
        Ok(rows(&tiles, self.eyes.len(), each))
    }
}
