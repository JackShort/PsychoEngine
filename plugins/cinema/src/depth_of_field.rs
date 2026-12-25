//! Opt-in inspection of the *same* parallel-axis entrance pupil used by
//! Camera::optics. Geometric defocus is independent of temporal motion,
//! antialiasing jitter, visibility masks and display-space filtering.
use super::*;
use clock::Camera;

#[derive(Clone, Copy)]
struct Lens {
    // A displacement of one full pupil diameter at unit inverse-depth
    // difference, measured in output pixels times metres.
    scale: f64,
    aperture: f64,
    focus: f64,
    limit: f64,
    clip: [f64; 2],
}
impl Lens {
    fn new(c: &Camera, limit: f64) -> Self {
        let (radius, pixels) = c.pupil();
        Self {
            scale: 2. * radius * pixels,
            aperture: c.aperture,
            focus: c.focus,
            limit,
            clip: [c.planes.near, c.planes.far],
        }
    }
    fn diameter(self, z: f64) -> f64 {
        self.scale * (z.recip() - self.focus.recip()).abs()
    }
    fn range(self) -> (f64, Option<f64>) {
        let tolerance = self.limit / self.scale;
        let inverse = self.focus.recip();
        let close = (inverse + tolerance).recip();
        let distant = (inverse > tolerance).then(|| (inverse - tolerance).recip());
        (close, distant)
    }
    fn visible(self, z: [f64; 2]) -> Option<[f64; 2]> {
        let a = z[0].max(self.clip[0]);
        let b = z[1].min(self.clip[1]);
        (a <= b).then_some([a, b])
    }
    fn describe(self) -> Value {
        let (a, b) = self.range();
        json!({"limitPx":self.limit,"model":"geometric diameter at shutter center",
            "rangeMeters":[a,b],"farUnbounded":b.is_none(),
            "clippedRangeMeters":self.visible([a,b.unwrap_or(self.clip[1])])})
    }
    fn needed(self, px: f64) -> f64 {
        (self.aperture * px / self.limit).max(0.5)
    }
    fn at(self, z: [f64; 2]) -> Value {
        let worst = self.diameter(z[0]).max(self.diameter(z[1]));
        let required = self.needed(worst);
        // The same recommended f-number survives a round trip through
        // JSON, a newly resolved lens and a second inspection.
        let within = worst <= self.limit * (1. + 1e-12);
        json!({"depthRangeMeters":z,"diameterPx":worst,"withinLimit":within,
            "minimumFNumber":required,"feasible":required<=128.})
    }
    // The farthest anchor or bound dominates in reciprocal-depth space.
    // Its minimax center is the harmonic mean of the extreme distances.
    fn fit(self, z: [f64; 2]) -> Value {
        let focus = (2. / (z[0].recip() + z[1].recip())).clamp(z[0], z[1]);
        let mut suggestion = Self { focus, ..self }.at(z);
        suggestion["focusMeters"] = json!(focus);
        suggestion
    }
}

#[derive(Default)]
struct Span {
    range: Option<[f64; 2]>,
    used: usize,
}
impl Span {
    fn add(&mut self, [a, b]: [f64; 2]) {
        self.range = Some(match self.range {
            Some([lo, hi]) => [a.min(lo), b.max(hi)],
            None => [a, b],
        });
        self.used += 1;
    }
    fn suggest(self, lens: Lens, total: usize) -> Value {
        let mut row = json!({"included":self.used,"excluded":total-self.used});
        row["suggestion"] = self.range.map_or(Value::Null, |z| lens.fit(z));
        row
    }
}

pub(super) fn inspect(c: &Camera, limit: f64, subjects: &mut [Value]) -> Value {
    let lens = Lens::new(c, limit);
    let mut view = lens.describe();
    view["pupilDiameterMm"] = json!(c.focal / c.aperture);
    let mut anchors = Span::default();
    let mut bounds = Span::default();
    for subject in subjects.iter_mut() {
        let Some(z) = subject["depthMeters"].as_f64() else {
            subject["depthOfField"] = Value::Null;
            continue;
        };
        let mut row = if let Some(z) = lens.visible([z, z]) {
            anchors.add(z);
            lens.at(z)
        } else {
            json!({"diameterPx":null,"withinLimit":null,
                "reason":if z<lens.clip[0]{"beforeNear"}else{"beyondFar"}})
        };
        row["bounds"] = Value::Null;
        if let (Some(a), Some(b)) = (
            subject["depthRangeMeters"][0].as_f64(),
            subject["depthRangeMeters"][1].as_f64(),
        ) && let Some(interval) = lens.visible([a, b])
        {
            bounds.add(interval);
            row["bounds"] = lens.at(interval);
        }
        subject["depthOfField"] = row;
    }
    view["anchors"] = anchors.suggest(lens, subjects.len());
    view["bounds"] = bounds.suggest(lens, subjects.len());
    view
}

pub(super) fn sampling(settings: &Settings, integrated: bool) -> Value {
    let count = if let Some(o) = settings.path_trace.as_ref().filter(|_| integrated) {
        o.samples.max(settings.temporal)
    } else if integrated {
        settings.temporal * settings.spatial
    } else {
        1
    };
    json!({
        "limitPx":settings.review.focus_limit(),
        "samplesPerView":count,"pupilSampled":count>1,
        "mode":if count>1{"integrated"}else if integrated{"singlePinhole"}else{"geometryReference"}
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lens() -> Lens {
        Lens {
            scale: 20.,
            aperture: 2.,
            focus: 4.,
            limit: 1.,
            clip: [0.07, 490.],
        }
    }
    #[test]
    fn focus_range_solves_both_sides_and_infinity() {
        let mut l = lens();
        let (n, f) = l.range();
        for depth in [n, f.unwrap()] {
            assert!((l.diameter(depth) - 1.).abs() < 1e-12);
        }
        l.limit = 5.;
        assert_eq!(l.range(), (2., None));
        assert_eq!(l.describe()["clippedRangeMeters"], json!([2., 490.]));
        l.clip = [0.07, 1.99];
        assert!(l.describe()["clippedRangeMeters"].is_null());
    }

    #[test]
    fn paired_focus_equalizes_endpoint_error() {
        let l = lens();
        let r = l.fit([2., 6.]);
        let best = Lens {
            focus: r["focusMeters"].as_f64().unwrap(),
            ..l
        };
        assert_eq!(best.focus, 3.);
        assert!((best.diameter(2.) - best.diameter(6.)).abs() < 1e-12);
        let n = r["minimumFNumber"].as_f64().unwrap();
        assert!((best.diameter(2.) * l.aperture / n - l.limit).abs() < 1e-12);
        assert!(best.diameter(6.) < l.diameter(2.));
        assert_eq!(l.at([4., 4.])["minimumFNumber"], json!(0.5));
        assert_eq!(l.fit([0.08, 400.])["feasible"], false);
    }
}
