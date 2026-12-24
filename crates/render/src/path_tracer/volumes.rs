//! What plugins give the traced picture: the WGSL of their smoke and fire beside
//! the path tracer's own, their buffers in bind group 2, the surfaces of their
//! liquids, and who draws when.
use super::super::*;
use crate::plugin::{RenderPluginInstance, Traced, TracedInput, TracedMesh, TracedVolumes};

type Plugins = Vec<Box<dyn RenderPluginInstance>>;

/// The path tracer's own bind groups are 0 and 1.
const GROUP: &str = "@group(2) @binding(";
/// Storage buffers that the tracer itself uses at most: see docs/binding-budget.md.
const OWN_BUFFERS: usize = 8;

/// What the plugins gave for one picture.
#[derive(Default)]
pub(super) struct Volumes {
    /// WGSL of every plugin with volumes, by its id.
    pub code: Vec<(String, String)>,
    inputs: Vec<TracedInput>,
    /// Closed surfaces, by the plugin that gave them.
    pub meshes: Vec<(&'static str, TracedMesh)>,
    /// Plugins that the traced picture shows, at least in part.
    pub shown: Vec<&'static str>,
    pub left_out: Vec<[String; 2]>,
}
impl Volumes {
    pub fn gather(plugins: &Plugins, gpu: &crate::plugin::TraceCtx<'_>) -> Result<Self, String> {
        let limit = gpu.device.limits().max_storage_buffers_per_shader_stage as usize;
        let mut out = Self::default();
        for plugin in plugins {
            if let Some(traced) = plugin.trace(gpu) {
                out.add(plugin.id(), traced, limit)?;
            }
        }
        Ok(out)
    }
    fn buffers(inputs: &[TracedInput]) -> usize {
        inputs.iter().filter(|i| matches!(i, TracedInput::Buffer(b) if b.usage().contains(w::BufferUsages::STORAGE))).count()
    }
    /// `limit` is how many storage buffers a shader may read on this device.
    fn add(&mut self, id: &'static str, traced: Traced, limit: usize) -> Result<(), String> {
        let Traced { volumes, meshes, left_out } = traced;
        if let Some(TracedVolumes { code, inputs }) = volumes {
            if OWN_BUFFERS + Self::buffers(&self.inputs) + Self::buffers(&inputs) > limit {
                self.left_out.push([format!("the smoke and fire of the plugin {id}"), "laid over the picture by the real-time renderer: this device cannot give the path tracer that many buffers".into()]);
                return Ok(());
            }
            let code = number(&code, self.inputs.len(), inputs.len()).map_err(|e| format!("the plugin {id} gives the path tracer {e}"))?;
            self.code.push((name(id), own_names(&code, &name(id))));
            self.inputs.extend(inputs);
        }
        self.meshes.extend(meshes.into_iter().map(|m| (id, m)));
        self.shown.push(id);
        self.left_out.extend(left_out);
        Ok(())
    }
    /// The bindings of group 2, if a plugin has any.
    pub fn group(&self, d: &Device, trace: &w::ComputePipeline) -> Option<BindGroup> {
        if self.inputs.is_empty() {
            return None;
        }
        let entries: Vec<_> = self
            .inputs
            .iter()
            .enumerate()
            .map(|(i, input)| match input {
                TracedInput::View(v) => tex(i as u32, v),
                TracedInput::Sampler(s) => sample(i as u32, s),
                TracedInput::Buffer(b) => buf(i as u32, b),
            })
            .collect();
        Some(d.create_bind_group(&w::BindGroupDescriptor { label: Some("path tracer volumes"), layout: &trace.get_bind_group_layout(2), entries: &entries }))
    }
}

/// How the functions of a plugin's WGSL begin.
fn name(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}
/// Mark everything that a plugin's WGSL declares with the plugin's name, so
/// that it cannot meet a name of the renderer or of another plugin. The three
/// functions that the path tracer calls keep theirs.
fn own_names(code: &str, name: &str) -> String {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut declared = std::collections::BTreeSet::new();
    let mut depth = 0i32;
    let mut keyword = "";
    let mut out = String::with_capacity(code.len() * 9 / 8);
    // Words, comments and everything between them, with the byte before each.
    let mut parts = vec![];
    let mut rest = code;
    while let Some(c) = rest.chars().next() {
        let end = if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if word(c) {
            rest.find(|c| !word(c)).unwrap_or(rest.len())
        } else {
            c.len_utf8()
        };
        parts.push(&rest[..end]);
        rest = &rest[end..];
    }
    let mut angle = false;
    for &part in &parts {
        match part {
            "{" => depth += 1,
            "}" => depth -= 1,
            "<" if keyword == "var" => angle = true,
            ">" => angle = false,
            "fn" | "struct" | "const" | "var" | "alias" | "override" if depth == 0 => keyword = part,
            _ if !keyword.is_empty() && !angle && part.starts_with(word) => {
                declared.insert(part);
                keyword = "";
            }
            _ => {}
        }
    }
    let kept = ["count", "next", "at"].map(|f| format!("{name}_{f}"));
    let mut before = "";
    for part in parts {
        if declared.contains(part) && before != "." && !kept.iter().any(|k| k == part) {
            out += name;
            out += "__";
        }
        out += part;
        before = part;
    }
    out
}
/// Move the bindings of one plugin's WGSL behind those of the plugins before.
fn number(code: &str, first: usize, count: usize) -> Result<String, String> {
    let mut parts = code.split(GROUP);
    let mut out = parts.next().unwrap_or_default().to_owned();
    let mut seen = vec![false; count];
    for part in parts {
        let (at, rest) = part.split_once(')').ok_or("a binding without an end")?;
        let at: usize = at.trim().parse().map_err(|_| "a binding that is no number".to_owned())?;
        *seen.get_mut(at).ok_or_else(|| format!("binding {at} and only {count} inputs"))? = true;
        out += &format!("{GROUP}{}){rest}", first + at);
    }
    if out.contains("@group(2)@") || out.contains("@group(0)") || out.contains("@group(1)") {
        return Err("bindings that are not written as `@group(2) @binding(0)`".into());
    }
    match seen.iter().position(|s| !s) {
        Some(at) => Err(format!("input {at} without a binding")),
        None => Ok(out),
    }
}
/// path_volumes.wgsl with the plugins' own code and the functions that ask it.
pub(super) fn source(code: &[(String, String)]) -> String {
    let sum: String = code.iter().map(|(n, _)| format!("+{n}_count()")).collect();
    let ask = |call: &dyn Fn(&str) -> String| -> String { code.iter().map(|(n, _)| format!("{{let n={n}_count();if i<n{{return {};}}i-=n;}}", call(n))).collect() };
    let next = ask(&|n| format!("{n}_next(i,o,d,start,range)"));
    let at = ask(&|n| format!("{n}_at(i,p,straight)"));
    let own: String = code.iter().map(|(_, c)| format!("{c}\n")).collect();
    [
        include_str!("../shaders/path_volumes.wgsl"),
        &own,
        &format!("fn pt_plume_count()->u32{{return 0u{sum};}}"),
        &format!("fn pt_plume_next(k:u32,o:vec3f,d:vec3f,start:f32,range:f32)->TracedSpan{{var i=k;{next}return TracedSpan(0.,0.,0.,0.);}}"),
        &format!("fn pt_plume_at(k:u32,p:vec3f,straight:bool)->TracedPoint{{var i=k;{at}return TracedPoint(0.,vec3f(0.),vec3f(0.),vec3f(0.));}}"),
    ]
    .join("\n")
}

/// Stands in the place of a plugin that the picture traces, while the stages
/// that would draw it over the picture are recorded.
struct Aside(&'static str);
impl RenderPluginInstance for Aside {
    fn id(&self) -> &'static str {
        self.0
    }
    fn stages(&self) -> &'static [crate::plugin::RenderStage] {
        &[]
    }
    fn prepare(&mut self, _: &crate::plugin::GpuCtx<'_>, _: Option<&dyn world::plugin::PluginState>, _: &crate::plugin::FrameView<'_>) {}
    fn encode(&mut self, _: crate::plugin::RenderStage, _: &mut w::CommandEncoder, _: &crate::plugin::RenderPassCtx<'_>) {}
}
/// Take the plugins in `shown` out, and give back what `restore` needs.
pub(super) fn set_aside(plugins: &mut Plugins, shown: &[&'static str]) -> Vec<(usize, Box<dyn RenderPluginInstance>)> {
    let mut out = vec![];
    for (i, plugin) in plugins.iter_mut().enumerate() {
        let id = plugin.id();
        if shown.contains(&id) {
            out.push((i, std::mem::replace(plugin, Box::new(Aside(id)))));
        }
    }
    out
}
pub(super) fn restore(plugins: &mut Plugins, aside: Vec<(usize, Box<dyn RenderPluginInstance>)>) {
    for (i, plugin) in aside {
        plugins[i] = plugin;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_keeps_its_names_to_itself() {
        let code = "struct Grid{n:vec3u} // Grid of fog\n@group(2) @binding(0) var<storage,read> f_rows:array<Grid>;\nconst most=3u;\nfn fog_count()->u32{return most;}\nfn tap(g:Grid)->f32{let far=g.most;return f32(most)+tap(f_rows[0]);}";
        let want = "struct fog__Grid{n:vec3u} // Grid of fog\n@group(2) @binding(0) var<storage,read> fog__f_rows:array<fog__Grid>;\nconst fog__most=3u;\nfn fog_count()->u32{return fog__most;}\nfn fog__tap(g:fog__Grid)->f32{let far=g.most;return f32(fog__most)+fog__tap(fog__f_rows[0]);}";
        assert_eq!(own_names(code, "fog"), want);
    }
    #[test]
    fn bindings_of_a_second_plugin_come_after_those_of_the_first() {
        let code = "@group(2) @binding(0) var<storage,read> a:array<u32>;\n@group(2) @binding(1) var b:texture_2d<f32>;";
        assert_eq!(number(code, 3, 2).unwrap(), code.replace("(1)", "(4)").replace("(0)", "(3)"));
        assert!(number(code, 0, 1).unwrap_err().contains("binding 1"));
        assert!(number(code, 0, 3).unwrap_err().contains("input 2"));
        assert!(number("@group(1) @binding(0) var<uniform> a:vec4f;", 0, 0).is_err());
    }
}
