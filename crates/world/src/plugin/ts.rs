//! Generate TypeScript (`.d.ts`) Psychoscript overloads for compiled `SimPlugin`s.
use super::{PluginRegistry, ScriptMethodMode};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

fn is_js_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_' || first == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn prop_key(name: &str) -> String {
    if is_js_ident(name) {
        name.to_owned()
    } else {
        serde_json::to_string(name).unwrap_or_else(|_| format!("{name:?}"))
    }
}

fn format_jsdoc(indent: &str, summary: &str) -> String {
    let trimmed = summary.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let safe = trimmed.replace("*/", "* /");
    format!("{indent}/** {safe} */\n")
}

fn json_schema_to_ts(schema: &Value, default_empty: &str) -> String {
    let Some(obj) = schema.as_object() else {
        return default_empty.to_owned();
    };
    if obj.is_empty() {
        return default_empty.to_owned();
    }
    let nullable = obj
        .get("nullable")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let base = if let Some(choices) = obj.get("enum").and_then(Value::as_array) {
        if choices.is_empty() {
            "never".to_owned()
        } else {
            choices
                .iter()
                .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "unknown".into()))
                .collect::<Vec<_>>()
                .join(" | ")
        }
    } else if let Some(variants) = obj
        .get("oneOf")
        .or_else(|| obj.get("anyOf"))
        .and_then(Value::as_array)
    {
        if variants.is_empty() {
            "unknown".to_owned()
        } else {
            variants
                .iter()
                .map(|s| json_schema_to_ts(s, "unknown"))
                .collect::<Vec<_>>()
                .join(" | ")
        }
    } else if let Some(kinds) = obj.get("type").and_then(Value::as_array) {
        let parts: Vec<String> = kinds
            .iter()
            .filter_map(Value::as_str)
            .map(|k| {
                let mut sub = obj.clone();
                sub.insert("type".into(), Value::String(k.into()));
                sub.remove("nullable");
                json_schema_to_ts(&Value::Object(sub), "unknown")
            })
            .collect();
        if parts.is_empty() {
            default_empty.to_owned()
        } else {
            parts.join(" | ")
        }
    } else {
        match obj.get("type").and_then(Value::as_str) {
            Some("string") => "string".to_owned(),
            Some("number" | "integer" | "f32" | "f64" | "i32" | "u32") => "number".to_owned(),
            Some("boolean" | "bool") => "boolean".to_owned(),
            Some("null") => "null".to_owned(),
            Some("vec2") => "[number, number]".to_owned(),
            Some("vec3") => "[number, number, number]".to_owned(),
            Some("vec4" | "quat") => "[number, number, number, number]".to_owned(),
            Some("entity") => "string | null".to_owned(),
            Some("array") => {
                let item_ts = obj
                    .get("items")
                    .map(|s| json_schema_to_ts(s, "unknown"))
                    .unwrap_or_else(|| "unknown".into());
                let fixed = obj
                    .get("minItems")
                    .and_then(Value::as_u64)
                    .zip(obj.get("maxItems").and_then(Value::as_u64))
                    .filter(|(lo, hi)| lo == hi && *lo >= 1 && *lo <= 4)
                    .map(|(n, _)| n as usize);
                if let Some(n) = fixed {
                    format!("[{}]", vec![item_ts; n].join(", "))
                } else {
                    format!("Array<{item_ts}>")
                }
            }
            Some("object") | None => {
                if let Some(props) = obj.get("properties").and_then(Value::as_object) {
                    let required: BTreeSet<&str> = obj
                        .get("required")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    let sorted: BTreeMap<&str, &Value> =
                        props.iter().map(|(k, v)| (k.as_str(), v)).collect();
                    if sorted.is_empty() {
                        "Record<string, unknown>".to_owned()
                    } else {
                        let fields: Vec<String> = sorted
                            .into_iter()
                            .map(|(k, v)| {
                                let opt = if required.contains(k) { "" } else { "?" };
                                format!("{}{opt}: {}", prop_key(k), json_schema_to_ts(v, "unknown"))
                            })
                            .collect();
                        format!("{{ {} }}", fields.join("; "))
                    }
                } else if obj.get("type").and_then(Value::as_str) == Some("object") {
                    "Record<string, unknown>".to_owned()
                } else {
                    default_empty.to_owned()
                }
            }
            Some(_) => default_empty.to_owned(),
        }
    };

    if nullable && !base.contains("null") {
        format!("{base} | null")
    } else {
        base
    }
}

fn has_required_params(schema: &Value) -> bool {
    schema
        .get("required")
        .and_then(Value::as_array)
        .is_some_and(|arr| !arr.is_empty())
}

fn sanitize_type_ident(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut cap = true;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            if cap {
                out.push(ch.to_ascii_uppercase());
                cap = false;
            } else {
                out.push(ch);
            }
        } else {
            cap = true;
        }
    }
    if out.is_empty() || out.as_bytes()[0].is_ascii_digit() {
        out.insert(0, '_');
    }
    out
}

/// Generate TypeScript `.d.ts` overloads for all compiled `SimPlugin`s in `registry`
/// that declare script methods or components, suitable for inclusion in `sdk.types`.
pub fn typescript_declarations(registry: &PluginRegistry) -> String {
    let entries: Vec<(&str, super::PluginScriptSchema)> = registry
        .iter()
        .filter_map(|plugin| {
            let schema = plugin.script_schema();
            if schema.methods.is_empty() && schema.components.is_empty() {
                None
            } else {
                Some((plugin.id(), schema))
            }
        })
        .collect();

    if entries.is_empty() {
        return String::new();
    }

    let mut out = String::from(
        "// Generated compiled SimPlugin Psychoscript declarations.\n",
    );

    // Component data schema type aliases (if any plugin declares components).
    for (id, schema) in &entries {
        let prefix = sanitize_type_ident(id);
        for comp in &schema.components {
            out.push_str(&format_jsdoc("", comp.summary));
            let ts_type = json_schema_to_ts(&comp.schema, "Record<string, unknown>");
            let comp_name = sanitize_type_ident(comp.name);
            out.push_str(&format!("type {prefix}{comp_name}Data = {ts_type};\n"));
        }
    }

    out.push_str("interface GameplayCalls {\n");
    for (id, schema) in &entries {
        let id_lit = serde_json::to_string(id).unwrap_or_else(|_| format!("{id:?}"));
        out.push_str(&format!("  plugin(id: {id_lit}): {{\n"));

        let mut direct_reserved = BTreeSet::from(["query", "command", "request", "methods"]);
        let mut query_overloads = String::new();
        let mut cmd_overloads = String::new();
        let mut methods_body = String::new();

        for method in &schema.methods {
            let mode = method.mode.unwrap_or(ScriptMethodMode::Query);
            let params_ts = json_schema_to_ts(&method.params_schema, "Record<string, unknown>");
            let result_ts = json_schema_to_ts(&method.result_schema, "unknown");
            let opt = if has_required_params(&method.params_schema) {
                ""
            } else {
                "?"
            };
            let name_lit =
                serde_json::to_string(method.name).unwrap_or_else(|_| format!("{:?}", method.name));
            let key = prop_key(method.name);

            match mode {
                ScriptMethodMode::Query => {
                    let sig = format!("{key}(args{opt}: {params_ts}): {result_ts};");
                    if direct_reserved.insert(method.name) {
                        out.push_str(&format_jsdoc("    ", method.summary));
                        out.push_str(&format!("    {sig}\n"));
                    }
                    methods_body.push_str(&format_jsdoc("      ", method.summary));
                    methods_body.push_str(&format!("      {sig}\n"));
                    query_overloads.push_str(&format!(
                        "    query(method: {name_lit}, args{opt}: {params_ts}): {result_ts};\n"
                    ));
                }
                ScriptMethodMode::Command => {
                    let sig =
                        format!("{key}(key: string, args{opt}: {params_ts}): void; // results[key]: {result_ts}");
                    if direct_reserved.insert(method.name) {
                        out.push_str(&format_jsdoc("    ", method.summary));
                        out.push_str(&format!("    {sig}\n"));
                    }
                    methods_body.push_str(&format_jsdoc("      ", method.summary));
                    methods_body.push_str(&format!("      {sig}\n"));
                    cmd_overloads.push_str(&format!(
                        "    command(key: string, method: {name_lit}, args{opt}: {params_ts}): void; // results[key]: {result_ts}\n"
                    ));
                    cmd_overloads.push_str(&format!(
                        "    request(key: string, method: {name_lit}, args{opt}: {params_ts}): void; // results[key]: {result_ts}\n"
                    ));
                }
            }
        }

        out.push_str(&query_overloads);
        out.push_str(&cmd_overloads);
        out.push_str(&format!("    methods: {{\n{methods_body}    }};\n"));
        out.push_str("  };\n");
    }
    out.push_str("}\n");
    out
}
