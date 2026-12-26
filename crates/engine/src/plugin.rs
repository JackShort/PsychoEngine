//! Authoring-side Tier 1 compiled plugin contract and dynamic command/schema registries.
//!
//! Compiled plugin crates implement [`AuthorPlugin`] alongside their runtime [`world::plugin::SimPlugin`]
//! and register once at CLI startup (`pe`). Dynamic commands, component schemas, project validation,
//! and cooking integrate directly into the shared operation registry, MCP bridge, Psychoscript
//! declarations, and transactional store without secondary VMs or ABI marshalling.
use crate::{
    error::fault,
    jobs::JobKind,
    registry::{Command, GUIDE_SECTIONS},
    service::{GRANTS, Service},
    store::{Db, Session},
};
use anyhow::{Result, ensure};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::Path,
    sync::{Arc, OnceLock, RwLock},
};
use world::{Project, Run, plugin::PluginId};

/// Handler signature for a dynamically registered authoring command.
pub type CommandHandler = Arc<dyn Fn(&AuthorCtx<'_>, &Value) -> Result<Value> + Send + Sync>;

/// Authoring execution context passed to compiled [`AuthorPlugin`] command handlers.
///
/// Wraps the active [`Service`] and optional session (`Db` + `Session`) and exposes
/// clean transactional helpers so plugin handlers never need private engine internals.
pub struct AuthorCtx<'a> {
    pub service: &'a Service,
    pub session: Option<(&'a Db, &'a Session)>,
}

impl<'a> AuthorCtx<'a> {
    pub fn new(service: &'a Service, session: Option<(&'a Db, &'a Session)>) -> Self {
        Self { service, session }
    }

    pub fn service(&self) -> &'a Service {
        self.service
    }

    pub fn active_session(&self) -> Result<(&'a Db, &'a Session)> {
        self.session.ok_or_else(|| {
            crate::error::Fault(json!({
                "code": "session_required",
                "message": "This command requires an active session"
            }))
            .into()
        })
    }

    pub fn db(&self) -> Result<&'a Db> {
        Ok(self.active_session()?.0)
    }

    pub fn session(&self) -> Result<&'a Session> {
        Ok(self.active_session()?.1)
    }

    pub fn root(&self) -> Result<&'a Path> {
        Ok(self.db()?.root.as_path())
    }

    pub fn head(&self) -> Result<&'a str> {
        Ok(self.session()?.head.as_str())
    }

    /// Read an immutable project snapshot at `revision` (or the current session branch head).
    pub fn read_project(&self, revision: Option<&str>) -> Result<(String, Project)> {
        let (db, s) = self.active_session()?;
        let rev = revision.unwrap_or(&s.head).to_string();
        let project = crate::store::read(&db.sql, &rev)?;
        Ok((rev, project))
    }

    /// Apply a transactional, validated, idempotent project edit against the session branch head.
    pub fn edit(
        &self,
        op: &str,
        args: &Value,
        apply: impl FnOnce(&mut Project) -> Result<Value>,
    ) -> Result<Value> {
        let (db, s) = self.active_session()?;
        db.edit(s, op, args, apply)
    }

    /// Replay a committed run in read-only mode for inspection (requires the `execute` grant).
    pub fn inspect_run(&self, run_id: &str) -> Result<(String, Run)> {
        let (db, s) = self.active_session()?;
        s.require("execute")?;
        crate::runner::read_only_take(db, s, run_id)
    }

    /// Resolve a target revision from `build` or `revision` arguments (falling back to session head).
    pub fn resolve_revision(&self, args: &Value) -> Result<String> {
        let (db, s) = self.active_session()?;
        crate::runner::resolve(db, s, args)
    }

    /// Invoke another registered operation through the same [`Service`] capability ceiling.
    pub fn call(&self, op: &str, args: Value) -> Result<Value> {
        self.service.call(op, args)
    }
}

/// Metadata and handler definition for a dynamically registered plugin authoring command.
#[derive(Clone)]
pub struct CommandDef {
    pub name: &'static str,
    pub domain: &'static str,
    pub grant: &'static str,
    pub effect: &'static str,
    pub signature: &'static str,
    pub result: &'static str,
    pub summary: &'static str,
    pub handler: CommandHandler,
}

impl fmt::Debug for CommandDef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandDef")
            .field("name", &self.name)
            .field("domain", &self.domain)
            .field("grant", &self.grant)
            .field("effect", &self.effect)
            .field("signature", &self.signature)
            .field("result", &self.result)
            .field("summary", &self.summary)
            .finish()
    }
}

impl CommandDef {
    pub fn as_command(&self) -> Command {
        Command {
            name: self.name,
            domain: self.domain,
            grant: self.grant,
            effect: self.effect,
            signature: self.signature,
            result: self.result,
            summary: self.summary,
        }
    }
}

/// Metadata and JSON Schema definition for a plugin-contributed component schema.
#[derive(Clone, Debug)]
pub struct SchemaDef {
    pub name: &'static str,
    pub plugin: PluginId,
    pub summary: &'static str,
    pub schema: Value,
}

impl SchemaDef {
    /// Format as a `schema.describe` response matching built-in component schemas.
    pub fn describe(&self) -> Value {
        json!({
            "name": self.name,
            "version": 1,
            "class": "plugin",
            "plugin": self.plugin,
            "grant": "stage",
            "summary": self.summary,
            "schema": self.schema,
        })
    }

    /// Format as a `topics::describe` / `search` component topic entry.
    pub fn topic_entry(&self) -> Value {
        json!({
            "name": format!("component.{}", self.name),
            "kind": "component",
            "summary": self.summary,
            "version": 1,
            "targets": ["cli", "mcp", "psychoscript"],
            "inputSchema": self.schema,
            "class": "plugin",
            "plugin": self.plugin,
            "defaults": Value::Null,
            "rules": [],
        })
    }
}

/// Dynamic registry of plugin-contributed authoring commands.
#[derive(Default, Clone, Debug)]
pub struct CommandRegistry {
    commands: BTreeMap<String, CommandDef>,
    patches: BTreeSet<&'static str>,
    pictures: BTreeSet<&'static str>,
}

impl CommandRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, cmd: CommandDef) -> Result<()> {
        ensure!(!cmd.name.is_empty(), "plugin command name cannot be empty");
        ensure!(
            cmd.name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_'))
                && !cmd.name.starts_with('.')
                && !cmd.name.ends_with('.')
                && !cmd.name.contains(".."),
            "invalid plugin command name {:?}",
            cmd.name
        );
        ensure!(
            !cmd.domain.is_empty() && world::valid_id(cmd.domain),
            "invalid plugin command domain {:?} for {}",
            cmd.domain,
            cmd.name
        );
        ensure!(
            cmd.grant.is_empty() || GRANTS.contains(&cmd.grant),
            "unknown grant {:?} on plugin command {}",
            cmd.grant,
            cmd.name
        );
        ensure!(
            !cmd.effect.is_empty(),
            "plugin command {} must specify an effect",
            cmd.name
        );
        ensure!(
            !matches!(cmd.effect, "edit" | "preview" | "run" | "live") || !cmd.grant.is_empty(),
            "plugin command {} with effect {:?} requires a non-empty grant",
            cmd.name,
            cmd.effect
        );
        ensure!(
            !cmd.summary.trim().is_empty(),
            "plugin command {} must provide a non-empty summary",
            cmd.name
        );

        let mcp_name = cmd.name.replace('.', "_");
        for builtin in crate::registry::COMMANDS {
            ensure!(
                builtin.name != cmd.name,
                "plugin command {} collides with built-in command",
                cmd.name
            );
            ensure!(
                builtin.name.replace('.', "_") != mcp_name,
                "plugin command {} collides with built-in MCP tool {}",
                cmd.name,
                mcp_name
            );
        }
        ensure!(
            !self.commands.contains_key(cmd.name),
            "duplicate plugin command registration: {}",
            cmd.name
        );
        for existing in self.commands.values() {
            ensure!(
                existing.name.replace('.', "_") != mcp_name,
                "plugin command {} collides with MCP tool name of {}",
                cmd.name,
                existing.name
            );
        }

        self.commands.insert(cmd.name.to_string(), cmd);
        Ok(())
    }

    /// These commands also work as operations of `scene.patch`, where
    /// [`AuthorPlugin::patch_op`] or [`AuthorPlugin::patch_op_value`] handles
    /// them. A command that builds, imports or cooks only runs on its own.
    pub fn in_patch(&mut self, names: &[&'static str]) -> Result<()> {
        for &name in names {
            ensure!(
                self.get(name).is_some_and(|c| c.effect == "edit"),
                "{name} cannot be an operation of scene.patch, because no edit command has that name"
            );
            self.patches.insert(name);
        }
        Ok(())
    }

    /// The answers of these commands can hold `thumbnails` and `previews`,
    /// which a host shows beside the text.
    pub fn with_pictures(&mut self, names: &[&'static str]) -> Result<()> {
        for &name in names {
            ensure!(self.get(name).is_some(), "{name} cannot give pictures, because no command has that name");
            self.pictures.insert(name);
        }
        Ok(())
    }

    /// Whether `scene.patch` takes `name`.
    pub fn patches(&self, name: &str) -> bool {
        self.patches.contains(name)
    }

    /// Whether the answer of `name` can hold pictures.
    pub fn pictures(&self, name: &str) -> bool {
        self.pictures.contains(name)
    }

    pub fn get(&self, name: &str) -> Option<&CommandDef> {
        self.commands.get(name)
    }

    pub fn iter(&self) -> impl Iterator<Item = &CommandDef> {
        self.commands.values()
    }

    pub fn domains(&self) -> Vec<&'static str> {
        let mut set = BTreeSet::new();
        for cmd in self.commands.values() {
            set.insert(cmd.domain);
        }
        set.into_iter().collect()
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
}

/// Dynamic registry of plugin-contributed component schemas.
#[derive(Default, Clone, Debug)]
pub struct SchemaRegistry {
    schemas: BTreeMap<String, SchemaDef>,
}

impl SchemaRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, def: SchemaDef) -> Result<()> {
        ensure!(
            world::valid_id(def.name),
            "invalid plugin schema name {:?}",
            def.name
        );
        ensure!(
            world::valid_id(def.plugin),
            "invalid plugin ID {:?} for schema {}",
            def.plugin,
            def.name
        );
        ensure!(
            !def.summary.trim().is_empty(),
            "plugin schema {} must provide a non-empty summary",
            def.name
        );
        ensure!(
            def.schema.is_object(),
            "plugin schema {} must be a JSON Schema object",
            def.name
        );
        ensure!(
            !crate::reference::COMPONENTS.contains(&def.name),
            "plugin schema {} collides with built-in component",
            def.name
        );
        ensure!(
            !self.schemas.contains_key(def.name),
            "duplicate plugin schema registration: {}",
            def.name
        );
        self.schemas.insert(def.name.to_string(), def);
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&SchemaDef> {
        self.schemas.get(name)
    }

    pub fn iter(&self) -> impl Iterator<Item = &SchemaDef> {
        self.schemas.values()
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.schemas.values().map(|def| def.name).collect()
    }

    pub fn len(&self) -> usize {
        self.schemas.len()
    }

    pub fn is_empty(&self) -> bool {
        self.schemas.is_empty()
    }
}

/// One side of a three-way merge.
#[derive(Clone, Copy)]
pub struct Point<'a> {
    pub project: &'a Project,
    pub revision: &'a str,
}
/// What a plugin sees of a merge or a revert.
#[derive(Clone, Copy)]
pub struct Merge<'a> {
    pub db: &'a Db,
    pub session: &'a Session,
    /// What the caller gave. A revert has `undo`, the revision before the one
    /// that is taken back.
    pub args: &'a Value,
    pub base: Point<'a>,
    pub ours: Point<'a>,
    pub theirs: Point<'a>,
}
/// Both sides after a plugin made them agree about what it owns.
pub struct Joined<'a> {
    pub ours: Project,
    pub theirs: Project,
    /// Runs on the project that comes out, and returns fields for the answer.
    pub finish: Box<dyn FnOnce(&mut Project) -> Result<Map<String, Value>> + 'a>,
}
/// The plugins of this repository and the families that their commands and
/// patch operations begin with, or whole commands of a family that is not theirs
/// alone. An engine built without one of them can still name it.
const FAMILIES: &[(PluginId, &[&str])] = &[
    ("atmosphere", &["atmosphere"]),
    ("audio", &["audio"]),
    ("character-animation", &["animation"]),
    ("cinema", &["film", "sequence", "view"]),
    ("cloth", &["cloth"]),
    ("crowds", &["crowds"]),
    ("destruction", &["destruction"]),
    ("fluid-studio", &["fluid"]),
    ("fluids", &["fluids"]),
    ("importers", &["fab", "models"]),
    // The rest of this family belongs to the engine.
    ("light-baker", &["scene.bake", "scene.bakes"]),
    ("modeler", &["model", "scene.lint"]),
    ("navigation", &["navigation"]),
    ("network", &["network"]),
    ("npc", &["npc"]),
    ("ocean", &["ocean", "water"]),
    ("pcg", &["geometry"]),
    ("terrain", &["terrain"]),
    ("ui", &["ui"]),
    ("vegetation", &["vegetation"]),
    ("vehicles", &["vehicles"]),
    ("vfx", &["vfx"]),
];

/// Authoring-side trait implemented by Tier 1 compiled plugin crates.
pub trait AuthorPlugin: Send + Sync + 'static {
    fn id(&self) -> PluginId;

    /// Plugins that this one cannot work without. The host registers them
    /// first, and registration fails if one is missing.
    fn requires(&self) -> &'static [PluginId] {
        &[]
    }

    fn register_commands(&self, _reg: &mut CommandRegistry) -> Result<()> {
        Ok(())
    }

    fn register_schemas(&self, _reg: &mut SchemaRegistry) -> Result<()> {
        Ok(())
    }

    fn validate_project(&self, _project: &Project, _issues: &mut Vec<Value>) {}

    fn cook(&self, _root: &Path, _project: &mut Project) -> Result<()> {
        Ok(())
    }

    /// Finish what an operation of a patch could only note down, because it gets no project
    /// folder. Runs after every edit, before the project is checked and stored.
    fn finish_edit(&self, _root: &Path, _project: &mut Project) -> Result<()> {
        Ok(())
    }

    /// Handle a plugin-owned `scene.patch` operation (e.g., `"water.configure"`, `"water.clear"`).
    /// Return `None` if this plugin does not own `op`.
    fn patch_op(&self, _op: &str, _step: &Value, _project: &mut Project) -> Option<Result<()>> {
        None
    }

    /// Handle a plugin-owned `scene.patch` operation that returns a structured JSON receipt
    /// (e.g., `navigation.*`, `npc.*`, `geometry.*`, `ui.set`).
    /// Return `None` if this plugin does not own `op`.
    fn patch_op_value(
        &self,
        op: &str,
        step: &Value,
        project: &mut Project,
    ) -> Option<Result<Value>> {
        self.patch_op(op, step, project)
            .map(|res| res.map(|()| json!({ "op": op })))
    }

    /// Optional pre-hook before a `terrain.*` patch operation so a terrain-stack plugin
    /// (such as `pe-pcg`) can capture prior state before a direct terrain edit.
    fn before_terrain_edit(
        &self,
        _project: &Project,
        _op: &str,
        _step: &Value,
    ) -> Option<Value> {
        None
    }

    /// Optional post-hook after a `terrain.*` patch operation paired with [`before_terrain_edit`].
    fn after_terrain_edit(
        &self,
        _project: &mut Project,
        _op: &str,
        _step: &Value,
        _before: Value,
    ) -> Option<Result<Value>> {
        None
    }

    /// Optional hook to report stale fitted collision recipes for a project (owned by `pe-pcg`).
    fn stale_collision_fits(&self, _project: &Project) -> Option<Value> {
        None
    }

    /// Optional hook to run a plugin-owned `scene.audit` check (for example `"terrain"`).
    fn audit_check(
        &self,
        _check: &str,
        _project: &Project,
        _args: &Value,
    ) -> Option<Result<Value>> {
        None
    }

    /// Optional hook to enrich a command's JSON input schema (e.g., enum/range/description details).
    fn enrich_input_schema(&self, _name: &str, _schema: &mut Value) {}

    /// Optional hook to enrich a command's JSON output schema. Return `true` if the plugin
    /// finalized `schema["required"]` itself (skipping the default empty-required override).
    fn enrich_output_schema(&self, _name: &str, _schema: &mut Value) -> bool {
        false
    }

    /// Optional hook to enrich a command's example payload in `describe`.
    fn enrich_example(&self, _name: &str, _example: &mut Value) {}

    /// Fill in what follows from the arguments of one of its own commands,
    /// before they are checked.
    fn complete_args(&self, _name: &str, _args: &mut Value) {}

    /// Topics of `guide`. The first is the way in, and every guide lists it.
    /// Topics that share a first word are a family, such as `sails` and
    /// `sails knots`, of which a search puts no more than three first.
    fn topics(&self) -> &'static [&'static str] {
        &[]
    }

    /// The text of a topic. It may also know topics and spellings that
    /// `topics` leaves out.
    fn guide(&self, _topic: &str) -> Option<&'static str> {
        None
    }

    /// Words to look for too when somebody searches for `phrase`, which is in
    /// lower case. `words` are its words without the small ones.
    fn search_words(&self, _phrase: &str, _words: &[&str]) -> &'static [&'static str] {
        &[]
    }

    /// How jobs of `operation` run, for one of its own commands that queues
    /// them with [`crate::jobs::submit`].
    fn job(&self, _operation: &str) -> Option<JobKind> {
        None
    }

    /// Merge what the plugin owns by its own rules. The rest merges field by
    /// field, and so does everything when this returns `None`.
    fn merge<'a>(&self, _merge: Merge<'a>) -> Result<Option<Joined<'a>>> {
        Ok(None)
    }

    /// Make a kit of a file that is not a manifest. `None` if the file is not
    /// for this plugin.
    fn read_kit(&self, _root: &Path, _project: &Project, _path: &str) -> Option<Result<Value>> {
        None
    }

    /// Check its part of a kit, with every check of the project.
    fn verify_kit(&self, _project: &Project, _kit: &Value) -> Result<()> {
        Ok(())
    }

    /// A longer trial, once, when `kit.apply` has added the kit. Returns
    /// fields for the answer. An error keeps the kit out.
    fn try_kit(&self, _project: &Project, _kit: &Value) -> Result<Map<String, Value>> {
        Ok(Map::new())
    }

    /// Fields for the kit's row in `kit.list`.
    fn describe_kit(&self, _id: &str, _kit: &Value) -> Map<String, Value> {
        Map::new()
    }
}

/// Returns `true` when `plugin_id` is enabled in `project.game.plugin_configs`.
pub fn is_plugin_enabled(project: &Project, plugin_id: &str) -> bool {
    match project.game.plugin_configs.get(plugin_id) {
        None => false,
        Some(Value::Bool(false)) => false,
        Some(Value::Object(map)) if map.get("enabled") == Some(&Value::Bool(false)) => false,
        Some(_) => true,
    }
}

/// Registry of compiled-in [`AuthorPlugin`] implementations along with their merged
/// [`CommandRegistry`] and [`SchemaRegistry`].
#[derive(Default, Clone)]
pub struct AuthorPluginRegistry {
    plugins: BTreeMap<PluginId, Arc<dyn AuthorPlugin>>,
    commands: CommandRegistry,
    schemas: SchemaRegistry,
}

impl AuthorPluginRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<P: AuthorPlugin>(&mut self, plugin: P) -> Result<()> {
        self.register_arc(Arc::new(plugin))
    }

    pub fn register_arc(&mut self, plugin: Arc<dyn AuthorPlugin>) -> Result<()> {
        let id = plugin.id();
        ensure!(world::valid_id(id), "invalid author plugin ID {id:?}");
        ensure!(
            !self.plugins.contains_key(id),
            "duplicate author plugin registration: {id}"
        );

        for need in plugin.requires() {
            ensure!(
                self.plugins.contains_key(need),
                "the plugin {id} needs the plugin {need}. Link it and register it first"
            );
        }
        let topics = self.topics().chain(GUIDE_SECTIONS).copied().collect::<BTreeSet<_>>();
        for topic in plugin.topics() {
            ensure!(!topics.contains(topic), "the plugin {id} offers the guide topic {topic:?}, which exists");
        }

        let mut next_commands = self.commands.clone();
        let mut next_schemas = self.schemas.clone();
        plugin.register_commands(&mut next_commands)?;
        plugin.register_schemas(&mut next_schemas)?;

        self.commands = next_commands;
        self.schemas = next_schemas;
        self.plugins.insert(id, plugin);
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Arc<dyn AuthorPlugin>> {
        self.plugins.get(id)
    }

    pub fn contains(&self, id: &str) -> bool {
        self.plugins.contains_key(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<dyn AuthorPlugin>> {
        self.plugins.values()
    }

    pub fn ids(&self) -> Vec<PluginId> {
        self.plugins.keys().copied().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    pub fn commands(&self) -> &CommandRegistry {
        &self.commands
    }

    pub fn schemas(&self) -> &SchemaRegistry {
        &self.schemas
    }

    pub fn command(&self, name: &str) -> Option<&CommandDef> {
        self.commands.get(name)
    }

    pub fn schema(&self, name: &str) -> Option<&SchemaDef> {
        self.schemas.get(name)
    }

    /// The plugin that an operation nobody here knows may belong to, if this
    /// engine was built without it.
    pub fn left_out(&self, operation: &str) -> Option<PluginId> {
        let family = operation.split('.').next().unwrap_or_default();
        let (plugin, _) = FAMILIES.iter().find(|(_, families)| families.contains(&family) || families.contains(&operation))?;
        (!self.contains(plugin)).then_some(*plugin)
    }

    /// The same as a sentence for the author.
    pub fn left_out_note(&self, operation: &str) -> Option<String> {
        self.left_out(operation).map(|plugin| {
            let family = operation.split('.').next().unwrap_or_default();
            format!("This engine was built without the {plugin} plugin, which has more {family} operations")
        })
    }

    /// Invoke [`AuthorPlugin::validate_project`] for every registered plugin active in
    /// `project.game.plugin_configs`.
    pub fn validate_project(&self, project: &Project, issues: &mut Vec<Value>) {
        for plugin_id in project.game.plugin_configs.keys() {
            if !is_plugin_enabled(project, plugin_id) {
                continue;
            }
            if let Some(plugin) = self.plugins.get(plugin_id.as_str()) {
                plugin.validate_project(project, issues);
            }
        }
    }

    /// Invoke [`AuthorPlugin::cook`] for every registered plugin active in
    /// `project.game.plugin_configs`.
    pub fn cook_project(&self, root: &Path, project: &mut Project) -> Result<()> {
        self.each_active(project, |plugin, project| plugin.cook(root, project))
    }

    /// Invoke [`AuthorPlugin::finish_edit`] for the same plugins.
    pub fn finish_edit(&self, root: &Path, project: &mut Project) -> Result<()> {
        self.each_active(project, |plugin, project| plugin.finish_edit(root, project))
    }

    fn each_active(
        &self,
        project: &mut Project,
        mut run: impl FnMut(&dyn AuthorPlugin, &mut Project) -> Result<()>,
    ) -> Result<()> {
        let active: Vec<String> = project
            .game
            .plugin_configs
            .keys()
            .filter(|id| is_plugin_enabled(project, id))
            .cloned()
            .collect();
        for plugin_id in active {
            if let Some(plugin) = self.plugins.get(plugin_id.as_str()) {
                run(plugin.as_ref(), project)?;
            }
        }
        Ok(())
    }

    /// Dispatch a plugin-owned `scene.patch` operation to the first registered [`AuthorPlugin`]
    /// that handles `op`. Returns `None` if no registered plugin owns `op`.
    pub fn apply_patch_op(
        &self,
        op: &str,
        step: &Value,
        project: &mut Project,
    ) -> Option<Result<()>> {
        for plugin in self.plugins.values() {
            if let Some(res) = plugin.patch_op(op, step, project) {
                return Some(res);
            }
        }
        None
    }

    /// Dispatch a plugin-owned `scene.patch` operation to the first registered [`AuthorPlugin`]
    /// that handles `op`, returning its structured receipt `Value`.
    pub fn apply_patch_op_value(
        &self,
        op: &str,
        step: &Value,
        project: &mut Project,
    ) -> Option<Result<Value>> {
        for plugin in self.plugins.values() {
            if let Some(res) = plugin.patch_op_value(op, step, project) {
                return Some(res);
            }
        }
        None
    }

    /// Capture pre-edit terrain snapshot from the first registered [`AuthorPlugin`] that tracks terrain edits.
    pub fn before_terrain_edit(
        &self,
        project: &Project,
        op: &str,
        step: &Value,
    ) -> Option<Value> {
        for plugin in self.plugins.values() {
            if let Some(val) = plugin.before_terrain_edit(project, op, step) {
                return Some(val);
            }
        }
        None
    }

    /// Run post-edit terrain reconciliation on the first registered [`AuthorPlugin`] that handles it.
    pub fn after_terrain_edit(
        &self,
        project: &mut Project,
        op: &str,
        step: &Value,
        before: Value,
    ) -> Option<Result<Value>> {
        for plugin in self.plugins.values() {
            if let Some(res) = plugin.after_terrain_edit(project, op, step, before.clone()) {
                return Some(res);
            }
        }
        None
    }

    /// Query stale fitted collision recipes from any registered [`AuthorPlugin`] that tracks them.
    pub fn stale_collision_fits(&self, project: &Project) -> Option<Value> {
        for plugin in self.plugins.values() {
            if let Some(val) = plugin.stale_collision_fits(project) {
                return Some(val);
            }
        }
        None
    }

    /// Dispatch a plugin-owned `scene.audit` check (such as `"terrain"`).
    pub fn audit_check(
        &self,
        check: &str,
        project: &Project,
        args: &Value,
    ) -> Option<Result<Value>> {
        for plugin in self.plugins.values() {
            if let Some(res) = plugin.audit_check(check, project, args) {
                return Some(res);
            }
        }
        None
    }

    /// Invoke [`AuthorPlugin::enrich_input_schema`] across all registered author plugins.
    pub fn enrich_input_schema(&self, name: &str, schema: &mut Value) {
        for plugin in self.plugins.values() {
            plugin.enrich_input_schema(name, schema);
        }
    }

    /// Invoke [`AuthorPlugin::enrich_output_schema`] across all registered author plugins.
    /// Returns `true` if any plugin finalized `schema["required"]`.
    pub fn enrich_output_schema(&self, name: &str, schema: &mut Value) -> bool {
        let mut finalized = false;
        for plugin in self.plugins.values() {
            if plugin.enrich_output_schema(name, schema) {
                finalized = true;
            }
        }
        finalized
    }

    /// Invoke [`AuthorPlugin::enrich_example`] across all registered author plugins.
    pub fn enrich_example(&self, name: &str, example: &mut Value) {
        for plugin in self.plugins.values() {
            plugin.enrich_example(name, example);
        }
    }

    pub fn complete_args(&self, name: &str, args: &mut Value) {
        for plugin in self.plugins.values() {
            plugin.complete_args(name, args);
        }
    }

    /// The guide topics of all plugins.
    pub fn topics(&self) -> impl Iterator<Item = &'static &'static str> {
        self.plugins.values().flat_map(|p| p.topics())
    }

    /// The first topic of each plugin that has some.
    pub fn first_topics(&self) -> impl Iterator<Item = &'static &'static str> {
        self.plugins.values().filter_map(|p| p.topics().first())
    }

    pub fn guide(&self, topic: &str) -> Option<&'static str> {
        self.plugins.values().find_map(|p| p.guide(topic))
    }

    pub fn search_words(&self, phrase: &str, words: &[&str]) -> Vec<&'static str> {
        self.plugins.values().flat_map(|p| p.search_words(phrase, words)).copied().collect()
    }

    pub fn job(&self, operation: &str) -> Option<JobKind> {
        self.plugins.values().find_map(|p| p.job(operation))
    }

    /// Merge two branches: first what plugins own, by their rules, then the
    /// rest by field. Returns the project and fields for the answer.
    pub fn merge(&self, merge: Merge<'_>) -> Result<(Project, Map<String, Value>)> {
        self.merge_from(&mut self.plugins.values(), merge)
    }

    fn merge_from(&self, rest: &mut dyn Iterator<Item = &Arc<dyn AuthorPlugin>>, merge: Merge<'_>) -> Result<(Project, Map<String, Value>)> {
        while let Some(plugin) = rest.next() {
            let Some(Joined { ours, theirs, finish }) = plugin.merge(merge)? else { continue };
            let next = Merge {
                ours: Point { project: &ours, ..merge.ours },
                theirs: Point { project: &theirs, ..merge.theirs },
                ..merge
            };
            let (mut project, mut answer) = self.merge_from(rest, next)?;
            answer.extend(finish(&mut project)?);
            return Ok((project, answer));
        }
        Ok((crate::change::merge(merge.base.project, merge.ours.project, merge.theirs.project)?, Map::new()))
    }

    pub fn read_kit(&self, root: &Path, project: &Project, path: &str) -> Option<Result<Value>> {
        self.plugins.values().find_map(|p| p.read_kit(root, project, path))
    }

    pub fn verify_kit(&self, project: &Project, kit: &Value) -> Result<()> {
        self.plugins.values().try_for_each(|p| p.verify_kit(project, kit))
    }

    pub fn try_kit(&self, project: &Project, kit: &Value) -> Result<Map<String, Value>> {
        let mut out = Map::new();
        for plugin in self.plugins.values() {
            out.extend(plugin.try_kit(project, kit)?);
        }
        Ok(out)
    }

    pub fn describe_kit(&self, id: &str, kit: &Value) -> Map<String, Value> {
        self.plugins.values().flat_map(|p| p.describe_kit(id, kit)).collect()
    }
}

fn global_store() -> &'static RwLock<Arc<AuthorPluginRegistry>> {
    static GLOBAL: OnceLock<RwLock<Arc<AuthorPluginRegistry>>> = OnceLock::new();
    GLOBAL.get_or_init(|| RwLock::new(Arc::new(AuthorPluginRegistry::new())))
}

/// Register a compiled-in [`AuthorPlugin`] globally (idempotent for duplicate IDs during startup).
pub fn register_global_author_plugin<P: AuthorPlugin>(plugin: P) {
    let mut reg = global_store().write().expect("author plugin registry lock");
    if reg.get(plugin.id()).is_none() {
        Arc::make_mut(&mut reg)
            .register(plugin)
            .unwrap_or_else(|e| panic!("cannot register an author plugin: {e}"));
    }
}

/// Snapshot of all globally registered compiled [`AuthorPlugin`]s. Describing the
/// commands asks for it thousands of times, so callers share one.
pub fn global_author_registry() -> Arc<AuthorPluginRegistry> {
    global_store()
        .read()
        .expect("author plugin registry lock")
        .clone()
}

/// Helper for rejecting an invalid sessionless call inside a handler if needed.
#[allow(dead_code)]
pub(crate) fn require_session<'a>(ctx: &AuthorCtx<'a>) -> Result<(&'a Db, &'a Session)> {
    match ctx.session {
        Some(pair) => Ok(pair),
        None => fault(
            "session_required",
            "This command requires an active session",
            json!({}),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        error::{self, Args},
        kit,
        mcp::Bridge,
        project, registry,
        service::Service,
        topics,
        transport::Client,
    };
    use std::{
        fs,
        path::PathBuf,
        sync::{
            Once,
            atomic::{AtomicU32, Ordering},
        },
    };

    const TEST_PLUGIN_ID: &str = "testauthor";
    const TEST_SIM_ONLY_ID: &str = "testsimonly";

    struct TestAuthorPlugin;

    impl AuthorPlugin for TestAuthorPlugin {
        fn id(&self) -> PluginId {
            TEST_PLUGIN_ID
        }

        fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
            reg.register(CommandDef {
                name: "testauthor.ping",
                domain: "testauthor",
                grant: "",
                effect: "read",
                signature: "label?",
                result: "pong:boolean label",
                summary: "Sessionless ping command for synthetic author plugin testing.",
                handler: Arc::new(|_ctx, args| {
                    Ok(json!({
                        "pong": true,
                        "label": args.opt("label").unwrap_or("default"),
                    }))
                }),
            })?;

            reg.register(CommandDef {
                name: "testauthor.inspect",
                domain: "testauthor",
                grant: "read",
                effect: "read",
                signature: "revision?",
                result: "revision enabled:boolean config:any",
                summary: "Inspect synthetic testauthor plugin configuration at a project revision.",
                handler: Arc::new(|ctx, args| {
                    let (rev, proj) = ctx.read_project(args.opt("revision"))?;
                    let enabled = is_plugin_enabled(&proj, TEST_PLUGIN_ID);
                    let config = proj
                        .game
                        .plugin_configs
                        .get(TEST_PLUGIN_ID)
                        .cloned()
                        .unwrap_or(Value::Null);
                    Ok(json!({
                        "revision": rev,
                        "enabled": enabled,
                        "config": config,
                    }))
                }),
            })?;

            reg.register(CommandDef {
                name: "testauthor.configure",
                domain: "testauthor",
                grant: "stage",
                effect: "edit",
                signature: "base value:object",
                result: "revision details:object",
                summary: "Update synthetic testauthor plugin configuration transactionally.",
                handler: Arc::new(|ctx, args| {
                    ctx.edit("testauthor.configure", args, |proj| {
                        let val = args["value"].clone();
                        proj.game
                            .plugin_configs
                            .insert(TEST_PLUGIN_ID.to_string(), val.clone());
                        Ok(json!({"plugin": TEST_PLUGIN_ID, "config": val}))
                    })
                }),
            })?;

            Ok(())
        }

        fn register_schemas(&self, reg: &mut SchemaRegistry) -> Result<()> {
            reg.register(SchemaDef {
                name: "TestAuthorWidget",
                plugin: TEST_PLUGIN_ID,
                summary: "Synthetic widget component registered by TestAuthorPlugin.",
                schema: json!({
                    "type": "object",
                    "required": ["power"],
                    "properties": {
                        "power": { "type": "number", "minimum": 0.0, "maximum": 100.0 }
                    },
                    "additionalProperties": false
                }),
            })?;
            Ok(())
        }

        fn validate_project(&self, project: &Project, issues: &mut Vec<Value>) {
            if let Some(cfg) = project.game.plugin_configs.get(TEST_PLUGIN_ID) {
                if cfg.get("power").and_then(Value::as_f64).is_some_and(|v| v < 0.0) {
                    issues.push(json!({
                        "rule": "testauthor.power_range",
                        "path": "game.pluginConfigs.testauthor.power",
                        "message": "testauthor.power must be non-negative"
                    }));
                }
            }
        }

        fn cook(&self, _root: &Path, project: &mut Project) -> Result<()> {
            if let Some(Value::Object(map)) = project.game.plugin_configs.get_mut(TEST_PLUGIN_ID) {
                map.insert("cooked".into(), json!(true));
            }
            Ok(())
        }

        fn patch_op(&self, op: &str, step: &Value, project: &mut Project) -> Option<Result<()>> {
            match op {
                "testauthor.setPower" => Some((|| {
                    let power = step
                        .get("power")
                        .and_then(Value::as_f64)
                        .ok_or_else(|| anyhow::anyhow!("missing numeric power"))?;
                    ensure!(power >= 0.0, "power must be non-negative");
                    project
                        .game
                        .plugin_configs
                        .insert(TEST_PLUGIN_ID.to_string(), json!({"power": power}));
                    Ok(())
                })()),
                "testauthor.clear" => {
                    project.game.plugin_configs.remove(TEST_PLUGIN_ID);
                    Some(Ok(()))
                }
                _ => None,
            }
        }
    }

    #[derive(Clone, Default)]
    struct DummySimState;

    impl world::plugin::PluginState for DummySimState {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
        fn clone_box(&self) -> Box<dyn world::plugin::PluginState> {
            Box::new(self.clone())
        }
        fn snapshot(&self) -> Vec<u8> {
            Vec::new()
        }
        fn restore(&mut self, _bytes: &[u8]) -> world::Result<()> {
            Ok(())
        }
    }

    struct TestSimOnlyPlugin;

    impl world::plugin::SimPlugin for TestSimOnlyPlugin {
        fn id(&self) -> PluginId {
            TEST_SIM_ONLY_ID
        }
        fn init(&self, _ctx: &world::plugin::InitCtx<'_>) -> world::Result<Box<dyn world::plugin::PluginState>> {
            Ok(Box::new(DummySimState))
        }
    }

    fn ensure_test_plugins_registered() {
        static INIT: Once = Once::new();
        INIT.call_once(|| {
            register_global_author_plugin(TestAuthorPlugin);
            // Idempotent repeat call must not panic.
            register_global_author_plugin(TestAuthorPlugin);
            world::plugin::register_global_sim_plugin(TestSimOnlyPlugin);
        });
    }

    struct TempEnv {
        root: PathBuf,
        project: PathBuf,
        service: Service,
    }

    impl TempEnv {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let root = std::env::temp_dir().join(format!(
                "pe-author-plugin-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            let root = root.canonicalize().unwrap();
            let project = root.join("game");
            let mut service = Service::local();
            service.actor = "plugintest".into();
            service.scope = Some(root.clone());
            service.state = root.join("state");
            Self {
                root,
                project,
                service,
            }
        }

        fn create_and_open(&self, capabilities: Option<Value>) -> (String, String) {
            let created = self
                .service
                .call(
                    "project.create",
                    json!({
                        "path": self.project,
                        "template": "blank",
                        "id": "plugintest",
                        "requestKey": "create-1"
                    }),
                )
                .unwrap();
            let mut open_args = json!({
                "project": self.project,
                "branch": "main",
                "requestKey": "open-1"
            });
            if let Some(caps) = capabilities {
                open_args["capabilities"] = caps;
            }
            let opened = self.service.call("session.open", open_args).unwrap();
            (
                opened["session"].as_str().unwrap().to_string(),
                created["revision"].as_str().unwrap().to_string(),
            )
        }
    }

    impl Drop for TempEnv {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn registries_reject_collisions_and_invalid_definitions() {
        let mut cmds = CommandRegistry::new();
        let noop: CommandHandler = Arc::new(|_, _| Ok(json!({})));

        // Built-in name collision rejected.
        assert!(
            cmds.register(CommandDef {
                name: "scene.query",
                domain: "scene",
                grant: "read",
                effect: "read",
                signature: "",
                result: "",
                summary: "duplicate builtin",
                handler: noop.clone(),
            })
            .is_err()
        );

        // Edit without grant rejected.
        assert!(
            cmds.register(CommandDef {
                name: "dummy.edit",
                domain: "dummy",
                grant: "",
                effect: "edit",
                signature: "base",
                result: "revision",
                summary: "missing grant",
                handler: noop.clone(),
            })
            .is_err()
        );

        // Valid command + duplicate rejection.
        cmds.register(CommandDef {
            name: "dummy.read",
            domain: "dummy",
            grant: "read",
            effect: "read",
            signature: "",
            result: "",
            summary: "ok",
            handler: noop.clone(),
        })
        .unwrap();
        assert_eq!(cmds.domains(), vec!["dummy"]);
        assert!(
            cmds.register(CommandDef {
                name: "dummy.read",
                domain: "dummy",
                grant: "read",
                effect: "read",
                signature: "",
                result: "",
                summary: "dup",
                handler: noop,
            })
            .is_err()
        );

        let mut schemas = SchemaRegistry::new();
        // Built-in component collision rejected.
        assert!(
            schemas
                .register(SchemaDef {
                    name: "Transform",
                    plugin: "dummy",
                    summary: "collides",
                    schema: json!({"type": "object"}),
                })
                .is_err()
        );
        schemas
            .register(SchemaDef {
                name: "DummyComp",
                plugin: "dummy",
                summary: "dummy component",
                schema: json!({"type": "object"}),
            })
            .unwrap();
        assert_eq!(schemas.names(), vec!["DummyComp"]);
        assert!(
            schemas
                .register(SchemaDef {
                    name: "DummyComp",
                    plugin: "dummy",
                    summary: "dup",
                    schema: json!({"type": "object"}),
                })
                .is_err()
        );
    }

    #[test]
    fn author_plugin_discovery_dispatch_grants_schemas_and_validation() -> Result<()> {
        ensure_test_plugins_registered();

        // 1. Dynamic command discovery: registry::get, search, describe, types.
        let read_cmd = registry::get("testauthor.inspect")?;
        assert_eq!(read_cmd.name, "testauthor.inspect");
        assert_eq!(read_cmd.domain(), "testauthor");
        assert_eq!(read_cmd.grant, "read");

        let edit_cmd = registry::get("testauthor.configure")?;
        assert_eq!(edit_cmd.effect, "edit");
        assert_eq!(edit_cmd.grant, "stage");

        let searched = registry::search(&json!({"query": "testauthor.configure", "kind": "operation"}))?;
        let names: Vec<&str> = searched["matches"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["name"].as_str())
            .collect();
        assert!(names.contains(&"testauthor.configure"), "search missing plugin op: {names:?}");

        let comp_search = registry::search(&json!({"query": "TestAuthorWidget", "kind": "component"}))?;
        let comp_hits: Vec<&str> = comp_search["matches"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["name"].as_str())
            .collect();
        assert!(
            comp_hits.contains(&"component.TestAuthorWidget"),
            "search missing plugin component: {comp_hits:?}"
        );

        let described_cmd = topics::describe("testauthor.configure")?;
        assert_eq!(described_cmd["name"], "testauthor.configure");
        let described_comp = topics::describe("component.TestAuthorWidget")?;
        assert_eq!(described_comp["name"], "component.TestAuthorWidget");
        assert_eq!(described_comp["plugin"], TEST_PLUGIN_ID);

        let decls = registry::types();
        assert!(decls.contains("declare function call(name: \"testauthor.inspect\""));
        assert!(decls.contains("declare function call(name: \"testauthor.configure\""));
        assert!(decls.contains("declare function call(name: \"testauthor.ping\""));

        // 2. Sessionless dispatch + schema.list / schema.describe.
        let env = TempEnv::new();
        let ping = env
            .service
            .call("testauthor.ping", json!({"label": "hello"}))?;
        assert_eq!(ping, json!({"pong": true, "label": "hello"}));

        let schema_list = env.service.call("schema.list", json!({}))?;
        let comps: Vec<&str> = schema_list["components"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(comps.contains(&"Transform"));
        assert!(comps.contains(&"TestAuthorWidget"));

        let schema_desc = env
            .service
            .call("schema.describe", json!({"name": "TestAuthorWidget"}))?;
        assert_eq!(schema_desc["name"], "TestAuthorWidget");
        assert_eq!(schema_desc["plugin"], TEST_PLUGIN_ID);
        assert_eq!(schema_desc["schema"]["properties"]["power"]["type"], "number");

        // 3. Session-scoped read + edit dispatch + dryRun + transactional commit.
        let (sid, head) = env.create_and_open(None);

        let before = env
            .service
            .call("testauthor.inspect", json!({"session": sid}))?;
        assert_eq!(before["enabled"], false);
        assert_eq!(before["revision"], head);

        // dryRun preview does not advance head.
        let dry = env.service.call(
            "testauthor.configure",
            json!({
                "session": sid,
                "base": head,
                "value": {"power": 42.0},
                "dryRun": true
            }),
        )?;
        assert_eq!(dry["dryRun"], true);
        assert_eq!(dry["details"]["config"]["power"], 42.0);

        // Commit valid config.
        let edited = env.service.call(
            "testauthor.configure",
            json!({
                "session": sid,
                "base": head,
                "value": {"power": 42.0},
                "requestKey": "cfg-1"
            }),
        )?;
        let rev2 = edited["revision"].as_str().unwrap().to_string();
        assert_ne!(rev2, head);

        let after = env
            .service
            .call("testauthor.inspect", json!({"session": sid}))?;
        assert_eq!(after["enabled"], true);
        assert_eq!(after["config"]["power"], 42.0);
        assert_eq!(after["revision"], rev2);

        // project.validate passes for valid config.
        let valid_report = env
            .service
            .call("project.validate", json!({"session": sid}))?;
        assert_eq!(valid_report["verdict"], "pass");

        // Invalid config rejected transactionally by edit via AuthorPlugin::validate_project.
        let bad_edit = env.service.call(
            "testauthor.configure",
            json!({
                "session": sid,
                "base": rev2,
                "value": {"power": -5.0},
                "requestKey": "cfg-bad"
            }),
        );
        let bad_msg = error::message("testauthor.configure", &bad_edit.unwrap_err());
        assert_eq!(bad_msg["code"], "validation_failed");
        assert_eq!(bad_msg["issues"][0]["rule"], "testauthor.power_range");

        // Toolset & MCP discovery surface dynamic plugin domain.
        let toolsets = env
            .service
            .call("toolset.list", json!({"session": sid}))?;
        assert!(
            toolsets["domains"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["domain"] == "testauthor" && d["count"] == 3),
            "toolset.list missing testauthor domain: {toolsets}"
        );
        env.service.call(
            "toolset.load",
            json!({"session": sid, "domains": ["testauthor"], "requestKey": "ts-load-1"}),
        )?;
        let mut bridge = Bridge::new(
            Client {
                service: env.service.clone(),
                socket: None,
            },
            vec![],
            true,
            Some(&sid),
        );
        let listed = bridge
            .reply(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}))
            .unwrap();
        let mcp_tools: Vec<&str> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(mcp_tools.contains(&"testauthor_inspect"));
        assert!(mcp_tools.contains(&"testauthor_configure"));

        // 4. Grant enforcement: read-only session cannot invoke stage/edit plugin command.
        let ro_opened = env.service.call(
            "session.open",
            json!({
                "project": env.project,
                "capabilities": ["read"],
                "requestKey": "open-ro"
            }),
        )?;
        let ro_sid = ro_opened["session"].as_str().unwrap();
        let ro_head = ro_opened["revision"].as_str().unwrap();

        // Read command succeeds on read-only session.
        let ro_read = env
            .service
            .call("testauthor.inspect", json!({"session": ro_sid}))?;
        assert_eq!(ro_read["enabled"], true);

        // Edit command fails with capability_denied.
        let denied = env.service.call(
            "testauthor.configure",
            json!({
                "session": ro_sid,
                "base": ro_head,
                "value": {"power": 10.0},
                "requestKey": "ro-deny-1"
            }),
        );
        let denied_msg = error::message("testauthor.configure", &denied.unwrap_err());
        assert_eq!(denied_msg["code"], "capability_denied");
        assert_eq!(denied_msg["capability"], "stage");

        // 5. project.validate surfaces AuthorPlugin::validate_project issues for active plugins.
        let invalid_env = TempEnv::new();
        let mut invalid_proj = project::template("blank")?;
        invalid_proj
            .game
            .plugin_configs
            .insert(TEST_PLUGIN_ID.to_string(), json!({"power": -9.0}));
        project::write(&invalid_env.project, &invalid_proj)?;
        let invalid_open = invalid_env.service.call(
            "session.open",
            json!({
                "project": invalid_env.project,
                "branch": "main",
                "requestKey": "open-invalid"
            }),
        )?;
        let invalid_sid = invalid_open["session"].as_str().unwrap();
        let validation = invalid_env
            .service
            .call("project.validate", json!({"session": invalid_sid}))?;
        assert_eq!(validation["verdict"], "fail");
        assert!(
            validation["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["rule"] == "testauthor.power_range"),
            "expected plugin validation issue, got: {validation}"
        );

        // 6. Cook hook mutates active plugin config cleanly.
        let mut cooked_proj = project::template("blank")?;
        cooked_proj
            .game
            .plugin_configs
            .insert(TEST_PLUGIN_ID.to_string(), json!({"power": 12.0}));
        global_author_registry().cook_project(&env.project, &mut cooked_proj)?;
        assert_eq!(
            cooked_proj.game.plugin_configs[TEST_PLUGIN_ID]["cooked"],
            json!(true)
        );

        // 7. AuthorPlugin::patch_op routes plugin-owned ops inside `scene.patch`.
        let mut patched_proj = project::template("blank")?;
        let patch_res = crate::author::patch(
            &mut patched_proj,
            "scene.patch",
            &json!({
                "ops": [
                    {"op": "testauthor.setPower", "power": 77.5}
                ]
            }),
        )?;
        assert_eq!(patch_res["applied"], 1);
        assert_eq!(
            patched_proj.game.plugin_configs[TEST_PLUGIN_ID],
            json!({"power": 77.5})
        );
        crate::author::patch(
            &mut patched_proj,
            "scene.patch",
            &json!({"ops": [{"op": "testauthor.clear"}]}),
        )?;
        assert!(!patched_proj.game.plugin_configs.contains_key(TEST_PLUGIN_ID));
        let bad_patch = crate::author::patch(
            &mut patched_proj,
            "scene.patch",
            &json!({"ops": [{"op": "testauthor.setPower", "power": -1.0}]}),
        );
        assert!(bad_patch.is_err());
        let unknown_patch = crate::author::patch(
            &mut patched_proj,
            "scene.patch",
            &json!({"ops": [{"op": "nonexistent.op"}]}),
        );
        assert!(unknown_patch.is_err());

        Ok(())
    }

    #[test]
    fn kit_requires_plugins_seam_enforces_compiled_and_enabled_plugins() -> Result<()> {
        ensure_test_plugins_registered();

        let root = Path::new(".");
        let base_manifest = |extra: Value| {
            let mut m = json!({
                "id": "seam.demo",
                "version": "1.0.0",
                "engineApi": world::ENGINE_API,
                "license": "MIT",
                "targets": ["headless", "web"],
                "permissions": ["scene.read"]
            });
            if let Some(obj) = extra.as_object() {
                for (k, v) in obj {
                    m[k] = v.clone();
                }
            }
            m
        };

        // Legacy "plugin" key must still be rejected.
        let mut p = project::template("blank")?;
        let err = kit::edit(
            root,
            &mut p,
            "kit.apply",
            &json!({"manifest": base_manifest(json!({"plugin": {"wat": ""}}))}),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("unsupported kit extension plugin"),
            "unexpected error: {err:#}"
        );

        // Invalid plugin ID in requiresPlugins is rejected.
        let err = kit::edit(
            root,
            &mut p,
            "kit.apply",
            &json!({"manifest": base_manifest(json!({"requiresPlugins": ["../evil"]}))}),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("invalid required plugin ID"),
            "unexpected error: {err:#}"
        );

        // Uncompiled plugin is rejected with a clear error.
        let err = kit::edit(
            root,
            &mut p,
            "kit.apply",
            &json!({"manifest": base_manifest(json!({"requiresPlugins": ["missing_plugin"]}))}),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("missing_plugin") && err.to_string().contains("not linked"),
            "unexpected error: {err:#}"
        );

        // Compiled AuthorPlugin that is NOT enabled in game.plugin_configs is rejected.
        let err = kit::edit(
            root,
            &mut p,
            "kit.apply",
            &json!({"manifest": base_manifest(json!({"requiresPlugins": [TEST_PLUGIN_ID]}))}),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains(TEST_PLUGIN_ID) && err.to_string().contains("pluginConfigs"),
            "unexpected error: {err:#}"
        );

        // Compiled AuthorPlugin AND SimPlugin-only plugin both succeed once enabled in game.plugin_configs.
        p.game
            .plugin_configs
            .insert(TEST_PLUGIN_ID.to_string(), json!({"power": 5.0}));
        p.game
            .plugin_configs
            .insert(TEST_SIM_ONLY_ID.to_string(), json!({}));
        let receipt = kit::edit(
            root,
            &mut p,
            "kit.apply",
            &json!({"manifest": base_manifest(json!({"requiresPlugins": [TEST_PLUGIN_ID, TEST_SIM_ONLY_ID]}))}),
        )?;
        assert_eq!(receipt["id"], "seam.demo");
        assert_eq!(receipt["version"], "1.0.0");

        // Disabling a required plugin afterward fails kit::validate.
        p.game
            .plugin_configs
            .insert(TEST_PLUGIN_ID.to_string(), json!({"enabled": false}));
        let val_err = kit::validate(&p).unwrap_err();
        assert!(
            val_err.to_string().contains(TEST_PLUGIN_ID),
            "unexpected validate error: {val_err:#}"
        );

        Ok(())
    }
}
