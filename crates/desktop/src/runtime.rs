//! The game, its renderer and the content stream. This is the native
//! counterpart of the browser worker in `web/runtime.mjs` and keeps its
//! order of operations: change-only controls, fixed 60 Hz steps from a carry
//! accumulator, a draw, then at most a few stream jobs.
use crate::bundle::{Bundle, Res};
use crate::levels::{CellFeed, LevelBundle, Levels, Tick};
use player::{CameraController, Game, Packet, PlanarRenderer, Renderer};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    time::Instant,
};
use winit::window::Window;

pub fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}
fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v.is_finite() { v.clamp(lo, hi) } else { lo.max(0f64.min(hi)) }
}

pub enum View {
    Spatial(Renderer),
    Planar(PlanarRenderer),
}
macro_rules! both {
    ($self:expr, $r:ident => $body:expr) => {
        match $self {
            View::Spatial($r) => $body,
            View::Planar($r) => $body,
        }
    };
}
impl View {
    pub fn spatial(&mut self) -> Option<&mut Renderer> {
        match self {
            View::Spatial(r) => Some(r),
            View::Planar(_) => None,
        }
    }
    pub fn interface_load(&mut self, pack: &[u8]) -> Res<String> {
        both!(self, r => r.interface_load(pack))
    }
    pub fn interface_frame(&mut self, data: &str) -> Res<()> {
        both!(self, r => r.interface_frame(data))
    }
    pub fn interface_feedback(&mut self) -> String {
        both!(self, r => r.interface_feedback())
    }
    pub fn interface_snapshot(&self) -> String {
        both!(self, r => r.interface_snapshot())
    }
    pub fn interface_restore(&mut self, data: &str) -> Res<()> {
        both!(self, r => r.interface_restore(data))
    }
    pub fn draw(&mut self, game: &Game, options: &str) -> Res<bool> {
        both!(self, r => r.draw(game, options))
    }
    pub fn report(&self) -> Value {
        parse(&both!(self, r => r.report()))
    }
    pub fn matrix(&self) -> Vec<f32> {
        both!(self, r => r.matrix())
    }
    pub fn timings(&self) -> Vec<f32> {
        both!(self, r => r.timings())
    }
    pub fn frame_number(&self) -> u32 {
        both!(self, r => r.frame_number())
    }
    pub fn pump(&self) {
        both!(self, r => r.pump())
    }
    pub fn request_capture(&mut self) {
        both!(self, r => r.request_capture())
    }
    pub fn take_capture(&mut self) -> Res<Option<player::Image8>> {
        both!(self, r => r.take_capture())
    }
    /// The live output mode. The planar renderer always presents SDR.
    pub fn output_report(&self) -> Value {
        match self {
            View::Spatial(r) => r.output_report(),
            View::Planar(_) => serde_json::json!({"mode": "sdr", "reason": "the planar renderer presents SDR"}),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
    pub resolve_width: u32,
    pub resolve_height: u32,
    pub scale: f64,
}

#[derive(Default)]
pub struct FrameArgs {
    pub elapsed: f64,
    pub speed: f64,
    pub cut: bool,
    pub rebuild: bool,
    pub time: f64,
    pub sequence: u32,
    pub menu: bool,
    pub defer_detail: bool,
    pub interface: Option<Value>,
    pub stop_at_tick: Option<u32>,
    pub input: Option<Map<String, Value>>,
    pub pulse: Option<Map<String, Value>>,
    pub selected: Vec<u32>,
    pub camera: Option<Value>,
    pub reduced_motion: bool,
}
pub struct FrameOut {
    pub tick: u32,
    pub frame: u32,
    pub alpha: f64,
    pub interface: Option<Value>,
    pub camera_arm: Option<Value>,
    pub matrix: Vec<f32>,
    /// The screen area of each local player's view, when the frame was split.
    pub views: Option<Value>,
}
pub struct Snapshot {
    pub tick: u32,
    pub record: String,
    pub hud: Value,
    pub interface: Option<String>,
}
pub enum Event {
    State {
        hud: Value,
        events: Vec<Value>,
        all: bool,
        listener: Option<Value>,
        /// Occlusion rows for the mixer, measured beside the game.
        acoustics: Option<Value>,
    },
    Notice {
        text: String,
        reason: String,
    },
    Level(Value),
    LevelCameras(Vec<Value>),
    Statistics {
        gpu: Vec<f32>,
        report: Value,
        level: Option<String>,
        tick: u32,
    },
}

struct MaterialRequest {
    slot: u32,
    edge: u32,
    extra: bool,
    flags: u32,
}
enum Loaded {
    Page(u32),
    Material { slot: u32, edge: u32, extra: bool },
    Background,
    /// A virtual page's masked tiles, prepared in the renderer's block format.
    Virtual { slot: u32, name: String, mask: u32, format: u32 },
}
/// Virtual page jobs at once, apart from the mesh and material stream.
const VIRTUAL_JOBS: usize = 2;
struct Item {
    /// A page id, or `-1 - slot` for a material layer.
    id: i64,
    edge: u32,
    packet: Packet,
    offset: u32,
    background: bool,
}

pub struct Runtime {
    pub bundle: Bundle,
    window: Arc<Window>,
    pub source: Value,
    pub game: Game,
    pub view: Option<View>,
    scenery: Value,
    scenery_text: String,
    base: Vec<u8>,
    humans: Vec<u8>,
    horses: Vec<u8>,
    coarse: Option<Vec<u8>>,
    sky: Option<Vec<u8>>,
    interface: Option<Vec<u8>>,
    pub planar: bool,
    pub compact: bool,
    /// Display output requested of the renderer: auto, sdr or hdr.
    pub output: String,
    size: Size,
    scripted: bool,
    // Simulation pacing.
    carry: f64,
    control_key: Option<String>,
    cut_tick: i64,
    view_cut_tick: i64,
    must_refresh: bool,
    last_hud: i64,
    events_index: usize,
    rebuild_level: bool,
    level_held: bool,
    pub suspended: bool,
    recoveries: u32,
    // Levels.
    levels: Option<Levels>,
    cells: Option<CellFeed>,
    level_catalog: Map<String, Value>,
    level_terrain: Value,
    level_prefix: String,
    // Camera arm.
    arm: Option<CameraController>,
    arm_active: bool,
    // Controls.
    layout: String,
    pub remap: Map<String, Value>,
    // Content stream.
    generation: u64,
    held: HashSet<u32>,
    failed: HashSet<i64>,
    complete: VecDeque<Item>,
    requests: Vec<MaterialRequest>,
    /// Virtual pages in flight or prepared, failed pages, prepared tiles.
    virtual_pending: HashSet<String>,
    virtual_failed: HashSet<String>,
    virtual_ready: VecDeque<(u32, String, Vec<u8>)>,
    virtual_active: usize,
    background: bool,
    active: usize,
    tx: Sender<(u64, Loaded, Res<Vec<u8>>)>,
    rx: Receiver<(u64, Loaded, Res<Vec<u8>>)>,
    events: Vec<Event>,
    origin: Instant,
    /// Live occlusion under graphMix.spatial, opened once the mixer's graphs are ready.
    pub occlusion: Option<crate::audio::occlusion::Occlusion>,
}

pub struct World {
    pub game: Value,
    pub mapping: Option<Value>,
    pub presentation: Value,
    pub initial: Value,
    pub cameras: Vec<(String, Value)>,
    pub simulation: String,
}

/// The lens of every camera entity, as the interface names them.
fn lenses(entities: &Value) -> Vec<(String, Value)> {
    entities
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let c = &e["components"];
            let mut lens = c["Camera"].as_object()?.clone();
            lens.insert("eye".into(), c["Transform"]["translation"].clone());
            Some((e["id"].as_str()?.to_string(), Value::Object(lens)))
        })
        .collect()
}

impl Runtime {
    /// Read and verify the opening files, create the game and its renderer.
    pub fn start(
        bundle: Bundle,
        window: Arc<Window>,
        compact: bool,
        size: Size,
        output: &str,
        mut progress: impl FnMut(f64, &str),
    ) -> Res<(Self, World)> {
        let manifest = &bundle.manifest;
        let planar = manifest["renderer"] == "planar";
        progress(0.12, "Loading game files");
        let world = bundle.text("world.json")?;
        let code = bundle.read("orders.psbc")?;
        let optional = |name: &str| -> Res<Option<Vec<u8>>> {
            if !planar && bundle.has(name) {
                bundle.read(name).map(Some)
            } else {
                Ok(None)
            }
        };
        let (scenery_text, base) = if planar {
            (r#"{"materials":[],"pages":[],"actors":[]}"#.to_string(), vec![])
        } else {
            (
                bundle.text("scenery.json")?,
                bundle.read("scenery/foundation.mesh")?,
            )
        };
        let coarse = optional("materials/coarse.mat")?;
        let humans = optional("actors/human.act")?.unwrap_or_default();
        let horses = optional("actors/horse.act")?.unwrap_or_default();
        let sky = optional("world.sky")?;
        let interface = if bundle.has("interface.pui") {
            Some(bundle.read("interface.pui")?)
        } else {
            None
        };
        let source = parse(&world);
        let game = Game::new(&world, &code)?;
        let (tx, rx) = channel();
        let mut this = Self {
            window,
            scenery: parse(&scenery_text),
            scenery_text,
            base,
            humans,
            horses,
            coarse,
            sky,
            interface,
            planar,
            compact,
            output: output.to_string(),
            size,
            scripted: !source["game"]["play"].is_null(),
            source,
            game,
            view: None,
            carry: 0.,
            control_key: None,
            cut_tick: -1,
            view_cut_tick: -1,
            must_refresh: true,
            last_hud: -90,
            events_index: 0,
            rebuild_level: false,
            level_held: false,
            suspended: false,
            recoveries: 0,
            levels: None,
            cells: None,
            level_catalog: Map::new(),
            level_terrain: Value::Null,
            level_prefix: String::new(),
            arm: None,
            arm_active: false,
            layout: "null".into(),
            remap: Map::new(),
            generation: 0,
            held: HashSet::new(),
            failed: HashSet::new(),
            complete: VecDeque::new(),
            requests: vec![],
            virtual_pending: HashSet::new(),
            virtual_failed: HashSet::new(),
            virtual_ready: VecDeque::new(),
            virtual_active: 0,
            background: false,
            active: 0,
            tx,
            rx,
            events: vec![],
            origin: Instant::now(),
            occlusion: None,
            bundle,
        };
        if !this.source["game"]["play"]["levels"].is_null() {
            let index = parse(&this.bundle.text("levels.json").map_err(|_| "Missing level index")?);
            let catalog = &this.source["game"]["play"]["levels"];
            let listed = catalog["scenes"].as_object().ok_or("Level index mismatch")?;
            let levels = Levels::new(index, &this.bundle)?;
            let null = Value::Null;
            if levels.index["initial"] != parse(&this.game.level_status())["id"]
                || levels.index.get("cancelInput").unwrap_or(&null)
                    != catalog.get("cancelInput").unwrap_or(&null)
                || !levels.streamed()
                    && (levels.index["scenes"].as_object().map(Map::len) != Some(listed.len())
                        || listed.keys().any(|id| levels.index["scenes"].get(id).is_none()))
            {
                return Err("Level index mismatch".into());
            }
            for e in this.source["scene"]["entities"].as_array().into_iter().flatten() {
                if let Some(id) = e["id"].as_str() {
                    this.level_catalog.insert(id.into(), e.clone());
                }
            }
            this.level_terrain = this.source["game"]["terrain"].clone();
            this.cells = levels.streamed().then(CellFeed::default);
            this.levels = Some(levels);
            this.select_level();
        }
        progress(0.48, "Preparing the world");
        let initial = parse(&this.game.hud());
        let mapping = if this.interface.is_some() {
            Some(this.resolve_controls(Map::new(), true)?)
        } else {
            None
        };
        let world = World {
            game: this.source["game"].clone(),
            mapping,
            presentation: this.bundle.manifest["presentation"].clone(),
            initial,
            cameras: lenses(&this.source["scene"]["entities"]),
            simulation: parse(&this.game.status())["simulation"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        };
        progress(0.66, if planar { "Preparing sprites" } else { "Preparing lighting" });
        this.connect()?;
        Ok((this, world))
    }
    pub fn now(&self) -> f64 {
        self.origin.elapsed().as_secs_f64() * 1000.
    }
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
    fn notice(&mut self, text: &str, reason: String) {
        self.events.push(Event::Notice {
            text: text.into(),
            reason,
        });
    }
    fn next_generation(&mut self) -> u64 {
        // Discard partial detail alongside completed jobs. Its GPU upload
        // state belongs to the previous material set and is never inherited.
        self.complete.clear();
        self.background = false;
        self.virtual_pending.clear();
        self.virtual_failed.clear();
        self.virtual_ready.clear();
        self.generation += 1;
        self.generation
    }
    fn select_level(&mut self) {
        let header = parse(&self.game.level_header());
        let entities: Vec<Value> = header["ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| self.level_catalog.get(id.as_str()?).cloned())
            .collect();
        self.source["scene"]["scene"] = header["scene"].clone();
        self.source["scene"]["entities"] = Value::Array(entities);
        let scene = header["scene"].as_str().unwrap_or_default();
        let terrain = match &self.source["game"]["play"]["levels"]["scenes"][scene]["terrain"] {
            // A streamed world's shell has no ground. The cell renderer draws it.
            _ if self.cells.is_some() => {
                let mut void = self.level_terrain.clone();
                void["form"] = json!("void");
                void
            }
            Value::Null => self.level_terrain.clone(),
            other => other.clone(),
        };
        self.source["game"]["scene"] = header["scene"].clone();
        self.source["game"]["terrain"] = terrain;
        self.source["game"]["environment"] = header["environment"].clone();
    }
    fn publish_level(&mut self, bundle: Option<LevelBundle>) {
        self.arm = None;
        self.arm_active = false;
        if let Some(bundle) = bundle {
            self.next_generation();
            self.held.clear();
            self.held.insert(0);
            self.failed.clear();
            self.select_level();
            // Keep the interface's named lens list in step with resident scenery.
            let cameras = lenses(&self.source["scene"]["entities"])
                .into_iter()
                .map(|(id, mut lens)| {
                    lens["id"] = json!(id);
                    lens
                })
                .collect();
            self.events.push(Event::LevelCameras(cameras));
            self.level_prefix = bundle.prefix;
            self.scenery = bundle.scenery;
            self.scenery_text = bundle.raw;
            self.base = bundle.base;
            self.coarse = bundle.materials;
            self.sky = bundle.sky;
            let resident = self
                .view
                .as_mut()
                .and_then(View::spatial)
                .map(|r| r.resident_materials());
            self.queue_materials(resident);
        }
        self.must_refresh = true;
        self.rebuild_level = true;
        self.level_held = false;
        self.cut_tick = -1;
        self.control_key = None;
    }
    /// Create the device and every resident resource. Also used after a
    /// lost device and when the quality profile changes.
    pub fn connect(&mut self) -> Res<()> {
        self.next_generation();
        self.held.clear();
        self.failed.clear();
        let restore = match (&self.interface, &self.view) {
            (Some(_), Some(view)) => Some(view.interface_snapshot()),
            _ => None,
        };
        self.arm = None;
        self.arm_active = false;
        // Release the old surface before another one is made for the window.
        self.view = None;
        let s = self.size;
        let mut next = if self.planar {
            View::Planar(PlanarRenderer::open(
                self.window.clone(),
                self.compact,
                s.width,
                s.height,
            )?)
        } else {
            View::Spatial(Renderer::open(
                self.window.clone(),
                &self.game,
                self.scenery_text.clone(),
                self.base.clone(),
                self.humans.clone(),
                self.horses.clone(),
                self.compact,
                s.width,
                s.height,
                s.scale as f32,
                true,
                Some([s.resolve_width, s.resolve_height]),
                Some(serde_json::json!({"output": self.output}).to_string()),
            )?)
        };
        if let Some(pack) = &self.interface {
            next.interface_load(pack)?;
            // A host drawing just the scene never submitted a UI model.
            if let Some(saved) = restore.filter(|s| !parse(s)["model"].is_null()) {
                next.interface_restore(&saved)?;
            }
        }
        let mut resident = None;
        if let Some(r) = next.spatial() {
            if let Some(sky) = &self.sky {
                r.sky(sky)?;
            }
            if let Some(coarse) = &self.coarse {
                r.materials(coarse)?;
            }
            // The coarse packet can already contain full Compact layers.
            resident = Some(r.resident_materials());
        }
        self.queue_materials(resident);
        self.view = Some(next);
        self.held.insert(0);
        self.must_refresh = true;
        Ok(())
    }
    /// Present in another output mode: a new surface configuration and
    /// pipelines, so it reconnects as a profile change does.
    pub fn set_output(&mut self, output: &str) -> Res<()> {
        if output == self.output {
            return Ok(());
        }
        self.output = output.to_string();
        self.suspended = true;
        self.connect()?;
        self.suspended = false;
        Ok(())
    }
    pub fn set_quality(&mut self, compact: bool) -> Res<()> {
        if compact == self.compact {
            return Ok(());
        }
        self.compact = compact;
        self.suspended = true;
        self.connect()?;
        self.suspended = false;
        Ok(())
    }
    /// One retry on a lost device, as on the page. `Ok(false)` is fatal.
    pub fn recover(&mut self, reason: &str) -> bool {
        if !(reason.contains("device_lost") || reason.contains("Device was lost"))
            || self.recoveries >= 2
        {
            self.suspended = true;
            return false;
        }
        self.recoveries += 1;
        self.suspended = true;
        match self.connect() {
            Ok(()) => {
                self.suspended = false;
                true
            }
            Err(_) => false,
        }
    }
    fn queue_materials(&mut self, resident: Option<Vec<u32>>) {
        let edge = if self.compact { 256 } else { 512 };
        let have = |slot: u32| {
            resident
                .as_ref()
                .and_then(|r| r.get(slot as usize))
                .copied()
                .unwrap_or(0)
        };
        self.requests.clear();
        self.background = self.sky.as_ref().is_some_and(|s| !s.is_empty())
            && !self.compact
            && self.scenery["backgroundWidth"].as_f64().is_some_and(|w| w != 0.);
        let layers: Vec<(u32, u32, u32)> = self.scenery["materials"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| {
                Some((
                    l["slot"].as_u64()? as u32,
                    l["flags"].as_u64().unwrap_or(0) as u32,
                    l["detailEdge"].as_u64().unwrap_or(0) as u32,
                ))
            })
            .collect();
        for &(slot, flags, _) in &layers {
            if have(slot) < edge {
                self.requests.push(MaterialRequest {
                    slot,
                    edge,
                    extra: false,
                    flags,
                });
            }
        }
        if !self.compact {
            for &(slot, flags, detail) in &layers {
                if detail != 0 && have(slot) < detail {
                    self.requests.push(MaterialRequest {
                        slot,
                        edge: detail,
                        extra: true,
                        flags,
                    });
                }
            }
        }
    }
    /// Reconsider outstanding layers at dispatch, after the actual camera
    /// and poses have been submitted.
    fn next_material(&mut self) -> MaterialRequest {
        let coverage = self
            .view
            .as_mut()
            .and_then(View::spatial)
            .map(|r| r.material_demand())
            .unwrap_or_default();
        const MODEL: u32 = 32;
        const FUR: u32 = 8;
        const ARMOUR: u32 = 16;
        const LEAVES: u32 = 2;
        let pending: HashSet<u32> = self
            .requests
            .iter()
            .filter(|l| !l.extra)
            .map(|l| l.slot)
            .collect();
        let (mut best, mut tier, mut score, mut tie) = (0usize, -1i32, -1f64, -1i32);
        for (i, layer) in self.requests.iter().enumerate() {
            if layer.extra && pending.contains(&layer.slot) {
                continue;
            }
            let projected = coverage.get(layer.slot as usize).copied().unwrap_or(0.) as f64;
            let shared = layer.flags & MODEL == 0;
            let area = if shared { projected.max(1. / 64.) } else { projected };
            let layer_tier = if layer.extra {
                if projected > 0. { 2 } else { 0 }
            } else if area > 0. {
                3
            } else {
                1
            };
            let category = if !shared {
                0
            } else if layer.flags & (FUR | ARMOUR) != 0 {
                2
            } else if layer.flags & LEAVES != 0 {
                1
            } else {
                0
            };
            if layer_tier > tier
                || (layer_tier == tier && (area > score || (area == score && category > tie)))
            {
                (best, tier, score, tie) = (i, layer_tier, area, category);
            }
        }
        self.requests.remove(best)
    }
    fn load(&mut self, name: String, kind: Loaded) {
        match kind {
            Loaded::Virtual { .. } => self.virtual_active += 1,
            _ => self.active += 1,
        }
        let tx = self.tx.clone();
        let generation = self.generation;
        let job = self.bundle.job(&name);
        std::thread::spawn(move || {
            let result = job.and_then(|(reader, name, pin)| {
                let bytes = reader.read(&name, &pin)?;
                // Decompress textures and build mips off the presentation thread.
                match kind {
                    Loaded::Material { .. } => player::prepare_tile(&bytes),
                    Loaded::Background => player::prepare_background(&bytes),
                    Loaded::Page(_) => Ok(bytes),
                    Loaded::Virtual { mask, format, .. } => player::prepare_virtual_page(&bytes, mask, format),
                }
            });
            let _ = tx.send((generation, kind, result));
        });
    }
    fn collect(&mut self) {
        while let Ok((generation, kind, result)) = self.rx.try_recv() {
            match kind {
                Loaded::Virtual { .. } => self.virtual_active = self.virtual_active.saturating_sub(1),
                _ => self.active = self.active.saturating_sub(1),
            }
            if generation != self.generation {
                continue;
            }
            match (kind, result) {
                (Loaded::Virtual { slot, name, .. }, Ok(packet)) => self.virtual_ready.push_back((slot, name, packet)),
                (Loaded::Virtual { name, .. }, Err(e)) => {
                    self.virtual_pending.remove(&name);
                    self.virtual_failed.insert(name);
                    self.notice("Virtual material tiles unavailable. Keeping the resident maps.", e);
                }
                (Loaded::Page(id), Ok(bytes)) => self.complete.push_back(Item {
                    id: id as i64,
                    edge: 0,
                    packet: Packet::new(bytes),
                    offset: 0,
                    background: false,
                }),
                (Loaded::Page(id), Err(e)) => {
                    self.failed.insert(id as i64);
                    self.notice("Detail unavailable. Keeping distant scenery.", e);
                }
                (Loaded::Material { slot, edge, .. }, Ok(bytes)) => self.complete.push_back(Item {
                    id: -(slot as i64) - 1,
                    edge,
                    packet: Packet::new(bytes),
                    offset: 0,
                    background: false,
                }),
                (Loaded::Material { extra, .. }, Err(e)) => self.notice(
                    if extra {
                        "Extra material detail unavailable. Keeping the resident maps."
                    } else {
                        "Using base material detail."
                    },
                    e,
                ),
                (Loaded::Background, Ok(bytes)) => self.complete.push_back(Item {
                    id: 0,
                    edge: 0,
                    packet: Packet::new(bytes),
                    offset: 0,
                    background: true,
                }),
                (Loaded::Background, Err(e)) => {
                    self.notice("Extra sky detail unavailable. Keeping the base sky.", e)
                }
            }
        }
    }
    fn settled(&self) -> bool {
        self.requests.is_empty() && self.active == 0 && self.complete.is_empty() && !self.background
    }
    fn stream(&mut self) {
        self.collect();
        let Some(View::Spatial(_)) = &self.view else {
            return;
        };
        if let Some(mut item) = self.complete.pop_front() {
            let Some(View::Spatial(r)) = &mut self.view else {
                return;
            };
            let p = &item.packet;
            let applied = if item.background {
                r.background_slice(p, item.offset)
            } else if item.id >= 0 {
                r.page(item.id as u32, p).map(|_| 0)
            } else if item.edge > 512 && p.len() > 4 && p[..4] == *b"MLV1" {
                // Keep one prepared packet and yield to ready mesh pages
                // between bounded whole-row uploads.
                r.material_slice((-1 - item.id) as u32, item.edge, p, item.offset)
            } else {
                r.materials(p).map(|_| 0) // Conventional maps or MAT1 fallback.
            };
            match applied {
                Ok(0) => {}
                Ok(offset) => {
                    item.offset = offset;
                    self.complete.push_back(item);
                }
                Err(e) if item.background => {
                    self.notice("Extra sky detail unavailable. Keeping the base sky.", e)
                }
                Err(e) => {
                    self.failed.insert(item.id);
                    self.notice("Detail unavailable. Keeping distant scenery.", e);
                }
            }
        }
        // A 2048 pair expands to 42.7 MiB with mips. Drain the conventional
        // stream first and keep at most one large decoded packet in flight.
        let extra = self.requests.first().is_some_and(|r| r.extra);
        let room = if extra { 1 } else { 2 };
        if !self.requests.is_empty() && self.active < room && self.complete.len() < room {
            let MaterialRequest { slot, edge, extra, .. } = self.next_material();
            let name = format!("{}materials/{slot}-{edge}.mat", self.level_prefix);
            self.load(name, Loaded::Material { slot, edge, extra });
        }
        if self.background && self.requests.is_empty() && self.active == 0 && self.complete.is_empty() {
            self.background = false;
            let name = format!("{}background.sky", self.level_prefix);
            self.load(name, Loaded::Background);
        }
        // Virtual tiles follow the base maps, which stand in for them meanwhile.
        if !self.requests.iter().any(|r| !r.extra) {
            self.stream_virtual();
        }
        // An evicted hierarchy page, or one refused room, may be fetched again.
        if let Some(View::Spatial(r)) = &mut self.view {
            for id in r.released() {
                self.held.remove(&id);
            }
        }
        if self.active >= 2 {
            return;
        }
        let wanted = match &self.view {
            Some(View::Spatial(r)) => r.requests(),
            _ => return,
        };
        for id in wanted {
            // At most one staged packet and two additional page jobs.
            if self.active >= 2 || self.active + self.complete.len() >= 3 {
                break;
            }
            if self.held.contains(&id) || self.failed.contains(&(id as i64)) {
                continue;
            }
            let Some(name) = self.scenery["pages"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|p| p["id"].as_u64() == Some(id as u64))
                .and_then(|p| p["name"].as_str())
            else {
                continue;
            };
            let name = format!("{}scenery/{name}.mesh", self.level_prefix);
            self.held.insert(id);
            self.load(name, Loaded::Page(id));
        }
    }
    /// Hand one prepared virtual page to the renderer and start the pages
    /// its tile feedback wants most, at most `VIRTUAL_JOBS` at once. Local
    /// files need no compressed page cache.
    fn stream_virtual(&mut self) {
        let Some(View::Spatial(r)) = &mut self.view else {
            return;
        };
        if let Some((slot, name, packet)) = self.virtual_ready.pop_front() {
            self.virtual_pending.remove(&name);
            if let Err(e) = r.virtual_tiles(slot, &packet) {
                self.notice("Virtual material tiles unavailable. Keeping the resident maps.", e);
                return;
            }
        }
        let Some(View::Spatial(r)) = &self.view else {
            return;
        };
        let (wanted, format) = (r.virtual_requests(), r.virtual_format());
        for page in wanted.chunks_exact(5) {
            if self.virtual_active >= VIRTUAL_JOBS {
                break;
            }
            let &[slot, level, x, y, mask] = page else { continue };
            let file = format!("materials/{slot}-v{level}-{x}-{y}.mat");
            if self.virtual_pending.contains(&file) || self.virtual_failed.contains(&file) {
                continue;
            }
            self.virtual_pending.insert(file.clone());
            let name = format!("{}{file}", self.level_prefix);
            self.load(name, Loaded::Virtual { slot, name: file, mask, format });
        }
    }
    fn state(&mut self, all: bool, listener: Option<Value>) {
        self.last_hud = self.game.tick() as i64;
        let hud = parse(&self.game.hud());
        let mut events = match parse(&self.game.events(if all { 0 } else { self.events_index })) {
            Value::Array(list) => list,
            _ => vec![],
        };
        self.events_index = if all { events.len() } else { self.events_index + events.len() };
        // Occlusion for the sounds now playing, measured beside the simulation.
        let eye = crate::audio::mixer::vector(&listener.as_ref().unwrap_or(&hud["play"]["camera"])["eye"]);
        let acoustics = self.occlusion.as_mut().filter(|_| !all).and_then(|o| o.measure(&self.game, eye, &mut events));
        self.events.push(Event::State {
            hud,
            events,
            all,
            listener,
            acoustics,
        });
    }
    fn changed(&mut self) {
        self.arm_active = false;
        self.carry = 0.;
        self.must_refresh = true;
        self.control_key = None;
        self.cut_tick = -1;
        self.state(true, None);
    }
    fn apply_controls(game: &mut Game, key: &mut Option<String>, input: &Map<String, Value>, pulse: Option<&Map<String, Value>>) -> Res<()> {
        match pulse {
            Some(pulse) => {
                let mut merged = input.clone();
                merged.extend(pulse.clone());
                game.controls(&Value::Object(merged).to_string())?;
                *key = None;
            }
            None => {
                let text = Value::Object(input.clone()).to_string();
                if key.as_deref() != Some(&text) {
                    game.controls(&text)?;
                    *key = Some(text);
                }
            }
        }
        Ok(())
    }
    fn step_levels(&mut self, args: &FrameArgs, steps: u32) -> Res<()> {
        let mut levels = self.levels.take().expect("levels");
        let mut outcome = Ok(());
        for i in 0..steps {
            if self.game.ended() {
                break;
            }
            let pulse = if i == 0 { args.pulse.as_ref() } else { None };
            let merged = match (&args.input, pulse) {
                (Some(input), Some(pulse)) => {
                    let mut m = input.clone();
                    m.extend(pulse.clone());
                    Some(m)
                }
                (None, Some(pulse)) => Some(pulse.clone()),
                (input, None) => input.clone(),
            };
            let (game, key) = (&mut self.game, &mut self.control_key);
            let now = self.origin.elapsed().as_secs_f64() * 1000.;
            let result = levels.tick(game, self.view.as_mut(), merged.as_ref(), now, &mut self.events, |game| {
                if let Some(input) = &merged {
                    let text = Value::Object(input.clone()).to_string();
                    if pulse.is_some() || key.as_deref() != Some(&text) {
                        game.controls(&text)?;
                    }
                    *key = if pulse.is_some() { None } else { Some(text) };
                }
                game.advance_profiled(1).map(|_| ())
            });
            match result {
                Ok(Tick::Held) => {
                    self.level_held = true;
                    self.carry = 0.;
                    break;
                }
                Ok(Tick::Loaded(bundle)) => {
                    self.level_held = false;
                    self.publish_level(bundle);
                    self.carry = 0.;
                    break;
                }
                Ok(Tick::Advanced) => {
                    self.level_held = false;
                    self.carry -= 1.;
                }
                Err(e) => {
                    outcome = Err(e);
                    break;
                }
            }
        }
        self.levels = Some(levels);
        outcome
    }
    /// One camera per local player when the game returns `views`, each with
    /// its screen area. A view's history restarts once per tick, like `camera.cut`.
    fn seat_views(&mut self, chosen: bool, menu: bool, reduced_motion: bool, alpha: f64, size: Size) -> Vec<Value> {
        // The planar renderer draws one camera.
        if chosen || menu || !self.source["game"]["play"].is_object() || !matches!(self.view, Some(View::Spatial(_))) {
            return vec![];
        }
        let Value::Array(mut views) = parse(&self.game.game_views(alpha as f32, size.width, size.height)) else { return vec![] };
        let tick = self.game.tick() as i64;
        let fresh = self.view_cut_tick != tick;
        if fresh && views.iter().any(|v| v["cut"] == true) {
            self.view_cut_tick = tick;
        }
        for v in &mut views {
            v["fov"] = json!(clamp(v["fov"].as_f64().unwrap_or(60.), 5., 155.));
            if reduced_motion {
                v["roll"] = json!(0);
            }
            v["cut"] = json!(v["cut"] == true && fresh);
        }
        views
    }
    fn resolve_arm(&mut self, lens: &Value, opts: &mut Map<String, Value>, menu: bool) -> Option<Value> {
        if lens["arm"].is_null() || menu {
            self.arm_active = false;
            return None;
        }
        opts.remove("arm");
        let mut requested = lens.clone();
        requested["fov"] = json!(clamp(lens["fov"].as_f64().unwrap_or(0.), 5., 155.));
        let Some(View::Spatial(renderer)) = &self.view else {
            self.arm_active = false;
            return Some(json!({"status":"unsupported","requested":requested,"reason":"A spring arm requires a spatial camera"}));
        };
        let begin = self.now();
        let cold = self.arm.is_none();
        // The verified foundation is already resident. Never request detail
        // pages, a physics tick or a renderer readback here.
        let (game, base) = (&self.game, &self.base);
        let arm = self.arm.get_or_insert_with(|| {
            let bytes: &[u8] = if base.len() <= CameraController::foundation_limit() { base } else { &[] };
            CameraController::new(game, renderer, bytes)
        });
        let cut = opts["cut"] == true || !self.arm_active;
        match arm.solve(game, renderer, &requested.to_string(), opts["seconds"].as_f64().unwrap_or(0.), cut) {
            Ok(text) => {
                let mut report = parse(&text);
                self.arm_active = true;
                opts.insert("eye".into(), report["resolved"]["eye"].clone());
                opts.insert("fov".into(), report["resolved"]["fov"].clone());
                report["requested"] = requested;
                report["cold"] = json!(cold);
                report["cpuMs"] = json!(self.now() - begin);
                Some(report)
            }
            Err(reason) => {
                self.arm_active = false;
                Some(json!({"status":"unavailable","requested":requested,"reason":reason}))
            }
        }
    }
    pub fn resize(&mut self, size: Size) {
        if size == self.size {
            return;
        }
        self.size = size;
        match &mut self.view {
            Some(View::Spatial(r)) => r.resize(
                size.width,
                size.height,
                size.scale as f32,
                Some(size.resolve_width),
                Some(size.resolve_height),
            ),
            Some(View::Planar(r)) => r.resize(size.width, size.height),
            None => {}
        }
    }
    /// Advance the fixed clock by the elapsed real time, then draw. `None`
    /// means the surface was not available and nothing was presented.
    pub fn frame(&mut self, size: Size, args: FrameArgs) -> Res<Option<FrameOut>> {
        if self.view.is_none() || self.suspended {
            return Ok(None);
        }
        let rate = clamp(args.speed, 0., 2.);
        if rate != 0. && !self.game.ended() {
            self.carry += clamp(args.elapsed, 0., 0.24) * 60. * rate;
            let limit = args
                .stop_at_tick
                .map_or(30, |t| t.saturating_sub(self.game.tick()));
            let steps = 30.min(self.carry.floor() as u32).min(limit);
            if steps != 0 && self.levels.is_some() {
                self.step_levels(&args, steps)?;
            } else if steps != 0 {
                let mut consumed = 0;
                if let (true, Some(input)) = (self.scripted, &args.input) {
                    if let Some(pulse) = &args.pulse {
                        Self::apply_controls(&mut self.game, &mut self.control_key, input, Some(pulse))?;
                        self.game.advance_profiled(1)?;
                        consumed = 1;
                    }
                    if steps > consumed && !self.game.ended() {
                        Self::apply_controls(&mut self.game, &mut self.control_key, input, None)?;
                    }
                }
                if steps > consumed && !self.game.ended() {
                    self.game.advance_profiled(steps - consumed)?;
                }
                self.carry -= steps as f64;
            }
        }
        self.resize(size);
        let tick = self.game.tick();
        let ended = self.game.ended();
        let alpha = if rate != 0. && !self.level_held && !ended { self.carry.min(1.) } else { 1. };
        let chosen = args.camera.as_ref().is_some_and(|c| !c.is_null());
        let mut lens = match args.camera {
            Some(lens) if !lens.is_null() => lens,
            _ if self.scripted => parse(&self.game.game_camera(alpha as f32)),
            _ => Value::Null,
        };
        let cut = lens["cut"] == true && self.cut_tick != tick as i64;
        if cut {
            self.cut_tick = tick as i64;
        }
        if lens.is_object() && self.scripted && !args.menu && args.reduced_motion {
            lens["roll"] = json!(0);
        }
        let mut opts = lens.as_object().cloned().unwrap_or_default();
        opts.insert("scale".into(), json!(size.scale));
        opts.insert("alpha".into(), json!(alpha));
        let seconds = if args.menu {
            args.time
        } else {
            tick as f64 / 60. + if rate != 0. { self.carry / 60. } else { 0. }
        };
        opts.insert("seconds".into(), json!(seconds));
        opts.insert("selected".into(), json!(args.selected));
        opts.insert("cut".into(), json!(args.cut || self.must_refresh || cut));
        opts.insert("clearGi".into(), json!(args.rebuild || self.rebuild_level));
        let views = self.seat_views(chosen, args.menu, args.reduced_motion, alpha, size);
        let split = !views.is_empty();
        if split {
            opts.insert("views".into(), Value::Array(views));
        }
        let mut camera_arm = if split { None } else { self.resolve_arm(&lens, &mut opts, args.menu) };
        let view = self.view.as_mut().expect("renderer");
        if let (Some(model), Some(_)) = (&args.interface, &self.interface) {
            view.interface_frame(&model.to_string())?;
        }
        if !view.draw(&self.game, &Value::Object(opts).to_string())? {
            return Ok(None);
        }
        let frame = view.frame_number();
        if let (Some(feed), Some(renderer)) = (&mut self.cells, view.spatial()) {
            feed.tick(&self.bundle, renderer, &self.game);
            if feed.frame % 240 == 1 {
                self.events.push(Event::Level(feed.report()));
            }
        }
        if let Some(arm) = &mut camera_arm {
            arm["tick"] = json!(tick);
            arm["frame"] = json!(frame);
        }
        // The complete coarse scene is already present. Wait for the opening
        // controls to be usable before reading or decoding close-up detail.
        if !args.defer_detail {
            self.stream();
        }
        let step = if self.scripted { 1 } else { 3 };
        if self.must_refresh
            || (tick as i64 != self.last_hud
                && ((self.last_hud - tick as i64).abs() >= step || ended || rate == 0.))
        {
            let listener = camera_arm.as_ref().map(|a| a["resolved"].clone()).filter(|v| !v.is_null());
            self.state(false, listener);
        }
        self.must_refresh = false;
        let view = self.view.as_mut().expect("renderer");
        // The first submitted frame of a resident world owns the new
        // lighting, geometry and memory figures.
        if self.rebuild_level || args.sequence & 31 == 0 {
            self.rebuild_level = false;
            let level = self
                .levels
                .is_some()
                .then(|| self.source["game"]["scene"].as_str().unwrap_or_default().to_string());
            // The report reads the latest timestamp row without taking it,
            // so it goes before the rows are drained.
            let report = view.report();
            self.events.push(Event::Statistics {
                gpu: view.timings(),
                report,
                level,
                tick,
            });
        }
        let interface = self.interface.is_some().then(|| parse(&view.interface_feedback()));
        let views = match view.spatial() {
            Some(r) if split => Some(Value::Array(parse(&r.view_layout())["views"].as_array().into_iter().flatten().map(|v| v["port"].clone()).collect())),
            _ => None,
        };
        Ok(Some(FrameOut {
            tick,
            frame,
            alpha,
            interface,
            camera_arm,
            matrix: view.matrix(),
            views,
        }))
    }
    pub fn settled_detail(&self) -> bool {
        self.settled()
    }
    pub fn checkpoint(&self) -> Snapshot {
        Snapshot {
            tick: self.game.tick(),
            record: self.game.save(),
            hud: parse(&self.game.hud()),
            interface: match (&self.interface, &self.view) {
                (Some(_), Some(view)) => Some(view.interface_snapshot()),
                _ => None,
            },
        }
    }
    fn resolve_controls(&mut self, proposal: Map<String, Value>, init: bool) -> Res<Value> {
        if init {
            let preferred = &self.bundle.manifest["presentation"]["controls"];
            let layout = if preferred.is_null() { &self.source["game"]["play"]["controls"] } else { preferred };
            self.layout = layout.to_string();
        }
        let result = parse(&self.game.bindings(&self.layout, &Value::Object(proposal.clone()).to_string())?);
        self.remap = proposal;
        Ok(result)
    }
    /// Replace or extend the saved key choices. Returns the resolved mapping.
    pub fn rebind(&mut self, reset: bool, remap: Option<&Map<String, Value>>, reference: Option<&str>, key: Option<&Value>) -> Res<Value> {
        let mut proposal = if reset { Map::new() } else { self.remap.clone() };
        if let (false, Some(extra)) = (reset, remap) {
            proposal.extend(extra.clone());
        }
        if let Some(reference) = reference {
            match key {
                Some(Value::Null) | None => {
                    proposal.remove(reference);
                }
                Some(key) => {
                    proposal.insert(reference.into(), key.clone());
                }
            }
        }
        self.resolve_controls(proposal, false)
    }
    /// Reset, restore and seek are two-phase when a level may change or UI
    /// state must be validated: replay on a private cursor, then replace the
    /// old recorder only after the required data is valid.
    fn navigate(
        &mut self,
        mutate: impl FnOnce(&mut Game) -> Res<()>,
        before_commit: Option<&mut dyn FnMut(&mut View) -> Res<()>>,
    ) -> Res<()> {
        if let Some(mut levels) = self.levels.take() {
            let now = self.now();
            let result = levels.navigate(&self.game, self.view.as_mut(), mutate, before_commit, now, &mut self.events);
            self.levels = Some(levels);
            let (next, bundle) = result?;
            self.game = next;
            self.publish_level(bundle);
        } else if let Some(before_commit) = before_commit {
            let mut next = self.game.navigation_copy()?;
            mutate(&mut next)?;
            if let Some(view) = &mut self.view {
                before_commit(view)?;
            }
            self.game = next;
        } else {
            mutate(&mut self.game)?;
        }
        self.changed();
        Ok(())
    }
    pub fn reset(&mut self, seed: u32, seat: u8) -> Res<()> {
        self.navigate(|next| next.reset(seed, seat), None)
    }
    pub fn seek(&mut self, tick: u32) -> Res<u32> {
        self.navigate(|next| next.seek(tick).map(|_| ()), None)?;
        Ok(self.game.tick())
    }
    /// Returns the tick the recording reaches. With `rewind` the game is
    /// left at tick zero so the recording can be watched.
    pub fn restore(&mut self, record: &str, rewind: bool, interface: Option<&str>) -> Res<u32> {
        let mut until = 0;
        let has_ui = self.interface.is_some();
        let mut commit = |view: &mut View| -> Res<()> {
            if let (Some(saved), true) = (interface, has_ui) {
                let prior = view.interface_snapshot();
                if let Err(e) = view.interface_restore(saved) {
                    let _ = view.interface_restore(&prior);
                    return Err(e);
                }
            }
            Ok(())
        };
        self.navigate(
            |next| {
                next.restore(record)?;
                until = next.tick();
                if rewind {
                    next.seek(0)?;
                }
                Ok(())
            },
            Some(&mut commit),
        )?;
        Ok(until)
    }
    pub fn order(&mut self, command: &Value) -> Res<u32> {
        let tick = self.game.command(&command.to_string())?;
        self.last_hud = -99;
        Ok(tick)
    }
}
