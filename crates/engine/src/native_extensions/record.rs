//! A native project pin contains no executable, path or trust decision.
use super::*;
use semver::Version;
use world::plugins::simulation::{
    Field, Kind, Method,
    exchange::{self, Record},
};

pub const PROFILE: &str = "native-process-v1";
pub const ABI: u32 = 1;
pub const MAX_METHODS: usize = 16;
pub const MAX_CASES: usize = 16;
pub const MAX_BYTES: usize = 256 * 1024;
pub const MAX_MS: u32 = 2_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Limits {
    pub timeout_ms: u32,
    pub input_bytes: usize,
    pub output_bytes: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Manifest {
    pub version: String,
    pub abi: u32,
    pub profile: String,
    pub binary_sha256: String,
    pub limits: Limits,
    pub methods: Map<String, Method>,
    #[serde(default)]
    pub capabilities: Set<String>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields, rename_all = "camelCase")]
pub enum Web {
    #[default]
    NativeOnly,
    Bake {
        method: String,
        outputs: Map<String, Binding>,
    },
    Portable {
        plugin: String,
        digest: String,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialOrd, Ord, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Property {
    Translation,
    Rotation,
    Scale,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialOrd, Ord, PartialEq, Eq)]
#[serde(tag = "target", deny_unknown_fields, rename_all = "camelCase")]
pub enum Binding {
    Transform { entity: String, property: Property },
    State { key: String },
}
impl Binding {
    pub fn permission(&self) -> &'static str {
        match self {
            Self::Transform { .. } => "bake.transform",
            Self::State { .. } => "bake.state",
        }
    }
    fn check(&self, field: &Field) -> Result<()> {
        match self {
            Self::Transform { entity, property } => {
                id(entity)?;
                let k = match property {
                    Property::Rotation => Kind::Quat,
                    _ => Kind::Vec3,
                };
                ensure!(
                    field.kind == k && field.count.is_none(),
                    "a {property:?} bake requires a single {k:?} value"
                );
            }
            Self::State { key } => {
                id(key)?;
                ensure!(
                    !matches!(
                        key.as_str(),
                        "constructor" | "prototype" | "then" | "toJSON"
                    ),
                    "reserved state field"
                );
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub method: String,
    pub args: Value,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Proof {
    pub pin: String,
    pub cases: Vec<Case>,
    pub results: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portable_runtime: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub manifest: Manifest,
    pub grants: Set<String>,
    #[serde(default)]
    pub web: Web,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proof: Option<Proof>,
}

pub fn hash<T: Serialize>(value: &T) -> Result<String> {
    let mut v = serde_json::to_value(value)?;
    v.sort_all_objects();
    Ok(crate::pack::sha(&serde_json::to_vec(&v)?))
}
pub fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}
pub fn record(fields: &Map<String, Field>) -> Result<Record> {
    Record::new(fields).map_err(anyhow::Error::msg)
}
pub fn pack(layout: &Record, value: &Value) -> Result<Vec<u32>> {
    layout.pack(value).map_err(anyhow::Error::msg)
}

impl Manifest {
    pub fn check(&self, name: &str) -> Result<()> {
        id(name)?;
        ensure!(
            !matches!(name, "constructor" | "prototype" | "then" | "toJSON"),
            "reserved identifier"
        );
        ensure!(
            self.abi == ABI && self.profile == PROFILE,
            "expected ABI 1 native-process-v1"
        );
        ensure!(
            self.version.len() <= 80 && Version::parse(&self.version).is_ok(),
            "expected a semantic version"
        );
        ensure!(
            digest(&self.binary_sha256),
            "binarySha256 needs 64 lowercase SHA-256 digits"
        );
        ensure!(
            self.capabilities
                .iter()
                .all(|c| matches!(c.as_str(), "bake.transform" | "bake.state")),
            "undeclared native bake permission"
        );
        let l = &self.limits;
        ensure!(
            (10..=MAX_MS).contains(&l.timeout_ms)
                && (128..=MAX_BYTES).contains(&l.input_bytes)
                && (128..=MAX_BYTES).contains(&l.output_bytes),
            "native limits require 10..2000 ms and 128..262144 bytes per direction"
        );
        ensure!(
            (1..=MAX_METHODS).contains(&self.methods.len()),
            "declare 1..16 native methods"
        );
        exchange::check_methods(&self.methods).map_err(anyhow::Error::msg)?;
        ensure!(
            serde_json::to_vec(self)?.len() <= 64 * 1024,
            "native manifest exceeds 64 KiB"
        );
        Ok(())
    }
    pub fn identity(&self, name: &str) -> Result<String> {
        hash(&json!({"id":name,"manifest":self}))
    }
    pub fn requested(&self) -> Set<String> {
        self.methods
            .keys()
            .map(|k| format!("call.{k}"))
            .chain(self.capabilities.iter().cloned())
            .collect()
    }
    pub fn interface(&self) -> Result<Value> {
        let mut methods = json!({});
        for (k, m) in &self.methods {
            methods[k] = json!({"token":exchange::token(k),"grant":format!("call.{k}"),
                "inputWords":record(&m.params)?.words(),"outputWords":record(&m.results)?.words(),
                "params":m.params.keys().collect::<Vec<_>>(),"results":m.results.keys().collect::<Vec<_>>()});
        }
        Ok(methods)
    }
}

impl Pin {
    pub fn hash(&self, name: &str) -> Result<String> {
        hash(&json!({"id":name,"manifest":self.manifest,"grants":self.grants,"web":self.web}))
    }
    pub fn require(&self, grant: &str) -> Result<()> {
        if !self.grants.contains(grant) {
            return fault(
                "native_denied",
                "Missing project permission",
                json!({"grant":grant}),
            );
        }
        Ok(())
    }
    pub fn method(&self, method: &str) -> Result<&Method> {
        self.require(&format!("call.{method}"))?;
        self.manifest
            .methods
            .get(method)
            .context("undeclared native method")
    }
    pub fn enabled(&self) -> Set<&str> {
        self.grants
            .iter()
            .filter_map(|k| k.strip_prefix("call."))
            .collect()
    }
    pub fn check(&self, name: &str) -> Result<()> {
        self.manifest.check(name)?;
        ensure!(
            self.grants.is_subset(&self.manifest.requested()),
            "project grants exceed native manifest"
        );
        ensure!(
            !self.enabled().is_empty(),
            "grant at least one native method"
        );
        match &self.web {
            Web::NativeOnly => ensure!(
                self.proof.is_none(),
                "native-only dependency cannot claim portable evidence"
            ),
            Web::Bake { method, outputs } => {
                let m = self.method(method)?;
                ensure!(
                    !outputs.is_empty() && outputs.keys().eq(m.results.keys()),
                    "bind every result of the bake method"
                );
                let mut used = Set::new();
                for (out, binding) in outputs {
                    self.require(binding.permission())?;
                    binding.check(&m.results[out])?;
                    ensure!(used.insert(binding), "native bake repeats an output target");
                }
            }
            Web::Portable { plugin, digest: d } => {
                id(plugin)?;
                ensure!(digest(d), "pin the portable module digest");
            }
        }
        if let Some(proof) = &self.proof {
            ensure!(
                proof.pin == self.hash(name)?,
                "proof targets a different native pin"
            );
            ensure!(
                matches!(self.web, Web::Portable { .. }) == proof.portable_runtime.is_some(),
                "unexpected portable evidence"
            );
            ensure!(
                proof.portable_runtime.as_deref().is_none_or(digest),
                "invalid portable implementation fingerprint"
            );
            self.cases(&proof.cases)?;
            ensure!(
                proof.cases.len() == proof.results.len(),
                "native proof result count mismatch"
            );
            for (c, r) in proof.cases.iter().zip(&proof.results) {
                let m = self.method(&c.method)?;
                let layout = record(&m.results)?;
                ensure!(
                    r.as_object()
                        .is_some_and(|obj| obj.len() == m.results.len()),
                    "incomplete native proof"
                );
                pack(&layout, r)?;
            }
        }
        ensure!(
            serde_json::to_vec(self)?.len() <= 512 * 1024,
            "native pin and proofs exceed 512 KiB"
        );
        Ok(())
    }
    pub fn cases(&self, cases: &[Case]) -> Result<()> {
        ensure!(
            (1..=MAX_CASES).contains(&cases.len()),
            "supply 1..16 typed cases"
        );
        let mut tested = Set::new();
        for c in cases {
            let m = self.method(&c.method)?;
            pack(&record(&m.params)?, &c.args)?;
            tested.insert(c.method.as_str());
        }
        match &self.web {
            Web::NativeOnly => bail!("native-only pin has no web proof"),
            Web::Bake { method, .. } => ensure!(
                cases.len() == 1 && cases[0].method == *method,
                "bake proof must match the declared method"
            ),
            Web::Portable { .. } => {
                ensure!(tested == self.enabled(), "test every enabled native method")
            }
        }
        Ok(())
    }
}
