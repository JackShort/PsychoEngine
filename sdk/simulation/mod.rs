//! Dependency-free guest SDK for simulation-v2. Keep `types.rs` beside
//! this file. Import it with `#[path = ".../mod.rs"] mod psy;` from a
//! `#![no_std]` cdylib. Only used imports survive release linking.
#![allow(dead_code)]
macro_rules! record {
    ($name:ident { $($field:ident : $ty:ty),* $(,)? }) => {
        #[derive(Copy,Clone,Debug,Default)]
        #[repr(C)]
        pub struct $name { $(pub $field:$ty),* }
    }
}
include!("types.rs");

/// One integer signature across the language boundary. Each raw pointer
/// must refer to an initialized, appropriately sized buffer for this call.
/// Arguments are i32 words on wasm32, uintptr_t on native hosts.
pub mod raw {
    macro_rules! imports {
        ($($id:ident : $symbol:literal),* $(,)?) => {
            #[cfg_attr(target_arch="wasm32", link(wasm_import_module="psy_v2"))]
            unsafe extern "C" {
                $(
                    #[cfg_attr(not(target_arch="wasm32"),link_name=$symbol)]
                    pub fn $id(a:usize,b:usize,c:usize,d:usize,e:usize) -> i32;
                )*
            }
        };
    }
    imports! {
        frame:"psy_v2_frame",
        seed:"psy_v2_seed",
        members:"psy_v2_members",
        get:"psy_v2_get",
        get_range:"psy_v2_get_range",
        get_batch:"psy_v2_get_batch",
        set:"psy_v2_set",
        set_prefix:"psy_v2_set_prefix",
        pose:"psy_v2_pose",
        bone:"psy_v2_bone",
        joint_read:"psy_v2_joint_read",
        joint_write:"psy_v2_joint_write",
        body:"psy_v2_body",
        mass:"psy_v2_mass",
        set_mass:"psy_v2_set_mass",
        mass_frame:"psy_v2_mass_frame",
        set_mass_frame:"psy_v2_set_mass_frame",
        bodies:"psy_v2_bodies",
        mesh:"psy_v2_mesh",
        contacts:"psy_v2_contacts",
        apply:"psy_v2_apply",
        surface:"psy_v2_surface",
        weather:"psy_v2_weather",
        cast:"psy_v2_cast",
        param:"psy_v2_param",
        result:"psy_v2_result",
        publish:"psy_v2_publish",
        channel:"psy_v2_channel",
        config:"psy_v2_config",
        previous_config:"psy_v2_previous_config",
        sound_cursor:"psy_v2_sound_cursor",
        navigation:"psy_v2_navigation",
        r#move:"psy_v2_move",
        movement:"psy_v2_movement",
    }
}

mod sealed {
    pub trait Navigation {}
    pub trait Packed {}
    impl Packed for u32 {}
    impl Packed for i32 {}
    impl Packed for f32 {}
    impl Packed for super::PointLight {}
    impl<T: Packed, const N: usize> Packed for [T; N] {}
}
/// A nav table and its record size are inseparable. Passing an empty slice
/// asks for the full length. Otherwise the return value is the rows copied.
pub trait NavRecord: sealed::Navigation + Copy {
    const TABLE: u32;
}
macro_rules! nav_record {
    ($ty:ty, $table:ident) => {
        impl sealed::Navigation for $ty {}
        impl NavRecord for $ty {
            const TABLE: u32 = $table;
        }
    };
}
nav_record!(NavProfile, NAV_PROFILES);
nav_record!(NavCell, NAV_CELLS);
nav_record!(NavEdge, NAV_EDGES);
nav_record!(NavLink, NAV_LINKS);

/// Use profile=0 and ignore=0 to enumerate NavProfile. Other tables
/// require the profile token. flags=0 reads live, NAV_BAKED skips blockers.
pub fn navigation<T: NavRecord>(
    profile: u32, ignore: u32, flags: u32, start: usize, dst: &mut [T],
) -> usize {
    let query = NavQuery { version: NAV_VERSION, table: T::TABLE, profile, ignore, flags };
    unsafe {
        raw::navigation(ptr(&query), dst.as_mut_ptr() as usize, dst.len(), start, 0) as usize
    }
}

impl Move {
    /// Same defaults as the engine's CharacterMove.
    pub fn new(entity: u32, displacement: [f32; 3]) -> Self {
        Self {
            version: CONTROLLER_VERSION, entity, displacement, step_height: 0.3,
            snap_distance: 0.08, max_slope_degrees: 50., max_slides: 5, flags: MOVE_CARRY,
        }
    }
}
/// prePhysics only. One request per bound actor, up to CONTROLLER_PAGE per call.
pub fn move_batch(requests: &[Move]) -> usize {
    unsafe { raw::r#move(requests.as_ptr() as usize, requests.len(), 0, 0, 0) as usize }
}

/// postPhysics only. One result per requested entity. Use each row's
/// first_hit and hit_count to slice hits. A short hit slice is allowed.
pub fn movement(entities: &[u32], dst: &mut [Movement], hits: &mut [Hit]) -> usize {
    assert!(entities.len() <= dst.len());
    unsafe {
        raw::movement(
            entities.as_ptr() as usize, dst.as_mut_ptr() as usize, entities.len(),
            hits.as_mut_ptr() as usize, hits.len(),
        ) as usize
    }
}

/// Scalars and fixed arrays containing no padding or invalid bit patterns.
pub trait Words: sealed::Packed + Copy {}
impl<T: sealed::Packed + Copy> Words for T {}

fn ptr<T>(x: &T) -> usize {
    x as *const _ as usize
}
fn out<T>(x: &mut T) -> usize {
    x as *mut _ as usize
}
fn words<T: Words>() -> usize {
    core::mem::size_of::<T>() / 4
}
pub fn frame() -> Frame {
    let mut val = Frame::default();
    unsafe {
        raw::frame(out(&mut val), 0, 0, 0, 0);
    }
    val
}
pub fn seed() -> u32 {
    unsafe { raw::seed(0, 0, 0, 0, 0) as u32 }
}

/// Iterate matching components in stable entity ID order. Use component 0
/// for the union of all bindings in this extension. Page by advancing start.
pub fn members(component: u32, start: usize, dst: &mut [u32]) -> usize {
    unsafe {
        raw::members(
            component as usize,
            dst.as_mut_ptr() as usize,
            dst.len(),
            start,
            0,
        ) as usize
    }
}
/// Field type and exact word count must match the component schema.
/// Supply u32 for booleans and entity keys. False means no such binding.
pub fn get<T: Words>(entity: u32, component: u32, field: u32, value: &mut T) -> bool {
    unsafe {
        raw::get(
            entity as usize,
            component as usize,
            field as usize,
            out(value),
            words::<T>(),
        ) != 0
    }
}
/// Read a window of a declared component array. `kind` is a RANGE_* tag,
/// `start` and dst.len() count elements. Match each element's word width
/// (e.g. [f32; 3] for RANGE_VEC3, u32 for RANGE_ENTITY or RANGE_BOOL).
/// A missing binding returns false. Invalid ranges abort the invocation.
/// An empty window at or before the end is a valid presence check.
pub fn get_range<T: Words>(
    entity: u32,
    component: u32,
    field: u32,
    kind: u32,
    start: usize,
    dst: &mut [T],
) -> bool {
    let range = range_selector::<T>(kind, start, dst.len()) as usize;
    // The host verifies the same element tag against the declared field.
    unsafe {
        raw::get_range(
            entity as usize,
            component as usize,
            field as usize,
            dst.as_mut_ptr() as usize,
            range,
        ) != 0
    }
}
// Range reads can have dynamic tags and offsets. Let the compiler share
// their validation between callers, even in size-optimized Wasm.
fn range_selector<T: Words>(kind: u32, start: usize, count: usize) -> u32 {
    checked_selection::<T>(kind, start, count)
}

// For prefix writes the offset is always zero and the tag is usually known.
// Keep those constants visible without forcing a larger body at read sites.
#[inline(always)]
fn checked_selection<T: Words>(kind: u32, start: usize, count: usize) -> u32 {
    let width = match kind {
        RANGE_F32 | RANGE_I32 | RANGE_U32 | RANGE_BOOL | RANGE_ENTITY => 1,
        RANGE_VEC2 => 2,
        RANGE_VEC3 => 3,
        RANGE_VEC4 | RANGE_QUAT => 4,
        _ => panic!("invalid get_range element tag"),
    };
    assert!(start <= 1024 && count <= 1024 - start && words::<T>() == width);
    assert!(count * width <= 1024);
    (kind << 24) | ((start as u32) << 12) | count as u32
}

/// A single get_batch destination. The mutable borrow keeps the output
/// alive and disjoint from every other safe destination during the call.
#[repr(C)]
pub struct Read<'a> {
    entity: u32,
    component: u32,
    field: u32,
    dst: *mut u32,
    words: u32,
    selection: u32,
    borrow: core::marker::PhantomData<&'a mut [u32]>,
}
#[cfg(target_arch = "wasm32")]
const _: () = assert!(core::mem::size_of::<Read<'static>>() == core::mem::size_of::<ReadRequest>());

impl<'a> Read<'a> {
    /// Request a full scalar, vector or fixed array as with get.
    pub fn field<T: Words>(entity: u32, component: u32, field: u32, dst: &'a mut T) -> Self {
        assert!((1..=1024).contains(&words::<T>()));
        Self {
            entity, component, field, dst: (dst as *mut T).cast(),
            words: words::<T>() as u32, selection: 0, borrow: core::marker::PhantomData,
        }
    }

    /// Request complete array elements as with get_range.
    pub fn range<T: Words>(
        entity: u32, component: u32, field: u32, kind: u32, start: usize, dst: &'a mut [T],
    ) -> Self {
        let selection = range_selector::<T>(kind, start, dst.len());
        Self {
            entity, component, field, dst: dst.as_mut_ptr().cast(),
            words: (words::<T>() * dst.len()) as u32, selection, borrow: core::marker::PhantomData,
        }
    }
}

/// Gather up to 32 fields with one import. Bit i reports whether row i was
/// present. Missing bindings leave the supplied destination unchanged.
pub fn get_batch(rows: &[Read<'_>]) -> u32 {
    assert!(rows.len() <= READ_BATCH as usize);
    if rows.is_empty() {
        return 0;
    }
    unsafe { raw::get_batch(rows.as_ptr() as usize, rows.len(), 0, 0, 0) as u32 }
}
pub fn set<T: Words>(entity: u32, component: u32, field: u32, value: &T) {
    unsafe {
        raw::set(
            entity as usize,
            component as usize,
            field as usize,
            ptr(value),
            words::<T>(),
        );
    }
}
/// Replace a whole component array. Copy the supplied complete elements
/// and clear every remaining wire word to zero (including on an empty
/// slice). The tail must satisfy the schema, including bounds. Only send
/// a full-length slice for quaternion arrays. Invalid writes abort the call.
#[inline(always)]
pub fn set_prefix<T: Words>(entity: u32, component: u32, field: u32, kind: u32, src: &[T]) {
    let packed = checked_selection::<T>(kind, 0, src.len());
    unsafe {
        raw::set_prefix(
            entity as usize,
            component as usize,
            field as usize,
            src.as_ptr() as usize,
            packed as usize,
        );
    }
}
pub fn param<T: Words>(field: u32, value: &mut T) {
    unsafe {
        raw::param(field as usize, out(value), words::<T>(), 0, 0);
    }
}
pub fn result<T: Words>(field: u32, value: &T) {
    unsafe {
        raw::result(field as usize, ptr(value), words::<T>(), 0, 0);
    }
}
/// A stable rig node index from models.mesh, including socket nodes.
/// part is key("Visual") or a path like key("Visual.parts.0").
pub fn bone(entity:u32,part:u32,asset:u32,node:u32,mesh_id:[u32;8])->Result<BonePose,u32>{
    let mut pose=BonePose{mesh_id,..Default::default()};
    let status=unsafe{
        raw::bone(entity as usize,part as usize,asset as usize,node as usize,out(&mut pose))
    } as u32;
    if status==BONE_READY {Ok(pose)} else {Err(status)}
}
/// Read an immutable pose at JOINT_BASE, JOINT_CORE or JOINT_SOLVED.
pub fn joint_read(entity:u32,part:u32,asset:u32,node:u32,mesh_id:[u32;8],stage:u32)->Result<JointRead,u32>{
    let mut pose=JointRead{version:JOINT_VERSION,stage,mesh_id,..Default::default()};
    let status=unsafe{
        raw::joint_read(entity as usize,part as usize,asset as usize,node as usize,out(&mut pose))
    } as u32;
    if status==BONE_READY {Ok(pose)} else {Err(status)}
}
/// Only callable in the ANIMATION hook. Invalid writes abort the tick.
pub fn joint_write(entity:u32,part:u32,asset:u32,node:u32,row:&JointWrite){
    unsafe {raw::joint_write(entity as usize,part as usize,asset as usize,node as usize,ptr(row));}
}
pub fn pose(entity: u32) -> Option<Pose> {
    let mut value = Pose::default();
    (unsafe { raw::pose(entity as usize, out(&mut value), 0, 0, 0) } != 0).then_some(value)
}

pub fn body(entity: u32) -> Option<Body> {
    let mut value = Body::default();
    (unsafe { raw::body(entity as usize, out(&mut value), 0, 0, 0) } != 0).then_some(value)
}
/// Legacy projection. Returns the diagonal in body axes, omitting products
/// of inertia. Use mass_frame to preserve a rotated principal basis.
pub fn mass(entity: u32) -> Option<MassProperties> {
    let mut value = MassProperties::default();
    (unsafe { raw::mass(entity as usize, out(&mut value), 0, 0, 0) } != 0).then_some(value)
}
/// Queue an axis-aligned replacement, clearing any prior basis rotation.
/// Default preserves the rigid velocity field. KEEP_MOMENTUM conserves P and L.
pub fn set_mass(entity: u32, value: MassProperties) {
    unsafe {
        raw::set_mass(entity as usize, ptr(&value), 0, 0, 0);
    }
}
/// Read the phase-entry moments and principal-to-body rotation.
pub fn mass_frame(entity: u32) -> Option<MassFrame> {
    let mut value = MassFrame::default();
    (unsafe { raw::mass_frame(entity as usize, out(&mut value), 0, 0, 0) } != 0).then_some(value)
}
/// Replace the whole mass frame in prePhysics on an attached dynamic body.
/// Set inertia_orientation to [0.,0.,0.,1.] for automatic or aligned axes.
pub fn set_mass_frame(entity: u32, value: MassFrame) {
    unsafe {
        raw::set_mass_frame(entity as usize, ptr(&value), 0, 0, 0);
    }
}
pub fn bodies(layer_mask: u32, start: usize, dst: &mut [u32]) -> usize {
    unsafe {
        raw::bodies(
            dst.as_mut_ptr() as usize,
            dst.len(),
            start,
            layer_mask as usize,
            0,
        ) as usize
    }
}
/// Part ranges index the concatenated local vertices and rebased triangles
/// of a COMPOUND body, in authored order. start and capacity count parts.
pub fn mesh_parts(entity:u32,start:usize,dst:&mut [[u32;4]]) -> usize {
    unsafe { raw::mesh(entity as usize,2,dst.as_mut_ptr() as usize,dst.len(),start) as usize }
}
pub fn mesh_vertices(entity: u32, start: usize, dst: &mut [[f32; 3]]) -> usize {
    unsafe {
        raw::mesh(
            entity as usize,
            0,
            dst.as_mut_ptr() as usize,
            dst.len(),
            start,
        ) as usize
    }
}
pub fn mesh_triangles(entity: u32, start: usize, dst: &mut [[u32; 3]]) -> usize {
    unsafe {
        raw::mesh(
            entity as usize,
            1,
            dst.as_mut_ptr() as usize,
            dst.len(),
            start,
        ) as usize
    }
}
pub fn contacts(entity_or_zero: u32, start: usize, dst: &mut [Contact]) -> usize {
    unsafe {
        raw::contacts(
            entity_or_zero as usize,
            dst.as_mut_ptr() as usize,
            dst.len(),
            start,
            0,
        ) as usize
    }
}
pub fn cast(query: &Query, dst: &mut [Hit]) -> usize {
    unsafe { raw::cast(ptr(query), dst.as_mut_ptr() as usize, dst.len(), 0, 0) as usize }
}
/// Forces in newtons, torques in N m, impulses in N s. Points and vectors
/// are in world space. Only impulses are legal in the postPhysics hook.
pub fn apply(entity: u32, kind: u32, action: Action) {
    unsafe {
        raw::apply(entity as usize, kind as usize, ptr(&action), 0, 0);
    }
}
pub fn force(entity: u32, vector: [f32; 3]) {
    apply(
        entity,
        FORCE,
        Action {
            vector,
            point: [0.; 3],
        },
    );
}
pub fn force_at(entity: u32, vector: [f32; 3], point: [f32; 3]) {
    apply(entity, FORCE_AT, Action { vector, point });
}

pub fn torque(entity: u32, vector: [f32; 3]) {
    apply(
        entity,
        TORQUE,
        Action {
            vector,
            point: [0.; 3],
        },
    );
}
pub fn impulse(entity: u32, vector: [f32; 3]) {
    apply(
        entity,
        IMPULSE,
        Action {
            vector,
            point: [0.; 3],
        },
    );
}
pub fn impulse_at(entity: u32, vector: [f32; 3], point: [f32; 3]) {
    apply(entity, IMPULSE_AT, Action { vector, point });
}
pub fn angular_impulse(entity: u32, vector: [f32; 3]) {
    apply(
        entity,
        ANGULAR_IMPULSE,
        Action {
            vector,
            point: [0.; 3],
        },
    );
}
pub fn surface(points: &[[f32; 2]], dst: &mut [Surface]) -> usize {
    let n = points.len().min(dst.len());
    unsafe { raw::surface(points.as_ptr() as usize, dst.as_mut_ptr() as usize, n, 0, 0) as usize }
}
pub fn weather(points: &[[f32; 3]], dst: &mut [Weather]) -> usize {
    let n = points.len().min(dst.len());
    unsafe { raw::weather(points.as_ptr() as usize, dst.as_mut_ptr() as usize, n, 0, 0) as usize }
}
pub fn publish<T: Words>(name: u32, records: &[T]) {
    unsafe {
        raw::publish(
            name as usize,
            records.as_ptr() as usize,
            core::mem::size_of_val(records),
            0,
            0,
        );
    }
}
pub fn publish_bytes(name: u32, data: &[u8]) {
    unsafe {
        raw::publish(name as usize, data.as_ptr() as usize, data.len(), 0, 0);
    }
}
pub fn channel_len(name: u32) -> usize {
    unsafe { raw::channel(name as usize, 0, 0, 0, 0) as usize }
}
/// Size of this project's immutable cooked input, zero when unbound.
pub fn config_len() -> usize {
    unsafe { raw::config(0, 0, 0, 0, 0) as usize }
}
/// Read without invoking a parser on every tick. Check the returned count.
pub fn config_bytes(dst: &mut [u8]) -> usize {
    unsafe { raw::config(dst.as_mut_ptr() as usize, dst.len(), 0, 0, 0) as usize }
}
/// # Safety
/// T must be plain data where all bit patterns are valid. Verify magic,
/// version, lengths and the returned byte count before using untrusted data.
pub unsafe fn config<T: Copy>(dst: &mut T) -> usize {
    unsafe { raw::config(dst as *mut T as usize, core::mem::size_of::<T>(), 0, 0, 0) as usize }
}
/// Only the host's onInputChange call sees the prior plan. Returns zero
/// elsewhere, including for ordinary calls to the same guest method.
///
/// # Safety
/// As with config, T must accept every possible bit pattern.
pub unsafe fn previous_config<T: Copy>(dst: &mut T) -> usize {
    unsafe { raw::previous_config(dst as *mut T as usize, core::mem::size_of::<T>(), 0, 0, 0) as usize }
}
pub fn channel(name: u32, dst: &mut [u8]) -> usize {
    unsafe { raw::channel(name as usize, dst.as_mut_ptr() as usize, dst.len(), 0, 0) as usize }
}
/// Requires audio.read. Returns None for an unknown or retired instance.
pub fn sound_cursor(instance: u32) -> Option<SoundCursor> {
    let mut row = SoundCursor::default();
    (unsafe { raw::sound_cursor(instance as usize, out(&mut row), 0, 0, 0) } != 0).then_some(row)
}

/// Submit a contiguous header and bounded trilinear grid in one call. The
/// payload has no padding and all words in the input slice are initialized.
#[repr(C)]
pub struct Field<const N: usize> {
    pub header: FieldHeader,
    pub cells: [FieldCell; N],
}
pub fn publish_field<const N: usize>(name: u32, field: &Field<N>) {
    unsafe {
        raw::publish(
            name as usize,
            ptr(field),
            core::mem::size_of_val(field),
            0,
            0,
        );
    }
}
