//! A nondestructive terrain stack. It compiles named layers to the ordinary
//! height and road arrays consumed by navigation, rendering and physics.
//! Existing manual operations run last. The player never evaluates a recipe.
use super::*;
use crate::{
    Landform,
    terrain::{Brush, Trail},
    valid_id,
};
use std::collections::{BTreeMap, BTreeSet};

pub type Footprint = [f32; 4];
pub fn intersects(a: Footprint, b: Footprint) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}
fn pad([x, z, u, v]: Footprint, d: f32) -> Footprint {
    [x - d, z - d, u + d, v + d]
}

#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Changes {
    pub all: bool,
    pub regions: Vec<Footprint>,
    pub recomputed: Vec<String>,
    pub reused: Vec<String>,
}
impl Changes {
    pub fn affects(&self, bounds: Footprint) -> bool {
        // A normal uses the height field 25 cm to either side.
        self.all
            || self
                .regions
                .iter()
                .any(|&r| intersects(pad(r, 0.25), bounds))
    }
    pub fn add(&mut self, bounds: Footprint) {
        if !self.all && !self.regions.contains(&bounds) {
            self.regions.push(bounds)
        }
    }
    pub fn between_projects(before: &crate::Project, after: &crate::Project) -> Self {
        if before.game.plugin_configs.get("ocean") != after.game.plugin_configs.get("ocean") {
            return Self {
                all: true,
                ..Self::default()
            };
        }
        Self::between(before.game.terrain(), after.game.terrain())
    }
    pub fn between(before: &Terrain, after: &Terrain) -> Self {
        let mut changes = Self::default();
        if before.form != after.form
            || before.water != after.water
            || before.seed != after.seed
            || before.elevation != after.elevation
            || before.relief != after.relief
            || before.wavelength != after.wavelength
            || before.center != after.center
            || before.radius != after.radius
            || before.shore != after.shore
            || before.field != after.field
            || before.landscape != after.landscape
            || before.wade_depth != after.wade_depth
            || before.max_grade != after.max_grade
        {
            changes.all = true;
            return changes;
        }
        // Ignore common prefixes and suffixes when a local brush is inserted.
        fn changed<T: PartialEq>(a: &[T], b: &[T], mut visit: impl FnMut(&T)) {
            let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
            let (a, b) = (&a[start..], &b[start..]);
            let end = a
                .iter()
                .rev()
                .zip(b.iter().rev())
                .take_while(|(x, y)| x == y)
                .count();
            for item in a[..a.len() - end].iter().chain(&b[..b.len() - end]) {
                visit(item)
            }
        }
        changed(&before.brushes, &after.brushes, |b| {
            changes.add(brush_bounds(b))
        });
        changed(&before.paths, &after.paths, |p| changes.add(path_bounds(p)));
        changes
    }
}
fn brush_bounds(b: &Brush) -> Footprint {
    let [x, z] = b.center;
    pad([x, z, x, z], b.radius)
}
fn path_bounds(p: &Trail) -> Footprint {
    let mut b = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for &[x, z] in &p.points {
        b = [b[0].min(x), b[1].min(z), b[2].max(x), b[3].max(z)]
    }
    // Road coverage is stored out to four times the path's half-width.
    pad(b, 2. * p.width)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum LayerInput {
    Brush(Brush),
    Path(Trail),
    CurvePath {
        curve: Curve,
        segments: usize,
        width: f32,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LayerSpec {
    pub id: String,
    pub enabled: bool,
    pub depends_on: Vec<String>,
    pub input: LayerInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual: Option<LayerInput>,
}
impl LayerSpec {
    pub fn effective(&self) -> &LayerInput {
        self.manual.as_ref().unwrap_or(&self.input)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LayerCost {
    pub height_brushes: usize,
    pub path_segments: usize,
    pub arc_intervals: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TerrainLayer {
    pub spec: LayerSpec,
    pub bounds: Footprint,
    pub cost: LayerCost,
    pub blocked_by: Vec<String>,
    pub active: bool,
    output: LayerInput,
}

impl LayerInput {
    fn compile(&self, t: &Terrain) -> Result<(Self, Footprint, LayerCost)> {
        let mut cost = LayerCost::default();
        let emitted = if let Self::CurvePath {
            curve,
            segments,
            width,
        } = self
        {
            if !(1..=255).contains(segments) {
                return Err("Expected 1–255 terrain path segments".into());
            }
            let arc = curve.prepare(t)?;
            cost.arc_intervals = arc.intervals();
            let samples = arc.samples(&Sampling {
                segments: Some(*segments),
                ..Default::default()
            })?;
            Self::Path(Trail {
                points: samples
                    .iter()
                    .map(|s| [s.position[0], s.position[2]])
                    .collect(),
                width: *width,
            })
        } else {
            self.clone()
        };
        let mut test = Terrain::default();
        let bounds = match &emitted {
            Self::Brush(b) => {
                cost.height_brushes = 1;
                test.brushes.push(b.clone());
                brush_bounds(b)
            }
            Self::Path(p) => {
                if p.points.windows(2).any(|w| w[0] == w[1]) {
                    return Err("Repeated path points".into());
                }
                cost.path_segments = p.points.len().saturating_sub(1);
                test.paths.push(p.clone());
                path_bounds(p)
            }
            _ => return Err("Invalid compiled terrain operation".into()),
        };
        test.validate()?;
        let bounds = if let Self::CurvePath { curve, .. } = self {
            let q = curve.footprint()?;
            [
                q[0].min(bounds[0]),
                q[1].min(bounds[1]),
                q[2].max(bounds[2]),
                q[3].max(bounds[3]),
            ]
        } else {
            bounds
        };
        Ok((emitted, bounds, cost))
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub enum LayerAction {
    #[default]
    Set,
    Remove,
    Override,
    ClearOverride,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LayerEdit {
    pub id: String,
    #[serde(default)]
    pub action: LayerAction,
    #[serde(default)]
    pub input: Option<LayerInput>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub index: Option<usize>,
    #[serde(default)]
    pub depends_on: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TerrainStack {
    pub layers: Vec<TerrainLayer>,
    /// A removed layer's local override survives under its stable ID.
    pub orphans: BTreeMap<String, LayerInput>,
}

impl TerrainStack {
    pub fn reads(&self, bounds: Footprint) -> Vec<&str> {
        self.layers
            .iter()
            .filter(|l| l.active && intersects(pad(l.bounds, 0.25), bounds))
            .map(|l| l.spec.id.as_str())
            .collect()
    }
    pub fn specs(&self) -> Vec<LayerSpec> {
        self.layers.iter().map(|l| l.spec.clone()).collect()
    }
    fn take_prefix(&self, t: &mut Terrain, strict: bool) -> Result<()> {
        let mut active = Terrain::default();
        for l in self.layers.iter().filter(|l| l.active) {
            match &l.output {
                LayerInput::Brush(b) => active.brushes.push(b.clone()),
                LayerInput::Path(p) => active.paths.push(p.clone()),
                _ => return Err("Invalid compiled terrain layer".into()),
            }
        }
        if t.brushes.starts_with(&active.brushes) {
            t.brushes.drain(..active.brushes.len());
        } else if strict {
            return Err("The named height layer prefix changed. Reconfigure the base terrain or use a layer override".into());
        }
        if t.paths.starts_with(&active.paths) {
            t.paths.drain(..active.paths.len());
        } else if strict {
            return Err("The named path layer prefix changed. Reconfigure the base terrain or use a layer override".into());
        }
        Ok(())
    }
    /// Reapply the stack after replacing the underlying field. A copy of an
    /// inspected terrain may already contain the materialized layer prefix.
    pub fn rebase(&self, terrain: &Terrain) -> Result<(Self, Terrain, Changes)> {
        let mut raw = terrain.clone();
        self.take_prefix(&mut raw, false)?;
        self.compile(
            raw,
            self.specs(),
            self.orphans.clone(),
            Changes {
                all: true,
                ..Default::default()
            },
        )
    }
    /// Returns an entire staged update, leaving the previous stack and terrain
    /// intact even when an edit invalidates a dependent operation.
    pub fn apply(&self, terrain: &Terrain, request: LayerEdit) -> Result<(Self, Terrain, Changes)> {
        let mut raw = terrain.clone();
        self.take_prefix(&mut raw, true)?;
        let mut specs = self.specs();
        let mut orphans = self.orphans.clone();
        let mut changes = Changes::default();
        let LayerEdit {
            id,
            action,
            input,
            enabled,
            index,
            depends_on,
        } = request;
        if !valid_id(&id) {
            return Err("Invalid terrain layer ID".into());
        }
        let old = specs.iter().position(|l| l.id == id);
        if action != LayerAction::Set
            && (index.is_some() || enabled.is_some() || depends_on.is_some())
        {
            return Err("Only a set operation can reorder or change layer dependencies".into());
        }
        if matches!(action, LayerAction::Remove | LayerAction::ClearOverride) && input.is_some() {
            return Err("Unexpected layer input".into());
        }
        let is_new = old.is_none();
        let mut spec = if let Some(i) = old {
            specs.remove(i)
        } else if action == LayerAction::Set {
            LayerSpec {
                id: id.clone(),
                enabled: true,
                depends_on: vec![],
                manual: orphans.remove(&id),
                input: input.clone().ok_or("New layers require input")?,
            }
        } else {
            return Err(format!("Unknown terrain layer {id}"));
        };
        if action == LayerAction::Remove {
            if let Some(m) = spec.manual.take() {
                orphans.insert(id, m);
            }
            if let Some(i) = old
                && self.layers[i].active
            {
                changes.add(self.layers[i].bounds)
            }
        } else {
            match action {
                LayerAction::Override => {
                    spec.manual = Some(input.ok_or("Expected a manual override input")?)
                }
                LayerAction::ClearOverride => spec.manual = None,
                LayerAction::Set => {
                    if let Some(v) = input {
                        spec.input = v;
                    }
                    if let Some(v) = enabled {
                        spec.enabled = v;
                    }
                    if let Some(v) = depends_on {
                        if v.iter().any(|k| !specs.iter().any(|l| &l.id == k)) {
                            return Err("Layer dependencies must refer to existing layers".into());
                        }
                        spec.depends_on = v;
                    }
                }
                _ => unreachable!(),
            }
            let insertion = index.or(old).unwrap_or(specs.len());
            if insertion > specs.len() {
                return Err("Layer index out of range".into());
            }
            if !is_new
                && old != Some(insertion)
                && let Some(i) = old
                && self.layers[i].active
            {
                changes.add(self.layers[i].bounds)
            }
            specs.insert(insertion, spec);
        }
        self.compile(raw, specs, orphans, changes)
    }
    fn compile(
        &self,
        mut t: Terrain,
        specs: Vec<LayerSpec>,
        orphans: BTreeMap<String, LayerInput>,
        mut changes: Changes,
    ) -> Result<(Self, Terrain, Changes)> {
        if specs.len() > 128 || orphans.len() > 128 {
            return Err("At most 128 terrain layers and 128 detached overrides".into());
        }
        if !specs.is_empty() && matches!(t.form, Landform::Valley | Landform::Void) {
            return Err("Choose flat, hills or island for terrain operations".into());
        }
        let mut manual_brushes = std::mem::take(&mut t.brushes);
        let mut manual_paths = std::mem::take(&mut t.paths);
        t.validate()?;
        let old = self
            .layers
            .iter()
            .map(|l| (l.spec.id.as_str(), l))
            .collect::<BTreeMap<_, _>>();
        let ids = specs.iter().map(|s| s.id.clone()).collect::<BTreeSet<_>>();
        if ids.len() != specs.len() {
            return Err("Duplicate layer IDs".into());
        }
        let mut active = BTreeMap::new();
        let mut layers = vec![];
        for spec in specs {
            let id = spec.id.clone();
            if !valid_id(&id)
                || spec.depends_on.len() > 128
                || spec.depends_on.iter().collect::<BTreeSet<_>>().len() != spec.depends_on.len()
            {
                return Err(format!(
                    "Invalid ID or duplicated dependencies on layer {id}"
                ));
            }
            let mut blocked_by = vec![];
            for d in &spec.depends_on {
                if ids.contains(d) && !active.contains_key(d) {
                    return Err(format!("{id} must follow its dependency {d}"));
                }
                if active.get(d) != Some(&true) {
                    blocked_by.push(d.clone())
                }
            }
            let enabled = spec.enabled && blocked_by.is_empty();
            active.insert(id.clone(), enabled);
            let prior = old.get(id.as_str()).copied();
            let reuse = prior.filter(|l| {
                l.spec.effective() == spec.effective()
                    && (!matches!(spec.effective(),LayerInput::CurvePath{curve,..} if curve.conform)
                        || !changes.affects(l.bounds))
            });
            if spec.manual.is_some() && prior.is_none_or(|l| l.spec.input != spec.input) {
                // A hidden source must also be valid when its override is cleared.
                spec.input.compile(&t)?;
            }
            let (output, bounds, cost) = if let Some(before) = reuse {
                changes.reused.push(id.clone());
                (before.output.clone(), before.bounds, before.cost)
            } else {
                changes.recomputed.push(id.clone());
                spec.effective()
                    .compile(&t)
                    .map_err(|err| format!("Layer {id}: {err}"))?
            };
            if enabled && prior.is_none_or(|l| !l.active || l.output != output) {
                changes.add(bounds)
            }
            if let Some(l) = prior
                && l.active
                && (!enabled || l.output != output)
            {
                changes.add(l.bounds)
            }
            if enabled {
                match &output {
                    LayerInput::Brush(b) => t.brushes.push(b.clone()),
                    LayerInput::Path(p) => t.paths.push(p.clone()),
                    _ => return Err("Invalid terrain cache entry".into()),
                }
            }
            layers.push(TerrainLayer {
                spec,
                bounds,
                cost,
                blocked_by,
                active: enabled,
                output,
            });
        }
        t.brushes.append(&mut manual_brushes);
        t.paths.append(&mut manual_paths);
        t.changed();
        t.validate()?;
        Ok((Self { layers, orphans }, t, changes))
    }
}
