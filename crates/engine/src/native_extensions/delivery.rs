//! Native code is strictly an authoring dependency. A successful web
//! preflight must resolve every pin to typed baked values or a current,
//! signature-compatible portable implementation with saved test vectors.
use super::*;
use world::plugins::{Plugin, simulation};

impl Binding {
    pub(super) fn present(&self, p: &Project) -> Result<Value> {
        match self {
            Self::Transform { entity, property } => {
                let t = &p
                    .by_id(entity)
                    .with_context(|| format!("missing bake entity {entity}"))?
                    .components
                    .transform;
                Ok(match property {
                    Property::Translation => json!(t.translation),
                    Property::Rotation => json!(t.rotation),
                    Property::Scale => json!(t.scale),
                })
            }
            Self::State { key } => {
                let play = p
                    .game
                    .play
                    .as_ref()
                    .context("state bake needs a scripted game")?;
                ensure!(
                    play.state.is_null() || play.state.is_object(),
                    "expected a state object"
                );
                Ok(play.state[key].clone())
            }
        }
    }
    pub(super) fn apply(&self, p: &mut Project, value: &Value) -> Result<()> {
        match self {
            Self::Transform { entity, property } => {
                let t = &mut p
                    .scene
                    .entities
                    .iter_mut()
                    .find(|v| &v.id == entity)
                    .with_context(|| format!("missing bake entity {entity}"))?
                    .components
                    .transform;
                match property {
                    Property::Translation => t.translation = serde_json::from_value(value.clone())?,
                    Property::Rotation => t.rotation = serde_json::from_value(value.clone())?,
                    Property::Scale => t.scale = serde_json::from_value(value.clone())?,
                }
            }
            Self::State { key } => {
                let play = p
                    .game
                    .play
                    .as_mut()
                    .context("state bake needs a scripted game")?;
                play.state[key] = value.clone();
            }
        }
        Ok(())
    }
}

struct Alternate<'a> {
    id: &'a str,
    plugin: &'a Plugin,
    runtime: String,
}
impl<'a> Alternate<'a> {
    fn resolve(p: &'a Project, pin: &'a Pin) -> Result<Self> {
        let Web::Portable { plugin: id, digest } = &pin.web else {
            bail!("missing portable delivery plan")
        };
        ensure!(
            p.game.play.as_ref().is_some_and(|v| v.sdk.is_some()),
            "enable game.play.sdk version 1 to call the portable gameplay query"
        );
        let plugin = p
            .game
            .play
            .as_ref()
            .and_then(|play| play.plugins.get(id))
            .with_context(|| format!("missing game.play.plugins.{id}"))?;
        ensure!(&plugin.digest == digest, "portable module digest changed");
        let m = &plugin.manifest;
        ensure!(
            m.version == pin.manifest.version
                && m.abi == simulation::ABI
                && m.profile == simulation::PROFILE
                && m.targets.contains("web")
                && m.targets.contains("headless"),
            "need same-version simulation-v2 on web and headless"
        );
        let s = m
            .simulation
            .as_ref()
            .context("no portable method contract")?;
        ensure!(
            m.gpu.is_none()
                && s.systems.is_empty()
                && s.components.is_empty()
                && s.channels.is_empty()
                && s.state_bytes == 0
                && m.imports
                    .iter()
                    .all(|s| matches!(s.as_str(), "psy_v2.param" | "psy_v2.result")),
            "portable substitute must use only pure query methods"
        );
        let names = pin.enabled();
        ensure!(
            s.methods.len() == names.len(),
            "portable query count mismatch"
        );
        for k in names {
            ensure!(
                s.methods.get(k) == pin.manifest.methods.get(k),
                "portable signature mismatch for {k}"
            );
        }
        let runtime = world::fingerprint(&(plugin, p.game.package_lock.get(id)));
        Ok(Self {
            id,
            plugin,
            runtime,
        })
    }

    fn compare(&self, pin: &Pin, proof: &Proof) -> Result<Value> {
        ensure!(
            proof.portable_runtime.as_deref() == Some(&self.runtime),
            "portable module, permissions or package lock changed"
        );
        let calls = proof
            .cases
            .iter()
            .map(|c| json!({"tick":1,"method":c.method,"args":c.args}))
            .collect::<Vec<_>>();
        let run = self
            .plugin
            .test_simulation(self.id, &json!({"ticks":1,"calls":calls}))
            .map_err(anyhow::Error::msg)?;
        let methods = run["methods"]
            .as_array()
            .context("missing portable replies")?;
        ensure!(
            methods.len() == proof.cases.len(),
            "missing portable replies"
        );
        for (index, (case, got)) in proof.cases.iter().zip(methods).enumerate() {
            let record = record(&pin.method(&case.method)?.results)?;
            if got["method"] != case.method
                || pack(&record, &got["result"])? != pack(&record, &proof.results[index])?
            {
                return fault(
                    "native_mismatch",
                    "Portable and native words differ",
                    json!({"case":index,"method":case.method,"plugin":self.id}),
                );
            }
        }
        Ok(
            json!({"plugin":self.id,"digest":self.plugin.digest,"runtime":self.runtime,"fuel":run["fuel"],
            "cases":proof.cases.len(),"sameWords":true}),
        )
    }
}

pub(super) fn path(name: &str, pin: &Pin) -> String {
    let mut path = format!("game.nativeExtensions.{name}");
    if let Web::Portable { plugin, .. } = &pin.web {
        path.push_str(&format!(" -> game.play.plugins.{plugin}"));
    }
    path
}

/// Inspection checks the lock and proof without evaluating either guest.
/// Web delivery additionally checks the portable interpreter on saved calls.
pub(super) fn ready(p: &Project, pin: &Pin, rerun: bool) -> Result<()> {
    match &pin.web {
        Web::NativeOnly => bail!("native-only dependency needs a portable query or baked result"),
        Web::Bake { method, outputs } => {
            let proof = pin.proof.as_ref().context("missing native.bake result")?;
            let layout = record(&pin.method(method)?.results)?;
            let mut actual = json!({});
            for (name, b) in outputs {
                actual[name] = b.present(p)?;
            }
            ensure!(
                pack(&layout, &actual)? == pack(&layout, &proof.results[0])?,
                "baked values changed. Repeat native.bake or remove the pin"
            );
        }
        Web::Portable { .. } => {
            let alternate = Alternate::resolve(p, pin)?;
            let proof = pin.proof.as_ref().context("missing native.verify result")?;
            ensure!(
                proof.portable_runtime.as_deref() == Some(&alternate.runtime),
                "portable fingerprint changed. Repeat native.verify"
            );
            if rerun {
                alternate.compare(pin, proof)?;
            }
        }
    }
    Ok(())
}

/// dryRun checks types, active grants, executable bytes and limits only.
/// A staged result is an explicit execution and can be committed later.
pub(super) fn produce(
    db: &Db,
    s: &Session,
    p: &mut Project,
    name: &str,
    pin: &Pin,
    op: &str,
    a: &Value,
) -> Result<Value> {
    let mut portable = None;
    let cases = match (&pin.web, op) {
        (Web::Bake { method, outputs }, "native.bake") => {
            for b in outputs.values() {
                b.present(p)?;
            }
            vec![Case {
                method: method.clone(),
                args: a["args"].clone(),
            }]
        }
        (Web::Portable { .. }, "native.verify") => {
            portable = Some(Alternate::resolve(p, pin)?);
            serde_json::from_value(a["cases"].clone())?
        }
        _ => bail!("operation incompatible with the installed native delivery plan"),
    };
    pin.cases(&cases)?;
    let plan = process::Plan::new(name, pin, &cases, true)?;
    let image = authority::approve(db, s, name, pin)?;
    if a.flag("dryRun") {
        return Ok(json!({"id":name,"executed":false,"plan":plan.report(),"web":pin.web}));
    }
    let (results, cost) = plan.run(db, image)?;
    let proof = Proof {
        pin: pin.hash(name)?,
        cases,
        results,
        portable_runtime: portable.as_ref().map(|v| v.runtime.clone()),
    };
    let mut report = json!({"id":name,"pin":proof.pin,"executed":true,"report":cost,
        "results":proof.results,"proofSha256":hash(&proof)?});
    if let Some(alternate) = portable {
        report["comparison"] = alternate.compare(pin, &proof)?;
    } else if let Web::Bake { outputs, .. } = &pin.web {
        for (name, b) in outputs {
            b.apply(p, &proof.results[0][name])?;
        }
        report["outputs"] = json!(outputs);
    }
    let mut next = pin.clone();
    next.proof = Some(proof);
    next.check(name)?;
    ready(p, &next, false)?;
    p.game.native_extensions.insert(name.into(), json!(next));
    Ok(report)
}
