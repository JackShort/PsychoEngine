//! The actors in the frame of the world script.
use super::*;
use crate::rules::values::{self, Take};
use crate::rules::{FrameActors, component, set};
use crate::sdk::ActorView;
use psychoscript::{HostCtx, Val};

/// What a script sees of a body besides its pose.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Mass {
    mass: f32,
    inertia: [f32; 3],
    inertia_orientation: [f32; 4],
    center_of_mass: [f32; 3],
    world_center_of_mass: [f32; 3],
    auto_inertia: bool,
}
impl Arcade {
    fn mass(&self, key: &str) -> Option<Mass> {
        let def = self.physics.body(key)?;
        Some(Mass {
            mass: def.mass,
            inertia: self.physics.principal_inertia(key)?,
            inertia_orientation: self.physics.principal_orientation(key)?,
            center_of_mass: def.center_of_mass,
            world_center_of_mass: self.physics.center_of_mass(key)?,
            auto_inertia: def.inertia.is_none(),
        })
    }
    pub(crate) fn raw_actor(&self, key: &str) -> Option<Value> {
        let mut actor = json!(self.poses.get(key)?);
        actor.as_object_mut()?.remove(STAGED);
        if let Some(r) = self.navigation.as_ref().and_then(|s| s.report(key)) {
            actor["navigation"] = r;
        }
        if let Some(body) = self.physics.pose(key) {
            for part in [
                serde_json::to_value(body).ok()?,
                serde_json::to_value(self.mass(key)?).ok()?,
            ] {
                let Value::Object(part) = part else {
                    return None;
                };
                actor.as_object_mut()?.extend(part);
            }
        }
        Some(actor)
    }
}

/// One actor, with everything worked out that can fail or that takes its time.
struct Row<'a> {
    key: &'a str,
    /// The fields to show. All of them without a view.
    view: Option<&'a ActorView>,
    pose: &'a Presentation,
    navigation: Option<Value>,
    body: Option<&'a physics::Pose>,
    mass: Option<Mass>,
    /// Its animation as scripts see it, and what the clip adds behind all other fields.
    animation: serde_json::Map<String, Value>,
    data: &'a Value,
    handle: Option<crate::sdk::Handle>,
}
/// The actors that a frame shows, in the order of their names.
pub(crate) struct Rows<'a>(Vec<Row<'a>>, &'a [physics::ContactEvent]);

const MASS: [&str; 6] = [
    "mass",
    "inertia",
    "inertiaOrientation",
    "centerOfMass",
    "worldCenterOfMass",
    "autoInertia",
];
/// What a running sequence lays over the animation. The script's own is still there.
const STAGED: &str = "staged";
const ANIMATION: [&str; 6] = ["animation", "clipTime", "clipDuration", "clipEnded", "rootDelta", "markers"];

impl<'a> Rows<'a> {
    pub fn new(game: &'a Arcade, stage: &'a Stage, shown: &[(&'a String, &'a Driver)]) -> Result<Self> {
        let view = stage.actor_view.as_ref();
        let any = |fields: &[&str]| view.is_none_or(|v| fields.iter().any(|f| v.shows(f)));
        let (mass, animated, routed) = (any(&MASS), any(&ANIMATION), any(&["navigation"]));
        if !shown.is_empty() {
            stage.timelines.check()?;
        }
        crate::parallel::par_try_map_indexed(shown, 32, |_, &(key, spec)| {
            let pose = game.poses.get(key).ok_or("missing scripted actor")?;
            let mut animation = json!({});
            if animated {
                if let Some(a) = &pose.animation {
                    animation["animation"] = json!(a);
                }
                stage.timelines.decorate(key, &mut animation, game.previous.get(key), pose)?;
            }
            let Value::Object(animation) = animation else { unreachable!("made as an object") };
            let body = game.physics.pose(key);
            Ok(Row {
                key,
                view,
                pose,
                navigation: game.navigation.as_ref().filter(|_| routed).and_then(|s| s.report(key)),
                body,
                mass: match body {
                    Some(_) if mass => Some(game.mass(key).ok_or("missing scripted actor")?),
                    _ => None,
                },
                animation,
                data: &spec.data,
                handle: game.level_handle(stage, key),
            })
        })
        .map(|rows| Self(rows, if view.is_none_or(ActorView::contacts) { game.physics.pending_contacts() } else { &[] }))
    }
}

impl Row<'_> {
    fn shows(&self, field: &str) -> bool {
        field != STAGED && self.view.is_none_or(|v| v.shows(field))
    }
    fn own(&self, field: &str) -> Take<'static> {
        if self.shows(field) { Take::Own } else { Take::Nothing }
    }
    fn write<'a>(&self, c: &mut HostCtx<'a>, depth: usize) -> Result<Val<'a>> {
        let actor = c.object_with_capacity(if self.view.is_some() { 8 } else { 32 });
        // A body has a position and a rotation of its own. They stand where those of the pose do.
        values::fields(c, actor, self.pose, depth, &|key| match (key, self.body) {
            _ if !self.shows(key) => Take::Nothing,
            ("translation", Some(body)) => Take::Numbers(&body.translation),
            ("rotation", Some(body)) => Take::Numbers(&body.rotation),
            ("animation", _) => self.animation.get("animation").map_or(Take::Own, Take::Json),
            _ => Take::Own,
        })?;
        if let Some(v) = &self.navigation {
            let v = component(c, v, depth)?;
            set(c, actor, "navigation", v)?;
        }
        if let Some(body) = self.body {
            values::fields(c, actor, body, depth, &|key| match key {
                "translation" | "rotation" => Take::Nothing,
                _ => self.own(key),
            })?;
        }
        if let Some(mass) = &self.mass {
            values::fields(c, actor, mass, depth, &|key| self.own(key))?;
        }
        for (key, v) in self.animation.iter().filter(|(key, _)| *key != "animation" && self.shows(key)) {
            let v = component(c, v, depth)?;
            set(c, actor, key, v)?;
        }
        if self.shows("data") {
            let v = component(c, self.data, depth)?;
            set(c, actor, "data", v)?;
        }
        if let Some(handle) = &self.handle {
            let v = values::value(c, handle, depth)?;
            set(c, actor, "handle", v)?;
        }
        Ok(actor)
    }
    fn json(&self) -> Result<Value> {
        let mut actor = json!(self.pose);
        actor.as_object_mut().and_then(|a| a.remove(STAGED));
        if let Some(v) = self.animation.get("animation") {
            actor["animation"] = v.clone();
        }
        if let Some(v) = &self.navigation {
            actor["navigation"] = v.clone();
        }
        let fields = actor.as_object_mut().ok_or("a pose has fields")?;
        for part in [self.body.map(serde_json::to_value), self.mass.as_ref().map(serde_json::to_value)] {
            if let Some(Value::Object(part)) = part.transpose().map_err(|e| e.to_string())? {
                fields.extend(part);
            }
        }
        fields.extend(
            self.animation
                .iter()
                .filter(|(k, _)| *k != "animation")
                .map(|(k, v)| (k.clone(), v.clone())),
        );
        fields.insert("data".into(), self.data.clone());
        if let Some(view) = self.view {
            fields.retain(|key, _| view.shows(key));
        }
        if let Some(handle) = &self.handle {
            fields.insert("handle".into(), json!(handle));
        }
        Ok(actor)
    }
}
impl FrameActors for Rows<'_> {
    fn contacts(&self) -> &[physics::ContactEvent] {
        self.1
    }
    fn json(&self) -> Result<Value> {
        let values = crate::parallel::par_try_map_indexed(&self.0, 32, |_, row| row.json())?;
        Ok(Value::Object(
            self.0
                .iter()
                .map(|r| r.key.to_string())
                .zip(values)
                .collect(),
        ))
    }
    fn write<'a>(&self, c: &mut HostCtx<'a>, depth: usize) -> Result<Val<'a>> {
        let actors = c.object_with_capacity(self.0.len());
        for row in &self.0 {
            let v = row.write(c, depth + 2)?;
            set(c, actors, row.key, v)?;
        }
        Ok(actors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{Rules, values::tests::same};

    /// Contacts with and without what they may leave out.
    fn contacts(n: usize) -> Vec<physics::ContactEvent> {
        let speed = |k: usize| (k % 3) as f32 * 0.7;
        (0..n)
            .map(|k| physics::ContactEvent {
                a: format!("a{k}"),
                b: format!("b{k}"),
                phase: [physics::ContactPhase::Begin, physics::ContactPhase::Stay, physics::ContactPhase::End][k % 3],
                sensor: k % 2 == 0,
                point: [k as f32 * 0.1, -0., 3.3],
                normal: [0., 1., 0.],
                penetration: 0.01,
                impulse: if k % 5 == 4 { f32::NAN } else { 2.5 },
                tangent_impulse: speed(k),
                closing_speed: speed(k + 1),
                tangent_speed: speed(k + 2),
                part_a: (k % 2 == 1).then_some(3),
                part_b: (k % 3 == 1).then_some(0),
                surface_a: (k % 4 == 1).then(|| "wood".into()),
                surface_b: (k % 4 > 1).then(|| "stone".into()),
            })
            .collect()
    }
    /// An actor as frames held it while they were JSON as a whole.
    fn old(game: &Arcade, stage: &Stage, key: &str) -> Option<Value> {
        let pose = game.poses.get(key)?;
        let mut actor = json!(pose);
        if let Some(r) = game.navigation.as_ref().and_then(|s| s.report(key)) {
            actor["navigation"] = r;
        }
        if let Some(body) = game.physics.pose(key) {
            let Value::Object(body) = serde_json::to_value(body).ok()? else {
                return None;
            };
            actor.as_object_mut()?.extend(body);
            let def = game.physics.body(key)?;
            actor["mass"] = json!(def.mass);
            actor["inertia"] = json!(game.physics.principal_inertia(key)?);
            actor["inertiaOrientation"] = json!(game.physics.principal_orientation(key)?);
            actor["centerOfMass"] = json!(def.center_of_mass);
            actor["worldCenterOfMass"] = json!(game.physics.center_of_mass(key)?);
            actor["autoInertia"] = json!(def.inertia.is_none());
        }
        stage
            .timelines
            .decorate(key, &mut actor, game.previous.get(key), pose)
            .ok()?;
        actor["data"] = stage.actors[key].data.clone();
        if let Some(handle) = game.level_handle(stage, key) {
            actor["handle"] = json!(handle)
        }
        Some(actor)
    }

    #[test]
    fn a_script_sees_actors_as_when_they_were_json() {
        let mut p = crate::fixtures::example();
        let source = "return {step(f){return {actors:{car:{actions:[-1,1].flatMap(x=>[-1,1].map(z=>({type:'wheel',value:{mount:[x*0.7,0,z*1.3]}})))}}}}}";
        p.scripts.insert(p.game.rules.clone(), source.into());
        for (id, parts) in [
            (
                "car",
                json!({"Transform": {"translation": [0, 0.7, 30]}, "Driver": {"data": {"z": [1, null], "a": -2}},
                "Body": {"kind": "dynamic", "mass": 1200, "shape": {"type": "box", "halfExtents": [0.8, 0.18, 1.7]}}}),
            ),
            (
                "lamp",
                json!({"Transform": {"translation": [5, 3, 30]}, "Driver": {},
                "Light": {"color": "#ffcc88", "lumens": 800, "radius": 12}}),
            ),
            (
                "plain",
                json!({"Transform": {"translation": [9, 1, 30]}, "Driver": {"receive": true}}),
            ),
        ] {
            p.scene.entities.push(
                serde_json::from_value(json!({"id": id, "name": id, "components": parts})).unwrap(),
            );
        }
        let code = cook_rules(source).unwrap();
        let mut run = Run::new(&p, &code, 1, 0).unwrap();
        run.advance(20).unwrap();
        let mut game = (*run.state.play.as_ref().unwrap()).clone();
        // What no field of a scene can say, and numbers that JSON has no word for.
        let pose = game.poses.get_mut("plain").unwrap();
        (pose.section_mask, pose.seconds, pose.translation[0]) = (5, f32::NAN, -0.);
        (pose.roughness, pose.metallic, pose.wetness) = (Some(0.1), Some(f32::INFINITY), Some(0.));
        (
            pose.wetness_direct,
            pose.layer_blend,
            pose.layer_blend_offset,
        ) = (Some(true), Some(0.3), Some(-0.2));
        for (slot, tint) in [("b", [1., 0.5, 0.1]), ("10", [0.; 3]), ("a", [1.; 3])] {
            pose.materials.insert(
                slot.into(),
                MaterialOverride {
                    tint: Some(tint),
                    ..Default::default()
                },
            );
        }
        let stage = Stage::from_project(&p);
        let shown = stage
            .actors
            .iter()
            .filter(|(k, _)| game.poses.contains_key(*k))
            .collect::<Vec<_>>();
        let rows = Rows::new(&game, &stage, &shown).unwrap();
        let before = shown
            .iter()
            .map(|(k, _)| ((*k).clone(), old(&game, &stage, k).unwrap()));
        let before = Value::Object(before.collect());
        assert_eq!(before["car"]["wheels"].as_array().unwrap().len(), 4);
        assert!(before["lamp"]["light"].is_object() && before["plain"]["materials"].is_object());
        assert!(before["plain"]["seconds"].is_null() && before["plain"]["sectionMask"] == 5);
        assert_eq!(
            before.to_string(),
            FrameActors::json(&rows).unwrap().to_string()
        );
        Rules::new(&code).unwrap().in_script(|c| {
            let [a, b] = [component(c, &before, 1)?, rows.write(c, 1)?];
            same(c, a, b, "actors");
            for n in [0, 1, 8, 9, 40] {
                let list = contacts(n);
                let [a, b] = [component(c, &json!(list), 1)?, values::value(c, &list[..], 1)?];
                same(c, a, b, "contacts");
            }
            Ok(())
        });
    }

    #[test]
    fn a_view_shows_the_fields_it_names_and_changes_no_other() {
        let mut p = crate::fixtures::example();
        let source = "return {step(f){const seen={};for(const id in f.actors)seen[id]=Object.keys(f.actors[id]);return {state:{seen}}}}";
        p.scripts.insert(p.game.rules.clone(), source.into());
        for id in ["a", "b"] {
            let body = json!({"kind": "kinematic", "shape": {"type": "sphere", "radius": 0.5}});
            let parts = json!({"Transform": {"translation": [5, 2, 30]}, "Driver": {"data": {"n": 1}}, "Body": body});
            p.scene.entities.push(serde_json::from_value(json!({"id": id, "name": id, "components": parts})).unwrap());
        }
        let play = |view: Value| {
            let mut p = p.clone();
            p.game.play.get_or_insert_default().actor_view = serde_json::from_value(view).unwrap();
            assert!(p.validate().is_ok(), "{:?}", p.issues());
            let mut run = Run::new(&p, &cook_rules(&crate::sdk::link(&p, source).unwrap()).unwrap(), 1, 0).unwrap();
            run.advance(3).unwrap();
            let stage = Stage::from_project(&p);
            let game = run.state.play.as_ref().unwrap();
            let shown = stage.actors.iter().filter(|(k, _)| ["a", "b"].contains(&k.as_str())).collect::<Vec<_>>();
            let rows = FrameActors::json(&Rows::new(game, &stage, &shown).unwrap()).unwrap();
            (game.state["seen"].clone(), rows)
        };
        let (seen, all) = play(Value::Null);
        assert_eq!(seen["a"].as_array().unwrap().len(), all["a"].as_object().unwrap().len());
        let names = ["mass", "translation", "velocity", "data", "wheels"];
        let (seen, some) = play(json!({"ids": ["a", "gone"], "fields": names}));
        assert_eq!(seen, json!({"a": ["translation", "velocity", "mass", "data"]}));
        for key in ["translation", "velocity", "mass", "data"] {
            assert_eq!(some["a"][key], all["a"][key], "{key}");
        }
        assert_eq!(some["a"].as_object().unwrap().len(), 4);
        assert_eq!(play(json!("none")).0, json!({}));
        assert_eq!(play(json!("handles")).0["b"], json!([]));

        for (view, sdk, told) in [
            (json!({"fields": ["speed"]}), None, "unknown actorView field speed"),
            (json!({"components": ["Transform"]}), None, "play.actorView.components needs play.sdk"),
            (json!("none"), Some(json!({"version": 1})), "Set play.sdk.actorView instead"),
        ] {
            let mut play = Play { actor_view: serde_json::from_value(view).unwrap(), ..Default::default() };
            play.sdk = sdk.map(|v| serde_json::from_value(v).unwrap());
            let error = play.validate().unwrap_err();
            assert!(error.contains(told), "{error}");
        }
    }
}
