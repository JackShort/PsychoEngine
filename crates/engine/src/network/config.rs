use super::*;

/// A seat index travels as a JSON number and as `Command.seat: u8`, so the
/// count is a policy bound, not a wire format. Sixteen seats plus the default
/// eight spectators still fit the 32 WebSocket peers a listener or relay room
/// accepts, and three axes per seat fit the 48 fields of one control record.
pub(super) const MAX_SEATS: usize = 16;
/// Rooms of up to this many seats keep the journal and client-history
/// budgets that rooms had before larger rooms existed.
const BASE_SEATS: usize = 8;

#[derive(Clone, Serialize, Deserialize, Default, Debug)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Seat {
    pub axes: Vec<String>,
    pub entities: Vec<String>,
    pub ui: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Config {
    pub build: String,
    pub revision: String,
    pub seal: String,
    pub simulation: String,
    pub seed: u32,
    pub seats: Vec<Seat>,
    // Older room journals retain their original numeric spellings.
    #[serde(default)]
    pub portable_inputs: bool,
    pub snapshot_ticks: u32,
    pub max_prediction: u32,
    pub grace_ticks: u32,
    pub lag_ticks: u32,
    pub link: Impairment,
}
pub(super) struct Source {
    pub project: Project,
    pub code: Vec<u8>,
    pub seal: String,
}
impl Source {
    pub fn read(db: &Db, build: &str, verify_media: bool) -> Result<Self> {
        if verify_media {
            pack::verify(&jobs::locate(db, build)?)?;
        }
        let (project, code, seal) = jobs::simulation(db, build)?;
        Ok(Self {
            project,
            code,
            seal,
        })
    }
    pub fn run(&self, seed: u32) -> Result<Run> {
        let seat = if self.project.game.armies.is_empty() {
            0
        } else {
            world::PLAYER_NONE
        };
        project::run(&self.project, &self.code, seed, seat)
    }
}
impl Config {
    pub fn create(db: &Db, s: &Session, a: &Value, source: &Source) -> Result<Self> {
        let seed = a.int("seed", source.project.game.seed)?;
        let run = source.run(seed)?;
        let battle = run.state.sides > 0;
        let mut seats: Vec<Seat> = if let Some(v) = a.get("seats") {
            serde_json::from_value(v.clone())?
        } else if battle {
            (0..run.state.sides)
                .map(|n| Seat {
                    entities: run
                        .state
                        .groups
                        .iter()
                        .filter(|g| g.owner as usize == n)
                        .map(|g| g.id.clone())
                        .collect(),
                    ..Seat::default()
                })
                .collect()
        } else if let Some(play) = &source.project.game.play {
            // Share the checked authoring map with the player. The sealed
            // interface can override game.play.controls, and a movement
            // map with no explicit move flag still binds WASD.
            let build = jobs::locate(db, a.text("build")?)?;
            let data = fs::read(project::local(&build, "manifest.json")?)?;
            ensure!(pack::sha(&data) == source.seal, "network manifest changed");
            let m: Value = serde_json::from_slice(&data)?;
            let layout = m["presentation"]
                .get("controls")
                .filter(|x| !x.is_null())
                .unwrap_or(&play.controls);
            let resolved =
                interface::controls::resolve(layout, &json!({})).map_err(anyhow::Error::msg)?;
            let axes = resolved["bindings"]
                .as_array()
                .context("invalid control map")?
                .iter()
                .filter_map(|binding| binding.opt("id").map(str::to_owned))
                .collect::<BTreeSet<_>>();
            vec![Seat {
                axes: axes.into_iter().collect(),
                ui: true,
                ..Seat::default()
            }]
        } else {
            vec![Seat::default()]
        };
        seat_count(seats.len())?;
        if battle {
            ensure!(seats.len() == run.state.sides, "use one seat per army");
            for (idx, seat) in seats.iter_mut().enumerate() {
                let ids = run
                    .state
                    .groups
                    .iter()
                    .filter(|g| g.owner as usize == idx)
                    .map(|g| g.id.clone())
                    .collect::<Vec<_>>();
                ensure!(
                    seat.entities.is_empty() || seat.entities == ids,
                    "army ownership comes from the sealed build"
                );
                seat.entities = ids;
            }
        }
        if run.state.walker.is_some() {
            ensure!(seats.len() == 1, "the authored walker has one seat");
        }
        validate_seats(&seats, &run.state)?;
        let bounded = |name: &str, default, lo, hi| -> Result<u32> {
            let n = a.int(name, default)?;
            ensure!((lo..=hi).contains(&n), "{name} must be {lo}–{hi} ticks");
            Ok(n)
        };
        let link: Impairment = a
            .get("link")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        link.validate()?;
        Ok(Self {
            build: a.text("build")?.into(),
            revision: runner::resolve(db, s, a)?,
            simulation: run.simulation,
            seal: source.seal.clone(),
            seed,
            seats,
            portable_inputs: true,
            snapshot_ticks: bounded("snapshotTicks", 3, 1, 60)?,
            max_prediction: bounded("maxPrediction", 12, 1, 120)?,
            grace_ticks: bounded("graceTicks", 180, 1, 1800)?,
            lag_ticks: bounded("lagTicks", 24, 0, 120)?,
            link,
        })
    }
    /// Client IDs a room remembers, connected or not: four per seat, and
    /// never fewer than the 32 that every room had at eight seats.
    pub fn client_history(&self) -> usize {
        (self.seats.len() * 4).max(BASE_SEATS * 4)
    }
    /// Journal operations a room accepts. Each input is one operation, so a
    /// room past eight seats gets a second 10,000. The 8 MiB bound is fixed.
    pub fn journal_operations(&self) -> usize {
        10_000 * self.seats.len().div_ceil(BASE_SEATS).max(1)
    }
    pub fn handshake(&self) -> Value {
        json!({"protocol":PROTOCOL,"version":world::ENGINE_API,"simulation":self.simulation,
            "build":self.build,"manifestSha256":self.seal,"tickRate":world::HZ})
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Interest {
    pub entity: Option<String>,
    pub center: Option<[f32; 3]>,
    pub radius: Option<f32>,
    pub ids: Vec<String>,
}
impl Interest {
    pub fn validate(&self, state: &State) -> Result<()> {
        ensure!(
            !(self.entity.is_some() && self.center.is_some()),
            "use an interest entity or point"
        );
        if let Some(id) = &self.entity {
            ensure!(pose(state, id).is_some(), "unknown interest anchor {id}");
        }
        if let Some(data) = self.center {
            ensure!(
                data.iter().all(|v| v.abs() <= 100000.),
                "invalid interest center"
            );
        }
        if let Some(r) = self.radius {
            ensure!(
                r.is_finite()
                    && r > 0.
                    && r <= 100000.
                    && (self.entity.is_some() || self.center.is_some()),
                "interest radius requires a center or entity"
            );
        }
        ensure!(
            self.ids.len() <= 512 && self.ids.iter().all(|id| world::valid_id(id)),
            "invalid explicit interest IDs"
        );
        Ok(())
    }
    pub fn collect(&self, state: &State, seat: &Seat) -> Actors {
        let center = self
            .entity
            .as_deref()
            .and_then(|id| pose(state, id))
            .map(|v| v.at)
            .or(self.center);
        let mut out = BTreeMap::new();
        let mut add = |id: &str, p: Actor| {
            if !seat.entities.iter().any(|x| x == id) {
                if !self.ids.is_empty() && !self.ids.iter().any(|x| x == id) {
                    return;
                }
                if let Some(r) = self.radius
                    && !center.is_some_and(|c| distance(c, p.at) <= r)
                {
                    return;
                }
            }
            out.insert(id.into(), p);
        };
        if let Some(play) = &state.play {
            for (id, obj) in &play.poses {
                if obj.visible {
                    add(id, Actor::from(obj));
                }
            }
        }
        for g in &state.groups {
            add(&g.id, Actor::xz(g.center));
        }
        for (i, u) in state.units.iter().enumerate() {
            let g = &state.groups[u.group];
            add(&format!("{}-{:02}", g.id, i - g.first), Actor::xz(u.p));
        }
        if let Some(w) = &state.walker {
            add("player", Actor::xz(w.p));
        }
        out
    }
}
pub(super) type Actors = BTreeMap<String, Actor>;
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct Actor {
    pub at: [f32; 3],
    pub rotation: [f32; 4],
}
impl Actor {
    pub fn xz(p: world::Pos) -> Self {
        let [x, z] = p.xy();
        Self {
            at: [x, 0., z],
            rotation: [0., 0., 0., 1.],
        }
    }
    pub fn blend(&self, to: &Self, t: f32) -> Self {
        let a = glam::Quat::from_array(self.rotation);
        let b = glam::Quat::from_array(to.rotation);
        let point = glam::Vec3::from_array(self.at).lerp(to.at.into(), t);
        Self {
            at: point.to_array(),
            rotation: a.slerp(b, t).to_array(),
        }
    }
}
impl From<&world::Presentation> for Actor {
    fn from(p: &world::Presentation) -> Self {
        Self {
            at: p.translation,
            rotation: p.rotation,
        }
    }
}
pub(super) fn seat_count(seats: usize) -> Result<()> {
    ensure!(
        (1..=MAX_SEATS).contains(&seats),
        "assign one to {MAX_SEATS} seats"
    );
    Ok(())
}
pub(super) fn validate_seats(seats: &[Seat], state: &State) -> Result<()> {
    seat_count(seats.len())?;
    let mut axes = BTreeSet::new();
    let mut owners = BTreeSet::new();
    let mut ui = false;
    for seat in seats {
        ensure!(
            seat.entities.len() <= 512,
            "at most 512 interest anchors per seat"
        );
        ensure!(
            state.play.is_some() || seat.axes.is_empty() && !seat.ui,
            "axes and UI belong to scripted scenes"
        );
        if seat.ui {
            ui = true;
        }
        for axis in &seat.axes {
            ensure!(
                world::valid_id(axis)
                    && !matches!(axis.as_str(), "uiEvents" | "params" | "triggers")
                    && axes.insert(axis),
                "invalid or multiply assigned axis {axis}"
            );
        }
        for id in &seat.entities {
            ensure!(
                world::valid_id(id) && owners.insert(id),
                "invalid or multiply owned entity {id}"
            );
            ensure!(pose(state, id).is_some(), "unknown network entity {id}");
        }
    }
    ensure!(
        axes.len() + usize::from(ui) <= 48,
        "at most 48 control fields across all seats"
    );
    Ok(())
}
pub(super) fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    glam::Vec3::from_array(a).distance(b.into())
}
pub(super) fn pose(state: &State, id: &str) -> Option<Actor> {
    if let Some(play) = &state.play {
        return play.poses.get(id).map(Actor::from);
    }
    if id == "player"
        && let Some(w) = &state.walker
    {
        return Some(Actor::xz(w.p));
    }
    if let Some(g) = state.groups.iter().find(|g| g.id == id) {
        return Some(Actor::xz(g.center));
    }
    let (group, index) = id.rsplit_once('-')?;
    let g = state.groups.iter().find(|g| g.id == group)?;
    let n = index.parse::<usize>().ok()?;
    if n >= g.count {
        return None;
    }
    state.units.get(g.first + n).map(|u| Actor::xz(u.p))
}
