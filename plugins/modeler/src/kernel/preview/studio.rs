//! Take the pictures: build each pose once, light it, paint and annotate.
use super::{
    At, Lens, Picture, Shot,
    camera::{Camera, Frame},
    canvas, close,
    light::{Dome, Studio},
    pair::Wear,
    overlay::{self, Mark},
    paint::{Style, Tile, paint},
    raster::{EMPTY, INSIDE},
    scene::{Scene, Stock},
    values::{self, Colours},
};
use crate::kernel::{
    organic::skin,
    solid::Bounds,
    check::{Finding, Level},
    fault::{Fault, Result, nearest},
    model::Model,
    photo,
};
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::sync::Arc;

const SMALLEST: u32 = 64;
const LARGEST: u32 = 4096;
/// More marks than this hide the model.
const MARKS: usize = 24;

/// What a picture is of.
pub struct Subject {
    pub scene: Scene,
    /// The parts it is about. Others are drawn faintly.
    pub solid: Vec<bool>,
    /// What has to fit in the frame, relative to the scene's centre.
    pub points: Vec<DVec3>,
    /// A close-up that says how many metres it shows, and around where.
    wide: Option<(DVec3, f64)>,
    /// The way a close-up's surface faces.
    facing: Option<DVec3>,
}
/// The scene and lighting that several tiles can share.
pub struct Stage {
    pub subject: Subject,
    dome: Dome,
    /// A sphere around the subject.
    middle: glam::Vec3,
    radius: f32,
    /// The subject covers every pose, so its size is not the model's.
    steady: bool,
}

/// One finished tile.
pub struct Taken {
    pub picture: Picture,
    /// For a tile coloured by name: the name's number at each pixel.
    pub shown: Vec<u32>,
}

/// `names` groups parts or surfaces for the styles that colour by name.
/// `steady` keeps the frame and the floor the same for every pose.
pub fn draw(
    model: &Model,
    shots: &[Shot],
    tile: [u32; 2],
    marks: &[Finding],
    style: Style,
    names: &[u32],
    steady: bool,
) -> Result<Vec<Taken>> {
    let of = admit(model, shots, tile)?;
    let stock = Stock::of(model);
    let leads: Vec<usize> = (0..shots.len()).filter(|&i| of[i] == i).collect();
    let stages: Vec<Result<Stage>> = leads
        .par_iter()
        .map(|&l| {
            // A bent skin has other normals, so nothing of the stock fits.
            match moved(model, &shots[l])? {
                Some(bent) => Stage::new(&bent, &Stock::of(&bent), &shots[l], None),
                None => Stage::new(model, &stock, &shots[l], None),
            }
        })
        .collect();
    let mut stages: Vec<Stage> = stages.into_iter().collect::<Result<_>>()?;
    if steady {
        settle(&mut stages);
    }
    Ok((0..shots.len())
        .into_par_iter()
        .map(|i| stages[leads.iter().position(|&l| l == of[i]).unwrap_or(0)].take(model, &shots[i], tile, marks, (style, names)))
        .collect())
}

/// Give all of them one frame and one floor.
pub fn settle(stages: &mut [Stage]) {
    let all: Vec<DVec3> = stages.iter().flat_map(|s| s.subject.points.iter().map(|&p| p + s.subject.scene.center)).collect();
    let floor = stages.iter().map(|s| f64::from(s.subject.scene.floor) + s.subject.scene.center.y).fold(f64::INFINITY, f64::min);
    for s in stages {
        s.steady = true;
        let center = s.subject.scene.center;
        s.subject.points = all.iter().map(|&p| p - center).collect();
        s.subject.scene.floor = (floor - center.y) as f32;
    }
}

/// Views of the surface for each shot. They have no light, so nothing of the
/// studio is set up for them.
pub fn values(model: &Model, shots: &[Shot], size: [u32; 2], views: &[&str], colours: Colours) -> Result<Vec<Vec<Picture>>> {
    let of = admit(model, shots, size)?;
    if views.is_empty() {
        return Ok(shots.iter().map(|_| vec![]).collect());
    }
    let stock = Stock::of(model);
    let subject = |i: usize| match moved(model, &shots[i])? {
        Some(bent) => Subject::new(&bent, &Stock::of(&bent), &shots[i], None),
        None => Subject::new(model, &stock, &shots[i], None),
    };
    let leads: Vec<usize> = (0..shots.len()).filter(|&i| of[i] == i).collect();
    let subjects: Vec<Subject> = leads.par_iter().map(|&i| subject(i)).collect::<Vec<Result<_>>>().into_iter().collect::<Result<_>>()?;
    let one = |i: usize| {
        let (shot, subject) = (&shots[i], &subjects[leads.iter().position(|&l| l == of[i]).unwrap_or(0)]);
        let camera = subject.camera(shot, size);
        let tile = Tile {
            scene: &subject.scene,
            camera: &camera,
            size: size.map(|x| x as usize),
            style: Style::Studio,
            wire: shot.wireframe,
            names: &[],
            solid: subject.solid.clone(),
        };
        let (drawn, depth) = values::paint(&tile, views, colours);
        let middle = match &shot.lens {
            Lens::Camera(c) => c.eye.distance(c.target),
            _ => camera.depth(overlay::around(&subject.points).0.as_dvec3()),
        };
        let text = subject.label(shot, &camera, size, !camera.perspective);
        let label = |(rgba, view): (Vec<u8>, &&str)| {
            let mut out = Picture { width: size[0], height: size[1], rgba };
            overlay::scale_bar(&mut out, &camera, middle, true);
            overlay::axes(&mut out, &camera, &depth);
            out.plate(0, 0, overlay::letters(size), &format!("{view}: {text}"));
            out
        };
        drawn.into_iter().zip(views).map(label).collect()
    };
    Ok((0..shots.len()).into_par_iter().map(one).collect())
}

/// Refuse what cannot be drawn. For each shot, returns the first one that shows
/// the same thing in the same pose.
pub fn admit(model: &Model, shots: &[Shot], tile: [u32; 2]) -> Result<Vec<usize>> {
    if tile.iter().any(|x| !(SMALLEST..=LARGEST).contains(x)) {
        return Err(Fault::new(
            "tile_size",
            format!("A tile of {} by {} pixels is outside {SMALLEST} to {LARGEST}.", tile[0], tile[1]),
        )
        .fix("Use 512 by 512."));
    }
    if model.triangles() == 0 {
        return Err(
            Fault::new("empty_model", "The model has no triangles to draw.").fix("Give at least one part a shape.")
        );
    }
    for shot in shots {
        check(model, shot)?;
    }
    // Tiles that differ only in lens share a stage.
    let same = |a: &Shot, b: &Shot| a.pose == b.pose && a.bones == b.bones && a.clip == b.clip && a.section == b.section && a.focus == b.focus && a.close == b.close;
    Ok(shots.iter().map(|b| shots.iter().position(|a| same(a, b)).unwrap_or(0)).collect())
}
/// The model at a moment of a clip and with bones bent, if a shot asks for it.
pub fn moved(model: &Model, shot: &Shot) -> Result<Option<Model>> {
    let moment = shot.clip.as_ref().map(|(clip, time)| skin::moment(model, clip, *time)).transpose()?;
    Ok(if shot.bones.is_empty() { moment } else { Some(skin::pose(moment.as_ref().unwrap_or(model), &shot.bones)) })
}

fn check(model: &Model, shot: &Shot) -> Result<()> {
    let names = || model.parts.iter().map(|p| p.name.as_str());
    let known = |name: &str, field: &str| {
        if model.find(name).is_some() {
            return Ok(());
        }
        let list = names().take(20).collect::<Vec<_>>().join(", ");
        let fault = Fault::new("unknown_part", format!("`{field}` names `{name}`, but the parts are: {list}."));
        Err(match nearest(name, names()) {
            Some(n) => fault.fix(format!("`{n}`")),
            None => fault.fix("Use one of the listed names."),
        })
    };
    let bones: Vec<&str> = model.skeleton.iter().flat_map(|s| &s.bones).map(|b| b.name.as_str()).collect();
    shot.focus.iter().filter(|n| !bones.contains(&n.as_str())).try_for_each(|n| known(n, "focus"))?;
    shot.pose.keys().try_for_each(|n| known(n, "pose"))?;
    match shot.bones.keys().find(|n| !bones.contains(&n.as_str())) {
        None => Ok(()),
        Some(_) if bones.is_empty() => {
            Err(Fault::new("no_bones", "This model has no rig, so no bone can turn.").fix("Leave the bones out of the pose, or give the recipe a `rig([...])`."))
        }
        Some(n) => Err(Fault::new("unknown_bone", format!("There is no bone `{n}`. Bones: {}.", bones.join(", ")))
            .fix(nearest(n, bones.iter().copied()).map_or("Use one of the listed names.".into(), |b| format!("`{b}`")))),
    }
}

/// A frame around the named bones: a ball half as wide as each is long.
fn around_bones(model: &Model, focus: &[String]) -> Option<Vec<DVec3>> {
    let bones = model.skeleton.iter().flat_map(|s| &s.bones).filter(|b| focus.contains(&b.name));
    let out: Vec<DVec3> = bones
        .flat_map(|b| {
            let r = b.head.distance(b.tail) * 0.5;
            let ways = [DVec3::X, DVec3::Y, DVec3::Z].map(|d| d * r);
            [b.head, b.tail].into_iter().flat_map(move |p| ways.into_iter().flat_map(move |w| [p - w, p + w]))
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

impl Subject {
    pub fn new(model: &Model, stock: &Stock, shot: &Shot, wear: Option<Arc<Wear>>) -> Result<Self> {
        let scene = Scene::build(model, stock, shot, wear);
        let whole = !shot.focus.iter().any(|n| model.find(n).is_some());
        let mut solid: Vec<bool> = model.parts.iter().map(|p| whole || shot.focus.contains(&p.name)).collect();
        // A group without a shape of its own means the parts that hang from it.
        for (i, p) in model.parts.iter().enumerate() {
            if p.parent.is_some_and(|up| !whole && solid[up] && model.parts[up].solid.is_empty()) {
                solid[i] = true;
            }
        }
        let place = shot.close.as_ref().map(|c| close::find(model, &model.world(&shot.pose), c)).transpose()?;
        let points = match around_bones(model, &shot.focus) {
            _ if place.is_some() => place.iter().flat_map(close::Place::points).map(|p| p - scene.center).collect(),
            Some(points) if whole => {
                // No wider than the model.
                let all = scene.points(|_| true);
                let ends = Bounds::of(all.iter().copied()).unwrap_or(Bounds { min: DVec3::ZERO, max: DVec3::ZERO });
                points.into_iter().map(|p| (p - scene.center).clamp(ends.min, ends.max)).collect()
            }
            _ => scene.points(|i| solid[i]),
        };
        if points.is_empty() {
            let fault = Fault::new("nothing_to_draw", "Nothing of the chosen parts is left to draw.");
            return Err(if shot.section.is_some() {
                fault.fix("The section removes the side its normal points to. Reverse the normal or move the point.")
            } else {
                fault.fix("Focus on a part that has a shape.")
            });
        }
        let wide = place.as_ref().zip(shot.close.as_ref().and_then(|c| c.size)).map(|(p, size)| (p.at - scene.center, size));
        Ok(Self { scene, solid, points, wide, facing: place.and_then(|p| p.normal) })
    }

    /// A hero view of a cut must face the cut, or it shows nothing new. One of a
    /// surface must face that. A place to stand is given in the model's space.
    pub fn lens(&self, lens: &Lens) -> Lens {
        if let Lens::Stand { from, to } = lens {
            let [from, to] = [from, to].map(|p| (DVec3::from(*p) - self.scene.center).to_array());
            return Lens::Stand { from, to };
        }
        if let Lens::Camera(c) = lens {
            return Lens::Camera(photo::Camera { eye: c.eye - self.scene.center, target: c.target - self.scene.center, ..*c });
        }
        let normal = self.scene.plane.map(|p| p.1.as_dvec3()).or(self.facing);
        let (Lens::Hero, Some(normal)) = (lens, normal) else { return lens.clone() };
        let [azimuth, elevation] = Lens::Hero.angles();
        let options = [azimuth, -azimuth, 180. - azimuth, 180. + azimuth]
            .into_iter()
            .flat_map(|a| [elevation, -elevation].map(|e| Lens::Orbit { azimuth: a, elevation: e }));
        let facing = |l: &Lens| {
            let [a, e] = l.angles().map(f64::to_radians);
            DVec3::new(libm::sin(a) * libm::cos(e), libm::sin(e), -libm::cos(a) * libm::cos(e)).dot(normal)
        };
        // The earliest option wins a tie, so the usual view is preferred.
        options.fold(Lens::Hero, |best, l| if facing(&l) > facing(&best) + 0.05 { l } else { best })
    }

    /// The camera of a shot, for a tile of this size.
    pub fn camera(&self, shot: &Shot, size: [u32; 2]) -> Camera {
        let [w, h] = size.map(f64::from);
        let [top, bottom] = overlay::margins(size);
        let side = w * 0.05;
        let frame = Frame { min: DVec2::new(side, top + h * 0.02), max: DVec2::new(w - side, h - bottom - h * 0.02) };
        let lens = self.lens(&shot.lens);
        self.framed(&lens, size, Camera::fit(&lens, &self.points, h, frame))
    }

    /// What the request says about the frame goes before what fits.
    pub fn framed(&self, lens: &Lens, size: [u32; 2], fit: Camera) -> Camera {
        let [w, h] = size.map(f64::from);
        match (lens, self.wide) {
            (Lens::Camera(c), _) => Camera::known(c, DVec2::new(w, h)),
            (Lens::Stand { .. }, _) | (_, None) => fit,
            (_, Some((at, metres))) => fit.across(at, metres, w),
        }
    }

    /// `sized` adds how wide and high the subject is, for a parallel view.
    pub fn label(&self, shot: &Shot, camera: &Camera, size: [u32; 2], sized: bool) -> String {
        let mut name = if shot.label.is_empty() { shot.lens.name() } else { shot.label.clone() };
        if shot.label.is_empty() && !shot.focus.is_empty() {
            name += &format!(" of {}", shot.focus.join(", "));
        }
        if shot.label.is_empty()
            && let Some(At::Named(place)) = shot.close.as_ref().map(|c| &c.at)
        {
            name += &format!(" of {place}");
        }
        if shot.label.is_empty() && shot.section.is_some() {
            name += ", cut";
        }
        // Keep clear of the axes, which may stand in the other corner.
        let most = (size[0] as i32 * 3 / 4 / (overlay::letters(size) * canvas::ADVANCE)).max(8) as usize;
        if name.chars().count() > most {
            name = name.chars().take(most - 2).chain("..".chars()).collect();
        }
        if !sized {
            return name;
        }
        let (mut lo, mut hi) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
        for p in &self.points {
            let q = DVec2::new(p.dot(camera.right), p.dot(camera.up));
            (lo, hi) = (lo.min(q), hi.max(q));
        }
        format!("{name}  {} x {}", overlay::metres(hi.x - lo.x), overlay::metres(hi.y - lo.y))
    }
}

impl Stage {
    pub fn new(model: &Model, stock: &Stock, shot: &Shot, wear: Option<Arc<Wear>>) -> Result<Self> {
        let subject = Subject::new(model, stock, shot, wear)?;
        let (middle, radius) = overlay::around(&subject.points);
        let dome = Dome::new(&subject.scene, &|part| subject.solid[part as usize], middle, radius);
        Ok(Self { subject, dome, middle, radius, steady: false })
    }

    pub fn take(
        &self,
        model: &Model,
        shot: &Shot,
        size: [u32; 2],
        marks: &[Finding],
        (style, names): (Style, &[u32]),
    ) -> Taken {
        let [w, h] = size.map(f64::from);
        let camera = self.subject.camera(shot, size);
        let chosen = |part: u32| self.subject.solid[part as usize];
        let studio = Studio::new(&self.subject.scene, &camera, &chosen, self.middle, self.radius);
        let tile = Tile {
            scene: &self.subject.scene,
            camera: &camera,
            size: size.map(|x| x as usize),
            style,
            wire: shot.wireframe,
            names,
            solid: self.subject.solid.clone(),
        };
        let painted = paint(&tile, &self.dome, &studio);
        let mut out = Picture { width: size[0], height: size[1], rgba: painted.rgba };
        let tag = |id: u32| self.subject.scene.tags.get((id & !INSIDE) as usize);
        let shown = match style {
            Style::Studio | Style::Silhouette => vec![],
            Style::Parts => painted.ids.iter().map(|&id| tag(id).map_or(EMPTY, |t| names[t.part as usize])).collect(),
            Style::Surfaces => {
                painted.ids.iter().map(|&id| tag(id).map_or(EMPTY, |t| names[t.surface as usize])).collect()
            }
        };
        if style == Style::Silhouette {
            return Taken { picture: out, shown };
        }
        let depth = match &shot.lens {
            Lens::Camera(c) => c.eye.distance(c.target),
            _ => camera.depth(self.middle.as_dvec3()),
        };
        let s = overlay::letters(size);
        overlay::scale_bar(&mut out, &camera, depth, false);
        let axes = overlay::axes(&mut out, &camera, &painted.depth);
        let text = self.subject.label(shot, &camera, size, !camera.perspective && !self.steady);
        let plate = out.plate(0, 0, s, &text);
        let marks = self.marks(model, marks);
        let taken = [[0, 0, plate[0], plate[1]], [0, h as i32 - 18 * s, (w * 0.36) as i32, 18 * s], axes];
        let list = overlay::point_at(size, &camera, &painted.depth, &marks);
        overlay::callouts(&mut out, &list, &taken);
        Taken { picture: out, shown }
    }

    fn marks(&self, model: &Model, marks: &[Finding]) -> Vec<Mark> {
        let place = |f: &Finding| {
            f.at.map(|p| DVec3::from_array(p) - self.subject.scene.center).or_else(|| {
                let part = f.parts.iter().find_map(|n| model.find(n))?;
                let points = self.subject.scene.points(|i| i == part);
                (!points.is_empty()).then(|| overlay::middle(&points))
            })
        };
        marks
            .iter()
            .enumerate()
            // A note asks for nothing. Twenty of them would cover the model.
            .filter(|(_, f)| f.level != Level::Note)
            .take(MARKS)
            .filter_map(|(i, f)| Some(Mark { number: i + 1, level: f.level, at: place(f)? }))
            // Nothing is left to point at on the removed side of a cut.
            .filter(|m| self.subject.scene.plane.is_none_or(|(p, n)| (m.at.as_vec3() - p).dot(n) < self.radius * 0.01))
            .collect()
    }
}
