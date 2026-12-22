//! Versioned, placement-owned vertex deformation. Producers can only
//! change the explicitly bound model. The engine retains draw ownership.
use super::*;

pub const VERSION: u32 = 1;
pub const GRANT: &str = "gpu.deform";
pub const LIMIT: usize = 4096;
pub const MAX_TRAVEL_MM: u32 = 1_000_000;
pub const MAX_HISTORY_BYTES: u64 = 4 * 1024 * 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Space {
    World,
    Offset,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sample {
    Frame,
    Tick,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Stream {
    pub version: u32,
    pub buffer: String,
    pub space: Space,
    pub sample: Sample,
    pub max_displacement_mm: u32,
}
impl Stream {
    pub fn stride(&self) -> u32 {
        match self.sample {
            Sample::Frame => 32,
            Sample::Tick => 64,
        }
    }
    pub fn radius(&self) -> f32 {
        self.max_displacement_mm as f32 * 0.001
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub first: u32,
    pub count: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Binding {
    pub plugin: String,
    pub stream: String,
    pub mesh_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coarse: Option<Span>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fine: Option<Span>,
}
impl Binding {
    pub fn resolve<'a>(&self, p: &'a crate::Project) -> Result<Option<(&'a Stream, u32)>> {
        if !crate::valid_id(&self.plugin)
            || !identifier(&self.stream)
            || self.mesh_id.len() != 64
            || !self
                .mesh_id
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            || self.coarse.is_none() && self.fine.is_none()
        {
            return Err(
                "deformation needs plugin, stream, a 64-character meshId and a coarse or fine span"
                    .into(),
            );
        }
        for span in [self.coarse, self.fine].into_iter().flatten() {
            if span.count == 0 || span.first.checked_add(span.count).is_none() {
                return Err("deformation span must name a nonempty vertex range".into());
            }
        }
        // Keep the authored declaration dormant across package removal.
        let Some(plugin) = p
            .game
            .play
            .as_ref()
            .and_then(|g| g.plugins.get(&self.plugin))
        else {
            return Ok(None);
        };
        let graph = plugin
            .manifest
            .gpu
            .as_ref()
            .ok_or_else(|| format!("{} has no GPU graph for deformation", self.plugin))?;
        let stream = graph
            .deformations
            .get(&self.stream)
            .ok_or_else(|| format!("missing deformation stream {}.{}", self.plugin, self.stream))?;
        if !plugin.grants.contains(GRANT) {
            return Err(format!("{} requires {}", self.plugin, GRANT));
        }
        let size = graph
            .resources
            .get(&stream.buffer)
            .ok_or("missing deformation buffer")?
            .bytes();
        for span in [self.coarse, self.fine].into_iter().flatten() {
            if u64::from(span.first + span.count) * u64::from(stream.stride()) > size {
                return Err(format!(
                    "{}.{}, deformation span exceeds buffer",
                    self.plugin, self.stream
                ));
            }
        }
        Ok(Some((
            stream,
            u32::try_from(size).map_err(|_| "deformation buffer too large")?,
        )))
    }
    pub fn check_mesh(&self, id: &str, lo: u32, hi: u32) -> Result<()> {
        if self.mesh_id != id {
            return Err("deformation meshId mismatch. Rebuild from models.mesh".into());
        }
        for (span, n, name) in [(self.coarse, lo, "coarse"), (self.fine, hi, "fine")] {
            if let Some(s) = span {
                if n == 0 || s.count != n {
                    return Err(format!(
                        "deformation {name} span needs exactly {n} stream vertices, got {}",
                        s.count
                    ));
                }
            }
        }
        Ok(())
    }
}
pub(super) fn check<'a>(g: &'a Graph, used: &mut Set<&'a str>) -> Result<u64> {
    if g.deformations.len() > LIMIT {
        return Err("at most 32 deformation streams per graph".into());
    }
    let mut history = 0;
    let mut seen = Set::new();
    for (name, output) in &g.deformations {
        if output.version != VERSION
            || !identifier(name)
            || !(1..=MAX_TRAVEL_MM).contains(&output.max_displacement_mm)
        {
            return Err(format!(
                "deformations.{name} requires a stream id, version 1 and maxDisplacementMm 1..1000000"
            ));
        }
        let r = &output.buffer;
        let Some(Resource::Buffer {
            format: Element::Vec4f,
            bytes,
            channel,
            data,
            product,
        }) = g.resources.get(r)
        else {
            return Err(format!("{name} requires a vec4f deformation buffer"));
        };
        if bytes % output.stride() != 0 || !seen.insert(r) {
            return Err(format!(
                "{name} needs a unique buffer sized to whole {} byte vertices",
                output.stride()
            ));
        }
        if channel.is_none()
            && product.is_none()
            && data.is_empty()
            && !g.passes.iter().any(|p| {
                p.compute()
                    && p.bindings
                        .iter()
                        .any(|b| &b.resource == r && b.access == Access::ReadWrite)
            })
        {
            return Err(format!(
                "deformation buffer {r} has no channel, initial data or compute writer"
            ));
        }
        used.insert(r.as_str());
        history += u64::from(*bytes) * 2;
    }
    if history > MAX_HISTORY_BYTES {
        return Err(format!("deformation history exceeds {MAX_HISTORY_BYTES} bytes"));
    }
    Ok(history)
}

pub fn catalog() -> serde_json::Value {
    serde_json::json!({"version":VERSION,"capability":GRANT,"field":"manifest.gpu.deformations","binding":"Visual.deformation",
        "stages":["beforeShadow","depth","opaque","surface","motion","film"],
        "space":["world","offset"],"stride":{"frame":32,"tick":64},"spanUnits":"vertices",
        "maxDisplacementMm":MAX_TRAVEL_MM,"historyBytesPerProject":MAX_HISTORY_BYTES,
        "source":"models.mesh","guide":"docs/deformation.md"})
}
/// Only compile the streamed vertex path in projects that declare it.
pub fn link(src:String)->String {
    src.replace("/*OE_STREAM_FUNCTIONS*/",include_str!("../../../render/src/shaders/deformation.wgsl"))
        .replace("/*OE_STREAM_MORPH*/",r#"
            if (refs&0x80000000u)!=0u {row=model_deltas[oe_stream_head(refs)+3u]>>8u;}"#)
        .replace("/*OE_STREAM_VISUAL*/",r#"
            if (instance.refs.w&0x80000000u)!=0u {
                let h=oe_stream_head(instance.refs.w);
                o.p=oe_stream_pos(h,index,o.p,false);
                o.pos=f.clip*vec4f(o.p,1.);
                o.old=f.previous*vec4f(oe_stream_pos(h,index,(old*vec4f(shape.previous,1.)).xyz,true),1.);
                o.n=oe_stream_normal(h,index,o.n);
            }"#)
        .replace("/*OE_STREAM_DEPTH*/",r#"
            if (instance.refs.w&0x80000000u)!=0u {
                p=oe_stream_pos(oe_stream_head(instance.refs.w),index,p,false);
            }"#)
        .replace("/*OE_STREAM_NORMAL*/",r#"
            if (instance.refs.w&0x80000000u)!=0u {
                normal=oe_stream_normal(oe_stream_head(instance.refs.w),index,normal);
            }"#)
        .replace("/*OE_STREAM_CASTER*/",r#"
            if (instance.refs.w&0x80000000u)!=0u {
                let p=oe_stream_pos(oe_stream_head(instance.refs.w),index,(m*vec4f(shape.point,1.)).xyz,false);
                projected=light*vec4f(p,1.);
            }"#)
}
