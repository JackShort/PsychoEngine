//! `pe-importers` — Tier-1 compiled PsychoEngine Fab marketplace bridge and
//! 3D model / texture interchange plugin (`gltf`, `ufbx`, `openusd`, `draco-core`,
//! `basisu`, `ruzstd`, `meshopt`, OBJ, MetaHuman, prototypes, KTX2, embedded GLB surfaces).

pub mod author;
pub mod embedded;
pub mod fab;
pub mod fbx;
pub mod ktx;
pub mod model;
pub mod prototype;

use anyhow::Result;
use engine::importers::{CookedModels, EmbeddedSurfaceSelection, ImporterHost};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};
use world::Project;

/// Decode any supported image format including KTX2 directly inside `pe-importers`
/// without requiring `register_host()` to have already been invoked.
pub(crate) fn decode_rgba(bytes: &[u8]) -> Result<image::RgbaImage> {
    if crate::ktx::matches(bytes) {
        return crate::ktx::rgba(bytes);
    }
    engine::surfaces::rgba(bytes)
}

/// Zero-sized Tier-1 compiled authoring plugin descriptor implementing
/// `engine::plugin::AuthorPlugin`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ImportersPlugin;

/// Zero-sized `engine::importers::ImporterHost` implementation backed by `pe-importers`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ImportersHost;

impl ImporterHost for ImportersHost {
    fn is_ktx(&self, bytes: &[u8]) -> bool {
        crate::ktx::matches(bytes)
    }

    fn decode_ktx_rgba(&self, bytes: &[u8]) -> Result<image::RgbaImage> {
        crate::ktx::rgba(bytes)
    }

    fn parse_static_gltf(&self, bytes: &[u8], settings: &Value) -> Result<art::Mesh> {
        crate::model::parse(bytes, settings)
    }

    fn decode_prototype(&self, bytes: &[u8], settings: &Value) -> Result<[art::Mesh; 2]> {
        crate::prototype::decode(bytes, settings)
    }

    fn import_prototype(&self, root: &Path, project: &mut Project, args: &Value) -> Result<Value> {
        crate::prototype::import(root, project, args)
    }

    fn select_embedded_surface(
        &self,
        raw: &[u8],
        settings: &Value,
    ) -> Result<EmbeddedSurfaceSelection> {
        crate::embedded::select(raw, settings)
    }

    fn for_project(&self, root: &Path, project: &Project) -> Result<CookedModels> {
        crate::model::pipeline::for_project(root, project)
    }

    fn imported_mesh(&self, root: &Path, asset: &world::Asset) -> Result<art::visual::Imported> {
        crate::model::pipeline::prep::mesh::imported(root, asset)
    }

    fn decode_imported_mesh(
        &self,
        asset: &world::Asset,
        bytes: &[u8],
    ) -> Result<art::visual::Imported> {
        crate::model::pipeline::prep::mesh::decode(asset, bytes)
    }

    fn derive_model(
        &self,
        asset: &world::Asset,
        bytes: &[u8],
        change: &mut dyn FnMut(art::visual::Imported) -> Result<art::visual::Imported>,
    ) -> Result<Vec<u8>> {
        crate::model::pipeline::bundle::derive(asset, bytes, change)
    }

    fn from_fab(&self, root: &Path, project: &mut Project, args: &Value) -> Result<Value> {
        crate::model::pipeline::from_fab(root, project, args)
    }

    fn import_local_with_limit(
        &self,
        file: &str,
        raw: &[u8],
        settings: &Value,
        max_file: u64,
    ) -> Result<(Vec<u8>, Value)> {
        crate::model::pipeline::import_local_with_limit(file, raw, settings, max_file)
    }

    fn describe_model(&self, file: &str, raw: &[u8], settings: &Value) -> Result<Value> {
        crate::model::pipeline::describe(file, raw, settings)
    }

    fn separate_motion(&self, settings: &mut Value, report: &mut Value) {
        crate::model::pipeline::separate_motion(settings, report);
    }

    fn compressed_gltf(&self, bytes: &[u8]) -> bool {
        crate::model::pipeline::compressed_gltf(bytes)
    }

    fn prep_requested(&self, settings: &Value) -> bool {
        crate::model::pipeline::prep::requested(settings)
    }

    fn validate_preserved(&self, project: &Project) -> Result<()> {
        crate::model::pipeline::prep::validate_preserved(project)
    }

    fn texture_usage(&self, root: &Path, project: &Project) -> Result<Value> {
        crate::model::pipeline::texture_usage(root, project)
    }

    fn compare_live(
        &self,
        root: &Path,
        old: &Project,
        next: &Project,
        keep_collider: bool,
    ) -> Result<Value> {
        crate::model::pipeline::prep::compare_live(root, old, next, keep_collider)
    }

    fn clusters_warning(
        &self,
        project: &Project,
        files: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Option<Value>> {
        crate::model::clusters::warning(project, files)
    }
}

/// Register `ImportersHost` globally with `engine::importers` (idempotent).
pub fn register_host() {
    engine::importers::register_importer_host(ImportersHost);
}

/// Register `ImportersHost` and `ImportersPlugin` globally with `engine`.
pub fn register_author() {
    register_host();
    engine::plugin::register_global_author_plugin(ImportersPlugin);
}

/// Register all enabled `pe-importers` plugin facets (`ImporterHost` + `AuthorPlugin`).
pub fn register_all() {
    register_author();
}

#[cfg(test)]
mod glb_material_tests {
    use engine::{assets, author, project};
    use serde_json::{Value, json};
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
    };

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(prefix: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "psychoengine-importers-mat-test-{prefix}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_glb(doc: Value, mut bin: Vec<u8>) -> Vec<u8> {
        let mut json_bytes = serde_json::to_vec(&doc).unwrap();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
        out.extend_from_slice(&json_bytes);
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E4942u32.to_le_bytes());
        out.extend_from_slice(&bin);
        out
    }

    fn two_slot_identical_finish_glb() -> Vec<u8> {
        let mut bin = Vec::new();
        let mut push_f32 = |data: &[f32]| {
            let offset = bin.len();
            for &v in data {
                bin.extend_from_slice(&v.to_le_bytes());
            }
            (offset, bin.len() - offset)
        };
        let pos_a = push_f32(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]);
        let pos_b = push_f32(&[2., 0., 0., 3., 0., 0., 2., 1., 0.]);
        let norm = push_f32(&[0., 0., 1., 0., 0., 1., 0., 0., 1.]);
        let uv = push_f32(&[0., 0., 1., 0., 0., 1.]);
        let doc = json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "prop", "mesh": 0}],
            "meshes": [{"primitives": [
                {"attributes": {"POSITION": 0, "NORMAL": 2, "TEXCOORD_0": 3}, "material": 0},
                {"attributes": {"POSITION": 1, "NORMAL": 2, "TEXCOORD_0": 3}, "material": 1}
            ]}],
            // Identical base PBR scalars on both slots — mergeStatic MUST still keep distinct material names separate!
            "materials": [
                {"name": "Hull", "pbrMetallicRoughness": {"baseColorFactor": [1.0, 1.0, 1.0, 1.0], "roughnessFactor": 0.55}},
                {"name": "Trim", "pbrMetallicRoughness": {"baseColorFactor": [1.0, 1.0, 1.0, 1.0], "roughnessFactor": 0.55}}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
                {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3", "min": [2, 0, 0], "max": [3, 1, 0]},
                {"bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC3"},
                {"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC2"}
            ],
            "bufferViews": [
                {"buffer": 0, "byteOffset": pos_a.0, "byteLength": pos_a.1},
                {"buffer": 0, "byteOffset": pos_b.0, "byteLength": pos_b.1},
                {"buffer": 0, "byteOffset": norm.0, "byteLength": norm.1},
                {"buffer": 0, "byteOffset": uv.0, "byteLength": uv.1}
            ],
            "buffers": [{"byteLength": bin.len()}]
        });
        make_glb(doc, bin)
    }

    #[test]
    fn gltf_import_settings_materials_slot_material_and_merge_static_preserve_refs_and_names() {
        crate::register_host();
        let bytes = two_slot_identical_finish_glb();
        let settings = json!({
            "mergeStatic": true,
            "materials": {
                "Hull": { "material": "hull_steel" },
                "Trim": { "material": "brass_trim" }
            }
        });
        let (packed, report) = crate::model::pipeline::import_local_with_limit(
            "prop.glb",
            &bytes,
            &settings,
            24 * 1024 * 1024,
        )
        .unwrap();
        assert_eq!(report["materialRefs"]["Hull"], "hull_steel");
        assert_eq!(report["materialRefs"]["Trim"], "brass_trim");

        // Decode VMD1 bundle and confirm both pieces kept distinct material_name AND material_ref under mergeStatic:true!
        let asset = world::Asset {
            digest: world::digest(&packed),
            format: "model".into(),
            source: assets::source_name(&world::digest(&packed), "model"),
            license: "MIT".into(),
            author: "test".into(),
            distribute: true,
            bytes: packed.len(),
            settings: json!({"importer": 2, "report": report}),
        };
        let mut p = project::template("blank").unwrap();
        p.assets.insert("prop_model".into(), asset);
        author::patch(
            &mut p,
            "scene.patch",
            &json!({"ops": [{
                "op": "create",
                "id": "prop_ent",
                "at": [0, 0, 0],
                "components": {"Visual": {"kind": "model", "asset": "prop_model"}}
            }]}),
        )
        .unwrap();
        let dir = TempDir::new("glb-import");
        assets::persist(dir.path(), &p.assets["prop_model"].digest, &packed).unwrap();
        let pkg = crate::model::pipeline::for_project(dir.path(), &p).unwrap();
        let model = &pkg.models.get("prop_model").expect("cooked model").model;
        assert_eq!(
            model.pieces.len(),
            2,
            "mergeStatic must keep distinct named material slots separate"
        );
        let pairs: Vec<(Option<&str>, Option<&str>)> = model
            .pieces
            .iter()
            .map(|piece| {
                (
                    piece.material_name.as_deref(),
                    piece.material.material_ref.as_deref(),
                )
            })
            .collect();
        assert!(pairs.contains(&(Some("Hull"), Some("hull_steel"))), "{pairs:?}");
        assert!(pairs.contains(&(Some("Trim"), Some("brass_trim"))), "{pairs:?}");

        // Rebuild with mergeStatic:true and NO material_ref overrides: slot names MUST still stay intact (never wiped to None)!
        let (packed_plain, _) = crate::model::pipeline::import_local_with_limit(
            "prop.glb",
            &bytes,
            &json!({"mergeStatic": true}),
            24 * 1024 * 1024,
        )
        .unwrap();
        let mut p2 = project::template("blank").unwrap();
        let d2 = world::digest(&packed_plain);
        p2.assets.insert(
            "prop_plain".into(),
            world::Asset {
                digest: d2.clone(),
                format: "model".into(),
                source: assets::source_name(&d2, "model"),
                license: "MIT".into(),
                author: "test".into(),
                distribute: true,
                bytes: packed_plain.len(),
                settings: json!({"importer": 2}),
            },
        );
        author::patch(
            &mut p2,
            "scene.patch",
            &json!({"ops": [{
                "op": "create",
                "id": "prop_plain_ent",
                "at": [0, 0, 0],
                "components": {"Visual": {"kind": "model", "asset": "prop_plain"}}
            }]}),
        )
        .unwrap();
        assets::persist(dir.path(), &d2, &packed_plain).unwrap();
        let pkg2 = crate::model::pipeline::for_project(dir.path(), &p2).unwrap();
        let names2: Vec<Option<&str>> = pkg2.models["prop_plain"]
            .model
            .pieces
            .iter()
            .map(|piece| piece.material_name.as_deref())
            .collect();
        assert_eq!(names2.len(), 2);
        assert!(
            names2.contains(&Some("Hull")) && names2.contains(&Some("Trim")),
            "{names2:?}"
        );
    }
}
