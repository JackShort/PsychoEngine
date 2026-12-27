//! Presentation-only XPBD cloth & hair-strand groom simulation host contract.
//!
//! All XPBD cloth solvers, hair-strand groom solvers, coarse-to-fine Phong
//! `cloth_wrap` tessellation, and compute shaders (`sim_xpbd.wgsl`,
//! `cloth_wrap.wgsl`) live in the compiled `pe-cloth` plugin crate, which
//! registers its [`PresentationSimHost`] via [`register_presentation_sim_host`]
//! during `pe_cloth::register_render()`.
//!
//! When `pe-cloth` is omitted (e.g., `pe build --custom --no-plugins`), core
//! `render` compiles zero cloth/groom simulation code or shaders and keeps
//! `Visuals::deltas` untouched at zero overhead.

use glam::{Mat3, Mat4, Vec3};
use serde_json::{Value, json};
use std::any::Any;
use std::sync::{Arc, OnceLock, RwLock};
use wgpu::{self as w, Buffer, CommandEncoder, Device, Queue};

/// Maximum per-frame simulation timestep (seconds) to keep XPBD unconditionally stable.
pub const MAX_SIM_DT: f32 = 1.0 / 30.0;

/// Stable identifier of a placed piece participating in live presentation simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SimPieceKey {
    pub root_index: usize,
    pub part_index: usize,
    pub piece_index: usize,
    pub high_lod: bool,
}

/// Checked stream descriptor parameters written into `Visuals::deltas` (`@binding(26)`).
#[derive(Debug, Clone, Copy, Default)]
pub struct PieceStreamDesc {
    pub base_vertex: u32,
    pub now_word: u32,
    pub old_word: u32,
    pub travel: f32,
}

/// The box around a live cloth now, along the axes of `turn`. It stands in for
/// the cloth in bounce light.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SheetBox {
    pub turn: Mat3,
    pub lo: Vec3,
    pub hi: Vec3,
    /// Square metres of cloth, one side.
    pub area: f32,
}
impl SheetBox {
    /// Metres that the corner furthest from its place in `other` is away.
    pub fn moved(&self, other: &Self) -> f32 {
        let corner = |b: &Self, k: usize| b.turn * Vec3::from_array(std::array::from_fn(|a| if k >> a & 1 == 0 { b.lo[a] } else { b.hi[a] }));
        (0..8).map(|k| corner(self, k).distance(corner(other, k))).fold(0., f32::max)
    }
}

/// Placed model-part summary inspected by [`PresentationSim::discover`].
pub struct PartDiscovery<'a> {
    /// The entity that shows it.
    pub id: &'a str,
    pub root_index: usize,
    pub part_index: usize,
    pub model_slot: usize,
    pub viewmodel: bool,
    pub part_shading: Option<world::shading::Shading>,
    /// Where it stands in its root.
    pub local: Mat4,
}

/// Opaque snapshot of all live cloth and hair state at one tick of a cinema film.
pub trait HeldSimHandle: Send + Sync + 'static {
    fn bytes(&self) -> usize;
    fn as_any(&self) -> &dyn Any;
}

/// All live cloth and hair of a scene at one tick of a film. A hidden piece has none.
#[derive(Default)]
pub struct Held {
    inner: Option<Box<dyn HeldSimHandle>>,
}

impl Held {
    pub fn new<H: HeldSimHandle>(handle: H) -> Self {
        Self {
            inner: Some(Box::new(handle)),
        }
    }
    pub fn bytes(&self) -> usize {
        self.inner.as_ref().map_or(0, |h| h.bytes())
    }
    pub fn downcast_ref<T: 'static>(&self) -> Option<&T> {
        self.inner.as_deref()?.as_any().downcast_ref::<T>()
    }
}

/// How a film moves cloth and hair in one draw: from what they were at the tick before,
/// whatever was drawn last.
#[derive(Clone)]
pub struct FilmMotion {
    /// Without it they start from rest.
    pub from: Option<Arc<Held>>,
    /// Seconds since the level began. The gusts of a piece that starts from rest follow it.
    pub clock: f32,
    /// Advance every piece by a tick, in view or not, and draw none.
    pub advance: bool,
}

/// The compiled pipelines of a host. They belong to a device and to no level, so the renderer can
/// have them made behind a running game, and keeps them for the levels that follow.
pub trait SimPrograms: w::WasmNotSendSync + 'static {
    fn as_any(&self) -> &dyn Any;
}

/// The level around the cloths, at the moment that is drawn.
pub struct Surroundings<'a> {
    pub state: &'a world::State,
    /// How far the picture is from the tick before to this one.
    pub alpha: f32,
    /// Without it, only bodies are around.
    pub terrain: Option<&'a world::Terrain>,
    /// The entity of a drawn root and the one that moves it.
    pub owners: &'a dyn Fn(usize) -> [Option<&'a str>; 2],
    /// What takes the skin of a drawn part from bind to the world, by root, part, skin and joint.
    pub bones: &'a dyn Fn(usize, usize, usize, usize) -> Option<Mat4>,
}

/// Live presentation-only cloth & hair-strand groom simulation instance owned by `pe-cloth`.
pub trait PresentationSimHandle: w::WasmNotSendSync {
    fn is_empty(&self) -> bool;
    fn header_rows(&self) -> usize;
    /// Take places behind the rows for a level that is being made. All rows together may take
    /// `room` bytes. A piece that does not fit stays still and shows in `report`.
    fn reserve_banks(&mut self, rows_capacity: &mut usize, room: usize) -> Result<(), String>;
    fn repack_banks(
        &mut self,
        descriptor_rows: usize,
        rows_capacity: &mut usize,
    ) -> Result<(), String>;
    /// Use these pipelines. Without any, `attach_gpu` makes its own once something needs them.
    fn share_programs(&mut self, programs: &dyn SimPrograms);
    /// The pipelines in use, for another level.
    fn programs(&self) -> Option<Arc<dyn SimPrograms>>;
    fn attach_gpu(&mut self, device: &Device, deltas: &Buffer);
    fn rebind_deltas(&mut self, device: &Device, deltas: &Buffer);
    fn on_detail_installed(
        &mut self,
        model_slot: usize,
        catalog: &art::visual::Catalog,
        detail_stream: &mut art::visual::Stream,
        detail_base: u32,
        device: &Device,
        deltas: &Buffer,
    ) -> usize;
    fn is_fitting(&self, model: usize) -> bool;
    /// True while the strands of the model cannot be drawn yet.
    fn is_tying(&self, model: usize) -> bool;
    fn fit_fine(&mut self, device: &Device, deltas: &Buffer, offline: bool) -> usize;
    fn has_piece(&self, key: SimPieceKey) -> bool;
    fn piece_dominant_bone(&self, key: SimPieceKey) -> Option<(usize, usize)>;
    fn piece_travel(&self, key: SimPieceKey) -> f32;
    /// Where a cloth is now. Hair keeps to its shape at rest and has none.
    fn piece_box(&self, key: SimPieceKey, sim_root: Mat4) -> Option<SheetBox>;
    fn begin_frame(&mut self);
    fn set_film(&mut self, film: Option<FilmMotion>);
    /// Before the pieces of every draw: how far the origin of a streamed world has moved since the
    /// level opened. What the pieces keep in the world moves along.
    fn set_origin(&mut self, origin: Vec3);
    fn advancing(&self) -> bool;
    fn moves_root(&self, root_index: usize) -> bool;
    /// Mark all roots with simulated pieces. A sparse implementation
    /// can visit its entries once instead of searching for every prop.
    fn mark_roots(&self, moving: &mut [bool]) {
        for (index, mark) in moving.iter_mut().enumerate() {
            *mark = self.moves_root(index);
        }
    }
    /// Whether the simulation needs the pose of this root, for the root's own pieces or its limbs.
    fn needs_pose(&self, root_index: usize) -> bool;
    fn hold(&self) -> Held;
    fn epoch(&self) -> u32;
    fn active_draws(&self) -> usize;
    /// How many pixels a piece takes across, before `submit_piece`. Without it, or in a film, the
    /// piece counts as near.
    fn appear(&mut self, key: SimPieceKey, pixels: f32);
    fn submit_piece(
        &mut self,
        key: SimPieceKey,
        sim_root: Mat4,
        reset: bool,
        cut: bool,
        allow_strands: bool,
    ) -> Option<PieceStreamDesc>;
    fn prepare_and_upload(
        &mut self,
        queue: &Queue,
        deltas: &Buffer,
        weather_wind: f32,
        dt: f32,
        offline: bool,
        around: &Surroundings<'_>,
    );
    fn has_pending_gpu(&self) -> bool;
    fn encode(&self, encoder: &mut CommandEncoder);
    fn gpu_bytes(&self) -> usize;
    fn total_bytes(&self) -> usize;
    fn report(&self) -> Value;
    fn cloth_count(&self) -> usize;
    fn groom_count(&self) -> usize;
    fn entry_now_bank_range(&self, key: SimPieceKey) -> Option<(u32, u32)>;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// Compiled-in XPBD cloth & hair-strand groom simulation factory registered by `pe-cloth`.
pub trait PresentationSimHost: Send + Sync + 'static {
    fn has_eligible_models(
        &self,
        catalog: &art::visual::Catalog,
        project: &world::Project,
    ) -> bool;
    fn discover(
        &self,
        project: &world::Project,
        catalog: &art::visual::Catalog,
        manifest_pages: &[art::scene::Page],
        parts: &[PartDiscovery],
        stream: &art::visual::Stream,
    ) -> Box<dyn PresentationSimHandle>;
    /// Compile every pipeline that a level with cloth or hair needs.
    fn compile(&self, device: &Device) -> Arc<dyn SimPrograms>;
}

fn sim_host_store() -> &'static RwLock<Option<Arc<dyn PresentationSimHost>>> {
    static HOST: OnceLock<RwLock<Option<Arc<dyn PresentationSimHost>>>> = OnceLock::new();
    HOST.get_or_init(|| RwLock::new(None))
}

/// Register the compiled `pe-cloth` XPBD / groom presentation simulation host (idempotent).
pub fn register_presentation_sim_host<H: PresentationSimHost>(host: H) {
    let mut slot = sim_host_store().write().expect("presentation sim host lock");
    *slot = Some(Arc::new(host));
}

fn sim_host() -> Option<Arc<dyn PresentationSimHost>> {
    sim_host_store()
        .read()
        .expect("presentation sim host lock")
        .clone()
}

/// Returns whether a compiled presentation simulation host (`pe-cloth`) is registered.
pub fn host_registered() -> bool {
    sim_host().is_some()
}

/// Wrapper around the optional plugin-owned [`PresentationSimHandle`].
///
/// When `pe-cloth` is not registered, every method is a zero-cost no-op.
#[derive(Default)]
pub struct PresentationSim {
    inner: Option<Box<dyn PresentationSimHandle>>,
    /// Stands in for a simulation that steps.
    #[cfg(test)]
    pub(crate) steps: bool,
}

impl PresentationSim {
    pub fn has_eligible_models(catalog: &art::visual::Catalog, project: &world::Project) -> bool {
        sim_host().is_some_and(|h| h.has_eligible_models(catalog, project))
    }

    pub fn discover(
        project: &world::Project,
        catalog: &art::visual::Catalog,
        manifest_pages: &[art::scene::Page],
        parts: &[PartDiscovery],
        stream: &art::visual::Stream,
    ) -> Self {
        Self {
            inner: sim_host().map(|h| h.discover(project, catalog, manifest_pages, parts, stream)),
            #[cfg(test)]
            steps: false,
        }
    }

    pub fn downcast_mut<T: 'static>(&mut self) -> Option<&mut T> {
        self.inner.as_deref_mut()?.as_any_mut().downcast_mut::<T>()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.as_ref().is_none_or(|s| s.is_empty())
    }

    pub fn header_rows(&self) -> usize {
        self.inner.as_ref().map_or(0, |s| s.header_rows())
    }

    pub fn reserve_banks(&mut self, rows_capacity: &mut usize, room: usize) -> Result<(), String> {
        if let Some(s) = &mut self.inner {
            s.reserve_banks(rows_capacity, room)
        } else {
            Ok(())
        }
    }

    pub fn repack_banks(
        &mut self,
        descriptor_rows: usize,
        rows_capacity: &mut usize,
    ) -> Result<(), String> {
        if let Some(s) = &mut self.inner {
            s.repack_banks(descriptor_rows, rows_capacity)
        } else {
            Ok(())
        }
    }

    /// The pipelines for a level that is on its way.
    pub fn compile(d: &Device) -> Option<Arc<dyn SimPrograms>> {
        sim_host().map(|h| h.compile(d))
    }

    pub fn share_programs(&mut self, programs: &dyn SimPrograms) {
        if let Some(s) = &mut self.inner {
            s.share_programs(programs);
        }
    }

    pub fn programs(&self) -> Option<Arc<dyn SimPrograms>> {
        self.inner.as_ref()?.programs()
    }

    pub fn attach_gpu(&mut self, d: &Device, deltas: &Buffer) {
        if let Some(s) = &mut self.inner {
            s.attach_gpu(d, deltas);
        }
    }

    pub fn rebind_deltas(&mut self, d: &Device, deltas: &Buffer) {
        if let Some(s) = &mut self.inner {
            s.rebind_deltas(d, deltas);
        }
    }

    pub fn on_detail_installed(
        &mut self,
        model_slot: usize,
        catalog: &art::visual::Catalog,
        detail_stream: &mut art::visual::Stream,
        detail_base: u32,
        device: &Device,
        deltas: &Buffer,
    ) -> usize {
        self.inner.as_mut().map_or(0, |s| {
            s.on_detail_installed(model_slot, catalog, detail_stream, detail_base, device, deltas)
        })
    }

    pub fn is_fitting(&self, model: usize) -> bool {
        self.inner.as_ref().is_some_and(|s| s.is_fitting(model))
    }

    pub fn is_tying(&self, model: usize) -> bool {
        self.inner.as_ref().is_some_and(|s| s.is_tying(model))
    }

    pub fn fit_fine(&mut self, device: &Device, deltas: &Buffer, offline: bool) -> usize {
        self.inner
            .as_mut()
            .map_or(0, |s| s.fit_fine(device, deltas, offline))
    }

    pub fn has_piece(&self, key: SimPieceKey) -> bool {
        self.inner.as_ref().is_some_and(|s| s.has_piece(key))
    }

    pub fn piece_dominant_bone(&self, key: SimPieceKey) -> Option<(usize, usize)> {
        self.inner.as_ref()?.piece_dominant_bone(key)
    }

    pub fn piece_travel(&self, key: SimPieceKey) -> f32 {
        self.inner.as_ref().map_or(0.0, |s| s.piece_travel(key))
    }

    pub fn piece_box(&self, key: SimPieceKey, sim_root: Mat4) -> Option<SheetBox> {
        self.inner.as_ref()?.piece_box(key, sim_root)
    }

    pub fn begin_frame(&mut self) {
        if let Some(s) = &mut self.inner {
            s.begin_frame();
        }
    }

    pub fn set_film(&mut self, film: Option<FilmMotion>) {
        if let Some(s) = &mut self.inner {
            s.set_film(film);
        }
    }

    pub fn set_origin(&mut self, origin: Vec3) {
        if let Some(s) = &mut self.inner {
            s.set_origin(origin);
        }
    }

    pub fn advancing(&self) -> bool {
        #[cfg(test)]
        if self.steps {
            return true;
        }
        self.inner.as_ref().is_some_and(|s| s.advancing())
    }

    pub fn moving_roots(&self, count: usize) -> Vec<bool> {
        let mut moving = vec![false; count];
        if let Some(sim) = &self.inner {
            sim.mark_roots(&mut moving);
        }
        moving
    }

    pub fn moves_root(&self, root_index: usize) -> bool {
        self.inner.as_ref().is_some_and(|s| s.moves_root(root_index))
    }

    pub fn needs_pose(&self, root_index: usize) -> bool {
        self.inner.as_ref().is_some_and(|s| s.needs_pose(root_index))
    }

    pub fn hold(&self) -> Held {
        self.inner
            .as_ref()
            .map_or_else(Held::default, |s| s.hold())
    }

    pub fn epoch(&self) -> u32 {
        self.inner.as_ref().map_or(0, |s| s.epoch())
    }

    pub fn active_draws(&self) -> usize {
        self.inner.as_ref().map_or(0, |s| s.active_draws())
    }

    pub fn appear(&mut self, key: SimPieceKey, pixels: f32) {
        if let Some(s) = &mut self.inner {
            s.appear(key, pixels);
        }
    }

    pub fn submit_piece(
        &mut self,
        key: SimPieceKey,
        sim_root: Mat4,
        reset: bool,
        cut: bool,
        allow_strands: bool,
    ) -> Option<PieceStreamDesc> {
        self.inner
            .as_mut()?
            .submit_piece(key, sim_root, reset, cut, allow_strands)
    }

    pub fn prepare_and_upload(
        &mut self,
        q: &Queue,
        deltas: &Buffer,
        weather_wind: f32,
        dt: f32,
        offline: bool,
        around: &Surroundings<'_>,
    ) {
        if let Some(s) = &mut self.inner {
            s.prepare_and_upload(q, deltas, weather_wind, dt, offline, around);
        }
    }

    pub fn has_pending_gpu(&self) -> bool {
        self.inner.as_ref().is_some_and(|s| s.has_pending_gpu())
    }

    pub fn encode(&self, enc: &mut CommandEncoder) {
        if let Some(s) = &self.inner {
            s.encode(enc);
        }
    }

    pub fn gpu_bytes(&self) -> usize {
        self.inner.as_ref().map_or(0, |s| s.gpu_bytes())
    }

    pub fn total_bytes(&self) -> usize {
        self.inner.as_ref().map_or(0, |s| s.total_bytes())
    }

    pub fn empty_report() -> Value {
        json!({
            "activeCloth": 0,
            "activeGrooms": 0,
            "vertices": 0,
            "fineVertices": 0,
            "stiffFine": 0,
            "stiff": [],
            "limbs": 0,
            "limit": 0,
            "tears": 0,
            "bytes": 0,
            "gpuDispatches": 0,
        })
    }

    pub fn report(&self) -> Value {
        self.inner
            .as_ref()
            .map_or_else(Self::empty_report, |s| s.report())
    }

    pub fn cloth_count(&self) -> usize {
        self.inner.as_ref().map_or(0, |s| s.cloth_count())
    }

    pub fn groom_count(&self) -> usize {
        self.inner.as_ref().map_or(0, |s| s.groom_count())
    }

    pub fn entry_now_bank_range(&self, key: SimPieceKey) -> Option<(u32, u32)> {
        self.inner.as_ref()?.entry_now_bank_range(key)
    }
}
