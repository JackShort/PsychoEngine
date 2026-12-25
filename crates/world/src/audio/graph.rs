//! Typed, feed-forward source graphs. Delay and room feedback are the only
//! feedback paths. Resolve named edges once using a stable topological order.
use super::*;

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum Control {
    Fixed(f32),
    Curve(Curve),
    Parameter(ParameterLane),
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Curve {
    pub keys: Vec<[f32; 2]>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ParameterLane {
    pub parameter: String,
    #[serde(default = "identity")]
    pub scale: f32,
    #[serde(default)]
    pub bias: f32,
    #[serde(skip)]
    pub slot: usize,
    #[serde(skip)]
    pub bounds: [f32; 2],
}
fn identity() -> f32 {
    1.
}
impl Control {
    pub(super) fn bind(
        &mut self,
        continuous: bool,
        params: &BTreeMap<String, Parameter>,
    ) -> Result<()> {
        let Self::Parameter(c) = self else {
            return Ok(());
        };
        if !continuous {
            return Err("parameter controls require continuous:true".into());
        }
        let (slot, (_, spec)) = params
            .iter()
            .enumerate()
            .find(|(_, (name, _))| **name == c.parameter)
            .ok_or_else(|| format!("unknown audio parameter {}", c.parameter))?;
        c.slot = slot;
        c.bounds = [spec.min * c.scale + c.bias, spec.max * c.scale + c.bias];
        Ok(())
    }
    pub(super) fn check(&self, name: &str, min: f32, max: f32, len: u32) -> Result<()> {
        let valid = |v: &f32| (min..=max).contains(v);
        match self {
            Control::Fixed(v) if valid(v) => Ok(()),
            Control::Parameter(c) if c.bounds.iter().all(valid) => Ok(()),
            Control::Parameter(c) => Err(format!(
                "{name}: parameter {} maps outside {min}..{max}",
                c.parameter
            )),
            Control::Curve(c)
                if (2..=32).contains(&c.keys.len())
                    && c.keys.iter().all(|[s, v]| {
                        s.is_finite() && *s >= 0. && frames(*s) <= len && valid(v)
                    })
                    && c.keys.windows(2).all(|p| frames(p[0][0]) < frames(p[1][0])) =>
            {
                Ok(())
            }
            _ => Err(format!(
                "{name} must be {min}..{max} or 2–32 increasing [seconds,value] keys inside the clip"
            )),
        }
    }
}
fn zero() -> Control {
    Control::Fixed(0.)
}
fn unity() -> Control {
    Control::Fixed(1.)
}
fn fourth() -> Control {
    Control::Fixed(0.25)
}
fn level() -> f32 {
    0.35
}
fn quality() -> f32 {
    std::f32::consts::FRAC_1_SQRT_2
}
fn sustain() -> f32 {
    0.7
}
fn damp() -> f32 {
    0.45
}
fn room() -> f32 {
    0.55
}
fn feedback() -> f32 {
    0.32
}
fn fade() -> f32 {
    0.002
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Wave {
    #[default]
    Sine,
    Triangle,
    Sawtooth,
    Square,
}
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Color {
    #[default]
    White,
    Pink,
    Brown,
}
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Mode {
    #[default]
    Lowpass,
    Highpass,
    Bandpass,
    Notch,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Graph {
    #[serde(default)]
    pub duration: f32,
    #[serde(default)]
    pub continuous: bool,
    #[serde(default = "level")]
    pub gain: f32,
    #[serde(default)]
    pub pan: f32,
    #[serde(default = "fade")]
    pub fade: f32,
    #[serde(default)]
    pub seed: u32,
    #[serde(default)]
    pub bus: Bus,
    #[serde(default = "default_range")]
    pub range: f32,
    #[serde(default)]
    pub priority: Option<u8>,
    #[serde(default)]
    pub spatial: Emitter,
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub output: Option<String>,
}
#[derive(Debug, Deserialize)]
pub(super) struct Node {
    pub id: String,
    #[serde(flatten)]
    pub op: Op,
}
#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum Op {
    Sample {
        file: String,
        #[serde(default)]
        start: u32,
        #[serde(default)]
        end: Option<u32>,
        #[serde(default, rename = "loop")]
        looping: bool,
        #[serde(default = "unity")]
        rate: Control,
        #[serde(skip)]
        clip: std::sync::OnceLock<std::sync::Arc<super::sample::Pcm>>,
    },
    Oscillator {
        #[serde(default)]
        wave: Wave,
        hz: Control,
        #[serde(default)]
        phase: f32,
        #[serde(default)]
        modulator: Option<String>,
        #[serde(default = "zero")]
        depth: Control,
    },
    Noise {
        #[serde(default)]
        color: Color,
        #[serde(default)]
        seed: Option<u32>,
    },
    Gain {
        input: String,
        #[serde(default = "unity")]
        gain: Control,
        #[serde(default = "zero")]
        pan: Control,
    },
    Multiply {
        a: String,
        b: String,
    },
    Mix {
        inputs: Vec<String>,
    },
    Envelope {
        input: String,
        #[serde(default)]
        start: f32,
        #[serde(default)]
        duration: Option<f32>,
        #[serde(default)]
        attack: Option<f32>,
        #[serde(default)]
        decay: Option<f32>,
        #[serde(default = "sustain")]
        sustain: f32,
        #[serde(default)]
        release: Option<f32>,
    },
    Filter {
        input: String,
        #[serde(default)]
        mode: Mode,
        hz: Control,
        #[serde(default = "quality")]
        q: f32,
    },
    Delay {
        input: String,
        seconds: f32,
        #[serde(default = "feedback")]
        feedback: f32,
        #[serde(default = "fourth")]
        mix: Control,
        #[serde(default)]
        ping_pong: bool,
    },
    Reverb {
        input: String,
        #[serde(default = "room")]
        room: f32,
        #[serde(default = "damp")]
        damping: f32,
        #[serde(default = "fourth")]
        mix: Control,
        #[serde(default)]
        ir: Option<convolve::IrSpec>,
        #[serde(skip)]
        compiled: std::sync::OnceLock<std::sync::Arc<convolve::PartitionedIr>>,
    },
    Drive {
        input: String,
        amount: Control,
        #[serde(default = "unity")]
        mix: Control,
    },
}
impl Op {
    fn bind(&mut self, continuous: bool, params: &BTreeMap<String, Parameter>) -> Result<()> {
        let bind = |c: &mut Control| c.bind(continuous, params);
        match self {
            Self::Sample { rate, .. } => bind(rate),
            Self::Oscillator { hz, depth, .. } => {
                bind(hz)?;
                bind(depth)
            }
            Self::Gain { gain, pan, .. } => {
                bind(gain)?;
                bind(pan)
            }
            Self::Filter { hz, .. } => bind(hz),
            Self::Delay { mix, .. } | Self::Reverb { mix, .. } => bind(mix),
            Self::Drive { amount, mix, .. } => {
                bind(amount)?;
                bind(mix)
            }
            Self::Noise { .. }
            | Self::Multiply { .. }
            | Self::Mix { .. }
            | Self::Envelope { .. } => Ok(()),
        }
    }
    pub(super) fn edges(&self) -> Vec<&str> {
        use Op::*;
        match self {
            Oscillator { modulator, .. } => modulator.as_deref().into_iter().collect(),
            Noise { .. } | Sample { .. } => vec![],
            Gain { input, .. }
            | Envelope { input, .. }
            | Filter { input, .. }
            | Delay { input, .. }
            | Reverb { input, .. }
            | Drive { input, .. } => vec![input],
            Mix { inputs } => inputs.iter().map(String::as_str).collect(),
            Multiply { a, b } => vec![a, b],
        }
    }
    fn cost(&self) -> u64 {
        match self {
            Self::Reverb { ir: Some(_), .. } => 12,
            Self::Reverb { .. } => 8,
            Self::Sample { .. } => 6,
            Self::Delay { .. } | Self::Filter { .. } => 3,
            Self::Oscillator { .. } | Self::Noise { .. } => 2,
            Self::Mix { inputs } => inputs.len().div_ceil(3) as u64,
            _ => 1,
        }
    }

    pub(super) fn envelope(&self, len: u32) -> Option<Sustain> {
        let Self::Envelope {
            start,
            duration,
            attack,
            decay,
            sustain,
            release,
            ..
        } = self
        else {
            return None;
        };
        let total = len as f32 / HZ;
        let d = duration.unwrap_or(total - start);
        let a = attack.unwrap_or_else(|| 0.005_f32.min(d * 0.1));
        let k = decay.unwrap_or_else(|| 0.10_f32.min(d * 0.25));
        let r = release.unwrap_or_else(|| 0.16_f32.min(d * 0.25));
        if ![*start, d, a, k, r]
            .into_iter()
            .all(|v| v >= 0. && v <= total + 1. / HZ)
            || !(0.0..=1.).contains(sustain)
            || frames(*start + d) > len
            || frames(d) < 2
            || frames(a + k + r) > frames(d)
        {
            return None;
        }
        let end = frames(*start + d);
        Some(Sustain {
            start: frames(*start),
            peak: frames(*start + a),
            hold: frames(*start + a + k).min(end),
            tail: frames(*start + d - r).min(end),
            end,
            sustain: *sustain,
        })
    }
    fn check(&self, len: u32) -> Result<()> {
        use Op::*;
        let valid = match self {
            Sample {
                file,
                start,
                end,
                rate,
                ..
            } => {
                let max_frame = 96_000u64.saturating_mul(codec::MAX_SECONDS);
                if !valid_id(file)
                    || u64::from(*start) >= max_frame
                    || end.is_some_and(|e| *start >= e || u64::from(e) > max_frame)
                {
                    return Err(
                        "expected a project WAV ID and nonempty sample interval [start,end)".into(),
                    );
                }
                rate.check("rate", 0.0625, 4., len)?;
                true
            }
            Oscillator {
                hz,
                phase,
                depth,
                modulator,
                ..
            } => {
                hz.check("hz", 0., 21600., len)?;
                depth.check("depth", 0., 21600., len)?;
                if modulator.is_none() && !matches!(depth,Control::Fixed(x) if *x==0.) {
                    return Err("oscillator depth needs a modulator".into());
                }
                (0.0..=1.).contains(phase)
            }
            Noise { .. } | Multiply { .. } => true,
            Gain { gain, pan, .. } => {
                gain.check("gain", -16., 16., len)?;
                pan.check("pan", -1., 1., len)?;
                true
            }
            Mix { inputs } => (2..=16).contains(&inputs.len()),
            Envelope { .. } => {
                self.envelope(len)
                    .ok_or("envelope start, duration and ADSR segments must fit inside the clip")?;
                true
            }
            Filter { hz, q, .. } => {
                hz.check("hz", 10., 21600., len)?;
                (0.15..=16.).contains(q)
            }
            Delay {
                seconds,
                feedback,
                mix,
                ..
            } => {
                mix.check("mix", 0., 1., len)?;
                (1. / HZ..=3.).contains(seconds) && feedback.abs() <= 0.98
            }
            Reverb {
                room,
                damping,
                mix,
                ir,
                ..
            } => {
                mix.check("mix", 0., 1., len)?;
                if let Some(spec) = ir {
                    spec.validate()?;
                }
                (0.0..=1.).contains(room) && (0.0..=1.).contains(damping)
            }
            Drive { amount, mix, .. } => {
                mix.check("mix", 0., 1., len)?;
                amount.check("amount", 0., 32., len)?;
                true
            }
        };
        if !valid {
            return Err(
                "invalid oscillator phase, mix inputs, filter Q or effect parameters".into(),
            );
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) struct Sustain {
    pub start: u32,
    pub peak: u32,
    pub hold: u32,
    pub tail: u32,
    pub end: u32,
    pub sustain: f32,
}
pub(super) struct Plan {
    pub spec: Graph,
    pub samples: u32,
    pub order: Vec<usize>,
    pub inputs: Vec<Vec<usize>>,
    pub work: u64,
    pub live_cost: u64,
    pub delay_frames: u32,
    /// Its clock can run on without the rest. One of a modulated oscillator can't.
    pub steady: bool,
    /// The baked clip of a finite graph, shared by the bank and its streams.
    pub baked: std::sync::OnceLock<std::sync::Arc<Clip>>,
}
impl Plan {
    /// Bake a finite graph once. A stream on the audio thread then finds
    /// the clip that the bank baked while loading.
    /// Use interleaved samples that `clip` returned for this graph in
    /// another bank. Ignored once this plan has a clip of its own.
    pub fn adopt(&self, samples: &[f32]) -> Result<()> {
        if self.baked.get().is_none() {
            let clip = std::sync::Arc::new(dsp::adopt(self, samples)?);
            self.baked.get_or_init(|| clip);
        }
        Ok(())
    }
    pub fn clip(&self) -> Result<std::sync::Arc<Clip>> {
        if let Some(clip) = self.baked.get() {
            return Ok(clip.clone());
        }
        let clip = std::sync::Arc::new(dsp::bake(self)?);
        Ok(self.baked.get_or_init(|| clip).clone())
    }
    pub fn compile(mut spec: Graph, parameters: &BTreeMap<String, Parameter>) -> Result<Self> {
        let n = spec.nodes.len();
        if n == 0
            || if spec.continuous {
                spec.duration != 0.
            } else {
                !(0.005..=3600.).contains(&spec.duration)
            }
            || !(0.0..=4.).contains(&spec.gain)
            || !(-1.0..=1.).contains(&spec.pan)
            || !(0.0..=if spec.continuous {
                1.
            } else {
                spec.duration * 0.5
            })
                .contains(&spec.fade)
            || !(0.1..=10000.).contains(&spec.range)
            || spec.priority.is_some_and(|v| v > 5)
        {
            return Err("use at least one node, continuous:true without duration or duration 0.005–3600 seconds, gain 0–4, pan ±1, fade up to half the clip, range 0.1–10000 and priority 0–5".into());
        }
        let samples = frames(spec.duration);
        let extent = if spec.continuous { u32::MAX } else { samples };
        for node in &mut spec.nodes {
            node.op
                .bind(spec.continuous, parameters)
                .map_err(|e| format!("{}: {e}", node.id))?;
        }
        let mut live_cost = 0;
        let mut ids = BTreeMap::new();
        let mut work = 0;
        let mut delay = 0;
        for (i, node) in spec.nodes.iter().enumerate() {
            if !valid_id(&node.id) || ids.insert(node.id.as_str(), i).is_some() {
                return Err(format!("invalid or duplicate node {}", node.id));
            }
            node.op
                .check(extent)
                .map_err(|e| format!("{}: {e}", node.id))?;
            work += u64::from(samples) * node.op.cost();
            if spec.continuous {
                live_cost += node.op.cost();
                if let Op::Reverb { ir, .. } = &node.op {
                    delay += if ir.is_some() {
                        convolve::CONVOLVER_DELAY_CHARGE
                    } else {
                        // Four mono feedback lines, charged in stereo frames.
                        (1499 + 1747 + 2003 + 2383) / 2
                    };
                }
            }
            if let Op::Reverb {
                ir: Some(ir_spec),
                compiled,
                ..
            } = &node.op
            {
                if let Some(ir) = ir_spec
                    .compile_procedural()
                    .map_err(|e| format!("{}: {e}", node.id))?
                {
                    let _ = compiled.set(ir);
                }
            }
            if let Op::Delay { seconds, .. } = node.op {
                delay += frames(seconds)
            }
        }
        let _ = (live_cost, delay);
        let output = match &spec.output {
            Some(id) => *ids
                .get(id.as_str())
                .ok_or_else(|| format!("missing output node {id}"))?,
            None => n - 1,
        };
        let edges = spec
            .nodes
            .iter()
            .map(|node| {
                node.op
                    .edges()
                    .into_iter()
                    .map(|id| {
                        ids.get(id)
                            .copied()
                            .ok_or_else(|| format!("{}: unknown input {id}", node.id))
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .collect::<Result<Vec<_>>>()?;
        fn visit(
            i: usize,
            graph: &Graph,
            edges: &[Vec<usize>],
            state: &mut [u8],
            order: &mut Vec<usize>,
        ) -> Result<()> {
            match state[i] {
                1 => return Err(format!("cycle at {}", graph.nodes[i].id)),
                2 => return Ok(()),
                _ => {}
            }
            state[i] = 1;
            for &input in &edges[i] {
                visit(input, graph, edges, state, order)?
            }
            state[i] = 2;
            order.push(i);
            Ok(())
        }
        let mut state = vec![0; n];
        let mut order = Vec::with_capacity(n);
        visit(output, &spec, &edges, &mut state, &mut order)?;
        if let Some(i) = state.iter().position(|v| *v != 2) {
            return Err(format!(
                "node {} does not feed the output",
                spec.nodes[i].id
            ));
        }
        let mut slots = vec![0; n];
        for (slot, &i) in order.iter().enumerate() {
            slots[i] = slot
        }
        let inputs = order
            .iter()
            .map(|&i| edges[i].iter().map(|&j| slots[j]).collect())
            .collect();
        let steady = !spec.nodes.iter().any(|n| matches!(n.op, Op::Oscillator { modulator: Some(_), .. }));
        Ok(Self {
            steady,
            spec,
            order,
            inputs,
            samples,
            work,
            live_cost,
            delay_frames: delay,
            baked: Default::default(),
        })
    }
}
