//! Where the picture is taken from. Standard views are orthographic, so
//! proportions can be read off them. The others use a long lens.
use super::Lens;
use crate::kernel::photo;
use glam::{DMat3, DVec2, DVec3};

/// Focal length in picture heights. About 24 degrees from top to bottom.
const FOCAL: f64 = 2.35;
/// For someone who stands beside the model, about 50 degrees.
const WIDE: f64 = 1.07;

#[derive(Clone, Debug)]
pub struct Camera {
    pub right: DVec3,
    pub up: DVec3,
    /// From the scene toward the eye.
    pub back: DVec3,
    /// For an orthographic view, any point on the plane where depth is zero.
    pub eye: DVec3,
    pub perspective: bool,
    /// Pixels for one metre, or the focal length in pixels with perspective.
    pub scale: f64,
    /// Where the view axis meets the picture, in pixels from the top left.
    pub middle: DVec2,
    /// Nearest visible depth in metres. Only perspective needs one.
    pub near: f64,
}

/// The part of a tile that the subject may cover, in pixels.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub min: DVec2,
    pub max: DVec2,
}

impl Lens {
    /// Degrees around from the front toward the model's right, then up.
    pub fn angles(&self) -> [f64; 2] {
        match *self {
            Self::Hero => [38., 24.],
            Self::Front => [0., 0.],
            Self::Right => [90., 0.],
            Self::Back => [180., 0.],
            Self::Left => [270., 0.],
            Self::Top => [0., 90.],
            Self::Bottom => [0., -90.],
            Self::Orbit { azimuth, elevation } => [azimuth, elevation.clamp(-90., 90.)],
            Self::Stand { from, to } => {
                let back = (DVec3::from(from) - DVec3::from(to)).normalize_or(DVec3::NEG_Z);
                [libm::atan2(back.x, -back.z), libm::asin(back.y.clamp(-1., 1.))].map(f64::to_degrees)
            }
            Self::Camera(c) => Self::Stand { from: c.eye.to_array(), to: c.target.to_array() }.angles(),
        }
    }
    pub fn perspective(&self) -> bool {
        matches!(self, Self::Hero | Self::Orbit { .. } | Self::Stand { .. } | Self::Camera(_))
    }
    pub fn name(&self) -> String {
        match self {
            Self::Hero => "hero".into(),
            Self::Front => "front".into(),
            Self::Back => "back".into(),
            Self::Left => "left".into(),
            Self::Right => "right".into(),
            Self::Top => "top".into(),
            Self::Bottom => "bottom".into(),
            Self::Orbit { azimuth, elevation } => format!("orbit {azimuth:.0} {elevation:.0}"),
            Self::Stand { from: [x, y, z], .. } => format!("from {x:.1} {y:.1} {z:.1}"),
            Self::Camera(c) => format!("camera {:.1}\u{b0}", c.fov),
        }
    }
}

impl Camera {
    /// Fit every point inside the frame, touching it on at least two sides.
    pub fn fit(lens: &Lens, points: &[DVec3], height: f64, frame: Frame) -> Self {
        Self::through(lens, points, height, frame, lens.perspective().then_some(FOCAL))
    }
    /// The same through a lens of another length. None takes a parallel view.
    pub fn through(lens: &Lens, points: &[DVec3], height: f64, frame: Frame, focal: Option<f64>) -> Self {
        let [azimuth, elevation] = lens.angles().map(f64::to_radians);
        let ((sa, ca), (se, ce)) = (libm::sincos(azimuth), libm::sincos(elevation));
        let back = DVec3::new(sa * ce, se, -ca * ce);
        // At the poles this keeps the front at the bottom of the picture.
        let up = DVec3::new(-sa * se, ce, ca * se);
        let right = up.cross(back);
        let turn = DMat3::from_cols(right, up, back).transpose();
        let (size, middle) = (frame.max - frame.min, (frame.min + frame.max) * 0.5);
        let mut camera =
            Self { right, up, back, eye: DVec3::ZERO, perspective: focal.is_some(), scale: 1., middle, near: 0. };
        let (mut lo, mut hi) = (DVec3::INFINITY, DVec3::NEG_INFINITY);
        for &p in points {
            let q = turn * p;
            lo = lo.min(q);
            hi = hi.max(q);
        }
        if !lo.is_finite() {
            (lo, hi) = (DVec3::splat(-0.5), DVec3::splat(0.5));
        }
        let extent = (hi - lo).max_element().max(1e-6);
        let Some(focal) = focal else {
            let fit = |pixels: f64, metres: f64| pixels / metres.max(extent * 1e-5);
            camera.scale = fit(size.x, hi.x - lo.x).min(fit(size.y, hi.y - lo.y));
            let center = (lo + hi) * 0.5;
            camera.eye = right * center.x + up * center.y + back * hi.z;
            return camera;
        };
        if let Lens::Stand { from, .. } = lens {
            camera.scale = height * WIDE;
            camera.eye = DVec3::from(*from);
            camera.near = 0.02;
            return camera;
        }
        camera.scale = height * focal;
        // Each side of the frame bounds the eye by one plane. The two planes of
        // an axis meet at the closest eye that still sees everything.
        let half = size * 0.5 / camera.scale;
        let mut side = [f64::NEG_INFINITY; 4];
        for &p in points {
            let q = turn * p;
            for (s, x) in
                side.iter_mut().zip([q.x + half.x * q.z, -q.x + half.x * q.z, q.y + half.y * q.z, -q.y + half.y * q.z])
            {
                *s = s.max(x);
            }
        }
        if points.is_empty() {
            side = [0.5 + half.x, 0.5 + half.x, 0.5 + half.y, 0.5 + half.y];
        }
        let z =
            ((side[0] + side[1]) / (2. * half.x)).max((side[2] + side[3]) / (2. * half.y)).max(hi.z + extent * 0.05);
        camera.eye = right * ((side[0] - side[1]) * 0.5) + up * ((side[2] - side[3]) * 0.5) + back * z;
        camera.near = (z - hi.z) * 0.2;
        camera
    }
    /// One that is known in full, for a picture of this size.
    pub fn known(c: &photo::Camera, size: DVec2) -> Self {
        let [right, up, forward] = c.axes();
        let scale = size.y * 0.5 / libm::tan(c.fov.to_radians() * 0.5);
        let near = (c.eye.distance(c.target) * 0.01).min(0.02);
        Self { right, up, back: -forward, eye: c.eye, perspective: true, scale, middle: size * 0.5, near }
    }
    /// The same direction and lens, with `metres` across a picture that is
    /// `width` pixels wide, at the distance of `at`, which is in the middle.
    pub fn across(mut self, at: DVec3, metres: f64, width: f64) -> Self {
        if self.perspective {
            let far = self.scale * metres / width;
            self.eye = at + self.back * far;
            self.near = far * 0.1;
        } else {
            self.scale = width / metres;
            self.eye = self.right * at.dot(self.right) + self.up * at.dot(self.up) + self.back * self.eye.dot(self.back);
        }
        self
    }
    pub fn depth(&self, p: DVec3) -> f64 {
        (self.eye - p).dot(self.back)
    }
    /// Pixels from the top left, then depth in metres.
    pub fn project(&self, p: DVec3) -> DVec3 {
        let d = p - self.eye;
        let depth = -d.dot(self.back);
        let k = self.scale_at(depth);
        DVec3::new(self.middle.x + d.dot(self.right) * k, self.middle.y - d.dot(self.up) * k, depth)
    }
    /// Pixels for one metre at a depth.
    pub fn scale_at(&self, depth: f64) -> f64 {
        if self.perspective { self.scale / depth } else { self.scale }
    }
    /// The line of sight through a pixel position: start and unit direction.
    pub fn ray(&self, x: f64, y: f64) -> (DVec3, DVec3) {
        let at = self.right * ((x - self.middle.x) / self.scale) - self.up * ((y - self.middle.y) / self.scale);
        if self.perspective { (self.eye, (at - self.back).normalize()) } else { (self.eye + at, -self.back) }
    }
    /// A depth that varies linearly over the picture and grows with distance.
    pub fn key(&self, depth: f64) -> f64 {
        if self.perspective { -1. / depth } else { depth }
    }
}
