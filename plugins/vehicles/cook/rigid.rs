//! Body-frame inertia, aggregate center of mass and reusable release bodies.
use super::*;

struct Solid {
    kg: f64,
    at: V,
    diag: V,
    cross: V,
}
fn box_inertia(m: f64, half: V) -> V {
    std::array::from_fn(|i| m * (half[(i + 1) % 3].powi(2) + half[(i + 2) % 3].powi(2)) / 3.)
}
impl Solid {
    fn new(kg: f64, p: Pose, moments: V) -> Self {
        let axes = XYZ.map(|axis| rotate(p.q, axis));
        let project = |i: usize, j: usize| {
            (0..3)
                .map(|k| moments[k] * axes[k][i] * axes[k][j])
                .sum::<f64>()
        };
        let diag = std::array::from_fn(|i| project(i, i));
        let cross = std::array::from_fn(|i| project((i + 1) % 3, (i + 2) % 3));
        Self {
            kg,
            at: p.at,
            diag,
            cross,
        }
    }
    fn aggregate(items: &[Self]) -> Self {
        let kg = items.iter().map(|b| b.kg).sum::<f64>();
        let at = std::array::from_fn(|i| items.iter().map(|b| b.kg * b.at[i]).sum::<f64>() / kg);
        let (mut diag, mut cross) = (ZERO, ZERO);
        for b in items {
            for i in 0..3 {
                let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                let (x, y) = (b.at[j] - at[j], b.at[k] - at[k]);
                diag[i] += b.diag[i] + b.kg * (x * x + y * y);
                cross[i] += b.cross[i] - b.kg * x * y;
            }
        }
        Self {
            kg,
            at,
            diag,
            cross,
        }
    }
}
pub struct Rigid {
    pub body: Value,
    pub free: Vec<Value>,
    pub center: V,
    pub inertia: V,
    pub principal: V,
    pub orientation: Q,
    pub offdiag: V,
    pub mass: f64,
}
pub fn assemble(
    recipe: &Value,
    parts: &Obj,
    poses: &Poses,
    capacity: &Value,
    bindings: &mut Value,
    ext: &mut Value,
) -> R<Rigid> {
    let base = n(recipe, "mass");
    let half = vector(&recipe["halfExtents"], "halfExtents", 0.001, 500.)?;
    let origin = vector(&recipe["centerOfMass"], "centerOfMass", -1000., 1000.)?;
    let principal = if recipe["inertia"].is_null() {
        box_inertia(base, half)
    } else {
        vector(&recipe["inertia"], "inertia", 1e-12, 1e13)?
    };
    let mut fixed = vec![Solid::new(
        base,
        Pose {
            at: origin,
            q: if recipe["inertiaOrientation"].is_null() {
                IDENTITY
            } else {
                unit::<4>(&recipe["inertiaOrientation"], "inertiaOrientation")?
            },
        },
        principal,
    )];
    let mut moving = Vec::new();
    let mut free = Vec::new();
    let release_limit = capacity["releaseBodies"]
        .as_u64()
        .ok_or("Missing release capacity")? as usize;
    let mut targets = BTreeSet::from([text(&recipe["body"], "body")?.to_owned()]);
    let mut slots = Vec::new();
    let mut ids = Vec::new();
    let mut solids = Vec::new();
    let mut moments = Vec::new();
    let mut products = Vec::new();
    for (key, p) in parts {
        let pose = poses[key];
        let mass = n(p, "mass");
        let path = format!("parts/{key}");
        if !p["release"].is_null() && (mass < 0.001 || bindings.get(key).is_none()) {
            return Err(format!(
                "{path}/release needs a wheel or module with nonzero mass"
            ));
        }
        if mass == 0. {
            continue;
        }
        within(p, &path, "mass", 0.001, 1e6)?;
        let dim = vector(&p["solid"], &format!("{path}/solid"), 0.001, 500.)?;
        let local = box_inertia(mass, dim);
        let item = Solid::new(mass, pose, local);
        let Some(link) = bindings.get_mut(key) else {
            fixed.push(item);
            continue;
        };
        if moving.len() >= release_limit {
            return Err(format!(
                "{path} exceeds the {release_limit} removable body limit"
            ));
        }
        let target = if p["release"].is_null() {
            let seed = format!("{}-{key}", text(&recipe["body"], "body")?);
            format!("free-{:x}", hash(&seed))
        } else {
            name(&p["release"], &format!("{path}/release"))?.to_owned()
        };
        if !targets.insert(target.clone()) {
            return Err(format!("{path}/release duplicates body {target}"));
        }
        if parts.values().any(|kid| kid["parent"] == key.as_str()) {
            return Err(format!(
                "{path} cannot have children when removable. Bind them to a permanent mount"
            ));
        }
        link["release"] =
            json!({"target":target,"at":pose.at,"rotation":pose.q,"visual":p["visual"]["id"]});
        let offset = if link["wheel"] == true {
            capacity["modules"].as_u64().ok_or("Missing module limit")?
        } else {
            0
        };
        slots.push(json!(
            link["index"].as_u64().ok_or("Missing slot index")? + offset
        ));
        ids.push(json!(target));
        solids.push(json!([mass, pose.at[0], pose.at[1], pose.at[2]]));
        moments.push(json!(item.diag));
        products.push(json!(item.cross));
        moving.push(item);
        let child = json!({"kind":"dynamic","enabled":false,"mass":mass,"gravityScale":recipe["gravityScale"],
   "canSleep":false,"shape":{"type":"box","halfExtents":p["solid"]},"inertia":local,"ccd":true});
        free.push(json!({"id":target,"at":pose.at,"rotation":pose.q,"body":child,"name":key}));
    }
    if !moving.is_empty() {
        let nom = Solid::aggregate(&fixed);
        slots.resize(release_limit, json!(0));
        ids.resize(release_limit, Value::Null);
        solids.resize(release_limit, json!(vec![0; 4]));
        moments.resize(release_limit, json!(ZERO));
        products.resize(release_limit, json!(ZERO));
        ext["Mass"] = json!({"count":moving.len(),"base":[nom.kg,nom.at[0],nom.at[1],nom.at[2]],"inertia":nom.diag,
      "slots":slots,"free":ids,"solids":solids,"moments":moments,"fixedProducts":nom.cross,"products":products});
    }
    fixed.extend(moving);
    let props = Solid::aggregate(&fixed);
    if !(0.001..=1e6).contains(&props.kg) {
        return Err("aggregate/mass must be 0.001 to 1000000 kg".into());
    }
    let mut body = json!({"kind":"dynamic","shape":{"type":"box","halfExtents":half},
      "mass":props.kg,"canSleep":false,"gravityScale":recipe["gravityScale"],"ccd":true});
    let (moments, orientation) = principal::axes(props.diag, props.cross)
        .ok_or("aggregate/inertia requires a positive definite mass tensor")?;
    if props.kg != base || !recipe["inertia"].is_null() || origin != ZERO {
        body["centerOfMass"] = json!(props.at);
        body["inertia"] = json!(moments);
        if orientation != IDENTITY {
            body["inertiaOrientation"] = json!(orientation);
        }
    }
    Ok(Rigid {
        body,
        free,
        center: props.at,
        inertia: props.diag,
        principal: moments,
        orientation,
        offdiag: props.cross,
        mass: props.kg,
    })
}
