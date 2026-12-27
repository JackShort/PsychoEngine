//! Monolithic custom target builder (`pe build --custom` / `pe build.custom`).
//!
//! Generates a self-contained Cargo assembly crate referencing the local PsychoEngine
//! workspace crates and ONLY the compiled first-party & third-party Tier 1 plugins a
//! game actually uses, eliminating unused plugin code from exported `web` / `desktop`
//! players and enabling zero-fork linking of third-party Rust plugin crates.

use anyhow::{Context, Result, bail, ensure};
use engine::{
    pack,
    plugin::is_plugin_enabled,
    project,
    registry::read_file,
};
use serde::Serialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf, is_separator},
    process::Command,
    time::Instant,
};

/// Schema version for emitted `custom-build.json` manifests.
pub const MANIFEST_SCHEMA: u32 = 1;

/// Usage text for `pe build --custom --help` / `pe build.custom --help`.
pub const HELP: &str = r#"pe build --custom — monolithic custom target builder

Usage:
  pe build --custom [PROJECT_DIR] --target <web|desktop|pe> --output <DIR> [OPTIONS]
  pe build.custom [JSON | --args FILE | - | PROJECT_DIR] [OPTIONS]

Options:
  --target <web|desktop|pe>     Target assembly crate to generate (required)
  --output <DIR>                Destination directory for the generated crate (required)
  --project <DIR>               Project directory containing game.json (defaults to '.' if present)
  --plugins <id1,id2,...>       Explicit first-party plugin IDs (overrides game.json auto-detection)
  --all-plugins                 Include every target-supported first-party plugin
  --no-plugins                  Include zero first-party plugins (minimal core target)
  --add-plugin <crate>=<path>   Link a third-party Tier 1 Rust plugin crate (repeatable)
  --compile                     Invoke cargo build on the generated custom target crate
                                PE_WEB_THREADS=1 also emits client-threaded/ for web
  --release                     Use shipping profile (--profile web for web, --release for native)
  --speed                       Build all of a web player for speed. It gets about 1.6 MB larger to download
  --offline                     Pass --offline / CARGO_NET_OFFLINE=true when compiling
  --force                       Allow overwriting an existing non-empty output directory
  --engine-root <DIR>           Override PsychoEngine source checkout path
  --target-dir <DIR>            Override Cargo target directory when --compile is set
  --pretty                      Pretty-print JSON output
"#;

/// Target assembly archetype emitted by `pe build --custom`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildTarget {
    /// Browser WebAssembly library (`cdylib` + `rlib`, `render` + `world`, zero `engine`/`author`).
    Web,
    /// The desktop player (`desktop` + `render` + `world`, zero `engine`/`author`).
    Desktop,
    /// Headless authoring CLI executable (`engine` + `world/compiler`, zero `wgpu`/`render`).
    Pe,
}

impl BuildTarget {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "web" => Ok(Self::Web),
            "desktop" => Ok(Self::Desktop),
            "pe" => Ok(Self::Pe),
            other => bail!("unsupported custom build target {other:?}; choose web, desktop, or pe"),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Desktop => "desktop",
            Self::Pe => "pe",
        }
    }

    pub const fn entry_rel_path(self) -> &'static str {
        match self {
            Self::Web => "src/lib.rs",
            Self::Desktop | Self::Pe => "src/main.rs",
        }
    }
}

/// Static catalog descriptor for a first-party Tier 1 plugin crate shipped in `plugins/*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PluginCatalogEntry {
    pub id: &'static str,
    pub aliases: &'static [&'static str],
    pub crate_name: &'static str,
    pub rust_ident: &'static str,
    pub rel_path: &'static str,
    pub supports_render: bool,
    pub supports_author: bool,
    pub required_deps: &'static [&'static str],
    pub optional_deps: &'static [&'static str],
}

impl PluginCatalogEntry {
    pub const fn supports_target(&self, target: BuildTarget) -> bool {
        match target {
            BuildTarget::Web | BuildTarget::Desktop => self.supports_render,
            BuildTarget::Pe => self.supports_author,
        }
    }

    pub const fn target_features(&self, target: BuildTarget) -> &'static [&'static str] {
        match target {
            BuildTarget::Web | BuildTarget::Desktop => {
                if self.supports_render {
                    &["render"]
                } else {
                    &[]
                }
            }
            BuildTarget::Pe => {
                if self.supports_author {
                    &["author"]
                } else {
                    &[]
                }
            }
        }
    }
}

/// Shipped first-party Tier 1 plugin catalog.
///
/// Author-only Group B plugins can be registered directly in this table with
/// `supports_render: false, supports_author: true` once their workspace crates are wired.
pub const PLUGIN_CATALOG: &[PluginCatalogEntry] = &[
    PluginCatalogEntry {
        id: "ocean",
        aliases: &[],
        crate_name: "pe-ocean",
        rust_ident: "pe_ocean",
        rel_path: "plugins/ocean",
        supports_render: true,
        supports_author: true,
        required_deps: &[],
        optional_deps: &["atmosphere"],
    },
    PluginCatalogEntry {
        id: "atmosphere",
        aliases: &[],
        crate_name: "pe-atmosphere",
        rust_ident: "pe_atmosphere",
        rel_path: "plugins/atmosphere",
        supports_render: true,
        supports_author: true,
        required_deps: &[],
        optional_deps: &[],
    },
    PluginCatalogEntry {
        id: "vfx",
        aliases: &[],
        crate_name: "pe-vfx",
        rust_ident: "pe_vfx",
        rel_path: "plugins/vfx",
        supports_render: true,
        supports_author: true,
        required_deps: &[],
        optional_deps: &["atmosphere", "ocean"],
    },
    PluginCatalogEntry {
        id: "cloth",
        aliases: &[],
        crate_name: "pe-cloth",
        rust_ident: "pe_cloth",
        rel_path: "plugins/cloth",
        supports_render: true,
        supports_author: true,
        required_deps: &[],
        optional_deps: &["atmosphere", "character-animation"],
    },
    PluginCatalogEntry {
        id: "fluids",
        aliases: &[],
        crate_name: "pe-fluids",
        rust_ident: "pe_fluids",
        rel_path: "plugins/fluids",
        supports_render: true,
        supports_author: true,
        required_deps: &[],
        optional_deps: &["atmosphere", "ocean"],
    },
    PluginCatalogEntry {
        id: "vegetation",
        aliases: &[],
        crate_name: "pe-vegetation",
        rust_ident: "pe_vegetation",
        rel_path: "plugins/vegetation",
        supports_render: true,
        supports_author: true,
        required_deps: &[],
        optional_deps: &["atmosphere", "ocean"],
    },
    PluginCatalogEntry {
        id: "audio",
        aliases: &[],
        crate_name: "pe-audio",
        rust_ident: "pe_audio",
        rel_path: "plugins/audio",
        supports_render: true,
        supports_author: true,
        required_deps: &[],
        optional_deps: &["atmosphere", "ocean"],
    },
    PluginCatalogEntry {
        id: "character-animation",
        aliases: &["animation"],
        crate_name: "pe-animation",
        rust_ident: "pe_animation",
        rel_path: "plugins/character-animation",
        supports_render: true,
        supports_author: true,
        required_deps: &[],
        optional_deps: &[],
    },
    PluginCatalogEntry {
        id: "vehicles",
        aliases: &[],
        crate_name: "pe-vehicles",
        rust_ident: "pe_vehicles",
        rel_path: "plugins/vehicles",
        supports_render: true,
        supports_author: true,
        required_deps: &[],
        optional_deps: &["atmosphere", "ocean"],
    },
    PluginCatalogEntry {
        id: "destruction",
        aliases: &[],
        crate_name: "pe-destruction",
        rust_ident: "pe_destruction",
        rel_path: "plugins/destruction",
        supports_render: true,
        supports_author: true,
        required_deps: &[],
        optional_deps: &["atmosphere", "ocean"],
    },
    PluginCatalogEntry {
        id: "crowds",
        aliases: &[],
        crate_name: "pe-crowds",
        rust_ident: "pe_crowds",
        rel_path: "plugins/crowds",
        supports_render: true,
        supports_author: true,
        required_deps: &[],
        optional_deps: &["ocean", "atmosphere", "character-animation"],
    },
    PluginCatalogEntry {
        id: "network",
        aliases: &[],
        crate_name: "pe-network",
        rust_ident: "pe_network",
        rel_path: "plugins/network",
        supports_render: false,
        supports_author: true,
        required_deps: &[],
        optional_deps: &[],
    },
    PluginCatalogEntry {
        id: "cinema",
        aliases: &[],
        crate_name: "pe-cinema",
        rust_ident: "pe_cinema",
        rel_path: "plugins/cinema",
        supports_render: false,
        supports_author: true,
        required_deps: &[],
        optional_deps: &[],
    },
    PluginCatalogEntry {
        id: "navigation",
        aliases: &[],
        crate_name: "pe-navigation",
        rust_ident: "pe_navigation",
        rel_path: "plugins/navigation",
        supports_render: true,
        supports_author: true,
        required_deps: &[],
        optional_deps: &["ocean"],
    },
    PluginCatalogEntry {
        id: "npc",
        aliases: &[],
        crate_name: "pe-npc",
        rust_ident: "pe_npc",
        rel_path: "plugins/npc",
        supports_render: true,
        supports_author: true,
        required_deps: &[],
        optional_deps: &["navigation"],
    },
    PluginCatalogEntry {
        id: "pcg",
        aliases: &[],
        crate_name: "pe-pcg",
        rust_ident: "pe_pcg",
        rel_path: "plugins/pcg",
        supports_render: false,
        supports_author: true,
        required_deps: &[],
        optional_deps: &[],
    },
    PluginCatalogEntry {
        id: "ui",
        aliases: &[],
        crate_name: "pe-ui",
        rust_ident: "pe_ui",
        rel_path: "plugins/ui",
        supports_render: true,
        supports_author: true,
        required_deps: &[],
        optional_deps: &[],
    },
    PluginCatalogEntry {
        id: "importers",
        aliases: &[],
        crate_name: "pe-importers",
        rust_ident: "pe_importers",
        rel_path: "plugins/importers",
        supports_render: false,
        supports_author: true,
        required_deps: &[],
        optional_deps: &[],
    },
    PluginCatalogEntry {
        id: "modeler",
        aliases: &[],
        crate_name: "pe-modeler",
        rust_ident: "pe_modeler",
        rel_path: "plugins/modeler",
        supports_render: false,
        supports_author: true,
        required_deps: &["importers", "pcg"],
        optional_deps: &[],
    },
    PluginCatalogEntry {
        id: "fluid-studio",
        aliases: &[],
        crate_name: "pe-fluid-studio",
        rust_ident: "pe_fluid_studio",
        rel_path: "plugins/fluid-studio",
        supports_render: false,
        supports_author: true,
        required_deps: &[],
        optional_deps: &[],
    },
    PluginCatalogEntry {
        id: "light-baker",
        aliases: &[],
        crate_name: "pe-light-baker",
        rust_ident: "pe_light_baker",
        rel_path: "plugins/light-baker",
        supports_render: false,
        supports_author: true,
        required_deps: &[],
        optional_deps: &[],
    },
    PluginCatalogEntry {
        id: "terrain",
        aliases: &["mesh-terrain"],
        crate_name: "pe-terrain",
        rust_ident: "pe_terrain",
        rel_path: "plugins/terrain",
        supports_render: false,
        supports_author: true,
        required_deps: &[],
        optional_deps: &["pcg", "navigation", "ocean"],
    },
];

/// Look up a first-party plugin entry by canonical ID or alias.
pub fn lookup_catalog(id: &str) -> Option<&'static PluginCatalogEntry> {
    let trimmed = id.trim();
    PLUGIN_CATALOG
        .iter()
        .find(|entry| entry.id == trimmed || entry.aliases.contains(&trimmed))
}

fn known_plugin_ids_display() -> String {
    PLUGIN_CATALOG
        .iter()
        .map(|entry| entry.id)
        .collect::<Vec<_>>()
        .join(", ")
}

/// First-party plugin selection mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginSelection {
    Auto,
    Explicit(Vec<String>),
    All,
    None,
}

impl PluginSelection {
    const fn mode_name(&self) -> &'static str {
        match self {
            Self::Auto => "project",
            Self::Explicit(_) => "explicit",
            Self::All => "all",
            Self::None => "none",
        }
    }
}

/// Raw `--add-plugin <crate>=<path>` specification before filesystem validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThirdPartyPluginSpec {
    pub crate_name: String,
    pub path: PathBuf,
}

/// Validated, canonicalized third-party Rust plugin crate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedThirdPartyPlugin {
    pub name: String,
    pub package_name: String,
    pub rust_ident: String,
    pub path: PathBuf,
    pub supports_render: bool,
    pub supports_author: bool,
}

impl ResolvedThirdPartyPlugin {
    fn target_features(&self, target: BuildTarget) -> &'static [&'static str] {
        match target {
            BuildTarget::Web | BuildTarget::Desktop => {
                if self.supports_render {
                    &["render"]
                } else {
                    &[]
                }
            }
            BuildTarget::Pe => {
                if self.supports_author {
                    &["author"]
                } else {
                    &[]
                }
            }
        }
    }
}

/// Complete validated request for `pe build --custom`.
#[derive(Clone, Debug)]
pub struct CustomBuildRequest {
    pub project: Option<PathBuf>,
    pub target: BuildTarget,
    pub output: PathBuf,
    pub selection: PluginSelection,
    pub add_plugins: Vec<ThirdPartyPluginSpec>,
    pub compile: bool,
    pub release: bool,
    /// Whether every part of a web player is built for speed, and not only what runs in every frame.
    pub speed: bool,
    pub force: bool,
    pub offline: bool,
    pub engine_root: Option<PathBuf>,
    pub target_dir: Option<PathBuf>,
}

/// Structured manifest written to `<output>/custom-build.json`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CustomBuildManifest {
    schema: u32,
    engine_version: String,
    engine_api: u32,
    target: String,
    package_name: String,
    crate_ident: String,
    engine_root: String,
    project_id: Option<String>,
    project_path: Option<String>,
    selection_mode: String,
    first_party_plugins: Vec<ManifestFirstPartyPlugin>,
    third_party_plugins: Vec<ManifestThirdPartyPlugin>,
    lockfile_copied: bool,
    files: BTreeMap<String, String>,
    warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFirstPartyPlugin {
    id: String,
    crate_name: String,
    rust_ident: String,
    path: String,
    features: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestThirdPartyPlugin {
    name: String,
    package_name: String,
    rust_ident: String,
    path: String,
    features: Vec<String>,
}

/// Returns `true` when `raw` CLI arguments invoke `pe build --custom` or `pe build.custom`.
pub fn is_invocation(raw: &[String]) -> bool {
    let mut i = 0;
    while i < raw.len() {
        match raw[i].as_str() {
            "--pretty" | "--json" => i += 1,
            "build.custom" => return true,
            "build" => {
                return raw[i + 1..]
                    .iter()
                    .any(|arg| arg == "--custom" || arg == "--custom=true");
            }
            _ => return false,
        }
    }
    false
}

/// Parse CLI arguments and execute `pe build --custom` / `pe build.custom`.
pub fn execute_cli(raw: &[String], pretty: &mut bool) -> Result<Option<Value>> {
    if raw.iter().any(|a| matches!(a.as_str(), "--pretty")) {
        *pretty = true;
    }
    if raw.iter().any(|a| matches!(a.as_str(), "-h" | "--help")) {
        print!("{HELP}");
        return Ok(None);
    }
    let request = parse_cli_args(raw)?;
    Ok(Some(run(request)?))
}

#[derive(Default)]
struct RawOptions {
    project: Option<PathBuf>,
    target: Option<String>,
    output: Option<PathBuf>,
    explicit_plugins: Option<Vec<String>>,
    all_plugins: bool,
    no_plugins: bool,
    add_plugins: Vec<ThirdPartyPluginSpec>,
    compile: bool,
    release: bool,
    speed: bool,
    force: bool,
    offline: bool,
    engine_root: Option<PathBuf>,
    target_dir: Option<PathBuf>,
}

fn parse_bool_text(flag: &str, text: &str) -> Result<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        other => bail!("expected boolean for --{flag}, got {other:?}"),
    }
}

fn parse_plugin_list(raw: &str) -> Result<Vec<String>> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        ensure!(
            !trimmed.is_empty(),
            "empty plugin ID in --plugins list {raw:?}"
        );
        out.push(trimmed.to_owned());
    }
    Ok(out)
}

fn parse_add_plugin_spec(spec: &str) -> Result<ThirdPartyPluginSpec> {
    let (name, path) = spec
        .split_once('=')
        .with_context(|| format!("--add-plugin expects <crate-name>=<path>, got {spec:?}"))?;
    let crate_name = name.trim();
    let raw_path = path.trim();
    ensure!(
        !crate_name.is_empty() && !raw_path.is_empty(),
        "--add-plugin expects non-empty <crate-name>=<path>, got {spec:?}"
    );
    Ok(ThirdPartyPluginSpec {
        crate_name: crate_name.to_owned(),
        path: PathBuf::from(raw_path),
    })
}

fn apply_json_object(opts: &mut RawOptions, obj: &Map<String, Value>) -> Result<()> {
    for (key, value) in obj {
        match key.as_str() {
            "socket" | "session" => {
                bail!("build.custom requires a direct local CLI without --socket or --session");
            }
            "project" => {
                let s = value
                    .as_str()
                    .context("expected string for 'project'")?;
                ensure!(opts.project.is_none(), "duplicate project argument");
                opts.project = Some(PathBuf::from(s));
            }
            "target" => {
                let s = value
                    .as_str()
                    .context("expected string for 'target'")?;
                opts.target = Some(s.to_owned());
            }
            "output" => {
                let s = value
                    .as_str()
                    .context("expected string for 'output'")?;
                opts.output = Some(PathBuf::from(s));
            }
            "plugins" => match value {
                Value::String(s) => {
                    let list = parse_plugin_list(s)?;
                    opts.explicit_plugins
                        .get_or_insert_with(Vec::new)
                        .extend(list);
                }
                Value::Array(items) => {
                    let dest = opts.explicit_plugins.get_or_insert_with(Vec::new);
                    for item in items {
                        let s = item
                            .as_str()
                            .context("expected string element in 'plugins'")?;
                        ensure!(!s.trim().is_empty(), "empty plugin ID in 'plugins'");
                        dest.push(s.trim().to_owned());
                    }
                }
                _ => bail!("expected string or string array for 'plugins'"),
            },
            "allPlugins" | "all_plugins" => {
                opts.all_plugins = value
                    .as_bool()
                    .context("expected boolean for 'allPlugins'")?;
            }
            "noPlugins" | "no_plugins" => {
                opts.no_plugins = value
                    .as_bool()
                    .context("expected boolean for 'noPlugins'")?;
            }
            "addPlugin" | "add_plugin" => {
                let s = value
                    .as_str()
                    .context("expected string '<crate>=<path>' for 'addPlugin'")?;
                opts.add_plugins.push(parse_add_plugin_spec(s)?);
            }
            "addPlugins" | "add_plugins" => match value {
                Value::Array(items) => {
                    for item in items {
                        if let Some(s) = item.as_str() {
                            opts.add_plugins.push(parse_add_plugin_spec(s)?);
                        } else if let Some(map) = item.as_object() {
                            let name = map
                                .get("name")
                                .or_else(|| map.get("crate"))
                                .or_else(|| map.get("crateName"))
                                .and_then(Value::as_str)
                                .context("addPlugins object requires string 'name'")?;
                            let path = map
                                .get("path")
                                .and_then(Value::as_str)
                                .context("addPlugins object requires string 'path'")?;
                            opts.add_plugins.push(ThirdPartyPluginSpec {
                                crate_name: name.trim().to_owned(),
                                path: PathBuf::from(path.trim()),
                            });
                        } else {
                            bail!("expected '<crate>=<path>' string or object in 'addPlugins'");
                        }
                    }
                }
                Value::Object(map) => {
                    for (name, path_val) in map {
                        let path = path_val
                            .as_str()
                            .with_context(|| format!("expected path string for addPlugins.{name}"))?;
                        opts.add_plugins.push(ThirdPartyPluginSpec {
                            crate_name: name.trim().to_owned(),
                            path: PathBuf::from(path.trim()),
                        });
                    }
                }
                _ => bail!("expected array or object for 'addPlugins'"),
            },
            "compile" => {
                opts.compile = value
                    .as_bool()
                    .context("expected boolean for 'compile'")?;
            }
            "release" => {
                opts.release = value
                    .as_bool()
                    .context("expected boolean for 'release'")?;
            }
            "speed" => {
                opts.speed = value
                    .as_bool()
                    .context("expected boolean for 'speed'")?;
            }
            "force" => {
                opts.force = value
                    .as_bool()
                    .context("expected boolean for 'force'")?;
            }
            "offline" => {
                opts.offline = value
                    .as_bool()
                    .context("expected boolean for 'offline'")?;
            }
            "engineRoot" | "engine_root" => {
                let s = value
                    .as_str()
                    .context("expected string for 'engineRoot'")?;
                opts.engine_root = Some(PathBuf::from(s));
            }
            "targetDir" | "target_dir" => {
                let s = value
                    .as_str()
                    .context("expected string for 'targetDir'")?;
                opts.target_dir = Some(PathBuf::from(s));
            }
            "custom" => {
                let b = value
                    .as_bool()
                    .context("expected boolean for 'custom'")?;
                ensure!(b, "expected custom=true");
            }
            other => bail!("unknown build.custom argument {other:?}"),
        }
    }
    Ok(())
}

fn parse_cli_args(raw: &[String]) -> Result<CustomBuildRequest> {
    let mut opts = RawOptions::default();
    let mut iter = raw.iter().peekable();
    let mut consumed_command = false;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--pretty" | "--json" => continue,
            "build" | "build.custom" if !consumed_command => {
                consumed_command = true;
                continue;
            }
            _ => {}
        }

        if let Some(flag) = arg.strip_prefix("--") {
            let (name, inline_val) = match flag.split_once('=') {
                Some((k, v)) => (k, Some(v)),
                None => (flag, None),
            };
            let take_value = |iter: &mut std::iter::Peekable<std::slice::Iter<'_, String>>| -> Result<String> {
                if let Some(v) = inline_val {
                    Ok(v.to_owned())
                } else {
                    iter.next()
                        .cloned()
                        .with_context(|| format!("missing value for --{name}"))
                }
            };
            let take_bool = |iter: &mut std::iter::Peekable<std::slice::Iter<'_, String>>| -> Result<bool> {
                if let Some(v) = inline_val {
                    parse_bool_text(name, v)
                } else if iter
                    .peek()
                    .is_some_and(|n| matches!(n.as_str(), "true" | "false"))
                {
                    let next = iter.next().unwrap();
                    parse_bool_text(name, next)
                } else {
                    Ok(true)
                }
            };

            match name {
                "socket" | "session" => {
                    bail!("build.custom requires a direct local CLI without --socket or --session");
                }
                "custom" => {
                    let b = take_bool(&mut iter)?;
                    ensure!(b, "--custom cannot be false");
                }
                "target" => opts.target = Some(take_value(&mut iter)?),
                "output" => opts.output = Some(PathBuf::from(take_value(&mut iter)?)),
                "project" => {
                    ensure!(opts.project.is_none(), "duplicate project directory argument");
                    opts.project = Some(PathBuf::from(take_value(&mut iter)?));
                }
                "plugins" => {
                    let list = parse_plugin_list(&take_value(&mut iter)?)?;
                    opts.explicit_plugins
                        .get_or_insert_with(Vec::new)
                        .extend(list);
                }
                "all-plugins" | "allPlugins" => opts.all_plugins = take_bool(&mut iter)?,
                "no-plugins" | "noPlugins" => opts.no_plugins = take_bool(&mut iter)?,
                "add-plugin" | "addPlugin" => {
                    opts.add_plugins
                        .push(parse_add_plugin_spec(&take_value(&mut iter)?)?);
                }
                "compile" => opts.compile = take_bool(&mut iter)?,
                "release" => opts.release = take_bool(&mut iter)?,
                "speed" => opts.speed = take_bool(&mut iter)?,
                "force" => opts.force = take_bool(&mut iter)?,
                "offline" => opts.offline = take_bool(&mut iter)?,
                "engine-root" | "engineRoot" => {
                    opts.engine_root = Some(PathBuf::from(take_value(&mut iter)?));
                }
                "target-dir" | "targetDir" => {
                    opts.target_dir = Some(PathBuf::from(take_value(&mut iter)?));
                }
                "args" => {
                    let src = take_value(&mut iter)?;
                    let text = read_file("build.custom", &src)?;
                    let val: Value =
                        serde_json::from_str(&text).context("invalid JSON in --args")?;
                    let obj = val
                        .as_object()
                        .context("expected JSON object for --args")?;
                    apply_json_object(&mut opts, obj)?;
                }
                other => bail!("unknown flag --{other} for pe build --custom"),
            }
        } else if arg == "-o" {
            let val = iter
                .next()
                .cloned()
                .context("missing value for -o")?;
            opts.output = Some(PathBuf::from(val));
        } else if arg.starts_with('{') || arg == "-" {
            let text = if arg == "-" {
                read_file("build.custom", "-")?
            } else {
                arg.clone()
            };
            let val: Value =
                serde_json::from_str(&text).context("invalid JSON arguments for build.custom")?;
            let obj = val
                .as_object()
                .context("expected JSON object for build.custom arguments")?;
            apply_json_object(&mut opts, obj)?;
        } else if arg.starts_with('-') {
            bail!("unknown option {arg:?} for pe build --custom");
        } else {
            ensure!(
                opts.project.is_none(),
                "unexpected extra positional argument {arg:?}"
            );
            opts.project = Some(PathBuf::from(arg));
        }
    }

    let selection_count = usize::from(opts.explicit_plugins.is_some())
        + usize::from(opts.all_plugins)
        + usize::from(opts.no_plugins);
    ensure!(
        selection_count <= 1,
        "choose at most one of --plugins, --all-plugins, or --no-plugins"
    );

    let selection = if let Some(list) = opts.explicit_plugins {
        PluginSelection::Explicit(list)
    } else if opts.all_plugins {
        PluginSelection::All
    } else if opts.no_plugins {
        PluginSelection::None
    } else {
        PluginSelection::Auto
    };

    let target = BuildTarget::parse(
        opts.target
            .as_deref()
            .context("missing required --target <web|desktop|pe>")?,
    )?;
    let output = opts.output.context("missing required --output <DIR>")?;

    Ok(CustomBuildRequest {
        project: opts.project,
        target,
        output,
        selection,
        add_plugins: opts.add_plugins,
        compile: opts.compile,
        release: opts.release,
        speed: opts.speed,
        force: opts.force,
        offline: opts.offline,
        engine_root: opts.engine_root,
        target_dir: opts.target_dir,
    })
}

const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
    "extern", "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod",
    "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait",
    "true", "type", "unsafe", "use", "where", "while", "abstract", "become", "box", "do", "final",
    "macro", "override", "priv", "try", "typeof", "unsized", "virtual", "yield",
];

const RESERVED_DEP_IDENTS: &[&str] = &[
    "world",
    "render",
    "art",
    "interface",
    "engine",
    "pe_macros",
    "wasm_bindgen",
    "serde",
    "serde_json",
    "anyhow",
];

/// Validate Cargo crate/dependency name syntax and return its Rust crate identifier.
pub fn validate_crate_name(name: &str) -> Result<String> {
    ensure!(
        !name.is_empty() && name.len() <= 64,
        "invalid crate name {name:?}: must be 1..=64 ASCII characters"
    );
    let mut chars = name.chars();
    let first = chars.next().unwrap();
    ensure!(
        first.is_ascii_alphabetic() || first == '_',
        "invalid crate name {name:?}: must start with an ASCII letter or '_'"
    );
    ensure!(
        name != "_" && !name.ends_with('-') && !name.contains("--"),
        "invalid crate name {name:?}"
    );
    ensure!(
        name.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
        "invalid crate name {name:?}: only ASCII letters, digits, '_' and '-' are allowed"
    );
    let ident = name.replace('-', "_");
    ensure!(
        !RUST_KEYWORDS.contains(&ident.as_str()),
        "invalid crate name {name:?}: {ident:?} is a Rust keyword"
    );
    ensure!(
        !RESERVED_DEP_IDENTS.contains(&ident.as_str()),
        "crate name {name:?} collides with a reserved core dependency"
    );
    Ok(ident)
}

/// Reject path traversal (`..`), null bytes, and validate that the path holds a Cargo package manifest.
fn validate_external_plugin(spec: &ThirdPartyPluginSpec) -> Result<ResolvedThirdPartyPlugin> {
    let rust_ident = validate_crate_name(&spec.crate_name)?;
    let raw_str = spec.path.to_string_lossy();
    ensure!(
        !raw_str.is_empty() && !raw_str.contains('\0'),
        "invalid plugin path for {}: path must be non-empty without NUL bytes",
        spec.crate_name
    );
    ensure!(
        // Read from the text, since a Windows path that starts with `\\?\` has no
        // parent components: there `..` counts as an ordinary name.
        !raw_str.split(is_separator).any(|part| part == ".."),
        "path traversal ('..') is not allowed in --add-plugin path for {}: {}",
        spec.crate_name,
        spec.path.display()
    );

    let meta = fs::metadata(&spec.path).with_context(|| {
        format!(
            "third-party plugin directory for {} does not exist: {}",
            spec.crate_name,
            spec.path.display()
        )
    })?;
    ensure!(
        meta.is_dir(),
        "third-party plugin path for {} must be a directory: {}",
        spec.crate_name,
        spec.path.display()
    );
    let canon = project::canonical(&spec.path).with_context(|| {
        format!(
            "failed to canonicalize third-party plugin path {}",
            spec.path.display()
        )
    })?;
    let manifest_path = canon.join("Cargo.toml");
    let manifest_meta = fs::metadata(&manifest_path).with_context(|| {
        format!(
            "third-party plugin {} is missing Cargo.toml at {}",
            spec.crate_name,
            manifest_path.display()
        )
    })?;
    ensure!(
        manifest_meta.is_file(),
        "expected regular Cargo.toml file at {}",
        manifest_path.display()
    );

    let manifest_text = fs::read_to_string(&manifest_path)
        .with_context(|| format!("failed to read {}", manifest_path.display()))?;
    let parsed = inspect_cargo_manifest(&manifest_text).with_context(|| {
        format!(
            "invalid Cargo.toml for third-party plugin {} at {}",
            spec.crate_name,
            manifest_path.display()
        )
    })?;

    Ok(ResolvedThirdPartyPlugin {
        name: spec.crate_name.clone(),
        package_name: parsed.package_name,
        rust_ident,
        path: canon,
        supports_render: parsed.features.contains("render"),
        supports_author: parsed.features.contains("author"),
    })
}

struct ParsedManifestInfo {
    package_name: String,
    features: BTreeSet<String>,
}

/// Lightweight section-aware inspection of a Cargo.toml package manifest without external TOML crates.
fn inspect_cargo_manifest(text: &str) -> Result<ParsedManifestInfo> {
    let mut section = String::new();
    let mut has_package_section = false;
    let mut package_name: Option<String> = None;
    let mut features = BTreeSet::new();

    for raw_line in text.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && !line.starts_with("[[") {
            section = line[1..line.len() - 1].trim().to_owned();
            if section == "package" {
                has_package_section = true;
            }
            continue;
        }
        if let Some((lhs, rhs)) = line.split_once('=') {
            let key = lhs.trim().trim_matches('"').trim_matches('\'');
            let val = rhs.trim();
            if section == "package" && key == "name" {
                let parsed = parse_toml_string(val)
                    .context("expected quoted string for [package].name")?;
                package_name = Some(parsed);
            } else if section == "features" && !key.is_empty() {
                features.insert(key.to_owned());
            }
        }
    }

    ensure!(has_package_section, "Cargo.toml is missing [package] section");
    let package_name = package_name.context("Cargo.toml [package] is missing 'name'")?;
    validate_crate_name(&package_name)
        .with_context(|| format!("invalid [package].name {package_name:?} in Cargo.toml"))?;

    Ok(ParsedManifestInfo {
        package_name,
        features,
    })
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_double && !in_single => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn parse_toml_string(val: &str) -> Option<String> {
    let trimmed = val.trim();
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        serde_json::from_str::<String>(trimmed).ok()
    } else if trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2 {
        Some(trimmed[1..trimmed.len() - 1].to_owned())
    } else {
        None
    }
}

fn is_engine_checkout(path: &Path) -> bool {
    path.join("Cargo.toml").is_file()
        && path.join("crates/world/Cargo.toml").is_file()
        && path.join("crates/render/Cargo.toml").is_file()
        && path.join("crates/engine/Cargo.toml").is_file()
}

/// Locate the PsychoEngine source checkout containing `crates/*` and `plugins/*`.
pub fn resolve_engine_root(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        ensure!(
            is_engine_checkout(path),
            "engine root {} is not a PsychoEngine source checkout",
            path.display()
        );
        return project::canonical(path)
            .with_context(|| format!("failed to canonicalize engine root {}", path.display()));
    }
    let from_env_or_exe = pack::root();
    if is_engine_checkout(&from_env_or_exe) {
        return project::canonical(&from_env_or_exe).with_context(|| {
            format!(
                "failed to canonicalize engine root {}",
                from_env_or_exe.display()
            )
        });
    }
    // A release binary must not name the folder that it was built in.
    #[cfg(debug_assertions)]
    {
        let compile_time_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        if is_engine_checkout(&compile_time_root) {
            return project::canonical(&compile_time_root).with_context(|| {
                format!(
                    "failed to canonicalize engine root {}",
                    compile_time_root.display()
                )
            });
        }
    }
    bail!(
        "could not locate a PsychoEngine source checkout; set ENGINE_HOME or pass --engine-root <DIR>"
    )
}

/// Deterministically resolve required & optional dependencies and topologically order
/// selected first-party plugins (never duplicating entries).
pub fn resolve_first_party_plugins(
    catalog: &[PluginCatalogEntry],
    requested_ids: &[String],
    target: BuildTarget,
    strict_unknown: bool,
    warnings: &mut Vec<String>,
) -> Result<Vec<PluginCatalogEntry>> {
    let lookup = |id: &str| -> Option<PluginCatalogEntry> {
        let trimmed = id.trim();
        catalog
            .iter()
            .copied()
            .find(|e| e.id == trimmed || e.aliases.contains(&trimmed))
    };

    let mut selected_ids: BTreeSet<&'static str> = BTreeSet::new();
    let mut queue: Vec<&'static str> = Vec::new();

    for raw_id in requested_ids {
        match lookup(raw_id) {
            Some(entry) => {
                if !entry.supports_target(target) {
                    warnings.push(format!(
                        "plugin '{}' does not support target '{}' and was skipped",
                        entry.id,
                        target.as_str()
                    ));
                    continue;
                }
                if selected_ids.insert(entry.id) {
                    queue.push(entry.id);
                }
            }
            None => {
                if strict_unknown {
                    bail!(
                        "unknown plugin ID {raw_id:?}; valid first-party plugins: {}",
                        known_plugin_ids_display()
                    );
                }
            }
        }
    }

    // Transitively include required dependencies of every selected plugin.
    while let Some(id) = queue.pop() {
        if let Some(entry) = lookup(id) {
            for &dep_id in entry.required_deps {
                let dep = lookup(dep_id).with_context(|| {
                    format!("catalog entry '{id}' references unknown required dependency '{dep_id}'")
                })?;
                ensure!(
                    dep.supports_target(target),
                    "plugin '{id}' requires '{dep_id}', which does not support target '{}'",
                    target.as_str()
                );
                if selected_ids.insert(dep.id) {
                    queue.push(dep.id);
                }
            }
        }
    }

    // Kahn's topological sort with canonical lexicographical tie-breaking.
    let by_id: BTreeMap<&'static str, PluginCatalogEntry> = selected_ids
        .iter()
        .filter_map(|&id| lookup(id).map(|e| (id, e)))
        .collect();
    let mut indegree: BTreeMap<&'static str, usize> =
        by_id.keys().map(|&id| (id, 0usize)).collect();
    let mut dependents: BTreeMap<&'static str, BTreeSet<&'static str>> = BTreeMap::new();

    for (&id, entry) in &by_id {
        let mut deps_seen: BTreeSet<&'static str> = BTreeSet::new();
        for &dep in entry
            .required_deps
            .iter()
            .chain(entry.optional_deps.iter())
        {
            if by_id.contains_key(dep) && dep != id && deps_seen.insert(dep) {
                dependents.entry(dep).or_default().insert(id);
                *indegree.get_mut(id).unwrap() += 1;
            }
        }
    }

    let mut ready: BTreeSet<&'static str> = indegree
        .iter()
        .filter_map(|(&id, &deg)| (deg == 0).then_some(id))
        .collect();
    let mut ordered = Vec::with_capacity(by_id.len());

    while let Some(id) = ready.pop_first() {
        ordered.push(by_id[id]);
        if let Some(next_ids) = dependents.get(id) {
            for &next in next_ids {
                let deg = indegree.get_mut(next).unwrap();
                *deg -= 1;
                if *deg == 0 {
                    ready.insert(next);
                }
            }
        }
    }

    ensure!(
        ordered.len() == by_id.len(),
        "cyclic plugin dependency detected while ordering custom target plugins"
    );

    Ok(ordered)
}

fn resolve_third_party_plugins(
    specs: &[ThirdPartyPluginSpec],
    first_party: &[PluginCatalogEntry],
) -> Result<Vec<ResolvedThirdPartyPlugin>> {
    let first_party_idents: BTreeSet<&str> =
        first_party.iter().map(|entry| entry.rust_ident).collect();
    let mut seen_names: BTreeSet<String> = BTreeSet::new();
    let mut seen_idents: BTreeSet<String> = BTreeSet::new();
    let mut resolved = Vec::with_capacity(specs.len());

    for spec in specs {
        let plugin = validate_external_plugin(spec)?;
        ensure!(
            seen_names.insert(plugin.name.clone()),
            "duplicate third-party plugin crate name: {}",
            plugin.name
        );
        ensure!(
            seen_idents.insert(plugin.rust_ident.clone()),
            "duplicate third-party plugin Rust identifier: {} (from {})",
            plugin.rust_ident,
            plugin.name
        );
        ensure!(
            !first_party_idents.contains(plugin.rust_ident.as_str()),
            "third-party plugin {} collides with selected first-party plugin crate",
            plugin.name
        );
        resolved.push(plugin);
    }

    // Deterministic canonical sort order.
    resolved.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(resolved)
}

fn sanitize_package_segment(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        "game".to_owned()
    } else {
        trimmed.chars().take(32).collect::<String>().trim_end_matches('-').to_owned()
    }
}

fn make_package_name(project_id: Option<&str>, target: BuildTarget) -> String {
    match project_id {
        Some(id) => format!("pe-custom-{}-{}", sanitize_package_segment(id), target.as_str()),
        None => format!("pe-custom-{}", target.as_str()),
    }
}

fn toml_string(s: &str) -> String {
    serde_json::to_string(s).expect("valid UTF-8 string")
}

/// A path in a manifest. Windows reads `/` too, except in a path that starts
/// with `\\?\`, which `project::canonical` leaves only where no other spelling works.
fn toml_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) && !text.starts_with(r"\\?\") {
        return toml_string(&text.replace('\\', "/"));
    }
    toml_string(&text)
}

fn format_dep_features(features: &[&str]) -> String {
    let items: Vec<String> = features.iter().map(|f| toml_string(f)).collect();
    format!("[{}]", items.join(", "))
}

/// Render the standalone `Cargo.toml` for the custom target crate.
fn render_cargo_toml(
    package_name: &str,
    target: BuildTarget,
    engine_root: &Path,
    first_party: &[PluginCatalogEntry],
    third_party: &[ResolvedThirdPartyPlugin],
) -> String {
    let mut out = String::new();
    out.push_str("# Generated by `pe build --custom`. Do not edit manually.\n");
    out.push_str("[workspace]\n\n");
    out.push_str("[package]\n");
    out.push_str(&format!("name = {}\n", toml_string(package_name)));
    out.push_str(&format!("version = {}\n", toml_string(engine::VERSION)));
    out.push_str("edition = \"2024\"\n");
    out.push_str("publish = false\n");
    out.push_str(&format!(
        "description = {}\n\n",
        toml_string(&format!(
            "Monolithic custom PsychoEngine {} target generated by pe build --custom.",
            target.as_str()
        ))
    ));

    match target {
        BuildTarget::Web => {
            out.push_str("[features]\n");
            out.push_str("default = []\n");
            out.push_str("verification = [\"render/verification\", \"world/verification\"]\n\n");
            out.push_str("[lib]\n");
            out.push_str("crate-type = [\"cdylib\", \"rlib\"]\n\n");
        }
        BuildTarget::Desktop | BuildTarget::Pe => {
            out.push_str("[[bin]]\n");
            out.push_str(&format!("name = {}\n", toml_string(package_name)));
            out.push_str("path = \"src/main.rs\"\n\n");
        }
    }

    out.push_str("[dependencies]\n");
    match target {
        BuildTarget::Web => {
            out.push_str(&format!(
                "render = {{ path = {} }}\n",
                toml_path(&engine_root.join("crates/render"))
            ));
            out.push_str(&format!(
                "world = {{ path = {} }}\n",
                toml_path(&engine_root.join("crates/world"))
            ));
            out.push_str(&format!(
                "art = {{ path = {} }}\n",
                toml_path(&engine_root.join("crates/art"))
            ));
            out.push_str("wasm-bindgen = \"0.2\"\n");
        }
        BuildTarget::Desktop => {
            // The player itself, without the plugins of the engine's own program.
            out.push_str(&format!(
                "desktop = {{ path = {}, default-features = false }}\n",
                toml_path(&engine_root.join("crates/desktop"))
            ));
            out.push_str(&format!(
                "render = {{ path = {} }}\n",
                toml_path(&engine_root.join("crates/render"))
            ));
            out.push_str(&format!(
                "world = {{ path = {} }}\n",
                toml_path(&engine_root.join("crates/world"))
            ));
            out.push_str("serde_json = { version = \"1\", features = [\"float_roundtrip\"] }\n");
        }
        BuildTarget::Pe => {
            // The command line itself, without the plugins of the engine's own program. Two of them
            // bring commands of their own.
            let commands: Vec<&str> = ["network", "importers"]
                .into_iter()
                .filter(|id| first_party.iter().any(|entry| entry.id == *id))
                .collect();
            out.push_str(&format!(
                "pe = {{ path = {}, default-features = false, features = {} }}\n",
                toml_path(&engine_root.join("crates/pe")),
                format_dep_features(&commands)
            ));
        }
    }

    for entry in first_party {
        let plugin_path = engine_root.join(entry.rel_path);
        let features = entry.target_features(target);
        if features.is_empty() {
            out.push_str(&format!(
                "{} = {{ path = {} }}\n",
                entry.crate_name,
                toml_path(&plugin_path)
            ));
        } else {
            out.push_str(&format!(
                "{} = {{ path = {}, features = {} }}\n",
                entry.crate_name,
                toml_path(&plugin_path),
                format_dep_features(features)
            ));
        }
    }

    for ext in third_party {
        let features = ext.target_features(target);
        let mut fields = Vec::new();
        if ext.package_name != ext.name {
            fields.push(format!("package = {}", toml_string(&ext.package_name)));
        }
        fields.push(format!("path = {}", toml_path(&ext.path)));
        if !features.is_empty() {
            fields.push(format!("features = {}", format_dep_features(features)));
        }
        out.push_str(&format!("{} = {{ {} }}\n", ext.name, fields.join(", ")));
    }

    out.push_str("\n[profile.dev]\n");
    out.push_str("debug = 0\n");
    out.push_str("incremental = false\n\n");
    out.push_str("[profile.release]\n");
    out.push_str("opt-level = 3\n");
    out.push_str("strip = true\n");
    out.push_str("lto = \"thin\"\n");
    out.push_str("codegen-units = 8\n");
    out.push_str("panic = \"abort\"\n");

    if target == BuildTarget::Web {
        out.push('\n');
        out.push_str(&web_profile(first_party));
        // A game's own plugin runs in every tick as well.
        for ext in third_party {
            out.push_str(&format!(
                "[profile.web.package.{}]\nopt-level = 2\n",
                toml_string(&ext.package_name)
            ));
        }
    }

    out
}

/// The sections of the engine's own workspace that say how the browser player is built, without
/// those of plugins that aren't in this one.
fn web_profile(plugins: &[PluginCatalogEntry]) -> String {
    let mut inside = false;
    let mut out = String::new();
    for line in include_str!("../../../Cargo.toml").lines() {
        if line.starts_with('[') {
            let plugin = line.strip_prefix("[profile.web.package.").map(|v| v.trim_end_matches(']')).filter(|v| v.starts_with("pe-"));
            inside = line.starts_with("[profile.web]") || line.starts_with("[profile.web.");
            inside &= plugin.is_none_or(|name| plugins.iter().any(|p| p.crate_name == name));
        }
        if inside && !line.is_empty() && !line.starts_with('#') {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// The same crate with every part of the player built for speed. The size of the download matters
/// little to a game with a gigabyte of its own, and a game's step takes a quarter less time.
fn all_for_speed(toml: &str) -> String {
    let (rest, profile) = toml.split_once("[profile.web]\n").expect("a web player has this profile");
    let whole = profile.split("[profile.web.package.").next().unwrap_or_default();
    let mut out = format!("{rest}[profile.web]\n");
    for line in whole.lines() {
        out.push_str(if line.starts_with("opt-level") { "opt-level = 3" } else { line });
        out.push('\n');
    }
    out
}

fn render_register_calls(
    first_party: &[PluginCatalogEntry],
    third_party: &[ResolvedThirdPartyPlugin],
) -> String {
    let mut lines = Vec::new();
    for entry in first_party {
        lines.push(format!("    {}::register_all();", entry.rust_ident));
    }
    for ext in third_party {
        lines.push(format!("    {}::register_all();", ext.rust_ident));
    }
    if lines.is_empty() {
        "    // Zero compiled plugins selected for this minimal custom target.".to_owned()
    } else {
        lines.join("\n")
    }
}

fn render_entry_source(
    target: BuildTarget,
    first_party: &[PluginCatalogEntry],
    third_party: &[ResolvedThirdPartyPlugin],
) -> String {
    let calls = render_register_calls(first_party, third_party);
    match target {
        BuildTarget::Web => format!(
            r#"//! Custom monolithic WebAssembly player target generated by `pe build --custom`.
//!
//! Compiles `render`, `world`, and only the selected compiled plugins into a single
//! Wasm binary with zero unused plugins and zero authoring dependencies.

pub use render::*;

/// Register all statically compiled plugins (`SimPlugin` and `RenderPlugin`)
/// selected for this custom browser player target.
///
/// Safe to call multiple times; global plugin registries are idempotent by `PluginId`.
pub fn register_plugins() {{
{calls}
}}

/// Automatically registers all selected plugins when the Wasm module initializes.
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn init_plugins() {{
    register_plugins();
}}
"#
        ),
        BuildTarget::Desktop => format!(
            r#"//! Custom monolithic native desktop target generated by `pe build --custom`.
//!
//! The whole desktop player with only the selected compiled plugins, and zero
//! authoring or engine dependencies. Three calls answer with JSON instead of
//! opening a game: `--plugins`, `--about` and `--route <CONTENT_DIR> <ROUTE_JSON>`.
// Opening a game on Windows must not open a console.
#![windows_subsystem = "windows"]

use serde_json::{{Value, json}};
use std::{{
    path::{{Path, PathBuf}},
    process::ExitCode,
}};

/// Register all statically compiled plugins (`SimPlugin` and `RenderPlugin`)
/// selected for this custom desktop target.
pub fn register_plugins() {{
{calls}
}}

fn run_route(content_dir: &Path, route_path: &Path) -> Result<Value, String> {{
    let world_json = std::fs::read_to_string(content_dir.join("world.json"))
        .map_err(|e| format!("failed to read world.json: {{e}}"))?;
    let orders = std::fs::read(content_dir.join("orders.psbc"))
        .map_err(|e| format!("failed to read orders.psbc: {{e}}"))?;
    let nav_path = content_dir.join(world::levels::stream::cooked::FILE);
    let nav_cache = if nav_path.is_file() {{
        std::fs::read(&nav_path).map_err(|e| format!("failed to read nav cache: {{e}}"))?
    }} else {{
        Vec::new()
    }};
    let route_text = std::fs::read_to_string(route_path)
        .map_err(|e| format!("failed to read route {{}}: {{e}}", route_path.display()))?;
    let route: Value =
        serde_json::from_str(&route_text).map_err(|e| format!("invalid route JSON: {{e}}"))?;
    // What the route leaves out comes from the game, as in the engine's own runners.
    let config = serde_json::from_str::<Value>(&world_json)
        .map_err(|e| format!("invalid world.json: {{e}}"))?["game"]
        .take();
    let number = |key: &str, other: &str| route[key].as_u64().or(config[other].as_u64());
    let mut game = render::Game::with_navigation(&world_json, &orders, &nav_cache)?;
    let seed = number("seed", "seed").unwrap_or(0) as u32;
    let seat = route["seat"].as_u64().unwrap_or(255) as u8;
    game.reset(seed, seat)?;
    for item in route["commands"].as_array().into_iter().flatten() {{
        game.command(&item.to_string())?;
    }}
    if route["recording"].is_object() {{
        game.restore(&route["recording"].to_string())?;
    }} else {{
        let ticks = number("ticks", "tickLimit").ok_or("the route has no length")? as u32;
        game.advance(ticks)?;
    }}
    Ok(json!({{
        "verdict": "pass",
        "target": "desktop",
        "tick": game.tick(),
        "digest": game.digest(),
        "simPlugins": world::plugin::global_sim_registry().ids(),
        "renderPlugins": render::plugin::global_render_registry().ids(),
    }}))
}}

fn about() -> Value {{
    json!({{
        "target": "desktop",
        "package": env!("CARGO_PKG_NAME"),
        "version": env!("CARGO_PKG_VERSION"),
        "engineApi": world::ENGINE_API,
        "simPlugins": world::plugin::global_sim_registry().ids(),
        "renderPlugins": render::plugin::global_render_registry().ids(),
        "ready": true,
    }})
}}

fn main() -> ExitCode {{
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let answer = match args.as_slice() {{
        [one] if one.as_os_str() == "--plugins" || one.as_os_str() == "--about" => {{
            register_plugins();
            Ok(about())
        }}
        // The player's own `--route FILE` comes with a report, and its first value is no folder.
        [flag, content, route] if flag.as_os_str() == "--route" && content.is_dir() => {{
            render::timestamp();
            register_plugins();
            run_route(content, route)
        }}
        _ => return desktop::launch(register_plugins),
    }};
    match answer {{
        Ok(value) => {{
            println!("{{value}}");
            ExitCode::SUCCESS
        }}
        Err(reason) => {{
            eprintln!("{{reason}}");
            ExitCode::FAILURE
        }}
    }}
}}
"#
        ),
        BuildTarget::Pe => format!(
            r#"//! Custom monolithic PsychoEngine authoring CLI target generated by `pe build --custom`.
//!
//! The whole command line with only the selected compiled plugins, and zero WebGPU
//! or renderer dependencies.

/// Register all statically compiled plugins (`SimPlugin` and `AuthorPlugin`)
/// selected for this custom authoring CLI target.
pub fn register_plugins() {{
{calls}
}}

fn main() {{
    pe::launch(register_plugins, Some(env!("CARGO_PKG_NAME")))
}}
"#
        ),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut file = fs::File::open(path)
        .with_context(|| format!("failed to open {} for hashing", path.display()))?;
    std::io::copy(&mut file, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

fn absolutize(path: &Path) -> Result<PathBuf> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(env::current_dir()?.join(path))
    }
}

fn prepare_output_dir(output: &Path, engine_root: &Path, force: bool) -> Result<PathBuf> {
    let raw = output.to_string_lossy();
    ensure!(
        !raw.is_empty() && !raw.contains('\0'),
        "output directory path must be non-empty"
    );
    let abs = absolutize(output)?;
    if abs.exists() {
        let meta = fs::metadata(&abs)
            .with_context(|| format!("failed to inspect output path {}", abs.display()))?;
        ensure!(
            meta.is_dir(),
            "output path {} exists and is not a directory",
            abs.display()
        );
        let canon = project::canonical(&abs)?;
        ensure_safe_output_path(&canon, engine_root)?;
        let non_empty = fs::read_dir(&canon)?.next().is_some();
        ensure!(
            !non_empty || force,
            "output directory {} is not empty; pass --force to overwrite",
            canon.display()
        );
        return Ok(canon);
    }

    // Validate before creating so we never touch engine source trees.
    if let Some(existing_ancestor) = abs.ancestors().find(|a| a.exists())
        && let Ok(canon_ancestor) = project::canonical(existing_ancestor)
        && let Ok(rel) = abs.strip_prefix(existing_ancestor)
    {
        let projected = canon_ancestor.join(rel);
        ensure_safe_output_path(&projected, engine_root)?;
    }
    fs::create_dir_all(&abs)
        .with_context(|| format!("failed to create output directory {}", abs.display()))?;
    let canon = project::canonical(&abs)?;
    ensure_safe_output_path(&canon, engine_root)?;
    Ok(canon)
}

fn ensure_safe_output_path(output: &Path, engine_root: &Path) -> Result<()> {
    ensure!(
        output != engine_root
            && !output.starts_with(engine_root.join("crates"))
            && !output.starts_with(engine_root.join("plugins")),
        "refusing to write custom build output inside PsychoEngine source directory {}",
        output.display()
    );
    Ok(())
}

fn is_offline_requested(flag: bool) -> bool {
    flag || env::var("CARGO_NET_OFFLINE").is_ok_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        )
    })
}

/// Windows starts no program in a folder whose path is over 258 characters, and
/// its linker opens no file whose path reaches 260. Neither says so itself.
fn too_long_for_windows(output_dir: &Path, target_dir: &Path, stderr: &str) -> Option<String> {
    let length = |path: &Path| path.to_string_lossy().encode_utf16().count();
    let (output, target) = (length(output_dir), length(target_dir));
    if output > 258 {
        return Some(format!(
            "the path of the output directory has {output} characters, and Windows can run cargo only where it has at most 258; choose a shorter --output"
        ));
    }
    // Cargo's own folders and file names add about a hundred.
    (target > 150 && stderr.contains("LNK1104")).then(|| {
        format!(
            "the path of the target directory has {target} characters, and the linker of Windows opens no file whose whole path reaches 260; pass a shorter --target-dir"
        )
    })
}

/// Rust writes the source path of every panic and log call into a binary. A release build goes
/// to other people, so it names the engine, the packages, each plugin and the build folder by
/// role instead, as `scripts/release_env.py` does for the engine's own players.
///
/// `var` reads the environment. The answer goes into `CARGO_ENCODED_RUSTFLAGS`, which Cargo
/// prefers to every other source of flags, so the flags it would have read come first.
fn portable_rustflags(
    var: impl Fn(&str) -> Option<String>,
    target: BuildTarget,
    named: &[(&Path, String)],
) -> Result<String> {
    const SEP: char = '\u{1f}';
    let mut flags: Vec<String> = if let Some(v) = var("CARGO_ENCODED_RUSTFLAGS") {
        v.split(SEP).filter(|f| !f.is_empty()).map(str::to_owned).collect()
    } else {
        var("RUSTFLAGS")
            .or_else(|| {
                (target == BuildTarget::Web)
                    .then(|| var("CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS"))?
            })
            .map(|v| v.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default()
    };
    let home = var("HOME").or_else(|| var("USERPROFILE")).map(PathBuf::from);
    let in_home = |name: &str, folder: &str| {
        var(name).map(PathBuf::from).or_else(|| home.as_ref().map(|h| h.join(folder)))
    };
    let mut roots: Vec<(PathBuf, String)> =
        named.iter().map(|(path, name)| (path.to_path_buf(), name.clone())).collect();
    roots.extend(in_home("CARGO_HOME", ".cargo").map(|p| (p, "/cargo".to_owned())));
    roots.extend(in_home("RUSTUP_HOME", ".rustup").map(|p| (p, "/rustup".to_owned())));
    roots.extend(home.map(|p| (p, "/user".to_owned())));
    let mut pairs = BTreeMap::new();
    for (path, name) in roots {
        for path in [path.canonicalize().ok(), Some(path)].into_iter().flatten() {
            // Never rename the root of a drive, and never name a folder twice.
            if path.parent().is_none() {
                continue;
            }
            let path = path.to_string_lossy().into_owned();
            ensure!(!path.contains(['=', SEP]), "cannot hide the build path {path}, which contains '='");
            pairs.entry(path).or_insert_with(|| name.clone());
        }
    }
    // Where several match, rustc takes the last, which has to be the most specific one.
    let mut pairs: Vec<_> = pairs.into_iter().collect();
    pairs.sort_by_key(|(path, _)| path.len());
    flags.extend(pairs.into_iter().map(|(path, name)| format!("--remap-path-prefix={path}={name}")));
    Ok(flags.join(&SEP.to_string()))
}

/// The threaded player needs wasm-bindgen's shared-memory and TLS transform.
/// Keep the raw Cargo artifact in the report as before.
fn bind_threaded_web(output_dir: &Path, artifact: &Path, release: bool) -> Result<PathBuf> {
    let client = output_dir.join("client-threaded");
    fs::create_dir_all(&client)?;
    let mut cmd = Command::new("wasm-bindgen");
    cmd.args(["--target", "web", "--no-typescript", "--out-name", "player", "--out-dir"])
        .arg(&client);
    if release {
        cmd.arg("--remove-name-section");
    }
    let out = cmd.arg(artifact).output().context("run wasm-bindgen for the threaded web player")?;
    ensure!(out.status.success(), "wasm-bindgen failed: {}", String::from_utf8_lossy(&out.stderr));
    ensure!(client.join("player.js").is_file() && client.join("player_bg.wasm").is_file(),
            "wasm-bindgen did not produce the threaded player");
    Ok(client)
}

#[allow(clippy::too_many_arguments)]
fn compile_custom_target(
    output_dir: &Path,
    target: BuildTarget,
    package_name: &str,
    crate_ident: &str,
    release: bool,
    offline: bool,
    explicit_target_dir: Option<&Path>,
    engine_root: &Path,
    third_party: &[ResolvedThirdPartyPlugin],
) -> Result<Value> {
    let target_dir = if let Some(dir) = explicit_target_dir {
        absolutize(dir)?
    } else if let Some(env_dir) = env::var_os("CARGO_TARGET_DIR") {
        absolutize(Path::new(&env_dir))?
    } else {
        output_dir.join("target")
    };
    let threaded = target == BuildTarget::Web && pack::web_threads_enabled();
    let target_dir = if threaded { target_dir.join("web-threaded") } else { target_dir };
    if cfg!(windows)
        && let Some(reason) = too_long_for_windows(output_dir, &target_dir, "")
    {
        bail!(reason);
    }

    let mut cargo_args: Vec<String> = vec!["build".to_owned()];
    if threaded {
        cargo_args.push("-Zbuild-std=std,panic_abort".to_owned());
    }
    if offline {
        cargo_args.push("--offline".to_owned());
    }

    let (profile, target_triple, artifact_path) = match (target, release) {
        (BuildTarget::Web, true) => {
            cargo_args.extend([
                "--target".to_owned(),
                "wasm32-unknown-unknown".to_owned(),
                "--profile".to_owned(),
                "web".to_owned(),
            ]);
            (
                "web",
                Some("wasm32-unknown-unknown"),
                target_dir
                    .join("wasm32-unknown-unknown")
                    .join("web")
                    .join(format!("{crate_ident}.wasm")),
            )
        }
        (BuildTarget::Web, false) => {
            cargo_args.extend([
                "--target".to_owned(),
                "wasm32-unknown-unknown".to_owned(),
            ]);
            (
                "dev",
                Some("wasm32-unknown-unknown"),
                target_dir
                    .join("wasm32-unknown-unknown")
                    .join("debug")
                    .join(format!("{crate_ident}.wasm")),
            )
        }
        (BuildTarget::Desktop | BuildTarget::Pe, true) => {
            cargo_args.push("--release".to_owned());
            (
                "release",
                None,
                target_dir
                    .join("release")
                    .join(format!("{package_name}{}", env::consts::EXE_SUFFIX)),
            )
        }
        (BuildTarget::Desktop | BuildTarget::Pe, false) => (
            "dev",
            None,
            target_dir
                .join("debug")
                .join(format!("{package_name}{}", env::consts::EXE_SUFFIX)),
        ),
    };

    let start = Instant::now();
    let mut cmd = Command::new("cargo");
    cmd.current_dir(output_dir)
        .env("CARGO_TARGET_DIR", &target_dir)
        .env_remove("ENGINE_SOCKET")
        .env_remove("ENGINE_SESSION")
        .args(&cargo_args);
    if offline {
        cmd.env("CARGO_NET_OFFLINE", "true");
    }
    if release || threaded {
        let mut named = vec![
            (engine_root, "/psychoengine".to_owned()),
            (output_dir, "/game".to_owned()),
            (target_dir.as_path(), "/build".to_owned()),
        ];
        named.extend(third_party.iter().map(|p| (p.path.as_path(), format!("/plugins/{}", p.name))));
        let mut flags = portable_rustflags(|name| env::var(name).ok(), target, &named)?;
        if threaded {
            for arg in include_str!("../../../scripts/wasm-threads.flags").split_whitespace() {
                if !flags.is_empty() { flags.push('\u{1f}'); }
                flags.push_str(arg);
            }
        }
        cmd.env("CARGO_ENCODED_RUSTFLAGS", flags);
    }

    let out = cmd
        .output()
        .with_context(|| format!("failed to execute cargo build in {}", output_dir.display()))?;
    let duration_ms = start.elapsed().as_millis();

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let tail = |s: &str| -> String {
            let chars: Vec<char> = s.chars().collect();
            if chars.len() > 2000 {
                chars[chars.len() - 2000..].iter().collect()
            } else {
                s.to_owned()
            }
        };
        if cfg!(windows)
            && let Some(reason) = too_long_for_windows(output_dir, &target_dir, &stderr)
        {
            bail!(reason);
        }
        bail!(
            "cargo build failed (exit {:?}) in {}:\nstderr:\n{}\nstdout:\n{}",
            out.status.code(),
            output_dir.display(),
            tail(&stderr),
            tail(&stdout)
        );
    }

    ensure!(
        artifact_path.is_file(),
        "cargo build succeeded but expected artifact was not found at {}",
        artifact_path.display()
    );
    let artifact_bytes = fs::metadata(&artifact_path)?.len();
    let artifact_sha256 = sha256_file(&artifact_path)?;
    // A plugin's manifest can turn on a feature for every crate of the build.
    if target != BuildTarget::Pe {
        let held = engine::desktop::Authoring::of(&fs::read(&artifact_path)?);
        ensure!(
            held.is_empty(),
            "{} holds {held}, which is for authoring and no game ships with. Remove the feature that brings it from the plugins of this build",
            artifact_path.display()
        );
    }

    let mut report = json!({
        "profile": profile,
        "targetTriple": target_triple,
        "offline": offline,
        "targetDir": target_dir,
        "artifact": artifact_path,
        "artifactBytes": artifact_bytes,
        "artifactSha256": artifact_sha256,
        "durationMs": duration_ms,
        "cargoArgs": cargo_args,
    });
    if threaded {
        report["threadedClient"] = json!(bind_threaded_web(output_dir, &artifact_path, release)?);
    }
    Ok(report)
}

/// Generate (and optionally compile) a monolithic custom target crate.
pub fn run(req: CustomBuildRequest) -> Result<Value> {
    let engine_root = resolve_engine_root(req.engine_root.as_deref())?;

    // Resolve optional project directory (explicit, or implicit '.' if game.json exists).
    let loaded_project: Option<(PathBuf, world::Project)> = match &req.project {
        Some(dir) => {
            let canon = project::canonical(dir)
                .with_context(|| format!("invalid project directory {}", dir.display()))?;
            ensure!(
                canon.join("game.json").is_file(),
                "project directory {} does not contain game.json",
                canon.display()
            );
            let p = project::read(&canon)?;
            Some((canon, p))
        }
        None => {
            let cwd_game = Path::new("game.json");
            if cwd_game.is_file() {
                let canon = project::canonical(".")?;
                let p = project::read(&canon)?;
                Some((canon, p))
            } else {
                None
            }
        }
    };

    if loaded_project.is_none()
        && req.selection == PluginSelection::Auto
        && req.add_plugins.is_empty()
    {
        bail!(
            "no game.json found in current directory; pass PROJECT_DIR or specify --plugins, --all-plugins, --no-plugins, or --add-plugin"
        );
    }

    let mut warnings: Vec<String> = Vec::new();

    // First resolve third-party plugin specs (validated before touching output directory).
    // Collisions with selected first-party plugins are checked right after first-party resolution.
    let prevalidated_third_party: Vec<ResolvedThirdPartyPlugin> = req
        .add_plugins
        .iter()
        .map(validate_external_plugin)
        .collect::<Result<Vec<_>>>()?;

    let third_party_lookup: BTreeSet<String> = prevalidated_third_party
        .iter()
        .flat_map(|p| {
            [
                p.name.clone(),
                p.package_name.clone(),
                p.rust_ident.clone(),
            ]
        })
        .collect();

    // Determine raw first-party plugin IDs from selection mode.
    let (requested_ids, strict_unknown) = match &req.selection {
        PluginSelection::Auto => {
            let mut ids = Vec::new();
            if let Some((_, proj)) = &loaded_project {
                // What the project uses without naming it: its sky, emitters, cloth or characters.
                let linked = world::plugin::global_sim_registry();
                // Not every plugin reads `{"enabled": false}`, but all of them know `false`.
                let mut seen = proj.clone();
                for (id, config) in &mut seen.game.plugin_configs {
                    if !is_plugin_enabled(proj, id) {
                        *config = Value::Bool(false);
                    }
                }
                // A level may have a sky or terrain of its own.
                let mut seen = vec![seen];
                let levels = proj.game.play.as_ref().and_then(|play| play.levels.as_ref());
                for level in levels.into_iter().flat_map(|l| l.scenes.values()) {
                    if level.environment.is_some() || level.terrain.is_some() {
                        let mut at = seen[0].clone();
                        at.game.environment = level.environment.clone().unwrap_or(at.game.environment);
                        at.game.terrain = level.terrain.clone().or(at.game.terrain);
                        seen.push(at);
                    }
                }
                ids.extend(
                    PLUGIN_CATALOG
                        .iter()
                        .filter(|entry| entry.supports_target(req.target))
                        .filter(|entry| linked.get(entry.id).is_some_and(|p| seen.iter().any(|at| p.is_used(at))))
                        .map(|entry| entry.id.to_owned()),
                );
                for id in proj.game.plugin_configs.keys() {
                    if !is_plugin_enabled(proj, id) {
                        continue;
                    }
                    if let Some(entry) = lookup_catalog(id) {
                        ids.push(entry.id.to_owned());
                    } else if !third_party_lookup.contains(id)
                        && !third_party_lookup.contains(&id.replace('-', "_"))
                    {
                        warnings.push(format!(
                            "project enables plugin '{id}' which is not a known first-party plugin; pass --add-plugin {id}=<path> if it is a third-party crate"
                        ));
                    }
                }
            }
            (ids, false)
        }
        PluginSelection::Explicit(list) => (list.clone(), true),
        PluginSelection::All => (
            PLUGIN_CATALOG
                .iter()
                .filter(|entry| entry.supports_target(req.target))
                .map(|entry| entry.id.to_owned())
                .collect(),
            true,
        ),
        PluginSelection::None => (Vec::new(), true),
    };

    let first_party = resolve_first_party_plugins(
        PLUGIN_CATALOG,
        &requested_ids,
        req.target,
        strict_unknown,
        &mut warnings,
    )?;

    // Verify all selected first-party plugin crates exist in engine_root.
    for entry in &first_party {
        let plugin_manifest = engine_root.join(entry.rel_path).join("Cargo.toml");
        ensure!(
            plugin_manifest.is_file(),
            "first-party plugin {} manifest missing at {}",
            entry.id,
            plugin_manifest.display()
        );
    }

    let third_party = resolve_third_party_plugins(&req.add_plugins, &first_party)?;

    let project_id = loaded_project.as_ref().map(|(_, p)| p.game.id.clone());
    let project_path = loaded_project
        .as_ref()
        .map(|(p, _)| p.to_string_lossy().into_owned());
    let package_name = make_package_name(project_id.as_deref(), req.target);
    let crate_ident = package_name.replace('-', "_");

    // Ensure package name does not collide with any third-party crate name.
    for ext in &third_party {
        ensure!(
            ext.rust_ident != crate_ident,
            "third-party plugin {} collides with generated target crate name {package_name}",
            ext.name
        );
    }

    // Prepare output directory (enforcing non-empty refusal unless --force).
    let output_dir = prepare_output_dir(&req.output, &engine_root, req.force)?;
    let src_dir = output_dir.join("src");
    fs::create_dir_all(&src_dir)?;

    // Clean stale entry file if --force switched between lib (web) and bin (desktop/pe).
    let stale_entry = match req.target {
        BuildTarget::Web => src_dir.join("main.rs"),
        BuildTarget::Desktop | BuildTarget::Pe => src_dir.join("lib.rs"),
    };
    if stale_entry.is_file() {
        let _ = fs::remove_file(&stale_entry);
    }

    let mut cargo_toml = render_cargo_toml(
        &package_name,
        req.target,
        &engine_root,
        &first_party,
        &third_party,
    );
    if req.speed {
        ensure!(req.target == BuildTarget::Web, "--speed is for web players. The others are built for speed anyway");
        cargo_toml = all_for_speed(&cargo_toml);
    }
    let entry_rel = req.target.entry_rel_path();
    let entry_source = render_entry_source(req.target, &first_party, &third_party);

    fs::write(output_dir.join("Cargo.toml"), &cargo_toml)?;
    fs::write(output_dir.join(entry_rel), &entry_source)?;
    // The player's own build script gives the main thread its stack on Windows, and the program its manifest.
    for file in ["build.rs", "player.manifest"] {
        let to = output_dir.join(file);
        if req.target == BuildTarget::Desktop {
            fs::copy(engine_root.join("crates/desktop").join(file), &to)
                .with_context(|| format!("failed to copy the desktop player's {file}"))?;
        } else if to.is_file() {
            let _ = fs::remove_file(&to);
        }
    }

    // Copy engine checkout Cargo.lock for deterministic 100% offline dependency resolution.
    let engine_lock = engine_root.join("Cargo.lock");
    let lockfile_copied = if engine_lock.is_file() {
        fs::copy(&engine_lock, output_dir.join("Cargo.lock"))
            .context("failed to copy engine Cargo.lock into custom target directory")?;
        true
    } else {
        false
    };

    // Copy engine checkout rust-toolchain.toml so compiling the generated crate
    // outside the engine checkout uses the exact pinned Rust toolchain and targets.
    let engine_toolchain = engine_root.join("rust-toolchain.toml");
    if engine_toolchain.is_file() {
        fs::copy(&engine_toolchain, output_dir.join("rust-toolchain.toml"))
            .context("failed to copy engine rust-toolchain.toml into custom target directory")?;
    }

    let mut files = BTreeMap::new();
    files.insert("Cargo.toml".to_owned(), sha256_hex(cargo_toml.as_bytes()));
    files.insert(entry_rel.to_owned(), sha256_hex(entry_source.as_bytes()));

    let selection_mode = if loaded_project.is_none() && req.selection == PluginSelection::Auto {
        "standalone".to_owned()
    } else {
        req.selection.mode_name().to_owned()
    };

    let manifest = CustomBuildManifest {
        schema: MANIFEST_SCHEMA,
        engine_version: engine::VERSION.to_owned(),
        engine_api: world::ENGINE_API,
        target: req.target.as_str().to_owned(),
        package_name: package_name.clone(),
        crate_ident: crate_ident.clone(),
        engine_root: engine_root.to_string_lossy().into_owned(),
        project_id: project_id.clone(),
        project_path: project_path.clone(),
        selection_mode: selection_mode.clone(),
        first_party_plugins: first_party
            .iter()
            .map(|entry| ManifestFirstPartyPlugin {
                id: entry.id.to_owned(),
                crate_name: entry.crate_name.to_owned(),
                rust_ident: entry.rust_ident.to_owned(),
                path: engine_root
                    .join(entry.rel_path)
                    .to_string_lossy()
                    .into_owned(),
                features: entry
                    .target_features(req.target)
                    .iter()
                    .map(|f| (*f).to_owned())
                    .collect(),
            })
            .collect(),
        third_party_plugins: third_party
            .iter()
            .map(|ext| ManifestThirdPartyPlugin {
                name: ext.name.clone(),
                package_name: ext.package_name.clone(),
                rust_ident: ext.rust_ident.clone(),
                path: ext.path.to_string_lossy().into_owned(),
                features: ext
                    .target_features(req.target)
                    .iter()
                    .map(|f| (*f).to_owned())
                    .collect(),
            })
            .collect(),
        lockfile_copied,
        files: files.clone(),
        warnings: warnings.clone(),
    };

    let manifest_bytes = format!("{}\n", serde_json::to_string_pretty(&manifest)?);
    let manifest_path = output_dir.join("custom-build.json");
    fs::write(&manifest_path, &manifest_bytes)?;

    let mut reported_files = files;
    reported_files.insert(
        "custom-build.json".to_owned(),
        sha256_hex(manifest_bytes.as_bytes()),
    );

    let build_report = if req.compile {
        let offline = is_offline_requested(req.offline);
        Some(compile_custom_target(
            &output_dir,
            req.target,
            &package_name,
            &crate_ident,
            req.release,
            offline,
            req.target_dir.as_deref(),
            &engine_root,
            &third_party,
        )?)
    } else {
        None
    };

    Ok(json!({
        "ok": true,
        "schema": MANIFEST_SCHEMA,
        "target": req.target.as_str(),
        "packageName": package_name,
        "crateIdent": crate_ident,
        "output": output_dir,
        "manifestPath": manifest_path,
        "engineVersion": engine::VERSION,
        "engineRoot": engine_root,
        "projectId": project_id,
        "projectPath": project_path,
        "selectionMode": selection_mode,
        "firstPartyPlugins": first_party.iter().map(|e| e.id).collect::<Vec<_>>(),
        "thirdPartyPlugins": third_party.iter().map(|e| &e.name).collect::<Vec<_>>(),
        "lockfileCopied": lockfile_copied,
        "files": reported_files,
        "warnings": warnings,
        "compiled": req.compile,
        "build": build_report,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = env::temp_dir().join(format!(
                "pe-custom-build-unit-{label}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            // Joining `..` to a `\\?\` path would resolve it before the check sees it.
            Self(project::canonical(&dir).unwrap())
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Cargo refuses the whole build over one feature that a plugin lacks.
    #[test]
    fn every_catalog_plugin_declares_the_features_a_build_asks_for() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for plugin in PLUGIN_CATALOG {
            let manifest = root.join(plugin.rel_path).join("Cargo.toml");
            let parsed = inspect_cargo_manifest(&fs::read_to_string(&manifest).unwrap()).unwrap();
            assert_eq!(parsed.package_name, plugin.crate_name);
            for target in [BuildTarget::Web, BuildTarget::Desktop, BuildTarget::Pe] {
                for feature in plugin.target_features(target) {
                    assert!(parsed.features.contains(*feature), "{} has no `{feature}`", plugin.id);
                }
            }
        }
    }

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn release_flags_name_build_folders_by_role() {
        let vars = |list: &[(&str, &str)]| {
            let list: BTreeMap<String, String> = list.iter().map(|v| (v.0.to_owned(), v.1.to_owned())).collect();
            move |name: &str| list.get(name).cloned()
        };
        let named = [
            (Path::new("/home/ann/engine"), "/psychoengine".to_owned()),
            (Path::new("/home/ann/engine/target"), "/build".to_owned()),
            (Path::new("/home/ann/game/plugins/units"), "/plugins/units".to_owned()),
        ];
        let flags = |env, target| portable_rustflags(env, target, &named).unwrap();
        let split = |v: String| v.split('\u{1f}').map(str::to_owned).collect::<Vec<_>>();
        let plain = split(flags(vars(&[("HOME", "/home/ann"), ("CARGO_HOME", "/opt/cargo")]), BuildTarget::Pe));
        // Windows joins folders with its own separator.
        let at = |v: &[String], text: &str| {
            v.iter().position(|f| f.replace('\\', "/") == format!("--remap-path-prefix={text}")).unwrap_or_else(|| panic!("{text} in {v:?}"))
        };
        // The whole home folder first and what lies in it after, since the last match counts.
        let home = at(&plain, "/home/ann=/user");
        assert!(home < at(&plain, "/home/ann/.rustup=/rustup"));
        let engine = at(&plain, "/home/ann/engine=/psychoengine");
        assert!(home < engine && engine < at(&plain, "/home/ann/engine/target=/build"));
        at(&plain, "/home/ann/game/plugins/units=/plugins/units");
        at(&plain, "/opt/cargo=/cargo");
        assert_eq!(plain.len(), 6);

        // Flags that were set already stay, and only from the source Cargo would have read.
        let web = |env| split(flags(env, BuildTarget::Web));
        let wasm = "CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS";
        assert_eq!(web(vars(&[(wasm, "-Ca=1 -Cb")]))[..2], ["-Ca=1", "-Cb"]);
        assert_eq!(web(vars(&[(wasm, "-Ca=1"), ("RUSTFLAGS", "-Cc")]))[0], "-Cc");
        assert_eq!(web(vars(&[("RUSTFLAGS", "-Cc"), ("CARGO_ENCODED_RUSTFLAGS", "-Cd e\u{1f}-Cf")]))[..2], ["-Cd e", "-Cf"]);
        assert!(!flags(vars(&[(wasm, "-Ca=1")]), BuildTarget::Desktop).contains("-Ca=1"));
        // Without a home folder there is still the engine to rename.
        assert_eq!(split(flags(vars(&[]), BuildTarget::Pe)).len(), 3);
        let odd = [(Path::new("/home/a=b"), "/psychoengine".to_owned())];
        assert!(portable_rustflags(|_| None, BuildTarget::Pe, &odd).is_err());
    }

    #[test]
    fn invocation_detection_matches_build_custom_and_dotted_form() {
        assert!(is_invocation(&s(&["build", "--custom", "--target", "web"])));
        assert!(is_invocation(&s(&[
            "--pretty", "build", "./game", "--custom", "--target", "web"
        ])));
        assert!(is_invocation(&s(&["build.custom", "--target", "pe"])));
        assert!(is_invocation(&s(&["--json", "build.custom", "{}"])));
        assert!(!is_invocation(&s(&["build.create", "--revision", "r_1"])));
        assert!(!is_invocation(&s(&["build", "--target", "web"])));
        assert!(!is_invocation(&s(&["fork", "build", "--path", "/tmp/x"])));
    }

    #[test]
    fn cli_parser_handles_flags_and_json_and_conflicts() {
        let req = parse_cli_args(&s(&[
            "build",
            "--custom",
            "/tmp/game",
            "--target",
            "web",
            "--output",
            "/tmp/out",
            "--plugins",
            "ocean,atmosphere,animation",
            "--add-plugin",
            "foo_ext=/tmp/foo",
            "--add-plugin",
            "bar-ext=/tmp/bar",
            "--compile",
            "--release",
            "--speed",
            "--force",
            "--offline",
        ]))
        .unwrap();
        assert_eq!(req.project, Some(PathBuf::from("/tmp/game")));
        assert_eq!(req.target, BuildTarget::Web);
        assert_eq!(req.output, PathBuf::from("/tmp/out"));
        assert_eq!(
            req.selection,
            PluginSelection::Explicit(s(&["ocean", "atmosphere", "animation"]))
        );
        assert_eq!(req.add_plugins.len(), 2);
        assert!(req.compile && req.release && req.speed && req.force && req.offline);

        // JSON mode via `build.custom`
        let req_json = parse_cli_args(&s(&[
            "build.custom",
            r#"{"target":"pe","output":"/tmp/pe-out","noPlugins":true,"addPlugins":["ext=/tmp/ext"]}"#,
        ]))
        .unwrap();
        assert_eq!(req_json.target, BuildTarget::Pe);
        assert!(!req_json.speed);
        assert_eq!(req_json.selection, PluginSelection::None);
        assert_eq!(req_json.add_plugins.len(), 1);

        // Conflicting selection modes must error.
        let err = parse_cli_args(&s(&[
            "build",
            "--custom",
            "--target",
            "web",
            "--output",
            "/tmp/out",
            "--all-plugins",
            "--no-plugins",
        ]))
        .unwrap_err();
        assert!(err.to_string().contains("at most one"));

        // Socket/session must be rejected.
        let err = parse_cli_args(&s(&[
            "build.custom",
            "--socket",
            "/tmp/pe.sock",
            "--target",
            "web",
            "--output",
            "/tmp/out",
        ]))
        .unwrap_err();
        assert!(err.to_string().contains("direct local CLI"));
    }

    #[test]
    fn catalog_lookup_aliases_and_topological_ordering() {
        assert_eq!(
            lookup_catalog("animation").map(|e| e.id),
            Some("character-animation")
        );
        assert_eq!(
            lookup_catalog("character-animation").map(|e| e.crate_name),
            Some("pe-animation")
        );

        let mut warnings = Vec::new();
        // Reversed input with duplicates & alias must resolve deterministically:
        // atmosphere before ocean before vfx/crowds, character-animation before cloth/crowds.
        let ordered = resolve_first_party_plugins(
            PLUGIN_CATALOG,
            &s(&[
                "crowds",
                "vfx",
                "ocean",
                "cloth",
                "atmosphere",
                "animation",
                "ocean",
            ]),
            BuildTarget::Web,
            true,
            &mut warnings,
        )
        .unwrap();
        let ids: Vec<&str> = ordered.iter().map(|e| e.id).collect();
        assert!(warnings.is_empty());
        assert_eq!(
            ids,
            vec![
                "atmosphere",
                "character-animation",
                "cloth",
                "ocean",
                "crowds",
                "vfx"
            ]
        );
    }

    /// The plugins themselves say what they need and what they come after.
    #[cfg(feature = "stock")]
    #[test]
    fn the_catalog_says_what_every_plugin_and_its_manifest_say() {
        crate::register_plugins();
        let (sims, authors) = (world::plugin::global_sim_registry(), engine::plugin::global_author_registry());
        let set = |ids: &[&str]| ids.iter().map(|s| (*s).to_owned()).collect::<BTreeSet<_>>();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for entry in PLUGIN_CATALOG {
            let (sim, author) = (sims.get(entry.id), authors.get(entry.id));
            assert!(sim.is_some() || author.is_some(), "{} is in the catalog, but no plugin has that ID", entry.id);
            let mut needs = set(sim.map_or(&[], |p| p.dependencies()));
            needs.extend(set(author.map_or(&[], |p| p.requires())));
            assert_eq!(set(entry.required_deps), needs, "required_deps of {}", entry.id);
            // Only a plugin that runs in games can name what it comes after.
            if let Some(sim) = sim {
                assert_eq!(set(entry.optional_deps), set(sim.optional_dependencies()), "optional_deps of {}", entry.id);
            }

            let manifest = fs::read_to_string(root.join(entry.rel_path).join("Cargo.toml")).unwrap();
            let linked = manifest.split("\n[").filter(|s| s.starts_with("dependencies]"));
            let linked = linked.flat_map(str::lines).filter_map(|l| l.split(['.', ' ', '=']).next());
            let linked: Vec<&str> = PLUGIN_CATALOG.iter().filter(|e| linked.clone().any(|l| l == e.crate_name)).map(|e| e.id).collect();
            assert!(set(&linked).is_subset(&needs), "the manifest of {} links {linked:?}", entry.id);
        }
        for id in authors.ids().iter().chain(sims.ids()) {
            assert!(lookup_catalog(id).is_some_and(|e| e.id == *id), "{id} is missing from the catalog");
        }
    }

    #[test]
    fn catalog_filtering_respects_target_capabilities_and_required_deps() {
        const SYNTHETIC: &[PluginCatalogEntry] = &[
            PluginCatalogEntry {
                id: "core-sim",
                aliases: &[],
                crate_name: "pe-core-sim",
                rust_ident: "pe_core_sim",
                rel_path: "plugins/core-sim",
                supports_render: true,
                supports_author: true,
                required_deps: &[],
                optional_deps: &[],
            },
            PluginCatalogEntry {
                id: "dependent",
                aliases: &[],
                crate_name: "pe-dependent",
                rust_ident: "pe_dependent",
                rel_path: "plugins/dependent",
                supports_render: true,
                supports_author: true,
                required_deps: &["core-sim"],
                optional_deps: &[],
            },
            PluginCatalogEntry {
                id: "cinema",
                aliases: &[],
                crate_name: "pe-cinema",
                rust_ident: "pe_cinema",
                rel_path: "plugins/cinema",
                supports_render: false,
                supports_author: true,
                required_deps: &[],
                optional_deps: &[],
            },
        ];

        // Selecting `dependent` automatically pulls in required `core-sim` before it;
        // `cinema` (author-only) is skipped on `web` with a warning.
        let mut warnings = Vec::new();
        let web = resolve_first_party_plugins(
            SYNTHETIC,
            &s(&["dependent", "cinema"]),
            BuildTarget::Web,
            true,
            &mut warnings,
        )
        .unwrap();
        assert_eq!(
            web.iter().map(|e| e.id).collect::<Vec<_>>(),
            vec!["core-sim", "dependent"]
        );
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("cinema"));

        // On `pe`, `cinema` is included cleanly.
        let mut pe_warnings = Vec::new();
        let pe = resolve_first_party_plugins(
            SYNTHETIC,
            &s(&["cinema"]),
            BuildTarget::Pe,
            true,
            &mut pe_warnings,
        )
        .unwrap();
        assert_eq!(pe.iter().map(|e| e.id).collect::<Vec<_>>(), vec!["cinema"]);
        assert!(pe_warnings.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn manifest_paths_use_forward_slashes_where_windows_reads_them() {
        for (path, text) in [
            (r"C:\my engine\crates/render", r#""C:/my engine/crates/render""#),
            (r"\\server\share\engine", r#""//server/share/engine""#),
            (r"\\?\UNC\server\share", r#""\\\\?\\UNC\\server\\share""#),
        ] {
            assert_eq!(toml_path(Path::new(path)), text);
        }
    }

    #[test]
    fn paths_too_long_for_windows_are_named() {
        let folder = |length: usize| PathBuf::from("x".repeat(length));
        let why = |output, target, stderr| too_long_for_windows(&folder(output), &folder(target), stderr);
        let failed = "LINK : fatal error LNK1104: cannot open file";
        assert!(why(259, 20, "").unwrap().contains("--output"));
        assert!(why(200, 207, failed).unwrap().contains("--target-dir"));
        for (output, target, stderr) in [(258, 20, ""), (200, 207, "error[E0432]"), (60, 67, failed)] {
            assert_eq!(why(output, target, stderr), None);
        }
    }

    #[test]
    fn crate_name_and_external_plugin_validation_rejects_bad_inputs() {
        assert_eq!(validate_crate_name("my-plugin_1").unwrap(), "my_plugin_1");
        for bad in [
            "",
            "1bad",
            "bad--name",
            "bad-",
            "bad/name",
            "struct",
            "world",
            "render",
            "engine",
        ] {
            assert!(
                validate_crate_name(bad).is_err(),
                "expected {bad:?} to be rejected"
            );
        }

        let tmp = TempDir::new("ext-val");
        // Path traversal rejected
        let traversal = ThirdPartyPluginSpec {
            crate_name: "my_ext".into(),
            path: tmp.0.join("../escape"),
        };
        assert!(
            validate_external_plugin(&traversal)
                .unwrap_err()
                .to_string()
                .contains("path traversal")
        );

        // Missing Cargo.toml rejected
        let no_manifest = tmp.0.join("empty-crate");
        fs::create_dir_all(&no_manifest).unwrap();
        assert!(
            validate_external_plugin(&ThirdPartyPluginSpec {
                crate_name: "my_ext".into(),
                path: no_manifest.clone(),
            })
            .unwrap_err()
            .to_string()
            .contains("missing Cargo.toml")
        );

        // Corrupt Cargo.toml without [package] rejected
        let bad_manifest = tmp.0.join("bad-crate");
        fs::create_dir_all(&bad_manifest).unwrap();
        fs::write(bad_manifest.join("Cargo.toml"), "[workspace]\n").unwrap();
        assert!(
            validate_external_plugin(&ThirdPartyPluginSpec {
                crate_name: "my_ext".into(),
                path: bad_manifest,
            })
            .unwrap_err()
            .to_string()
            .contains("invalid Cargo.toml")
        );

        // Valid external crate with render feature detected
        let good = tmp.0.join("good-crate");
        fs::create_dir_all(&good).unwrap();
        fs::write(
            good.join("Cargo.toml"),
            "[package]\nname = \"good-crate\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\ndefault = []\nrender = []\n",
        )
        .unwrap();
        let resolved = validate_external_plugin(&ThirdPartyPluginSpec {
            crate_name: "good_crate".into(),
            path: good.clone(),
        })
        .unwrap();
        assert_eq!(resolved.package_name, "good-crate");
        assert_eq!(resolved.rust_ident, "good_crate");
        assert!(resolved.supports_render);
        assert!(!resolved.supports_author);

        // Duplicate Rust identifiers rejected (hyphen vs underscore collision)
        let dup_err = resolve_third_party_plugins(
            &[
                ThirdPartyPluginSpec {
                    crate_name: "good-crate".into(),
                    path: good.clone(),
                },
                ThirdPartyPluginSpec {
                    crate_name: "good_crate".into(),
                    path: good,
                },
            ],
            &[],
        )
        .unwrap_err();
        assert!(dup_err.to_string().contains("duplicate"));
    }

    #[test]
    fn generated_manifests_isolate_target_dependencies() {
        let root = resolve_engine_root(None).unwrap();
        let ocean = *lookup_catalog("ocean").unwrap();

        let web_toml = render_cargo_toml("pe-custom-web", BuildTarget::Web, &root, &[ocean], &[]);
        assert!(web_toml.contains("crate-type = [\"cdylib\", \"rlib\"]"));
        assert!(web_toml.contains("wasm-bindgen = \"0.2\""));
        assert!(web_toml.contains("pe-ocean = {"));
        assert!(web_toml.contains("features = [\"render\"]"));
        assert!(web_toml.contains("[profile.web]"));
        assert!(web_toml.contains("opt-level = \"z\""));
        assert!(web_toml.contains("lto = true"));
        assert!(web_toml.contains("codegen-units = 1"));
        assert!(!web_toml.contains("engine = {"));
        assert!(!web_toml.contains("pe-vfx"));
        assert!(!web_toml.contains("pe-navigation"));
        assert!(!web_toml.contains("crates/interface"));
        let navigation = *lookup_catalog("navigation").unwrap();
        let web_nav_toml = render_cargo_toml("pe-custom-web", BuildTarget::Web, &root, &[navigation], &[]);
        assert!(web_nav_toml.contains("[profile.web.package.pe-navigation]\nopt-level = \"s\""));
        let fast = all_for_speed(&web_nav_toml);
        assert!(fast.contains("pe-navigation = {") && fast.ends_with("[profile.web]\ninherits = \"release\"\nopt-level = 3\nstrip = \"debuginfo\"\nlto = true\ncodegen-units = 1\n"), "{fast}");

        let ui = *lookup_catalog("ui").unwrap();
        let web_ui_toml = render_cargo_toml("pe-custom-web", BuildTarget::Web, &root, &[ui], &[]);
        assert!(web_ui_toml.contains("pe-ui = {"));
        assert!(web_ui_toml.contains("features = [\"render\"]"));
        assert!(!web_ui_toml.contains("crates/interface"));

        let desktop_toml =
            render_cargo_toml("pe-custom-desktop", BuildTarget::Desktop, &root, &[ocean], &[]);
        assert!(desktop_toml.contains("crates/desktop\", default-features = false }"));
        assert!(desktop_toml.contains("render = {"));
        assert!(desktop_toml.contains("world = {"));
        assert!(desktop_toml.contains("pe-ocean = {"));
        assert!(desktop_toml.contains("features = [\"render\"]"));
        assert!(!desktop_toml.contains("engine = {"));
        assert!(!desktop_toml.contains("wasm-bindgen"));
        assert!(!desktop_toml.contains("crates/interface"));

        let pe_toml = render_cargo_toml("pe-custom-pe", BuildTarget::Pe, &root, &[ocean], &[]);
        assert!(pe_toml.contains("crates/pe\", default-features = false, features = [] }"), "{pe_toml}");
        let network = *lookup_catalog("network").unwrap();
        let hosting = render_cargo_toml("pe-custom-pe", BuildTarget::Pe, &root, &[ocean, network], &[]);
        assert!(hosting.contains("default-features = false, features = [\"network\"] }"), "{hosting}");
        // It is the engine's own command line, so that no command is missing from it.
        let pe_main = render_entry_source(BuildTarget::Pe, &[ocean], &[]);
        assert!(pe_main.contains("pe::launch(register_plugins, Some("), "{pe_main}");
        assert!(pe_main.contains("pe_ocean::register_all();"));
        assert!(pe_toml.contains("features = [\"author\"]"));
        assert!(!pe_toml.contains("crates/render"));
        assert!(!pe_toml.contains("wgpu"));

        // The modeler with its bakers only makes assets. A game that asks for
        // it by mistake is built without it.
        for target in [BuildTarget::Web, BuildTarget::Desktop] {
            let mut told = vec![];
            let ids = ["ocean", "modeler", "importers"].map(str::to_owned);
            let chosen = resolve_first_party_plugins(PLUGIN_CATALOG, &ids, target, true, &mut told).unwrap();
            let toml = render_cargo_toml("pe-custom-game", target, &root, &chosen, &[]);
            assert!(toml.contains("pe-ocean = {") && !toml.contains("pe-modeler") && !toml.contains("pe-importers"), "{toml}");
            assert!(told.iter().any(|t| t.contains("'modeler' does not support")), "{told:?}");
        }
        // Authoring only. No game has it.
        for toml in [web_toml, web_ui_toml, desktop_toml, pe_toml] {
            assert!(!toml.contains("\"path-tracer\""));
        }
    }

    #[test]
    fn custom_build_copies_engine_rust_toolchain_toml() {
        let root = resolve_engine_root(None).unwrap();
        let engine_tc = root.join("rust-toolchain.toml");
        if !engine_tc.is_file() {
            return;
        }
        let tmp = TempDir::new("copies-rust-toolchain");
        let out_dir = tmp.0.join("out");
        let res = run(CustomBuildRequest {
            project: None,
            target: BuildTarget::Pe,
            output: out_dir.clone(),
            selection: PluginSelection::Explicit(vec!["navigation".into()]),
            add_plugins: vec![],
            compile: false,
            release: false,
            speed: false,
            force: false,
            offline: false,
            engine_root: Some(root.clone()),
            target_dir: None,
        })
        .unwrap();
        assert_eq!(res["ok"], Value::Bool(true));
        let copied = out_dir.join("rust-toolchain.toml");
        assert!(copied.is_file(), "expected rust-toolchain.toml in custom build output");
        assert_eq!(
            fs::read_to_string(&copied).unwrap(),
            fs::read_to_string(&engine_tc).unwrap()
        );
    }
}
