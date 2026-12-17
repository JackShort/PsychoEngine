//! FBX color layers can carry masks or unpainted corners. A zero RGBA
//! tuple on an otherwise opaque, textured draw must not punch a hole.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Auto,
    Rgb,
    Rgba,
    Ignore,
}

#[derive(Default)]
struct Changes {
    neutral: usize,
    alpha: usize,
    ignored: usize,
}
impl Changes {
    fn apply(&mut self, mode: Mode, m: &Finish, color: &mut [u8; 4]) {
        let opaque = m.texture.is_some() && !m.blend && m.cutoff == 0. && m.color[3] >= 1.;
        match mode {
            Mode::Ignore if *color != [255; 4] => {
                self.ignored += 1;
                *color = [255; 4];
            }
            Mode::Auto if opaque && *color == [0; 4] => {
                self.neutral += 1;
                *color = [255; 4];
            }
            Mode::Auto | Mode::Rgb if (opaque || mode == Mode::Rgb) && color[3] != 255 => {
                self.alpha += 1;
                color[3] = 255;
            }
            _ => {}
        }
    }
    fn changed(&self) -> bool {
        self.neutral + self.alpha + self.ignored > 0
    }
    fn report(&self, mode: Mode, legacy: bool) -> Value {
        json!({"version":1,"mode":mode,"legacy":legacy,
            "neutralized":self.neutral,"opaqueAlpha":self.alpha,"ignored":self.ignored})
    }
}

pub(super) fn source(src: &mut Source, settings: &Value) -> Result<Value> {
    let mode = settings
        .get("vertexColors")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .context("FBX vertexColors must be auto, rgb, rgba or ignore")?
        .unwrap_or(Mode::Auto);
    let mut counts = Changes::default();
    for piece in &mut src.pieces {
        for v in &mut piece.vertices {
            counts.apply(mode, &piece.material, &mut v.color);
        }
    }
    if mode == Mode::Auto && counts.changed() {
        src.warnings.insert(format!(
            "Opaque FBX vertex colors used {} neutral samples and {} forced alpha values. Set vertexColors to rgba to preserve all four channels.",
            counts.neutral,counts.alpha));
    }
    Ok(counts.report(mode, false))
}

// Legacy cooked packages predate the FBX vertex-color policy. Both
// project packing and read-only agent inspection take this path before
// computing the mesh ID. Never alter source bytes or a sealed web build.
pub(super) fn compatibility(model: &mut Imported, report: &mut Value) {
    if report.get("vertexColors").is_some()
        || !report["file"]
            .as_str()
            .is_some_and(|f| f.to_ascii_lowercase().ends_with(".fbx"))
    {
        return;
    }
    let mut changes = Changes::default();
    let pieces = &model.model.pieces;
    let mut fix = |s: &mut Stream, detail: bool| {
        if s.vertices.iter().all(|v| v.color[3] == 255) {
            return;
        }
        for (i, piece) in pieces.iter().enumerate() {
            let [first, count] = if detail {
                let Some(meta) = &model.model.detail else {
                    continue;
                };
                meta.ranges[i]
            } else {
                [piece.first, piece.count]
            };
            // The model packer emits a disjoint vertex range per piece.
            // Both sets of index ranges were validated by Package::read.
            for &id in &s.indices[first as usize..first as usize + count as usize] {
                changes.apply(
                    Mode::Auto,
                    &piece.material,
                    &mut s.vertices[id as usize].color,
                );
            }
        }
    };
    fix(&mut model.stream, false);
    fix(&mut model.detail, true);
    if changes.changed() {
        report["vertexColors"] = changes.report(Mode::Auto, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn solid() -> Finish {
        Finish {
            texture: Some(0),
            ..Default::default()
        }
    }
    #[test]
    fn color_modes_are_explicit_and_masks_survive() {
        let apply = |mode, material: Finish, mut color| {
            Changes::default().apply(mode, &material, &mut color);
            color
        };
        assert_eq!(apply(Mode::Auto, solid(), [0; 4]), [255; 4]);
        assert_eq!(apply(Mode::Auto, solid(), [0, 0, 0, 255]), [0, 0, 0, 255]);
        assert_eq!(apply(Mode::Auto, solid(), [3, 10, 2, 5]), [3, 10, 2, 255]);
        for m in [
            Finish::default(),
            Finish {
                cutoff: 0.5,
                ..solid()
            },
            Finish {
                blend: true,
                ..solid()
            },
            Finish {
                color: [1., 1., 1., 0.4],
                ..solid()
            },
        ] {
            assert_eq!(apply(Mode::Auto, m, [0; 4]), [0; 4]);
        }
        assert_eq!(apply(Mode::Rgba, solid(), [0; 4]), [0; 4]);
        assert_eq!(apply(Mode::Rgb, solid(), [0; 4]), [0, 0, 0, 255]);
        assert_eq!(apply(Mode::Ignore, solid(), [40, 34, 35, 210]), [255; 4]);
        assert!(source(&mut Source::default(), &json!({"vertexColors":"opaque"})).is_err());
    }

    #[test]
    fn older_fbx_data_applies_opaque_repair_once_at_both_levels() {
        let mut model = Imported::default();
        let make = || Stream {
            vertices: vec![
                ModelVertex {
                    color: [0; 4],
                    ..Default::default()
                };
                6
            ],
            indices: vec![0, 1, 2, 3, 4, 5],
            ..Default::default()
        };
        model.stream = make();
        model.detail = make();
        model.model.detail = Some(Detail {
            page: 0,
            threshold: 100.,
            ranges: vec![[0, 3], [3, 3]],
        });
        model.model.pieces = vec![
            Piece {
                count: 3,
                material: solid(),
                ..Default::default()
            },
            Piece {
                first: 3,
                count: 3,
                material: Finish {
                    cutoff: 0.5,
                    ..solid()
                },
                ..Default::default()
            },
        ];

        let before = model.mesh_id();
        for mut skip in [
            json!({"file":"a.gltf"}),
            json!({"file":"b.fbx","vertexColors":{"mode":"rgba"}}),
        ] {
            compatibility(&mut model, &mut skip);
            assert_eq!(before, model.mesh_id());
        }
        let mut report = json!({"file":"scene/archive.FBX"});
        compatibility(&mut model, &mut report);
        assert_eq!(report["vertexColors"]["neutralized"], 6);
        assert_eq!(report["vertexColors"]["legacy"], true);
        let after = model.mesh_id();
        assert_ne!(before, after);
        compatibility(&mut model, &mut report);
        assert_eq!(after, model.mesh_id());
        for s in [&model.stream, &model.detail] {
            for (i, v) in s.vertices.iter().enumerate() {
                assert_eq!(v.color, if i < 3 { [255; 4] } else { [0; 4] });
            }
        }
    }
}
