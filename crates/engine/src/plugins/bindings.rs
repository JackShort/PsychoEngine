//! SDK delivery stays on the authoring side. The declarations describe the
//! selected revision without ever evaluating third-party module code.
use super::*;
use simulation::{Field, Kind, Mode};
use std::collections::BTreeMap;

fn scalar(field: &Field) -> String {
    let name = match field.kind {
        Kind::U32 | Kind::I32 | Kind::F32 => "number",
        Kind::Bool => "boolean",
        Kind::Entity => "string|null",
        Kind::Vec2 => "[number,number]",
        Kind::Vec3 => "Vec3",
        Kind::Vec4 | Kind::Quat => "Quat",
    };
    if let Some(n) = field.count {
        if n <= 8 {
            format!("[{}]", vec![name; usize::from(n)].join(","))
        } else {
            format!("Array<{name}> /* {n} entries */")
        }
    } else {
        name.into()
    }
}
fn fields(schema: &BTreeMap<String, Field>, partial: bool) -> String {
    let mark = if partial { "?" } else { "" };
    let keys = schema
        .iter()
        .map(|(k, f)| format!("{k:?}{mark}:{}", scalar(f)))
        .collect::<Vec<_>>();
    if keys.is_empty() {
        "Record<string,never>".into()
    } else {
        format!("{{{}}}", keys.join(", "))
    }
}

fn declarations(p: &Project, id: Option<&str>) -> String {
    let mut out = String::from(
        "// Requires the gameplay declarations from sdk.types. Generated from installed simulation-v2 schemas.\ninterface GameplayCalls {\n",
    );
    for (name, plugin) in p.game.play.as_ref().into_iter().flat_map(|v| &v.plugins) {
        if id.is_some_and(|s| s != name) {
            continue;
        }
        let Some(spec) = &plugin.manifest.simulation else {
            continue;
        };
        if spec.components.is_empty() && spec.methods.is_empty() {
            continue;
        }
        out.push_str(&format!("  extension(id:{name:?}): {{\n"));
        for (k, c) in &spec.components {
            let value = fields(&c.fields, false);
            let patch = fields(&c.fields, true);
            out.push_str(&format!("    read(target:Target, component:{k:?}):{value}|null\n    members(component:{k:?}):string[]\n    write(target:Target, component:{k:?}, patch:{patch}):void\n"));
        }
        let mut members = String::new();
        for (k, m) in &spec.methods {
            let args = fields(&m.params, true);
            let result = fields(&m.results, false);
            out.push_str(&format!(
                "    request(key:string, method:{k:?}, args?:{args}):void\n"
            ));
            if m.mode == Mode::Query {
                out.push_str(&format!("    query(method:{k:?}, args?:{args}):{result}\n"));
                members.push_str(&format!("      {k:?}(args?:{args}):{result}\n"));
            } else {
                members.push_str(&format!(
                    "      {k:?}(key:string, args?:{args}):void // results[key] is {result}\n"
                ));
            }
        }
        out.push_str(&format!("    methods:{{\n{members}    }}\n  }}\n"));
    }
    out.push_str("}\n");
    out
}

pub(super) fn files(p: &Project, args: &Value) -> Result<Value> {
    Ok(match args.text("sdk")? {
        "rust" => json!({
            "mod.rs":include_str!("../../../../sdk/simulation/mod.rs"),
            "types.rs":include_str!("../../../../sdk/simulation/types.rs")
        }),
        "c" => json!({"psy_v2.h":include_str!("../../../../sdk/simulation/psy_v2.h")}),
        "typescript" => json!({"extensions.d.ts":declarations(p,args.opt("id"))}),
        _ => bail!("plugin.inspect sdk expects rust, c or typescript"),
    })
}
