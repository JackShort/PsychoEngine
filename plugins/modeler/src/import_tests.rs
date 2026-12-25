//! What the importer makes of the kernel's files. A recipe's `shading` reaches
//! the engine as if somebody had typed it into the import settings.
use crate::kernel::{
    doc, eval, finish, glb, recipe,
    shading::{Family, Shading},
};
use art::{Vec2, Vec3, visual::Imported};
use pe_importers::model::pipeline;
use serde_json::{Value, json};
use world::shading::{BlendMask, CoatSlab, FAMILIES, SheenSlab};

struct File {
    imported: Imported,
    maps: Vec<Vec<u8>>,
    report: Value,
}
/// What the importer makes of a file, read back from what it stores.
fn convert(name: &str, bytes: &[u8], settings: &Value) -> anyhow::Result<File> {
    let (stored, report) = pipeline::import_local(name, bytes, settings)?;
    let (imported, maps) = pipeline::unpack(&stored)?;
    Ok(File { imported, maps, report })
}
fn built(shading: Option<&Value>, anisotropy: Option<&Value>, preset: &str) -> Vec<u8> {
    // Only a ball can be an eye, and nothing else is painted on it.
    let eye = shading.is_some_and(|s| s["family"] == "eye");
    let shape = if eye { json!({"op":"sphere","radius":0.5}) } else { json!({"op":"box","size":[1,1,1]}) };
    let mut doc = json!({"version":1,"nodes":[shape],"parts":[{"name":"a","node":0,"material":0}],
        "materials":[{"name":"m","settings":{"color":"#a08060"}}]});
    if !eye {
        doc["materials"][0]["preset"] = json!(preset);
    }
    let mut doc: doc::Doc = serde_json::from_value(doc).unwrap();
    doc.materials[0].shading = shading.map(|v| serde_json::from_value(v.clone()).unwrap());
    doc.materials[0].anisotropy = anisotropy.map(|v| serde_json::from_value(v.clone()).unwrap());
    let (model, _) = eval::evaluate(&doc, &mut Default::default()).unwrap();
    glb::write(&model).unwrap()
}
fn every_layer() -> Value {
    json!({"coat":{"weight":0.85,"roughness":0.08,"ior":1.55,"tint":[1.0,0.25,0.2],"normalScale":0.15},
        "sheen":{"weight":0.65,"roughness":0.4,"color":[0.9,0.85,0.7]},
        "blendMask":{"mode":"heightSlope","contrast":0.8,"slopeBias":0.5,"slopeSharpness":0.8,"heightBias":-0.1},
        "displacementScale":0.04,"displacementFrequency":6.0})
}

#[test]
fn a_recipe_needs_no_import_settings_for_any_family_or_slab() {
    let mut cases: Vec<Value> = vec![];
    for family in FAMILIES {
        cases.push(json!({"family":family}));
        cases.push(json!({"family":family,"weight":0.6,"roughness":0.35,"ior":1.4}));
        for (key, slab) in every_layer().as_object().unwrap() {
            cases.push(json!({"family":family,key:slab}));
        }
        let mut all = every_layer();
        all["family"] = json!(family);
        cases.push(all);
    }
    cases.push(json!({"family":"clearcoat","weight":0.0}));
    cases.push(json!({"family":"standard","coat":{},"sheen":{},"blendMask":{}}));
    cases.push(json!({"family":"eye","iris":0.2,"depth":0.6,"ior":1.376}));
    cases.push(json!({"family":"skin","roughness":0.58,"skinSpecular":0.6}));
    for preset in ["paint", "glass"] {
        let plain = built(None, None, preset);
        for shading in &cases {
            let file = convert("m.glb", &built(Some(shading), None, preset), &json!({})).unwrap();
            let typed = convert("m.glb", &plain, &json!({"materials":{"m":{"shading":shading}}})).unwrap();
            let (a, b) = (&file.imported.model.pieces, &typed.imported.model.pieces);
            assert_eq!(a.len(), 1);
            assert_eq!(a[0].material_name.as_deref(), Some("m"));
            let want: world::shading::Shading = serde_json::from_value(shading.clone()).unwrap();
            assert_eq!(a[0].material.shading, Some(want.clone()), "{preset} {shading}");
            // An eye also brings a picture of its own.
            if shading["family"] != "eye" {
                let mut typed = b[0].material.clone();
                typed.shading = Some(want);
                assert_eq!(a[0].material, typed, "{preset} {shading}");
            }
        }
    }
}
#[test]
fn a_brushed_recipe_material_equals_the_import_setting() {
    for (family, anisotropy) in [
        (None, json!({"strength":0.8,"rotation":1.2})),
        (None, json!({})),
        (Some(json!({"family":"clearcoat","weight":0.5})), json!({"strength":0.4})),
    ] {
        let file = convert("m.glb", &built(family.as_ref(), Some(&anisotropy), "steel"), &json!({})).unwrap();
        let typed = convert("m.glb", &built(family.as_ref(), None, "steel"), &json!({"materials":{"m":{"anisotropy":anisotropy}}})).unwrap();
        assert_eq!(file.imported.model.pieces[0].material, typed.imported.model.pieces[0].material);
        assert_eq!(file.report["relief"], typed.report["relief"]);
        assert!(file.report["relief"]["materials"]["m"]["anisotropy"].is_object(), "{}", file.report["relief"]);
        assert_eq!(file.maps, typed.maps);
    }
}
#[test]
fn a_setting_typed_at_import_still_wins() {
    let bytes = built(Some(&json!({"family":"skin"})), None, "paint");
    let file = convert("m.glb", &bytes, &json!({"materials":{"m":{"shading":{"family":"fabric"}}}})).unwrap();
    assert_eq!(file.imported.model.pieces[0].material.shading.unwrap().family, world::shading::Family::Fabric);
}
/// The modeler keeps its own copy of the names and ranges, because a field that
/// is absent means something else than its default.
#[test]
fn recipes_and_the_engine_agree_on_names_and_ranges() {
    let names: Vec<&str> = Family::ALL.map(Family::name).to_vec();
    assert_eq!(names, FAMILIES);
    let full = world::shading::Shading {
        iris: Some(0.2), depth: Some(0.5), skin_specular: Some(0.5),
        coat: Some(CoatSlab { tint: Some([0.5; 3]), normal_scale: Some(0.5), ..Default::default() }),
        sheen: Some(SheenSlab::default()), blend_mask: Some(BlendMask::default()),
        displacement_scale: Some(0.1), displacement_frequency: Some(4.), ..Default::default()
    };
    let full = serde_json::to_value(full).unwrap();
    let ours = serde_json::from_value::<Shading>(full.clone()).unwrap().value();
    fn keys(v: &Value, at: &str, out: &mut Vec<String>) {
        for (k, v) in v.as_object().into_iter().flatten() {
            out.push(format!("{at}/{k}"));
            keys(v, &format!("{at}/{k}"), out);
        }
    }
    let (mut a, mut b) = (vec![], vec![]);
    keys(&full, "", &mut a);
    keys(&ours, "", &mut b);
    assert_eq!(a, b);
    // Every number, at and around every limit either side might have.
    let mut tried = 0;
    for path in a.iter().filter(|p| !full.pointer(p).unwrap().is_object() && !p.ends_with("family") && !p.ends_with("mode")) {
        for x in [-1.01, -1., -0.01, 0., 0.04, 0.05, 0.25, 0.26, 0.49, 0.5, 0.51, 0.99, 1., 1.01, 2.5, 2.51, 32., 32.5] {
            for family in ["eye", "skin", "fabric"] {
                let mut v = json!({"family":family});
                let slot = path.trim_start_matches('/').split('/').fold(&mut v, |v, k| &mut v[k]);
                *slot = if full.pointer(path).unwrap().is_array() { json!([0.5, x, 0.5]) } else { json!(x) };
                let engine = serde_json::from_value::<world::shading::Shading>(v.clone()).unwrap().valid();
                let recipe = serde_json::from_value::<Shading>(v.clone()).unwrap().check("m").is_ok();
                assert_eq!(engine, recipe, "{v}");
                tried += 1;
            }
        }
    }
    assert!(tried > 900, "{tried}");
}

/// A small animal with everything soft: skin, a mane, a vest and two eyes.
const ANIMAL: &str = r##"
const hide = material("hide", { color: "#c08060", shading: { family: "skin", weight: 0.6 } })
const mane = material("mane", { color: "#30180c", shading: { family: "hair", weight: 0.8 } })
const vest = material("vest", "fabric", { color: "#305a90", shading: { family: "fabric", weight: 0.7 } })
const eye = material("eye", { iris: "#2f7fd0", shading: { family: "eye" } })
const trunk = limb([[0, 0.2, 0], [0, 0.5, 0], [0, 0.72, 0]], [0.14, 0.12, 0.07]).paint(vest)
const head = ellipsoid(0.24, 0.26, 0.24).at([0, 0.85, 0])
const arms = limb([[0.1, 0.55, 0], [0.42, 0.55, 0]], [0.05, 0.035]).mirror("x")
const eyes = ellipsoid(0.05, 0.05, 0.05).at([0.05, 0.87, -0.095]).mirror("x").paint(eye)
const locks = range(3).map((i) => limb([[-0.05 + i * 0.05, 0.97, 0.05], [-0.06 + i * 0.06, 0.85, 0.135], [-0.06 + i * 0.06, 0.7, 0.13]], [0.02, 0.018, 0.006]))
part("animal", [blend([trunk, head, arms], 0.05).add(eyes), blend(locks, 0.006).paint(mane)], { material: hide })
rig([
  { name: "trunk", head: [0, 0.2, 0], tail: [0, 0.7, 0] },
  { name: "head", parent: "trunk", head: [0, 0.74, 0], tail: [0, 0.97, 0] },
  { name: "arm", parent: "trunk", head: [0.12, 0.55, 0], tail: [0.44, 0.55, 0], mirror: true },
])
clip("nod", { seconds: 1, loop: true, tracks: { head: [{ time: 0, rotate: [0, 0, 0] }, { time: 0.5, rotate: [25, 0, 0] }, { time: 1, rotate: [0, 0, 0] }] } })
"##;

#[test]
fn a_soft_animal_arrives_with_its_slots_pictures_directions_and_bones() {
    let doc = recipe::run(ANIMAL, &Default::default()).unwrap();
    let (mut model, _) = eval::evaluate(&doc, &mut Default::default()).unwrap();
    let options = finish::Options { limit: Some(256), ..Default::default() };
    finish::finish(&mut model, &doc.finish, &options, &mut Default::default()).unwrap();
    let package = convert("m.glb", &glb::write(&model).unwrap(), &json!({})).unwrap();
    let (made, stream) = (&package.imported.model, &package.imported.stream);
    let vertices = |p: &art::visual::Piece| {
        let mut out: Vec<u32> = stream.indices[p.first as usize..(p.first + p.count) as usize].to_vec();
        out.sort_unstable();
        out.dedup();
        out.into_iter().map(|i| stream.vertices[i as usize]).collect::<Vec<_>>()
    };
    let slot = |name: &str| made.pieces.iter().find(|p| p.material_name.as_deref() == Some(name)).unwrap_or_else(|| panic!("no slot {name}"));
    let mut names: Vec<_> = made.pieces.iter().filter_map(|p| p.material_name.as_deref()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names, ["eye", "hide", "mane", "vest"]);

    // Every slot has its family and an image in the recipe's colour.
    for (name, family, color) in [("hide", Family::Skin, 0xc08060), ("mane", Family::Hair, 0x30180c), ("vest", Family::Fabric, 0x305a90)] {
        let p = slot(name);
        assert_eq!(json!(p.material.shading.as_ref().unwrap().family), json!(family.name()));
        let tile = art::material::parse(&package.maps[p.material.texture.unwrap() as usize]).unwrap()[0].decode().unwrap();
        let edge = (tile.color.len() / 4).isqrt();
        let seen: Vec<[u8; 3]> = vertices(p).iter().map(|v| {
            let at = |x: f32| ((x * edge as f32) as usize).min(edge - 1);
            let k = (at(v.uv[1]) * edge + at(v.uv[0])) * 4;
            [tile.color[k], tile.color[k + 1], tile.color[k + 2]]
        }).collect();
        for c in 0..3 {
            let mean = seen.iter().map(|s| f64::from(s[c])).sum::<f64>() / seen.len() as f64;
            let want = f64::from(color >> (16 - 8 * c) & 255);
            assert!((mean - want).abs() < 40., "{name} channel {c}: {mean} for {want}");
        }
    }
    // Each eye shows a pupil and an iris in front, with white around them.
    let eye = slot("eye");
    let tile = art::material::parse(&package.maps[eye.material.texture.unwrap() as usize]).unwrap()[0].decode().unwrap();
    let edge = (tile.color.len() / 4).isqrt();
    let texel = |u: f32| &tile.color[(edge / 2 * edge + (u * edge as f32) as usize) * 4..][..3];
    assert!(texel(0.5).iter().all(|c| *c < 40), "{:?}", texel(0.5));
    assert!(texel(0.62)[2] > texel(0.62)[0] + 60, "{:?}", texel(0.62));
    assert!(texel(0.85).iter().all(|c| *c > 200), "{:?}", texel(0.85));
    for side in [-1., 1.] {
        let iris: Vec<_> = vertices(eye).into_iter().filter(|v| v.pos[0] * side > 0. && Vec2::from(v.uv).distance(Vec2::splat(0.5)) < 0.16).collect();
        assert!(iris.len() > 4 && iris.iter().all(|v| v.normal[2] < -90), "{}", iris.len());
        // One bone carries all of it, so it does not stretch when the head turns.
        assert!(iris.iter().all(|v| v.weights[0] == 255 && v.joints[0] == iris[0].joints[0]));
    }
    // Hair runs back over the head and then falls, as its locks do.
    let mane = vertices(slot("mane"));
    let top = mane.iter().map(|v| v.pos[1]).fold(f32::MIN, f32::max);
    let along = |v: &art::visual::ModelVertex| if v.pos[1] > top - 0.13 { Vec3::new(0., -0.82, 0.57) } else { Vec3::NEG_Y };
    let with = mane.iter().filter(|v| art::visual::flow::decode(v.normal).is_some_and(|d| d.dot(along(v)) > 0.3)).count();
    assert!(with * 20 > mane.len() * 19, "{with} of {}", mane.len());

    let rig = &made.rig;
    let parent = |name: &str| rig.nodes.iter().find(|n| n.name == name).unwrap_or_else(|| panic!("no bone {name}")).parent.map(|p| rig.nodes[p].name.as_str());
    assert_eq!((parent("head"), parent("arm_right"), parent("arm_left")), (Some("trunk"), Some("trunk"), Some("trunk")));
    let bones: Vec<_> = rig.skins[0].joints.iter().map(|j| rig.nodes[*j].name.as_str()).collect();
    assert_eq!(bones, ["trunk", "head", "arm_right", "arm_left"]);
    assert_eq!((rig.clips[0].name.as_str(), rig.clips[0].length), ("nod", 1.));
}
