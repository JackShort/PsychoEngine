//! Per-asset page policy. Authored model bytes, meshes, baked surfaces
//! and source grants stay immutable. Shipping layouts change at build time.
use super::{Args, Context, DiskPath, Project, Result, Value, assets, ensure, id, json};

pub fn configure(root: &DiskPath, project: &mut Project, request: &Value) -> Result<Value> {
    let key = id(request.text("id")?)?;
    let current = project.assets.get(key).context("unknown model asset")?;
    let surface = current.format == "surface";
    ensure!(
        surface || matches!(current.format.as_str(), "model" | "prototype"),
        "select a prepared model, static prototype or leaf cutout surface"
    );
    ensure!(
        current.digest == request.text("digest")?,
        "prepared model digest changed. Check asset.inspect"
    );
    let mode = request.text("mode")?;
    let options = request.get("settings");
    ensure!(
        mode == "on" || options.is_none(),
        "streaming options require mode on"
    );
    let mut settings = current.settings.clone();
    let map = settings
        .as_object_mut()
        .context("expected a prepared model record")?;
    let before = map.remove("clustered");
    match mode {
        "auto" => {}
        "off" => {
            map.insert("clustered".into(), json!(false));
        }
        "on" => {
            let value = if let Some(v) = options {
                ensure!(v.is_object(), "refinement settings must be an object");
                v.clone()
            } else {
                json!(true)
            };
            map.insert("clustered".into(), value);
        }
        _ => anyhow::bail!("mode must be auto, on or off"),
    }
    let raw = assets::bytes(root, current)?;
    let resolved = if surface {
        // A card sheet can drive procedural geometry. Resolve the packed
        // override before its local or Fab recipe, just like the cooker.
        let tiles = art::material::parse(&raw).map_err(anyhow::Error::msg)?;
        let mask = art::material::ALPHA | art::material::LEAVES;
        ensure!(
            !tiles.is_empty()
                && tiles.iter().all(|t| t.flags & mask == mask
                    && settings["flags"] == t.flags
                    && settings["slot"] == t.slot),
            "surface refinement requires a verified leaf cutout sheet"
        );
        ensure!(
            mode != "on"
                || options
                    .and_then(Value::as_object)
                    .is_some_and(|map| map.len() == 1 && map.contains_key("nearSupportKiB")),
            "cutout sheets take only settings.nearSupportKiB in on mode"
        );
        let bytes = art::refinement::surface_support(&settings).map_err(anyhow::Error::msg)?;
        json!({"nearSupportKiB":bytes/1024})
    } else {
        json!(art::refinement::Settings::resolve(&settings).map_err(anyhow::Error::msg)?)
    };
    let response = json!({
        "id":key,"digest":current.digest,"sha256":engine::pack::sha(&raw),"format":current.format,
        "mode":mode,"changed":settings!=current.settings,"previous":before,"configured":settings.get("clustered"),
        "resolved":resolved,"users":assets::users(project,key),
        "appliesAt":"build","eligibility":"evaluated at build time"
    });
    if settings != current.settings {
        let original =
            std::mem::replace(&mut project.assets.get_mut(key).unwrap().settings, settings);
        if let Err(error) = assets::validate(project) {
            project.assets.get_mut(key).unwrap().settings = original;
            return Err(error);
        }
    }
    Ok(response)
}

pub fn options() -> Value {
    json!({"type":"object","additionalProperties":false,
    "properties":{
        "leafTriangles":{"type":"integer","minimum":64,"maximum":512,"default":192},
        "pixelError":{"type":"number","minimum":0.05,"maximum":64,"default":1.25},
        "pageKiB":{"type":"integer","minimum":32,"maximum":2048,"default":144},
        "nearSupportKiB":{"type":"integer","minimum":0,"maximum":32,"default":0,
         "description":"Additional raw KiB per asset for whole source faces or cutout patches during a detail page miss. A shared budget may limit or skip this request."},
        "canopySupportKiB":{"type":"integer","minimum":0,"maximum":8,"default":0,
         "description":"Extra raw KiB for opaque branches and overhead leaf coverage on eligible mixed cutout prototypes. All canopies share an 8 KiB scenery limit."},
        "contourSupport":{"type":"boolean","default":false,
         "description":"Preserve additional source faces on outlines until the fine page arrives."}
    }})
}
