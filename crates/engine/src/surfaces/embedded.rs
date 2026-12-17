//! Select one material from a self-contained GLB. The actor and surface
//! paths must produce identical fallback tiles when given the same flags.
use super::{Maps, archive};
use crate::{actors, error::Args};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

pub(super) struct Selection {
    pub maps: Maps,
    pub material: u32,
    pub file: Option<String>,
}

impl Selection {
    pub fn report(&self, report: &mut Value) {
        report["material"] = json!(self.material);
        if let Some(file) = &self.file {
            report["file"] = json!(file);
        }
        if let Some(image) = &self.maps.color {
            report["sourceSize"] = json!([image.width(), image.height()]);
        }
    }
}

pub(super) fn select(raw: &[u8], settings: &Value) -> Result<Selection> {
    ensure!(
        settings.get("maps").is_none(),
        "select either settings.material or settings.maps"
    );
    ensure!(
        settings.get("material").is_some(),
        "set settings.material to a zero-based GLB material index"
    );
    let index = settings.int("material", 0)?;
    let member = settings
        .get("file")
        .map(|_| settings.text("file"))
        .transpose()?;
    super::texture_edge(settings)?;
    let is_glb = |name: &str| {
        Path::new(name)
            .extension()
            .and_then(|v| v.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("glb"))
    };
    let (file, content) = if raw.starts_with(b"PK") {
        let mut files = archive(raw)?;
        let name = if let Some(explicit) = member {
            ensure!(is_glb(explicit), "settings.file must name a GLB member");
            explicit.to_owned()
        } else {
            let mut names = files.keys().filter(|name| is_glb(name));
            let found = names
                .next()
                .context("archive contains no GLB material source")?;
            ensure!(
                names.next().is_none(),
                "multiple GLB files, select one with settings.file"
            );
            found.clone()
        };
        let data = files
            .remove(&name)
            .context("settings.file is not in this archive")?;
        (Some(name), Some(data))
    } else {
        ensure!(
            member.is_none(),
            "settings.file selects a GLB inside a ZIP only"
        );
        (None, None)
    };
    let bytes = content.as_deref().unwrap_or(raw);
    ensure!(
        bytes.starts_with(b"glTF"),
        "settings.material requires a self-contained binary GLB"
    );
    let glb = actors::embedded(bytes)?;
    let material = glb.materials().nth(index as usize).with_context(|| {
        format!(
            "GLB material {index} is out of range ({} materials)",
            glb.materials().len()
        )
    })?;
    let maps = actors::material(&glb, material)
        .with_context(|| format!("cannot decode textures for GLB material {index}"))?;
    ensure!(
        maps.color.is_some(),
        "GLB material {index} has no embedded base color texture"
    );
    Ok(Selection {
        maps,
        material: index,
        file,
    })
}

#[cfg(test)]
mod tests;
