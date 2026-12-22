//! Operator-approved native authoring extensions. Opening a project,
//! validation, inspection and packaging never launch a native guest.
use crate::{
    error::{Args, fault, id},
    store::{self, Db, Session},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use world::Project;

// Only Unix has a guest launcher.
#[cfg_attr(not(unix), allow(dead_code))]
mod authority;
mod delivery;
pub(crate) mod guide;
#[cfg_attr(not(unix), allow(dead_code))]
mod process;
mod record;
use record::*;
#[cfg(test)]
mod tests;

fn pin(name: &str, raw: &Value) -> Result<Pin> {
    let pin: Pin = serde_json::from_value(raw.clone())
        .with_context(|| format!("game.nativeExtensions.{name}"))?;
    pin.check(name)
        .with_context(|| format!("game.nativeExtensions.{name}"))?;
    Ok(pin)
}

pub(crate) fn validate(p: &Project) -> Result<()> {
    let raw = &p.game.native_extensions;
    if raw.is_empty() {
        return Ok(());
    }
    ensure!(
        raw.len() <= 16 && serde_json::to_vec(raw)?.len() <= 2 * 1024 * 1024,
        "native metadata exceeds 16 pins or 2 MiB"
    );
    let mut targets = Set::new();
    for (name, v) in raw {
        if let Web::Bake { outputs, .. } = pin(name, v)?.web {
            for (_, target) in outputs {
                ensure!(
                    targets.insert(target),
                    "multiple native extensions own one bake target"
                );
            }
        }
    }
    Ok(())
}

pub(crate) fn web(p: &Project) -> Result<()> {
    validate(p)?;
    for (name, v) in &p.game.native_extensions {
        let pin = pin(name, v)?;
        if let Err(err) = delivery::ready(p, &pin, true) {
            let path = delivery::path(name, &pin);
            return fault(
                "native_target",
                &format!("webgpu cannot resolve {path}. {err:#}"),
                json!({"target":"webgpu","dependencyPath":path,"id":name,"pin":pin.hash(name)?}),
            );
        }
    }
    Ok(())
}

fn get(p: &Project, name: &str, expected: &str) -> Result<Pin> {
    let Some(v) = p.game.native_extensions.get(name) else {
        return fault(
            "native_disabled",
            "Native extension is absent from this revision",
            json!({"id":name}),
        );
    };
    let current = pin(name, v)?;
    let actual = current.hash(name)?;
    if expected != actual {
        return fault(
            "native_stale",
            "Native pin changed. Inspect the active revision",
            json!({"id":name,"pin":actual}),
        );
    }
    Ok(current)
}

fn describe(p: &Project, name: &str, pin: &Pin, full: bool) -> Result<Value> {
    let blocked = delivery::ready(p, pin, false)
        .err()
        .map(|e| format!("{e:#}"));
    let mut result = json!({"id":name,"version":pin.manifest.version,"pin":pin.hash(name)?,
        "manifestSha256":pin.manifest.identity(name)?,"binarySha256":pin.manifest.binary_sha256,
        "grants":pin.grants,"web":pin.web,"dependencyPath":delivery::path(name,pin),
        "proofSha256":pin.proof.as_ref().map(hash).transpose()?,"webReady":blocked.is_none(),"blocked":blocked});
    if full {
        result["manifest"] = json!(pin.manifest);
        result["interface"] = pin.manifest.interface()?;
        result["proof"] = json!(pin.proof);
    }
    Ok(result)
}

fn inspect(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let rev = a.opt("revision").unwrap_or(&s.head);
    let p = store::read(&db.sql, rev)?;
    let name = a.opt("id").map(id).transpose()?;
    let mut rows = vec![];
    let mut result = json!({"revision":rev,"host":guide::host()});
    if let Some(sdk) = a.opt("sdk") {
        ensure!(sdk == "c", "available native SDK is c");
        let files = guide::files();
        result["host"]["sdkSha256"] = json!(hash(&files)?);
        result["host"]["files"] = files;
    }
    if let Some(value) = a.get("manifest") {
        let name = name.context("supply id with a candidate manifest")?;
        let m: Manifest = serde_json::from_value(value.clone())?;
        m.check(name)?;
        result["candidate"] = json!({"id":name,"manifest":m,"manifestSha256":m.identity(name)?,
            "interface":m.interface()?,"requested":m.requested()});
    }
    for (k, v) in &p.game.native_extensions {
        if name.is_some_and(|x| x != k) {
            continue;
        }
        rows.push(describe(&p, k, &pin(k, v)?, name.is_some())?);
    }
    result["extensions"] = json!(rows);
    Ok(result)
}

fn install(db: &Db, s: &Session, p: &mut Project, name: &str, a: &Value) -> Result<Value> {
    let next = Pin {
        manifest: serde_json::from_value(a["manifest"].clone())?,
        grants: serde_json::from_value(a["grants"].clone())?,
        web: a
            .get("web")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default(),
        proof: None,
    };
    next.check(name)?;
    let prior = if p.game.native_extensions.contains_key(name) {
        Some(get(
            p,
            name,
            a.opt("expected")
                .context("replacing a native pin requires expected")?,
        )?)
    } else {
        ensure!(a.get("expected").is_none(), "no previous native pin");
        None
    };
    // Preflight the operator approval without executing code, including on
    // preview. Repeat immediately before every explicit process invocation.
    authority::approve(db, s, name, &next)?;
    if let Some(old) = prior {
        if old.hash(name)? == next.hash(name)? {
            return describe(p, name, &old, false);
        }
        ensure!(
            old.manifest.version != next.manifest.version
                || old.manifest.identity(name)? == next.manifest.identity(name)?,
            "version collision. Change the native version before replacing a manifest"
        );
    }
    let details = describe(p, name, &next, false)?;
    p.game
        .native_extensions
        .insert(name.to_owned(), json!(next));
    Ok(details)
}

fn run(db: &Db, s: &Session, name: &str, a: &Value) -> Result<Value> {
    let rev = a.text("revision")?;
    let p = store::read(&db.sql, rev)?;
    let pin = get(&p, name, a.text("expected")?)?;
    let method = a.text("method")?;
    let c = Case {
        method: method.into(),
        args: a["args"].clone(),
    };
    let plan = process::Plan::new(name, &pin, &[c], false)?;
    let image = authority::approve(db, s, name, &pin)?;
    store::once(&db.sql, &s.actor, "native.run", a, |sql| {
        store::check_active(sql, s)?;
        ensure!(
            store::head(sql, &s.branch)? == rev,
            "native.run requires the active branch head"
        );
        let (results, counters) = plan.run(db, image)?;
        let summary = json!({"id":name,"method":method,"revision":rev,"pin":pin.hash(name)?,"report":counters});
        store::event(sql, "native.executed", &s.actor, &summary)?;
        let mut reply = summary;
        reply["result"] = results[0].clone();
        Ok(reply)
    })
}

pub(crate) fn dispatch(db: &Db, s: &Session, op: &str, a: &Value) -> Result<Value> {
    if op == "native.inspect" {
        return inspect(db, s, a);
    }
    let name = id(a.text("id")?)?;
    if op != "native.remove" {
        s.require("native")?;
        s.require("execute")?;
    }
    if op == "native.run" {
        return run(db, s, name, a);
    }
    db.edit(s, op, a, |p| {
        if op == "native.install" {
            return install(db, s, p, name, a);
        }
        let current = get(p, name, a.text("expected")?)?;
        match op {
            "native.remove" => {
                p.game.native_extensions.remove(name);
                Ok(json!({"id":name,"removed":true,"pin":current.hash(name)?}))
            }
            "native.bake" | "native.verify" => delivery::produce(db, s, p, name, &current, op, a),
            _ => bail!("unknown native operation"),
        }
    })
}
