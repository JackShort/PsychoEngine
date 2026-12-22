//! Select one material from a self-contained GLB.
use super::{Maps, archive};
use crate::error::Args;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::Path;

fn blob<'a>(f: &'a gltf::Gltf, b: gltf::Buffer<'_>) -> Option<&'a [u8]> {
    if b.index() == 0 {
        f.blob.as_deref()
    } else {
        None
    }
}

fn load(file: &gltf::Gltf, t: gltf::Texture<'_>) -> Result<image::RgbaImage> {
    let gltf::image::Source::View { view, .. } = t.source().source() else {
        bail!("embed all images in the binary")
    };
    let bytes = blob(file, view.buffer()).context("missing image buffer")?;
    let slice = bytes
        .get(view.offset()..view.offset() + view.length())
        .context("invalid image range")?;
    super::rgba(slice)
}

pub(crate) fn material(file: &gltf::Gltf, m: gltf::Material<'_>) -> Result<Maps> {
    let p = m.pbr_metallic_roughness();
    Ok(Maps {
        color: p
            .base_color_texture()
            .map(|t| load(file, t.texture()))
            .transpose()?,
        normal: m
            .normal_texture()
            .map(|t| load(file, t.texture()))
            .transpose()?,
        orm: p
            .metallic_roughness_texture()
            .map(|t| load(file, t.texture()))
            .transpose()?,
        ..Default::default()
    })
}

pub(crate) fn embedded(bytes: &[u8]) -> Result<gltf::Gltf> {
    crate::model::pipeline::check_gltf(bytes)?;
    let file = gltf::Gltf::from_slice(bytes)?;
    let binary = file
        .blob
        .as_ref()
        .context("a GLB with embedded data is required")?;
    ensure!(
        file.buffers().len() == 1 && file.views().len() <= 65536,
        "unexpected source buffers"
    );
    for v in file.views() {
        ensure!(
            v.offset()
                .checked_add(v.length())
                .is_some_and(|end| end <= binary.len()),
            "invalid view bounds"
        );
    }
    for a in file.accessors() {
        ensure!(a.sparse().is_none(), "expand sparse data first");
        let view = a.view().context("missing buffer view")?;
        let stride = view.stride().unwrap_or(a.size());
        ensure!(
            (1..=3_000_000).contains(&a.count())
                && (a.size()..=252).contains(&stride)
                && a.offset()
                    .checked_add(stride * (a.count() - 1) + a.size())
                    .is_some_and(|n| n <= view.length()),
            "invalid animation asset range"
        );
    }
    Ok(file)
}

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
    let glb = embedded(bytes)?;
    let material_ref = glb.materials().nth(index as usize).with_context(|| {
        format!(
            "GLB material {index} is out of range ({} materials)",
            glb.materials().len()
        )
    })?;
    let maps = material(&glb, material_ref)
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
