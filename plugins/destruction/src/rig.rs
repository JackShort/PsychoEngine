//! A test wall of any size, driven only through JSON and the plugin traits, as a game drives it.
//! The narrow golden test was recorded with this file before part sets could grow.

use crate::DestructionPlugin;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use world::arcade::Presentation;
use world::physics::{Body, BodyAction, BodyKind, Shape};
use world::plugin::{InitCtx, PluginId, PluginRegistry, PluginState, QueryCtx, SimPlugin, TickCtx};
use world::{Entity, Physics, Project, Stage};

pub const REVISION: u32 = 4097;
pub const STONE: u32 = 106_271_751;
const HALF: [f32; 3] = [0.25, 0.25, 0.15];

/// A set of parts as scripts and components write it: an integer up to 32 parts, else words.
pub fn set(parts: impl IntoIterator<Item = usize>, count: usize) -> Value {
    let mut words = vec![0u32; count.div_ceil(32).max(1)];
    for i in parts {
        words[i / 32] |= 1 << (i % 32);
    }
    if words.len() == 1 {
        json!(words[0])
    } else {
        json!(words)
    }
}

pub fn members(set: &Value) -> BTreeSet<usize> {
    let words: Vec<u64> = match set {
        Value::Array(words) => words.iter().map(|w| w.as_u64().unwrap()).collect(),
        word => vec![word.as_u64().unwrap()],
    };
    (0..words.len() * 32)
        .filter(|i| words[i / 32] >> (i % 32) & 1 == 1)
        .collect()
}

/// How to build a wall of `cols` by `rows` blocks. Part `row * cols + col`. The lowest row is anchored.
#[derive(Clone)]
pub struct Wall {
    pub cols: usize,
    pub rows: usize,
    /// Bonds along both diagonals of every four blocks as well.
    pub braced: bool,
    /// Sets of parts with a body of their own, on top of one body for each part.
    pub groups: Vec<Vec<usize>>,
    pub singles: bool,
    pub rate: u32,
    pub active: u32,
    pub split: bool,
    pub impulse_scale: f32,
    pub debris: bool,
}

impl Wall {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            braced: true,
            groups: Vec::new(),
            singles: true,
            rate: 8,
            active: (cols * rows) as u32,
            split: false,
            impulse_scale: 0.02,
            debris: true,
        }
    }

    pub fn parts(&self) -> usize {
        self.cols * self.rows
    }

    pub fn at(&self, i: usize) -> [f32; 3] {
        let (col, row) = (i % self.cols, i / self.cols);
        [
            (col as f32 - self.cols as f32 * 0.5 + 0.5) * 0.5,
            row as f32 * 0.5 + 0.25,
            0.0,
        ]
    }

    pub fn edges(&self) -> Vec<[usize; 2]> {
        let mut edges = Vec::new();
        for i in 0..self.parts() {
            let (col, row) = (i % self.cols, i / self.cols);
            let (right, up) = (col + 1 < self.cols, row + 1 < self.rows);
            if right {
                edges.push([i, i + 1]);
            }
            if up {
                edges.push([i, i + self.cols]);
            }
            if self.braced && right && up {
                edges.push([i, i + self.cols + 1]);
                edges.push([i + 1, i + self.cols]);
            }
        }
        edges
    }

    pub fn bond(k: usize) -> u32 {
        500_001 + k as u32
    }

    pub fn part(i: usize) -> u32 {
        1_001 + i as u32
    }

    /// Bonds with one end in `group`.
    pub fn border(&self, group: &BTreeSet<usize>) -> Vec<usize> {
        let edges = self.edges();
        (0..edges.len())
            .filter(|&k| group.contains(&edges[k][0]) != group.contains(&edges[k][1]))
            .collect()
    }

    /// Every body that can come loose, with its parts.
    pub fn pool(&self) -> Vec<Vec<usize>> {
        let singles = (0..self.parts()).map(|i| vec![i]).filter(|_| self.singles);
        singles.chain(self.groups.iter().cloned()).collect()
    }

    fn frame(&self, parts: &[usize]) -> ([f32; 3], [f32; 3]) {
        let mut low = [f32::MAX; 3];
        let mut high = [f32::MIN; 3];
        for &i in parts {
            let at = self.at(i);
            for k in 0..3 {
                low[k] = low[k].min(at[k] - HALF[k]);
                high[k] = high[k].max(at[k] + HALF[k]);
            }
        }
        (
            std::array::from_fn(|k| (low[k] + high[k]) * 0.5),
            std::array::from_fn(|k| (high[k] - low[k]) * 0.5 - 0.004),
        )
    }

    pub fn build(&self) -> (Project, Physics) {
        let n = self.parts();
        let edges = self.edges();
        let pool = self.pool();
        let anchored = set(0..self.cols, n);
        let holders: Vec<String> = (0..n).map(|i| format!("wall.pin{i}")).collect();
        let bodies: Vec<String> = (0..pool.len()).map(|i| format!("wall.piece{i}")).collect();
        let mut collection = json!({
            "revision": REVISION, "count": n, "bonds": edges.len(),
            "part": (0..n).map(Self::part).collect::<Vec<_>>(),
            "local": (0..n).map(|i| self.at(i)).collect::<Vec<_>>(),
            "material": vec![STONE; n],
            "hold": holders,
            "radius": vec![HALF; n],
            "original": anchored, "active": self.active, "rate": self.rate,
            "impulseScale": self.impulse_scale, "impactRadius": 0.9, "impactFloor": 0.2,
            "layer": 16,
        });
        if self.split {
            collection["split"] = json!(true);
        }
        let edge = |[i, j]: &[usize; 2]| {
            if n <= 32 {
                json!(1u32 << i | 1u32 << j)
            } else {
                json!([i, j])
            }
        };
        let links = json!({
            "id": (0..edges.len()).map(Self::bond).collect::<Vec<_>>(),
            "edge": edges.iter().map(edge).collect::<Vec<_>>(),
            "centre": edges.iter().map(|[i, j]| {
                let (a, b) = (self.at(*i), self.at(*j));
                [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5, 0.0]
            }).collect::<Vec<_>>(),
            "material": vec![STONE; edges.len()],
            "threshold": vec![1.0; edges.len()], "original": vec![1.0; edges.len()],
            "retention": vec![0.9; edges.len()], "brittle": vec![0.5; edges.len()],
        });
        let dispatch = json!({
            "members": pool.iter().map(|p| set(p.iter().copied(), n)).collect::<Vec<_>>(),
            "bodies": bodies, "poolSize": pool.len(),
            "centre": pool.iter().map(|p| self.frame(p).0).collect::<Vec<_>>(),
            "orientation": vec![[0.0, 0.0, 0.0, 1.0]; pool.len()],
            "now": holders, "supported": set(0..n, n), "pins": anchored, "goalPins": anchored,
        });

        let mut project = world::fixtures::example();
        project.game.terrain =
            Some(serde_json::from_value(json!({"form": "flat", "water": "dry"})).unwrap());
        project.scene.entities.clear();
        let mut physics = Physics::with_body_limit(Default::default(), 40_000).unwrap();
        let mut root = entity("wall");
        let mut put = |name: &str, value: Value| {
            root.components
                .plugin_data
                .insert(format!("destruction.{name}"), value);
        };
        put("Collection", collection);
        put("Links", links);
        put("Dispatch", dispatch);
        if self.debris {
            put(
                "Debris",
                json!({
                    "revision": REVISION, "materials": [STONE], "styles": [[0.68, 0.54, 0.39, 0.0]],
                    "finish": [[0.81, 0.01, 0.0, 0.26]], "counts": [6], "splash": true,
                }),
            );
            put(
                "FragmentPolicy",
                json!({
                    "length": 2, "keys": [Self::part(0), Self::bond(0)], "styles": [1, 2], "counts": [3, 9],
                }),
            );
        }
        project.scene.entities.push(root);
        let mut add = |id: &str, parts: &[usize], kind: BodyKind| {
            let (at, half) = self.frame(parts);
            let body = Body {
                kind,
                shape: Shape::Box { half_extents: half },
                enabled: kind == BodyKind::Kinematic,
                layer: 16,
                mask: u32::MAX,
                mass: 40.0 * parts.len() as f32,
                friction: 0.7,
                restitution: 0.1,
                ..Body::default()
            };
            physics.insert(id, &body, at, [0.0, 0.0, 0.0, 1.0]).unwrap();
            let mut entity = entity(id);
            entity.components.transform.translation = at;
            entity.components.body = Some(body);
            entity.components.plugin_data.insert(
                "destruction.Node".into(),
                json!({"owner": "wall", "members": set(parts.iter().copied(), n)}),
            );
            project.scene.entities.push(entity);
        };
        for (i, id) in holders.iter().enumerate() {
            add(id, &[i], BodyKind::Kinematic);
        }
        for (parts, id) in pool.iter().zip(&bodies) {
            add(id, parts, BodyKind::Dynamic);
        }
        (project, physics)
    }

    pub fn rig(&self) -> Rig {
        let (project, physics) = self.build();
        let mut registry = PluginRegistry::new();
        registry.register(DestructionPlugin).unwrap();
        let context = InitCtx {
            project: &project,
            config: &Value::Null,
            seed: 7,
        };
        let state = DestructionPlugin.init(&context).unwrap();
        let centres = self.pool().iter().map(|p| self.frame(p).0).collect();
        Rig {
            stage: Stage::from_project(&project),
            physics,
            poses: BTreeMap::new(),
            registry,
            state,
            tick: 0,
            centres,
            swaps: 0,
        }
    }
}

fn entity(id: &str) -> Entity {
    Entity {
        id: id.into(),
        name: id.into(),
        parent: None,
        tags: Vec::new(),
        components: world::Components::default(),
    }
}

/// One running wall.
pub struct Rig {
    pub stage: Stage,
    pub physics: Physics,
    pub poses: BTreeMap<String, Presentation>,
    pub registry: PluginRegistry,
    pub state: Box<dyn PluginState>,
    pub tick: u32,
    centres: Vec<[f32; 3]>,
    pub swaps: u32,
}

impl Clone for Rig {
    fn clone(&self) -> Self {
        let mut registry = PluginRegistry::new();
        registry.register(DestructionPlugin).unwrap();
        Self {
            stage: self.stage.clone(),
            physics: self.physics.clone(),
            poses: self.poses.clone(),
            registry,
            state: self.state.clone(),
            tick: self.tick,
            centres: self.centres.clone(),
            swaps: self.swaps,
        }
    }
}

impl Rig {
    pub fn ask(&self, method: &str, mut args: Value) -> Value {
        args["target"] = json!("wall");
        let states = BTreeMap::new();
        let context = QueryCtx {
            tick: self.tick,
            seed: 7,
            stage: &self.stage,
            physics: &self.physics,
            poses: &self.poses,
            states: &states,
            registry: &self.registry,
        };
        DestructionPlugin
            .script_query(self.state.as_ref(), method, &args, &context)
            .unwrap()
    }

    pub fn send(&mut self, method: &str, mut args: Value) -> Value {
        args["target"] = json!("wall");
        args["revision"] = json!(REVISION);
        let others = BTreeMap::new();
        self.with(&others, |state, context| {
            DestructionPlugin
                .script_command(state.as_mut(), method, &args, context)
                .unwrap()
        })
    }

    fn with<T>(
        &mut self,
        others: &BTreeMap<PluginId, Box<dyn PluginState>>,
        run: impl FnOnce(&mut Box<dyn PluginState>, &mut TickCtx<'_>) -> T,
    ) -> T {
        let mut context = TickCtx {
            tick: self.tick,
            dt: 1.0 / world::HZ as f32,
            seed: 7,
            stage: &self.stage,
            physics: &mut self.physics,
            poses: &mut self.poses,
            other_states: others,
            registry: &self.registry,
        };
        run(&mut self.state, &mut context)
    }

    /// Swap the bodies the plugin asks for at this tick, as `destructionStep` does.
    fn hand_over(&mut self) {
        let plan = self.ask("handoff", json!({}));
        if plan["effective"] != json!(self.tick) {
            return;
        }
        if plan["restoring"] != json!(0)
            && plan["restoring"]
                .as_array()
                .is_none_or(|w| w.iter().any(|w| w != 0))
        {
            let check = self.ask("clearance", json!({"group": plan["restoring"]}));
            if check["clear"] == json!(false) {
                let reply = self.send("abortRestore", json!({"effective": self.tick}));
                assert_eq!(reply["accepted"], true, "{reply}");
                return;
            }
        }
        let names = |key: &str| -> Vec<Option<String>> {
            serde_json::from_value(plan[key].clone()).unwrap()
        };
        let (now, next) = (names("now"), names("next"));
        let kept: BTreeSet<&String> = next.iter().flatten().collect();
        let mut done: BTreeSet<&String> = now.iter().flatten().collect();
        for old in done.iter().filter(|id| !kept.contains(*id)) {
            self.physics.apply(old, BodyAction::Enabled(false)).unwrap();
        }
        let centre = |id: &str| match id.strip_prefix("wall.piece") {
            Some(row) => Some(self.centres[row.parse::<usize>().unwrap()]),
            None => None,
        };
        for (old, id) in now.iter().zip(&next) {
            let (Some(old), Some(id)) = (old, id) else {
                continue;
            };
            if !done.insert(id) {
                continue;
            }
            self.swaps += 1;
            let from = self.physics.pose(old).unwrap().clone();
            let (translation, rotation) = match (centre(old), centre(id)) {
                (Some(a), Some(b)) => {
                    let q = glam::Quat::from_array(from.rotation);
                    let arm = glam::Vec3::from(b) - glam::Vec3::from(a);
                    (
                        (glam::Vec3::from(from.translation) + q * arm).to_array(),
                        from.rotation,
                    )
                }
                (_, Some(b)) => (b, [0.0, 0.0, 0.0, 1.0]),
                (_, None) => {
                    // A holder never moves, so it is still at home.
                    let home = self.physics.pose(id).unwrap();
                    (home.translation, home.rotation)
                }
            };
            self.physics
                .apply(
                    id,
                    BodyAction::Teleport {
                        translation,
                        rotation,
                    },
                )
                .unwrap();
            self.physics.apply(id, BodyAction::Enabled(true)).unwrap();
            if centre(id).is_some() {
                self.physics
                    .apply(id, BodyAction::Velocity(from.velocity))
                    .unwrap();
                self.physics
                    .apply(id, BodyAction::AngularVelocity(from.angular_velocity))
                    .unwrap();
            }
        }
        let reply = self.send("commit", json!({"effective": self.tick}));
        assert_eq!(reply["accepted"], true, "{reply}");
    }

    /// Start the next tick and swap bodies. Commands of the tick go between this and `finish`.
    pub fn begin(&mut self) {
        self.tick += 1;
        self.hand_over();
    }

    pub fn finish(&mut self) -> world::Result<()> {
        let others = BTreeMap::new();
        self.with(&others, |state, context| {
            DestructionPlugin.pre_physics(state.as_mut(), context)
        })?;
        self.physics
            .step_at(&self.stage.terrain, self.stage.water_y, self.tick)?;
        self.with(&others, |state, context| {
            DestructionPlugin.post_physics(state.as_mut(), context)
        })
    }

    pub fn step(&mut self) {
        self.begin();
        self.finish()
            .unwrap_or_else(|e| panic!("tick {}: {e}", self.tick));
    }

    pub fn run(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.step();
        }
    }
}
