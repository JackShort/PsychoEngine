//! Session-local catalog preferences are stored separately from capabilities.
//! Re-enumeration always runs against this process's actual registry.
use crate::{
    error::{self, Args},
    registry::{self, Command},
    store::{self, Db, Session},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap as Map, BTreeSet as Set};
pub const MAIN: &[&str] = &[
    "guide",
    "search",
    "describe",
    "session.open",
    "session.list",
    "session.attach",
    "script.run",
];
pub fn domain(command: &Command) -> &'static str {
    command.name.split('.').next().unwrap()
}
pub fn enabled(cmd: &Command, domains: &Set<String>) -> bool {
    MAIN.contains(&cmd.name) || domains.contains(domain(cmd))
}
fn available(s: &Session) -> Map<&'static str, (usize, usize)> {
    let mut out = Map::new();
    for cmd in registry::COMMANDS {
        let (all, allowed) = out.entry(domain(cmd)).or_insert((0, 0));
        *all += 1;
        if cmd.grant.is_empty() || s.grants.iter().any(|g| g == cmd.grant) {
            *allowed += 1
        }
    }
    out
}
fn load(sql: &Connection, s: &Session) -> Result<(Set<String>, String)> {
    let loaded: Option<(String, String)> = sql
        .query_row(
            "select domains,schema from toolsets where session=?",
            [&s.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((v, digest)) = loaded {
        Ok((serde_json::from_str(&v)?, digest))
    } else {
        Ok((Set::new(), registry::DIGEST.clone()))
    }
}
fn catalog(s: &Session, active: &Set<String>, cached: &str) -> Value {
    let mut domains = vec![];
    let known = available(s);
    for (name, (all, allowed)) in &known {
        domains.push(
            json!({"domain":name,"count":all,"permitted":allowed,"loaded":active.contains(*name)}),
        )
    }
    let removed = active
        .iter()
        .filter(|name| !known.contains_key(name.as_str()))
        .collect::<Vec<_>>();
    json!({"session":s.id,"domains":domains,"loaded":active,"missing":removed,"grants":s.grants,
        "schema":&*registry::DIGEST,"cachedSchema":cached,"stale":cached!=*registry::DIGEST,
        "digest":world::fingerprint(&(&*registry::DIGEST,&active)),"compact":MAIN,"generic":"call"})
}
pub fn dispatch(db: &Db, s: &Session, op: &str, a: &Value) -> Result<Value> {
    db.sql.execute_batch("create table if not exists toolsets(session text primary key references sessions(id),domains text not null,schema text not null,updated integer not null)")?;
    match op {
        "toolset.list" | "toolset.schemas" => {
            let (active, cached) = load(&db.sql, s)?;
            let mut result = catalog(s, &active, &cached);
            if op == "toolset.schemas" {
                let list = registry::COMMANDS
                    .iter()
                    .filter(|c| enabled(c, &active))
                    .map(|c| {
                        let mut d = c.describe();
                        d["mcp"] = json!(c.name.replace('.', "_"));
                        d["permitted"] =
                            json!(c.grant.is_empty() || s.grants.iter().any(|g| g == c.grant));
                        d
                    })
                    .collect();
                let mut page = error::page(list, result.text("digest")?, a)?;
                if a["signatures"] != false {
                    page["declarations"] = json!(registry::selected_types(|c| enabled(c, &active)))
                }
                result
                    .as_object_mut()
                    .unwrap()
                    .extend(page.as_object().unwrap().clone());
            }
            Ok(result)
        }
        _ => store::once(&db.sql, &s.actor, op, a, |sql| {
            store::check_active(sql, s)?;
            let (mut active, cached) = load(sql, s)?;
            let known = available(s);
            let before = active.clone();
            if op == "toolset.refresh" {
                active.retain(|domain| known.contains_key(domain.as_str()));
            } else {
                let names: Vec<String> = serde_json::from_value(a["domains"].clone())?;
                ensure!(
                    !names.is_empty() && names.len() <= 128,
                    "supply 1 to 128 registry domains"
                );
                for name in names {
                    if op == "toolset.unload" {
                        active.remove(&name);
                        continue;
                    }
                    if !known.contains_key(name.as_str()) {
                        return error::fault(
                            "unknown_domain",
                            "Inspect toolset.list for available domains",
                            json!({"domain":name}),
                        );
                    }
                    active.insert(name);
                }
            }
            sql.execute("insert into toolsets values(?,?,?,?) on conflict(session) do update set domains=excluded.domains,schema=excluded.schema,updated=excluded.updated",
              params![s.id,serde_json::to_string(&active)?,&*registry::DIGEST,store::now()])?;
            let mut result = catalog(s, &active, &registry::DIGEST);
            result["added"] = json!(active.difference(&before).collect::<Vec<_>>());
            result["removed"] = json!(before.difference(&active).collect::<Vec<_>>());
            result["previousSchema"] = json!(cached);
            store::event(
                sql,
                "toolset.changed",
                &s.actor,
                &json!({"session":s.id,"loaded":active,"schema":&*registry::DIGEST}),
            )?;
            Ok(result)
        }),
    }
}
