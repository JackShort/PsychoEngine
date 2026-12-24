//! Deterministic data-driven corrective and combination facial expressions.
//!
//! Evaluates flat, bounded combination rules (e.g. `smileL * blinkL -> corrective`)
//! and arc-preserving joint + morph combos compiled from MetaHuman `.dna` tables
//! or supplied directly under `animation.expressions`. Uses only portable
//! `glam` / libm trig so native and WebAssembly builds produce identical bits.
use super::inertialize::quat_axis_angle;
use super::*;

pub const MAX_EXPRESSION_RULES: usize = 4096;
pub const MAX_EXPRESSION_INPUTS: usize = 32;
pub const MAX_EXPRESSION_DRIVES: usize = 256;
pub const MAX_EXPRESSION_CONTROLS: usize = 2048;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CombineOp {
    /// Product of remapped inputs (classic MetaHuman PSD corrective: `a * b`).
    #[default]
    Multiply,
    Min,
    Max,
    Sum,
}
impl CombineOp {
    fn is_default(&self) -> bool {
        *self == Self::Multiply
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExpressionCurve {
    #[default]
    Linear,
    Smooth,
    Square,
    Cube,
}
impl ExpressionCurve {
    fn is_default(&self) -> bool {
        *self == Self::Linear
    }
    #[inline]
    fn apply(self, u: f32) -> f32 {
        match self {
            Self::Linear => u,
            Self::Smooth => u * u * (3. - 2. * u),
            Self::Square => u * u,
            Self::Cube => u * u * u,
        }
    }
}

fn is_zero(x: &f32) -> bool { *x == 0. }
fn is_one(x: &f32) -> bool { *x == 1. }
fn is_yes(b: &bool) -> bool { *b }
fn is_zero3(v: &[f32; 3]) -> bool { *v == [0.; 3] }
fn is_ident_quat(q: &[f32; 4]) -> bool { *q == [0., 0., 0., 1.] }
fn is_unit_clamp(r: &[f32; 2]) -> bool { *r == [0., 1.] }

/// One driver input to a combination/corrective expression rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ExpressionInput {
    /// Control name, morph target name, or an earlier rule's `name`.
    pub source: String,
    /// Input value mapped to 0.
    #[serde(skip_serializing_if = "is_zero")]
    pub from: f32,
    /// Input value mapped to 1.
    #[serde(skip_serializing_if = "is_one")]
    pub to: f32,
    #[serde(skip_serializing_if = "ExpressionCurve::is_default")]
    pub curve: ExpressionCurve,
}
impl Default for ExpressionInput {
    fn default() -> Self {
        Self {
            source: String::new(),
            from: 0.,
            to: 1.,
            curve: ExpressionCurve::Linear,
        }
    }
}

/// Morph target driven by a combination/corrective expression rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct MorphDrive {
    /// Specific rig node name, or omitted / `"*"` to drive every node with `target`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    pub target: String,
    #[serde(skip_serializing_if = "is_one")]
    pub weight: f32,
    #[serde(skip_serializing_if = "is_yes")]
    pub additive: bool,
}
impl Default for MorphDrive {
    fn default() -> Self {
        Self {
            node: None,
            target: String::new(),
            weight: 1.,
            additive: true,
        }
    }
}

/// Arc-preserving joint transform delta driven by an expression rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct JointDrive {
    pub node: String,
    /// Additive local translation delta at activation = 1 (metres).
    #[serde(skip_serializing_if = "is_zero3")]
    pub translation: [f32; 3],
    /// Arc-preserving local rotation delta (unit XYZW quaternion) at activation = 1.
    #[serde(skip_serializing_if = "is_ident_quat")]
    pub rotation: [f32; 4],
    /// Additive local scale delta at activation = 1.
    #[serde(skip_serializing_if = "is_zero3")]
    pub scale: [f32; 3],
}
impl Default for JointDrive {
    fn default() -> Self {
        Self {
            node: String::new(),
            translation: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [0.; 3],
        }
    }
}

/// Deterministic combination/corrective facial expression rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ExpressionRule {
    pub name: String,
    pub inputs: Vec<ExpressionInput>,
    #[serde(skip_serializing_if = "CombineOp::is_default")]
    pub combine: CombineOp,
    #[serde(skip_serializing_if = "is_one")]
    pub gain: f32,
    #[serde(skip_serializing_if = "is_unit_clamp")]
    pub clamp: [f32; 2],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub morphs: Vec<MorphDrive>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub joints: Vec<JointDrive>,
}
impl Default for ExpressionRule {
    fn default() -> Self {
        Self {
            name: String::new(),
            inputs: vec![],
            combine: CombineOp::Multiply,
            gain: 1.,
            clamp: [0., 1.],
            morphs: vec![],
            joints: vec![],
        }
    }
}

/// Runtime facial expression controls and optional inline corrective rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Expressions {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub controls: BTreeMap<String, f32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<ExpressionRule>,
    /// Set false to disable rig-baked `.dna` / corrective expression rules (default true).
    #[serde(skip_serializing_if = "is_yes")]
    pub use_rig: bool,
}
impl Default for Expressions {
    fn default() -> Self {
        Self {
            controls: BTreeMap::new(),
            rules: vec![],
            use_rig: true,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ExpressionsRequest {
    pub enabled: Option<bool>,
    pub controls: Option<BTreeMap<String, f32>>,
    pub rules: Option<Vec<ExpressionRule>>,
    pub use_rig: Option<bool>,
}

fn valid_label(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256
}

impl ExpressionRule {
    pub fn validate(&mut self) -> Result<(), String> {
        if !valid_label(&self.name)
            || self.inputs.is_empty()
            || self.inputs.len() > MAX_EXPRESSION_INPUTS
            || self.morphs.len() > MAX_EXPRESSION_DRIVES
            || self.joints.len() > MAX_EXPRESSION_DRIVES
            || !(-MORPH_LIMIT..=MORPH_LIMIT).contains(&self.gain)
            || !(-MORPH_LIMIT..=MORPH_LIMIT).contains(&self.clamp[0])
            || !(-MORPH_LIMIT..=MORPH_LIMIT).contains(&self.clamp[1])
            || self.clamp[0] > self.clamp[1]
        {
            return Err(format!(
                "expression rule {} requires 1..={MAX_EXPRESSION_INPUTS} inputs, up to {MAX_EXPRESSION_DRIVES} morph/joint drives, finite gain and ordered clamp within ±{MORPH_LIMIT}",
                self.name
            ));
        }
        for inp in &self.inputs {
            if !valid_label(&inp.source)
                || !(-MORPH_LIMIT..=MORPH_LIMIT).contains(&inp.from)
                || !(-MORPH_LIMIT..=MORPH_LIMIT).contains(&inp.to)
            {
                return Err(format!("expression rule {} has an invalid input source or range", self.name));
            }
        }
        for m in &self.morphs {
            if m.node.as_deref().is_some_and(|n| n != "*" && !valid_label(n))
                || !valid_label(&m.target)
                || !(-MORPH_LIMIT..=MORPH_LIMIT).contains(&m.weight)
            {
                return Err(format!("expression rule {} has an invalid morph drive", self.name));
            }
        }
        for j in &mut self.joints {
            let q = Quat::from_array(j.rotation);
            if !valid_label(&j.node)
                || j.translation.iter().any(|v| !v.is_finite() || v.abs() > 1000.)
                || j.scale.iter().any(|v| !v.is_finite() || v.abs() > 100.)
                || !q.is_finite()
                || !(0.98..=1.02).contains(&q.length_squared())
            {
                return Err(format!("expression rule {} has an invalid joint drive for {}", self.name, j.node));
            }
            if (q.length_squared() - 1.).abs() > 1e-6 {
                j.rotation = q.normalize().to_array();
            }
        }
        Ok(())
    }

    #[inline]
    fn evaluate_activation(&self, values: &BTreeMap<String, f32>) -> f32 {
        let mut acc = match self.combine {
            CombineOp::Multiply => 1.0f32,
            CombineOp::Min => f32::INFINITY,
            CombineOp::Max => f32::NEG_INFINITY,
            CombineOp::Sum => 0.0f32,
        };
        for inp in &self.inputs {
            let raw = values.get(&inp.source).copied().unwrap_or(0.);
            let span = inp.to - inp.from;
            let u = if span.abs() > 1e-8 {
                ((raw - inp.from) / span).clamp(0., 1.)
            } else if raw >= inp.from {
                1.
            } else {
                0.
            };
            let v = inp.curve.apply(u);
            match self.combine {
                CombineOp::Multiply => acc *= v,
                CombineOp::Min => acc = acc.min(v),
                CombineOp::Max => acc = acc.max(v),
                CombineOp::Sum => acc += v,
            }
        }
        (acc * self.gain).clamp(self.clamp[0], self.clamp[1])
    }
}

pub fn validate_rules(rules: &mut [ExpressionRule]) -> Result<(), String> {
    if rules.len() > MAX_EXPRESSION_RULES {
        return Err(format!("at most {MAX_EXPRESSION_RULES} expression rules"));
    }
    for rule in rules {
        rule.validate()?;
    }
    Ok(())
}

impl Expressions {
    pub fn validate(&mut self) -> Result<(), String> {
        if self.controls.len() > MAX_EXPRESSION_CONTROLS {
            return Err(format!("at most {MAX_EXPRESSION_CONTROLS} expression controls"));
        }
        for (name, &v) in &self.controls {
            if !valid_label(name) || !(-MORPH_LIMIT..=MORPH_LIMIT).contains(&v) {
                return Err(format!(
                    "expression control {name} must have a valid name and weight in -{MORPH_LIMIT}..{MORPH_LIMIT}"
                ));
            }
        }
        validate_rules(&mut self.rules)
    }

    pub(crate) fn apply_request(
        request: ExpressionsRequest,
        slot: &mut Option<Box<Self>>,
    ) -> Result<(), String> {
        if request.enabled == Some(false) {
            *slot = None;
            return Ok(());
        }
        let mut next = slot.as_deref().cloned().unwrap_or_default();
        if let Some(controls) = request.controls {
            next.controls = controls;
        }
        if let Some(rules) = request.rules {
            next.rules = rules;
        }
        if let Some(use_rig) = request.use_rig {
            next.use_rig = use_rig;
        }
        next.validate()?;
        if next.controls.is_empty() && next.rules.is_empty() && next.use_rig {
            *slot = None;
        } else {
            *slot = Some(Box::new(next));
        }
        Ok(())
    }

    pub(crate) fn interpolate(&mut self, old: &Self, t: f32) {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        for (name, val) in &mut self.controls {
            let from = old.controls.get(name).copied().unwrap_or(0.);
            *val = mix(from, *val);
        }
        for (name, &from) in &old.controls {
            if !self.controls.contains_key(name) {
                self.controls.insert(name.clone(), mix(from, 0.));
            }
        }
    }
}

/// Apply an arc-preserving quaternion rotation delta scaled by `activation`.
#[inline]
fn scale_rotation_arc(delta: Quat, activation: f32) -> Quat {
    let mut q = delta.normalize();
    if q.w < 0. {
        q = -q;
    }
    let v = q.xyz();
    let sin_half = v.length();
    if sin_half < 1e-7 {
        return Quat::IDENTITY;
    }
    let angle = 2. * glam::Vec2::new(q.w, sin_half).to_angle();
    quat_axis_angle(v / sin_half, angle * activation)
}

impl Rig {
    pub(super) fn validate_expressions(&self) -> Result<(), String> {
        if self.expressions.len() > MAX_EXPRESSION_RULES {
            return Err(format!("rig exceeds {MAX_EXPRESSION_RULES} expression rules"));
        }
        for rule in &self.expressions {
            let mut check = rule.clone();
            check.validate()?;
        }
        Ok(())
    }

    /// Evaluate rig-level and actor-level corrective/combination expression rules
    /// in deterministic order, driving both corrective morph targets and
    /// arc-preserving facial joint rotations/translations.
    pub(super) fn apply_expressions(
        &self,
        out: &mut Pose,
        runtime: Option<&Expressions>,
        stats: &mut PoseStats,
    ) {
        let use_rig = runtime.is_none_or(|e| e.use_rig);
        let has_rig = use_rig && !self.expressions.is_empty();
        let has_rt = runtime.is_some_and(|e| !e.rules.is_empty());
        if !has_rig && !has_rt {
            return;
        }
        // Seed driver values from current morph weights, then explicit runtime controls.
        let mut values: BTreeMap<String, f32> = BTreeMap::new();
        for (&node, targets) in &self.morphs {
            if let Some(weights) = out.morphs.get(&node) {
                for (t, &w) in targets.iter().zip(weights) {
                    values
                        .entry(t.name.clone())
                        .and_modify(|prev| {
                            if w.abs() > prev.abs() {
                                *prev = w;
                            }
                        })
                        .or_insert(w);
                }
            }
        }
        if let Some(rt) = runtime {
            for (k, &v) in &rt.controls {
                values.insert(k.clone(), v);
            }
        }

        let rig_slice = if has_rig { self.expressions.as_slice() } else { &[] };
        let rt_slice = runtime.map_or(&[][..], |e| e.rules.as_slice());

        for rule in rig_slice.iter().chain(rt_slice.iter()) {
            let activation = rule.evaluate_activation(&values);
            if activation.abs() <= 1e-7 {
                continue;
            }
            values
                .entry(rule.name.clone())
                .and_modify(|prev| {
                    if activation.abs() > prev.abs() {
                        *prev = activation;
                    }
                })
                .or_insert(activation);
            for m in &rule.morphs {
                let mut hit = false;
                match m.node.as_deref() {
                    Some(node_name) if node_name != "*" => {
                        if let Some(node_idx) = self.node_index(node_name)
                            && let Some(ti) = self.morph_index(node_idx, &m.target)
                            && let Some(dst) = out.morphs.get_mut(&node_idx).and_then(|r| r.get_mut(ti))
                        {
                            let val = activation * m.weight;
                            *dst = if m.additive {
                                (*dst + val).clamp(-MORPH_LIMIT, MORPH_LIMIT)
                            } else {
                                val.clamp(-MORPH_LIMIT, MORPH_LIMIT)
                            };
                            hit = true;
                        }
                    }
                    _ => {
                        for (&node_idx, _) in &self.morphs {
                            if let Some(ti) = self.morph_index(node_idx, &m.target)
                                && let Some(dst) = out.morphs.get_mut(&node_idx).and_then(|r| r.get_mut(ti))
                            {
                                let val = activation * m.weight;
                                *dst = if m.additive {
                                    (*dst + val).clamp(-MORPH_LIMIT, MORPH_LIMIT)
                                } else {
                                    val.clamp(-MORPH_LIMIT, MORPH_LIMIT)
                                };
                                hit = true;
                            }
                        }
                    }
                }
                if hit {
                    stats.expressions += 1;
                } else {
                    stats.unresolved += 1;
                }
            }
            for j in &rule.joints {
                let Some(idx) = self.node_index(&j.node).filter(|&i| self.nodes[i].matrix.is_none()) else {
                    stats.unresolved += 1;
                    continue;
                };
                let dst = &mut out.local[idx];
                if j.translation != [0.; 3] {
                    let t = Vec3::from_array(dst.translation) + Vec3::from_array(j.translation) * activation;
                    dst.translation = t.to_array();
                }
                if j.rotation != [0., 0., 0., 1.] {
                    let delta = scale_rotation_arc(Quat::from_array(j.rotation), activation);
                    let cur = Quat::from_array(dst.rotation);
                    dst.rotation = (cur * delta).normalize().to_array();
                }
                if j.scale != [0.; 3] {
                    let s = Vec3::from_array(dst.scale) + Vec3::from_array(j.scale) * activation;
                    dst.scale = s.to_array();
                }
                stats.expressions += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::visual::{Animation, MorphControl};
    use std::f32::consts::FRAC_PI_4;

    fn face_rig() -> Rig {
        let mut morphs = MorphGroups::new();
        morphs.insert(
            0,
            vec![
                MorphTarget { name: "smileL".into(), weight: 0., wrinkle: [0.; 4] },
                MorphTarget { name: "blinkL".into(), weight: 0., wrinkle: [0.; 4] },
                MorphTarget { name: "smileL_blinkL_corrective".into(), weight: 0., wrinkle: [0.; 4] },
                MorphTarget { name: "jawOpen_corrective".into(), weight: 0., wrinkle: [0.; 4] },
            ],
        );
        Rig {
            nodes: vec![
                Node { name: "head".into(), ..Default::default() },
                Node {
                    name: "FACIAL_C_Jaw".into(),
                    parent: Some(0),
                    rest: Local { translation: [0., -0.05, 0.02], ..Default::default() },
                    matrix: None,
                },
                Node {
                    name: "chin_tip".into(),
                    parent: Some(1),
                    rest: Local { translation: [0., 0., 0.1], ..Default::default() },
                    matrix: None,
                },
            ],
            morphs,
            expressions: vec![
                // Classic corrective product: smileL * blinkL -> smileL_blinkL_corrective
                ExpressionRule {
                    name: "psd_smile_blink".into(),
                    inputs: vec![
                        ExpressionInput { source: "smileL".into(), ..Default::default() },
                        ExpressionInput { source: "blinkL".into(), ..Default::default() },
                    ],
                    combine: CombineOp::Multiply,
                    morphs: vec![MorphDrive {
                        node: Some("head".into()),
                        target: "smileL_blinkL_corrective".into(),
                        weight: 1.,
                        additive: true,
                    }],
                    ..Default::default()
                },
                // Arc-preserving jaw rotation + corrective morph combo
                ExpressionRule {
                    name: "jaw_open_combo".into(),
                    inputs: vec![ExpressionInput { source: "jawOpen".into(), ..Default::default() }],
                    morphs: vec![MorphDrive {
                        node: Some("head".into()),
                        target: "jawOpen_corrective".into(),
                        weight: 0.8,
                        additive: true,
                    }],
                    joints: vec![JointDrive {
                        node: "FACIAL_C_Jaw".into(),
                        rotation: Quat::from_rotation_x(FRAC_PI_4).to_array(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn corrective_product_and_arc_preserving_jaw_combo_evaluate_deterministically() {
        let rig = face_rig();
        rig.validate(&[]).unwrap();
        let mut controls = BTreeMap::new();
        controls.insert("jawOpen".into(), 0.5);
        let anim = Animation {
            morphs: vec![
                MorphControl { node: "head".into(), target: "smileL".into(), weight: 0.8, mix: 1. },
                MorphControl { node: "head".into(), target: "blinkL".into(), weight: 0.5, mix: 1. },
            ],
            expressions: Some(Box::new(Expressions {
                controls,
                rules: vec![],
                use_rig: true,
            })),
            ..Default::default()
        };
        let mut pose = Pose::default();
        let stats = rig.controlled(
            &[],
            Playback {
                clip: None,
                seconds: 0.,
                speed: 1.,
                looping: true,
                animation: Some(&anim),
                model: Mat4::IDENTITY,
            },
            &mut pose,
        );
        assert_eq!((stats.expressions, stats.unresolved), (3, 0));
        let w = pose.weights(Some(0));
        // smileL (0.8) * blinkL (0.5) => 0.4 on corrective target!
        assert!((w[2] - 0.4).abs() < 1e-6, "corrective weight {}", w[2]);
        // jawOpen (0.5) * 0.8 => 0.4 on jawOpen_corrective!
        assert!((w[3] - 0.4).abs() < 1e-6, "jaw corrective weight {}", w[3]);
        // Chin tip sits on the TRUE circular arc at radius 0.1 from the jaw pivot (half of FRAC_PI_4)!
        let jaw_pos = pose.world[1].w_axis.truncate();
        let chin_pos = pose.world[2].w_axis.truncate();
        let radius = jaw_pos.distance(chin_pos);
        assert!((radius - 0.1).abs() < 1e-6, "arc radius {radius} != 0.1");
        let expected_q = Quat::from_rotation_x(FRAC_PI_4 * 0.5);
        assert!(Quat::from_array(pose.local[1].rotation).angle_between(expected_q) < 1e-5);
    }

    #[test]
    fn high_capacity_metahuman_expression_rules_controls_inputs_and_drives_evaluate() {
        let mut morphs = MorphGroups::new();
        let target_count = 400usize;
        morphs.insert(
            0,
            (0..target_count)
                .map(|i| MorphTarget {
                    name: format!("shape_{i}"),
                    weight: 0.,
                    wrinkle: [0.; 4],
                })
                .collect(),
        );
        let mut nodes = vec![Node { name: "head".into(), ..Default::default() }];
        for i in 0..48 {
            nodes.push(Node {
                name: format!("FACIAL_J_{i}"),
                parent: Some(0),
                ..Default::default()
            });
        }
        // Build 320 rules (> old 256 cap), including one multi-input (> old 8) + multi-drive (> old 32) rule.
        let mut rules = Vec::with_capacity(320);
        for i in 0..319 {
            rules.push(ExpressionRule {
                name: format!("rule_{i}"),
                inputs: vec![ExpressionInput {
                    source: format!("ctrl_{i}"),
                    ..Default::default()
                }],
                morphs: vec![MorphDrive {
                    node: Some("head".into()),
                    target: format!("shape_{i}"),
                    weight: 0.5,
                    additive: true,
                }],
                ..Default::default()
            });
        }
        rules.push(ExpressionRule {
            name: "combo_wide".into(),
            inputs: (0..16)
                .map(|i| ExpressionInput {
                    source: format!("ctrl_{i}"),
                    ..Default::default()
                })
                .collect(),
            combine: CombineOp::Min,
            morphs: (320..368)
                .map(|i| MorphDrive {
                    node: Some("head".into()),
                    target: format!("shape_{i}"),
                    weight: 1.0,
                    additive: true,
                })
                .collect(),
            joints: (0..48)
                .map(|i| JointDrive {
                    node: format!("FACIAL_J_{i}"),
                    translation: [0., 0.01, 0.],
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        });
        let rig = Rig {
            nodes,
            morphs,
            expressions: rules,
            ..Default::default()
        };
        rig.validate(&[]).unwrap();

        let mut controls = BTreeMap::new();
        for i in 0..320 {
            controls.insert(format!("ctrl_{i}"), 0.8);
        }
        let mut expr = Expressions {
            controls,
            rules: vec![],
            use_rig: true,
        };
        expr.validate().unwrap();
        let anim = Animation {
            expressions: Some(Box::new(expr)),
            ..Default::default()
        };
        let mut pose = Pose::default();
        let stats = rig.controlled(
            &[],
            Playback {
                clip: None,
                seconds: 0.,
                speed: 1.,
                looping: true,
                animation: Some(&anim),
                model: Mat4::IDENTITY,
            },
            &mut pose,
        );
        assert_eq!(stats.unresolved, 0);
        assert_eq!(stats.expressions, 319 + 48 + 48);
        let w = pose.weights(Some(0));
        assert!((w[0] - 0.4).abs() < 1e-6);
        assert!((w[318] - 0.4).abs() < 1e-6);
        assert!((w[367] - 0.8).abs() < 1e-6);
        assert!((pose.local[48].translation[1] - 0.008).abs() < 1e-6);
    }
}
