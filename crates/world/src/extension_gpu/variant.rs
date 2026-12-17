//! Immutable project inputs can omit a product and its associated scene reads.
//! The signed package owns both shaders and the complete binding lists.
use super::*;
use std::borrow::Cow;
pub const CAPABILITY: &str = "gpu.productVariant.v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProductVariant {
    pub version: u32,
    pub product: String,
    pub absent: Map<String, Replacement>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Replacement {
    pub shader: String,
    pub omit_bindings: Vec<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Conservative,
    Bound,
    Absent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    pub version: u32,
    pub product: String,
    pub resource: String,
    pub mode: Mode,
}

impl Graph {
    /// The installed product label can differ from the resource key in a
    /// validated input packet. Empty storage is distinct from a bound input.
    pub fn select_product(
        &self,
        fixed: bool,
        buffers: Option<&Map<String, String>>,
    ) -> Result<Option<Selection>> {
        let Some(spec) = &self.product_variant else {
            return Ok(None);
        };
        let mut resources = self.resources.iter().filter_map(|(name, r)| match r {
            Resource::Buffer {
                product: Some(alias),
                channel: None,
                data,
                ..
            } if alias == &spec.product && data.is_empty() => Some(name),
            _ => None,
        });
        let key = resources
            .next()
            .ok_or("productVariant needs a declared product with no package initializer")?;
        if resources.next().is_some() {
            return Err("ambiguous productVariant product".into());
        }
        let mode = if !fixed {
            Mode::Conservative
        } else if buffers.is_some_and(|b| b.contains_key(key)) {
            Mode::Bound
        } else {
            Mode::Absent
        };
        Ok(Some(Selection {
            version: spec.version,
            product: spec.product.clone(),
            resource: key.clone(),
            mode,
        }))
    }

    /// Both shader validation and WebGPU use the same substitution.
    pub fn resolved_pass<'a>(&self, pass: &'a Pass, choice: Option<&Selection>) -> Cow<'a, Pass> {
        if choice.is_none_or(|s| s.mode != Mode::Absent) {
            return Cow::Borrowed(pass);
        }
        let Some(alt) = self
            .product_variant
            .as_ref()
            .and_then(|spec| spec.absent.get(&pass.id))
        else {
            return Cow::Borrowed(pass);
        };
        let mut p = pass.clone();
        p.source.clear();
        p.shader.clone_from(&alt.shader);
        p.bindings.retain(|b| !alt.omit_bindings.contains(&b.name));
        Cow::Owned(p)
    }
    /// Build a temporary graph for ordinary pass, permission and reflection
    /// checks. Storage admission always uses the full installed declaration.
    pub(super) fn absent_graph(&self) -> Result<Option<Self>> {
        let Some(spec) = &self.product_variant else {
            return Ok(None);
        };
        if spec.version != 1
            || !identifier(&spec.product)
            || spec.absent.is_empty()
            || spec.absent.len() > self.passes.len()
        {
            return Err("productVariant v1 expects a product and named absent draw passes".into());
        }
        let choice = self
            .select_product(true, None)?
            .ok_or("missing productVariant selector")?;
        let key = choice.resource.as_str();
        let mut covered = 0;
        for pass in &self.passes {
            let Some(alt) = spec.absent.get(&pass.id) else {
                if pass.requests(key) {
                    return Err(format!(
                        "{}: productVariant must cover every product reader",
                        pass.id
                    ));
                }
                continue;
            };
            covered += 1;
            if !matches!(pass.stage, Stage::Draw | Stage::Post)
                || !pass.requests(key)
                || !self.shaders.contains_key(&alt.shader)
                || alt.omit_bindings.is_empty()
                || alt.omit_bindings.len() > pass.bindings.len()
            {
                return Err(format!(
                    "{}: invalid productVariant shader, bindings or stage",
                    pass.id
                ));
            }
            let mut names = Set::new();
            for name in &alt.omit_bindings {
                let binding = pass
                    .bindings
                    .iter()
                    .find(|b| &b.name == name)
                    .ok_or_else(|| format!("{}: unknown productVariant binding {name}", pass.id))?;
                if !names.insert(name.as_str())
                    || binding.access != Access::Read
                    || !(binding.resource == key
                        || matches!(
                            binding.resource.as_str(),
                            "@normals" | "@materialIds" | "@ids"
                        ))
                {
                    return Err(format!(
                        "{}: can only omit unique read-only product or surface bindings",
                        pass.id
                    ));
                }
            }
            if pass
                .bindings
                .iter()
                .any(|b| b.resource == key && !names.contains(b.name.as_str()))
                || pass.vertex_rows.as_ref().is_some_and(|v| v.resource == key)
                || pass
                    .instance_rows
                    .as_ref()
                    .is_some_and(|v| v.resource == key)
            {
                return Err(format!(
                    "{}: productVariant leaves a live product dependency",
                    pass.id
                ));
            }
        }
        if covered != spec.absent.len() {
            return Err("unknown productVariant pass".into());
        }
        let mut graph = self.clone();
        graph.product_variant = None;
        graph.resources.remove(key);
        for (dst, pass) in graph.passes.iter_mut().zip(&self.passes) {
            if let Cow::Owned(alt) = self.resolved_pass(pass, Some(&choice)) {
                *dst = alt
            }
        }
        let used: Set<_> = graph.passes.iter().map(|p| p.shader.as_str()).collect();
        graph.shaders.retain(|name, _| used.contains(name.as_str()));
        Ok(Some(graph))
    }
}
