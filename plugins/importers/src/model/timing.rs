//! Optional deterministic root displacement and clip markers. Sampling happens
//! at import. The game receives only named cue times and model-space metres.
use super::*;
use serde::Deserialize;
use world::visual::{Marker, Motion, MotionClip, validate_motion};

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Extraction {
    node: String,
    axes: [bool; 3],
    fps: u32,
    strip: bool,
    clips: Option<Vec<String>>,
}
impl Default for Extraction {
    fn default() -> Self {
        Self {
            node: String::new(),
            axes: [true, false, true],
            fps: 60,
            strip: true,
            clips: None,
        }
    }
}

impl Source {
    pub(super) fn motion(&mut self, settings: &Value, correction: Mat4) -> Result<Motion> {
        let mut tracks = Motion::new();
        for c in &self.rig.clips {
            tracks.insert(
                c.name.clone(),
                MotionClip {
                    seconds: c.length,
                    ..Default::default()
                },
            );
        }
        if let Some(map) = settings.get("markers") {
            for (label, values) in map
                .as_object()
                .context("markers must map clip names to cue arrays")?
            {
                let clip = tracks
                    .get_mut(label)
                    .with_context(|| format!("unknown marker clip {label}"))?;
                let mut list: Vec<Marker> = serde_json::from_value(values.clone())?;
                list.sort_by(|a, b| a.time.total_cmp(&b.time));
                clip.markers = list;
            }
        }
        validate_motion(&tracks).map_err(anyhow::Error::msg)?;
        let Some(request) = settings.get("rootMotion") else {
            return Ok(tracks);
        };
        let opt: Extraction = if let Some(node) = request.as_str() {
            Extraction {
                node: node.into(),
                ..Default::default()
            }
        } else {
            serde_json::from_value(request.clone())?
        };
        ensure!(
            (1..=120).contains(&opt.fps) && opt.axes.contains(&true),
            "choose at least one root axis and fps 1..120"
        );
        let target = self.rig.node_index(&opt.node).with_context(|| {
            format!(
                "rootMotion node {} must be unique or addressed by #index",
                opt.node
            )
        })?;
        let node = &self.rig.nodes[target];
        ensure!(
            !opt.strip || node.matrix.is_none(),
            "rootMotion stripping needs a TRS node"
        );
        ensure!(
            !tracks.is_empty(),
            "rootMotion needs at least one imported clip"
        );
        if let Some(subset) = &opt.clips {
            ensure!(
                !subset.is_empty() && subset.iter().all(|name| tracks.contains_key(name)),
                "rootMotion.clips must select imported clip names"
            );
        }
        let mask = Vec3::from_array(opt.axes.map(|b| if b { 1. } else { 0. }));
        let mut replacements = BTreeMap::new();
        let mut pose = Pose::default();
        let mut total = 0;
        for (i, clip) in self.rig.clips.iter().enumerate() {
            if opt
                .clips
                .as_ref()
                .is_some_and(|list| !list.contains(&clip.name))
            {
                continue;
            }
            if clip.length <= 0. {
                continue;
            }
            let steps = (clip.length * opt.fps as f32).ceil().max(1.) as usize;
            total += steps + 1;
            ensure!(
                steps < world::visual::MAX_MOTION_ROOT_SAMPLES_PER_CLIP
                    && total <= world::visual::MAX_MOTION_ROOT_SAMPLES
                    && total.saturating_mul(self.rig.nodes.len()) <= 256_000_000,
                "root motion sample budget exceeded. Select fewer clips or lower rootMotion.fps"
            );
            let mut anchor = Vec3::ZERO;
            let mut keys = Vec::with_capacity(steps + 1);
            let track = tracks.get_mut(&clip.name).unwrap();
            for k in 0..=steps {
                let time = (k as f32 / steps as f32) * clip.length;
                self.rig.sample(&self.keys, Some(i), time, false, &mut pose);
                let point = correction.transform_point3(pose.world[target].w_axis.truncate());
                if k == 0 {
                    anchor = point;
                }
                let displacement = (point - anchor) * mask;
                track.root.push(displacement.to_array());
                if opt.strip {
                    // Solve back through the sampled parent. This also handles
                    // animated ancestors, a source axis conversion and fitting.
                    let parent = node
                        .parent
                        .map_or(correction, |p| correction * pose.world[p]);
                    ensure!(
                        parent.determinant().abs() > 1e-24,
                        "singular rootMotion parent transform"
                    );
                    let local = parent.inverse().transform_point3(point - displacement);
                    ensure!(local.is_finite(), "invalid stripped translation");
                    keys.push(Key {
                        time,
                        value: local.extend(0.).to_array(),
                    });
                }
            }
            if opt.strip {
                replacements.insert(i, keys);
            }
        }
        if !replacements.is_empty() {
            let previous = std::mem::take(&mut self.keys);
            for (i, clip) in self.rig.clips.iter_mut().enumerate() {
                if replacements.contains_key(&i) {
                    clip.channels
                        .retain(|c| c.node != target || c.path != Path::Translation);
                }
                for c in &mut clip.channels {
                    let len = c.count as usize * if c.curve == Curve::Cubic { 3 } else { 1 };
                    let start = c.first as usize;
                    c.first = self.keys.len() as u32;
                    self.keys.extend_from_slice(&previous[start..start + len]);
                }
                if let Some(keys) = replacements.remove(&i) {
                    clip.channels.push(Channel {
                        first: self.keys.len() as u32,
                        count: keys.len() as u32,
                        node: target,
                        path: Path::Translation,
                        curve: Curve::Linear,
                    });
                    self.keys.extend(keys);
                }
            }
            self.rig.validate(&self.keys).map_err(anyhow::Error::msg)?;
        }
        validate_motion(&tracks).map_err(anyhow::Error::msg)?;
        Ok(tracks)
    }
}

/// Only derived clip timing is retained in the runtime asset record. Source
/// settings, filesystem locations and provenance stay in the authoring project.
pub fn separate_motion(settings: &mut Value, report: &mut Value) {
    if let Some(values) = settings.as_object_mut() {
        values.remove("motion");
        if let Some(timing) = report.as_object_mut().and_then(|r| r.remove("motion")) {
            values.insert("motion".to_string(), timing);
        }
    }
}
