//! The game, its renderer and the content stream. This is the native
//! counterpart of the browser worker in `web/runtime.mjs` and keeps its
//! order of operations: change-only controls, fixed 60 Hz steps from a carry
//! accumulator, a draw, then at most a few stream jobs.
use crate::bundle::{Bundle, Res, page_file};
use crate::frame_time::FrameTimes;
use crate::levels::{LevelBundle, Levels, Tick};
use crate::play::{Passed, Play};
use render::{CameraController, Connecting, Game, Opening, Packet, PlanarRenderer, Renderer, Screen};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet, VecDeque},
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};
use winit::window::Window;
use world::elements::Elements;

pub fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}
/// Whether a list of a report holds `item`.
fn listed(list: &Value, item: &Value) -> bool {
    list.as_array().is_some_and(|l| l.contains(item))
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
/// A device that is still being opened, for either kind of renderer.
enum Device {
    Spatial(Connecting),
    Planar(Connecting<render::Flat>),
}
macro_rules! each {
    ($self:expr, $c:ident => $body:expr) => {
        match $self {
            Device::Spatial($c) => $body,
            Device::Planar($c) => $body,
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
    pub fn interface_elements(&self) -> Elements {
        both!(self, r => r.interface_elements())
    }
    pub fn interface_snapshot(&self) -> String {
        both!(self, r => r.interface_snapshot())
    }
    pub fn interface_restore(&mut self, data: &str) -> Res<()> {
        both!(self, r => r.interface_restore(data))
    }
    /// See `Renderer::draw_beside`.
    pub fn draw(&mut self, game: &Game, options: &str, meanwhile: &mut dyn FnMut()) -> Res<bool> {
        match self {
            View::Spatial(r) => Ok(r.draw_beside(game, options, meanwhile)?),
            View::Planar(r) => Ok(r.draw(game, options)?),
        }
    }
    pub fn report(&self) -> Value {
        parse(&both!(self, r => r.report()))
    }
    /// One part of what the running game has to know. See `Renderer::glance`.
    fn glance(&self, part: u32, report: &mut Value) -> bool {
        match self {
            View::Spatial(r) => r.glance(part, report),
            View::Planar(_) => {
                *report = self.report();
                true
            }
        }
    }
    pub fn timings(&self) -> Vec<f32> {
        both!(self, r => r.timings())
    }
    pub fn gpu_parts(&self) -> Vec<render::gpu_parts::Row> {
        both!(self, r => r.gpu_parts())
    }
    pub fn take_handoff(&mut self) -> Option<render::Handoff> {
        both!(self, r => r.take_handoff())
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
    pub fn take_capture(&mut self) -> Res<Option<render::Image8>> {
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

/// Quality tiers a player can name. `auto` leaves the choice to the project
/// or the graphics card.
pub const PROFILES: [&str; 5] = ["mobile", "compact", "standard", "high", "ultra"];

/// Which quality tier to ask the renderer for.
#[derive(Clone, Default)]
pub struct Quality {
    /// A tier, `auto`, or nothing for the project's own tier or Standard.
    pub tier: Option<String>,
    /// Pretend the graphics card has this many MiB.
    pub graphics_memory: Option<u32>,
}
impl Quality {
    /// A compact tier by name. `auto` is only known once the device is open.
    pub fn compact(&self) -> bool {
        matches!(self.tier.as_deref(), Some("compact" | "mobile"))
    }
    pub fn name(&self) -> &str {
        self.tier.as_deref().unwrap_or("project")
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
    pub resolve_width: u32,
    pub resolve_height: u32,
    pub scale: f64,
    /// The main scene's resolve filter. Stored with the target dimensions
    /// so device recovery and HDR output changes reapply the entire setup.
    pub anti_aliasing: &'static str,
    /// Swapchain vertical sync preference (`on`, `adaptive` or `off`).
    pub vsync: &'static str,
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
    pub look_preview: Option<render::input::LookPreviewConfig>,
    pub camera: Option<Value>,
    pub reduced_motion: bool,
    /// Shading overrides from player graphics settings and automatic relief.
    pub shading: Option<Value>,
    /// Clustered geometry LOD pixel-error multiplier (`>= 1.0`).
    pub cluster_error_scale: Option<f32>,
    /// Optional fixed sun shadow static-cache limit in MiB.
    pub shadow_cache_mib: Option<u32>,
    /// The interval the pacing policy aims for, in milliseconds.
    pub target_ms: f64,
}
pub struct FrameOut {
    pub tick: u32,
    pub frame: u32,
    pub alpha: f64,
    pub interface: Option<Value>,
    pub elements: Elements,
    pub camera_arm: Option<Value>,
    /// The screen area of each local player's view, when the frame was split.
    pub views: Option<Value>,
}
pub struct Snapshot {
    pub tick: u32,
    pub record: String,
    /// The state at this tick, so that this build opens the save at once.
    pub kept: Option<render::KeptSave>,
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
        /// Whether the mixer already has it.
        heard: bool,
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
        /// Whether the report holds everything, or only what a running game needs.
        whole: bool,
        level: Option<String>,
        tick: u32,
    },
}

struct MaterialRequest {
    slot: u32,
    edge: u32,
    /// The edge of the packet to read. Larger than `edge` when the texture
    /// pool has no room for its finest levels.
    file: u32,
    extra: bool,
    flags: u32,
    early: bool,
}

/// Under the loading screen nobody plays, and frames come 30 times a second
/// at most. One upload a frame, the rule during play, left most of each frame
/// idle and made the wait a count of frames. Upload for this long instead.
const STARTUP_UPLOADS: std::time::Duration = std::time::Duration::from_millis(12);
/// Reads at once, and the decoded bytes they may hold.
const STARTUP_READS: usize = 4;
/// How long a frame during play may go on uploading geometry pages and maps
/// whose blocks are ready, and how many maps are read at once.
const PLAY_UPLOADS: std::time::Duration = std::time::Duration::from_millis(2);
const PLAY_READS: usize = 3;
/// Geometry pages being read or waiting for their upload. They hold some 20 KB.
const PLAY_PAGES: usize = 16;
const STARTUP_BYTES: usize = 256 << 20;
/// After a restore the picture before it stays on screen until the texture tiles of the new
/// view are here, at most `HOLD_MS`. In a game just opened, up to `COMPILE_MS` go first to the
/// pipelines that ask for them. Play stands still.
const HOLD_MS: f64 = 400.;
const COMPILE_MS: f64 = 2000.;
struct Hold {
    since: f64,
    /// Set once the pipelines are ready.
    until: Option<f64>,
    draws: u32,
}

/// A single startup barrier, independent of simulation time. The target is
/// the profile's final conventional mip pyramid, not just a completed read:
/// preparing a packet and uploading its last row can be many frames apart.
pub struct Startup {
    pending: BTreeMap<u32, u32>,
    ready: usize,
    failed: usize,
    timeout_ms: f64,
    first_frame: Option<f64>,
    elapsed_ms: f64,
    done: bool,
}

impl Startup {
    fn new(options: &Value) -> Option<Self> {
        (options["waitForEarlyMaterials"] == true).then(|| Self {
            pending: BTreeMap::new(),
            ready: 0,
            failed: 0,
            timeout_ms: options["timeoutMs"].as_f64().unwrap_or(12000.).clamp(100., 60000.),
            first_frame: None,
            elapsed_ms: 0.,
            done: false,
        })
    }

    /// A lost graphics device can replace the entire queue during startup.
    /// Recompute the targets, but preserve the original deadline. Later level
    /// changes and live edits must never reopen the loading screen.
    fn queue(&mut self, layers: &[(u32, u32, u32, bool)], compact: bool, resident: &[u32]) {
        if self.done {
            return;
        }
        self.pending = layers.iter().filter(|l| l.3).map(|&(slot, _, detail, _)| {
            (slot, if compact { 256 } else { detail.max(512) })
        }).collect();
        self.ready = 0;
        self.failed = 0;
        self.update(resident);
    }

    /// Count the layers for the loading screen before a renderer exists.
    /// Only a renderer can say that none of them is missing.
    fn expect(&mut self, layers: &[(u32, u32, u32, bool)], compact: bool) {
        if !self.done {
            self.queue(layers, compact, &[]);
            self.done = false;
        }
    }

    fn update(&mut self, resident: &[u32]) {
        let before = self.pending.len();
        self.pending.retain(|&slot, edge| {
            resident.get(slot as usize).copied().unwrap_or(0) < *edge
        });
        self.ready += before - self.pending.len();
        self.done = self.pending.is_empty() || self.elapsed_ms >= self.timeout_ms;
    }

    fn presented(&mut self, now: f64, resident: &[u32]) {
        self.elapsed_ms = now - *self.first_frame.get_or_insert(now);
        self.update(resident);
    }

    /// With a small texture pool a layer is ready once it holds all it may.
    fn settle(&mut self, goals: &[u32], resident: &[u32]) {
        if self.done || goals.is_empty() {
            return;
        }
        let at = |list: &[u32], slot: u32| list.get(slot as usize).copied().unwrap_or(0);
        for (&slot, edge) in self.pending.iter_mut() {
            if *edge > 512 && at(resident, slot) >= 512 && at(goals, slot) == 0 {
                *edge = 512;
            }
        }
        self.update(resident);
    }

    fn next(requests: &[MaterialRequest], allow_extra: bool) -> Option<usize> {
        // All base requests precede the detail requests in queue_materials.
        requests.iter().position(|r| r.early && (!r.extra || allow_extra))
    }

    /// The next request to read, given how many reads are running and the
    /// edges of the maps being read or waiting for their upload.
    fn start(requests: &[MaterialRequest], active: usize, edges: &[u32]) -> Option<usize> {
        if active >= STARTUP_READS {
            return None;
        }
        // Two maps of RGBA8 with their mips, as `prepare_tile` returns them.
        let bytes = |edge: u32| edge as usize * edge as usize * 32 / 3;
        let index = Self::next(requests, edges.iter().all(|&edge| edge > 512))?;
        let held: usize = edges.iter().map(|&edge| bytes(edge)).sum();
        (edges.is_empty() || held + bytes(requests[index].edge) <= STARTUP_BYTES).then_some(index)
    }

    fn unavailable(&mut self, slot: u32, edge: u32) {
        // A failed base layer may still have a usable high-resolution packet.
        if !self.done && self.pending.get(&slot) == Some(&edge) {
            self.pending.remove(&slot);
            self.failed += 1;
        }
    }

    pub fn waiting(&self) -> bool {
        !self.done
    }

    pub fn progress(&self) -> Value {
        json!({"ready":self.ready,"total":self.ready+self.failed+self.pending.len()})
    }

    pub fn report(&self) -> Value {
        let mut report = self.progress();
        report["elapsedMs"] = json!(self.elapsed_ms);
        report["timedOut"] = json!(self.done && !self.pending.is_empty());
        if self.failed > 0 {
            report["failed"] = json!(self.failed);
        }
        report
    }
}

/// Where the time before the first frame went, in milliseconds since the
/// program began. Each stage ends when the next one starts.
#[derive(Default)]
struct Launch {
    ends: Vec<(&'static str, f64)>,
    /// When the loading screen first appeared, if the pipelines took long
    /// enough to need one.
    loading: Option<f64>,
    done: bool,
}
impl Launch {
    fn end(&mut self, stage: &'static str, at: f64) {
        if !self.done {
            self.ends.push((stage, at));
        }
    }
    /// The first presented frame closes the list. A new device or level later
    /// is not part of the launch.
    fn presented(&mut self, at: f64) {
        self.end("firstFrame", at);
        self.done = true;
    }
    fn report(&self) -> Value {
        let mut from = 0.;
        let mut stages = Map::new();
        for &(stage, at) in &self.ends {
            stages.insert(stage.into(), json!(crate::input::round3(at - from)));
            from = at;
        }
        json!({"loadingFrameMs":self.loading.map(crate::input::round3),"firstFrameMs":self.done.then_some(crate::input::round3(from)),"stagesMs":stages})
    }
}

/// Whether `prepare_tile` made this packet, and whether it holds blocks.
fn prepared(packet: &[u8]) -> bool {
    packet.starts_with(b"MLV1") || encoded(packet)
}
fn graphics_report(view: &mut View, pages: &VirtualPageStream, restored: &Value) -> Value {
    let mut report = view.report();
    if report["virtualTexture"]["enabled"] == true
        && let Some(vt) = report["virtualTexture"].as_object_mut()
    {
        vt.insert("transfer".into(), pages.report());
        if !restored.is_null() {
            vt.insert("restored".into(), restored.clone());
        }
    }
    report
}

fn encoded(packet: &[u8]) -> bool {
    packet.starts_with(b"MLB1")
}

enum Loaded {
    Page(u32),
    Material { slot: u32, edge: u32, file: u32, extra: bool },
    Background,
    /// A virtual page's masked tiles, prepared in the renderer's block format.
    Virtual {
        slot: u32,
        name: String,
        cache_key: String,
        vgen: u64,
        from_cache: bool,
    },
}
/// Virtual page jobs at once, apart from the mesh and material stream.
const VIRTUAL_JOBS: usize = 2;
/// How many to prepare at once when `offered` are wanted. After a jump of the
/// camera that is many, and every one of them shows as a coarse surface.
fn virtual_jobs(offered: usize) -> usize {
    static BURST: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let burst = *BURST.get_or_init(|| {
        std::thread::available_parallelism()
            .map_or(VIRTUAL_JOBS, |n| (n.get() / 2).max(VIRTUAL_JOBS))
    });
    if offered > VIRTUAL_JOBS { burst } else { VIRTUAL_JOBS }
}
/// Default bounded compressed virtual-page cache (256 MiB, or higher when
/// `game.budgets.rendering.virtualCacheMiB` specifies a larger pool), cleared
/// on every level change, reconnect, live swap or rollback.
const VIRTUAL_CACHE_BYTES: usize = 256 * 1024 * 1024;

/// Resolve the compressed virtual-page cache ceiling from `game.budgets` while
/// keeping `VIRTUAL_CACHE_BYTES` (256 MiB) as the floor.
pub(crate) fn virtual_cache_limit(budgets: &Value) -> usize {
    let configured_mib = serde_json::from_value::<world::budgets::Budgets>(budgets.clone())
        .ok()
        .and_then(|b| b.resolve().ok())
        .map(|r| r.rendering.virtual_cache_mib)
        .or_else(|| {
            budgets["rendering"]["virtualCacheMiB"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
        })
        .unwrap_or(0);
    let configured_bytes = (configured_mib as usize).saturating_mul(1024 * 1024);
    VIRTUAL_CACHE_BYTES.max(configured_bytes)
}

/// Parse a manifest path for a virtual material page:
/// `materials/<slot>-v<level>-<x>-<y>.mat` or
/// `levels/<20-lower-hex>/materials/<slot>-v<level>-<x>-<y>.mat`.
pub fn parse_virtual_page_name(name: &str) -> Option<(String, u32, u32, u32, u32)> {
    let (prefix, rest) = if let Some(after) = name.strip_prefix("levels/") {
        let (hex, tail) = after.split_once('/')?;
        if hex.len() != 20
            || !hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        (format!("levels/{hex}/"), tail)
    } else {
        (String::new(), name)
    };
    let stem = rest.strip_prefix("materials/")?.strip_suffix(".mat")?;
    let (slot_s, coords) = stem.split_once("-v")?;
    let mut parts = coords.split('-');
    let level_s = parts.next()?;
    let x_s = parts.next()?;
    let y_s = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let parse_u32 = |s: &str| {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            None
        } else {
            s.parse::<u32>().ok()
        }
    };
    Some((
        prefix,
        parse_u32(slot_s)?,
        parse_u32(level_s)?,
        parse_u32(x_s)?,
        parse_u32(y_s)?,
    ))
}

/// True for any manifest key that looks like a virtual page (used to catch
/// malformed entries during swap preflight rather than ignoring them).
fn looks_like_virtual_page(name: &str) -> bool {
    let tail = name
        .strip_prefix("levels/")
        .and_then(|rest| rest.split_once('/').map(|(_, t)| t))
        .unwrap_or(name);
    tail.starts_with("materials/") && tail.ends_with(".mat") && tail.contains("-v")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VirtualTransferStats {
    pub requested: u64,
    pub fetched: u64,
    pub fetched_bytes: u64,
    pub decoded: u64,
    pub hits: u64,
    pub failed: u64,
    pub applied: u64,
    pub dropped_stale: u64,
    pub cache_resets: u64,
    pub peak_cached: usize,
}

/// Manages virtual material page requests, bounded compressed LRU caching,
/// generation fencing across level changes / live swaps / rollbacks, and
/// failure suppression to prevent retry storms.
pub struct VirtualPageStream {
    generation: u64,
    pending: HashSet<String>,
    failed: HashSet<String>,
    ready: VecDeque<(u32, String, Vec<u8>)>,
    active: usize,
    cache: VecDeque<(String, Vec<u8>)>,
    cached_bytes: usize,
    cache_limit: usize,
    pub stats: VirtualTransferStats,
}

impl Default for VirtualPageStream {
    fn default() -> Self {
        Self::new(VIRTUAL_CACHE_BYTES)
    }
}

impl VirtualPageStream {
    pub fn new(cache_limit: usize) -> Self {
        Self {
            generation: 0,
            pending: HashSet::new(),
            failed: HashSet::new(),
            ready: VecDeque::new(),
            active: 0,
            cache: VecDeque::new(),
            cached_bytes: 0,
            cache_limit,
            stats: VirtualTransferStats::default(),
        }
    }

    pub fn page_file(slot: u32, level: u32, x: u32, y: u32) -> String {
        format!("materials/{slot}-v{level}-{x}-{y}.mat")
    }

    pub fn active(&self) -> usize {
        self.active
    }

    #[cfg(test)]
    pub fn cached_bytes(&self) -> usize {
        self.cached_bytes
    }

    #[cfg(test)]
    pub fn cached_pages(&self) -> usize {
        self.cache.len()
    }

    #[cfg(test)]
    pub fn is_failed(&self, file: &str) -> bool {
        self.failed.contains(file)
    }

    /// Fence all in-flight work and drop cached/pending/failed pages. Called on
    /// reconnect, level changes, live swaps, and rollbacks so reused slot IDs
    /// can never receive stale tiles from a previous build.
    pub fn reset(&mut self) -> u64 {
        self.generation += 1;
        self.pending.clear();
        self.failed.clear();
        self.ready.clear();
        self.cache.clear();
        self.cached_bytes = 0;
        self.stats.cache_resets += 1;
        self.generation
    }

    /// Resolve a renderer page request against the active bundle manifest.
    /// Returns `(relative_file, full_manifest_key)` when eligible to dispatch.
    /// A page absent from the active bundle is marked failed once so the loop
    /// never spawns repeated loader threads for it.
    pub fn resolve_request(
        &mut self,
        bundle: &Bundle,
        level_prefix: &str,
        slot: u32,
        level: u32,
        x: u32,
        y: u32,
    ) -> Option<(String, String)> {
        let file = Self::page_file(slot, level, x, y);
        if self.pending.contains(&file) || self.failed.contains(&file) {
            return None;
        }
        let full = format!("{level_prefix}{file}");
        if !bundle.has(&full) {
            self.failed.insert(file);
            self.stats.failed += 1;
            return None;
        }
        Some((file, full))
    }

    pub fn cache_get(&mut self, key: &str) -> Option<Vec<u8>> {
        let pos = self.cache.iter().position(|(k, _)| k == key)?;
        let (k, bytes) = self.cache.remove(pos)?;
        let copy = bytes.clone();
        self.cache.push_back((k, bytes));
        self.stats.hits += 1;
        Some(copy)
    }

    pub fn cache_store(&mut self, key: String, bytes: Vec<u8>) {
        if self.cache_limit == 0 || bytes.len() > self.cache_limit {
            return;
        }
        if let Some(pos) = self.cache.iter().position(|(k, _)| k == &key) {
            if let Some((_, old)) = self.cache.remove(pos) {
                self.cached_bytes = self.cached_bytes.saturating_sub(old.len());
            }
        }
        while self.cached_bytes + bytes.len() > self.cache_limit {
            let Some((_, evicted)) = self.cache.pop_front() else {
                break;
            };
            self.cached_bytes = self.cached_bytes.saturating_sub(evicted.len());
        }
        self.cached_bytes += bytes.len();
        self.stats.peak_cached = self.stats.peak_cached.max(self.cached_bytes);
        self.cache.push_back((key, bytes));
    }

    pub fn begin_job(&mut self, file: String) -> u64 {
        self.pending.insert(file);
        self.active += 1;
        self.stats.requested += 1;
        self.generation
    }

    /// Record completion of a background virtual-page decode job. Returns an
    /// error string only for current-generation failures; stale completions are
    /// silently discarded and counted in `dropped_stale`.
    pub fn finish_job(
        &mut self,
        vgen: u64,
        slot: u32,
        file: String,
        cache_key: String,
        raw_bytes: Option<Vec<u8>>,
        result: Res<Vec<u8>>,
    ) -> Option<String> {
        self.active = self.active.saturating_sub(1);
        if vgen != self.generation {
            self.stats.dropped_stale += 1;
            return None;
        }
        match result {
            Ok(packet) => {
                if let Some(raw) = raw_bytes {
                    self.stats.fetched += 1;
                    self.stats.fetched_bytes += raw.len() as u64;
                    self.cache_store(cache_key, raw);
                }
                self.stats.decoded += 1;
                self.ready.push_back((slot, file, packet));
                None
            }
            Err(e) => {
                self.pending.remove(&file);
                self.failed.insert(file);
                self.stats.failed += 1;
                Some(e)
            }
        }
    }

    pub fn take_ready(&mut self) -> Option<(u32, String, Vec<u8>)> {
        let (slot, file, packet) = self.ready.pop_front()?;
        self.pending.remove(&file);
        Some((slot, file, packet))
    }

    pub fn mark_applied(&mut self) {
        self.stats.applied += 1;
    }

    /// Record a GPU upload failure so the renderer does not request the same
    /// broken page on every subsequent frame.
    pub fn mark_apply_failed(&mut self, file: String) {
        self.pending.remove(&file);
        self.failed.insert(file);
        self.stats.failed += 1;
    }

    pub fn report(&self) -> Value {
        json!({
            "requested": self.stats.requested,
            "fetched": self.stats.fetched,
            "fetchedBytes": self.stats.fetched_bytes,
            "decoded": self.stats.decoded,
            "hits": self.stats.hits,
            "failed": self.stats.failed,
            "applied": self.stats.applied,
            "droppedStale": self.stats.dropped_stale,
            "cacheResets": self.stats.cache_resets,
            "peakCached": self.stats.peak_cached,
            "cachedBytes": self.cached_bytes,
            "cachedPages": self.cache.len(),
            "limit": self.cache_limit,
            "active": self.active,
            "ready": self.ready.len(),
            "failedPages": self.failed.len(),
        })
    }
}

/// Bounded LRU cache capacity (pages) for verified per-page cell bundles.
const STREAM_BUNDLE_CACHE_PAGES: usize = 32;

fn sha256_hex_bytes(data: &[u8]) -> String {
    use std::fmt::Write;
    Sha256::digest(data)
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

fn parse_stream_cell_key(key: &str) -> Option<(String, [i32; 2], i32, String)> {
    let stem = key.strip_prefix("stream/cells/")?.strip_suffix(".json")?;
    let rest = stem.strip_prefix('c')?;
    let mut parts = rest.split('_');
    let x = parts.next()?.parse::<i32>().ok()?;
    let y = parts.next()?.parse::<i32>().ok()?;
    let z = parts.next()?.parse::<i32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let page = [x.div_euclid(16), z.div_euclid(16)];
    let page_name = format!("p{}_{}_{}", page[0], y, page[1]);
    Some((stem.to_string(), page, y, page_name))
}

fn parse_stream_page_key(key: &str) -> Option<String> {
    let stem = key.strip_prefix("stream/pages/")?.strip_suffix(".json")?;
    stem.starts_with('p').then(|| stem.to_string())
}

/// Extract exact UTF-8 byte slices of each direct entry inside the top-level
/// `"cells"` object of a page bundle JSON, matching the exporter's SHA-256 bytes.
fn extract_bundle_cell_slices(bytes: &[u8]) -> Option<BTreeMap<String, Vec<u8>>> {
    let skip_ws = |mut i: usize| -> usize {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        i
    };
    let read_string = |start: usize| -> Option<(String, usize)> {
        if bytes.get(start) != Some(&b'"') {
            return None;
        }
        let mut i = start + 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => i += 2,
                b'"' => {
                    let s: String = serde_json::from_slice(&bytes[start..=i]).ok()?;
                    return Some((s, i + 1));
                }
                _ => i += 1,
            }
        }
        None
    };
    let skip_value = |start: usize| -> Option<usize> {
        let mut i = skip_ws(start);
        match *bytes.get(i)? {
            b'{' | b'[' => {
                let mut depth = 0usize;
                let mut in_str = false;
                while i < bytes.len() {
                    let b = bytes[i];
                    if in_str {
                        if b == b'\\' {
                            i += 2;
                            continue;
                        }
                        if b == b'"' {
                            in_str = false;
                        }
                    } else {
                        match b {
                            b'"' => in_str = true,
                            b'{' | b'[' => depth += 1,
                            b'}' | b']' => {
                                depth = depth.checked_sub(1)?;
                                if depth == 0 {
                                    return Some(i + 1);
                                }
                            }
                            _ => {}
                        }
                    }
                    i += 1;
                }
                None
            }
            b'"' => read_string(i).map(|(_, end)| end),
            _ => {
                while i < bytes.len()
                    && !matches!(bytes[i], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n')
                {
                    i += 1;
                }
                Some(i)
            }
        }
    };
    let mut i = skip_ws(0);
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws(i + 1);
    while i < bytes.len() && bytes[i] != b'}' {
        let (key, next) = read_string(i)?;
        i = skip_ws(next);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws(i + 1);
        if key == "cells" {
            if bytes.get(i) != Some(&b'{') {
                return None;
            }
            i = skip_ws(i + 1);
            let mut out = BTreeMap::new();
            while i < bytes.len() && bytes[i] != b'}' {
                let (ckey, cnext) = read_string(i)?;
                i = skip_ws(cnext);
                if bytes.get(i) != Some(&b':') {
                    return None;
                }
                let val_start = skip_ws(i + 1);
                let val_end = skip_value(val_start)?;
                out.insert(ckey, bytes[val_start..val_end].to_vec());
                i = skip_ws(val_end);
                if bytes.get(i) == Some(&b',') {
                    i = skip_ws(i + 1);
                } else {
                    break;
                }
            }
            return Some(out);
        }
        i = skip_ws(skip_value(i)?);
        if bytes.get(i) == Some(&b',') {
            i = skip_ws(i + 1);
        } else {
            break;
        }
    }
    None
}

struct CachedPageManifest {
    page_bytes: u64,
    page_sha256: String,
    bundle: Option<(String, u64, String)>,
    cells: BTreeMap<String, (u64, String)>,
}

struct CachedPageBundle {
    page: [i32; 2],
    y: i32,
    slices: BTreeMap<String, Vec<u8>>,
}

enum StreamJobKind {
    InlineCell,
    Page,
    Manifest(String),
    Bundle(String),
}

trait CellSink {
    fn cell_wants(&mut self) -> Value;
    fn cell_data(&mut self, text: &str) -> Res<()>;
}

struct RendererCellSink<'a> {
    renderer: &'a mut Renderer,
    game: &'a Game,
    /// Where the next picture is taken from, instead of the last one.
    eye: Option<[f32; 3]>,
}
impl CellSink for RendererCellSink<'_> {
    fn cell_wants(&mut self) -> Value {
        parse(&match self.eye {
            Some([x, y, z]) => self.renderer.cell_wants_at(self.game, x, y, z),
            None => self.renderer.cell_wants(self.game),
        })
    }
    fn cell_data(&mut self, text: &str) -> Res<()> {
        self.renderer.cell_data(text)
    }
}

/// Streamed-world catalogue page, paged manifest, per-page bundle and inline
/// cell package loader for the desktop player. Mirrors `CellFeed` in
/// `web/levels.mjs` with threaded SHA-256 verification and bounded bundle LRU.
pub struct StreamedCellFeed {
    limit: usize,
    every: u64,
    pub frame: u64,
    mode: Option<String>,
    bundle_cache_limit: usize,
    flight: BTreeSet<String>,
    queued: BTreeSet<String>,
    ready: VecDeque<(String, String, bool)>,
    failed: BTreeMap<String, u32>,
    manifests: BTreeMap<String, CachedPageManifest>,
    bundles: VecDeque<(String, CachedPageBundle)>,
    bytes: u64,
    installed: u64,
    manifests_loaded: u64,
    bundles_loaded: u64,
    stats: Option<Value>,
    tx: Sender<(String, StreamJobKind, Res<Vec<u8>>)>,
    rx: Receiver<(String, StreamJobKind, Res<Vec<u8>>)>,
}

impl StreamedCellFeed {
    pub fn new(index: &Value) -> Self {
        let (tx, rx) = channel();
        let mode = index["stream"]["manifest"]["mode"]
            .as_str()
            .map(String::from);
        Self {
            limit: 16,
            every: 8,
            frame: 0,
            mode,
            bundle_cache_limit: STREAM_BUNDLE_CACHE_PAGES,
            flight: BTreeSet::new(),
            queued: BTreeSet::new(),
            ready: VecDeque::new(),
            failed: BTreeMap::new(),
            manifests: BTreeMap::new(),
            bundles: VecDeque::new(),
            bytes: 0,
            installed: 0,
            manifests_loaded: 0,
            bundles_loaded: 0,
            stats: None,
            tx,
            rx,
        }
    }

    fn record_failure(&mut self, key: String) {
        *self.failed.entry(key).or_default() += 1;
    }

    fn enqueue(&mut self, key: String, payload: String, count_install: bool) {
        if self.queued.insert(key.clone()) {
            self.ready.push_back((key, payload, count_install));
        }
    }

    fn get_bundle_mut(&mut self, page_name: &str) -> Option<&CachedPageBundle> {
        let pos = self.bundles.iter().position(|(k, _)| k == page_name)?;
        if let Some(entry) = self.bundles.remove(pos) {
            self.bundles.push_back(entry);
        }
        self.bundles.back().map(|(_, b)| b)
    }

    fn cache_bundle(&mut self, page_name: String, entry: CachedPageBundle) {
        if let Some(pos) = self.bundles.iter().position(|(k, _)| k == &page_name) {
            self.bundles.remove(pos);
        }
        while self.bundles.len() >= self.bundle_cache_limit {
            self.bundles.pop_front();
        }
        self.bundles.push_back((page_name, entry));
    }

    fn uses_paged(&self, bundle: &Bundle, want: &Value, cell_key: &str, page_name: &str) -> bool {
        if self.mode.as_deref() == Some("paged") || want["mode"].as_str() == Some("paged") {
            return true;
        }
        let bkey = format!("stream/bundles/{page_name}.json");
        !bundle.has(cell_key) && bundle.has(&bkey)
    }

    fn spawn_job(&mut self, bundle: &Bundle, key: String, kind: StreamJobKind) {
        let Ok((reader, name, pin)) = bundle.job(&key) else {
            return;
        };
        self.flight.insert(key);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = reader.read(&name, &pin);
            let _ = tx.send((name, kind, result));
        });
    }

    fn handle_manifest_bytes(&mut self, key: &str, page_name: &str, bytes: &[u8]) -> Res<()> {
        let raw = std::str::from_utf8(bytes).map_err(|_| "invalid utf8 manifest".to_string())?;
        let v: Value = serde_json::from_str(raw).map_err(|e| format!("invalid manifest: {e}"))?;
        let expected_bundle = format!("stream/bundles/{page_name}.json");
        if v["version"] != 1 || v["name"].as_str() != Some(page_name) {
            return Err("invalid page manifest header".into());
        }
        let pf = &v["pageFile"];
        let (Some(page_bytes), Some(page_sha256)) =
            (pf["bytes"].as_u64(), pf["sha256"].as_str().map(String::from))
        else {
            return Err("page manifest missing pageFile digest".into());
        };
        let bundle_meta = if v["mode"].as_str() == Some("paged") {
            let b = &v["bundle"];
            let (Some(path), Some(bb), Some(bsha)) = (
                b["path"].as_str().map(String::from),
                b["bytes"].as_u64(),
                b["sha256"].as_str().map(String::from),
            ) else {
                return Err("paged manifest missing bundle digest".into());
            };
            if path != expected_bundle {
                return Err("paged manifest bundle path mismatch".into());
            }
            Some((path, bb, bsha))
        } else {
            None
        };
        let cells_obj = v["cells"].as_object().ok_or("page manifest missing cells")?;
        let mut cells = BTreeMap::new();
        for (ck, meta) in cells_obj {
            if let (Some(cb), Some(csha)) = (meta["bytes"].as_u64(), meta["sha256"].as_str()) {
                cells.insert(ck.clone(), (cb, csha.to_string()));
            }
        }
        self.manifests.insert(
            page_name.to_string(),
            CachedPageManifest {
                page_bytes,
                page_sha256,
                bundle: bundle_meta,
                cells,
            },
        );
        self.manifests_loaded += 1;
        self.enqueue(key.to_string(), raw.to_string(), false);
        Ok(())
    }

    fn handle_bundle_bytes(&mut self, page_name: &str, bytes: &[u8]) -> Res<()> {
        let Some(manifest) = self.manifests.get(page_name) else {
            return Err("missing page manifest for bundle".into());
        };
        let Some((_, exp_bytes, ref exp_sha)) = manifest.bundle else {
            return Err("manifest has no bundle entry".into());
        };
        if bytes.len() as u64 != exp_bytes || sha256_hex_bytes(bytes) != *exp_sha {
            return Err(format!("streamed bundle {page_name} failed digest verification"));
        }
        let v: Value =
            serde_json::from_slice(bytes).map_err(|e| format!("invalid bundle json: {e}"))?;
        let page_arr = v["page"].as_array().ok_or("bundle missing page coords")?;
        if v["version"] != 1 || v["name"].as_str() != Some(page_name) || page_arr.len() != 2 {
            return Err("invalid bundle header".into());
        }
        let px = page_arr[0].as_i64().ok_or("invalid bundle page x")? as i32;
        let pz = page_arr[1].as_i64().ok_or("invalid bundle page z")? as i32;
        let y = v["y"].as_i64().unwrap_or(0) as i32;
        let slices = extract_bundle_cell_slices(bytes)
            .filter(|s| !s.is_empty())
            .ok_or("empty or malformed bundle cells map")?;
        self.cache_bundle(page_name.to_string(), CachedPageBundle { page: [px, pz], y, slices });
        self.bundles_loaded += 1;
        Ok(())
    }

    fn unpack_cell_from_bundle(&mut self, key: &str, cell_id: &str, page_name: &str) {
        let Some((exp_bytes, exp_sha)) = self
            .manifests
            .get(page_name)
            .and_then(|m| m.cells.get(cell_id))
            .cloned()
        else {
            self.record_failure(key.to_string());
            return;
        };
        let Some((page, y, slice)) = self.get_bundle_mut(page_name).and_then(|b| {
            b.slices
                .get(cell_id)
                .map(|s| (b.page, b.y, s.clone()))
        }) else {
            self.record_failure(key.to_string());
            return;
        };
        if slice.len() as u64 != exp_bytes || sha256_hex_bytes(&slice) != exp_sha {
            self.record_failure(key.to_string());
            return;
        }
        let Ok(cell_raw) = String::from_utf8(slice) else {
            self.record_failure(key.to_string());
            return;
        };
        let envelope = format!(
            "{{\"version\":1,\"partial\":true,\"page\":[{},{}],\"y\":{},\"name\":{},\"cells\":{{{}:{}}}}}",
            page[0],
            page[1],
            y,
            json!(page_name),
            json!(cell_id),
            cell_raw
        );
        self.enqueue(key.to_string(), envelope, true);
    }

    fn collect(&mut self, (key, kind, result): (String, StreamJobKind, Res<Vec<u8>>)) {
        self.flight.remove(&key);
        let bytes = match result {
            Ok(b) => {
                self.bytes += b.len() as u64;
                b
            }
            Err(_) => return self.record_failure(key),
        };
        match kind {
            StreamJobKind::Manifest(page_name) => {
                if self.handle_manifest_bytes(&key, &page_name, &bytes).is_err() {
                    self.record_failure(key);
                }
            }
            StreamJobKind::Bundle(page_name) => {
                if self.handle_bundle_bytes(&page_name, &bytes).is_err() {
                    self.record_failure(key);
                }
            }
            StreamJobKind::Page => {
                if let Some(pname) = parse_stream_page_key(&key)
                    && let Some(m) = self.manifests.get(&pname)
                    && (bytes.len() as u64 != m.page_bytes
                        || sha256_hex_bytes(&bytes) != m.page_sha256)
                {
                    return self.record_failure(key);
                }
                match String::from_utf8(bytes) {
                    Ok(text) => self.enqueue(key, text, true),
                    Err(_) => self.record_failure(key),
                }
            }
            StreamJobKind::InlineCell => match String::from_utf8(bytes) {
                Ok(text) => self.enqueue(key, text, true),
                Err(_) => self.record_failure(key),
            },
        }
    }

    fn install(&mut self, sink: &mut dyn CellSink) {
        while let Ok(job) = self.rx.try_recv() {
            self.collect(job);
        }
        while let Some((key, payload, count_install)) = self.ready.pop_front() {
            self.queued.remove(&key);
            match sink.cell_data(&payload) {
                Ok(()) => {
                    if count_install {
                        self.installed += 1;
                    }
                }
                Err(_) => self.record_failure(key),
            }
        }
    }

    fn tick_sink(&mut self, bundle: &Bundle, sink: &mut dyn CellSink) {
        self.install(sink);
        let frame = self.frame;
        self.frame += 1;
        if frame % self.every == 0 {
            let want = sink.cell_wants();
            self.request(bundle, want);
        }
    }

    /// Ask for what is missing, a few files at a time. Returns how many cells
    /// and pages that is.
    fn request(&mut self, bundle: &Bundle, want: Value) -> usize {
        if want.is_null() {
            return 0;
        }
        let names = |field: &str| -> Vec<String> {
            want[field]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        };
        let want_cells = names("cells");
        let want_pages = names("pages");
        let missing = want_cells.len() + want_pages.len();
        self.stats = Some(want.clone());

        for key in want_cells {
            if self.queued.contains(&key) || self.failed.get(&key).is_some_and(|n| *n >= 3) {
                continue;
            }
            if let Some((cell_id, _, _, page_name)) = parse_stream_cell_key(&key)
                && self.uses_paged(bundle, &want, &key, &page_name)
            {
                let mkey = format!("stream/manifests/{page_name}.json");
                let bkey = format!("stream/bundles/{page_name}.json");
                if !self.manifests.contains_key(&page_name) {
                    if self.flight.len() < self.limit
                        && !self.flight.contains(&mkey)
                        && !self.failed.get(&mkey).is_some_and(|n| *n >= 3)
                    {
                        self.spawn_job(bundle, mkey, StreamJobKind::Manifest(page_name));
                    }
                    continue;
                }
                if !self.bundles.iter().any(|(k, _)| k == &page_name) {
                    if self.flight.len() < self.limit
                        && !self.flight.contains(&bkey)
                        && !self.failed.get(&bkey).is_some_and(|n| *n >= 3)
                    {
                        self.spawn_job(bundle, bkey, StreamJobKind::Bundle(page_name));
                    }
                    continue;
                }
                self.unpack_cell_from_bundle(&key, &cell_id, &page_name);
            } else {
                if self.flight.len() >= self.limit {
                    break;
                }
                if self.flight.contains(&key) {
                    continue;
                }
                self.spawn_job(bundle, key, StreamJobKind::InlineCell);
            }
        }

        for key in want_pages {
            if self.flight.len() >= self.limit {
                break;
            }
            if self.flight.contains(&key)
                || self.queued.contains(&key)
                || self.failed.get(&key).is_some_and(|n| *n >= 3)
            {
                continue;
            }
            self.spawn_job(bundle, key, StreamJobKind::Page);
        }
        missing
    }

    /// Install what arrived, then every few frames request missing pages,
    /// manifests, bundles or cells.
    pub fn tick(&mut self, bundle: &Bundle, renderer: &mut Renderer, game: &Game) {
        let mut sink = RendererCellSink { renderer, game, eye: None };
        self.tick_sink(bundle, &mut sink);
    }

    /// Load everything a picture from `eye` shows before it is drawn. Returns
    /// how many cells and pages are missing after `limit`, or because their
    /// files can't be used. `step` runs between files and can end the wait.
    pub fn finish(
        &mut self,
        bundle: &Bundle,
        renderer: &mut Renderer,
        game: &Game,
        eye: [f32; 3],
        limit: Duration,
        step: impl FnMut() -> Res<()>,
    ) -> Res<usize> {
        self.finish_sink(bundle, &mut RendererCellSink { renderer, game, eye: Some(eye) }, limit, step)
    }

    fn finish_sink(
        &mut self,
        bundle: &Bundle,
        sink: &mut dyn CellSink,
        limit: Duration,
        mut step: impl FnMut() -> Res<()>,
    ) -> Res<usize> {
        let start = Instant::now();
        loop {
            step()?;
            self.install(sink);
            let want = sink.cell_wants();
            let missing = self.request(bundle, want);
            let idle = self.flight.is_empty() && self.ready.is_empty();
            if missing == 0 || idle || start.elapsed() >= limit {
                return Ok(missing);
            }
            if self.ready.is_empty()
                && let Ok(job) = self.rx.recv_timeout(Duration::from_millis(20))
            {
                self.collect(job);
            }
        }
    }

    /// Whether packages that the view asks for are still to come. One that has
    /// failed for good is not.
    fn waiting(&self) -> bool {
        let Some(want) = &self.stats else { return true };
        let lost = |key: &str| self.failed.get(key).is_some_and(|n| *n >= 3);
        let names = |field: &str| want[field].as_array().into_iter().flatten().filter_map(Value::as_str);
        !self.flight.is_empty() || !self.ready.is_empty() || names("cells").chain(names("pages")).any(|key| !lost(key))
    }

    pub fn report(&self) -> Value {
        let mut out = json!({
            "phase": "cells",
            "inFlight": self.flight.len(),
            "installed": self.installed,
            "bytes": self.bytes,
            "failed": self.failed.len(),
            "manifestsLoaded": self.manifests_loaded,
            "bundlesLoaded": self.bundles_loaded,
        });
        if let (Some(Value::Object(stats)), Value::Object(out)) = (&self.stats, &mut out) {
            out.extend(stats.clone());
        }
        out
    }
}

/// Options controlling a desktop live swap from one sealed build to another.
#[derive(Clone, Debug)]
pub struct LiveSwapOptions {
    pub pose_mode: String,
    pub keep_collider: bool,
    pub expected_tick: Option<u32>,
    pub params: Option<Map<String, Value>>,
    pub preview_params: bool,
    pub clear_preview: Vec<String>,
}
impl Default for LiveSwapOptions {
    fn default() -> Self {
        Self {
            pose_mode: "preserve".into(),
            keep_collider: false,
            expected_tick: None,
            params: None,
            preview_params: false,
            clear_preview: vec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DesktopSwapStep {
    MaterialSwap,
    ModelSwap { keep_collider: bool },
    SceneSwap { pose_mode: String },
    ProgramSwap,
    UiSwap,
    ParamSwap {
        values: Map<String, Value>,
        preview: bool,
        clear_preview: Vec<String>,
    },
}
impl DesktopSwapStep {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::MaterialSwap => "materialSwap",
            Self::ModelSwap { .. } => "modelSwap",
            Self::SceneSwap { .. } => "sceneSwap",
            Self::ProgramSwap => "programSwap",
            Self::UiSwap => "uiSwap",
            Self::ParamSwap { .. } => "paramSwap",
        }
    }
}

/// Classification and compatibility check between two sealed desktop bundles.
#[derive(Clone, Debug)]
pub struct DesktopSwapPlan {
    pub from_build: String,
    pub to_build: String,
    pub compatible: bool,
    pub restart_required: bool,
    pub steps: Vec<DesktopSwapStep>,
    pub issues: Vec<String>,
    pub virtual_pages_changed: bool,
    pub virtual_page_count: usize,
}
impl DesktopSwapPlan {
    pub fn between(current: &Bundle, next: &Bundle, options: &LiveSwapOptions) -> Self {
        let mut issues = Vec::new();
        let mut steps = Vec::new();
        let mut restart_required = false;

        if let Err(why) = world::PoseMode::parse(&options.pose_mode) {
            issues.push(format!("invalid poseMode: {why}"));
        }

        let cur_renderer = current.manifest["renderer"].as_str().unwrap_or("spatial");
        let next_renderer = next.manifest["renderer"].as_str().unwrap_or("spatial");
        if cur_renderer != next_renderer {
            restart_required = true;
            issues.push("Renderer mode changed (spatial vs planar); restart required".into());
        }

        // Validate virtual texture page entries in `next` and diff against `current`.
        let mut virtual_page_count = 0usize;
        let mut virtual_pages_changed = false;
        let mut cur_virtual = HashSet::new();
        for name in current.files().keys() {
            if parse_virtual_page_name(name).is_some() {
                cur_virtual.insert(name.as_str());
            }
        }
        for (name, pin) in next.files() {
            if looks_like_virtual_page(name) {
                if parse_virtual_page_name(name).is_none() || pin.bytes == 0 {
                    issues.push(format!("Malformed virtual texture page entry: {name}"));
                    continue;
                }
                virtual_page_count += 1;
                if current.sha256(name) != next.sha256(name) {
                    virtual_pages_changed = true;
                }
            }
        }
        if cur_virtual.iter().any(|name| !next.has(name)) {
            virtual_pages_changed = true;
        }

        let world_changed = current.sha256("world.json") != next.sha256("world.json");
        if world_changed {
            match (
                current.text("world.json").map(|t| parse(&t)),
                next.text("world.json").map(|t| parse(&t)),
            ) {
                (Ok(a), Ok(b)) if a.is_object() && b.is_object() => {
                    let ga = &a["game"];
                    let gb = &b["game"];
                    if ga["id"] != gb["id"]
                        || ga["scene"] != gb["scene"]
                        || ga["play"].is_object() != gb["play"].is_object()
                    {
                        restart_required = true;
                        issues.push(
                            "Game identity, scene ID or simulation mode changed; restart required"
                                .into(),
                        );
                    }
                    if ga["gpu"] != gb["gpu"] {
                        restart_required = true;
                        issues.push("Custom GPU pipeline graph changed; restart required".into());
                    }
                }
                _ => {
                    restart_required = true;
                    issues.push("Could not read world.json for live swap compatibility check".into());
                }
            }
        }

        // The foundation, and the pages that a model or its details have of their own.
        let geometry_changed = current
            .files()
            .keys()
            .chain(next.files().keys())
            .filter(|k| k.starts_with("scenery/") && k.ends_with(".mesh"))
            .any(|k| current.sha256(k) != next.sha256(k));
        let scenery_changed = current.sha256("scenery.json") != next.sha256("scenery.json");
        // A page has its contents for a name, so two models that change places leave all files
        // as they are, and only the list tells which number stands for which.
        let geometry_changed = geometry_changed || scenery_changed && {
            let pages = |bundle: &Bundle| -> Option<Vec<(Value, Value)>> {
                let list: Value = serde_json::from_str(&bundle.text("scenery.json").ok()?).ok()?;
                Some(list["pages"].as_array().into_iter().flatten().map(|p| (p["id"].clone(), p["digest"].clone())).collect())
            };
            pages(current).is_none_or(|list| pages(next) != Some(list))
        };
        let sky_changed = current.sha256("world.sky") != next.sha256("world.sky");
        let any_material_changed = virtual_pages_changed
            || current
                .files()
                .keys()
                .chain(next.files().keys())
                .filter(|k| k.starts_with("materials/") || k.contains("/materials/"))
                .any(|k| current.sha256(k) != next.sha256(k));

        if world_changed {
            steps.push(DesktopSwapStep::SceneSwap {
                pose_mode: options.pose_mode.clone(),
            });
        } else if geometry_changed {
            steps.push(DesktopSwapStep::ModelSwap {
                keep_collider: options.keep_collider,
            });
        } else if scenery_changed || sky_changed || any_material_changed {
            steps.push(DesktopSwapStep::MaterialSwap);
        }

        let code_changed = current.sha256("orders.psbc") != next.sha256("orders.psbc");
        if code_changed {
            if next.has("orders.psbc") && next.has("world.json") {
                steps.push(DesktopSwapStep::ProgramSwap);
            } else {
                restart_required = true;
                issues.push("Target build is missing orders.psbc or world.json; restart required".into());
            }
        }

        let ui_changed = current.sha256("interface.pui") != next.sha256("interface.pui");
        if ui_changed {
            if next.has("interface.pui") {
                steps.push(DesktopSwapStep::UiSwap);
            } else {
                restart_required = true;
                issues.push("Target build omits portable interface.pui; restart required".into());
            }
        }

        let clear = &options.clear_preview;
        if !clear.is_empty() && !options.preview_params {
            issues.push("clearPreview requires preview: true".into());
        }
        // The game reports and writes only parameters that its running build
        // declares. Write those that `next` removes while it still can, so the
        // undo data keeps the values they had. They go with their parameter.
        let values = options.params.clone().unwrap_or_default();
        let declared = |bundle: &Bundle| -> HashSet<String> {
            if clear.is_empty() && values.is_empty() {
                return HashSet::new();
            }
            let game = bundle.text("world.json").map(|t| parse(&t)["game"].clone()).unwrap_or_default();
            game["play"]["params"]
                .as_object()
                .into_iter()
                .flat_map(|params| params.keys().cloned())
                .collect()
        };
        let (before, after) = (declared(current), declared(next));
        let leaves = |name: &String| before.contains(name) && !after.contains(name);
        let (removed, kept): (Vec<_>, Vec<_>) = clear.iter().cloned().partition(leaves);
        let (leaving, values): (Map<_, _>, Map<_, _>) = values.into_iter().partition(|(name, _)| leaves(name));
        if !leaving.is_empty() || !removed.is_empty() {
            steps.insert(
                0,
                DesktopSwapStep::ParamSwap {
                    values: leaving,
                    preview: options.preview_params,
                    clear_preview: removed,
                },
            );
        }
        if !values.is_empty() || !kept.is_empty() {
            steps.push(DesktopSwapStep::ParamSwap {
                values,
                preview: options.preview_params,
                clear_preview: kept,
            });
        }

        Self {
            from_build: current.build().to_string(),
            to_build: next.build().to_string(),
            compatible: issues.is_empty(),
            restart_required,
            steps,
            issues,
            virtual_pages_changed,
            virtual_page_count,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "fromBuild": self.from_build,
            "build": self.to_build,
            "compatible": self.compatible,
            "restartRequired": self.restart_required,
            "steps": self.steps.iter().map(DesktopSwapStep::kind).collect::<Vec<_>>(),
            "issues": self.issues,
            "virtualTexture": {
                "changed": self.virtual_pages_changed,
                "pages": self.virtual_page_count,
            }
        })
    }
}

trait ParamHost {
    fn describe_params(&self) -> Value;
    fn set_param(&mut self, name: &str, value_json: &str) -> Res<()>;
    fn set_param_preview(&mut self, name: &str, value_json: &str) -> Res<()>;
    fn clear_param_preview(&mut self, name: &str);
    fn tick(&self) -> u32;
}

impl ParamHost for Game {
    fn describe_params(&self) -> Value {
        parse(&Game::describe_params(self))
    }
    fn set_param(&mut self, name: &str, value_json: &str) -> Res<()> {
        Game::set_param(self, name, value_json).map(|_| ())
    }
    fn set_param_preview(&mut self, name: &str, value_json: &str) -> Res<()> {
        Game::set_param_preview(self, name, value_json)
    }
    fn clear_param_preview(&mut self, name: &str) {
        Game::clear_param_preview(self, name)
    }
    fn tick(&self) -> u32 {
        Game::tick(self)
    }
}

fn apply_params_with_host(
    host: &mut dyn ParamHost,
    values: &Map<String, Value>,
    preview: bool,
    clear_preview: &[String],
) -> Res<Value> {
    let before = host.describe_params()["params"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let cleared: HashSet<&str> = clear_preview.iter().map(String::as_str).collect();
    let mut rollback = Map::new();
    for name in clear_preview {
        // Report a dropped preview's value, so undoing this call restores it.
        if let Some(prev) = before.get(name)
            && prev["source"] == "preview"
        {
            rollback.insert(name.clone(), prev["value"].clone());
        }
        host.clear_param_preview(name);
    }
    let mut applied: Vec<String> = Vec::new();
    let mut to_clear: Vec<String> = Vec::new();
    let mut failure: Option<String> = None;
    for (name, val) in values {
        if cleared.contains(name.as_str()) {
            continue;
        }
        if let Some(prev) = before.get(name) {
            // A write made while the game is paused still waits for its tick.
            let waiting = prev.get("pending").filter(|_| prev["source"] != "preview");
            rollback.insert(name.clone(), waiting.unwrap_or(&prev["value"]).clone());
            if preview && prev["source"] != "preview" {
                to_clear.push(name.clone());
            }
        }
        let encoded = val.to_string();
        let res = if preview {
            host.set_param_preview(name, &encoded)
        } else {
            host.set_param(name, &encoded)
        };
        match res {
            Ok(()) => applied.push(name.clone()),
            Err(err) => {
                failure = Some(err);
                break;
            }
        }
    }
    if let Some(err) = failure {
        for name in applied.iter().rev() {
            if to_clear.contains(name) {
                host.clear_param_preview(name);
            } else if let Some(prev_val) = rollback.get(name) {
                let encoded = prev_val.to_string();
                let _ = if preview {
                    host.set_param_preview(name, &encoded)
                } else {
                    host.set_param(name, &encoded)
                };
            }
        }
        for name in clear_preview {
            if let Some(prev_val) = rollback.get(name) {
                let _ = host.set_param_preview(name, &prev_val.to_string());
            }
        }
        return Err(err);
    }
    Ok(json!({
        "applied": applied,
        "preview": preview,
        "tick": host.tick(),
        "rollback": rollback,
        "clearPreview": to_clear,
    }))
}

/// Apply runtime parameters (persistent or preview) atomically to `game`.
/// If any write fails mid-batch, all earlier writes and cleared previews are
/// restored in reverse order before returning the error.
pub fn apply_params_to_game(
    game: &mut Game,
    values: &Map<String, Value>,
    preview: bool,
    clear_preview: &[String],
) -> Res<Value> {
    apply_params_with_host(game, values, preview, clear_preview)
}

/// The values and dropped previews that undo every parameter step of a swap.
fn param_undo(applied: &[(DesktopSwapStep, Value)]) -> (Option<Map<String, Value>>, Vec<String>) {
    let (mut values, mut clear) = (Map::new(), Vec::<String>::new());
    for (step, result) in applied {
        if matches!(step, DesktopSwapStep::ParamSwap { .. }) {
            values.extend(result["rollback"].as_object().cloned().unwrap_or_default());
            let names = result["clearPreview"].as_array().into_iter().flatten();
            clear.extend(names.filter_map(|v| v.as_str().map(String::from)));
        }
    }
    // The build this returns to may not declare a parameter it only clears.
    values.retain(|name, _| !clear.contains(name));
    ((!values.is_empty()).then_some(values), clear)
}

/// Execute planned desktop swap steps in order and roll back earlier steps in
/// reverse order if any later step fails.
fn execute_desktop_steps<C, A, R>(
    ctx: &mut C,
    steps: &[DesktopSwapStep],
    mut apply: A,
    mut rollback: R,
) -> Res<Vec<(DesktopSwapStep, Value)>>
where
    A: FnMut(&mut C, &DesktopSwapStep) -> Res<Value>,
    R: FnMut(&mut C, &DesktopSwapStep, &Value) -> Res<Value>,
{
    let mut applied: Vec<(DesktopSwapStep, Value)> = Vec::new();
    for step in steps {
        match apply(ctx, step) {
            Ok(res) => applied.push((step.clone(), res)),
            Err(err) => {
                let mut rollback_errors = Vec::new();
                for (prev_step, prev_res) in applied.iter().rev() {
                    if let Err(rb_err) = rollback(ctx, prev_step, prev_res) {
                        rollback_errors.push(format!("{}: {rb_err}", prev_step.kind()));
                    }
                }
                if rollback_errors.is_empty() {
                    return Err(format!(
                        "Live swap failed on {} and rolled back cleanly: {err}",
                        step.kind()
                    ));
                }
                return Err(format!(
                    "Live swap failed on {} with rollback errors ({}): {err}",
                    step.kind(),
                    rollback_errors.join(", ")
                ));
            }
        }
    }
    Ok(applied)
}

/// Run an already-ready native wgpu async replacement future to completion.
fn poll_now<F: std::future::Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        std::thread::yield_now();
    }
}

/// How to leave the running build for one it was swapped with before.
struct SwapCheckpoint {
    bundle: Bundle,
    /// How the swap was asked to treat poses. Rolling back preserves them.
    pose_mode: String,
    param_rollback: Option<Map<String, Value>>,
    clear_preview: Vec<String>,
    preview_params: bool,
    keep_collider: bool,
}
impl SwapCheckpoint {
    fn options(&self, pose_mode: &str) -> LiveSwapOptions {
        LiveSwapOptions {
            pose_mode: pose_mode.into(),
            keep_collider: self.keep_collider,
            expected_tick: None,
            params: self.param_rollback.clone(),
            preview_params: self.preview_params,
            clear_preview: self.clear_preview.clone(),
        }
    }
}
fn remember(list: &mut Vec<SwapCheckpoint>, swap: SwapCheckpoint) {
    if list.len() >= 16 {
        list.remove(0);
    }
    list.push(swap);
}
/// What a loader thread made of a file.
enum Ready {
    Page(Box<render::ReadyPage>),
    Packet(Vec<u8>),
}
struct Packed {
    /// `-1 - slot` for a material layer.
    id: i64,
    edge: u32,
    packet: Packet,
    offset: u32,
    background: bool,
}
enum Item {
    Page(u32, Box<render::ReadyPage>),
    Packed(Packed),
}
impl Item {
    fn packed(&self) -> Option<&Packed> {
        match self {
            Self::Page(..) => None,
            Self::Packed(p) => Some(p),
        }
    }
    /// Whether its upload is only a copy: nothing is left to decode or encode.
    fn copy(&self) -> bool {
        self.packed().is_none_or(|p| encoded(&p.packet))
    }
}

/// What the player asks of a renderer, and can go back to.
struct Choice {
    tier: Option<String>,
    output: String,
}
/// A renderer on its way in place of one that worked.
struct Reopening {
    /// What the interface showed.
    restore: Option<String>,
    /// Until it was needed.
    before: Option<Choice>,
}
pub struct Runtime {
    pub bundle: Bundle,
    window: Arc<Window>,
    pub source: Value,
    pub game: Play,
    pub view: Option<View>,
    /// The device that opens beside the window's thread, before `opening`.
    connecting: Option<Device>,
    /// The next renderer, while its pipelines compile.
    opening: Option<Opening>,
    scenery: Value,
    scenery_text: String,
    base: Vec<u8>,
    coarse: Option<Vec<u8>>,
    sky: Option<Vec<u8>>,
    interface: Option<Vec<u8>>,
    pub planar: bool,
    /// Time all GPU work by name, see [`Self::measure_gpu`].
    measure_gpu: bool,
    /// What was asked for, the tier in use and whether it is a compact one.
    pub quality: Quality,
    pub tier: &'static str,
    pub compact: bool,
    /// Display output requested of the renderer: auto, sdr or hdr.
    pub output: String,
    size: Size,
    // Only a --script test may advance behind another app. `scripted`
    // below describes the game's simulation and is independent of this.
    render_when_occluded: bool,
    /// What a game without a loading screen of its own shows while it compiles.
    brand: render::Brand,
    scripted: bool,
    // Simulation pacing.
    last_committed_look: [f64; 2],
    /// The turn of the view that ticks have taken which are not committed yet.
    begun_looks: std::collections::VecDeque<(u32, [f64; 2])>,
    control_key: Option<String>,
    cut_tick: i64,
    view_cut_tick: i64,
    rtt_cut_tick: i64,
    /// The tick of the last picture.
    shown_tick: i64,
    must_refresh: bool,
    /// The parts of the regular report so far.
    glance: Option<(u32, Value)>,
    hold: Option<Hold>,
    /// How the last wait of that kind went.
    restored: Value,
    last_hud: i64,
    events_index: usize,
    rebuild_level: bool,
    level_held: bool,
    pub suspended: bool,
    recoveries: u32,
    /// Set while a renderer opens in place of one that worked.
    reopening: Option<Reopening>,
    /// The next frame begins it.
    due: bool,
    /// Why there is no renderer, until the next frame reports it.
    fault: Option<String>,
    /// How the reopening ended, once, for the shell to take.
    pub reopened: Option<Res<()>>,
    last_loss: Option<std::time::Instant>,
    // Levels.
    levels: Option<Levels>,
    cells: Option<StreamedCellFeed>,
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
    /// Slots whose detail is being read or uploaded, and those that failed.
    detail_jobs: HashSet<u32>,
    detail_failed: HashSet<u32>,
    pub startup: Option<Startup>,
    launch: Launch,
    /// Virtual material page streamer (LRU compressed cache + generation fencing).
    virtual_pages: VirtualPageStream,
    background: bool,
    active: usize,
    /// Geometry pages being read. `active` counts the other reads.
    paging: usize,
    /// Edges of the material maps among the active reads.
    reading: Vec<(u32, u32)>,
    tx: Sender<(u64, Loaded, Option<Vec<u8>>, Res<Ready>)>,
    rx: Receiver<(u64, Loaded, Option<Vec<u8>>, Res<Ready>)>,
    events: Vec<Event>,
    origin: Instant,
    /// Marked by the window host too. Outlives a replaced renderer.
    pub times: FrameTimes,
    /// Live occlusion under graphMix.spatial, opened once the mixer's graphs are ready.
    pub occlusion: Option<crate::audio::occlusion::Occlusion>,
    /// Rollback stack for desktop live swaps.
    swap_history: Vec<SwapCheckpoint>,
    /// Swaps that were rolled back, newest last. A new swap clears it.
    undone_swaps: Vec<SwapCheckpoint>,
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
    /// Completed scripted frames drawn on a private target since the last
    /// renderer creation, for distinguishing these from live presentations.
    pub fn occluded_frames(&self) -> u32 {
        self.view.as_ref().map_or(0, |v| both!(v, r => r.occluded_frame_count()))
    }

    /// Read and verify the opening files, create the game and its renderer.
    pub fn start(
        bundle: Bundle,
        window: Arc<Window>,
        quality: Quality,
        size: Size,
        output: &str,
        render_when_occluded: bool,
        icon: (u32, u32, Vec<u8>),
        mut progress: impl FnMut(f64, &str),
    ) -> Res<(Self, World)> {
        let manifest = &bundle.manifest;
        let planar = manifest["renderer"] == "planar";
        let mut launch = Launch::default();
        launch.end("window", render::timestamp());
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
            (r#"{"materials":[],"pages":[]}"#.to_string(), vec![])
        } else {
            let text = bundle.text("scenery.json")?;
            let base = crate::bundle::foundation(&parse(&text), "", |name| bundle.read(name))?;
            (text, base)
        };
        let coarse = optional("materials/coarse.mat")?;
        let sky = optional("world.sky")?;
        let interface = if bundle.has("interface.pui") {
            Some(bundle.read("interface.pui")?)
        } else {
            None
        };
        let cache_file = world::levels::stream::cooked::FILE;
        let tiles = if bundle.has(cache_file) { bundle.read(cache_file)? } else { Vec::new() };
        launch.end("files", render::timestamp());
        // Both read the whole world, which takes a tenth of a second or more
        // each for a large one.
        let (source, game) = std::thread::scope(|scope| {
            let source = std::thread::Builder::new()
                .name("game settings".into())
                .stack_size(16 << 20)
                .spawn_scoped(scope, || {
                    let source = parse(&world);
                    crate::crash::settings(&source["game"]);
                    source
                });
            let game = Game::with_navigation(&world, &code, &tiles);
            let source = source.map_err(|e| e.to_string())?.join();
            Ok::<_, String>((source.unwrap_or_else(|panic| std::panic::resume_unwind(panic)), game?))
        })?;
        drop(tiles);
        let virtual_cache_bytes = virtual_cache_limit(&source["game"]["budgets"]);
        let (tx, rx) = channel();
        let mut this = Self {
            window,
            scenery: parse(&scenery_text),
            scenery_text,
            base,
            coarse,
            sky,
            interface,
            planar,
            compact: quality.compact(),
            tier: "standard",
            quality,
            output: output.to_string(),
            size,
            render_when_occluded,
            brand: render::Brand { icon, name: source["game"]["name"].as_str().unwrap_or_default().into() },
            scripted: !source["game"]["play"].is_null(),
            source,
            game: Play::new(game),
            view: None,
            connecting: None,
            opening: None,
            begun_looks: Default::default(),
            last_committed_look: [0., 0.],
            control_key: None,
            cut_tick: -1,
            view_cut_tick: -1,
            rtt_cut_tick: -1,
            shown_tick: -1,
            must_refresh: true,
            glance: None,
            hold: None,
            restored: Value::Null,
            last_hud: -90,
            events_index: 0,
            rebuild_level: false,
            level_held: false,
            suspended: false,
            measure_gpu: false,
            recoveries: 0,
            reopening: None,
            reopened: None,
            due: false,
            fault: None,
            last_loss: None,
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
            detail_jobs: HashSet::new(),
            detail_failed: HashSet::new(),
            startup: Startup::new(&manifest["presentation"]["startup"]),
            launch,
            virtual_pages: VirtualPageStream::new(virtual_cache_bytes),
            background: false,
            active: 0,
            paging: 0,
            reading: vec![],
            tx,
            rx,
            events: vec![],
            origin: Instant::now(),
            times: FrameTimes::default(),
            occlusion: None,
            swap_history: vec![],
            undone_swaps: vec![],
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
            // `select_level` puts back the ones of the level.
            if let Value::Array(entities) = this.source["scene"]["entities"].take() {
                for e in entities {
                    if let Some(id) = e["id"].as_str() {
                        this.level_catalog.insert(id.into(), e);
                    }
                }
            }
            this.level_terrain = this.source["game"]["terrain"].clone();
            this.cells = levels
                .streamed()
                .then(|| StreamedCellFeed::new(&levels.index));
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
        progress(0.66, if planar { "Preparing sprites" } else if this.startup.is_some() {
            "Preparing shaders and lighting"
        } else {
            "Preparing lighting"
        });
        this.launch.end("world", render::timestamp());
        // A window keeps answering while its device opens and its pipelines
        // compile, and `frame` finishes the renderer. A script counts frames,
        // so it waits here, also for the next graphics backend when one fails.
        let beside = render::BESIDE && !render_when_occluded;
        this.begin(beside.then_some(None))?;
        if render_when_occluded || planar && !beside {
            while !this.complete(None, false)? {}
        }
        Ok((this, world))
    }
    /// How long each part of the launch took, before the first frame.
    pub fn launch(&self) -> Value {
        self.launch.report()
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
        self.virtual_pages.reset();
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
            // What is here and on its way goes on in the same world.
            if !bundle.kept {
                self.next_generation();
                self.held.clear();
                self.held.insert(0);
                self.failed.clear();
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
        }
        self.must_refresh = true;
        self.rebuild_level = true;
        self.level_held = false;
        self.cut_tick = -1;
        self.shown_tick = -1;
        self.control_key = None;
    }
    /// Create the device and every resident resource. Also used after a
    /// lost device and when the quality profile changes.
    pub fn connect(&mut self) -> Res<()> {
        let restore = self.interface_state();
        let chosen = self.reopening.take().is_some();
        self.begin(None)?;
        while !self.complete(restore.clone(), false)? {}
        if chosen {
            self.reopened.get_or_insert(Ok(()));
        }
        Ok(())
    }
    /// What the game's interface shows, for the next renderer to go on with.
    fn interface_state(&self) -> Option<String> {
        match (&self.interface, &self.view, &self.reopening) {
            (Some(_), Some(view), _) => Some(view.interface_snapshot()),
            (_, None, Some(reopening)) => reopening.restore.clone(),
            _ => None,
        }
    }
    /// Open another renderer in place of this one, for the tier and output now
    /// asked for. The window answers meanwhile, and the game stands still
    /// behind the loading picture. Without a renderer for them, the ones from
    /// `before` come back. `reopened` tells how it ended.
    fn reopen(&mut self, before: Choice) {
        let restore = self.interface_state();
        // Of several changes in a row, only the first left something that worked.
        let before = self.reopening.take().and_then(|r| r.before).unwrap_or(before);
        self.reopening = Some(Reopening { restore, before: Some(before) });
        self.reopened = None;
        self.due = true;
        // A script counts frames, so it waits here, as at the start. Otherwise
        // the next frame begins, once for all that this one changed.
        if !(self.render_when_occluded || self.planar && !render::BESIDE) {
            return;
        }
        let mut step = self.begin_due();
        while step.is_ok() && self.reopening.is_some() {
            step = self.wait_opening();
        }
        // The next frame hears of it, as of any other loss.
        self.fault = step.err();
    }
    fn begin_due(&mut self) -> Res<()> {
        if !self.due {
            return Ok(());
        }
        let begun = self.begin(render::BESIDE.then_some(None));
        self.or_as_before(begun)
    }
    pub fn reopening(&self) -> bool {
        self.reopening.is_some()
    }
    /// The next step of an opening, without drawing.
    fn wait_opening(&mut self) -> Res<()> {
        self.load_unseen()?;
        if self.planar && self.view.is_none() && self.connecting.is_none() {
            let made = self.complete(None, false).map(drop);
            return self.or_as_before(made);
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
        Ok(())
    }
    /// After a failure, go back to the last tier and output that worked.
    fn or_as_before<T: Default>(&mut self, result: Res<T>) -> Res<T> {
        let Err(reason) = result else { return result };
        // A lost device has a way of its own, which keeps the choice.
        if reason.contains("device_lost") || reason.contains("Device was lost") {
            return Err(reason);
        }
        let Some(before) = self.reopening.as_mut().and_then(|r| r.before.take()) else {
            return Err(reason);
        };
        (self.quality.tier, self.output) = (before.tier, before.output);
        self.reopened = Some(Err(reason));
        self.begin(render::BESIDE.then_some(None))?;
        Ok(T::default())
    }
    /// Create the device and leave the pipelines compiling. With `beside` the
    /// device opens on another thread too, while the screen in it goes on.
    fn begin(&mut self, beside: Option<Option<Box<Screen>>>) -> Res<()> {
        self.next_generation();
        self.held.clear();
        self.failed.clear();
        self.arm = None;
        self.arm_active = false;
        // Release the old surface before another one is made for the window.
        // What the old renderer still compiles is waited for beside this thread.
        let last = match &mut self.view {
            Some(View::Spatial(r)) if beside.is_some() => Some(r.leave()),
            _ => None,
        };
        self.view = None;
        self.due = false;
        self.opening = None;
        self.connecting = None;
        let s = self.size;
        if self.planar {
            // A flat scene needs little of the card, whichever it is.
            self.compact = self.quality.compact();
            self.tier = if self.compact { "compact" } else { "standard" };
            if beside.is_some() {
                self.connecting = Some(Device::Planar(PlanarRenderer::open_beside(self.window.clone(), self.compact, s.width, s.height)?));
            }
            return Ok(());
        }
        let resolve = Some([s.resolve_width, s.resolve_height]);
        let options = Some(serde_json::json!({"output": self.output, "tier": self.quality.tier, "graphicsMemoryMiB": self.quality.graphics_memory, "vsync": s.vsync}).to_string());
        // Only a game with a startup gate knows the loading phase, and only at
        // its start.
        let loading = match (self.interface.clone(), self.startup.as_ref().filter(|_| self.reopening.is_none())) {
            (Some(interface), Some(_)) => render::Loading::Interface(interface),
            (interface, _) => render::Loading::Picture(self.brand.clone(), interface),
        };
        let level = render::Level { base: self.base.clone(), coarse: self.coarse.clone() };
        let (window, scale) = (self.window.clone(), s.scale as f32);
        if let Some(before) = beside {
            let connecting = Renderer::begin_beside(window, &self.game, &self.scenery_text, false, s.width, s.height, scale, resolve, options, loading, level, before, last)?;
            self.connecting = Some(Device::Spatial(connecting));
            return Ok(());
        }
        let opening = Renderer::begin(window, &self.game, &self.scenery_text, false, s.width, s.height, scale, true, resolve, options, loading, level)?;
        self.opened(opening);
        Ok(())
    }
    /// Only the open device tells what the graphics card is, and so the tier.
    fn opened(&mut self, opening: Opening) {
        crate::crash::again();
        self.tier = opening.tier_name();
        self.compact = matches!(self.tier, "compact" | "mobile");
        self.opening = Some(opening);
        let layers = self.layers();
        if let Some(startup) = &mut self.startup {
            startup.expect(&layers, self.compact);
        }
    }
    /// Take over the device that has opened beside this thread. Returns whether
    /// that makes the renderer complete, as it does for a planar game.
    fn adopt(&mut self) -> Res<bool> {
        let s = self.size;
        match self.connecting.take() {
            Some(Device::Spatial(connecting)) => {
                let opening = connecting.adopt(s.width, s.height, s.scale as f32, Some([s.resolve_width, s.resolve_height]))?;
                self.opened(opening);
                Ok(false)
            }
            Some(Device::Planar(connecting)) => {
                let view = View::Planar(connecting.adopt(s.width, s.height)?);
                self.install(view, None)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }
    /// Wait for the pipelines, then create the renderer and its resources.
    /// `Ok(false)` when the graphics backend failed and another one has begun,
    /// `beside` this thread or on it.
    fn complete(&mut self, restore: Option<String>, beside: bool) -> Res<bool> {
        let s = self.size;
        let next = match self.opening.take() {
            Some(opening) => {
                let r = match opening.conclude(&self.game)? {
                    Ok(r) => r,
                    Err(screen) => {
                        self.begin(beside.then_some(screen))?;
                        return Ok(false);
                    }
                };
                let [device, pipelines] = r.opened();
                self.launch.end("device", device);
                self.launch.end("pipelines", pipelines);
                View::Spatial(r)
            }
            None => View::Planar(PlanarRenderer::open(
                self.window.clone(),
                self.compact,
                s.width,
                s.height,
            )?),
        };
        self.install(next, restore)?;
        Ok(true)
    }
    /// Load what the renderer needs besides its pipelines, and draw with it.
    fn install(&mut self, mut next: View, restore: Option<String>) -> Res<()> {
        crate::crash::again();
        let restore = restore.or_else(|| self.interface_state());
        both!(&mut next, r => r.set_render_when_occluded(self.render_when_occluded));
        if let Some(pack) = &self.interface {
            // The one that drew the loading screen carries on.
            if !next.spatial().is_some_and(|r| r.has_interface()) {
                next.interface_load(pack)?;
            }
            // A host drawing just the scene never submitted a UI model.
            if let Some(saved) = restore.filter(|s| !parse(s)["model"].is_null()) {
                next.interface_restore(&saved)?;
            }
        }
        let mut resident = None;
        if let Some(r) = next.spatial() {
            r.set_anti_aliasing(self.size.anti_aliasing);
            let _ = r.set_vsync(self.size.vsync);
            if self.measure_gpu {
                r.measure_gpu(true);
            }
            if let Some(sky) = &self.sky {
                r.sky(sky)?;
            }
            // The coarse packet can already contain full Compact layers.
            resident = Some(r.resident_materials());
        }
        self.queue_materials(resident);
        self.view = Some(next);
        if let Some(levels) = &mut self.levels {
            levels.ask_again();
        }
        self.held.insert(0);
        self.cell_models()?;
        self.must_refresh = true;
        self.launch.end("scene", render::timestamp());
        if self.reopening.take().is_some() {
            self.reopened.get_or_insert(Ok(()));
        }
        Ok(())
    }
    /// Load the models of the cells around the player, which belong to a new renderer's first
    /// picture. Later ones arrive while their cells still show their form from afar.
    fn cell_models(&mut self) -> Res<()> {
        let Some(View::Spatial(r)) = &mut self.view else { return Ok(()) };
        let mut lost = vec![];
        for id in r.cell_pages(&self.game)? {
            let Some(name) = page_file(&self.scenery, &self.level_prefix, id) else { continue };
            self.held.insert(id);
            if let Err(e) = self.bundle.read(&name).and_then(|bytes| r.page(id, &bytes)) {
                self.failed.insert(id.into());
                lost.push(e);
            }
        }
        lost.into_iter().for_each(|e| self.notice("Detail unavailable. Keeping distant scenery.", e));
        Ok(())
    }
    /// Whether the device still opens or the pipelines still compile, so that
    /// nothing is playable.
    pub fn opening(&self) -> bool {
        self.due || self.connecting.is_some() || self.opening.is_some()
    }
    /// The shaders that are compiled, and whether that takes unusually long.
    pub fn compiling(&mut self) -> Option<Value> {
        if self.connecting.is_some() {
            return Some(json!({"ready":0,"total":0,"slow":false}));
        }
        let opening = self.opening.as_mut()?;
        let ((ready, total), slow) = (opening.progress(), opening.slow());
        Some(json!({"ready":ready,"total":total,"slow":slow}))
    }
    /// What a window title says about a long compile.
    pub fn delay(&mut self) -> Option<String> {
        if let Some(connecting) = &mut self.connecting {
            return each!(connecting, c => c.slow()).then(|| "still opening the graphics device".into());
        }
        let c = self.compiling().filter(|c| c["slow"] == true)?;
        Some(format!("still compiling shaders ({} of {})", c["ready"], c["total"]))
    }
    /// Whether the game cannot be played yet: its pipelines are compiling or
    /// its menu waits for materials.
    pub fn loading(&self) -> bool {
        self.opening() || self.startup.as_ref().is_some_and(Startup::waiting)
    }
    /// Carry on with that while nothing can be drawn. The deadline for the
    /// materials still counts from the first frame that somebody could see.
    pub fn load_unseen(&mut self) -> Res<()> {
        if self.suspended {
            return Ok(());
        }
        self.begin_due()?;
        let loaded = self.advance_unseen();
        self.or_as_before(loaded)
    }
    fn advance_unseen(&mut self) -> Res<()> {
        if let Some(connecting) = &mut self.connecting {
            each!(connecting, c => { c.slow(); });
            if each!(connecting, c => c.ready()) {
                self.adopt()?;
            }
        }
        if let Some(opening) = &mut self.opening {
            opening.slow();
            if opening.ready() {
                self.complete(None, render::BESIDE)?;
            }
        }
        if self.view.is_some() && self.startup.as_ref().is_some_and(Startup::waiting) {
            self.stream();
            if let (Some(startup), Some(View::Spatial(r))) = (&mut self.startup, &self.view) {
                startup.update(&r.resident_materials());
                r.flush();
            }
        }
        Ok(())
    }
    /// Draw the loading screen while the device opens, where one gave way, and
    /// while the pipelines compile. Then create the renderer. Returns whether
    /// there is one.
    fn open_frame(&mut self, size: Size, interface: Option<&Value>) -> Res<bool> {
        let opened = self.advance_opening(size, interface);
        self.or_as_before(opened)
    }
    fn advance_opening(&mut self, size: Size, interface: Option<&Value>) -> Res<bool> {
        self.resize(size);
        if let Some(connecting) = &mut self.connecting {
            if !each!(connecting, c => c.ready()) {
                each!(connecting, c => c.draw(&self.game, interface.map(Value::to_string).as_deref()));
                return Ok(false);
            }
            if self.adopt()? {
                return Ok(true);
            }
        }
        let Some(opening) = &mut self.opening else {
            return match self.fault.take() {
                Some(reason) if self.view.is_none() => Err(reason),
                _ => Ok(self.view.is_some()),
            };
        };
        if opening.ready() {
            return self.complete(None, render::BESIDE);
        }
        if opening.draw(&self.game, interface.map(Value::to_string).as_deref())? {
            self.launch.loading.get_or_insert_with(render::timestamp);
        }
        Ok(false)
    }
    /// The streamed world's counters now. Its events come only every 240 frames.
    pub fn cell_report(&self) -> Option<Value> {
        self.cells.as_ref().map(StreamedCellFeed::report)
    }
    /// Lose the graphics device, for a scripted test of [`Self::recover`].
    pub fn lose_device(&self) {
        if let Some(view) = &self.view {
            both!(view, r => r.lose_device());
        }
    }
    /// Present in another output mode: a new surface configuration and
    /// pipelines, so it needs a new renderer as a quality tier does.
    pub fn set_output(&mut self, output: &str) {
        if output == self.output {
            return self.unchanged();
        }
        let before = Choice { tier: self.quality.tier.clone(), output: self.output.clone() };
        self.output = output.to_string();
        self.reopen(before)
    }
    /// Another quality tier, with a new renderer.
    pub fn set_quality(&mut self, tier: &str) {
        if self.quality.tier.as_deref() == Some(tier) {
            return self.unchanged();
        }
        let before = Choice { tier: self.quality.tier.clone(), output: self.output.clone() };
        self.quality.tier = Some(tier.to_string());
        self.reopen(before)
    }
    /// The choice in use needs no other renderer.
    fn unchanged(&mut self) {
        if self.reopening.is_none() {
            self.reopened = Some(Ok(()));
        }
    }
    /// Time all work of a frame on the graphics card by name, or only the passes that always have a
    /// timer. Whether the card can.
    pub fn measure_gpu(&mut self, on: bool) -> bool {
        self.measure_gpu = on;
        self.view.as_mut().and_then(View::spatial).is_some_and(|r| r.measure_gpu(on))
    }
    pub fn pretend_memory(&mut self, mib: Option<u32>) {
        self.quality.graphics_memory = mib;
        if let Some(r) = self.view.as_mut().and_then(View::spatial) {
            r.pretend_memory(mib);
        }
    }
    /// Make a new device after a loss, as on the page. A third loss within
    /// a minute of the one before is fatal. Losses further apart, such as
    /// one for each time a laptop sleeps, never add up. A graphics backend that
    /// failed is not tried again, so the next one follows, or every reason once
    /// none is left.
    pub fn recover(&mut self, reason: String) -> Res<()> {
        self.suspended = true;
        if reason.contains(render::GAVE_OUT) {
            self.connect()?;
            self.suspended = false;
            return Ok(());
        }
        let settled = self.last_loss.is_none_or(|at| at.elapsed().as_secs() >= 60);
        if settled {
            self.recoveries = 0;
        }
        if !(reason.contains("device_lost") || reason.contains("Device was lost")) {
            return Err(reason);
        }
        let reason = self.view.as_ref().and_then(|view| both!(view, r => r.loss())).unwrap_or(reason);
        // What the player and the crash report get to read.
        let said = reason.trim_start_matches("device_lost: ").trim_start_matches("Unknown ").trim_start_matches("Destroyed ");
        if self.recoveries >= 2 {
            return Err(format!("The game lost the graphics device three times in a short while.\n{said}"));
        }
        self.recoveries += 1;
        self.last_loss = Some(std::time::Instant::now());
        self.connect().map_err(|e| format!("The game lost the graphics device and could not open it again.\n{said}\n{e}"))?;
        self.suspended = false;
        Ok(())
    }
    /// Slot, flags, detail edge and early mark of each material.
    fn layers(&self) -> Vec<(u32, u32, u32, bool)> {
        self.scenery["materials"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| {
                Some((
                    l["slot"].as_u64()? as u32,
                    l["flags"].as_u64().unwrap_or(0) as u32,
                    l["detailEdge"].as_u64().unwrap_or(0) as u32,
                    l["loadEarly"].as_bool().unwrap_or(false),
                ))
            })
            .collect()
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
        self.detail_jobs.clear();
        self.detail_failed.clear();
        self.background = self.sky.as_ref().is_some_and(|s| !s.is_empty())
            && !self.compact
            && self.scenery["backgroundWidth"].as_f64().is_some_and(|w| w != 0.);
        let layers = self.layers();
        if let Some(startup) = &mut self.startup {
            startup.queue(&layers, self.compact, resident.as_deref().unwrap_or_default());
        }
        for &(slot, flags, _, early) in &layers {
            if have(slot) < edge {
                self.requests.push(MaterialRequest {
                    slot,
                    edge,
                    file: edge,
                    extra: false,
                    flags,
                    early,
                });
            }
        }
        if !self.compact {
            // Ties go to the earlier request, so a colour map precedes the
            // relief map over it wherever pooling put their slots.
            let relief: HashSet<u64> = self.scenery["materials"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l["reliefMap"].as_u64())
                .collect();
            let mut extras: Vec<_> = layers.iter().collect();
            extras.sort_by_key(|l| relief.contains(&(l.0 as u64)));
            for &&(slot, flags, detail, early) in &extras {
                if detail != 0 && have(slot) < detail {
                    self.requests.push(MaterialRequest {
                        slot,
                        edge: detail,
                        file: detail,
                        extra: true,
                        flags,
                        early,
                    });
                }
            }
        }
    }
    /// While the texture pool holds every detail layer, each is queued once
    /// and this does nothing. Otherwise the renderer names the edge each slot
    /// should load now, or zero, and the queue follows it: a slot can lose
    /// its place and ask again later.
    fn follow_goals(&mut self) {
        let Some(View::Spatial(r)) = &self.view else {
            return;
        };
        let goals = r.material_goals();
        if goals.is_empty() {
            return;
        }
        if let Some(startup) = &mut self.startup {
            startup.settle(&goals, &r.resident_materials());
        }
        let goal = |slot: u32| goals.get(slot as usize).copied().unwrap_or(0);
        self.requests.retain_mut(|q| {
            if q.extra {
                q.edge = goal(q.slot);
            }
            q.edge != 0
        });
        for l in self.scenery["materials"].as_array().into_iter().flatten() {
            let (Some(slot), Some(file)) = (l["slot"].as_u64(), l["detailEdge"].as_u64()) else {
                continue;
            };
            let (slot, file) = (slot as u32, file as u32);
            if goal(slot) == 0
                || self.detail_jobs.contains(&slot)
                || self.detail_failed.contains(&slot)
                || self.requests.iter().any(|q| q.extra && q.slot == slot)
            {
                continue;
            }
            self.requests.push(MaterialRequest {
                slot,
                edge: goal(slot),
                file,
                extra: true,
                flags: l["flags"].as_u64().unwrap_or(0) as u32,
                early: l["loadEarly"].as_bool().unwrap_or(false),
            });
        }
    }
    /// Reconsider outstanding layers at dispatch, after the actual camera
    /// and poses have been submitted.
    fn next_material(&mut self, allow_extra: bool) -> Option<MaterialRequest> {
        let coverage = self
            .view
            .as_mut()
            .and_then(View::spatial)
            .map(|r| r.material_demand())
            .unwrap_or_default();
        let reading_extra = self.reading.iter().any(|r| r.1 > 512);
        let staged = self.complete.iter().filter_map(Item::packed).filter(|i| i.id < 0 && i.edge <= 512).map(|i| (-1 - i.id) as u32);
        let bases: Vec<u32> = self.reading.iter().filter(|r| r.1 <= 512).map(|r| r.0).chain(staged).collect();
        Self::pick(&self.requests, &coverage, allow_extra, reading_extra, &bases).map(|i| self.requests.remove(i))
    }
    /// `bases` are the slots whose base map is on its way. Detail follows it,
    /// so that it never replaces its own detail.
    fn pick(requests: &[MaterialRequest], coverage: &[f32], allow_extra: bool, reading_extra: bool, bases: &[u32]) -> Option<usize> {
        const MODEL: u32 = 32;
        const FUR: u32 = 8;
        const ARMOUR: u32 = 16;
        const LEAVES: u32 = 2;
        let seen = |slot: u32| coverage.get(slot as usize).copied().unwrap_or(0.) as f64;
        let pending: HashSet<u32> = requests
            .iter()
            .filter(|l| !l.extra)
            .map(|l| l.slot)
            .collect();
        let (mut best, mut tier, mut score, mut tie) = (None::<usize>, -1i32, -1f64, -1i32);
        for (i, layer) in requests.iter().enumerate() {
            if layer.extra && (!allow_extra || pending.contains(&layer.slot) || bases.contains(&layer.slot)) {
                continue;
            }
            // `loadEarly` counts as filling the screen before its model is drawn.
            let projected = if layer.early { 1. } else { seen(layer.slot) };
            let shared = layer.flags & MODEL == 0;
            let area = if shared { projected.max(1. / 64.) } else { projected };
            let layer_tier = if layer.extra {
                if projected > 0. { 2 } else { 0 }
            } else if area > 0. {
                3
            } else {
                1
            };
            let category = if layer.early {
                3
            } else if !shared {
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
                (best, tier, score, tie) = (Some(i), layer_tier, area, category);
            }
        }
        // Detail starts on an idle queue. Let it drain for hinted or visible
        // detail instead of refilling it with offscreen base layers. One of
        // those may still use the time another detail map takes to read.
        let waiting = |l: &MaterialRequest| l.extra && (l.early || seen(l.slot) > 0.) && !pending.contains(&l.slot);
        if !allow_extra && !reading_extra && tier < 2 && requests.iter().any(waiting) {
            return None;
        }
        best
    }
    /// Start reading the next early layers. Base maps go first, and detail
    /// waits for the last of them, so none can replace its own detail.
    fn start_early(&mut self) {
        self.follow_goals();
        loop {
            let staged = self.complete.iter().filter_map(Item::packed).map(|i| i.edge);
            let edges: Vec<u32> = self.reading.iter().map(|r| r.1).chain(staged).collect();
            let Some(index) = Startup::start(&self.requests, self.active, &edges) else {
                return;
            };
            let request = self.requests.remove(index);
            self.load_material(request);
        }
    }
    fn load_material(&mut self, MaterialRequest { slot, edge, file, extra, .. }: MaterialRequest) {
        let name = format!("{}materials/{slot}-{file}.mat", self.level_prefix);
        if extra {
            self.detail_jobs.insert(slot);
        }
        self.reading.push((slot, edge));
        self.load(name, Loaded::Material { slot, edge, file, extra });
    }
    /// Whether a base map in `next_material`'s first tier is still waiting.
    fn awaiting_visible_base(&self) -> bool {
        const MODEL: u32 = 32;
        if !self.requests.iter().any(|l| !l.extra) {
            return false;
        }
        let coverage = match &self.view {
            Some(View::Spatial(r)) => r.material_demand(),
            _ => vec![],
        };
        self.requests.iter().any(|l| {
            let seen = || coverage.get(l.slot as usize).is_some_and(|c| *c > 0.);
            !l.extra && (l.early || l.flags & MODEL == 0 || seen())
        })
    }
    /// Zero when the graphics card takes no block format.
    fn block_format(&self) -> u32 {
        match &self.view {
            Some(View::Spatial(r)) => r.virtual_format(),
            _ => 0,
        }
    }
    fn load(&mut self, name: String, kind: Loaded) {
        match kind {
            Loaded::Page(_) => self.paging += 1,
            _ => self.active += 1,
        }
        let tx = self.tx.clone();
        let generation = self.generation;
        let job = self.bundle.job(&name);
        let format = self.block_format();
        let page = match (&kind, &self.view) {
            (Loaded::Page(id), Some(View::Spatial(r))) => Some(r.page_reader(*id)),
            _ => None,
        };
        std::thread::spawn(move || {
            let result = job.and_then(|(reader, name, pin)| {
                let bytes = reader.read(&name, &pin)?;
                // Check and decode geometry, decompress textures, build mips
                // and encode blocks off the presentation thread.
                match kind {
                    Loaded::Material { edge, file, .. } => {
                        render::prepare_tile(&bytes, format, (edge < file).then_some(edge)).map(Ready::Packet)
                    }
                    Loaded::Background => render::prepare_background(&bytes).map(Ready::Packet),
                    Loaded::Page(_) => Ok(Ready::Page(Box::new(page.ok_or("No renderer for geometry")??.read(&bytes)?))),
                    Loaded::Virtual { .. } => unreachable!("virtual pages use load_virtual"),
                }
            });
            let _ = tx.send((generation, kind, None, result));
        });
    }
    fn load_virtual(
        &mut self,
        slot: u32,
        file: String,
        full_name: String,
        mask: u32,
        format: u32,
    ) {
        let cached = self.virtual_pages.cache_get(&full_name);
        let from_cache = cached.is_some();
        let vgen = self.virtual_pages.begin_job(file.clone());
        let tx = self.tx.clone();
        let generation = self.generation;
        let kind = Loaded::Virtual {
            slot,
            name: file,
            cache_key: full_name.clone(),
            vgen,
            from_cache,
        };
        if let Some(bytes) = cached {
            std::thread::spawn(move || {
                let result = render::prepare_virtual_page(&bytes, mask, format).map(Ready::Packet);
                let _ = tx.send((generation, kind, None, result));
            });
            return;
        }
        let job = self.bundle.job(&full_name);
        std::thread::spawn(move || {
            let (raw, result) = match job.and_then(|(reader, name, pin)| reader.read(&name, &pin)) {
                Ok(bytes) => {
                    let prepared = render::prepare_virtual_page(&bytes, mask, format);
                    let raw = prepared.is_ok().then_some(bytes);
                    (raw, prepared)
                }
                Err(e) => (None, Err(e)),
            };
            let _ = tx.send((generation, kind, raw, result.map(Ready::Packet)));
        });
    }
    fn collect(&mut self) {
        while let Ok((generation, kind, raw, result)) = self.rx.try_recv() {
            if let Loaded::Virtual {
                slot,
                name,
                cache_key,
                vgen,
                from_cache,
            } = kind
            {
                let store_raw = (!from_cache).then_some(raw).flatten();
                let result = result.map(|ready| match ready {
                    Ready::Packet(packet) => packet,
                    Ready::Page(_) => unreachable!("virtual pages load packets"),
                });
                if let Some(err) = self
                    .virtual_pages
                    .finish_job(vgen, slot, name, cache_key, store_raw, result)
                {
                    self.notice(
                        "Virtual material tiles unavailable. Keeping the resident maps.",
                        err,
                    );
                }
                continue;
            }
            match kind {
                Loaded::Page(_) => self.paging = self.paging.saturating_sub(1),
                _ => self.active = self.active.saturating_sub(1),
            }
            if let Loaded::Material { slot, edge, .. } = kind
                && let Some(i) = self.reading.iter().position(|r| *r == (slot, edge))
            {
                self.reading.swap_remove(i);
            }
            if generation != self.generation {
                continue;
            }
            match (kind, result) {
                (Loaded::Virtual { .. }, _) => unreachable!(),
                (Loaded::Page(id), Ok(Ready::Page(page))) => self.complete.push_back(Item::Page(id, page)),
                (Loaded::Page(_), Ok(_)) | (_, Ok(Ready::Page(_))) => unreachable!("only pages load geometry"),
                (Loaded::Page(id), Err(e)) => {
                    self.failed.insert(id as i64);
                    self.notice("Detail unavailable. Keeping distant scenery.", e);
                }
                (Loaded::Material { slot, edge, .. }, Ok(Ready::Packet(bytes))) => self.complete.push_back(Item::Packed(Packed {
                    id: -(slot as i64) - 1,
                    edge,
                    packet: Packet::new(bytes),
                    offset: 0,
                    background: false,
                })),
                (Loaded::Material { slot, edge, extra, .. }, Err(e)) => {
                    if extra {
                        self.detail_jobs.remove(&slot);
                        self.detail_failed.insert(slot);
                    }
                    if let Some(startup) = &mut self.startup {
                        startup.unavailable(slot, edge);
                    }
                    self.notice(
                        if extra {
                            "Extra material detail unavailable. Keeping the resident maps."
                        } else {
                            "Using base material detail."
                        },
                        e,
                    );
                }
                (Loaded::Background, Ok(Ready::Packet(bytes))) => self.complete.push_back(Item::Packed(Packed {
                    id: 0,
                    edge: 0,
                    packet: Packet::new(bytes),
                    offset: 0,
                    background: true,
                })),
                (Loaded::Background, Err(e)) => {
                    self.notice("Extra sky detail unavailable. Keeping the base sky.", e)
                }
            }
        }
    }
    /// Hand the oldest finished read, or its next rows, to the renderer.
    /// Returns whether there was one.
    fn upload(&mut self) -> bool {
        let Some(View::Spatial(r)) = &mut self.view else {
            return false;
        };
        let mut item = match self.complete.pop_front() {
            None => return false,
            Some(Item::Packed(item)) => item,
            Some(Item::Page(id, page)) => {
                if let Err(e) = r.install_page(*page) {
                    self.failed.insert(id as i64);
                    self.notice("Detail unavailable. Keeping distant scenery.", e);
                }
                return true;
            }
        };
        let p = &item.packet;
        let applied = if item.background {
            r.background_slice(p, item.offset)
        } else if item.edge > 512 && prepared(p) {
            // Keep one prepared packet and yield to ready mesh pages
            // between bounded whole-row uploads.
            r.material_slice((-1 - item.id) as u32, item.edge, p, item.offset)
        } else {
            r.materials(p).map(|_| 0) // Conventional maps or MAT1 fallback.
        };
        if item.edge > 512 && !matches!(applied, Ok(1..)) {
            let slot = (-1 - item.id) as u32;
            self.detail_jobs.remove(&slot);
            if applied.is_err() {
                self.detail_failed.insert(slot);
            }
        }
        match applied {
            Ok(0) => {}
            Ok(offset) => {
                item.offset = offset;
                // The renderer takes one map's rows at a time.
                let sliced = |i: &Packed| !i.background && i.edge > 512;
                if sliced(&item) && self.complete.iter().filter_map(Item::packed).any(sliced) {
                    self.complete.push_front(Item::Packed(item));
                } else {
                    self.complete.push_back(Item::Packed(item));
                }
            }
            Err(e) if item.background => {
                self.notice("Extra sky detail unavailable. Keeping the base sky.", e)
            }
            Err(e) => {
                self.failed.insert(item.id);
                if let Some(startup) = &mut self.startup {
                    startup.unavailable((-1 - item.id) as u32, item.edge);
                }
                self.notice("Detail unavailable. Keeping distant scenery.", e);
            }
        }
        true
    }
    fn stream(&mut self) {
        self.collect();
        let Some(View::Spatial(_)) = &self.view else {
            return;
        };
        // Leave bandwidth and memory to the maps the menu waits for.
        if self.startup.as_ref().is_some_and(Startup::waiting) {
            let begin = Instant::now();
            loop {
                let more = self.upload();
                self.start_early();
                if !more || begin.elapsed() >= STARTUP_UPLOADS {
                    return;
                }
                self.collect();
            }
        }
        self.follow_goals();
        // One upload a frame, and more while the next is only a copy.
        let begin = Instant::now();
        while self.upload() && begin.elapsed() < PLAY_UPLOADS && self.complete.front().is_some_and(Item::copy) {}
        // A graphics card without block formats takes a 2048 pair as 42.7 MiB
        // with mips. Then one map starts a frame, detail waits for an idle
        // queue, and at most one large packet is in flight. In blocks a pair
        // is a quarter of that, so only the reads are bounded.
        let blocks = self.block_format() != 0;
        let reads = if blocks { PLAY_READS } else { 2 };
        let staged = self.complete.iter().filter_map(Item::packed).count();
        while !self.requests.is_empty() && self.active < reads && staged < reads {
            let allow_extra = if blocks {
                // Two at a time, and the third read stays free for base maps.
                self.reading.iter().filter(|r| r.1 > 512).count() < 2
            } else {
                self.active + self.paging == 0 && self.complete.is_empty()
            };
            let Some(request) = self.next_material(allow_extra) else {
                break;
            };
            self.load_material(request);
            if !blocks {
                break;
            }
        }
        if self.background && self.requests.is_empty() && self.active + self.paging == 0 && self.complete.is_empty() {
            self.background = false;
            let name = format!("{}background.sky", self.level_prefix);
            self.load(name, Loaded::Background);
        }
        // Virtual tiles follow the visible base maps, which stand in for them
        // meanwhile. Offscreen base maps and extra detail stream beside them.
        if !self.awaiting_visible_base() {
            self.stream_virtual();
        }
        // An evicted hierarchy page, or one refused room, may be fetched again.
        if let Some(View::Spatial(r)) = &mut self.view {
            for id in r.released() {
                self.held.remove(&id);
            }
        }
        let mut pages = self.paging + self.complete.iter().filter(|i| i.packed().is_none()).count();
        if pages >= PLAY_PAGES {
            return;
        }
        let wanted = match &self.view {
            Some(View::Spatial(r)) => r.requests(),
            _ => return,
        };
        for id in wanted {
            if pages >= PLAY_PAGES {
                break;
            }
            if self.held.contains(&id) || self.failed.contains(&(id as i64)) {
                continue;
            }
            let Some(name) = page_file(&self.scenery, &self.level_prefix, id) else {
                continue;
            };
            self.held.insert(id);
            self.load(name, Loaded::Page(id));
            pages += 1;
        }
    }
    /// What the renderer holds and drew last. While the game runs [`Event::Statistics`]
    /// brings only a part of it now and then.
    pub fn graphics(&mut self) -> Option<Value> {
        self.view.as_mut().map(|view| graphics_report(view, &self.virtual_pages, &self.restored))
    }
    /// Whether the view still waits for streamed content: packages of cells,
    /// geometry pages or texture tiles. The renderer learns what a view needs
    /// a few frames after it was drawn, so ask over several frames.
    pub fn streaming(&mut self) -> bool {
        if self.cells.as_ref().is_some_and(StreamedCellFeed::waiting) || self.awaiting_visible_base() {
            return true;
        }
        let Some(View::Spatial(r)) = &mut self.view else {
            return false;
        };
        r.requests().iter().any(|&id| !self.failed.contains(&(id as i64))) || !r.virtual_requests().is_empty()
    }
    /// Hand the renderer the prepared virtual pages that its next upload has
    /// room for and start those its tile feedback wants most.
    fn stream_virtual(&mut self) {
        loop {
            let Some(View::Spatial(r)) = &mut self.view else {
                return;
            };
            if !r.virtual_room() {
                break;
            }
            let Some((slot, name, packet)) = self.virtual_pages.take_ready() else {
                break;
            };
            match r.virtual_tiles(slot, &packet) {
                Ok(_) => self.virtual_pages.mark_applied(),
                Err(e) => {
                    self.virtual_pages.mark_apply_failed(name);
                    self.notice("Virtual material tiles unavailable. Keeping the resident maps.", e);
                    return;
                }
            }
        }
        let Some(View::Spatial(r)) = &mut self.view else {
            return;
        };
        let (wanted, format) = (r.virtual_requests(), r.virtual_format());
        let jobs = virtual_jobs(wanted.len() / 5);
        for page in wanted.chunks_exact(5) {
            if self.virtual_pages.active() >= jobs {
                break;
            }
            let &[slot, level, x, y, mask] = page else { continue };
            let Some((file, full)) =
                self.virtual_pages
                    .resolve_request(&self.bundle, &self.level_prefix, slot, level, x, y)
            else {
                continue;
            };
            self.load_virtual(slot, file, full, mask, format);
        }
    }
    fn state(&mut self, all: bool, listener: Option<Value>) {
        self.last_hud = self.game.tick() as i64;
        self.events.push(Self::tell(&self.game, &mut self.events_index, &mut self.occlusion, all, listener));
    }
    /// The state of the game and what happened in it since `told`.
    fn tell(game: &Game, told: &mut usize, occlusion: &mut Option<crate::audio::occlusion::Occlusion>, all: bool, listener: Option<Value>) -> Event {
        let hud = game.hud_value();
        let mut events = match parse(&game.events(if all { 0 } else { *told })) {
            Value::Array(list) => list,
            _ => vec![],
        };
        *told = if all { events.len() } else { *told + events.len() };
        // Occlusion for the sounds now playing, measured beside the simulation.
        let eye = crate::audio::mixer::vector(&listener.as_ref().unwrap_or(&hud["play"]["camera"])["eye"]);
        if all && let Some(o) = occlusion {
            o.jump()
        }
        let acoustics = occlusion.as_mut().and_then(|o| o.measure(game, eye, &mut events));
        Event::State { hud, events, all, listener, acoustics, heard: false }
    }
    fn changed(&mut self) {
        self.arm_active = false;
        self.game.carry = 0.;
        self.last_committed_look = [0., 0.];
        self.must_refresh = true;
        self.control_key = None;
        self.cut_tick = -1;
        self.shown_tick = -1;
        self.state(true, None);
    }
    fn apply_controls(game: &mut Game, begun: u32, key: &mut Option<String>, input: &Map<String, Value>, pulse: Option<&Map<String, Value>>) -> Res<()> {
        match pulse {
            Some(pulse) => {
                let mut merged = input.clone();
                merged.extend(pulse.clone());
                game.controls_after(begun, &Value::Object(merged).to_string())?;
                *key = None;
            }
            None => {
                let text = Value::Object(input.clone()).to_string();
                if key.as_deref() != Some(&text) {
                    game.controls_after(begun, &text)?;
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
                    self.game.carry = 0.;
        self.last_committed_look = [0., 0.];
                    break;
                }
                Ok(Tick::Loaded(bundle)) => {
                    self.level_held = false;
                    self.publish_level(bundle);
                    self.game.carry = 0.;
        self.last_committed_look = [0., 0.];
                    break;
                }
                Ok(Tick::Advanced) => {
                    self.level_held = false;
                    self.game.carry -= 1.;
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
    fn seat_views(&mut self, chosen: bool, menu: bool, reduced_motion: bool, alpha: f64, size: Size, missed: &Value) -> Vec<Value> {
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
        for (i, v) in views.iter_mut().enumerate() {
            v["fov"] = json!(clamp(v["fov"].as_f64().unwrap_or(60.), 5., 155.));
            if reduced_motion {
                v["roll"] = json!(0);
            }
            v["cut"] = json!(v["cut"] == true && fresh || listed(&missed["views"], &json!(i)));
        }
        views
    }
    fn render_targets(&mut self, alpha: f64, missed: &Value) -> Option<Map<String, Value>> {
        if !self.scripted || !matches!(self.view, Some(View::Spatial(_))) {
            return None;
        }
        let Value::Object(mut map) = parse(&self.game.game_render_targets(alpha as f32)) else {
            return None;
        };
        if map.is_empty() {
            return None;
        }
        let tick = self.game.tick() as i64;
        let fresh = self.rtt_cut_tick != tick;
        if fresh && map.values().any(|v| v["cut"] == true) {
            self.rtt_cut_tick = tick;
        }
        for (id, v) in &mut map {
            v["cut"] = json!(v["cut"] == true && fresh || listed(&missed["targets"], &json!(id)));
        }
        Some(map)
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
    /// Supported VSync modes for the active desktop surface.
    pub fn vsync_modes(&self) -> Vec<&'static str> {
        match &self.view {
            Some(View::Spatial(r)) => r.vsync_modes(),
            _ => vec!["on"],
        }
    }
    /// Active VSync mode on the desktop surface.
    pub fn vsync_mode(&self) -> &'static str {
        match &self.view {
            Some(View::Spatial(r)) => r.vsync_mode(),
            _ => self.size.vsync,
        }
    }
    pub fn resize(&mut self, size: Size) {
        if size == self.size {
            return;
        }
        let change_filter = self.size.anti_aliasing != size.anti_aliasing;
        let change_vsync = self.size.vsync != size.vsync;
        self.size = size;
        match &mut self.view {
            Some(View::Spatial(r)) => {
                if change_filter {
                    r.set_anti_aliasing(size.anti_aliasing);
                }
                if change_vsync {
                    let _ = r.set_vsync(size.vsync);
                }
                r.resize(
                    size.width,
                    size.height,
                    size.scale as f32,
                    Some(size.resolve_width),
                    Some(size.resolve_height),
                );
            }
            Some(View::Planar(r)) => r.resize(size.width, size.height),
            None => {
                if let Some(connecting) = &mut self.connecting {
                    each!(connecting, c => c.resize(size.width, size.height, size.scale as f32));
                }
                if let Some(opening) = &mut self.opening {
                    opening.resize(size.width, size.height, size.scale as f32, Some([size.resolve_width, size.resolve_height]));
                }
            }
        }
    }
    /// Advance the fixed clock by the elapsed real time, then draw. `None`
    /// means the surface was not available and nothing was presented.
    /// `hear` takes the states of the game before anything is drawn. Drawing can
    /// wait for the display, and sounds should not.
    pub fn frame(&mut self, size: Size, args: FrameArgs, hear: &mut dyn FnMut(&Event)) -> Res<Option<FrameOut>> {
        if self.suspended {
            return Ok(None);
        }
        self.begin_due()?;
        if self.view.is_none() && !self.open_frame(size, args.interface.as_ref())? {
            return Ok(None);
        }
        // Frames of the loading screen are not measured.
        self.times.begin(args.target_ms);
        if args.menu {
            self.hold = None;
        }
        let holding = self.hold.is_some();
        let rate = if holding { 0. } else { clamp(args.speed, 0., 16.) };
        let pulse_look = args.pulse.as_ref().map_or([0., 0.], |p| {
            [
                p.get("lookDX").and_then(Value::as_f64).unwrap_or(0.),
                p.get("lookDY").and_then(Value::as_f64).unwrap_or(0.),
            ]
        });
        let tick_before = self.game.tick();
        let mut passed = Passed::default();
        if rate != 0. && !self.game.ended() {
            let elapsed = clamp(args.elapsed, 0., 0.24) * 60. * rate;
            if self.levels.is_some() {
                self.game.carry += elapsed;
                let max_steps = (30. * rate.max(1.)).min(240.) as u32;
                let limit = args.stop_at_tick.map_or(max_steps, |t| t.saturating_sub(self.game.tick()));
                let steps = max_steps.min(self.game.carry.floor() as u32).min(limit);
                if steps != 0 {
                    self.step_levels(&args, steps)?;
                    passed.here = self.game.tick().saturating_sub(tick_before);
                    passed.first = (passed.here > 0).then_some(tick_before + 1);
                }
            } else {
                let key = &mut self.control_key;
                passed = self.game.pass(elapsed, clamp(args.elapsed, 0., 0.24) * 1000., args.stop_at_tick.unwrap_or(u32::MAX), |game, begun, first| {
                    let (true, Some(input)) = (self.scripted, &args.input) else { return Ok(()) };
                    if first && let Some(pulse) = &args.pulse {
                        return Self::apply_controls(game, begun, key, input, Some(pulse));
                    }
                    Self::apply_controls(game, begun, key, input, None)
                })?;
            }
        }
        // The turn that the state on screen has, and what goes on top of it.
        if let Some(first) = passed.first {
            self.begun_looks.push_back((first, pulse_look));
        }
        // The game may be elsewhere since then.
        let begun = self.game.begun();
        self.begun_looks.retain(|(tick, _)| *tick <= begun);
        if passed.beside + passed.here > 0 {
            self.last_committed_look = [0., 0.];
        }
        while let Some(&(tick, look)) = self.begun_looks.front()
            && tick <= self.game.tick()
        {
            if tick == self.game.tick() {
                self.last_committed_look = look;
            }
            self.begun_looks.pop_front();
        }
        let uncommitted_look = if args.menu || rate == 0. || self.game.ended() {
            self.last_committed_look = [0., 0.];
            [0., 0.]
        } else {
            let waiting = if passed.first.is_some() { [0., 0.] } else { pulse_look };
            self.begun_looks.iter().fold(waiting, |sum, (_, look)| [sum[0] + look[0], sum[1] + look[1]])
        };
        // A scripted inspection can follow a video preference immediately.
        // Publish the actual renderer state with the first changed frame,
        // leaving live resize and pacing measurements on their usual cadence.
        let changed_display = self.render_when_occluded && self.size != size;
        self.resize(size);
        let tick = self.game.tick();
        let ended = self.game.ended();
        let alpha = if rate != 0. && !self.level_held && !ended { self.game.carry.clamp(0., 1.) } else { 1. };
        let chosen = args.camera.as_ref().is_some_and(|c| !c.is_null());
        // Cameras that were cut in a tick since the last picture and that no picture has shown.
        let missed = parse(&self.game.missed_cuts(self.shown_tick as i32));
        let mut lens = match args.camera {
            Some(lens) if !lens.is_null() => lens,
            _ if self.scripted => parse(&self.game.game_camera(alpha as f32)),
            _ => Value::Null,
        };
        let cut = lens["cut"] == true && self.cut_tick != tick as i64;
        if cut {
            self.cut_tick = tick as i64;
        }
        let cut = cut || !chosen && missed["camera"] == true;
        if lens.is_object() && self.scripted && !args.menu && args.reduced_motion {
            lens["roll"] = json!(0);
        }
        let mut opts = lens.as_object().cloned().unwrap_or_default();
        opts.insert("scale".into(), json!(size.scale));
        opts.insert("alpha".into(), json!(alpha));
        let seconds = if args.menu {
            args.time
        } else {
            tick as f64 / 60. + if rate != 0. { self.game.carry / 60. } else { 0. }
        };
        opts.insert("seconds".into(), json!(seconds));
        opts.insert("cut".into(), json!(args.cut || self.must_refresh || cut));
        opts.insert("clearGi".into(), json!(args.rebuild || self.rebuild_level));
        opts.insert("live".into(), json!(true));
        if holding {
            opts.insert("tilesOnly".into(), json!(true));
        }
        if let Some(shading) = args.shading {
            opts.insert("shading".into(), shading);
        }
        if let Some(scale) = args.cluster_error_scale {
            opts.insert("clusterErrorScale".into(), json!(scale));
        }
        if let Some(mib) = args.shadow_cache_mib {
            opts.insert("shadowCacheMiB".into(), json!(mib));
        }
        let views = self.seat_views(chosen, args.menu, args.reduced_motion, alpha, size, &missed);
        let split = !views.is_empty();
        if split {
            opts.insert("views".into(), Value::Array(views));
        }
        let frame_cut = args.cut || self.must_refresh || cut;
        if frame_cut {
            self.last_committed_look = [0., 0.];
        }
        if !args.menu && !split && !chosen && rate != 0. && !ended
            && let Some(cfg) = args.look_preview
        {
            let carry_back = if frame_cut { 0. } else { (1. - alpha).max(0.) };
            let dx = uncommitted_look[0] + carry_back * self.last_committed_look[0];
            let dy = uncommitted_look[1] + carry_back * self.last_committed_look[1];
            if dx != 0. || dy != 0. {
                let limit = f64::from(std::f32::consts::TAU);
                opts.insert(
                    "lookPreview".into(),
                    json!({
                        "yaw": (dx * cfg.yaw_rad).clamp(-limit, limit),
                        "pitch": (dy * cfg.pitch_rad).clamp(-limit, limit),
                        "maxPitchDeg": cfg.max_pitch_deg,
                        "viewmodel": cfg.viewmodel,
                    }),
                );
            }
        }
        if let Some(rtt) = self.render_targets(alpha, &missed) {
            opts.insert("renderTargets".into(), Value::Object(rtt));
        }
        let mut camera_arm = if split { None } else { self.resolve_arm(&lens, &mut opts, args.menu) };
        let step = if self.scripted { 1 } else { 3 };
        let mut due = None;
        if self.must_refresh
            || (tick as i64 != self.last_hud
                && ((self.last_hud - tick as i64).abs() >= step || ended || rate == 0.))
        {
            self.last_hud = tick as i64;
            due = Some(camera_arm.as_ref().map(|a| a["resolved"].clone()).filter(|v| !v.is_null()));
        }
        // The game's news and its sounds want nothing of the picture. This thread sees to them while
        // the others work out the models.
        let (game, told, occlusion, events) = (&self.game, &mut self.events_index, &mut self.occlusion, &mut self.events);
        let mut news = || {
            events.extend(due.take().map(|listener| Self::tell(game, told, occlusion, false, listener)));
            for event in events.iter_mut() {
                if matches!(event, Event::State { heard: false, .. }) {
                    hear(event);
                }
                if let Event::State { heard, .. } = event {
                    *heard = true;
                }
            }
        };
        let view = self.view.as_mut().expect("renderer");
        if let (Some(model), Some(_)) = (&args.interface, &self.interface) {
            view.interface_frame(&model.to_string())?;
        }
        let start = Instant::now();
        let drawn = view.draw(&self.game, &Value::Object(opts).to_string(), &mut news);
        // In case the picture ended before the models.
        news();
        let frame = view.frame_number();
        let shown = matches!(drawn, Ok(true)) && !holding;
        self.times.draw(start, Instant::now(), view.take_handoff(), shown.then_some(frame));
        if !drawn? {
            self.load_unseen()?;
            return Ok(None);
        }
        if let Some(hold) = &mut self.hold {
            hold.draws += 1;
            self.stream();
            let found = self.view.as_mut().and_then(View::spatial).map_or(Some(true), |r| r.tiles_found());
            let now = self.now();
            let Some(hold) = &mut self.hold else { return Ok(None) };
            let (ms, draws) = (now - hold.since, hold.draws);
            if found.is_some() {
                hold.until.get_or_insert(ms + HOLD_MS);
            }
            if found == Some(true) || ms > hold.until.unwrap_or(COMPILE_MS) {
                self.hold = None;
                self.restored = json!({"found":found == Some(true),"draws":draws,"ms":crate::input::round3(ms)});
            }
            return Ok(None);
        }
        self.shown_tick = tick as i64;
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
        if !self.launch.done {
            self.launch.presented(render::timestamp());
        }
        // The first successful draw starts the deadline. GPU initialization
        // and skipped presentations before that first frame don't consume it.
        if self.startup.as_ref().is_some_and(Startup::waiting) {
            let now = self.now();
            self.stream();
            if let (Some(startup), Some(View::Spatial(r))) = (&mut self.startup, &self.view) {
                startup.presented(now, &r.resident_materials());
            }
        } else if !args.defer_detail {
            self.stream();
        }
        let refreshed = std::mem::take(&mut self.must_refresh);
        let view = self.view.as_mut().expect("renderer");
        // The first submitted frame of a resident world owns the new
        // lighting, geometry and memory figures.
        let whole = self.rebuild_level || refreshed || changed_display || (self.render_when_occluded && frame == 1);
        if whole {
            self.glance = None;
        } else if args.sequence & 31 == 0 {
            self.glance.get_or_insert_default();
        }
        let glance = self.glance.as_mut().is_some_and(|(part, report)| {
            *part += 1;
            view.glance(*part - 1, report)
        });
        if whole || glance {
            self.rebuild_level = false;
            let level = self
                .levels
                .is_some()
                .then(|| self.source["game"]["scene"].as_str().unwrap_or_default().to_string());
            // The report reads the latest timestamp row without taking it,
            // so it goes before the rows are drained.
            let report = match self.glance.take() {
                Some((_, report)) => report,
                None => graphics_report(view, &self.virtual_pages, &self.restored),
            };
            let gpu = view.timings();
            self.times.gpu(&gpu, report["device"]["timestampsAvailable"] != false);
            self.times.gpu_parts(view.gpu_parts());
            self.events.push(Event::Statistics {
                gpu,
                report,
                whole,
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
            elements: view.interface_elements(),
            camera_arm,
            views,
        }))
    }
    /// A recovery does without the `state`. It is written when something has failed, and asks
    /// the game for as little as possible.
    pub fn checkpoint(&self, state: bool) -> Snapshot {
        let kept = if state { self.game.keep().ok() } else { None };
        Snapshot {
            tick: self.game.tick(),
            record: kept.as_ref().map_or_else(|| self.game.save(), |kept| kept.record()),
            kept,
            hud: parse(&self.game.hud()),
            interface: self.interface_state(),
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
            self.game.replace(next);
            self.publish_level(bundle);
        } else if let Some(before_commit) = before_commit {
            let mut next = self.game.navigation_copy()?;
            mutate(&mut next)?;
            if let Some(view) = &mut self.view {
                before_commit(view)?;
            }
            self.game.replace(next);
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
    /// Go on with the run of a save, which `Opening` gave. Returns its tick. With `rewind` the
    /// game is left at tick zero so the recording can be watched.
    pub fn restore(&mut self, run: world::Run<world::Resting>, rewind: bool, interface: Option<&str>) -> Res<u32> {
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
                next.take_run(run.wake()?)?;
                until = next.tick();
                if rewind {
                    next.seek(0)?;
                }
                Ok(())
            },
            Some(&mut commit),
        )?;
        let since = self.now();
        if let Some(r) = self.view.as_mut().and_then(View::spatial) {
            r.seek_tiles();
            self.hold = (r.tiles_found() != Some(true)).then_some(Hold { since, until: None, draws: 0 });
        }
        Ok(until)
    }

    // Live-swap support: in-place material, model, scene, program, UI and
    // runtime-parameter swaps with generation-fenced virtual-texture reset
    // and automatic reverse rollback on failure.

    pub fn swap_ui(&mut self, pack: Vec<u8>) -> Res<Value> {
        if self.suspended || self.reopening() {
            return Err("Renderer is suspended".into());
        }
        let Some(view) = &mut self.view else {
            return Err("Renderer is not ready".into());
        };
        let raw = view.interface_load(&pack)?;
        self.interface = Some(pack);
        self.must_refresh = true;
        let mut out = parse(&raw);
        if let Some(obj) = out.as_object_mut() {
            obj.insert("tick".into(), json!(self.game.tick()));
        }
        Ok(out)
    }

    pub fn swap_params(
        &mut self,
        values: &Map<String, Value>,
        preview: bool,
        clear_preview: &[String],
    ) -> Res<Value> {
        let out = apply_params_to_game(&mut self.game, values, preview, clear_preview)?;
        self.must_refresh = true;
        Ok(out)
    }

    pub fn swap_program(
        &mut self,
        target: &Bundle,
        from_rev: &str,
        to_rev: &str,
        expected_tick: Option<u32>,
    ) -> Res<Value> {
        let tick = self.game.tick();
        if let Some(want) = expected_tick
            && want != tick
        {
            return Err(format!("Program replacement tick mismatch. Current tick is {tick}"));
        }
        let world_text = target.text("world.json")?;
        let code = target.read("orders.psbc")?;
        let answer = parse(&self.game.reload_program(&world_text, &code, from_rev, to_rev)?);
        self.source = parse(&world_text);
        self.must_refresh = true;
        Ok(json!({
            "tick": self.game.tick(),
            "previousBuild": self.bundle.build(),
            "programBuild": target.build(),
            "result": answer,
        }))
    }

    pub fn swap_materials(
        &mut self,
        target: Bundle,
        expected_tick: Option<u32>,
    ) -> Res<Value> {
        if self.suspended || self.reopening() {
            return Err("Renderer is suspended".into());
        }
        let tick = self.game.tick();
        if let Some(want) = expected_tick
            && want != tick
        {
            return Err(format!("Material replacement tick mismatch. Current tick is {tick}"));
        }
        let scenery_text = target.text("scenery.json")?;
        let next_scenery = parse(&scenery_text);
        let coarse = if target.has("materials/coarse.mat") {
            Some(target.read("materials/coarse.mat")?)
        } else {
            None
        };
        let (answer, resident) = {
            let Some(View::Spatial(r)) = &mut self.view else {
                return Err("Material replacement requires the spatial renderer".into());
            };
            let raw = poll_now(r.replace_materials(
                &self.game,
                tick,
                scenery_text.clone(),
                coarse.clone().unwrap_or_default(),
            ))?;
            (parse(&raw), r.resident_materials())
        };
        let previous_build = self.bundle.build().to_string();
        let next_build = target.build().to_string();
        self.next_generation();
        if let (Some(cur), Some(mats)) = (
            self.scenery.as_object_mut(),
            next_scenery.get("materials").cloned(),
        ) {
            cur.insert("materials".into(), mats);
        } else {
            self.scenery = next_scenery;
        }
        self.scenery_text = scenery_text;
        self.coarse = coarse;
        self.bundle = target;
        self.queue_materials(Some(resident));
        self.must_refresh = true;
        Ok(json!({
            "tick": tick,
            "previousBuild": previous_build,
            "materialBuild": next_build,
            "result": answer,
        }))
    }

    pub fn swap_models(
        &mut self,
        target: Bundle,
        expected_tick: Option<u32>,
        keep_collider: bool,
    ) -> Res<Value> {
        if self.suspended || self.reopening() {
            return Err("Renderer is suspended".into());
        }
        let tick = self.game.tick();
        if let Some(want) = expected_tick
            && want != tick
        {
            return Err(format!("Model replacement tick mismatch. Current tick is {tick}"));
        }
        let scenery_text = target.text("scenery.json")?;
        let next_scenery = parse(&scenery_text);
        let base = crate::bundle::foundation(&next_scenery, "", |name| target.read(name))?;
        let coarse = if target.has("materials/coarse.mat") {
            Some(target.read("materials/coarse.mat")?)
        } else {
            None
        };
        let (answer, keep, resident) = {
            let Some(View::Spatial(r)) = &mut self.view else {
                return Err("Model replacement requires the spatial renderer".into());
            };
            let keep: Vec<u32> = parse(&r.report())["geometry"]["resident"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_u64().map(|n| n as u32))
                .filter(|id| *id < 32)
                .collect();
            let raw = poll_now(r.replace_models(
                &self.game,
                tick,
                scenery_text.clone(),
                base.clone(),
                coarse.clone().unwrap_or_default(),
            ))?;
            (parse(&raw), keep, r.resident_materials())
        };
        let previous_build = self.bundle.build().to_string();
        let next_build = target.build().to_string();
        self.next_generation();
        self.arm = None;
        self.arm_active = false;
        self.scenery = next_scenery;
        self.scenery_text = scenery_text;
        self.base = base;
        self.coarse = coarse;
        self.bundle = target;
        self.held.clear();
        for id in keep {
            self.held.insert(id);
        }
        self.failed.clear();
        self.cell_models()?;
        self.queue_materials(Some(resident));
        self.must_refresh = true;
        Ok(json!({
            "tick": tick,
            "previousBuild": previous_build,
            "modelBuild": next_build,
            "keepCollider": keep_collider,
            "result": answer,
        }))
    }

    pub fn swap_scene(
        &mut self,
        target: Bundle,
        from_rev: &str,
        to_rev: &str,
        pose_mode: &str,
        expected_tick: Option<u32>,
    ) -> Res<Value> {
        if self.suspended || self.reopening() {
            return Err("Renderer is suspended".into());
        }
        let tick = self.game.tick();
        if let Some(want) = expected_tick
            && want != tick
        {
            return Err(format!("Scene replacement tick mismatch. Current tick is {tick}"));
        }
        let world_text = target.text("world.json")?;
        let scenery_text = target.text("scenery.json")?;
        let next_scenery = parse(&scenery_text);
        let base = crate::bundle::foundation(&next_scenery, "", |name| target.read(name))?;
        let coarse = if target.has("materials/coarse.mat") {
            Some(target.read("materials/coarse.mat")?)
        } else {
            None
        };
        let sky = if target.has("world.sky") {
            Some(target.read("world.sky")?)
        } else {
            None
        };
        let prev_world = self.source.to_string();
        let game_answer = parse(&self.game.swap_scene(&world_text, from_rev, to_rev, pose_mode)?);
        let gpu_result = {
            let Some(View::Spatial(r)) = &mut self.view else {
                let _ = self.game.swap_scene(&prev_world, to_rev, from_rev, "preserve");
                return Err("Scene replacement requires the spatial renderer".into());
            };
            poll_now(r.replace_scene(
                &self.game,
                tick,
                scenery_text.clone(),
                base.clone(),
                coarse.clone().unwrap_or_default(),
                sky.clone().unwrap_or_default(),
            ))
            .map(|raw| (parse(&raw), r.resident_materials()))
        };
        let (gpu_answer, resident) = match gpu_result {
            Ok(pair) => pair,
            Err(err) => {
                let _ = self.game.swap_scene(&prev_world, to_rev, from_rev, "preserve");
                return Err(err);
            }
        };
        let previous_build = self.bundle.build().to_string();
        let next_build = target.build().to_string();
        self.next_generation();
        self.arm = None;
        self.arm_active = false;
        self.source = parse(&world_text);
        self.scenery = next_scenery;
        self.scenery_text = scenery_text;
        self.base = base;
        self.coarse = coarse;
        if let Some(sky) = sky {
            self.sky = Some(sky);
        }
        self.bundle = target;
        self.held.clear();
        self.held.insert(0);
        self.failed.clear();
        self.cell_models()?;
        let cameras = lenses(&self.source["scene"]["entities"])
            .into_iter()
            .map(|(id, mut lens)| {
                lens["id"] = json!(id);
                lens
            })
            .collect();
        self.events.push(Event::LevelCameras(cameras));
        self.queue_materials(Some(resident));
        self.must_refresh = true;
        self.rebuild_level = true;
        Ok(json!({
            "tick": tick,
            "previousBuild": previous_build,
            "sceneBuild": next_build,
            "poseMode": game_answer["poseMode"],
            "epoch": game_answer["epoch"],
            "result": gpu_answer,
        }))
    }

    fn execute_live_swap(
        &mut self,
        target: Bundle,
        options: LiveSwapOptions,
    ) -> Res<(Value, Option<SwapCheckpoint>)> {
        let plan = DesktopSwapPlan::between(&self.bundle, &target, &options);
        if !plan.compatible {
            return Err(format!("Incompatible live swap: {}", plan.to_json()));
        }
        if plan.steps.is_empty() {
            return Ok((json!({
                "fromBuild": plan.from_build,
                "build": plan.to_build,
                "tick": self.game.tick(),
                "unchanged": true,
                "applied": [],
                "virtualTexture": {
                    "changed": plan.virtual_pages_changed,
                    "pages": plan.virtual_page_count,
                },
            }), None));
        }
        let prev_bundle = self.bundle.clone();
        let prev_interface = self.interface.clone();
        let from_build = prev_bundle.build().to_string();
        let to_build = target.build().to_string();
        let applied = match execute_desktop_steps(
            self,
            &plan.steps,
            |rt, step| match step {
                DesktopSwapStep::MaterialSwap => {
                    rt.swap_materials(target.clone(), options.expected_tick)
                }
                DesktopSwapStep::ModelSwap { keep_collider } => {
                    rt.swap_models(target.clone(), options.expected_tick, *keep_collider)
                }
                DesktopSwapStep::SceneSwap { pose_mode } => rt.swap_scene(
                    target.clone(),
                    &from_build,
                    &to_build,
                    pose_mode,
                    options.expected_tick,
                ),
                DesktopSwapStep::ProgramSwap => {
                    rt.swap_program(&target, &from_build, &to_build, options.expected_tick)
                }
                DesktopSwapStep::UiSwap => target.read("interface.pui").and_then(|p| rt.swap_ui(p)),
                DesktopSwapStep::ParamSwap {
                    values,
                    preview,
                    clear_preview,
                } => rt.swap_params(values, *preview, clear_preview),
            },
            |rt, prev_step, prev_res| match prev_step {
                DesktopSwapStep::MaterialSwap => rt.swap_materials(prev_bundle.clone(), None),
                DesktopSwapStep::ModelSwap { keep_collider } => {
                    rt.swap_models(prev_bundle.clone(), None, *keep_collider)
                }
                DesktopSwapStep::SceneSwap { .. } => {
                    rt.swap_scene(prev_bundle.clone(), &to_build, &from_build, "preserve", None)
                }
                DesktopSwapStep::ProgramSwap => {
                    rt.swap_program(&prev_bundle, &to_build, &from_build, None)
                }
                DesktopSwapStep::UiSwap => match &prev_interface {
                    Some(pack) => rt.swap_ui(pack.clone()),
                    None => Ok(Value::Null),
                },
                DesktopSwapStep::ParamSwap { preview, .. } => {
                    let prior = prev_res["rollback"]
                        .as_object()
                        .cloned()
                        .unwrap_or_default();
                    let clear: Vec<String> = prev_res["clearPreview"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect();
                    rt.swap_params(&prior, *preview, &clear)
                }
            },
        ) {
            Ok(applied) => applied,
            Err(err) => {
                self.bundle = prev_bundle;
                self.next_generation();
                return Err(err);
            }
        };

        self.bundle = target;
        let (param_rollback, clear_preview) = param_undo(&applied);
        let back = SwapCheckpoint {
            bundle: prev_bundle,
            pose_mode: options.pose_mode,
            param_rollback,
            clear_preview,
            preview_params: options.preview_params,
            keep_collider: options.keep_collider,
        };
        let applied_json: Vec<Value> = applied
            .into_iter()
            .enumerate()
            .map(|(index, (step, result))| {
                json!({
                    "index": index,
                    "kind": step.kind(),
                    "result": result,
                })
            })
            .collect();
        Ok((json!({
            "fromBuild": from_build,
            "build": to_build,
            "tick": self.game.tick(),
            "unchanged": false,
            "applied": applied_json,
            "virtualTexture": {
                "changed": plan.virtual_pages_changed,
                "pages": plan.virtual_page_count,
                "transfer": self.virtual_pages.report(),
            },
        }), Some(back)))
    }

    fn swap_receipt(&self, mut out: Value) -> Value {
        out["canRollback"] = json!(!self.swap_history.is_empty());
        out["canRedo"] = json!(!self.undone_swaps.is_empty());
        out
    }

    pub fn live_swap(&mut self, target: Bundle, options: LiveSwapOptions) -> Res<Value> {
        let (out, back) = self.execute_live_swap(target, options)?;
        if let Some(back) = back {
            self.undone_swaps.clear();
            remember(&mut self.swap_history, back);
        }
        Ok(self.swap_receipt(out))
    }

    pub fn rollback_live_swap(&mut self) -> Res<Value> {
        let Some(checkpoint) = self.swap_history.pop() else {
            return Err("No previous live swap to roll back".into());
        };
        match self.execute_live_swap(checkpoint.bundle.clone(), checkpoint.options("preserve")) {
            Ok((mut out, back)) => {
                if let Some(back) = back {
                    let pose_mode = checkpoint.pose_mode;
                    remember(&mut self.undone_swaps, SwapCheckpoint { pose_mode, ..back });
                }
                out["rolledBack"] = json!(true);
                Ok(self.swap_receipt(out))
            }
            Err(err) => {
                self.swap_history.push(checkpoint);
                Err(err)
            }
        }
    }

    /// Apply the swap again that was rolled back last.
    pub fn redo_live_swap(&mut self) -> Res<Value> {
        let Some(checkpoint) = self.undone_swaps.pop() else {
            return Err("No rolled back live swap to apply again".into());
        };
        match self.execute_live_swap(checkpoint.bundle.clone(), checkpoint.options(&checkpoint.pose_mode)) {
            Ok((mut out, back)) => {
                if let Some(back) = back {
                    remember(&mut self.swap_history, back);
                }
                out["redone"] = json!(true);
                Ok(self.swap_receipt(out))
            }
            Err(err) => {
                self.undone_swaps.push(checkpoint);
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::path::PathBuf;

    const LAYERS: [(u32, u32, u32, bool); 3] = [
        (0, 0, 2048, false), (1, 32, 2048, true), (2, 32, 0, true),
    ];

    #[test]
    fn launch_stages_end_at_the_first_frame() {
        let mut launch = Launch::default();
        launch.end("window", 200.);
        launch.end("files", 350.5);
        assert_eq!(launch.report(), json!({"loadingFrameMs":null,"firstFrameMs":null,"stagesMs":{"window":200.0,"files":150.5}}));
        launch.loading = Some(360.);
        launch.presented(400.);
        // A replaced device connects again, long after the launch.
        launch.end("device", 90000.);
        assert_eq!(launch.report(), json!({"loadingFrameMs":360.0,"firstFrameMs":400.0,"stagesMs":{"window":200.0,"files":150.5,"firstFrame":49.5}}));
    }

    #[test]
    fn startup_needs_an_explicit_opt_in_and_unresident_priority_slots() {
        for options in [
            Value::Null,
            json!({"timeoutMs":500}),
            json!({"waitForEarlyMaterials":false}),
            json!({"waitForEarlyMaterials":"true"}),
        ] {
            assert!(Startup::new(&options).is_none());
        }
        let options = json!({"waitForEarlyMaterials":true});
        let mut startup = Startup::new(&options).unwrap();
        startup.queue(&LAYERS[..1], false, &[64]);
        assert!(!startup.waiting());
        assert_eq!(startup.report(), json!({"ready":0,"total":0,"elapsedMs":0.0,"timedOut":false}));
        // Counted before there is a renderer, even when nothing is marked.
        let mut early = Startup::new(&options).unwrap();
        early.expect(&[(1, 0, 1024, true), (2, 0, 0, false)], false);
        assert_eq!(early.progress(), json!({"ready":0,"total":1}));
        early.expect(&[], false);
        assert!(early.waiting());
        early.queue(&[], false, &[]);
        assert!(!early.waiting());
        let mut compact = Startup::new(&options).unwrap();
        compact.queue(&LAYERS, true, &[64, 256, 256]);
        assert!(!compact.waiting());
        assert_eq!(compact.progress(), json!({"ready":2,"total":2}));
        // A later level or live edit cannot resurrect a loading screen.
        compact.queue(&LAYERS, false, &[64; 3]);
        assert!(!compact.waiting());
    }

    #[test]
    fn startup_waits_for_the_last_detail_row_and_counts_slots_once() {
        let mut startup = Startup::new(&json!({"waitForEarlyMaterials":true})).unwrap();
        startup.queue(&LAYERS, false, &[64, 64, 512]);
        assert_eq!(startup.progress(), json!({"ready":1,"total":2}));
        startup.presented(52000., &[64, 512, 512]);
        assert!(startup.waiting());
        assert_eq!(startup.report()["elapsedMs"], 0.);
        startup.presented(52110., &[64, 512, 512]);
        assert!(startup.waiting());
        startup.presented(52430., &[64, 2048, 512]);
        assert!(!startup.waiting());
        assert_eq!(startup.report(), json!({"ready":2,"total":2,"elapsedMs":430.0,"timedOut":false}));
    }

    #[test]
    fn startup_drains_the_queue_for_priority_detail_before_background_work() {
        let layer = |slot, edge, early| MaterialRequest { slot, edge, file: edge, extra: edge > 512, flags: 0, early };
        let mut requests = vec![
            layer(0, 512, false), layer(1, 512, true), layer(2, 512, true),
            layer(0, 2048, false), layer(1, 2048, true),
        ];
        for slot in [1, 2] {
            let index = Startup::next(&requests, false).unwrap();
            assert_eq!(requests.remove(index).slot, slot);
        }
        assert_eq!(Startup::next(&requests, false), None);
        let index = Startup::next(&requests, true).unwrap();
        assert_eq!(requests.remove(index).edge, 2048);
        assert_eq!(Startup::next(&requests, true), None);
        assert!(requests.iter().all(|r| !r.early));
    }

    #[test]
    fn startup_accepts_what_a_small_texture_pool_leaves() {
        let mut startup = Startup::new(&json!({"waitForEarlyMaterials":true})).unwrap();
        startup.queue(&LAYERS, false, &[64; 3]);
        // No goals: everything has room, so only the full detail counts.
        startup.settle(&[], &[64, 512, 512]);
        startup.presented(100., &[64, 512, 512]);
        assert!(startup.waiting());
        // Slot 1 should still load 1024.
        startup.settle(&[0, 1024, 0], &[64, 512, 512]);
        assert!(startup.waiting());
        startup.settle(&[0, 0, 0], &[64, 1024, 512]);
        assert!(!startup.waiting());
        assert_eq!(startup.report()["failed"], Value::Null);
    }

    #[test]
    fn startup_reads_several_maps_within_a_memory_bound_and_base_maps_first() {
        let request = |slot, edge, early| MaterialRequest { slot, edge, file: edge, extra: edge > 512, flags: 0, early };
        let base = [request(9, 512, false), request(1, 512, true), request(1, 1024, true)];
        assert_eq!(Startup::start(&base, 0, &[]), Some(1));
        assert_eq!(Startup::start(&base, STARTUP_READS - 1, &[512; 3]), Some(1));
        assert_eq!(Startup::start(&base, STARTUP_READS, &[512; 4]), None);
        // Detail waits for the last base map, read or not yet uploaded.
        let detail = [request(9, 512, false), request(1, 1024, true), request(2, 2048, true)];
        assert_eq!(Startup::start(&detail, 0, &[512]), None);
        assert_eq!(Startup::start(&detail, 1, &[1024]), Some(1));
        // Multiple 2K pairs fit in the 256 MiB startup budget, while a second
        // 4K pair (~171 MiB each) waits, and one large map always starts when empty.
        assert_eq!(Startup::start(&detail[2..], 1, &[1024]), Some(0));
        assert_eq!(Startup::start(&detail[2..], 1, &[2048]), Some(0));
        assert_eq!(Startup::start(&[request(2, 4096, true)], 1, &[4096]), None);
        assert_eq!(Startup::start(&[request(2, 8192, true)], 0, &[]), Some(0));
        assert_eq!(Startup::start(&detail[..1], 0, &[]), None);
        assert_eq!(STARTUP_BYTES, 256 << 20);
        assert_eq!(VirtualPageStream::default().cache_limit, 256 * 1024 * 1024);
        assert_eq!(virtual_cache_limit(&Value::Null), 256 * 1024 * 1024);
        assert_eq!(virtual_cache_limit(&json!({"profile": "ultra"})), 512 * 1024 * 1024);
        assert_eq!(
            virtual_cache_limit(&json!({"rendering": {"virtualCacheMiB": 1024}})),
            1024 * 1024 * 1024
        );
        let feed = StreamedCellFeed::new(&Value::Null);
        assert_eq!((feed.limit, feed.bundle_cache_limit), (16, 32));
    }

    #[test]
    fn visible_detail_goes_ahead_of_offscreen_base_maps() {
        let model = |slot, edge| MaterialRequest { slot, edge, file: edge, extra: edge > 512, flags: 32, early: false };
        let requests = [model(1, 512), model(3, 1024), model(2, 2048), model(4, 1024)];
        let coverage = [0., 0., 0.4, 0.1];
        assert_eq!(Runtime::pick(&requests, &coverage, true, false, &[]), Some(2));
        // It waits for an idle queue, which offscreen maps must not refill.
        assert_eq!(Runtime::pick(&requests, &coverage, false, false, &[]), None);
        // One may go beside a detail map that is still being read.
        assert_eq!(Runtime::pick(&requests, &coverage, false, true, &[]), Some(0));
        // A visible base map need not wait, nor does its own detail go first.
        let base = [model(1, 512), model(2, 2048), model(2, 512)];
        assert_eq!(Runtime::pick(&base, &coverage, false, false, &[]), Some(2));
        // With nothing visible left, offscreen base maps go before detail.
        assert_eq!(Runtime::pick(&requests, &[], false, false, &[]), Some(0));
        assert_eq!(Runtime::pick(&requests, &[], true, false, &[]), Some(0));
        // Detail waits for its own base map only.
        assert_eq!(Runtime::pick(&requests, &coverage, true, false, &[requests[0].slot]), Some(2));
        assert_ne!(Runtime::pick(&requests, &coverage, true, false, &[requests[2].slot]), Some(2));
    }

    #[test]
    fn startup_only_releases_an_unavailable_slot_on_a_terminal_failure() {
        let mut startup = Startup::new(&json!({"waitForEarlyMaterials":true})).unwrap();
        startup.queue(&LAYERS, false, &[64; 3]);
        startup.unavailable(1, 512);
        startup.presented(100., &[64, 64, 512]);
        assert!(startup.waiting());
        assert_eq!(startup.report()["failed"], Value::Null);
        startup.unavailable(1, 2048);
        startup.presented(160., &[64, 64, 512]);
        assert!(!startup.waiting());
        assert_eq!(startup.report(), json!({"ready":1,"total":2,"failed":1,"elapsedMs":60.0,"timedOut":false}));
    }

    #[test]
    fn startup_deadline_is_bounded_and_survives_a_device_reconnect() {
        for (option, deadline) in [(Value::Null, 12000.), (json!(-2), 100.), (json!(98765), 60000.), (json!(333), 333.)] {
            let mut startup = Startup::new(&json!({"waitForEarlyMaterials":true,"timeoutMs":option})).unwrap();
            startup.queue(&LAYERS, true, &[64; 3]);
            startup.presented(50000., &[64, 256, 64]);
            assert_eq!(startup.progress(), json!({"ready":1,"total":2}));
            startup.queue(&LAYERS, true, &[64; 3]);
            startup.presented(50000. + deadline - 1., &[64; 3]);
            assert!(startup.waiting());
            startup.presented(50000. + deadline, &[64; 3]);
            assert!(!startup.waiting());
            assert_eq!(startup.report(), json!({"ready":0,"total":2,"elapsedMs":deadline,"timedOut":true}));
        }
    }

    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn write_bundle(
        name: &str,
        build: &str,
        renderer: Option<&str>,
        entries: &[(&str, &[u8])],
    ) -> (PathBuf, Bundle) {
        let dir = std::env::temp_dir().join(format!(
            "pe-desktop-live-{name}-{}-{}",
            std::process::id(),
            build
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut files = Map::new();
        for &(rel, data) in entries {
            let full = dir.join(rel);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&full, data).unwrap();
            files.insert(rel.into(), json!({"bytes": data.len(), "sha256": sha(data)}));
        }
        let mut manifest = json!({
            "schema": 1,
            "kind": "local-native",
            "build": build,
            "files": files,
        });
        if let Some(r) = renderer {
            manifest["renderer"] = json!(r);
        }
        std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
        let bundle = Bundle::open(&dir).unwrap();
        (dir, bundle)
    }

    #[test]
    fn virtual_page_name_parser_validates_root_and_level_prefixes() {
        assert_eq!(
            parse_virtual_page_name("materials/3-v0-2-1.mat"),
            Some((String::new(), 3, 0, 2, 1))
        );
        assert_eq!(
            parse_virtual_page_name("levels/0123456789abcdef0123/materials/12-v2-7-4.mat"),
            Some(("levels/0123456789abcdef0123/".into(), 12, 2, 7, 4))
        );
        for bad in [
            "materials/coarse.mat",
            "materials/3-512.mat",
            "materials/3-v0-2.mat",
            "materials/3-v0-2-1-9.mat",
            "materials/bad-v0-1-1.mat",
            "levels/short/materials/3-v0-0-0.mat",
            "levels/0123456789ABCDEF0123/materials/3-v0-0-0.mat",
            "../materials/3-v0-0-0.mat",
        ] {
            assert_eq!(parse_virtual_page_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn virtual_page_stream_lru_generation_fence_and_retry_storm_guard() {
        let (dir_a, bundle_a) = write_bundle(
            "vt-a",
            "b1",
            Some("spatial"),
            &[
                ("materials/3-v0-0-0.mat", &[1u8; 100]),
                ("materials/3-v0-1-0.mat", &[2u8; 100]),
                ("materials/3-v0-2-0.mat", &[3u8; 100]),
            ],
        );
        let (dir_b, bundle_b) = write_bundle(
            "vt-b",
            "b2",
            Some("spatial"),
            &[("materials/3-v0-0-0.mat", &[9u8; 100])],
        );

        let mut vt = VirtualPageStream::new(250);
        // Resolve valid page and reject unpinned page once (no retry storm).
        let (f0, k0) = vt.resolve_request(&bundle_a, "", 3, 0, 0, 0).unwrap();
        assert_eq!(f0, "materials/3-v0-0-0.mat");
        assert!(vt.resolve_request(&bundle_a, "", 3, 0, 9, 9).is_none());
        assert!(vt.is_failed("materials/3-v0-9-9.mat"));
        assert_eq!(vt.stats.failed, 1);

        // Fetch three 100-byte pages under a 250-byte LRU limit: oldest evicts.
        for (x, raw) in [(0, [1u8; 100]), (1, [2u8; 100]), (2, [3u8; 100])] {
            let (file, key) = vt.resolve_request(&bundle_a, "", 3, 0, x, 0).unwrap();
            let g = vt.begin_job(file.clone());
            assert!(
                vt.finish_job(g, 3, file, key, Some(raw.to_vec()), Ok(vec![x as u8]))
                    .is_none()
            );
            let (slot, _, pkt) = vt.take_ready().unwrap();
            assert_eq!((slot, pkt), (3, vec![x as u8]));
            vt.mark_applied();
        }
        assert_eq!(vt.cached_bytes(), 200);
        assert_eq!(vt.cached_pages(), 2);
        assert!(vt.cache_get(&k0).is_none(), "oldest page should have been evicted");
        assert_eq!(vt.cache_get("materials/3-v0-1-0.mat").unwrap(), vec![2u8; 100]);
        assert_eq!(vt.stats.hits, 1);

        // GPU apply failure marks page failed so it is not re-requested endlessly.
        let (f1, k1) = vt.resolve_request(&bundle_a, "", 3, 0, 1, 0).unwrap();
        let g1 = vt.begin_job(f1.clone());
        assert!(vt.finish_job(g1, 3, f1.clone(), k1, None, Ok(vec![42])).is_none());
        let (_, name, _) = vt.take_ready().unwrap();
        vt.mark_apply_failed(name);
        assert!(vt.resolve_request(&bundle_a, "", 3, 0, 1, 0).is_none());

        // Start a job under build A, then swap to build B (reset bumps generation).
        let (f_old, k_old) = vt.resolve_request(&bundle_a, "", 3, 0, 2, 0).unwrap();
        let stale_gen = vt.begin_job(f_old.clone());
        let next_gen = vt.reset();
        assert!(next_gen > stale_gen);
        assert_eq!(vt.cached_bytes(), 0);
        assert!(!vt.is_failed("materials/3-v0-1-0.mat"));

        // Stale completion from pre-swap generation is dropped and never pollutes build B!
        assert!(
            vt.finish_job(
                stale_gen,
                3,
                f_old,
                k_old,
                Some(vec![3u8; 100]),
                Ok(vec![99]),
            )
            .is_none()
        );
        assert!(vt.take_ready().is_none());
        assert_eq!(vt.cached_bytes(), 0);
        assert_eq!(vt.stats.dropped_stale, 1);
        assert_eq!(vt.stats.cache_resets, 1);

        // Build B's page on the same slot 3 resolves against bundle_b's new pin!
        let (_, k_new) = vt.resolve_request(&bundle_b, "", 3, 0, 0, 0).unwrap();
        assert_eq!(bundle_b.read(&k_new).unwrap(), vec![9u8; 100]);
        assert!(vt.resolve_request(&bundle_b, "", 3, 0, 2, 0).is_none());

        // Rollback back to build A resets again and restores build A's pins cleanly.
        vt.reset();
        let (_, k_back) = vt.resolve_request(&bundle_a, "", 3, 0, 0, 0).unwrap();
        assert_eq!(bundle_a.read(&k_back).unwrap(), vec![1u8; 100]);
        assert_eq!(vt.stats.cache_resets, 2);

        let _ = std::fs::remove_dir_all(dir_a);
        let _ = std::fs::remove_dir_all(dir_b);
    }

    #[test]
    fn desktop_swap_plan_classifies_swaps_virtual_pages_and_incompatibilities() {
        let world_v1 = json!({
            "game": {"id": "demo", "scene": "arena", "play": {"state": {"x": 0}}},
            "scene": {"entities": []}
        })
        .to_string();
        let world_v2 = json!({
            "game": {"id": "demo", "scene": "arena", "play": {"state": {"x": 1}}},
            "scene": {"entities": [{"id": "box"}]}
        })
        .to_string();
        let world_other_game = json!({
            "game": {"id": "other", "scene": "arena", "play": {"state": {"x": 0}}},
            "scene": {"entities": []}
        })
        .to_string();

        let (d1, b1) = write_bundle(
            "plan-1",
            "b1",
            None, // omitted renderer defaults to spatial
            &[
                ("world.json", world_v1.as_bytes()),
                ("orders.psbc", b"code-v1"),
                ("scenery.json", b"{\"materials\":[]}"),
                ("scenery/foundation.mesh", b"mesh-v1"),
                ("interface.pui", b"ui-v1"),
            ],
        );

        // 1. Virtual-texture 512 -> 4096 addition with identical foundation plans MaterialSwap.
        let (d2, b2) = write_bundle(
            "plan-2",
            "b2",
            Some("spatial"),
            &[
                ("world.json", world_v1.as_bytes()),
                ("orders.psbc", b"code-v1"),
                ("scenery.json", b"{\"materials\":[{\"slot\":3,\"virtualEdge\":4096}]}"),
                ("scenery/foundation.mesh", b"mesh-v1"),
                ("materials/3-v0-0-0.mat", b"page-4k"),
                ("interface.pui", b"ui-v1"),
            ],
        );
        let mat_plan = DesktopSwapPlan::between(&b1, &b2, &LiveSwapOptions::default());
        assert!(mat_plan.compatible, "{:?}", mat_plan.issues);
        assert!(!mat_plan.restart_required);
        assert!(mat_plan.virtual_pages_changed);
        assert_eq!(mat_plan.virtual_page_count, 1);
        assert_eq!(mat_plan.steps, vec![DesktopSwapStep::MaterialSwap]);

        // 2. Rollback 4096 -> 512 is also a clean live MaterialSwap (never restartRequired).
        let rb_plan = DesktopSwapPlan::between(&b2, &b1, &LiveSwapOptions::default());
        assert!(rb_plan.compatible, "{:?}", rb_plan.issues);
        assert!(!rb_plan.restart_required);
        assert!(rb_plan.virtual_pages_changed);
        assert_eq!(rb_plan.virtual_page_count, 0);
        assert_eq!(rb_plan.steps, vec![DesktopSwapStep::MaterialSwap]);

        // A model with a page of its own can change without the foundation.
        let paged = |name: &str, build: &str, mesh: &[u8]| {
            write_bundle(
                name,
                build,
                Some("spatial"),
                &[
                    ("world.json", world_v1.as_bytes()),
                    ("orders.psbc", b"code-v1"),
                    ("scenery.json", mesh),
                    ("scenery/foundation.mesh", b"mesh-v1"),
                    ("scenery/oak.mesh", mesh),
                    ("interface.pui", b"ui-v1"),
                ],
            )
        };
        let ((oak1, p1), (oak2, p2)) = (paged("plan-oak-1", "b8", b"oak-v1"), paged("plan-oak-2", "b9", b"oak-v2"));
        let oak = DesktopSwapPlan::between(&p1, &p2, &LiveSwapOptions::default());
        assert_eq!(oak.steps, vec![DesktopSwapStep::ModelSwap { keep_collider: false }]);
        drop((oak1, oak2));

        // Two models that change places have the same files as before. Only the list of pages tells.
        let placed = |name: &str, build: &str, list: &[u8]| {
            write_bundle(
                name,
                build,
                Some("spatial"),
                &[
                    ("world.json", world_v1.as_bytes()),
                    ("orders.psbc", b"code-v1"),
                    ("scenery.json", list),
                    ("scenery/foundation.mesh", b"mesh-v1"),
                    ("scenery/aa.mesh", b"mesh-a"),
                    ("scenery/bb.mesh", b"mesh-b"),
                    ("interface.pui", b"ui-v1"),
                ],
            )
        };
        let (before, b_before) = placed("plan-order-1", "b10", br#"{"pages":[{"id":32,"digest":"aa"},{"id":33,"digest":"bb"}]}"#);
        let (after, b_after) = placed("plan-order-2", "b11", br#"{"pages":[{"id":32,"digest":"bb"},{"id":33,"digest":"aa"}]}"#);
        let (look, b_look) = placed("plan-order-3", "b12", br#"{"pages":[{"id":32,"digest":"aa"},{"id":33,"digest":"bb"}],"materials":[1]}"#);
        let order = DesktopSwapPlan::between(&b_before, &b_after, &LiveSwapOptions::default());
        assert_eq!(order.steps, vec![DesktopSwapStep::ModelSwap { keep_collider: false }]);
        let order = DesktopSwapPlan::between(&b_before, &b_look, &LiveSwapOptions::default());
        assert_eq!(order.steps, vec![DesktopSwapStep::MaterialSwap]);
        for dir in [before, after, look] {
            let _ = std::fs::remove_dir_all(dir);
        }

        // 3. Combined scene + program + UI + param change plans all four without restart.
        let (d3, b3) = write_bundle(
            "plan-3",
            "b3",
            Some("spatial"),
            &[
                ("world.json", world_v2.as_bytes()),
                ("orders.psbc", b"code-v2"),
                ("scenery.json", b"{\"materials\":[]}"),
                ("scenery/foundation.mesh", b"mesh-v2"),
                ("interface.pui", b"ui-v2"),
            ],
        );
        let opts = LiveSwapOptions {
            pose_mode: "bakeSettled".into(),
            params: Some(json!({"speed": 2.0}).as_object().unwrap().clone()),
            preview_params: true,
            ..LiveSwapOptions::default()
        };
        let multi = DesktopSwapPlan::between(&b1, &b3, &opts);
        assert!(multi.compatible, "{:?}", multi.issues);
        assert!(!multi.restart_required);
        assert_eq!(
            multi.steps.iter().map(DesktopSwapStep::kind).collect::<Vec<_>>(),
            vec!["sceneSwap", "programSwap", "uiSwap", "paramSwap"]
        );

        // Returning to a build without a parameter drops its preview first, while
        // the running build still declares it.
        let world_params = world_v2.replace("\"state\"", "\"params\":{\"glow\":{}},\"state\"");
        let (d_glow, b_glow) = write_bundle(
            "plan-glow",
            "b7",
            Some("spatial"),
            &[
                ("world.json", world_params.as_bytes()),
                ("orders.psbc", b"code-v2"),
                ("scenery.json", b"{\"materials\":[]}"),
                ("scenery/foundation.mesh", b"mesh-v2"),
                ("interface.pui", b"ui-v2"),
            ],
        );
        let mut drop_glow = LiveSwapOptions {
            preview_params: true,
            clear_preview: vec!["glow".into()],
            ..LiveSwapOptions::default()
        };
        let kinds = |plan: &DesktopSwapPlan| {
            plan.steps.iter().map(DesktopSwapStep::kind).collect::<Vec<_>>()
        };
        let away = DesktopSwapPlan::between(&b_glow, &b3, &drop_glow);
        assert!(away.compatible, "{:?}", away.issues);
        assert_eq!(kinds(&away), vec!["paramSwap", "sceneSwap"]);
        let kept = DesktopSwapPlan::between(&b3, &b_glow, &drop_glow);
        assert_eq!(kinds(&kept), vec!["sceneSwap", "paramSwap"]);
        drop_glow.preview_params = false;
        assert!(!DesktopSwapPlan::between(&b3, &b_glow, &drop_glow).compatible);
        // So is a value that was set without a preview.
        let set_glow = LiveSwapOptions {
            params: Some(json!({"glow": 1.0}).as_object().unwrap().clone()),
            ..LiveSwapOptions::default()
        };
        assert_eq!(kinds(&DesktopSwapPlan::between(&b_glow, &b3, &set_glow)), vec!["paramSwap", "sceneSwap"]);
        assert_eq!(kinds(&DesktopSwapPlan::between(&b3, &b_glow, &set_glow)), vec!["sceneSwap", "paramSwap"]);

        // 4. Malformed virtual-page name fails preflight cleanly before mutating runtime.
        let (d_bad_vt, b_bad_vt) = write_bundle(
            "plan-bad-vt",
            "b4",
            Some("spatial"),
            &[
                ("world.json", world_v1.as_bytes()),
                ("orders.psbc", b"code-v1"),
                ("scenery.json", b"{}"),
                ("scenery/foundation.mesh", b"mesh-v1"),
                ("materials/bad-v0-0.mat", b"corrupt"),
                ("interface.pui", b"ui-v1"),
            ],
        );
        let bad_vt = DesktopSwapPlan::between(&b1, &b_bad_vt, &LiveSwapOptions::default());
        assert!(!bad_vt.compatible);
        assert!(!bad_vt.restart_required);

        // 5. Renderer switch or game ID change requires restart.
        let (d_planar, b_planar) = write_bundle(
            "plan-planar",
            "b5",
            Some("planar"),
            &[
                ("world.json", world_v1.as_bytes()),
                ("orders.psbc", b"code-v1"),
                ("interface.pui", b"ui-v1"),
            ],
        );
        let planar = DesktopSwapPlan::between(&b1, &b_planar, &LiveSwapOptions::default());
        assert!(!planar.compatible && planar.restart_required);

        let (d_other, b_other) = write_bundle(
            "plan-other",
            "b6",
            Some("spatial"),
            &[
                ("world.json", world_other_game.as_bytes()),
                ("orders.psbc", b"code-v1"),
                ("scenery.json", b"{}"),
                ("scenery/foundation.mesh", b"mesh-v1"),
                ("interface.pui", b"ui-v1"),
            ],
        );
        let other = DesktopSwapPlan::between(&b1, &b_other, &LiveSwapOptions::default());
        assert!(!other.compatible && other.restart_required);

        for d in [d1, d2, d3, d_glow, d_bad_vt, d_planar, d_other] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn param_batch_and_multi_step_desktop_swap_roll_back_atomically() {
        struct MockParamHost {
            tick: u32,
            base: std::collections::BTreeMap<String, f64>,
            preview: std::collections::BTreeMap<String, f64>,
            limits: std::collections::BTreeMap<String, (f64, f64)>,
        }
        impl ParamHost for MockParamHost {
            fn describe_params(&self) -> Value {
                let mut params = Map::new();
                for (k, &v) in &self.base {
                    let (val, src) = match self.preview.get(k) {
                        Some(&pv) => (pv, "preview"),
                        None => (v, "default"),
                    };
                    params.insert(k.clone(), json!({"value": val, "source": src}));
                }
                json!({"params": params})
            }
            fn set_param(&mut self, name: &str, value_json: &str) -> Res<()> {
                let v = parse(value_json).as_f64().ok_or("expected number")?;
                let &(lo, hi) = self.limits.get(name).ok_or("unknown param")?;
                if !(lo..=hi).contains(&v) {
                    return Err(format!("{name} out of range"));
                }
                self.base.insert(name.into(), v);
                self.preview.remove(name);
                Ok(())
            }
            fn set_param_preview(&mut self, name: &str, value_json: &str) -> Res<()> {
                let v = parse(value_json).as_f64().ok_or("expected number")?;
                let &(lo, hi) = self.limits.get(name).ok_or("unknown param")?;
                if !(lo..=hi).contains(&v) {
                    return Err(format!("{name} out of range"));
                }
                self.preview.insert(name.into(), v);
                Ok(())
            }
            fn clear_param_preview(&mut self, name: &str) {
                self.preview.remove(name);
            }
            fn tick(&self) -> u32 {
                self.tick
            }
        }

        let mut host = MockParamHost {
            tick: 12,
            base: [("boost".into(), 2.0), ("speed".into(), 1.0)].into_iter().collect(),
            preview: [("boost".into(), 3.0)].into_iter().collect(),
            limits: [("boost".into(), (0.0, 5.0)), ("speed".into(), (0.0, 10.0))]
                .into_iter()
                .collect(),
        };

        // Atomic failure rollback: clears "boost" preview, writes "speed" = 4.0,
        // then fails on unknown "missing" -> restores "boost" preview (3.0) and clears "speed" preview!
        let mut bad_batch = Map::new();
        bad_batch.insert("speed".into(), json!(4.0));
        bad_batch.insert("missing".into(), json!(1.0));
        assert!(apply_params_with_host(&mut host, &bad_batch, true, &["boost".into()]).is_err());
        assert_eq!(host.preview.get("boost"), Some(&3.0));
        assert!(!host.preview.contains_key("speed"));

        // Valid preview param apply + clean rollback using returned clearPreview.
        let mut ok_batch = Map::new();
        ok_batch.insert("speed".into(), json!(4.5));
        let applied = apply_params_with_host(&mut host, &ok_batch, true, &[]).unwrap();
        assert_eq!(host.preview.get("speed"), Some(&4.5));
        assert_eq!(applied["clearPreview"], json!(["speed"]));
        let prior = applied["rollback"].as_object().cloned().unwrap_or_default();
        let clear: Vec<String> = applied["clearPreview"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect();
        let undone = apply_params_with_host(&mut host, &prior, true, &clear).unwrap();
        assert!(!host.preview.contains_key("speed"));

        // The undo reports the value it dropped, so undoing it sets that again.
        assert_eq!(undone["rollback"], json!({"speed": 4.5}));
        let step = |clear_preview| DesktopSwapStep::ParamSwap {
            values: Map::new(),
            preview: true,
            clear_preview,
        };
        let (values, clear) = param_undo(&[(step(vec!["speed".into()]), undone), (step(vec![]), applied)]);
        assert_eq!((values, clear), (None, vec!["speed".to_string()]));
        let dropped = apply_params_with_host(&mut host, &Map::new(), true, &["boost".into()]).unwrap();
        assert!(host.preview.is_empty());
        let (values, clear) = param_undo(&[(step(vec!["boost".into()]), dropped)]);
        assert!(clear.is_empty());
        apply_params_with_host(&mut host, &values.unwrap(), true, &clear).unwrap();
        assert_eq!(host.preview.get("boost"), Some(&3.0));

        // Multi-step desktop swap rolls back MaterialSwap -> ProgramSwap -> UiSwap in reverse order.
        let steps = vec![
            DesktopSwapStep::MaterialSwap,
            DesktopSwapStep::ProgramSwap,
            DesktopSwapStep::UiSwap,
        ];
        let mut state = ("b1", VirtualPageStream::new(1024), Vec::<&'static str>::new());
        state.1.cache_store("materials/3-v0-0-0.mat".into(), vec![1; 64]);
        let err = execute_desktop_steps(
            &mut state,
            &steps,
            |s, step| match step {
                DesktopSwapStep::MaterialSwap => {
                    s.0 = "b2";
                    s.1.reset();
                    Ok(json!({"materialBuild": "b2"}))
                }
                DesktopSwapStep::ProgramSwap => Ok(json!({"programBuild": "b2"})),
                DesktopSwapStep::UiSwap => Err("corrupt interface.pui".into()),
                _ => unreachable!(),
            },
            |s, step, _| {
                s.2.push(step.kind());
                if matches!(step, DesktopSwapStep::MaterialSwap) {
                    s.0 = "b1";
                    s.1.reset();
                }
                Ok(json!({"restored": step.kind()}))
            },
        )
        .unwrap_err();
        assert!(err.contains("rolled back cleanly"), "{err}");
        assert_eq!(state.2, vec!["programSwap", "materialSwap"]);
        assert_eq!(state.0, "b1");
        assert_eq!(state.1.stats.cache_resets, 2);
        assert_eq!(state.1.cached_bytes(), 0);
    }

    #[test]
    fn desktop_streamed_cell_feed_handles_paged_manifests_bundles_and_tampering() {
        /// Ask until it is so. The files are read on other threads, which a busy
        /// computer can hold back for long. The assertions say what is missing.
        fn until(mut done: impl FnMut() -> bool) {
            let begun = std::time::Instant::now();
            while !done() && begun.elapsed().as_secs() < 60 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        struct MockSink {
            mode: &'static str,
            want_cells: Vec<String>,
            want_pages: Vec<String>,
            installed_cells: BTreeSet<String>,
            installed_pages: BTreeSet<String>,
            manifests_seen: usize,
        }
        impl CellSink for MockSink {
            fn cell_wants(&mut self) -> Value {
                let cells: Vec<String> = self
                    .want_cells
                    .iter()
                    .filter(|c| !self.installed_cells.contains(*c))
                    .cloned()
                    .collect();
                let pages: Vec<String> = self
                    .want_pages
                    .iter()
                    .filter(|p| !self.installed_pages.contains(*p))
                    .cloned()
                    .collect();
                json!({
                    "mode": self.mode,
                    "cells": cells,
                    "pages": pages,
                    "stats": {"packs": self.installed_cells.len(), "pages": self.installed_pages.len()},
                    "instances": [0, 0, 0]
                })
            }
            fn cell_data(&mut self, text: &str) -> Res<()> {
                let v = parse(text);
                if v.get("pageFile").is_some() {
                    self.manifests_seen += 1;
                } else if v.get("page").is_some() && v.get("heights").is_some() {
                    self.installed_pages.insert("stream/pages/p0_0_0.json".into());
                } else if let Some(cells) = v.get("cells").and_then(Value::as_object) {
                    for ck in cells.keys() {
                        self.installed_cells.insert(format!("stream/cells/{ck}.json"));
                    }
                } else if let Some(name) = v.get("name").and_then(Value::as_str) {
                    self.installed_cells.insert(format!("stream/cells/{name}.json"));
                }
                Ok(())
            }
        }

        let c0 = json!({"cell":[0,0,0],"name":"c0_0_0","size":32,"segments":2,"heights":[0,0,0,0,0,0,0,0,0],"proxies":[],"actors":[],"entities":1});
        let c1 = json!({"cell":[1,0,0],"name":"c1_0_0","size":32,"segments":2,"heights":[0,0,0,0,0,0,0,0,0],"proxies":[],"actors":[],"entities":1});
        let c0_bytes = serde_json::to_vec(&c0).unwrap();
        let c1_bytes = serde_json::to_vec(&c1).unwrap();
        let page = json!({"page":[0,0],"y":0,"size":32,"segments":4,"stride":4,"side":2,"origin":[0,0],"heights":[0,0,0,0],"colors":[0,0,0,0],"cells":[]});
        let page_bytes = serde_json::to_vec(&page).unwrap();
        let bundle_json = json!({"version":1,"page":[0,0],"y":0,"name":"p0_0_0","cells":{"c0_0_0":c0,"c1_0_0":c1}});
        let bundle_bytes = serde_json::to_vec(&bundle_json).unwrap();
        let manifest_json = json!({
            "version": 1,
            "mode": "paged",
            "page": [0, 0],
            "y": 0,
            "name": "p0_0_0",
            "pageFile": {"path": "stream/pages/p0_0_0.json", "bytes": page_bytes.len(), "sha256": sha(&page_bytes)},
            "bundle": {"path": "stream/bundles/p0_0_0.json", "bytes": bundle_bytes.len(), "sha256": sha(&bundle_bytes)},
            "cellCount": 2,
            "cells": {
                "c0_0_0": {"cell": [0, 0, 0], "name": "c0_0_0", "bytes": c0_bytes.len(), "sha256": sha(&c0_bytes)},
                "c1_0_0": {"cell": [1, 0, 0], "name": "c1_0_0", "bytes": c1_bytes.len(), "sha256": sha(&c1_bytes)}
            }
        });
        let manifest_bytes = serde_json::to_vec(&manifest_json).unwrap();

        // 1. Valid paged manifest + bundle loads both cells and the far page cleanly.
        let (dir_ok, bundle_ok) = write_bundle(
            "stream-paged-ok",
            "sp1",
            Some("spatial"),
            &[
                ("stream/manifests/p0_0_0.json", &manifest_bytes),
                ("stream/bundles/p0_0_0.json", &bundle_bytes),
                ("stream/pages/p0_0_0.json", &page_bytes),
            ],
        );
        let mut feed = StreamedCellFeed::new(&json!({"stream": {"manifest": {"mode": "paged"}}}));
        feed.every = 1;
        let mut sink = MockSink {
            mode: "paged",
            want_cells: vec!["stream/cells/c0_0_0.json".into(), "stream/cells/c1_0_0.json".into()],
            want_pages: vec!["stream/pages/p0_0_0.json".into()],
            installed_cells: BTreeSet::new(),
            installed_pages: BTreeSet::new(),
            manifests_seen: 0,
        };
        until(|| {
            feed.tick_sink(&bundle_ok, &mut sink);
            sink.installed_cells.len() == 2 && sink.installed_pages.len() == 1
        });
        assert_eq!(sink.installed_cells.len(), 2);
        assert_eq!(sink.installed_pages.len(), 1);
        assert_eq!(sink.manifests_seen, 1);
        // A capture loads the same without drawing a frame.
        let mut whole = StreamedCellFeed::new(&json!({"stream": {"manifest": {"mode": "paged"}}}));
        let (cells, pages) = (std::mem::take(&mut sink.installed_cells), std::mem::take(&mut sink.installed_pages));
        let minute = Duration::from_secs(60);
        assert_eq!(whole.finish_sink(&bundle_ok, &mut sink, minute, || Ok(())), Ok(0));
        assert_eq!((&sink.installed_cells, &sink.installed_pages), (&cells, &pages));
        sink.installed_cells.clear();
        let none = Duration::ZERO;
        assert_eq!(StreamedCellFeed::new(&Value::Null).finish_sink(&bundle_ok, &mut sink, none, || Ok(())), Ok(2));
        let rep = feed.report();
        assert_eq!(rep["failed"], 0);
        assert_eq!(rep["manifestsLoaded"], 1);
        assert_eq!(rep["bundlesLoaded"], 1);
        assert_eq!(rep["installed"], 3);

        // 2. Tampered cell inside bundle fails per-cell manifest digest check while untampered sibling still installs!
        let mut c1_bad = c1.clone();
        c1_bad["entities"] = json!(999);
        let bad_bundle_json = json!({"version":1,"page":[0,0],"y":0,"name":"p0_0_0","cells":{"c0_0_0":c0,"c1_0_0":c1_bad}});
        let bad_bundle_bytes = serde_json::to_vec(&bad_bundle_json).unwrap();
        let mut bad_manifest = manifest_json.clone();
        bad_manifest["bundle"] = json!({"path":"stream/bundles/p0_0_0.json","bytes":bad_bundle_bytes.len(),"sha256":sha(&bad_bundle_bytes)});
        let bad_manifest_bytes = serde_json::to_vec(&bad_manifest).unwrap();

        let (dir_bad, bundle_bad) = write_bundle(
            "stream-paged-bad",
            "sp2",
            Some("spatial"),
            &[
                ("stream/manifests/p0_0_0.json", &bad_manifest_bytes),
                ("stream/bundles/p0_0_0.json", &bad_bundle_bytes),
            ],
        );
        let mut feed_bad = StreamedCellFeed::new(&json!({"stream": {"manifest": {"mode": "paged"}}}));
        feed_bad.every = 1;
        let mut sink_bad = MockSink {
            mode: "paged",
            want_cells: vec!["stream/cells/c0_0_0.json".into(), "stream/cells/c1_0_0.json".into()],
            want_pages: vec![],
            installed_cells: BTreeSet::new(),
            installed_pages: BTreeSet::new(),
            manifests_seen: 0,
        };
        until(|| {
            feed_bad.tick_sink(&bundle_bad, &mut sink_bad);
            sink_bad.installed_cells.contains("stream/cells/c0_0_0.json")
                && feed_bad.failed.get("stream/cells/c1_0_0.json") >= Some(&3)
        });
        // It has given up on the cell, so nothing more may come.
        for _ in 0..8 {
            feed_bad.tick_sink(&bundle_bad, &mut sink_bad);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(sink_bad.installed_cells.contains("stream/cells/c0_0_0.json"));
        assert!(!sink_bad.installed_cells.contains("stream/cells/c1_0_0.json"));
        assert_eq!(feed_bad.failed.get("stream/cells/c1_0_0.json"), Some(&3));
        assert!(feed_bad.report()["failed"].as_u64().unwrap() >= 1);
        // A capture ends its wait too, and counts what is missing.
        sink_bad.installed_cells.clear();
        let mut whole = StreamedCellFeed::new(&json!({"stream": {"manifest": {"mode": "paged"}}}));
        assert_eq!(whole.finish_sink(&bundle_bad, &mut sink_bad, minute, || Ok(())), Ok(1));
        assert!(sink_bad.installed_cells.contains("stream/cells/c0_0_0.json"));

        // 3. Inline mode preserves full backward compatibility.
        let (dir_inline, bundle_inline) = write_bundle(
            "stream-inline-ok",
            "sp3",
            Some("spatial"),
            &[
                ("stream/cells/c0_0_0.json", &c0_bytes),
                ("stream/pages/p0_0_0.json", &page_bytes),
            ],
        );
        let mut feed_in = StreamedCellFeed::new(&json!({"stream": {"manifest": {"mode": "inline"}}}));
        feed_in.every = 1;
        let mut sink_in = MockSink {
            mode: "inline",
            want_cells: vec!["stream/cells/c0_0_0.json".into()],
            want_pages: vec!["stream/pages/p0_0_0.json".into()],
            installed_cells: BTreeSet::new(),
            installed_pages: BTreeSet::new(),
            manifests_seen: 0,
        };
        until(|| {
            feed_in.tick_sink(&bundle_inline, &mut sink_in);
            sink_in.installed_cells.len() == 1 && sink_in.installed_pages.len() == 1
        });
        assert_eq!(sink_in.installed_cells.len(), 1);
        assert_eq!(sink_in.installed_pages.len(), 1);
        assert_eq!(feed_in.report()["failed"], 0);
        assert_eq!(feed_in.report()["installed"], 2);

        for d in [dir_ok, dir_bad, dir_inline] {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
