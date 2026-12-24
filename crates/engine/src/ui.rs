//! Core portable-UI validation, cooking, and density helpers shared by `pack`,
//! `project`, `assets`, `media`, `qa_check`, `qa_playtest`, and the `pe-ui` plugin.
use crate::assets;
use anyhow::{Context, Result, bail, ensure};
use interface::{
    Surface, Viewport,
    package::{Image, compiler},
};
use serde_json::{Value, json};
use std::path::Path;
use world::Project;

pub(crate) mod density;

fn convert<T>(r: interface::Result<T>) -> Result<T> {
    r.map_err(anyhow::Error::msg)
}

fn picture(format: &str, raw: &[u8]) -> Result<Image> {
    match format {
        "png" => {
            let img = crate::image::Image::decode(raw)?;
            let max_edge = interface::package::MAX_IMAGE_EDGE;
            ensure!(
                img.w <= max_edge && img.h <= max_edge,
                "interface image cannot exceed {max_edge} pixels on an edge"
            );
            Ok(Image {
                size: [img.w, img.h],
                pixels: img.pixels.into_flattened(),
            })
        }
        "svg" => convert(compiler::svg(raw)),
        _ => bail!("UI images require an SVG or PNG"),
    }
}

pub fn describe_asset(format: &str, raw: &[u8]) -> Result<Value> {
    if matches!(format, "ttf" | "otf" | "glyphs") {
        let mut fonts = interface::text::Fonts::default();
        convert(fonts.add("face", raw.to_vec()))?;
        Ok(json!({"kind":"font","glyphs":fonts.faces[0].raster.glyph_count(),"bytes":raw.len()}))
    } else {
        let img = picture(format, raw)?;
        Ok(json!({"kind":"image","size":img.size,"bytes":raw.len()}))
    }
}

fn validate_startup(options: &Value) -> Result<()> {
    let settings = options
        .as_object()
        .context("presentation.startup must be an object")?;
    ensure!(
        settings
            .keys()
            .all(|k| matches!(k.as_str(), "waitForEarlyMaterials" | "timeoutMs")),
        "presentation.startup accepts waitForEarlyMaterials and timeoutMs"
    );
    ensure!(
        settings
            .get("waitForEarlyMaterials")
            .is_none_or(Value::is_boolean),
        "presentation.startup.waitForEarlyMaterials must be a boolean"
    );
    ensure!(
        settings
            .get("timeoutMs")
            .is_none_or(|v| v.as_u64().is_some_and(|ms| (100..=60_000).contains(&ms))),
        "presentation.startup.timeoutMs must be an integer from 100 to 60000"
    );
    Ok(())
}

#[test]
fn startup_requires_a_bounded_wait() {
    for valid in [
        json!({}),
        json!({"waitForEarlyMaterials":false}),
        json!({"waitForEarlyMaterials":true,"timeoutMs":100}),
        json!({"timeoutMs":60000}),
    ] {
        validate_startup(&valid).unwrap();
    }
    for invalid in [
        Value::Null,
        json!(true),
        json!({"waitForEarlyMaterials":"true"}),
        json!({"waitForEarlyMaterial":true}),
        json!({"timeoutMs":99}),
        json!({"timeoutMs":60001}),
        json!({"timeoutMs":200.5}),
        json!({"timeoutMs":"12000"}),
    ] {
        assert!(validate_startup(&invalid).is_err(), "{invalid}");
    }
}

/// How the desktop player opens a game before its player has chosen.
fn validate_window(options: &Value) -> Result<()> {
    ensure!(
        options.as_object().is_some_and(|o| o.len() == 1)
            && options["mode"].as_str().is_some_and(|mode| matches!(mode, "windowed" | "borderless" | "fullscreen")),
        "presentation.window needs a mode: windowed, borderless or fullscreen"
    );
    Ok(())
}
#[test]
fn window_mode_is_one_of_three() {
    for mode in ["windowed", "borderless", "fullscreen"] {
        assert!(validate_window(&json!({"mode":mode})).is_ok());
    }
    for invalid in [json!("fullscreen"), json!({}), json!({"mode":"exclusive"}), json!({"mode":true}), json!({"mode":"windowed","size":1})] {
        assert!(validate_window(&invalid).is_err(), "{invalid}");
    }
}

pub fn validate(p: &Project) -> Result<Value> {
    let (config, sheet, code) = convert(compiler::compile(&p.ui))?;
    convert(interface::controls::resolve(
        interface::controls::source(p),
        &Value::Null,
    ))?;
    if let Some(plane) = &config.plane {
        convert(plane.check_project(p))?;
    }
    if !config.presentation.is_null() {
        let settings = config
            .presentation
            .as_object()
            .context("presentation must be an object")?;
        ensure!(
            settings.keys().all(|k| matches!(
                k.as_str(),
                "openingCamera" | "camera" | "audio" | "controls" | "workload" | "startup" | "window"
            )) && config.presentation.to_string().len() < 262_144,
            "presentation accepts openingCamera, camera, audio, controls, workload, startup, window and up to 256 KiB"
        );
        if let Some(options) = settings.get("startup") {
            validate_startup(options)?;
        }
        if let Some(options) = settings.get("window") {
            validate_window(options)?;
        }
        for name in ["openingCamera", "camera"] {
            if let Some(value) = settings.get(name) {
                ensure!(
                    p.scene
                        .entities
                        .iter()
                        .any(|e| value == &e.id && e.components.camera.is_some()),
                    "no {name} entity named {value}"
                );
            }
        }
        if let Some(plan) = settings.get("workload") {
            let members = plan
                .as_object()
                .context("presentation.workload needs a profile schedule")?;
            ensure!(
                members
                    .keys()
                    .all(|k| matches!(k.as_str(), "name" | "expect" | "start" | "actions")),
                "expected name, expect, start or actions"
            );
            ensure!(
                members.get("expect").is_none_or(Value::is_object),
                "workload.expect needs count expectations"
            );
            crate::evidence::validate_workload(plan)?;
        }
        for name in ["audio", "controls"] {
            ensure!(
                settings.get(name).is_none_or(Value::is_object),
                "presentation.{name} must be an object"
            );
        }
    }
    for key in config.fonts.values().filter(|x| *x != "builtin:mono") {
        ensure!(
            p.assets
                .get(key)
                .is_some_and(|asset| matches!(asset.format.as_str(), "ttf" | "otf" | "glyphs")),
            "missing UI font {key}"
        );
    }
    for key in config.images.values() {
        ensure!(
            p.assets
                .get(key)
                .is_some_and(|asset| matches!(asset.format.as_str(), "png" | "svg")),
            "missing UI image {key}"
        );
    }
    Ok(json!({
        "styles": sheet.len(),
        "fonts": config.fonts.len() + usize::from(!config.fonts.contains_key("system")),
        "images": config.images.len(),
        "version": config.version,
        "module": world::digest(&code),
        "bytecode": code.len()
    }))
}

/// The view model of a phase before any play, for checks without a player.
pub(crate) fn model(p: &Project, phase: &str) -> Value {
    let controls = interface::controls::resolve(interface::controls::source(p), &Value::Null)
        .unwrap_or_else(|_| json!({}));
    let mut model = json!({
        "phase": phase,
        "tick": 0,
        "state": p.game.play.as_ref().map(|v| &v.state).unwrap_or(&Value::Null),
        "hud": p.game.play.as_ref().map(|v| &v.ui).unwrap_or(&Value::Null),
        "title": p.game.name,
        "description": p.game.description,
        "input": controls,
        "settings": {"sound": true},
    });
    if phase == "loading" {
        model["loading"] = json!({"ready": 0, "total": 1});
    }
    model
}

pub fn cook(p: &Project, root: &Path) -> Result<Vec<u8>> {
    ensure!(
        !p.ui.is_null(),
        "No portable UI in this revision. Author one with ui.set"
    );
    validate(p)?;
    convert(compiler::build_for(
        &p.ui,
        p.budgets().target != world::BudgetTarget::Web,
        |key| assets::bytes(root, &p.assets[key]).map_err(|e| e.to_string()),
        |key| {
            let asset = &p.assets[key];
            let bytes = assets::bytes(root, asset).map_err(|e| e.to_string())?;
            picture(&asset.format, &bytes).map_err(|e| e.to_string())
        },
    ))
}
