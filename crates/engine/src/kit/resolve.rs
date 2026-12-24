//! A local bundle pins one version and digest per dependency. Build the full
//! closure before any edit. Never follow filenames or URLs inside a kit.
use super::*;
fn walk(
    name: &str,
    p: &Project,
    pins: &BTreeMap<String, Value>,
    path: &mut BTreeSet<String>,
    done: &mut BTreeSet<String>,
    order: &mut Vec<String>,
) -> Result<()> {
    if done.contains(name) {
        return Ok(());
    }
    ensure!(
        path.len() < 256 && path.insert(name.into()),
        "cyclic or excessive kit dependencies at {name}"
    );
    let item = |key: &str| {
        pins.get(key)
            .or_else(|| p.kits.get(key))
            .with_context(|| format!("missing required kit {key}"))
    };
    for dep in strings(item(name)?, "requires")? {
        let (id, pin) = dep
            .split_once('@')
            .context("dependency must name id@major or id@exact")?;
        let ver = item(id)?.text("version")?;
        ensure!(
            ver == pin || ver.split('.').next() == Some(pin),
            "kit dependency mismatch for {dep}"
        );
        walk(id, p, pins, path, done, order)?;
    }
    path.remove(name);
    done.insert(name.into());
    order.push(name.into());
    Ok(())
}
fn graph(key: &str, p: &Project, pins: &BTreeMap<String, Value>) -> Result<Vec<String>> {
    let mut done = BTreeSet::new();
    let mut order = vec![];
    walk(key, p, pins, &mut BTreeSet::new(), &mut done, &mut order)?;
    ensure!(
        pins.keys().all(|id| done.contains(id)),
        "bundle contains an unrelated kit"
    );
    Ok(order)
}
pub(super) fn install(p: &mut Project, root: Value, dependencies: Option<&Value>) -> Result<Value> {
    let mut pins = BTreeMap::new();
    let name = root.text("id")?.to_string();
    pins.insert(name.clone(), root);
    if let Some(list) = dependencies {
        let list = list.as_array().context("expected dependencies array")?;
        ensure!(list.len() <= 4095, "too many bundled dependencies");
        for declaration in list {
            let kit = &declaration["manifest"];
            let key = kit.text("id")?;
            ensure!(
                world::fingerprint(kit) == declaration.text("digest")?,
                "dependency {key} has a different digest"
            );
            manifest(kit)?;
            ensure!(
                pins.insert(key.into(), kit.clone()).is_none(),
                "a bundle can only pin one version of {key}"
            );
        }
    }
    let order = graph(&name, p, &pins)?;
    let mut steps = vec![];
    for id in order {
        if let Some(kit) = pins.remove(&id) {
            let mut receipt = super::install(p, kit)?;
            if id == name {
                validate(p)?;
                if !steps.is_empty() {
                    receipt["dependencies"] = json!(steps)
                }
                return Ok(receipt);
            }
            steps.push(receipt);
        }
    }
    bail!("kit root missing")
}
pub(super) fn bundle(p: &Project, name: &str) -> Result<Value> {
    let mut order = graph(name, p, &BTreeMap::new())?;
    order.pop();
    let dep = |k: &str| json!({"manifest":p.kits[k],"digest":world::fingerprint(&p.kits[k])});
    let mut out = dep(name);
    out["dependencies"] = json!(order.iter().map(|key| dep(key)).collect::<Vec<_>>());
    ensure!(
        serde_json::to_vec(&out)?.len() <= 16 * 1024 * 1024,
        "bundle exceeds 16 MiB. Install dependencies individually."
    );
    Ok(out)
}
