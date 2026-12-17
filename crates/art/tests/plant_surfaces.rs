//! Optional native geometry audit on a licensed local build with a gait rig.
//! Reads only world.json, scenery.json, the foundation and the model's detail.
#![cfg(feature = "cook")]
use art::{
    Mat4,
    scene::{Geometry, Manifest},
    visual::*,
};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use world::visual::{Motion, MotionIndex};

#[derive(Default)]
struct Samples {
    clearance: Vec<f32>,
    anchor: f32,
    toes: usize,
    worst: Option<Value>,
}
impl Samples {
    fn add(&mut self, pose: &Pose, body: Mat4, probes: &[SoleProbe<'_>], clip: &str, seconds: f32) {
        for probe in probes {
            let Some(v) = probe.measure(body, pose) else {
                continue;
            };
            let contact = pose.footprints.iter().find(|q| q.node == v.node).unwrap();
            if !contact.contact || contact.weight < 0.999 {
                continue;
            }
            if self.clearance.iter().all(|&x| x > v.minimum) {
                self.worst =
                    Some(json!({"clip":clip,"seconds":seconds,"contact":v,"toe":contact.toe}));
            }
            self.clearance.push(v.minimum);
            self.anchor = self.anchor.max(contact.error);
            self.toes += contact.toe.is_some() as usize;
        }
    }
    fn report(mut self) -> Value {
        self.clearance.sort_by(f32::total_cmp);
        let c = &self.clearance;
        if c.is_empty() {
            return json!({"samples":0});
        }
        json!({"samples":c.len(),"toeSamples":self.toes,"minimum":c[0],"median":c[c.len()/2],"maximum":c.last(),
        "belowTwoMm":c.iter().filter(|&&h|h< -0.002).count(),
        "belowFiveMm":c.iter().filter(|&&h|h< -0.005).count(),
        "aboveFiveMm":c.iter().filter(|&&h|h>0.005).count(),
        "maxAnkleError":self.anchor,"worst":self.worst})
    }
}

#[test]
#[ignore = "needs a local indexed asset in CONTACT_APP and CONTACT_MODEL"]
fn replay_contact_surfaces() {
    let root = PathBuf::from(std::env::var_os("CONTACT_APP").expect("CONTACT_APP"));
    let name = std::env::var("CONTACT_MODEL").expect("CONTACT_MODEL");
    let world = fs::read(root.join("world.json")).unwrap();
    let project: Value = serde_json::from_slice(&world).unwrap();
    let manifest: Manifest =
        serde_json::from_slice(&fs::read(root.join("scenery.json")).unwrap()).unwrap();
    let model = manifest
        .visuals
        .models
        .iter()
        .find(|m| m.source == name)
        .expect("model slot");
    let load = |id| {
        let p = manifest.pages.iter().find(|p| p.id == id).unwrap();
        let bytes = fs::read(root.join(format!("scenery/{}.mesh", p.name))).unwrap();
        Geometry::decode(p, &bytes).unwrap().visuals
    };
    let base = load(0);
    let detail = model.detail.as_ref().map(|d| load(d.page));
    if let Some(page) = &detail {
        model.validate_detail(page).unwrap();
    }
    model.validate(&base).unwrap();
    let tracks: Motion =
        serde_json::from_value(project["assets"][&name]["settings"]["motion"].clone()).unwrap();
    let db = MotionIndex::new(&tracks).unwrap();
    let body = model
        .correction
        .as_ref()
        .map_or(Mat4::IDENTITY, Mat4::from_cols_array);
    let rig = &model.rig;
    let feet = &tracks
        .values()
        .find_map(|c| c.locomotion.as_ref())
        .unwrap()
        .rig
        .feet;
    let mut totals = vec![];
    for level in [false, true] {
        if level && detail.is_none() {
            continue;
        }
        let probes = feet
            .iter()
            .filter_map(|f| {
                SoleProbe::new(
                    model,
                    &base,
                    if level { detail.as_ref() } else { None },
                    &f.node,
                )
            })
            .collect::<Vec<_>>();
        assert!(
            !probes.is_empty(),
            "no majority foot weights or rigid shoes"
        );
        for strength in [0., 1.] {
            let mut pose = Pose::default();
            let mut total = Samples::default();
            let mut by_clip = vec![];
            let mut animations = 0;
            for (i, clip) in rig.clips.iter().enumerate() {
                let Some(track) = tracks.get(&clip.name).and_then(|v| v.locomotion.as_ref()) else {
                    continue;
                };
                let mut rows = Samples::default();
                for j in 0..track.samples.len() {
                    let seconds = clip.length * j as f32 / (track.samples.len() - 1) as f32;
                    let mut control = world::Presentation::default();
                    control
                        .animate(
                            None,
                            None,
                            Some(
                                serde_json::from_value(json!({"locomotion":{
                                    "mode":"manual","toePlant":strength
                                }}))
                                .unwrap(),
                            ),
                        )
                        .unwrap();
                    control.clip = Some(clip.name.clone());
                    control.seconds = seconds;
                    db.preview(&mut control, Mat4::IDENTITY, 1., 0.).unwrap();
                    let status = rig.controlled(
                        &base.keys,
                        Playback {
                            clip: Some(i),
                            seconds,
                            speed: 1.,
                            looping: track.looping,
                            model: body,
                            animation: control.animation.as_ref(),
                        },
                        &mut pose,
                    );
                    assert_eq!(status.unresolved, 0);
                    animations += 1;
                    rows.add(&pose, body, &probes, &clip.name, seconds);
                    total.add(&pose, body, &probes, &clip.name, seconds);
                }
                by_clip.push(json!({"clip":clip.name,"summary":rows.report()}));
            }
            assert!(!total.clearance.is_empty());
            let summary = total.report();
            println!(
                "SURFACES {}",
                json!({"model":name,"digest":world::digest(&world),"fine":level,
                "toePlant":strength,"clips":by_clip,"animations":animations,"summary":summary})
            );
            totals.push(summary);
        }
    }
    for pair in totals.chunks_exact(2) {
        let (old, new) = (&pair[0], &pair[1]);
        assert_eq!(old["samples"], new["samples"]);
        assert_eq!(old["toeSamples"], new["toeSamples"]);
        assert_eq!(old["maxAnkleError"], new["maxAnkleError"]);
        if std::env::var_os("CONTACT_STRICT").is_some() {
            assert!(new["toeSamples"].as_u64().unwrap() > 0);
            assert!(new["minimum"].as_f64().unwrap() > -0.005);
            assert!(new["maximum"].as_f64().unwrap() < 0.005);
            assert!(new["belowTwoMm"].as_u64() < old["belowTwoMm"].as_u64());
        }
    }
}
