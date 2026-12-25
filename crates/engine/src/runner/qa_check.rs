//! Static preflight audit (`qa.check`) of a project revision without a browser.
//!
//! Validates:
//! - Broken entity, asset, animation clip, audio cue, script, and behavior references.
//! - Disconnected navigation regions and unreachable spawns when navigation is configured.
//! - Unmapped or invalid control actions.
//! - Dead, unfocusable, zero-area, or occluded portable UI interactive nodes.
//! - Interface text lost to full glyph pages at common pixel densities.
use super::*;
use interface::{Surface, Viewport};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use world::{
    Project,
    geometry::AuthoredSpace,
    navigation::walk::Mesh,
    visual::{Motion, graph::Compiled},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct QaIssue {
    pub severity: &'static str,
    pub kind: &'static str,
    pub target: String,
    pub message: String,
    pub hint: String,
}

impl QaIssue {
    fn rank(&self) -> u8 {
        match self.severity {
            "error" => 0,
            "warning" => 1,
            _ => 2,
        }
    }
    fn to_json(&self) -> Value {
        json!({
            "severity": self.severity,
            "kind": self.kind,
            "target": self.target,
            "message": self.message,
            "hint": self.hint,
        })
    }
}

struct Audit {
    issues: Vec<QaIssue>,
}

impl Audit {
    fn new() -> Self {
        Self { issues: Vec::new() }
    }
    fn push(
        &mut self,
        severity: &'static str,
        kind: &'static str,
        target: impl Into<String>,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) {
        self.issues.push(QaIssue {
            severity,
            kind,
            target: target.into(),
            message: message.into(),
            hint: hint.into(),
        });
    }
    fn finish(mut self, include_warnings: bool) -> (Vec<QaIssue>, &'static str, Value) {
        if !include_warnings {
            self.issues.retain(|i| i.severity == "error");
        }
        self.issues.sort_by(|a, b| {
            a.rank()
                .cmp(&b.rank())
                .then_with(|| a.kind.cmp(b.kind))
                .then_with(|| a.target.cmp(&b.target))
                .then_with(|| a.message.cmp(&b.message))
        });
        self.issues.dedup_by(|a, b| {
            a.severity == b.severity
                && a.kind == b.kind
                && a.target == b.target
                && a.message == b.message
        });
        let mut errors = 0usize;
        let mut warnings = 0usize;
        let mut info = 0usize;
        let mut by_kind = BTreeMap::<&'static str, usize>::new();
        for issue in &self.issues {
            match issue.severity {
                "error" => errors += 1,
                "warning" => warnings += 1,
                _ => info += 1,
            }
            *by_kind.entry(issue.kind).or_default() += 1;
        }
        let verdict = if errors > 0 {
            "fail"
        } else if warnings > 0 {
            "warn"
        } else {
            "pass"
        };
        let summary = json!({
            "errors": errors,
            "warnings": warnings,
            "info": info,
            "total": self.issues.len(),
            "byKind": by_kind,
        });
        (self.issues, verdict, summary)
    }
}

/// Built-in web player sound presets that do not require an authored graph or WAV file.
pub(super) const BUILTIN_AUDIO_PRESETS: &[&str] = &[
    "beep", "ping", "chime", "click", "step", "thud", "pop", "whoosh", "bell", "confirm",
    "choose", "cancel", "error", "hit", "pickup", "win", "lose", "horn", "march", "clash",
];

fn map_project_issue_kind(rule: &str) -> (&'static str, &'static str) {
    match rule {
        "asset.missing" | "asset.reference" | "sky.reference" | "terrain.surface" => (
            "broken_asset_reference",
            "Import the missing asset or update the component reference to an existing asset ID.",
        ),
        "script.missing" => (
            "broken_script_reference",
            "Install the referenced script with script.set or update game.rules / sdk.behaviors.",
        ),
        "parent.missing" | "light.trigger" | "light.emissive" | "prefab.binding"
        | "water.owner" => (
            "broken_entity_reference",
            "Create the referenced entity or point this field to an existing entity ID.",
        ),
        "sdk.invalid" | "sdk.required" => (
            "broken_behavior_reference",
            "Verify game.play.sdk behaviors, scripts, component schemas, and actor bindings.",
        ),
        "sequence.invalid" => (
            "broken_sequence_reference",
            "Repair the sequence in game.play.sequences. docs/cutscenes.md lists what a running game can show.",
        ),
        "visual.invalid" => (
            "broken_asset_reference",
            "Verify Visual asset, clip, and material references against imported assets.",
        ),
        "kit.missing" | "plugin.invalid" | "plugin.missing" | "package.lock" => (
            "broken_plugin_reference",
            "Install the required kit or plugin package, or remove the stale reference.",
        ),
        _ => (
            "schema_validation",
            "Inspect the target with project.validate or schema.describe and repair the invalid value.",
        ),
    }
}

/// The script that returns `progress:{sections:...}` in a game where none reads `.progress`.
pub(super) fn stores_progress_unread(p: &Project) -> Option<String> {
    let mut writer = None;
    for (name, source) in &p.scripts {
        let bare: String = strip_comments_and_strings(source).split_whitespace().collect();
        if bare.contains(".progress") || bare.contains("progress}=") {
            return None;
        }
        if bare.contains("progress:{sections") {
            writer.get_or_insert_with(|| name.clone());
        }
    }
    writer
}

/// Lightweight deterministic extraction of identifier property reads such as `f.input.jump`
/// or `f.pressed.dash` from Psychoscript source. Ignores comments and string literals.
pub(super) fn scan_script_inputs(source: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let stripped = strip_comments_and_strings(source);
    for prefix in [".input.", ".pressed.", ".released."] {
        let mut rest = stripped.as_str();
        while let Some(pos) = rest.find(prefix) {
            let tail = &rest[pos + prefix.len()..];
            let ident: String = tail
                .chars()
                .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
                .collect();
            let ident_len = ident.len();
            if !ident.is_empty()
                && !matches!(
                    ident.as_str(),
                    "uiEvents" | "params" | "triggers" | "length" | "keys"
                )
            {
                found.insert(ident);
            }
            rest = &tail[ident_len..];
        }
    }
    found
}

/// Compile and load every script the way the runtime does, and return what is wrong with each
/// broken one. The game, a behavior and a library are all function bodies that run with only
/// `useLibrary` in scope. Only the game must return `step`. An unused script has to
/// load too, as nothing says which role it is meant for.
fn script_errors(p: &Project) -> BTreeMap<String, String> {
    use world::{OrderPolicy, Program};
    let mut errors = BTreeMap::new();
    let mut bodies = Program::default();
    for (id, src) in &p.scripts {
        // The script starts on the same line as a game script would, so its error positions agree.
        let mut body = Program::default();
        body.push_str("() => {");
        body.push_script(&world::sdk::script_file(id), src);
        body.push_str("\n}");
        let mut alone = Program::default();
        alone.push_str("const load = ");
        alone.append(body.clone());
        alone.push_str("\nreturn {step() { return load() }}");
        match world::cook_rules(&alone) {
            Ok(_) => {
                bodies.push_str(&format!("{}: ", json!(id)));
                bodies.append(body);
                bodies.push_str(",\n");
            }
            Err(err) => {
                errors.insert(id.clone(), format!("failed to compile: {err}"));
            }
        }
    }
    // A library that is missing or does not compile has its own error, and hides the rest.
    let Ok(mut program) = world::sdk::library_factories(p) else {
        return errors;
    };
    program.push_str("\nconst scripts = {\n");
    program.append(bodies);
    program.push_str(
        "}
return {step(input) {
    const value = scripts[input.id]()
    if (value === undefined || value === null) throw new Error(\"The script returns nothing\")
    if (input.game && typeof value.step !== \"function\")
        throw new Error(\"Provide step\")
    return {}
}}",
    );
    let Ok(code) = world::cook_rules(&program) else {
        return errors;
    };
    let mut vm = None;
    for id in p.scripts.keys() {
        if errors.contains_key(id) {
            continue;
        }
        // An error ends the VM, so the next script starts a new one.
        let loaded = vm.take().map_or_else(|| world::Rules::new(&code), Ok).and_then(|mut rules| {
            rules.bounded(&json!({"id": id, "game": *id == p.game.rules}), LOAD_STEPS)?;
            Ok(rules)
        });
        match loaded {
            Ok(rules) => vm = Some(rules),
            Err(err) => {
                errors.insert(id.clone(), format!("failed to load: {err}"));
            }
        }
    }
    errors
}

/// Steps one script may take to load, as when a project is compiled.
const LOAD_STEPS: u32 = 100_000_000;

/// A cue name in a script. A name built at run time keeps the literal text at
/// its start and end, and `end` is `None` for a complete name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CueName {
    start: String,
    end: Option<String>,
}

impl CueName {
    /// Whether the script can mean `name`.
    pub(super) fn matches(&self, name: &str) -> bool {
        match &self.end {
            None => name == self.start,
            Some(end) => name.strip_prefix(&self.start).is_some_and(|rest| rest.ends_with(end)),
        }
    }
}

impl std::fmt::Display for CueName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.end {
            None => f.write_str(&self.start),
            Some(end) => write!(f, "{}*{end}", self.start),
        }
    }
}

/// Lightweight deterministic extraction of cue names from Psychoscript `sound("foo")` and
/// `cue: "foo"` expressions. Names without any literal text at either end are left out.
pub(super) fn scan_script_cues(source: &str) -> BTreeSet<CueName> {
    let mut cues = BTreeSet::new();
    let clean = strip_comments(source);
    let bytes = clean.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    while i < n {
        let starts = i == 0 || !is_ident_char(bytes[i - 1]);
        // Match `.sound(` or `sound(`, then `cue:`.
        let value = if starts && bytes[i..].starts_with(b"sound(") {
            Some(i + 6)
        } else if starts && bytes[i..].starts_with(b"cue") {
            let j = skip_space(bytes, i + 3);
            (bytes.get(j) == Some(&b':')).then_some(j + 1)
        } else {
            None
        };
        if let Some(at) = value
            && let Some(cue) = read_cue(&clean, at)
        {
            let valid = match &cue.end {
                None => world::valid_id(&cue.start),
                Some(end) => world::valid_id(&format!("a{}{end}", cue.start)),
            };
            if valid {
                cues.insert(cue);
            }
            // The text of a plain literal is not code.
            let at = skip_space(bytes, at);
            i = match bytes[at] {
                b'"' | b'\'' => read_literal(&clean, at).map_or(at, |(_, next)| next),
                _ => at,
            };
            continue;
        }
        i += 1;
    }
    cues
}

fn skip_space(bytes: &[u8], from: usize) -> usize {
    from + bytes[from.min(bytes.len())..].iter().take_while(|b| b.is_ascii_whitespace()).count()
}

/// Read the expression at `i` as a name: literals, joined with `+` or in a template. A value
/// that only exists at run time stands for any text, so a name is never narrower than what the
/// script can produce. `None` when nothing is known about it.
fn read_cue(s: &str, i: usize) -> Option<CueName> {
    let bytes = s.as_bytes();
    let mut parts: Vec<Option<&str>> = vec![];
    let mut at = i;
    loop {
        at = skip_space(bytes, at);
        let literal = matches!(bytes.get(at), Some(b'"' | b'\'' | b'`'));
        let mut end = at;
        if literal {
            let (text, next) = read_literal(s, at)?;
            end = skip_space(bytes, next);
            let rest = &s[end..];
            // The first of several alternatives, or a type annotation.
            let whole = ["||", "??", "as ", "satisfies "].iter().any(|v| rest.starts_with(v));
            if ends_value(bytes.get(end)) || rest.starts_with('+') || whole && parts.is_empty() {
                parts.extend(text);
            } else {
                end = at;
            }
            if whole {
                break;
            }
        }
        if end == at {
            end = skip_operand(s, at)?;
            parts.push(None);
        }
        if bytes.get(end) != Some(&b'+') {
            break;
        }
        at = end + 1;
    }
    if parts.iter().all(Option::is_some) {
        return Some(CueName { start: parts.into_iter().flatten().collect(), end: None });
    }
    let start = parts.iter().map_while(|p| *p).collect::<String>();
    let mut end = parts.iter().rev().map_while(|p| *p).collect::<Vec<_>>();
    end.reverse();
    let end = end.concat();
    (!start.is_empty() || !end.is_empty()).then_some(CueName { start, end: Some(end) })
}

fn ends_value(b: Option<&u8>) -> bool {
    matches!(b, None | Some(b',' | b';' | b')' | b']' | b'}'))
}

/// The position after one operand of `+`. `None` when the whole expression is not a sum, such
/// as `a ? b : c`.
fn skip_operand(s: &str, mut i: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0;
    while i < bytes.len() {
        if depth == 0 && ends_value(bytes.get(i)) {
            break;
        }
        match bytes[i] {
            b'"' | b'\'' | b'`' => {
                i = read_literal(s, i)?.1;
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'+' if bytes.get(i + 1) == Some(&b'+') => i += 1,
            b'+' if depth == 0 => break,
            b'?' if bytes.get(i + 1) == Some(&b'.') => i += 1,
            b'?' | b':' | b'=' | b'<' | b'>' | b'|' | b'&' | b'^' if depth == 0 => return None,
            _ => {}
        }
        i += 1;
    }
    Some(i)
}

/// The text of the string or template at `i`, with `None` for each `${...}`, and the position
/// after it.
fn read_literal(s: &str, i: usize) -> Option<(Vec<Option<&str>>, usize)> {
    let bytes = s.as_bytes();
    let quote = bytes[i];
    let mut parts = vec![];
    let mut i = i + 1;
    let mut start = i;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
        } else if bytes[i] == quote {
            parts.push(Some(&s[start..i]));
            return Some((parts, i + 1));
        } else if quote == b'`' && bytes[i..].starts_with(b"${") {
            parts.extend([Some(&s[start..i]), None]);
            let mut depth = 1;
            i += 2;
            while depth > 0 {
                match *bytes.get(i)? {
                    b'"' | b'\'' | b'`' => {
                        i = read_literal(s, i)?.1;
                        continue;
                    }
                    b'{' => depth += 1,
                    b'}' => depth -= 1,
                    _ => {}
                }
                i += 1;
            }
            start = i;
        } else {
            i += 1;
        }
    }
    None
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

/// Script text without its comments. Every cut is at an ASCII byte, so longer
/// characters stay whole.
fn strip_comments(source: &str) -> String {
    let bytes = source.as_bytes();
    let n = bytes.len();
    let mut out = Vec::with_capacity(n);
    let mut i = 0;
    let mut in_str: Option<u8> = None;
    while i < n {
        if let Some(q) = in_str {
            out.push(bytes[i]);
            if bytes[i] == b'\\' && i + 1 < n {
                out.push(bytes[i + 1]);
                i += 2;
                continue;
            }
            if bytes[i] == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' || bytes[i] == b'`' {
            in_str = Some(bytes[i]);
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        if i + 1 < n && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < n && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < n && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(n);
            out.push(b' ');
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn strip_comments_and_strings(source: &str) -> String {
    let clean = strip_comments(source);
    let bytes = clean.as_bytes();
    let n = bytes.len();
    let mut out = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        if bytes[i] == b'"' || bytes[i] == b'\'' || bytes[i] == b'`' {
            let q = bytes[i];
            i += 1;
            while i < n {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push(b' ');
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Collect every declared audio cue, graph, and soundEvent ID for a project.
pub(super) fn declared_audio_cues(p: &Project) -> BTreeSet<String> {
    let effective = crate::audio::effective(p);
    let mut declared = BTreeSet::new();
    for section in ["graphs", "cues", "soundEvents"] {
        if let Some(map) = effective.get(section).and_then(Value::as_object) {
            for k in map.keys() {
                declared.insert(k.clone());
            }
        }
    }
    declared
}

fn audit_references(db: &Db, p: &Project, audit: &mut Audit) -> Value {
    let before = audit.issues.len();
    let mut checked = 0usize;

    // 1. Built-in project validation issues.
    let core_issues = p.issues();
    for issue in &core_issues {
        let (kind, hint) = map_project_issue_kind(&issue.rule);
        audit.push("error", kind, &issue.path, &issue.message, hint);
    }
    let mut plugin_issues = Vec::new();
    crate::plugin::global_author_registry().validate_project(p, &mut plugin_issues);
    for issue in &plugin_issues {
        let rule = issue["rule"].as_str().unwrap_or("plugin.invalid");
        let path = issue["path"].as_str().unwrap_or("game.pluginConfigs");
        let message = issue["message"]
            .as_str()
            .unwrap_or("plugin validation failed");
        let (kind, hint) = map_project_issue_kind(rule);
        audit.push("error", kind, path, message, hint);
    }

    // 2. Script compilation & behavior/library cross-checks.
    checked += p.scripts.len();
    if let Some(script) = stores_progress_unread(p) {
        audit.push(
            "warning",
            "progress_never_read",
            format!("scripts/{script}"),
            "The game returns progress to store but never reads f.progress, so each new run writes over what the player kept",
            "When f.progress is there, join it with the state and return the result as progress. See docs/progress.md.",
        );
    }
    if !p.scripts.contains_key(&p.game.rules) {
        audit.push(
            "error",
            "broken_script_reference",
            format!("game.rules/{}", p.game.rules),
            format!("Entry gameplay script '{}' does not exist in project scripts", p.game.rules),
            "Install the script with script.set or update game.rules to an existing script ID.",
        );
    } else if core_issues.is_empty() {
        if let Err(err) = project::compile(p) {
            audit.push(
                "error",
                "script_compile_error",
                format!("script/{}", p.game.rules),
                format!("Project gameplay program failed to compile: {err:#}"),
                "Fix the Psychoscript syntax, SDK wiring, or level preflight error.",
            );
        }
    }
    for (script_id, err) in script_errors(p) {
        audit.push(
            "error",
            "script_compile_error",
            format!("script/{script_id}"),
            format!("Script '{script_id}' {err}"),
            "Repair syntax or unsupported constructs in the Psychoscript source.",
        );
    }

    // SDK behaviors, libraries, and actor bindings.
    if let Some(play) = &p.game.play {
        if let Some(sdk) = &play.sdk {
            for (lib_id, script_id) in &sdk.libraries {
                checked += 1;
                if !p.scripts.contains_key(script_id) {
                    audit.push(
                        "error",
                        "broken_script_reference",
                        format!("sdk.libraries/{lib_id}"),
                        format!("Gameplay library '{lib_id}' references missing script '{script_id}'"),
                        "Add the script with script.set or update sdk.libraries.",
                    );
                }
            }
            for (beh_id, beh) in &sdk.behaviors {
                checked += 1;
                if !p.scripts.contains_key(&beh.script) {
                    audit.push(
                        "error",
                        "broken_script_reference",
                        format!("sdk.behaviors/{beh_id}"),
                        format!("Behavior '{beh_id}' references missing script '{}'", beh.script),
                        "Install the behavior script with script.set or update behavior.script.",
                    );
                }
                for plugin_id in &beh.plugins {
                    if !p.game.plugin_configs.contains_key(plugin_id) {
                        audit.push(
                            "error",
                            "broken_plugin_reference",
                            format!("sdk.behaviors/{beh_id}"),
                            format!("Behavior '{beh_id}' references uninstalled plugin '{plugin_id}'"),
                            "Install the plugin or remove it from the behavior's plugins list.",
                        );
                    }
                }
            }
            for entity in &p.scene.entities {
                if let Some(driver) = &entity.components.driver {
                    for (bind_id, binding) in &driver.bindings {
                        checked += 1;
                        if !sdk.behaviors.contains_key(&binding.module) {
                            audit.push(
                                "error",
                                "broken_behavior_reference",
                                format!("entity/{}/binding/{bind_id}", entity.id),
                                format!(
                                    "Entity '{}' binding '{bind_id}' references unknown behavior '{}'",
                                    entity.id, binding.module
                                ),
                                "Declare the behavior in game.play.sdk.behaviors or fix binding.module.",
                            );
                        }
                        for target in &binding.controls {
                            if p.by_id(target).is_none() {
                                audit.push(
                                    "error",
                                    "broken_entity_reference",
                                    format!("entity/{}/binding/{bind_id}", entity.id),
                                    format!(
                                        "Entity '{}' binding '{bind_id}' controls missing entity '{target}'",
                                        entity.id
                                    ),
                                    "Create the target actor or remove it from binding.controls.",
                                );
                            }
                        }
                    }
                }
            }
        }

        // Navigation entity references (blockers & links).
        if let Some(nav) = &play.navigation {
            for blocker in &nav.blockers {
                checked += 1;
                match p.by_id(blocker) {
                    None => audit.push(
                        "error",
                        "broken_entity_reference",
                        format!("navigation.blockers/{blocker}"),
                        format!("Navigation blocker references missing entity '{blocker}'"),
                        "Create the blocker entity with a Body component or remove it from play.navigation.blockers.",
                    ),
                    Some(e) if e.components.body.is_none() => audit.push(
                        "error",
                        "broken_entity_reference",
                        format!("navigation.blockers/{blocker}"),
                        format!("Navigation blocker entity '{blocker}' has no Body component"),
                        "Attach a Body component to the blocker entity or remove it from navigation.blockers.",
                    ),
                    _ => {}
                }
            }
            for link in &nav.links {
                if let Some(body_id) = &link.body {
                    checked += 1;
                    match p.by_id(body_id) {
                        None => audit.push(
                            "error",
                            "broken_entity_reference",
                            format!("navigation.links/{}", link.id),
                            format!(
                                "Navigation link '{}' references missing body entity '{body_id}'",
                                link.id
                            ),
                            "Create the referenced door/platform Body entity or fix link.body.",
                        ),
                        Some(e) if e.components.body.is_none() => audit.push(
                            "error",
                            "broken_entity_reference",
                            format!("navigation.links/{}", link.id),
                            format!(
                                "Navigation link '{}' references entity '{body_id}' which has no Body component",
                                link.id
                            ),
                            "Attach a Body component to the entity referenced by link.body.",
                        ),
                        _ => {}
                    }
                }
            }
        }

        // NPC entity references.
        if let Some(npc) = &play.npc {
            for (agent_id, agent) in &npc.agents {
                checked += 1;
                if p.by_id(agent_id).is_none() {
                    audit.push(
                        "error",
                        "broken_entity_reference",
                        format!("npc.agents/{agent_id}"),
                        format!("NPC agent '{agent_id}' references missing scene entity"),
                        "Create the actor entity or remove the stale entry from game.play.npc.agents.",
                    );
                }
                if !npc.profiles.contains_key(&agent.profile) {
                    audit.push(
                        "error",
                        "broken_behavior_reference",
                        format!("npc.agents/{agent_id}"),
                        format!("NPC agent '{agent_id}' references missing profile '{}'", agent.profile),
                        "Declare the profile in game.play.npc.profiles or fix agent.profile.",
                    );
                }
            }
            for target_id in npc.targets.keys() {
                checked += 1;
                if p.by_id(target_id).is_none() {
                    audit.push(
                        "error",
                        "broken_entity_reference",
                        format!("npc.targets/{target_id}"),
                        format!("NPC target '{target_id}' references missing scene entity"),
                        "Create the entity or remove it from game.play.npc.targets.",
                    );
                }
            }
        }
    }

    // 3. Entity asset & animation clip checks.
    let mut model_clips = BTreeMap::<String, BTreeSet<String>>::new();
    for (asset_id, asset) in &p.assets {
        checked += 1;
        if let Some(motion) = asset.settings.get("motion") {
            if let Ok(parsed) = serde_json::from_value::<Motion>(motion.clone()) {
                model_clips.insert(asset_id.clone(), parsed.keys().cloned().collect());
            }
        }
        // Check local asset payload presence when a real digest is stored.
        if asset.digest.len() == 64 && asset.digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            if let Err(err) = crate::assets::bytes(&db.root, asset) {
                audit.push(
                    "error",
                    "broken_asset_reference",
                    format!("asset/{asset_id}"),
                    format!("Asset '{asset_id}' payload is missing or corrupted: {err:#}"),
                    "Re-import the asset with asset.import or verify .engine/blobs.",
                );
            }
        }
    }

    let mut used_model_assets = BTreeSet::new();
    for entity in &p.scene.entities {
        checked += 1;
        if let Some(prop) = &entity.components.prop {
            if let Some(asset_id) = &prop.asset {
                if !p.assets.contains_key(asset_id) {
                    audit.push(
                        "error",
                        "broken_asset_reference",
                        format!("entity/{}/Prop.asset", entity.id),
                        format!("Prop on '{}' references missing asset '{asset_id}'", entity.id),
                        "Import the asset with asset.import or clear Prop.asset.",
                    );
                }
            }
        }
        if let Some(visual) = &entity.components.visual {
            if let Some(asset_id) = &visual.asset {
                used_model_assets.insert(asset_id.clone());
                if !p.assets.contains_key(asset_id) {
                    audit.push(
                        "error",
                        "broken_asset_reference",
                        format!("entity/{}/Visual.asset", entity.id),
                        format!("Visual on '{}' references missing asset '{asset_id}'", entity.id),
                        "Import the visual asset with asset.import or models.prepare.",
                    );
                } else if let Some(clip) = &visual.clip {
                    if let Some(clips) = model_clips.get(asset_id) {
                        if !clips.contains(clip) {
                            let avail: Vec<_> = clips.iter().take(6).cloned().collect();
                            audit.push(
                                "error",
                                "broken_clip_reference",
                                format!("entity/{}/Visual.clip", entity.id),
                                format!(
                                    "Visual on '{}' requests clip '{clip}', which is absent from model '{asset_id}'",
                                    entity.id
                                ),
                                format!(
                                    "Use a clip present on '{asset_id}' ({}) or retarget the clip with models.prepare.",
                                    if avail.is_empty() { "none".into() } else { avail.join(", ") }
                                ),
                            );
                        }
                    }
                }
            }
            // Check Visual animation graph / clip references via JSON view to stay decoupled from world::visual internals.
            if let Ok(vis_json) = serde_json::to_value(visual) {
                if let Some(graph_id) = vis_json.pointer("/animation/graph").and_then(Value::as_str) {
                    let has_graph = p
                        .game
                        .play
                        .as_ref()
                        .is_some_and(|h| h.animation.graphs.contains_key(graph_id));
                    if !has_graph {
                        audit.push(
                            "error",
                            "broken_clip_reference",
                            format!("entity/{}/Visual.animation.graph", entity.id),
                            format!(
                                "Visual on '{}' references unknown animation graph '{graph_id}'",
                                entity.id
                            ),
                            "Author the graph with animation.set or update Visual.animation.graph.",
                        );
                    }
                }
            }
        }
    }

    // 4. Animation graph validation & clip / reachability checks.
    if let Some(host) = p.game.play.as_ref() {
        let all_project_clips: BTreeSet<String> = model_clips
            .values()
            .flat_map(|s| s.iter().cloned())
            .collect();
        for (graph_id, graph) in &host.animation.graphs {
            checked += 1;
            match Compiled::new(graph.clone()) {
                Err(err) => {
                    audit.push(
                        "error",
                        "broken_clip_reference",
                        format!("animation.graphs/{graph_id}"),
                        format!("Animation graph '{graph_id}' is invalid: {err}"),
                        "Validate the graph with animation.inspect.",
                    );
                }
                Ok(compiled) => {
                    if !all_project_clips.is_empty() {
                        for clip in compiled.clips() {
                            if !all_project_clips.contains(clip) {
                                audit.push(
                                    "error",
                                    "broken_clip_reference",
                                    format!("animation.graphs/{graph_id}"),
                                    format!(
                                        "Animation graph '{graph_id}' references clip '{clip}', not found in any project model asset"
                                    ),
                                    "Import or retarget the missing clip, or update the state/blend clip name.",
                                );
                            }
                        }
                    }
                    // Check unreachable states from graph.entry.
                    let mut reachable = BTreeSet::new();
                    let mut queue = VecDeque::new();
                    reachable.insert(graph.entry.as_str());
                    queue.push_back(graph.entry.as_str());
                    while let Some(cur) = queue.pop_front() {
                        for tr in &graph.transitions {
                            if (tr.from == cur || tr.from == "*")
                                && reachable.insert(tr.to.as_str())
                            {
                                queue.push_back(tr.to.as_str());
                            }
                        }
                    }
                    for state_name in graph.states.keys() {
                        if !reachable.contains(state_name.as_str()) {
                            audit.push(
                                "warning",
                                "unreachable_animation_state",
                                format!("animation.graphs/{graph_id}/{state_name}"),
                                format!(
                                    "Animation state '{state_name}' in graph '{graph_id}' is unreachable from entry '{}'",
                                    graph.entry
                                ),
                                "Add a transition into this state or remove the unused state.",
                            );
                        }
                    }
                }
            }
        }
    }

    // 5. Audio cue, file, graph, event mapping & script cue reference checks.
    let audio_cfg = crate::audio::effective(p);
    if audio_cfg.is_object() {
        checked += 1;
        let linked = crate::audio::linked(p, &audio_cfg).unwrap_or_else(|_| audio_cfg.clone());
        match world::audio::Bank::compile(&linked) {
            Err(err) => {
                audit.push(
                    "error",
                    "broken_audio_cue_reference",
                    "play.audio",
                    format!("Audio bank failed validation: {err}"),
                    "Inspect play.audio with audio.inspect and fix invalid graphs or cues.",
                );
            }
            Ok(bank) => {
                for sample_id in bank.sample_ids() {
                    if !p
                        .assets
                        .get(&sample_id)
                        .is_some_and(|a| a.format == "wav")
                    {
                        audit.push(
                            "error",
                            "broken_audio_cue_reference",
                            format!("play.audio/sample/{sample_id}"),
                            format!(
                                "Procedural audio graph references missing WAV asset '{sample_id}'"
                            ),
                            "Import a WAV asset with asset.import or update the graph sample node.",
                        );
                    }
                }
            }
        }
        if let Err(err) = world::audio::EventBank::compile(&audio_cfg) {
            audit.push(
                "error",
                "broken_audio_cue_reference",
                "play.audio.soundEvents",
                format!("Audio soundEvents failed validation: {err}"),
                "Inspect play.audio.soundEvents with audio.inspect.",
            );
        }
        let graphs = audio_cfg.get("graphs").and_then(Value::as_object);
        let cues = audio_cfg.get("cues").and_then(Value::as_object);
        if let Some(cue_map) = cues {
            for (cue_id, def) in cue_map {
                checked += 1;
                if let Some(file_id) = def.get("file").and_then(Value::as_str) {
                    if !p.assets.get(file_id).is_some_and(|a| a.format == "wav") {
                        audit.push(
                            "error",
                            "broken_audio_cue_reference",
                            format!("play.audio.cues/{cue_id}"),
                            format!(
                                "Audio cue '{cue_id}' references missing or non-WAV asset '{file_id}'"
                            ),
                            "Import a WAV asset with asset.import or bind the cue to a procedural graph.",
                        );
                    }
                }
                if let Some(graph_id) = def.get("graph").and_then(Value::as_str) {
                    if !graphs.is_some_and(|g| g.contains_key(graph_id)) {
                        audit.push(
                            "error",
                            "broken_audio_cue_reference",
                            format!("play.audio.cues/{cue_id}"),
                            format!("Audio cue '{cue_id}' references missing graph '{graph_id}'"),
                            "Author the graph with audio.set or update cue.graph.",
                        );
                    }
                }
            }
        }
        // Check `play.audio.events` cue mappings.
        if let Some(event_map) = audio_cfg.get("events").and_then(Value::as_object) {
            let declared = declared_audio_cues(p);
            for (ev_name, def) in event_map {
                checked += 1;
                let cue = def
                    .as_str()
                    .or_else(|| def.get("cue").and_then(Value::as_str));
                if let Some(cue_name) = cue {
                    if !declared.contains(cue_name) && !BUILTIN_AUDIO_PRESETS.contains(&cue_name) {
                        audit.push(
                            "error",
                            "broken_audio_cue_reference",
                            format!("play.audio.events/{ev_name}"),
                            format!(
                                "Audio event mapping '{ev_name}' targets undeclared cue '{cue_name}'"
                            ),
                            "Define the cue in play.audio.cues or play.audio.graphs.",
                        );
                    }
                }
            }
        }
    }

    // Check script cue literals against declared cues when audio cues/graphs are configured.
    let declared_cues = declared_audio_cues(p);
    if !declared_cues.is_empty() || audio_cfg.is_object() {
        for (script_id, src) in &p.scripts {
            for cue in scan_script_cues(src) {
                let mut known = declared_cues.iter().map(String::as_str).chain(BUILTIN_AUDIO_PRESETS.iter().copied());
                if !known.any(|name| cue.matches(name)) {
                    let message = if cue.end.is_some() {
                        format!("Script '{script_id}' builds the audio cue name '{cue}', and no cue in play.audio matches it")
                    } else {
                        format!("Script '{script_id}' triggers audio cue '{cue}', which is not declared in play.audio")
                    };
                    audit.push(
                        "error",
                        "broken_audio_cue_reference",
                        format!("script/{script_id}/cue/{cue}"),
                        message,
                        "Declare the cue in play.audio.cues, play.audio.graphs, or play.audio.soundEvents.",
                    );
                }
            }
        }
    }

    // Sounds and clips that the sequences of the game name.
    let sequences = p.game.play.iter().flat_map(|play| &play.sequences);
    for (name, doc) in sequences {
        checked += 1;
        let cues: BTreeSet<&str> =
            doc["cues"].as_array().into_iter().flatten().filter_map(|c| c["cue"].as_str()).collect();
        for cue in cues {
            if !declared_cues.contains(cue) && !BUILTIN_AUDIO_PRESETS.contains(&cue) {
                audit.push(
                    "error",
                    "broken_audio_cue_reference",
                    format!("play.sequences/{name}/cue/{cue}"),
                    format!("Sequence '{name}' plays audio cue '{cue}', which is not declared in play.audio"),
                    "Declare the cue in play.audio.cues, play.audio.graphs, or play.audio.soundEvents.",
                );
            }
        }
        let layers = doc["shots"].as_array().into_iter().flatten().filter_map(|s| s["actors"].as_object()).flatten();
        let clips: BTreeSet<(&str, &str)> = layers.filter_map(|(id, l)| Some((id.as_str(), l["clip"].as_str()?))).collect();
        for (id, clip) in clips {
            let asset = p.by_id(id).and_then(|e| e.components.visual.as_ref()?.asset.as_ref());
            if let Some(asset) = asset
                && model_clips.get(asset).is_some_and(|known| !known.contains(clip))
            {
                audit.push(
                    "error",
                    "broken_clip_reference",
                    format!("play.sequences/{name}/actor/{id}"),
                    format!("Sequence '{name}' plays clip '{clip}' on '{id}', which is absent from model '{asset}'"),
                    "Use a clip of the model or retarget the clip with models.prepare.",
                );
            }
        }
    }

    // 6. UI presentation camera/font/image references.
    if p.ui.is_object() {
        if let Some(pres) = p.ui.get("presentation").and_then(Value::as_object) {
            for field in ["openingCamera", "camera"] {
                if let Some(cam_id) = pres.get(field).and_then(Value::as_str) {
                    checked += 1;
                    if !p
                        .scene
                        .entities
                        .iter()
                        .any(|e| e.id == cam_id && e.components.camera.is_some())
                    {
                        audit.push(
                            "error",
                            "broken_entity_reference",
                            format!("ui.presentation.{field}"),
                            format!(
                                "UI presentation.{field} references missing or non-Camera entity '{cam_id}'"
                            ),
                            "Create a Camera entity with that ID or update ui.presentation.",
                        );
                    }
                }
            }
        }
    }

    json!({
        "checked": checked,
        "issues": audit.issues.len() - before,
    })
}

fn audit_navigation(p: &Project, audit: &mut Audit) -> Value {
    let before = audit.issues.len();
    let Some(cfg) = p.game.play.as_ref().and_then(|v| v.navigation.as_ref()) else {
        return json!({
            "configured": false,
            "issues": 0,
        });
    };

    let space = match AuthoredSpace::new(p) {
        Ok(s) => s,
        Err(err) => {
            audit.push(
                "error",
                "navigation_bake_failed",
                "play.navigation",
                format!("Could not construct physics space for navigation bake: {err}"),
                "Repair invalid Body components or terrain configuration.",
            );
            return json!({
                "configured": true,
                "issues": audit.issues.len() - before,
            });
        }
    };
    let terrain = p.game.terrain();
    let water_y = p.game.environment.water_y;
    let mesh = match Mesh::bake(cfg, terrain, water_y, &space.physics) {
        Ok(m) => m,
        Err(err) => {
            audit.push(
                "error",
                "navigation_bake_failed",
                "play.navigation",
                format!("Navigation mesh bake failed: {err}"),
                "Verify navigation.bounds, cell size, profiles, and links.",
            );
            return json!({
                "configured": true,
                "issues": audit.issues.len() - before,
            });
        }
    };

    // Candidate spawn / navigable actor entities.
    let mut actors: Vec<(&str, [f32; 3], bool)> = Vec::new();
    for e in &p.scene.entities {
        let is_spawn = e.components.driver.is_some()
            || p.game
                .play
                .as_ref()
                .and_then(|v| v.npc.as_ref())
                .is_some_and(|n| n.agents.contains_key(&e.id));
        if !is_spawn {
            continue;
        }
        let is_kinematic = e
            .components
            .body
            .as_ref()
            .is_some_and(|b| b.kind == world::BodyKind::Kinematic && !b.sensor);
        let mut foot = p.position(e);
        if let Some(body) = &e.components.body {
            match body.shape {
                world::Shape::Capsule { radius, half_height } => {
                    foot[1] -= radius + half_height;
                }
                world::Shape::Sphere { radius } => {
                    foot[1] -= radius;
                }
                world::Shape::Box { half_extents } => {
                    foot[1] -= half_extents[1];
                }
                _ => {}
            }
        }
        actors.push((e.id.as_str(), foot, is_kinematic));
    }

    let mut profile_reports = serde_json::Map::new();
    for profile_name in cfg.profiles.keys() {
        let regions_val = match mesh.regions(terrain, &space.physics, profile_name, None, None, (0, 256)) {
            Ok(v) => v,
            Err(err) => {
                audit.push(
                    "error",
                    "navigation_bake_failed",
                    format!("play.navigation.profiles/{profile_name}"),
                    format!("Failed to analyze navigation regions for '{profile_name}': {err}"),
                    "Inspect navigation with navigation.inspect {table:'regions'}.",
                );
                continue;
            }
        };
        let total_regions = regions_val["total"].as_u64().unwrap_or(0) as usize;
        let free_cells = regions_val["freeCells"].as_u64().unwrap_or(0) as usize;
        let rows = regions_val["rows"].as_array().cloned().unwrap_or_default();

        if free_cells == 0 || total_regions == 0 {
            audit.push(
                "error",
                "navigation_empty",
                format!("play.navigation.profiles/{profile_name}"),
                format!("Navigation profile '{profile_name}' has zero walkable cells"),
                "Verify play.navigation.bounds covers walkable floor/terrain and agent height/slope limits fit.",
            );
        } else if total_regions > 1 {
            // Compute weakly connected components across strongly connected regions.
            let mut adj = BTreeMap::<u64, BTreeSet<u64>>::new();
            let mut out_map = BTreeMap::<u64, BTreeSet<u64>>::new();
            let mut in_map = BTreeMap::<u64, BTreeSet<u64>>::new();
            let mut cells_by_id = BTreeMap::<u64, u64>::new();
            for r in &rows {
                let Some(rid) = r["id"].as_u64() else { continue };
                adj.entry(rid).or_default();
                cells_by_id.insert(rid, r["cells"].as_u64().unwrap_or(0));
                let outs = out_map.entry(rid).or_default();
                for dst in r["outgoing"].as_array().into_iter().flatten().filter_map(Value::as_u64) {
                    outs.insert(dst);
                    adj.entry(rid).or_default().insert(dst);
                    adj.entry(dst).or_default().insert(rid);
                }
                let ins = in_map.entry(rid).or_default();
                for src in r["incoming"].as_array().into_iter().flatten().filter_map(Value::as_u64) {
                    ins.insert(src);
                    adj.entry(rid).or_default().insert(src);
                    adj.entry(src).or_default().insert(rid);
                }
            }
            let mut seen = BTreeSet::new();
            let mut islands: Vec<Vec<u64>> = Vec::new();
            for &rid in adj.keys() {
                if !seen.insert(rid) {
                    continue;
                }
                let mut comp = vec![rid];
                let mut q = VecDeque::from([rid]);
                while let Some(cur) = q.pop_front() {
                    if let Some(nbrs) = adj.get(&cur) {
                        for &n in nbrs {
                            if seen.insert(n) {
                                comp.push(n);
                                q.push_back(n);
                            }
                        }
                    }
                }
                comp.sort_unstable();
                islands.push(comp);
            }
            if islands.len() > 1 {
                // Report each secondary disconnected island deterministically.
                let primary_cells: u64 = islands
                    .iter()
                    .map(|c| c.iter().map(|id| cells_by_id.get(id).copied().unwrap_or(0)).sum::<u64>())
                    .max()
                    .unwrap_or(0);
                let mut reported_primary = false;
                for island in &islands {
                    let island_cells: u64 = island
                        .iter()
                        .map(|id| cells_by_id.get(id).copied().unwrap_or(0))
                        .sum();
                    if !reported_primary && island_cells == primary_cells {
                        reported_primary = true;
                        continue;
                    }
                    let first_id = island[0];
                    audit.push(
                        "error",
                        "disconnected_nav_region",
                        format!("play.navigation/{profile_name}/region/{first_id}"),
                        format!(
                            "Navigation profile '{profile_name}' has {} disconnected walkable islands (isolated region #{first_id} has {island_cells} cells)",
                            islands.len()
                        ),
                        "Connect the islands with walkable geometry, a jump/drop/climb traversal profile, or a play.navigation.links entry.",
                    );
                }
            } else {
                // Weakly connected, but check for one-way trap regions (incoming edges but zero outgoing).
                for (&rid, outs) in &out_map {
                    if outs.is_empty() && !in_map.get(&rid).is_none_or(BTreeSet::is_empty) {
                        audit.push(
                            "warning",
                            "one_way_nav_trap",
                            format!("play.navigation/{profile_name}/region/{rid}"),
                            format!(
                                "Navigation region #{rid} in profile '{profile_name}' is a one-way trap with no outgoing path"
                            ),
                            "Add a return traversal or link so actors cannot get permanently trapped.",
                        );
                    }
                }
            }
        }

        // Check spawn/actor reachability on this profile.
        let mut spawn_regions = Vec::<(&str, Option<u64>, u64)>::new();
        for &(actor_id, foot, is_kinematic) in &actors {
            let probe = if is_kinematic {
                mesh.regions(terrain, &space.physics, profile_name, Some(actor_id), None, (0, 64))
                    .or_else(|_| mesh.regions(terrain, &space.physics, profile_name, None, Some(foot), (0, 64)))
            } else {
                mesh.regions(terrain, &space.physics, profile_name, None, Some(foot), (0, 64))
            };
            if let Ok(info) = probe {
                let start_region = info["startRegion"].as_u64();
                let unreachable = info["unreachableRegions"].as_u64().unwrap_or(0);
                if start_region.is_none() {
                    audit.push(
                        "error",
                        "unreachable_spawn",
                        format!("entity/{actor_id}"),
                        format!(
                            "Spawn/actor '{actor_id}' at [{:.2}, {:.2}, {:.2}] is off the walkable navigation mesh for profile '{profile_name}'",
                            foot[0], foot[1], foot[2]
                        ),
                        "Place the actor onto a walkable surface within play.navigation.bounds or adjust agent clearance.",
                    );
                } else if unreachable > 0 {
                    audit.push(
                        "warning",
                        "unreachable_nav_region",
                        format!("entity/{actor_id}"),
                        format!(
                            "Actor '{actor_id}' cannot reach {unreachable} of {total_regions} navigation regions in profile '{profile_name}'"
                        ),
                        "Verify links, doors, or geometry connecting all navigable regions from this spawn.",
                    );
                }
                spawn_regions.push((actor_id, start_region, unreachable));
            }
        }

        profile_reports.insert(
            profile_name.clone(),
            json!({
                "regions": total_regions,
                "freeCells": free_cells,
                "spawnsChecked": spawn_regions.len(),
            }),
        );
    }

    json!({
        "configured": true,
        "mode": "walk3d",
        "profiles": profile_reports,
        "issues": audit.issues.len() - before,
    })
}

fn audit_controls(p: &Project, audit: &mut Audit) -> Value {
    let before = audit.issues.len();
    let controls_src = interface::controls::source(p);
    let resolved = match interface::controls::resolve(controls_src, &Value::Null) {
        Ok(plan) => plan,
        Err(err) => {
            audit.push(
                "error",
                "control_binding_error",
                "controls",
                format!("Control bindings failed resolution: {err}"),
                "Fix conflicting or invalid key/button assignments in play.controls or ui.presentation.controls.",
            );
            return json!({
                "configured": !controls_src.is_null(),
                "bindings": 0,
                "issues": audit.issues.len() - before,
            });
        }
    };

    if let Err(err) = interface::controls::check(controls_src) {
        audit.push("warning", "unread_control_field", "controls", err, "See schema.describe play.controls for the fields.");
    }

    let bindings = resolved["bindings"].as_array().cloned().unwrap_or_default();
    let mut declared_ids = BTreeSet::new();
    let mut declared_actions = BTreeSet::new();
    for row in &bindings {
        let id = row["id"].as_str().unwrap_or_default();
        let ref_name = row["ref"].as_str().unwrap_or(id);
        declared_ids.insert(id.to_string());
        if row["action"] == true {
            declared_actions.insert(id.to_string());
        }
        let has_key = row["keys"]
            .as_array()
            .is_some_and(|keys| !keys.is_empty());
        let has_button = !row["button"].is_null();
        let has_mouse = !row["mouse"].is_null();
        let has_axis = !row["axis"].is_null();
        if !has_key && !has_button && !has_mouse && !has_axis {
            audit.push(
                "error",
                "unmapped_control_action",
                format!("controls/{ref_name}"),
                format!(
                    "Control binding '{ref_name}' has no keyboard key, mouse button, gamepad button, or axis mapped"
                ),
                "Assign a key, mouse, or button in play.controls.actions or play.controls.axes.",
            );
        }
    }

    // Cross-check script input reads against declared controls when controls are explicitly authored.
    let mut script_inputs = BTreeSet::new();
    for src in p.scripts.values() {
        script_inputs.extend(scan_script_inputs(src));
    }
    if controls_src.is_object() {
        for input_name in &script_inputs {
            if !declared_ids.contains(input_name) {
                audit.push(
                    "warning",
                    "unmapped_control_action",
                    format!("controls/{input_name}"),
                    format!(
                        "Gameplay script reads input '{input_name}', which is not mapped in declared controls"
                    ),
                    "Add an entry for this input in play.controls.actions or play.controls.axes.",
                );
            }
        }
        // A sequence reads the control that skips it by itself.
        let skips = |id: &str| {
            p.scripts.values().any(|src| {
                let src: String = src.split_whitespace().collect();
                ['"', '\'', '`'].iter().any(|q| src.contains(&format!("skip:{q}{id}{q}")))
            })
        };
        for action_id in &declared_actions {
            if !script_inputs.is_empty() && !script_inputs.contains(action_id) && !skips(action_id) {
                audit.push(
                    "info",
                    "unused_control_action",
                    format!("controls/{action_id}"),
                    format!(
                        "Declared control action '{action_id}' was not directly referenced in scripts"
                    ),
                    "Verify whether an SDK behavior or UI handler consumes this action, or remove it if obsolete.",
                );
            }
        }
    }

    json!({
        "configured": !controls_src.is_null(),
        "bindings": bindings.len(),
        "scriptInputs": script_inputs.len(),
        "issues": audit.issues.len() - before,
    })
}

fn is_interactive_node(n: &interface::tree::Node) -> bool {
    n.action()
        || matches!(
            n.tag.as_str(),
            "button" | "input" | "textarea" | "select" | "tab" | "checkbox" | "slider"
        )
}

fn has_interactive_binding(n: &interface::tree::Node) -> bool {
    n.editable()
        || matches!(n.tag.as_str(), "select" | "tabs" | "tab")
        || n.props.get("action").is_some()
        || n.props.get("onPress").is_some()
        || n.props.get("onInput").is_some()
        || n.props.get("onChange").is_some()
        || n.props.get("onSubmit").is_some()
        || n.props.get("onSelect").is_some()
        || n.props.get("onPointerDown").is_some()
        || n.props.get("onPointerUp").is_some()
        || n.props.get("onDrag").is_some()
        || n.props.get("onDrop").is_some()
        || n.props.get("onDismiss").is_some()
        || n.props.get("onKey").is_some()
        || n.props.get("optionOf").is_some()
        || n.props.get("listOf").is_some()
        || n.flag("draggable")
        || n.flag("dropTarget")
}

/// Fingerprint UI state & visual structure excluding ephemeral focus/hover so we can tell
/// whether activating a control genuinely changed UI state or screen contents.
pub(super) fn ui_effect_signature(surface: &Surface) -> String {
    let snap = surface.snapshot();
    let nodes: Vec<(&str, &str, &str, bool, Option<&str>)> = surface
        .tree
        .nodes
        .iter()
        .filter(|n| n.visible)
        .map(|n| {
            (
                n.id.as_str(),
                n.tag.as_str(),
                n.text.as_str(),
                n.disabled,
                n.edit_value.as_deref(),
            )
        })
        .collect();
    world::fingerprint(&(
        &snap["state"],
        &snap["local"],
        &snap["overlays"],
        &snap["interaction"]["popup"],
        &snap["interaction"]["text"],
        &nodes,
    ))
}

fn audit_ui(db: &Db, p: &Project, audit: &mut Audit) -> Value {
    let before = audit.issues.len();
    if p.ui.is_null() {
        return json!({
            "configured": false,
            "interactiveNodes": 0,
            "issues": 0,
        });
    }
    if let Err(err) = crate::ui::validate(p) {
        audit.push(
            "error",
            "ui_compile_error",
            "ui",
            format!("Portable UI failed validation: {err:#}"),
            "Fix JSX, CSS, or presentation configuration with ui.set.",
        );
        return json!({
            "configured": true,
            "interactiveNodes": 0,
            "issues": audit.issues.len() - before,
        });
    }
    let packed = match crate::ui::cook(p, &db.root) {
        Ok(bytes) => bytes,
        Err(err) => {
            audit.push(
                "error",
                "ui_compile_error",
                "ui",
                format!("Portable UI failed cooking: {err:#}"),
                "Verify UI fonts, images, and JSX source.",
            );
            return json!({
                "configured": true,
                "interactiveNodes": 0,
                "issues": audit.issues.len() - before,
            });
        }
    };

    let mut interactive_checked = BTreeSet::new();
    let mut phases_checked = Vec::new();
    let viewport = Viewport::default();

    for phase in ["menu", "playing"] {
        let Ok(mut surface) = Surface::load(&packed) else {
            break;
        };
        let model = crate::ui::model(p, phase);
        if let Err(err) = surface.update(&model, viewport.clone(), 0.0, None) {
            audit.push(
                "error",
                "ui_runtime_error",
                format!("ui/phase/{phase}"),
                format!("Portable UI threw during initial render in phase '{phase}': {err}"),
                "Inspect view(ui) with ui.test for null dereferences or invalid JSX nodes.",
            );
            continue;
        }
        let _ = surface.take_commands();
        phases_checked.push(phase);

        let inspected = surface.inspect(0, 128, true);
        let inspect_by_id: BTreeMap<String, &Value> = inspected["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| Some((r["id"].as_str()?.to_string(), r)))
            .collect();

        // Collect interactive nodes snapshot before probing mutations.
        let candidates: Vec<(String, String, bool, bool, bool, i32, bool, bool, bool, String)> = surface
            .tree
            .nodes
            .iter()
            .filter(|n| is_interactive_node(n))
            .map(|n| {
                let clipped_area = n.bounds.intersect(n.clip).area();
                let hit_missing = inspect_by_id
                    .get(&n.id)
                    .is_some_and(|r| r["hitPoint"].is_null());
                (
                    n.id.clone(),
                    n.tag.clone(),
                    n.visible,
                    n.disabled,
                    n.focusable,
                    n.tab,
                    has_interactive_binding(n),
                    clipped_area <= 0.0 || n.bounds.width <= 0.0 || n.bounds.height <= 0.0,
                    hit_missing,
                    n.label().trim().to_string(),
                )
            })
            .collect();

        let base_snapshot = surface.snapshot();
        let base_sig = ui_effect_signature(&surface);

        for (id, tag, visible, disabled, focusable, tab, has_binding, zero_area, hit_missing, label) in
            candidates
        {
            let key = format!("{phase}:{id}");
            if !interactive_checked.insert(key) {
                continue;
            }
            if !visible {
                continue;
            }
            // 1. Missing handler / action binding.
            if !has_binding {
                audit.push(
                    "error",
                    "dead_ui_control",
                    format!("ui/{phase}/{id}"),
                    format!(
                        "Interactive UI node '{id}' (<{tag}>) in phase '{phase}' has no action or event handler"
                    ),
                    "Attach onPress, action, onChange, or another handler prop and handle it in handle(event, state, ui).",
                );
            }
            // 2. Unfocusable or zero-area / occluded interactive node.
            if !disabled {
                if !focusable || tab < 0 {
                    audit.push(
                        "error",
                        "unfocusable_ui_node",
                        format!("ui/{phase}/{id}"),
                        format!(
                            "Interactive UI node '{id}' (<{tag}>) in phase '{phase}' is not reachable by keyboard/gamepad focus (focusable={focusable}, tabIndex={tab})"
                        ),
                        "Use a focusable element (e.g. <button>) and remove negative tabIndex or focusable={false} so keyboard and gamepad players can reach it.",
                    );
                }
                if zero_area {
                    audit.push(
                        "error",
                        "unfocusable_ui_node",
                        format!("ui/{phase}/{id}"),
                        format!(
                            "Interactive UI node '{id}' (<{tag}>) in phase '{phase}' has zero visible layout area or is fully clipped"
                        ),
                        "Check width, height, padding, and parent overflow clipping in ui/game.css.",
                    );
                } else if hit_missing {
                    audit.push(
                        "error",
                        "occluded_ui_node",
                        format!("ui/{phase}/{id}"),
                        format!(
                            "Interactive UI node '{id}' (<{tag}>) in phase '{phase}' has no reachable pointer hit point (occluded by another element)"
                        ),
                        "Inspect overlapping elements and z-index/layer stacking with ui.test.",
                    );
                }
            }
            if label.is_empty() && !matches!(tag.as_str(), "input" | "textarea") {
                audit.push(
                    "warning",
                    "ui_missing_label",
                    format!("ui/{phase}/{id}"),
                    format!(
                        "Interactive UI node '{id}' (<{tag}>) in phase '{phase}' has no visible text or aria-label"
                    ),
                    "Provide inner text or an aria-label attribute for accessibility and automation.",
                );
            }

            // 3. Static activation probe for enabled interactive nodes with handlers (buttons/tabs/actions).
            if !disabled
                && has_binding
                && !zero_area
                && matches!(tag.as_str(), "button" | "tab" | "box" | "view")
            {
                if let Ok(mut probe) = Surface::load(&packed) {
                    if probe.restore(&base_snapshot).is_ok() {
                        let _ = probe.take_commands();
                        let act = json!({"type": "activate", "node": id, "source": "direct experiment"});
                        match probe.event(&act) {
                            Err(err) => {
                                audit.push(
                                    "error",
                                    "ui_runtime_error",
                                    format!("ui/{phase}/{id}"),
                                    format!("Activating UI node '{id}' failed: {err}"),
                                    "Fix the event handler or node configuration in ui/game.jsx.",
                                );
                            }
                            Ok(_) => {
                                match probe.update(&model, viewport.clone(), 16.667, None) {
                                    Err(err) => {
                                        audit.push(
                                            "error",
                                            "ui_runtime_error",
                                            format!("ui/{phase}/{id}"),
                                            format!("UI update after activating '{id}' failed: {err}"),
                                            "Fix the handle() or view() error triggered by this node.",
                                        );
                                    }
                                    Ok(()) => {
                                        let emitted = probe.take_commands();
                                        let after_sig = ui_effect_signature(&probe);
                                        if emitted.is_empty() && after_sig == base_sig {
                                            audit.push(
                                                "error",
                                                "dead_ui_control",
                                                format!("ui/{phase}/{id}"),
                                                format!(
                                                    "Activating UI control '{id}' in phase '{phase}' produced no command, state change, or screen transition"
                                                ),
                                                "Handle this control's action in handle(event, state, ui) via emit(), send(), command(), or state updates.",
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(report) = crate::ui::density::check(p, &packed) {
        for (target, message) in report.issues() {
            audit.push(
                "warning",
                "ui_dropped_draws",
                target,
                message,
                crate::ui::density::HINT,
            );
        }
    }

    json!({
        "configured": true,
        "phases": phases_checked,
        "interactiveNodes": interactive_checked.len(),
        "issues": audit.issues.len() - before,
    })
}

pub(crate) fn run(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let revision = a.opt("revision").unwrap_or(&s.head).to_string();
    let project = store::read(&db.sql, &revision)?;
    let scoped = crate::levels::scope(&project, a)?;
    let include_warnings = a.get("includeWarnings").and_then(Value::as_bool).unwrap_or(true);

    let mut audit = Audit::new();
    let references = audit_references(db, &scoped, &mut audit);
    let navigation = audit_navigation(&scoped, &mut audit);
    let controls = audit_controls(&scoped, &mut audit);
    let ui = audit_ui(db, &scoped, &mut audit);

    let (issues, verdict, summary) = audit.finish(include_warnings);
    Ok(json!({
        "revision": revision,
        "level": a.opt("level"),
        "verdict": verdict,
        "summary": summary,
        "checks": {
            "references": references,
            "navigation": navigation,
            "controls": controls,
            "ui": ui,
        },
        "issues": issues.iter().map(QaIssue::to_json).collect::<Vec<_>>(),
    }))
}
