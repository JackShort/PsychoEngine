// Shared layout source for the native host, exported player and no_std Rust
// guest. Fields contain little-endian words aligned to four bytes.
pub const ABI:u32 = 2;
pub const PRE_PHYSICS:u32=1;
pub const POST_PHYSICS:u32=2;
pub const ANIMATION:u32=3;
pub const NO_ENTITY:u32=0;
/// Element tags for get_range, get_batch and set_prefix. Offsets and counts identify complete
/// elements, including all coordinates of each vector or quaternion.
pub const RANGE_F32:u32=1;
pub const RANGE_I32:u32=2;
pub const RANGE_U32:u32=3;
pub const RANGE_BOOL:u32=4;
pub const RANGE_VEC2:u32=5;
pub const RANGE_VEC3:u32=6;
pub const RANGE_VEC4:u32=7;
pub const RANGE_QUAT:u32=8;
pub const RANGE_ENTITY:u32=9;
/// Maximum number of descriptors per get_batch call. Passive component fields
/// contain at most 1024 words each. A full batch can request 32,768 words.
pub const READ_BATCH:u32=32;
record!(ReadRequest {
    entity:u32, component:u32, field:u32, out:u32, words:u32, selection:u32,
});
pub const GROUND:u32=key("@terrain");

/// FNV-1a over the exact UTF-8 identifier. A colliding namespace is refused.
pub const fn key(name:&str)->u32{
    let bytes=name.as_bytes();
    let mut value=2166136261u32;
    let mut i=0;
    while i<bytes.len(){ value=(value^bytes[i] as u32).wrapping_mul(16777619);i+=1; }
    value
}
pub const STATIC:u32=1;
pub const KINEMATIC:u32=2;
pub const DYNAMIC:u32=3;
pub const ENABLED:u32=1;
pub const SENSOR:u32=2;
pub const SLEEPING:u32=4;
pub const GROUNDED:u32=8;
pub const CONTINUOUS:u32=16;
pub const SPHERE:u32=1;
pub const BOX:u32=2;
pub const CAPSULE:u32=3;
pub const MESH:u32=4;
/// Solid verified polyhedron. mesh_vertices and mesh_triangles use its
/// authored local coordinates and indices. For OVERLAP or SWEEP, select
/// this shape and set Query.ignore to a component-bound convex body.
pub const CONVEX:u32=5;
/// One body with disjoint convex pieces. dimensions[0] counts parts.
/// mesh kind 2 returns [first_vertex, vertices, first_triangle, triangles].
pub const COMPOUND:u32=6;
/// Solid cylinder or cone. dimensions are [radius, half_height, 0] with
/// the axis on local Y through the body origin. A query uses that
/// placement. A body authored with another center or axis reports the
/// same code and dimensions without its placement.
pub const CYLINDER:u32=7;
pub const CONE:u32=8;
pub const BEGIN:u32=1;
pub const STAY:u32=2;
pub const END:u32=3;
pub const FORCE:u32=1;
pub const FORCE_AT:u32=2;
pub const TORQUE:u32=3;
pub const IMPULSE:u32=4;
pub const IMPULSE_AT:u32=5;
pub const ANGULAR_IMPULSE:u32=6;
pub const RAY:u32=1;
pub const SWEEP:u32=2;
pub const OVERLAP:u32=3;
pub const QUERY_SENSORS:u32=1;
pub const QUERY_TERRAIN:u32=2;

/// Optional simulation.lights declaration, emitted through publish().
pub const LIGHT_VERSION:u32=1;
pub const LIGHT_CAPACITY:u32=16;
// Point lighting in world metres. Colors are linear, power is in lumens.
// Each nonzero id is stable within one package. Higher priority wins.
record!(PointLight {
    id:u32, priority:u32, scattering:f32, reserved:u32,
    position:[f32;3], radius:f32, previous:[f32;3], previous_lumens:f32,
    color:[f32;3], lumens:f32,
});
record!(Frame {
    tick:u32, dt:f32, gravity:[f32;3],
});
record!(Pose {
    translation:[f32;3], rotation:[f32;4], scale:[f32;3],
});

// bone() returns exactly BONE_READY on success. Unavailable reads keep
// the expected mesh ID and clear the two transforms.
pub const BONE_MISSING:u32=0;
pub const BONE_READY:u32=1;
pub const BONE_UNAUTHORED:u32=2;
pub const BONE_UNLOADED:u32=3;
pub const BONE_UNBOUND:u32=4;
pub const BONE_STALE:u32=5;
pub const BONE_NO_PART:u32=6;
pub const BONE_NO_NODE:u32=7;
pub const BONE_VISIBLE:u32=1;
pub const BONE_JOINT:u32=2;
pub const BONE_SOCKET:u32=4;
pub const BONE_PRE_PHYSICS:u32=8;
// Column-major world matrices. First eight words are the expected
// meshId (32 raw digest bytes interpreted as little-endian u32 words).
record!(BonePose {
    mesh_id:[u32;8], current:[f32;16], previous:[f32;16],
    tick:u32, previous_tick:u32, flags:u32, node:u32,
});


// Absolute local controls. Translation, rotation and scale gain are independent.
// Reads use the same BONE_* status codes and visibility flags as bone().
pub const JOINT_VERSION:u32=1;
pub const JOINT_BASE:u32=1;
pub const JOINT_CORE:u32=2;
pub const JOINT_SOLVED:u32=3;
pub const BEFORE_IK:u32=1;
pub const AFTER_IK:u32=2;
pub const JOINT_FIXED:u32=16;
pub const JOINT_OVERRIDDEN:u32=32;
record!(JointWrite {
    version:u32, stage:u32, mesh_id:[u32;8],
    translation:[f32;3], rotation:[f32;4], scale:[f32;3], weights:[f32;3],
});
record!(JointRead {
    version:u32, stage:u32, mesh_id:[u32;8],
    current:[f32;16], previous:[f32;16],
    tick:u32, previous_tick:u32, flags:u32, node:u32,
    translation:[f32;3], rotation:[f32;4], scale:[f32;3],
    previous_translation:[f32;3], previous_rotation:[f32;4], previous_scale:[f32;3],
    observed_tick:u32, source_tick:u32, before_owner:u32, after_owner:u32,
});

record!(Body {
    id:u32, kind:u32, flags:u32, layer:u32, mask:u32,
    translation:[f32;3], rotation:[f32;4],
    velocity:[f32;3], angular_velocity:[f32;3],
    mass:f32, inertia:[f32;3], gravity_scale:f32, friction:f32, restitution:f32,
    shape:u32, dimensions:[f32;3], vertices:u32, triangles:u32, support:u32,
});
/// Legacy body-axis diagonal. AUTO_INERTIA computes moments from the shape.
pub const AUTO_INERTIA:u32=1;
pub const KEEP_MOMENTUM:u32=2;
record!(MassProperties {
    mass:f32, inertia:[f32;3], center_of_mass:[f32;3], flags:u32,
});
// Principal moments and unit XYZW rotation from principal into body axes.
// The first 32 bytes retain the legacy field offsets.
record!(MassFrame {
    mass:f32, inertia:[f32;3], center_of_mass:[f32;3], flags:u32, inertia_orientation:[f32;4],
});
record!(Contact {
    a:u32, b:u32, phase:u32, sensor:u32, point:[f32;3], normal:[f32;3],
    impulse:f32, penetration:f32,
});
record!(Action { vector:[f32;3], point:[f32;3] });
record!(Surface {
    ground:u32, height:f32, normal:[f32;3],
});
record!(Weather {
    wind:f32, rain:f32, snow:f32, clouds:f32, lightning:f32, fog:f32,
    wetness:f32, snow_cover:f32, sun:[f32;3], sun_strength:f32,
    cloud_density:f32, mist_density:f32, volume_velocity:[f32;3],
});
record!(Query {
    kind:u32, shape:u32, dimensions:[f32;3], position:[f32;3], rotation:[f32;4],
    displacement:[f32;3], layer:u32, mask:u32, ignore:u32, flags:u32,
});
record!(Hit {
    id:u32, sensor:u32, point:[f32;3], normal:[f32;3], distance:f32, fraction:f32, penetration:f32,
});

// Paged baked walk surfaces. Profile, support, blocker and link identifiers
// are UTF-8 key tokens. Cells and edge offsets are zero-based, NAV_NONE
// marks an unavailable index. Lengths are metres unless explicitly named.
pub const NAV_VERSION:u32=1;
pub const NAV_PROFILES:u32=1;
pub const NAV_CELLS:u32=2;
pub const NAV_EDGES:u32=3;
pub const NAV_LINKS:u32=4;
pub const NAV_NONE:u32=4294967295;
pub const NAV_PAGE:u32=128;
pub const NAV_BAKED:u32=1;
pub const NAV_LIVE:u32=1;
pub const NAV_BLOCKED:u32=2;
pub const NAV_TERRAIN:u32=4;
pub const NAV_WADE:u32=8;
pub const NAV_DIAGONAL:u32=16;
pub const NAV_LINK:u32=32;
pub const NAV_UNAVAILABLE:u32=64;
pub const NAV_BIDIRECTIONAL:u32=128;
pub const NAV_RIDE:u32=256;
pub const NAV_DOCKED_FROM:u32=512;
pub const NAV_DOCKED_TO:u32=1024;
// A profile that flies or swims. Its cells are open poses, not floors.
pub const NAV_VOLUME:u32=2048;
pub const NAV_PASSAGE:u32=1;
pub const NAV_DOOR:u32=2;
pub const NAV_PLATFORM:u32=3;
// Jumps, drops, climbs and ladders are listed for inspection. Their edges
// are always NAV_BLOCKED|NAV_UNAVAILABLE: the engine runs those courses.
pub const NAV_JUMP:u32=4;
pub const NAV_DROP:u32=5;
pub const NAV_CLIMB:u32=6;
pub const NAV_LADDER:u32=7;
record!(NavQuery {
    version:u32, table:u32, profile:u32, ignore:u32, flags:u32,
});
record!(NavProfile {
    version:u32, profile:u32, tick:u32, flags:u32,
    cell_count:u32, edge_count:u32, link_count:u32, polygon_count:u32,
    width:u32, height:u32, bounds:[f32;4], spacing:[f32;2],
    radius:f32, body_height:f32, step_height:f32, max_slope_degrees:f32,
    padding:f32, support_radius:f32, wade_depth:f32, layer:u32, mask:u32,
    clearance_radius:f32, clearance_half_height:f32, clearance_lift:f32,
    static_revision:[u32;8], live_revision:[u32;8],
});
record!(NavCell {
    cell:u32, column:u32, polygon:u32, support:u32,
    first_edge:u32, edge_count:u32, flags:u32, blocked_by:u32,
    floor:[f32;3], normal:[f32;3], clearance_radius:f32, clearance_height:f32,
});
record!(NavEdge {
    from:u32, to:u32, cost_mm:u32, link:u32,
    flags:u32, blocked_by:u32, sides:[u32;2],
});
record!(NavLink {
    id:u32, kind:u32, body:u32, flags:u32, blocked_by:u32,
    cells:[u32;2], from:[f32;3], to:[f32;3], width:f32, extra_cost:f32,
    board:[f32;3], exit:[f32;3], tolerance:f32,
});

// One physical controller intent per owned actor before physics. The
// matching post-physics read returns actual displacements and Hit ranges.
pub const CONTROLLER_VERSION:u32=1;
pub const CONTROLLER_PAGE:u32=64;
pub const CONTROLLER_MAX:u32=256;
pub const CONTROLLER_HITS:u32=16;
pub const MOVE_CARRY:u32=1;
pub const MOVEMENT_READY:u32=1;
pub const MOVEMENT_GROUNDED:u32=2;
pub const MOVEMENT_BLOCKED:u32=4;
pub const MOVEMENT_STEPPED:u32=8;
pub const MOVEMENT_TRUNCATED:u32=16;
pub const MOVEMENT_LOCKED:u32=32;
record!(Move {
    version:u32, entity:u32, displacement:[f32;3], step_height:f32,
    snap_distance:f32, max_slope_degrees:f32, max_slides:u32, flags:u32,
});
record!(Movement {
    version:u32, entity:u32, tick:u32, flags:u32,
    translation:[f32;3], displacement:[f32;3], normal:[f32;3],
    support:u32, first_hit:u32, hit_count:u32, total_hits:u32,
});

// Optional simulation.atmosphere version 1 binding. 48-byte header followed
// by nx*ny*nz 32-byte FieldCell values in X-fastest order (max 256 cells).
pub const FIELD_VERSION:u32=1;
pub const FIELD_DENSITY:u32=1;
pub const FIELD_EXTINCTION:u32=2;
pub const FIELD_WIND:u32=4;
pub const FIELD_CLOUDS:u32=8;
pub const FIELD_RAIN:u32=16;
pub const FIELD_SNOW:u32=32;
pub const FIELD_DIRECT:u32=64;
pub const FIELD_AMBIENT:u32=128;
pub const FIELD_ALL:u32=255;
pub const FIELD_MAX_BYTES:u32=8240;
record!(FieldHeader {
    version:u32, size:[u32;3], min:[f32;3], mask:u32, max:[f32;3], fade:f32,
});
record!(FieldCell {
    density:f32, extinction:f32, wind:f32, clouds:f32,
    rain:f32, snow:f32, direct:f32, ambient:f32,
});

// Read-only source sample-frame transport. sample_remainder uses
// SOUND_FRACTIONS units per sample. instance and cue are UTF-8 key tokens.
pub const SOUND_VERSION:u32=1;
pub const SOUND_FRACTIONS:u32=60000000;
pub const SOUND_PLAYING:u32=1;
pub const SOUND_PAUSED:u32=2;
pub const SOUND_ENDED:u32=4;
pub const SOUND_LOOP:u32=8;
pub const SOUND_STOPPED:u32=16;
pub const SOUND_FROZEN:u32=32;
record!(SoundCursor {
    version:u32,tick:u32,instance:u32,cue:u32,
    source_sample:u32,source_rate:u32,frames:u32,rate:f32,
    flags:u32,generation:u32,revision:u32,sample_remainder:u32,
});
