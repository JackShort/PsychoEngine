use super::*;
use geometry::{Proxy, add, cross, inverse, proxy, scale, sub, turn};
use graph::Layout;
use recipe::{Assembly, names};

fn padded(items: impl Iterator<Item = Value>, count: usize, empty: Value) -> Value {
    let mut rows: Vec<_> = items.collect();
    rows.resize(count.max(rows.len()), empty);
    Value::Array(rows)
}

fn appearance(name: &str) -> (V, [f64; 4]) {
    match name {
        "glass" => ([0.55, 0.82, 0.89], [0.13, 0.01, 0.78, 0.10]),
        "metal" => ([0.26, 0.32, 0.35], [0.32, 0.91, 0., 0.10]),
        "concrete" => ([0.57, 0.55, 0.49], [0.89, 0.02, 0., 0.18]),
        "wood" => ([0.53, 0.29, 0.12], [0.68, 0., 0., 0.22]),
        "brick" => ([0.52, 0.17, 0.06], [0.78, 0.01, 0., 0.19]),
        "ceramic" => ([0.87, 0.68, 0.43], [0.25, 0.01, 0.04, 0.07]),
        "ice" => ([0.57, 0.81, 0.91], [0.19, 0., 0.62, 0.16]),
        "crystal" => ([0.46, 0.27, 0.77], [0.15, 0.12, 0.52, 0.12]),
        _ => ([0.68, 0.54, 0.39], [0.81, 0.01, 0., 0.26]),
    }
}

fn debris(a: &Assembly, revision: u32) -> Result<Value> {
    let kinds: BTreeSet<&str> = a
        .parts
        .iter()
        .map(|p| p.profile.as_str())
        .chain(a.joins.iter().map(|j| j.material.as_str()))
        .collect();
    let empty = json!({});
    let effects = a.effects.as_ref().unwrap_or(&empty);
    let palette = presentation::read(effects, &kinds)?;
    let presets = author::presets();
    let mut styles = vec![];
    let mut finish = vec![];
    let mut counts = vec![];
    for &name in &kinds {
        let p = &presets[name]["cosmetic"];
        let row = palette.and_then(|colors| colors.get(name));
        let (c, f, style, count) = presentation::resolve(row, p, appearance(name))?;
        styles.push(json!([c[0], c[1], c[2], style]));
        finish.push(json!(f));
        counts.push(json!(count));
    }
    require(
        kinds.len() <= MAX_DEBRIS_PALETTE,
        &format!("Debris palette exceeds {MAX_DEBRIS_PALETTE} materials"),
    )?;
    let palette_len = kinds.len().max(DEBRIS_PALETTE);
    styles.resize(palette_len, json!([0, 0, 0, 0]));
    finish.resize(palette_len, json!([0, 0, 0, 0]));
    counts.resize(palette_len, json!(0));
    let materials = padded(kinds.iter().map(|k| json!(tag(&json!(k)))), palette_len, json!(0));
    let mut values = json!({"revision":revision,"materials":materials,"styles":styles,"finish":finish,
            "counts":counts,"capacity":a.capacity});
    presentation::apply(effects, &mut values)?;
    Ok(values)
}

fn holder(a: &Assembly, i: usize) -> Value {
    if a.free {
        Value::Null
    } else {
        json!(format!("{}.pin{i}", a.name))
    }
}
/// The ID of the body for a set of parts. It names them by mask, or in a wide assembly by a hash of
/// their names, which stays the same when parts are added elsewhere.
fn body(a: &Assembly, m: &PartSet) -> String {
    if let [mask] = m.words() {
        return format!("{}.piece{mask:x}", a.name);
    }
    let hash = digest(&json!([a.name, "body", names(&a.parts, m)]));
    format!("{}.piece-{}", a.name, &hash[..16])
}

pub fn recipe(a: &Assembly, doc: &Value) -> Value {
    // The geometry CLI can still cook, inspect and recut the individual
    // regions. All part IDs and explicit interface IDs are retained.
    let regions = doc["pieces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            let mut r = json!({"id":x["id"],"source":{"kind":"box","centre":x["centre"],
               "size":x["size"],"material":x["id"]}});
            for k in ["material", "properties"] {
                if let Some(v) = x.get(k) {
                    r[k] = v.clone();
                }
            }
            r
        })
        .collect::<Vec<_>>();
    let groups = doc["groups"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| json!({"id":k,"members":v}))
        .collect::<Vec<_>>();
    let mut recipe = json!({"id":a.name,"material":doc["material"].as_str().unwrap_or("stone"),
          "regions":regions,"groups":groups,"anchors":a.anchors,
          "joins":a.joins.iter().map(|j|&j.value).collect::<Vec<_>>(),
          "budgets":{"activeBodies":a.active,"releasesPerTick":a.rate,"cosmeticPieces":a.capacity}});
    if let Some(settings) = doc.get("properties") {
        recipe["properties"] = settings.clone()
    }
    if let Some(settings) = &a.effects {
        recipe["effects"] = settings.clone()
    }
    recipe
}
fn visual(a: &Assembly, m: &PartSet, p: &Proxy) -> Value {
    let mut parts = vec![];
    for piece in m.iter().map(|i| &a.parts[i]) {
        let orientation = inverse(p.q);
        let relative = turn(orientation, sub(piece.centre, p.pivot));
        let edge = piece.size.into_iter().fold(0.5f64, f64::min) * 0.018;
        parts.push(json!({"kind":"box","size":piece.size,"color":piece.tint,
                         "translation":relative,"rotation":orientation,"bevel":edge}));
    }
    json!({"kind":"group","parts":parts})
}

struct Bodies {
    records: Value,
    actors: Value,
    declared: Value,
    publication: Value,
    owners: Vec<Value>,
    warnings: Vec<Value>,
    parts: usize,
}
impl Bodies {
    fn new(a: &Assembly, l: &Layout) -> Self {
        let loose: Vec<_> = l.loose.iter().map(|m| (m, body(a, m))).collect();
        let owners = (0..a.parts.len())
            .map(|i| {
                if l.static_mask.has(i) {
                    holder(a, i)
                } else {
                    json!(loose.iter().find(|(m, _)| m.has(i)).unwrap().1)
                }
            })
            .collect();
        Self {
            records: json!({}),
            actors: json!({}),
            declared: json!({}),
            publication: json!({}),
            owners,
            warnings: vec![],
            parts: 0,
        }
    }
    fn insert(
        &mut self,
        a: &Assembly,
        name: &str,
        m: &PartSet,
        origin: V,
        dynamic: bool,
        plan: Option<&hull::Plan>,
    ) -> Result<()> {
        let mut p = proxy(&a.parts, m, dynamic)?;
        let solid = a.parts[0].solid.is_some();
        let exact = plan.and_then(|c| c.selected(m));
        let principal = if exact.is_some() {
            // The complete support surface can use the mass centre as
            // pivot. Keep the inertia basis independent of the model axes.
            let axes = p.q;
            p.q = UNIT;
            p.offset = ZERO;
            p.pivot = p.centre;
            p.excess = 0.;
            axes
        } else if solid {
            geometry::fit(&a.parts, m, &mut p)?
        } else {
            UNIT
        };
        let at = add(a.rest, p.pivot);
        let active = self.owners.iter().any(|v| v == name);
        let material = &a.parts[m.first().unwrap()].physics;
        let mut config = json!({"kind":if dynamic{"dynamic"}else{"kinematic"},
              "shape":{"type":"box","halfExtents":p.half},"layer":16,"mask":u32::MAX,
              "friction":material["friction"],"restitution":material["restitution"],"enabled":active});
        if let Some(h) = exact {
            config["shape"] = h.shape(p.pivot, p.q);
        }
        if !dynamic && a.parts.len() > N {
            // Parts that are held in place touch their neighbours in every tick. In a large
            // building that is a thousand contacts and more that nobody needs.
            config["group"] = json!(tag(&json!([a.name, "held"])));
        }
        if dynamic {
            let velocity = add(a.velocity, cross(a.spin, sub(p.centre, origin)));
            config["mass"] = json!(p.mass);
            config["inertia"] = json!(p.inertia);
            if solid || exact.is_some() {
                config["inertiaOrientation"] = json!(principal);
            }
            config["centerOfMass"] = json!(p.offset);
            config["velocity"] = json!(velocity);
            config["angularVelocity"] = json!(a.spin);
            if let Some(policy) = &a.body {
                for (key, value) in policy.as_object().unwrap() {
                    config[key] = value.clone();
                }
            }
        }
        self.records[name] = json!({"Node":{"owner":a.name,"members":m}});
        self.actors[name] = json!({"at":at,"rotation":p.q,"visible":active,"body":config,
                                "visual":visual(a,m,&p)});
        self.declared[name] = json!({"members":m,"pivot":p.pivot,"rotation":p.q,
                        "centre":if dynamic{p.centre}else{p.pivot},"dynamic":dynamic});
        self.publication[name] = json!({"parts":names(&a.parts,m),"pivot":p.pivot,"rotation":p.q,
            "centre":p.centre,"centerOfMass":p.offset,"mass":p.mass,"half":p.half,
            "excessRatio":p.excess,"inertia":if dynamic{json!(p.inertia)}else{Value::Null}});
        if solid || exact.is_some() {
            let coverage = if let Some(h) = exact {
                self.publication[name]
                    .as_object_mut()
                    .unwrap()
                    .remove("half");
                self.publication[name]["shape"] =
                    json!(if h.compound() { "compound" } else { "convex" });
                h.ratio
            } else {
                8. * p.half[0] * p.half[1] * p.half[2] / p.volume
            };
            self.publication[name]["coverage"] = json!(coverage);
            if dynamic {
                self.publication[name]["inertiaOrientation"] = json!(principal);
            }
            if coverage < 0.6 {
                self.warnings
                    .push(json!({"code":"proxy.reduced","body":name,"coverage":coverage}));
            }
        }
        self.parts += m.count() as usize;
        if p.excess > 0.1 {
            self.warnings
                .push(json!({"code":"proxy.excess","body":name,"excessRatio":p.excess}));
        }
        Ok(())
    }
}

pub struct Outcome {
    pub binding: Value,
    pub case: Value,
    pub report: Value,
}

pub fn compile(a: &Assembly, l: &Layout, source: &str) -> Result<Outcome> {
    compile_with_plan(a, l, source, None)
}

pub fn compile_with_plan(
    a: &Assembly,
    l: &Layout,
    source: &str,
    plan: Option<&hull::Plan>,
) -> Result<Outcome> {
    let intact = proxy(&a.parts, &PartSet::first_n(a.parts.len()), false)?;
    let revision = u32::from_str_radix(&source[..8], 16).unwrap().max(1);
    let mut b = Bodies::new(a, l);
    let n = a.parts.len();
    let hold = (0..n).map(|i| holder(a, i)).collect::<Vec<_>>();
    for (i, v) in hold.iter().enumerate() {
        if let Some(k) = v.as_str() {
            b.insert(a, k, &PartSet::one(n, i), intact.centre, false, plan)?;
        }
    }
    let bodies: Vec<String> = l.slots.iter().map(|m| body(a, m)).collect();
    for (m, name) in l.slots.iter().zip(&bodies) {
        require(
            b.declared.get(name).is_none(),
            "Two bodies share an ID. Rename the assembly",
        )?;
        b.insert(a, name, m, intact.centre, true, plan)?;
    }
    if !l.complete && !a.split {
        let slots = if a.search { a.limit } else { l.slots.len() };
        b.warnings
            .push(json!({"code":"pool.incomplete","slots":slots}))
    }
    if !a.free && !l.loose.is_empty() {
        b.warnings.push(json!({"code":"unanchored","sets":l.loose}))
    }
    let keys = a.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>();
    let bonds = a
        .joins
        .iter()
        .map(|j| (&j.label, j.key))
        .collect::<BTreeMap<_, _>>();
    // Contact attribution and repair query the tight bounds of the visible
    // material. The mass centroid and a fitted holder can be elsewhere.
    let centres = a.parts.iter().map(|p| {
        if let Some(region) = &p.solid {
            let (lo, hi) = solid::bounds(region.vertices.iter().copied());
            scale(add(lo, hi), 0.5)
        } else {
            p.centre
        }
    });
    let frame = |name: &String, label: &str| b.declared[name][label].clone();
    let mut collection = json!({
       "count":n,"bonds":a.joins.len(),"revision":revision,"free":a.free,
       "part":padded(a.parts.iter().map(|p|json!(p.key)),N,json!(0)),
       "local":padded(centres.map(|v|json!(v)),N,json!(ZERO)),
       "radius":padded(a.parts.iter().map(|p|json!(scale(p.size,0.5))),N,json!(ZERO)),
       "material":padded(a.parts.iter().map(|p|json!(tag(&json!(p.profile)))),N,json!(0)),
       "hold":padded(hold.iter().cloned(),N,Value::Null),
       "rest":a.rest,"rotation":UNIT,"support":a.support,"original":a.pins,
       "active":a.active,"rate":a.rate,"impulseScale":a.impulse,
       "impactRadius":a.radius,"impactFloor":a.floor,"layer":16,"mask":u32::MAX
    });
    if a.split {
        collection["split"] = json!(true);
    }
    if plan.is_some() && !a.free {
        let field = |label: &str, empty: Value| {
            padded(
                hold.iter()
                    .map(|key| b.declared[key.as_str().unwrap()][label].clone()),
                N,
                empty,
            )
        };
        collection["holderFrames"] = json!(true);
        collection["holderPivot"] = field("pivot", json!(ZERO));
        collection["holderRotation"] = field("rotation", json!(UNIT));
    }
    let thresholds = padded(a.joins.iter().map(|j| json!(j.strength)), B, json!(0));
    // Rows without a bond have the form of the others.
    let mut blank = Edge::default();
    blank.fit(n);
    let links = json!({
       "id":padded(a.joins.iter().map(|j|json!(j.key)),B,json!(0)),
       "edge":padded(a.joins.iter().map(|j|j.written(n)),B,blank.to_json()),
       "centre":padded(a.joins.iter().map(|j|json!(j.centre)),B,json!(ZERO)),
       "material":padded(a.joins.iter().map(|j|json!(tag(&json!(j.material)))),B,json!(0)),
       "threshold":thresholds,"original":thresholds,
       "retention":padded(a.joins.iter().map(|j|json!(j.retention)),B,json!(0)),
       "brittle":padded(a.joins.iter().map(|j|json!(j.brittle)),B,json!(0))
    });
    let dispatch = json!({
       "now":padded(b.owners.iter().cloned(),N,Value::Null),
       "supported":l.static_mask,"pins":a.pins,"goalPins":a.pins,
       "poolSize":l.slots.len(),"load":l.loose.len(),
       "members":padded(l.slots.iter().map(|m|json!(m)),P,json!(PartSet::sized(n))),
       "bodies":padded(bodies.iter().map(|id|json!(id)),P,Value::Null),
       "centre":padded(bodies.iter().map(|id|frame(id,"pivot")),P,json!(ZERO)),
       "orientation":padded(bodies.iter().map(|id|frame(id,"rotation")),P,json!(UNIT))
    });
    let mut controller = json!({"target":a.name,"revision":revision,"rest":a.rest,"rotation":UNIT,
        "support":a.support,"bodies":b.declared,"groups":a.groups,"n":n,"bonds":bonds});
    if a.query_motion {
        controller["motion"] = json!("query");
    }
    b.records[&a.name] = json!({"Collection":collection,"Links":links,"Dispatch":dispatch,
        "History":{},"ContactTail":{},"Scheduled":{},"Debris":debris(a,revision)?});
    if let Some(policy) = fragment_policy(a)? {
        b.records[&a.name]["FragmentPolicy"] = policy
    }
    let mut entities = vec![json!({"id":a.name,"components":b.records[&a.name]})];
    if let Some(s) = &a.support {
        // Supply the frame at identity for the independent one-tick probe.
        entities.push(json!({"id":s,"at":ZERO,"components":{},
                  "body":{"kind":"kinematic","shape":{"type":"box","halfExtents":[0.1,0.1,0.1]},
                          "mask":0,"terrain":false}}));
    }
    for (id, x) in b.actors.as_object().unwrap() {
        entities.push(json!({"id":id,"at":x["at"],"rotation":x["rotation"],
                             "body":x["body"],"components":b.records[id]}));
    }
    let case = json!({"entities":entities,"ticks":1,"terrain":{"form":"void","water":"dry"},
        "calls":[{"tick":1,"method":"inspect","args":{"target":a.name}}]});
    let binding = json!({"target":a.name,"source":source,"controller":controller,"records":b.records,
        "actors":b.actors,"publication":b.publication,"allConnectedSubsets":l.complete,
        "initialOwners":b.owners,"slots":l.slots.len(),"keys":keys,"anchors":hold});
    let report = json!({"ok":true,"id":a.name,"revision":revision,"hash":source,
        "parts":n,"joins":a.joins.len(),"massKg":intact.mass,"volumeM3":intact.volume,
        "massCentre":intact.centre,"estimatedTriangles":b.parts*12,
        "slots":l.slots.len(),"active":l.loose.len(),"actors":entities.len()-1,
        "complete":l.complete,"warnings":b.warnings,"selection":l.summary});
    Ok(Outcome {
        binding,
        case,
        report,
    })
}
// A single material may shed different chip types on different joints.
// Keep the physics material ID stable for selectors. Only store exceptions.
fn fragment_policy(a: &Assembly) -> Result<Option<Value>> {
    let mut rules = BTreeMap::new();
    let presets = author::presets();
    for (key, kind, physics) in a
        .parts
        .iter()
        .map(|p| (p.key, p.profile.as_str(), &p.physics))
        .chain(
            a.joins
                .iter()
                .map(|j| (j.key, j.material.as_str(), &j.physics)),
        )
    {
        let profile = &physics["cosmetic"];
        let base = &presets[kind]["cosmetic"];
        if profile == base {
            continue;
        }
        let row = a.effects.as_ref().and_then(|v| v["palette"].get(kind));
        let style = row.and_then(|r| r.get("style"));
        let count = row.and_then(|r| r.get("count"));
        if (style.is_some() || profile["style"] == base["style"])
            && (count.is_some() || profile["count"] == base["count"])
        {
            continue;
        }
        let (_, _, style, n) = presentation::resolve(row, profile, appearance(kind))?;
        require(
            rules.insert(key, (style, n)).is_none(),
            "Duplicate cosmetic source",
        )?;
    }
    if rules.is_empty() {
        return Ok(None);
    }
    Ok(Some(json!({"length":rules.len(),
       "keys":padded(rules.keys().map(|x|json!(x)),N+B,json!(0)),
       "styles":padded(rules.values().map(|(style,_)|json!(style)),N+B,json!(0)),
       "counts":padded(rules.values().map(|(_,n)|json!(n)),N+B,json!(0))
    })))
}
