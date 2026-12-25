//! Cheaper versions of a model in its file, by the vendor extension `MSFT_lod`:
//! a node names the nodes that stand in for it while it is small. A program
//! that does not know the extension shows the node itself and nothing else.
use super::{
    file::{File, number},
    material::Paint,
    mesh,
};
use crate::kernel::{fault::Result, levels::Level, model::Model};
use serde_json::{Value, json};

/// Pixels from top to bottom of the screen that coverage is told for.
const SCREEN: f64 = 1080.;

/// `own` has each part with a shape and the number of its mesh.
pub fn add(out: &mut File, paint: &mut Paint, model: &Model, own: &[(usize, u32)], levels: &[Level], repeats: &[Option<u32>]) -> Result<()> {
    out.extension("MSFT_lod");
    // The size from which each version shows, from the model itself down. The
    // last one never goes away.
    let mut coverage: Vec<f64> = levels.iter().map(|l| (f64::from(l.report.good_to) / SCREEN).min(1.)).collect();
    // A coarser one may be truer, as the bare body can be after a thin coat.
    for k in (1..coverage.len()).rev() {
        coverage[k - 1] = coverage[k - 1].max(coverage[k]);
    }
    coverage.push(0.);
    let coverage: Vec<Value> = coverage.into_iter().map(number).collect();
    for (k, &(part, first)) in own.iter().enumerate() {
        let name = &model.parts[part].name;
        let skin = format!("{name}.skin");
        let at = |n: &Value| n["mesh"] == json!(first) && (n["name"] == json!(name) || n["name"] == json!(skin));
        let Some(mut node) = out.nodes.iter().position(at) else { continue };
        if !out.nodes[node]["children"].is_null() {
            // What stands in for a node takes its children away too, so the
            // mesh hangs on a node of its own.
            let mut leaf = json!({"name": format!("{name}.mesh")});
            for key in ["mesh", "skin"] {
                if let Some(v) = out.nodes[node].as_object_mut().and_then(|n| n.remove(key)) {
                    leaf[key] = v;
                }
            }
            let new = out.nodes.len();
            if let Some(list) = out.nodes[node]["children"].as_array_mut() {
                list.push(json!(new));
            }
            out.nodes.push(leaf);
            node = new;
        }
        let mut ids = vec![];
        for (n, level) in levels.iter().enumerate() {
            let name = format!("{name}.lod{}", n + 1);
            let list = mesh::primitives(&level.set.pieces[k].mesh, model.materials.len() as u32, repeats);
            let mut low = json!({"name": name, "mesh": mesh::emit(out, &name, list, paint)?});
            for key in ["skin", "translation"] {
                if let Some(v) = out.nodes[node].get(key) {
                    low[key] = v.clone();
                }
            }
            ids.push(out.nodes.len());
            out.nodes.push(low);
        }
        out.nodes[node]["extensions"] = json!({"MSFT_lod": {"ids": ids}});
        out.nodes[node]["extras"]["MSFT_screencoverage"] = json!(coverage);
    }
    Ok(())
}
