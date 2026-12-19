/* Generated from sdk/simulation/types.rs and mod.rs by tests/extensions_header.py.
 * Portable C11 / C++11 simulation-v2 guest interface. All records use
 * little-endian four-byte words. Pointers address guest memory only. */
#ifndef PSY_V2_H
#define PSY_V2_H
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#define PSY_V2_ASSERT static_assert
#else
#define PSY_V2_ASSERT _Static_assert
#endif
#if defined(__wasm32__)
#define PSY_V2_IMPORT(n) __attribute__((import_module("psy_v2"), import_name(#n)))
#define PSY_V2_EXPORT(n) __attribute__((export_name(#n)))
#else
#define PSY_V2_IMPORT(n)
#define PSY_V2_EXPORT(n)
#endif

static inline uint32_t psy_key(const char *utf8) {
    uint32_t value = 2166136261u;
    for (; *utf8; ++utf8) value = (value ^ (uint8_t)*utf8) * 16777619u;
    return value;
}

#define PSY_ABI 2u
#define PSY_PRE_PHYSICS 1u
#define PSY_POST_PHYSICS 2u
#define PSY_ANIMATION 3u
#define PSY_NO_ENTITY 0u
#define PSY_RANGE_F32 1u
#define PSY_RANGE_I32 2u
#define PSY_RANGE_U32 3u
#define PSY_RANGE_BOOL 4u
#define PSY_RANGE_VEC2 5u
#define PSY_RANGE_VEC3 6u
#define PSY_RANGE_VEC4 7u
#define PSY_RANGE_QUAT 8u
#define PSY_RANGE_ENTITY 9u
#define PSY_READ_BATCH 32u
#define PSY_GROUND (psy_key("@terrain"))
#define PSY_STATIC 1u
#define PSY_KINEMATIC 2u
#define PSY_DYNAMIC 3u
#define PSY_ENABLED 1u
#define PSY_SENSOR 2u
#define PSY_SLEEPING 4u
#define PSY_GROUNDED 8u
#define PSY_CONTINUOUS 16u
#define PSY_SPHERE 1u
#define PSY_BOX 2u
#define PSY_CAPSULE 3u
#define PSY_MESH 4u
#define PSY_CONVEX 5u
#define PSY_COMPOUND 6u
#define PSY_CYLINDER 7u
#define PSY_CONE 8u
#define PSY_BEGIN 1u
#define PSY_STAY 2u
#define PSY_END 3u
#define PSY_FORCE 1u
#define PSY_FORCE_AT 2u
#define PSY_TORQUE 3u
#define PSY_IMPULSE 4u
#define PSY_IMPULSE_AT 5u
#define PSY_ANGULAR_IMPULSE 6u
#define PSY_RAY 1u
#define PSY_SWEEP 2u
#define PSY_OVERLAP 3u
#define PSY_QUERY_SENSORS 1u
#define PSY_QUERY_TERRAIN 2u
#define PSY_LIGHT_VERSION 1u
#define PSY_LIGHT_CAPACITY 16u
#define PSY_BONE_MISSING 0u
#define PSY_BONE_READY 1u
#define PSY_BONE_UNAUTHORED 2u
#define PSY_BONE_UNLOADED 3u
#define PSY_BONE_UNBOUND 4u
#define PSY_BONE_STALE 5u
#define PSY_BONE_NO_PART 6u
#define PSY_BONE_NO_NODE 7u
#define PSY_BONE_VISIBLE 1u
#define PSY_BONE_JOINT 2u
#define PSY_BONE_SOCKET 4u
#define PSY_BONE_PRE_PHYSICS 8u
#define PSY_JOINT_VERSION 1u
#define PSY_JOINT_BASE 1u
#define PSY_JOINT_CORE 2u
#define PSY_JOINT_SOLVED 3u
#define PSY_BEFORE_IK 1u
#define PSY_AFTER_IK 2u
#define PSY_JOINT_FIXED 16u
#define PSY_JOINT_OVERRIDDEN 32u
#define PSY_AUTO_INERTIA 1u
#define PSY_KEEP_MOMENTUM 2u
#define PSY_NAV_VERSION 1u
#define PSY_NAV_PROFILES 1u
#define PSY_NAV_CELLS 2u
#define PSY_NAV_EDGES 3u
#define PSY_NAV_LINKS 4u
#define PSY_NAV_NONE 4294967295u
#define PSY_NAV_PAGE 128u
#define PSY_NAV_BAKED 1u
#define PSY_NAV_LIVE 1u
#define PSY_NAV_BLOCKED 2u
#define PSY_NAV_TERRAIN 4u
#define PSY_NAV_WADE 8u
#define PSY_NAV_DIAGONAL 16u
#define PSY_NAV_LINK 32u
#define PSY_NAV_UNAVAILABLE 64u
#define PSY_NAV_BIDIRECTIONAL 128u
#define PSY_NAV_RIDE 256u
#define PSY_NAV_DOCKED_FROM 512u
#define PSY_NAV_DOCKED_TO 1024u
#define PSY_NAV_VOLUME 2048u
#define PSY_NAV_PASSAGE 1u
#define PSY_NAV_DOOR 2u
#define PSY_NAV_PLATFORM 3u
#define PSY_NAV_JUMP 4u
#define PSY_NAV_DROP 5u
#define PSY_NAV_CLIMB 6u
#define PSY_NAV_LADDER 7u
#define PSY_CONTROLLER_VERSION 1u
#define PSY_CONTROLLER_PAGE 64u
#define PSY_CONTROLLER_MAX 256u
#define PSY_CONTROLLER_HITS 16u
#define PSY_MOVE_CARRY 1u
#define PSY_MOVEMENT_READY 1u
#define PSY_MOVEMENT_GROUNDED 2u
#define PSY_MOVEMENT_BLOCKED 4u
#define PSY_MOVEMENT_STEPPED 8u
#define PSY_MOVEMENT_TRUNCATED 16u
#define PSY_MOVEMENT_LOCKED 32u
#define PSY_FIELD_VERSION 1u
#define PSY_FIELD_DENSITY 1u
#define PSY_FIELD_EXTINCTION 2u
#define PSY_FIELD_WIND 4u
#define PSY_FIELD_CLOUDS 8u
#define PSY_FIELD_RAIN 16u
#define PSY_FIELD_SNOW 32u
#define PSY_FIELD_DIRECT 64u
#define PSY_FIELD_AMBIENT 128u
#define PSY_FIELD_ALL 255u
#define PSY_FIELD_MAX_BYTES 8240u
#define PSY_SOUND_VERSION 1u
#define PSY_SOUND_FRACTIONS 60000000u
#define PSY_SOUND_PLAYING 1u
#define PSY_SOUND_PAUSED 2u
#define PSY_SOUND_ENDED 4u
#define PSY_SOUND_LOOP 8u
#define PSY_SOUND_STOPPED 16u
#define PSY_SOUND_FROZEN 32u

typedef struct PsyReadRequest {
    uint32_t entity;
    uint32_t component;
    uint32_t field;
    uint32_t out;
    uint32_t words;
    uint32_t selection;
} PsyReadRequest;
PSY_V2_ASSERT(sizeof(PsyReadRequest) == 24, "PsyReadRequest layout");

typedef struct PsyPointLight {
    uint32_t id;
    uint32_t priority;
    float scattering;
    uint32_t reserved;
    float position[3];
    float radius;
    float previous[3];
    float previous_lumens;
    float color[3];
    float lumens;
} PsyPointLight;
PSY_V2_ASSERT(sizeof(PsyPointLight) == 64, "PsyPointLight layout");

typedef struct PsyFrame {
    uint32_t tick;
    float dt;
    float gravity[3];
} PsyFrame;
PSY_V2_ASSERT(sizeof(PsyFrame) == 20, "PsyFrame layout");

typedef struct PsyPose {
    float translation[3];
    float rotation[4];
    float scale[3];
} PsyPose;
PSY_V2_ASSERT(sizeof(PsyPose) == 40, "PsyPose layout");

typedef struct PsyBonePose {
    uint32_t mesh_id[8];
    float current[16];
    float previous[16];
    uint32_t tick;
    uint32_t previous_tick;
    uint32_t flags;
    uint32_t node;
} PsyBonePose;
PSY_V2_ASSERT(sizeof(PsyBonePose) == 176, "PsyBonePose layout");

typedef struct PsyJointWrite {
    uint32_t version;
    uint32_t stage;
    uint32_t mesh_id[8];
    float translation[3];
    float rotation[4];
    float scale[3];
    float weights[3];
} PsyJointWrite;
PSY_V2_ASSERT(sizeof(PsyJointWrite) == 92, "PsyJointWrite layout");

typedef struct PsyJointRead {
    uint32_t version;
    uint32_t stage;
    uint32_t mesh_id[8];
    float current[16];
    float previous[16];
    uint32_t tick;
    uint32_t previous_tick;
    uint32_t flags;
    uint32_t node;
    float translation[3];
    float rotation[4];
    float scale[3];
    float previous_translation[3];
    float previous_rotation[4];
    float previous_scale[3];
    uint32_t observed_tick;
    uint32_t source_tick;
    uint32_t before_owner;
    uint32_t after_owner;
} PsyJointRead;
PSY_V2_ASSERT(sizeof(PsyJointRead) == 280, "PsyJointRead layout");

typedef struct PsyBody {
    uint32_t id;
    uint32_t kind;
    uint32_t flags;
    uint32_t layer;
    uint32_t mask;
    float translation[3];
    float rotation[4];
    float velocity[3];
    float angular_velocity[3];
    float mass;
    float inertia[3];
    float gravity_scale;
    float friction;
    float restitution;
    uint32_t shape;
    float dimensions[3];
    uint32_t vertices;
    uint32_t triangles;
    uint32_t support;
} PsyBody;
PSY_V2_ASSERT(sizeof(PsyBody) == 128, "PsyBody layout");

typedef struct PsyMassProperties {
    float mass;
    float inertia[3];
    float center_of_mass[3];
    uint32_t flags;
} PsyMassProperties;
PSY_V2_ASSERT(sizeof(PsyMassProperties) == 32, "PsyMassProperties layout");

typedef struct PsyMassFrame {
    float mass;
    float inertia[3];
    float center_of_mass[3];
    uint32_t flags;
    float inertia_orientation[4];
} PsyMassFrame;
PSY_V2_ASSERT(sizeof(PsyMassFrame) == 48, "PsyMassFrame layout");

typedef struct PsyContact {
    uint32_t a;
    uint32_t b;
    uint32_t phase;
    uint32_t sensor;
    float point[3];
    float normal[3];
    float impulse;
    float penetration;
} PsyContact;
PSY_V2_ASSERT(sizeof(PsyContact) == 48, "PsyContact layout");

typedef struct PsyAction {
    float vector[3];
    float point[3];
} PsyAction;
PSY_V2_ASSERT(sizeof(PsyAction) == 24, "PsyAction layout");

typedef struct PsySurface {
    uint32_t ground;
    float height;
    float normal[3];
} PsySurface;
PSY_V2_ASSERT(sizeof(PsySurface) == 20, "PsySurface layout");

typedef struct PsyWeather {
    float wind;
    float rain;
    float snow;
    float clouds;
    float lightning;
    float fog;
    float wetness;
    float snow_cover;
    float sun[3];
    float sun_strength;
    float cloud_density;
    float mist_density;
    float volume_velocity[3];
} PsyWeather;
PSY_V2_ASSERT(sizeof(PsyWeather) == 68, "PsyWeather layout");

typedef struct PsyQuery {
    uint32_t kind;
    uint32_t shape;
    float dimensions[3];
    float position[3];
    float rotation[4];
    float displacement[3];
    uint32_t layer;
    uint32_t mask;
    uint32_t ignore;
    uint32_t flags;
} PsyQuery;
PSY_V2_ASSERT(sizeof(PsyQuery) == 76, "PsyQuery layout");

typedef struct PsyHit {
    uint32_t id;
    uint32_t sensor;
    float point[3];
    float normal[3];
    float distance;
    float fraction;
    float penetration;
} PsyHit;
PSY_V2_ASSERT(sizeof(PsyHit) == 44, "PsyHit layout");

typedef struct PsyNavQuery {
    uint32_t version;
    uint32_t table;
    uint32_t profile;
    uint32_t ignore;
    uint32_t flags;
} PsyNavQuery;
PSY_V2_ASSERT(sizeof(PsyNavQuery) == 20, "PsyNavQuery layout");

typedef struct PsyNavProfile {
    uint32_t version;
    uint32_t profile;
    uint32_t tick;
    uint32_t flags;
    uint32_t cell_count;
    uint32_t edge_count;
    uint32_t link_count;
    uint32_t polygon_count;
    uint32_t width;
    uint32_t height;
    float bounds[4];
    float spacing[2];
    float radius;
    float body_height;
    float step_height;
    float max_slope_degrees;
    float padding;
    float support_radius;
    float wade_depth;
    uint32_t layer;
    uint32_t mask;
    float clearance_radius;
    float clearance_half_height;
    float clearance_lift;
    uint32_t static_revision[8];
    uint32_t live_revision[8];
} PsyNavProfile;
PSY_V2_ASSERT(sizeof(PsyNavProfile) == 176, "PsyNavProfile layout");

typedef struct PsyNavCell {
    uint32_t cell;
    uint32_t column;
    uint32_t polygon;
    uint32_t support;
    uint32_t first_edge;
    uint32_t edge_count;
    uint32_t flags;
    uint32_t blocked_by;
    float floor[3];
    float normal[3];
    float clearance_radius;
    float clearance_height;
} PsyNavCell;
PSY_V2_ASSERT(sizeof(PsyNavCell) == 64, "PsyNavCell layout");

typedef struct PsyNavEdge {
    uint32_t from;
    uint32_t to;
    uint32_t cost_mm;
    uint32_t link;
    uint32_t flags;
    uint32_t blocked_by;
    uint32_t sides[2];
} PsyNavEdge;
PSY_V2_ASSERT(sizeof(PsyNavEdge) == 32, "PsyNavEdge layout");

typedef struct PsyNavLink {
    uint32_t id;
    uint32_t kind;
    uint32_t body;
    uint32_t flags;
    uint32_t blocked_by;
    uint32_t cells[2];
    float from[3];
    float to[3];
    float width;
    float extra_cost;
    float board[3];
    float exit[3];
    float tolerance;
} PsyNavLink;
PSY_V2_ASSERT(sizeof(PsyNavLink) == 88, "PsyNavLink layout");

typedef struct PsyMove {
    uint32_t version;
    uint32_t entity;
    float displacement[3];
    float step_height;
    float snap_distance;
    float max_slope_degrees;
    uint32_t max_slides;
    uint32_t flags;
} PsyMove;
PSY_V2_ASSERT(sizeof(PsyMove) == 40, "PsyMove layout");

typedef struct PsyMovement {
    uint32_t version;
    uint32_t entity;
    uint32_t tick;
    uint32_t flags;
    float translation[3];
    float displacement[3];
    float normal[3];
    uint32_t support;
    uint32_t first_hit;
    uint32_t hit_count;
    uint32_t total_hits;
} PsyMovement;
PSY_V2_ASSERT(sizeof(PsyMovement) == 68, "PsyMovement layout");

typedef struct PsyFieldHeader {
    uint32_t version;
    uint32_t size[3];
    float min[3];
    uint32_t mask;
    float max[3];
    float fade;
} PsyFieldHeader;
PSY_V2_ASSERT(sizeof(PsyFieldHeader) == 48, "PsyFieldHeader layout");

typedef struct PsyFieldCell {
    float density;
    float extinction;
    float wind;
    float clouds;
    float rain;
    float snow;
    float direct;
    float ambient;
} PsyFieldCell;
PSY_V2_ASSERT(sizeof(PsyFieldCell) == 32, "PsyFieldCell layout");

typedef struct PsySoundCursor {
    uint32_t version;
    uint32_t tick;
    uint32_t instance;
    uint32_t cue;
    uint32_t source_sample;
    uint32_t source_rate;
    uint32_t frames;
    float rate;
    uint32_t flags;
    uint32_t generation;
    uint32_t revision;
    uint32_t sample_remainder;
} PsySoundCursor;
PSY_V2_ASSERT(sizeof(PsySoundCursor) == 48, "PsySoundCursor layout");

PSY_V2_IMPORT(frame) int32_t psy_v2_frame(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(seed) int32_t psy_v2_seed(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(members) int32_t psy_v2_members(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(get) int32_t psy_v2_get(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(get_range) int32_t psy_v2_get_range(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(get_batch) int32_t psy_v2_get_batch(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(set) int32_t psy_v2_set(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(set_prefix) int32_t psy_v2_set_prefix(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(pose) int32_t psy_v2_pose(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(bone) int32_t psy_v2_bone(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(joint_read) int32_t psy_v2_joint_read(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(joint_write) int32_t psy_v2_joint_write(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(body) int32_t psy_v2_body(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(mass) int32_t psy_v2_mass(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(set_mass) int32_t psy_v2_set_mass(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(mass_frame) int32_t psy_v2_mass_frame(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(set_mass_frame) int32_t psy_v2_set_mass_frame(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(bodies) int32_t psy_v2_bodies(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(mesh) int32_t psy_v2_mesh(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(contacts) int32_t psy_v2_contacts(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(apply) int32_t psy_v2_apply(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(surface) int32_t psy_v2_surface(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(weather) int32_t psy_v2_weather(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(cast) int32_t psy_v2_cast(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(param) int32_t psy_v2_param(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(result) int32_t psy_v2_result(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(publish) int32_t psy_v2_publish(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(channel) int32_t psy_v2_channel(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(config) int32_t psy_v2_config(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(previous_config) int32_t psy_v2_previous_config(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(sound_cursor) int32_t psy_v2_sound_cursor(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(navigation) int32_t psy_v2_navigation(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(move) int32_t psy_v2_move(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);
PSY_V2_IMPORT(movement) int32_t psy_v2_movement(uintptr_t, uintptr_t, uintptr_t, uintptr_t, uintptr_t);

/* The tag occupies the high byte. Offsets and lengths count complete
 * elements. Return an invalid tag on overflow so the host rejects it. */
static inline uint32_t psy_range(uint32_t kind, uint32_t start, uint32_t count) {
    if (kind < PSY_RANGE_F32 || kind > PSY_RANGE_ENTITY ||
        start > 1024u || count > 1024u - start) return UINT32_MAX;
    return (kind << 24) | (start << 12) | count;
}

/* Replace a declared array with count complete elements and a zero tail.
 * Use a readable packed payload of count * element-width words, or NULL
 * for count=0. Incompatible types, bounds or zero tails abort the call. */
static inline int32_t psy_set_prefix(uint32_t entity, uint32_t component, uint32_t field,
                                     uint32_t kind, const void *src, uint32_t count) {
    return psy_v2_set_prefix(entity, component, field, (uintptr_t)src, psy_range(kind, 0, count));
}

/* selection=0 denotes a full field. psy_range never returns zero. */
typedef PsyReadRequest PsyRead;
static inline uint32_t psy_get_batch(const PsyRead *rows, uint32_t count) {
    return (uint32_t)psy_v2_get_batch((uintptr_t)rows, count, 0, 0, 0);
}

/* Define step in the guest. Define state_ptr when stateBytes is nonzero. */
PSY_V2_EXPORT(step) int32_t step(uint32_t token);
PSY_V2_EXPORT(state_ptr) uintptr_t state_ptr(void);
#undef PSY_V2_IMPORT
#undef PSY_V2_ASSERT
#ifdef __cplusplus
}
#endif
#endif
