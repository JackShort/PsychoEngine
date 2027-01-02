/*
 * pe_fbx.c: reads an FBX file with ufbx and writes what it holds as one flat block,
 * which `plugins/importers/src/fbx_block.blood` takes apart again.
 *
 * ufbx turns the file into metres with Y up, sets pivots, turning orders and hollow polygons right, and samples
 * blended layers into plain keys. Nothing here decides what a material or a picture means: that is the importer's.
 * What the block cannot carry is said in a warning with its name.
 */

#include "pe_codecs_shim.h"

#include <float.h>
#include <math.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include <ufbx.h>

#define FBX_DEPTH 512u
#define FBX_FACE_TRIANGLES 16384u

#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ != __ORDER_LITTLE_ENDIAN__
#error "the block is little-endian"
#endif

/* ---- The block ---- */

typedef struct Out {
    uint8_t *data;
    size_t len, cap;
    size_t file; /* how large the FBX file is */
    const PeFbxSpec *spec;
    double until;
    char why[512]; /* why the reading ended, or empty */
} Out;

static void fbx_end(Out *o, const char *form, ...) {
    if (o->why[0]) return;
    va_list args;
    va_start(args, form);
    vsnprintf(o->why, sizeof(o->why), form, args);
    va_end(args);
}

/* A file may be too large for what was allowed without being damaged. So both numbers are said, and what allows more. */
static const char *megabytes(uint64_t bytes, char *text, size_t n) {
    double mb = (double)bytes / 1048576.0;
    if (mb >= 1024.0) snprintf(text, n, "%.4g GB", mb / 1024.0);
    else snprintf(text, n, mb < 10.0 ? "%.2g MB" : "%.0f MB", mb);
    return text;
}
static void fbx_too_large(Out *o, const char *first) {
    char most[32], own[32];
    fbx_end(o, "%sneeds more than %s of memory to be read, and is %s itself. settings.readLimits.memoryGiB allows more",
        first, megabytes(o->spec->memory_bytes, most, sizeof(most)), megabytes(o->file, own, sizeof(own)));
}
static void fbx_too_slow(Out *o, const char *first) {
    char own[32];
    unsigned s = o->spec->seconds;
    fbx_end(o, "%stakes longer than %u %s to be read, and is %s itself. settings.readLimits.minutes allows more",
        first, s < 120 ? s : s / 60, s < 120 ? "seconds" : "minutes", megabytes(o->file, own, sizeof(own)));
}

static uint8_t *room(Out *o, size_t n) {
    if (o->why[0]) return NULL;
    size_t most = o->spec->memory_bytes < SIZE_MAX / 2 ? (size_t)o->spec->memory_bytes : SIZE_MAX / 2;
    if (o->len > most || n > most - o->len) {
        fbx_too_large(o, "");
        return NULL;
    }
    if (o->cap - o->len < n) {
        size_t cap = o->cap ? o->cap : 65536;
        while (cap - o->len < n) cap = cap > most / 2 ? most : cap * 2;
        uint8_t *data = realloc(o->data, cap);
        if (!data) {
            fbx_end(o, "needs more memory than there is");
            return NULL;
        }
        o->data = data;
        o->cap = cap;
    }
    uint8_t *at = o->data + o->len;
    o->len += n;
    return at;
}

static void put(Out *o, const void *from, size_t n) {
    uint8_t *at = n ? room(o, n) : NULL;
    if (at) memcpy(at, from, n);
}
static void put_u32(Out *o, size_t v) { uint32_t n = (uint32_t)v; put(o, &n, 4); }
static void put_i32(Out *o, int32_t v) { put(o, &v, 4); }
static void put_str(Out *o, ufbx_string s) { put_u32(o, s.length); put(o, s.data, s.length); }

/* Without a minus before a zero, so that equal corners have equal bytes */
static float number(ufbx_real v) { return (float)v + 0.0f; }
static void put_f32(Out *o, ufbx_real v) {
    float f = number(v);
    if (!isfinite(f)) fbx_end(o, "holds a value that is no number");
    put(o, &f, 4);
}
static void put_vec3(Out *o, ufbx_vec3 v) { put_f32(o, v.x); put_f32(o, v.y); put_f32(o, v.z); }
static void put_quat(Out *o, ufbx_quat q) { put_f32(o, q.x); put_f32(o, q.y); put_f32(o, q.z); put_f32(o, q.w); }
/* By columns, with the last row 0 0 0 1 */
static void put_matrix(Out *o, const ufbx_matrix *m) {
    for (size_t c = 0; c < 4; c++) { put_vec3(o, m->cols[c]); put_f32(o, c == 3 ? 1.0 : 0.0); }
}

/* A count that is known only afterwards */
static size_t put_later(Out *o) { size_t at = o->len; put_u32(o, 0); return at; }
static void set_later(Out *o, size_t at, size_t v) {
    uint32_t n = (uint32_t)v;
    if (!o->why[0]) memcpy(o->data + at, &n, 4);
}

/* ---- The time it may take ---- */

static double now(void) {
    struct timespec t;
    timespec_get(&t, TIME_UTC);
    return (double)t.tv_sec + (double)t.tv_nsec * 1e-9;
}
static bool in_time(Out *o) {
    if (now() > o->until) fbx_too_slow(o, "");
    return !o->why[0];
}
static ufbx_progress_result progress(void *user, const ufbx_progress *p) {
    (void)p;
    return now() > ((const Out *)user)->until ? UFBX_PROGRESS_CANCEL : UFBX_PROGRESS_CONTINUE;
}

/* ---- Warnings ---- */

static const char *named(ufbx_string s) { return s.length ? s.data : "one without a name"; }

/* One sentence for all that have the same trouble. It names the first of them. */
typedef struct Trouble { const char *name; size_t count; } Trouble;
static void troubled(Trouble *t, const char *name) { if (!t->count++) t->name = name; }

static void say(Out *o, uint32_t *count, const Trouble *t, const char *what, const char *advice) {
    if (!t->count) return;
    char text[512], more[40] = "";
    if (t->count > 1) snprintf(more, sizeof(more), " and %zu more", t->count - 1);
    snprintf(text, sizeof(text), "%s: %.160s%s%s%s", what, t->name, more, advice[0] ? ". " : "", advice);
    put_str(o, (ufbx_string){ text, strlen(text) });
    (*count)++;
}

static const char *mesh_name(const ufbx_mesh *m) { return named(m->name.length || !m->instances.count ? m->name : m->instances.data[0]->name); }

static bool bends_by_dual_quaternions(const ufbx_skin_deformer *skin) {
    if (skin->skinning_method == UFBX_SKINNING_METHOD_DUAL_QUATERNION) return true;
    if (skin->skinning_method != UFBX_SKINNING_METHOD_BLENDED_DQ_LINEAR) return false;
    for (size_t i = 0; i < skin->dq_weights.count; i++) if (skin->dq_weights.data[i] > 0.0) return true;
    return false;
}

static void put_warnings(Out *o, const ufbx_scene *s) {
    uint32_t count = 0;
    size_t at = put_later(o);
    Trouble found[UFBX_WARNING_TYPE_COUNT] = { 0 };
    const char *what[UFBX_WARNING_TYPE_COUNT] = { 0 };
    for (size_t i = 0; i < s->metadata.warnings.count; i++) {
        const ufbx_warning *w = &s->metadata.warnings.data[i];
        if ((size_t)w->type >= UFBX_WARNING_TYPE_COUNT) continue;
        what[w->type] = w->description.data;
        troubled(&found[w->type], w->element_id < s->elements.count ? named(s->elements.data[w->element_id]->name) : "the file");
    }
    for (size_t i = 0; i < UFBX_WARNING_TYPE_COUNT; i++) if (what[i]) say(o, &count, &found[i], what[i], "");

    static const struct { ufbx_element_type type; const char *what, *advice; } LEFT[] = {
        { UFBX_ELEMENT_NURBS_SURFACE, "A NURBS surface is not read", "Turn it into polygons before the export" },
        { UFBX_ELEMENT_NURBS_TRIM_SURFACE, "A trimmed NURBS surface is not read", "Turn it into polygons before the export" },
        { UFBX_ELEMENT_PROCEDURAL_GEOMETRY, "A procedural shape is not read", "Turn it into polygons before the export" },
        { UFBX_ELEMENT_NURBS_CURVE, "A curve is not read", "" },
        { UFBX_ELEMENT_LINE_CURVE, "A line is not read", "" },
        { UFBX_ELEMENT_CACHE_DEFORMER, "A point cache is not read, so its mesh stands still", "Bake it into bones or shapes before the export" },
        { UFBX_ELEMENT_LIGHT, "A lamp is not read", "Lamps belong to the scene" },
        { UFBX_ELEMENT_CAMERA, "A camera is not read", "Cameras belong to the scene" },
    };
    for (size_t i = 0; i < sizeof(LEFT) / sizeof(LEFT[0]); i++) {
        const ufbx_element_list *of = &s->elements_by_type[LEFT[i].type];
        Trouble t = { of->count ? named(of->data[0]->name) : "", of->count };
        say(o, &count, &t, LEFT[i].what, LEFT[i].advice);
    }
    Trouble bound = { 0 }, hidden = { 0 }, skins = { 0 }, dual = { 0 }, cage = { 0 }, uvs = { 0 }, colors = { 0 };
    for (size_t i = 0; i < s->constraints.count; i++) if (s->constraints.data[i]->active) troubled(&bound, named(s->constraints.data[i]->name));
    for (size_t i = 0; i < s->nodes.count; i++) if (s->nodes.data[i]->mesh && !s->nodes.data[i]->visible) troubled(&hidden, named(s->nodes.data[i]->name));
    for (size_t i = 0; i < s->meshes.count; i++) {
        const ufbx_mesh *m = s->meshes.data[i];
        if (m->skin_deformers.count > 1) troubled(&skins, mesh_name(m));
        if (m->skin_deformers.count && bends_by_dual_quaternions(m->skin_deformers.data[0])) troubled(&dual, mesh_name(m));
        if (m->subdivision_display_mode >= UFBX_SUBDIVISION_DISPLAY_HULL_AND_SMOOTH && m->subdivision_preview_levels > 0) troubled(&cage, mesh_name(m));
        if (m->uv_sets.count > 2) troubled(&uvs, mesh_name(m));
        if (m->color_sets.count > 1) troubled(&colors, mesh_name(m));
    }
    say(o, &count, &bound, "A constraint is not followed", "Bake its movement into keys before the export");
    say(o, &count, &hidden, "Hidden in the file, and it comes in all the same", "Leave it out with settings.excludeNodes");
    say(o, &count, &skins, "Only the first of several skins is read", "");
    say(o, &count, &dual, "Dual quaternion skinning is bent linearly, which narrows a joint that turns about its length", "");
    say(o, &count, &cage, "The file holds only the coarse cage of a mesh that its program shows smoothed", "Apply the smoothing before the export");
    say(o, &count, &uvs, "Only the first two UV sets are read", "");
    say(o, &count, &colors, "Only the first set of vertex colors is read", "");
    set_later(o, at, count);
}

/* ---- Pictures and materials ---- */

static void put_pictures(Out *o, const ufbx_scene *s) {
    put_u32(o, s->texture_files.count);
    for (size_t i = 0; i < s->texture_files.count; i++) {
        const ufbx_texture_file *f = &s->texture_files.data[i];
        put_str(o, f->relative_filename);
        put_str(o, f->absolute_filename);
        put_u32(o, f->content.size);
        put(o, f->content.data, f->content.size);
    }
    put_u32(o, s->textures.count);
    for (size_t i = 0; i < s->textures.count; i++) {
        const ufbx_texture *t = s->textures.data[i];
        /* The pictures that it is made of, the lowest first */
        put_u32(o, t->file_textures.count);
        for (size_t k = 0; k < t->file_textures.count; k++) {
            const ufbx_texture *f = t->file_textures.data[k];
            put_i32(o, f->has_file ? (int32_t)f->file_index : -1);
        }
        put_str(o, t->name);
        const ufbx_texture *at = t->file_textures.count ? t->file_textures.data[0] : t;
        put_str(o, at->uv_set);
        put_matrix(o, &at->texture_to_uv);
    }
}

typedef struct Value { const char *name; size_t at; } Value;
#define PBR(what) { #what, offsetof(ufbx_material, pbr) + offsetof(ufbx_material_pbr_maps, what) }
#define OLD(what) { "fbx_" #what, offsetof(ufbx_material, fbx) + offsetof(ufbx_material_fbx_maps, what) }

static const Value VALUES[] = {
    PBR(base_factor), PBR(base_color), PBR(roughness), PBR(metalness), PBR(glossiness), PBR(specular_factor), PBR(specular_ior),
    PBR(specular_anisotropy), PBR(specular_rotation), PBR(transmission_factor), PBR(sheen_factor), PBR(sheen_color),
    PBR(sheen_roughness), PBR(coat_factor), PBR(coat_roughness), PBR(emission_factor), PBR(emission_color), PBR(opacity),
    PBR(normal_map), PBR(displacement_map), PBR(ambient_occlusion),
    OLD(specular_exponent), OLD(reflection_factor), OLD(reflection_color), OLD(transparency_factor), OLD(transparency_color),
    OLD(ambient_factor), OLD(ambient_color), OLD(normal_map), OLD(bump), OLD(displacement),
};

static void put_value(Out *o, size_t *count, const char *name, const ufbx_material_map *v) {
    bool shows = v->texture && v->texture_enabled;
    if ((!v->has_value && !v->texture) || v->feature_disabled) return;
    put_str(o, (ufbx_string){ name, strlen(name) });
    /* 1 a value, 2 a picture that is switched on */
    put_u32(o, (v->has_value ? 1u : 0u) | (shows ? 2u : 0u));
    put_f32(o, v->value_vec4.x); put_f32(o, v->value_vec4.y); put_f32(o, v->value_vec4.z); put_f32(o, v->value_vec4.w);
    put_i32(o, v->texture ? (int32_t)v->texture->typed_id : -1);
    (*count)++;
}

static void put_materials(Out *o, const ufbx_scene *s) {
    /* Blender writes a roughness where the format has a shininess, and metal where it has a reflection */
    bool blender = s->metadata.exporter == UFBX_EXPORTER_BLENDER_BINARY || s->metadata.exporter == UFBX_EXPORTER_BLENDER_ASCII;
    put_u32(o, s->materials.count);
    for (size_t i = 0; i < s->materials.count; i++) {
        const ufbx_material *m = s->materials.data[i];
        put_str(o, m->name);
        /* 1 a physical surface, 2 seen from both sides, 4 without light, 8 written by Blender */
        put_u32(o, (m->features.pbr.enabled ? 1u : 0u) | (m->features.double_sided.enabled ? 2u : 0u)
            | (m->features.unlit.enabled ? 4u : 0u) | (blender ? 8u : 0u));
        size_t at = put_later(o), count = 0;
        for (size_t k = 0; k < sizeof(VALUES) / sizeof(VALUES[0]); k++) {
            put_value(o, &count, VALUES[k].name, (const ufbx_material_map *)((const char *)m + VALUES[k].at));
        }
        const ufbx_prop *opacity = ufbx_find_prop(&m->props, "Opacity");
        if (opacity) {
            ufbx_material_map v = { .value_vec4 = { .x = opacity->value_real }, .has_value = true };
            put_value(o, &count, "fbx_opacity", &v);
        }
        set_later(o, at, count);
        put_u32(o, m->textures.count);
        for (size_t k = 0; k < m->textures.count; k++) {
            put_str(o, m->textures.data[k].material_prop);
            put_u32(o, m->textures.data[k].texture->typed_id);
        }
    }
}

/* ---- Nodes and meshes ---- */

/* The root of the file has no name and stands still, so that the others are counted from the one after it. */
static int32_t node_of(const ufbx_node *n) { return n && !n->is_root ? (int32_t)n->typed_id - 1 : -1; }

static void put_nodes(Out *o, const ufbx_scene *s) {
    put_u32(o, s->nodes.count - 1);
    for (size_t i = 1; i < s->nodes.count; i++) {
        const ufbx_node *n = s->nodes.data[i];
        if (n->is_scale_helper && n->parent) {
            char name[256];
            snprintf(name, sizeof(name), "%s_scale", n->parent->name.data);
            put_str(o, (ufbx_string){ name, strlen(name) });
        } else put_str(o, n->name);
        put_i32(o, node_of(n->parent));
        put_vec3(o, n->local_transform.translation);
        put_quat(o, n->local_transform.rotation);
        put_vec3(o, n->local_transform.scale);
        put_matrix(o, &n->geometry_to_node);
        put_i32(o, n->mesh ? (int32_t)n->mesh->typed_id : -1);
        put_u32(o, n->materials.count);
        for (size_t k = 0; k < n->materials.count; k++) put_i32(o, n->materials.data[k] ? (int32_t)n->materials.data[k]->typed_id : -1);
    }
}

/* One corner of a triangle. Corners that are the same in all of this become one vertex. */
typedef struct Corner {
    uint32_t vertex;
    float position[3], normal[3], uv[2], uv1[2];
    uint8_t color[4];
} Corner;
_Static_assert(sizeof(Corner) == 48, "a corner has no gaps, as it is compared by its bytes");

static uint8_t shade(ufbx_real v) { return (uint8_t)((v > 0.0 ? (v < 1.0 ? v : 1.0) : 0.0) * 255.0 + 0.5); }

static void corner_uv(float to[2], const ufbx_mesh *m, size_t set, uint32_t i) {
    if (set >= m->uv_sets.count || !m->uv_sets.data[set].vertex_uv.exists) return;
    ufbx_vec2 uv = ufbx_get_vertex_vec2(&m->uv_sets.data[set].vertex_uv, i);
    float u = number(uv.x), v = number(1.0 - uv.y);
    to[0] = isfinite(u) ? u : 0.0f;
    to[1] = isfinite(v) ? v : 0.0f;
}

static void put_geometry(Out *o, const ufbx_mesh *m, const char *name) {
    size_t most = m->num_triangles * 3, used = 0;
    if (m->max_face_triangles > FBX_FACE_TRIANGLES) {
        fbx_end(o, "has a polygon of %zu corners in \"%s\", and %u is the most", m->max_face_triangles + 2, name, FBX_FACE_TRIANGLES + 2);
        return;
    }
    size_t face_room = m->max_face_triangles * 3 + 3;
    Corner *corners = calloc(most + 1, sizeof(Corner));
    uint32_t *indices = malloc((most + 1) * sizeof(uint32_t)), *slots = malloc((m->num_triangles + 1) * sizeof(uint32_t));
    uint32_t *face_indices = malloc(face_room * sizeof(uint32_t));
    if (!corners || !indices || !slots || !face_indices) fbx_end(o, "needs more memory than there is");
    for (size_t f = 0; f < m->faces.count && !o->why[0]; f++) {
        ufbx_face face = m->faces.data[f];
        if (face.num_indices < 3 || (f < m->face_hole.count && m->face_hole.data[f])) continue;
        if ((f & 1023) == 0 && !in_time(o)) break;
        uint32_t triangles = ufbx_triangulate_face(face_indices, face_room, m, face);
        for (uint32_t t = 0; t < triangles; t++) slots[used / 3 + t] = f < m->face_material.count ? m->face_material.data[f] : 0;
        for (uint32_t k = 0; k < triangles * 3; k++) {
            uint32_t i = face_indices[k];
            Corner *c = &corners[used++];
            c->vertex = m->vertex_indices.data[i];
            ufbx_vec3 p = ufbx_get_vertex_vec3(&m->vertex_position, i);
            c->position[0] = number(p.x); c->position[1] = number(p.y); c->position[2] = number(p.z);
            if (!isfinite(c->position[0]) || !isfinite(c->position[1]) || !isfinite(c->position[2])) fbx_end(o, "has a point in \"%s\" that is no number", name);
            if (m->vertex_normal.exists) {
                ufbx_vec3 n = ufbx_get_vertex_vec3(&m->vertex_normal, i);
                float x = number(n.x), y = number(n.y), z = number(n.z);
                if (isfinite(x) && isfinite(y) && isfinite(z)) { c->normal[0] = x; c->normal[1] = y; c->normal[2] = z; }
            }
            corner_uv(c->uv, m, 0, i);
            corner_uv(c->uv1, m, 1, i);
            if (m->vertex_color.exists) {
                ufbx_vec4 v = ufbx_get_vertex_vec4(&m->vertex_color, i);
                c->color[0] = shade(v.x); c->color[1] = shade(v.y); c->color[2] = shade(v.z); c->color[3] = shade(v.w);
            }
        }
    }
    size_t count = 0;
    if (used && !o->why[0]) {
        ufbx_vertex_stream stream = { corners, used, sizeof(Corner) };
        ufbx_error error = { 0 };
        count = ufbx_generate_indices(&stream, 1, indices, used, NULL, &error);
        if (error.type != UFBX_ERROR_NONE) fbx_end(o, "needs more memory than there is");
    }
    bool second = m->uv_sets.count > 1;
    /* 1 the normals were made here, 2 UV, 4 a second set of UV, 8 colors */
    put_u32(o, (m->generated_normals ? 1u : 0u) | (m->vertex_uv.exists ? 2u : 0u) | (second ? 4u : 0u) | (m->vertex_color.exists ? 8u : 0u));
    put_u32(o, count);
    uint8_t *to = room(o, count * sizeof(Corner));
    /* Each kind for itself, in the order of the vertices */
    static const struct { size_t at, size; } KINDS[] = {
        { offsetof(Corner, vertex), 4 }, { offsetof(Corner, position), 12 }, { offsetof(Corner, normal), 12 },
        { offsetof(Corner, uv), 8 }, { offsetof(Corner, uv1), 8 }, { offsetof(Corner, color), 4 },
    };
    for (size_t k = 0; to && k < sizeof(KINDS) / sizeof(KINDS[0]); k++) {
        for (size_t i = 0; i < count; i++, to += KINDS[k].size) memcpy(to, (const char *)&corners[i] + KINDS[k].at, KINDS[k].size);
    }
    put_u32(o, used / 3);
    put(o, indices, used * 4);
    put(o, slots, used / 3 * 4);
    free(corners); free(indices); free(slots); free(face_indices);
}

static void put_skin(Out *o, const ufbx_mesh *m) {
    const ufbx_skin_deformer *skin = m->skin_deformers.count ? m->skin_deformers.data[0] : NULL;
    put_u32(o, skin ? skin->clusters.count : 0);
    if (!skin || !skin->clusters.count) return;
    for (size_t i = 0; i < skin->clusters.count; i++) {
        put_i32(o, node_of(skin->clusters.data[i]->bone_node));
        put_matrix(o, &skin->clusters.data[i]->geometry_to_bone);
    }
    put_u32(o, m->num_vertices);
    for (size_t v = 0; v < m->num_vertices; v++) {
        ufbx_skin_vertex of = v < skin->vertices.count ? skin->vertices.data[v] : (ufbx_skin_vertex){ 0 };
        /* They come with the heaviest first, and a vertex keeps four */
        size_t at = put_later(o), n = 0;
        for (uint32_t k = 0; k < of.num_weights && n < 4; k++) {
            const ufbx_skin_weight *w = &skin->weights.data[of.weight_begin + k];
            if (w->cluster_index >= skin->clusters.count || node_of(skin->clusters.data[w->cluster_index]->bone_node) < 0) continue;
            put_u32(o, w->cluster_index);
            put_f32(o, w->weight);
            n++;
        }
        set_later(o, at, n);
    }
}

static void put_shapes(Out *o, const ufbx_mesh *m) {
    size_t at = put_later(o), count = 0;
    for (size_t d = 0; d < m->blend_deformers.count; d++) {
        const ufbx_blend_channel_list channels = m->blend_deformers.data[d]->channels;
        for (size_t c = 0; c < channels.count && in_time(o); c++) {
            const ufbx_blend_channel *channel = channels.data[c];
            if (!channel->keyframes.count) continue;
            count++;
            put_str(o, channel->name);
            put_u32(o, channel->typed_id);
            put_f32(o, channel->weight);
            put_u32(o, channel->keyframes.count);
            for (size_t k = 0; k < channel->keyframes.count; k++) {
                const ufbx_blend_keyframe *key = &channel->keyframes.data[k];
                const ufbx_blend_shape *s = key->shape;
                put_str(o, s->name);
                put_f32(o, key->target_weight);
                size_t n = s->num_offsets, kept = 0;
                bool normals = s->normal_offsets.count == n && n > 0;
                put_u32(o, normals);
                size_t rows = put_later(o);
                for (size_t i = 0; i < n; i++) {
                    if (s->offset_vertices.data[i] >= m->num_vertices) continue;
                    ufbx_real w = i < s->offset_weights.count ? s->offset_weights.data[i] : 1.0;
                    ufbx_vec3 p = s->position_offsets.data[i], q = normals ? s->normal_offsets.data[i] : (ufbx_vec3){ 0 };
                    put_u32(o, s->offset_vertices.data[i]);
                    put_f32(o, p.x * w); put_f32(o, p.y * w); put_f32(o, p.z * w);
                    put_f32(o, q.x * w); put_f32(o, q.y * w); put_f32(o, q.z * w);
                    kept++;
                }
                set_later(o, rows, kept);
            }
        }
    }
    set_later(o, at, count);
}

static void put_meshes(Out *o, const ufbx_scene *s) {
    put_u32(o, s->meshes.count);
    for (size_t i = 0; i < s->meshes.count && in_time(o); i++) {
        const ufbx_mesh *m = s->meshes.data[i];
        put_str(o, m->name);
        put_u32(o, m->uv_sets.count);
        for (size_t k = 0; k < m->uv_sets.count; k++) put_str(o, m->uv_sets.data[k].name);
        put_geometry(o, m, mesh_name(m));
        put_skin(o, m);
        put_shapes(o, m);
    }
}

/* What the library says, as the rest of a sentence that begins with the name of the file. */
static void refuse(Out *o, const ufbx_error *e, const char *first) {
    const char *more = e->info_length ? ": " : "";
    switch (e->type) {
    case UFBX_ERROR_MEMORY_LIMIT:
        fbx_too_large(o, first); break;
    case UFBX_ERROR_OUT_OF_MEMORY: fbx_end(o, "%sneeds more memory than there is", first); break;
    case UFBX_ERROR_CANCELLED: fbx_too_slow(o, first); break;
    case UFBX_ERROR_TRUNCATED_FILE: case UFBX_ERROR_EMPTY_FILE: fbx_end(o, "%sends too early. It was not saved or copied whole", first); break;
    case UFBX_ERROR_UNKNOWN:
        if (strcmp(e->description.data, "Not an FBX file") == 0) fbx_end(o, "%sis no FBX file", first);
        else fbx_end(o, "%sis damaged, or leaves out what FBX needs. Save it again as FBX 2014 or newer, or as GLB", first);
        break;
    case UFBX_ERROR_NODE_DEPTH_LIMIT: fbx_end(o, "%shas more than %u nodes below each other", first, FBX_DEPTH); break;
    case UFBX_ERROR_UNSUPPORTED_VERSION: case UFBX_ERROR_UNRECOGNIZED_FILE_FORMAT:
        fbx_end(o, "%sis in a form of FBX that cannot be read%s%s. Save it again as FBX 2014 or newer", first, more, e->info); break;
    default: fbx_end(o, "%sis damaged: %s%s%s", first, e->description.data, more, e->info); break;
    }
}

/* ---- Movement ---- */

static ufbx_allocator_opts memory(uint64_t most) {
    return (ufbx_allocator_opts){ .memory_limit = (size_t)(most < SIZE_MAX ? most : SIZE_MAX) };
}

/* Keys so close that they fall on one time become one, the later of them */
#define PUT_KEYS(list, write) do { \
    size_t at_ = put_later(o), written_ = 0; \
    for (size_t k_ = 0; k_ < (list).count; k_++) { \
        float t_ = (float)((list).data[k_].time > 0.0 ? (list).data[k_].time : 0.0); \
        if (k_ + 1 < (list).count && (float)(list).data[k_ + 1].time <= t_) continue; \
        put(o, &t_, 4); \
        write(o, (list).data[k_].value); \
        written_++; \
    } \
    set_later(o, at_, written_); \
    *keys += written_; \
} while (0)

static void put_track(Out *o, int32_t node, uint32_t path) { put_i32(o, node); put_u32(o, path); }
static void put_x(Out *o, ufbx_vec3 v) { put_f32(o, v.x); }

/* Whether a layer counts. One that is switched off does not, and when some are to play alone only those do. */
static bool counts(const ufbx_anim_layer *l, bool alone) {
    return alone ? ufbx_find_bool(&l->props, "Solo", false) : !ufbx_find_bool(&l->props, "Mute", false);
}

/* The movement of a clip without the layers that do not count, or NULL when all do. The library knows neither switch. */
static ufbx_anim *of_layers(const ufbx_anim_stack *stack, const PeFbxSpec *spec, ufbx_error *error) {
    bool alone = false;
    size_t n = stack->layers.count, kept = 0;
    for (size_t i = 0; i < n; i++) alone = alone || ufbx_find_bool(&stack->layers.data[i]->props, "Solo", false);
    for (size_t i = 0; i < n; i++) kept += counts(stack->layers.data[i], alone);
    if (kept == n) return NULL;
    uint32_t *ids = malloc((kept + 1) * sizeof(uint32_t));
    if (!ids) return NULL;
    size_t at = 0;
    for (size_t i = 0; i < n; i++) if (counts(stack->layers.data[i], alone)) ids[at++] = stack->layers.data[i]->typed_id;
    ufbx_anim_opts opts = { 0 };
    opts.layer_ids.data = ids;
    opts.layer_ids.count = kept;
    opts.result_allocator = memory(spec->memory_bytes);
    ufbx_anim *anim = ufbx_create_anim(stack->element.scene, &opts, error);
    free(ids);
    if (anim) { anim->time_begin = stack->time_begin; anim->time_end = stack->time_end; }
    return anim;
}

static void put_clip(Out *o, const ufbx_scene *s, const ufbx_anim_stack *stack, const PeFbxSpec *spec, size_t *keys) {
    /* Sampled as often as the file's own frames, so that a fast blow keeps its shape */
    double rate = s->settings.frames_per_second;
    rate = rate >= 30.0 ? (rate <= 120.0 ? rate : 120.0) : 30.0;
    ufbx_bake_opts opts = { 0 };
    opts.temp_allocator = memory(spec->memory_bytes);
    opts.result_allocator = memory(spec->memory_bytes);
    opts.trim_start_time = true;
    opts.resample_rate = rate;
    opts.maximum_sample_rate = rate;
    opts.max_keyframe_segments = 4096;
    opts.key_reduction_enabled = true;
    opts.key_reduction_rotation = true;
    opts.key_reduction_threshold = 0.00005;
    opts.key_reduction_passes = 3;
    ufbx_error error = { 0 };
    ufbx_anim *some = of_layers(stack, spec, &error);
    ufbx_baked_anim *baked = error.type == UFBX_ERROR_NONE ? ufbx_bake_anim(s, some ? some : stack->anim, &opts, &error) : NULL;
    ufbx_free_anim(some);
    if (!baked) {
        char first[300];
        snprintf(first, sizeof(first), "has a clip \"%.200s\", which ", named(stack->name));
        refuse(o, &error, first);
        return;
    }
    put_str(o, stack->name);
    put_f32(o, baked->playback_duration > 0.0 ? baked->playback_duration : 0.0);
    size_t at = put_later(o), tracks = 0;
    for (size_t i = 0; i < baked->nodes.count; i++) {
        const ufbx_baked_node *n = &baked->nodes.data[i];
        if (n->typed_id == 0 || n->typed_id >= s->nodes.count) continue;
        int32_t node = (int32_t)n->typed_id - 1;
        put_track(o, node, 0); PUT_KEYS(n->translation_keys, put_vec3);
        put_track(o, node, 1); PUT_KEYS(n->rotation_keys, put_quat);
        put_track(o, node, 2); PUT_KEYS(n->scale_keys, put_vec3);
        tracks += 3;
    }
    set_later(o, at, tracks);
    at = put_later(o), tracks = 0;
    for (size_t i = 0; i < baked->elements.count; i++) {
        const ufbx_baked_element *e = &baked->elements.data[i];
        const ufbx_element *of = e->element_id < s->elements.count ? s->elements.data[e->element_id] : NULL;
        if (!of || of->type != UFBX_ELEMENT_BLEND_CHANNEL) continue;
        for (size_t k = 0; k < e->props.count; k++) {
            if (strcmp(e->props.data[k].name.data, "DeformPercent") != 0) continue;
            put_u32(o, of->typed_id);
            PUT_KEYS(e->props.data[k].keys, put_x);
            tracks++;
        }
    }
    set_later(o, at, tracks);
    ufbx_free_baked_anim(baked);
    if (*keys > spec->most_keys) fbx_end(o, "has more than %u keys in its clips. Leave some out of the export, or make it in parts", spec->most_keys);
}

/* ---- The file ---- */

static void put_scene(Out *o, const ufbx_scene *s, const PeFbxSpec *spec) {
    put(o, "PFBX", 4);
    put_u32(o, PE_FBX_BLOCK);
    put_warnings(o, s);
    put_pictures(o, s);
    put_materials(o, s);
    put_nodes(o, s);
    put_meshes(o, s);
    put_u32(o, s->anim_stacks.count);
    size_t keys = 0;
    for (size_t i = 0; i < s->anim_stacks.count && in_time(o); i++) put_clip(o, s, s->anim_stacks.data[i], spec, &keys);
}

void pe_codec_fbx_read(const uint8_t *data_ptr, uint64_t data_len, const PeFbxSpec *spec, PeFbxResult *out) {
    if (!out) return;
    memset(out, 0, sizeof(*out));
    if (!data_ptr || !spec || data_len > SIZE_MAX) {
        out->status = PE_CODEC_ERR_INVALID_ARG;
        return;
    }
    Out o = { 0 };
    o.file = (size_t)data_len;
    o.spec = spec;
    o.until = now() + spec->seconds;
    ufbx_load_opts opts = { 0 };
    opts.temp_allocator = memory(spec->memory_bytes);
    opts.result_allocator = memory(spec->memory_bytes);
    opts.file_format = UFBX_FILE_FORMAT_FBX;
    opts.load_external_files = false;
    opts.ignore_missing_external_files = true;
    opts.clean_skin_weights = true;
    opts.use_blender_pbr_material = true;
    opts.generate_missing_normals = true;
    opts.normalize_normals = true;
    opts.node_depth_limit = FBX_DEPTH;
    /* Metres with Y up, in the points and the nodes themselves, so that no bone carries a scale of 0.01 */
    opts.target_axes = ufbx_axes_right_handed_y_up;
    opts.target_unit_meters = 1.0;
    opts.space_conversion = UFBX_SPACE_CONVERSION_MODIFY_GEOMETRY;
    /* A bone that does not take on the scale of the one above it gets the opposite scale, or a node between them */
    opts.inherit_mode_handling = UFBX_INHERIT_MODE_HANDLING_COMPENSATE;
    opts.progress_cb = (ufbx_progress_cb){ progress, &o };
    ufbx_error error = { 0 };
    ufbx_scene *scene = ufbx_load_memory(data_ptr, (size_t)data_len, &opts, &error);
    if (scene) {
        put_scene(&o, scene, spec);
        ufbx_free_scene(scene);
    } else refuse(&o, &error, "");
    if (o.why[0]) {
        /* The block is the sentence then */
        size_t n = strlen(o.why);
        free(o.data);
        o.data = malloc(n);
        if (!o.data) { out->status = PE_CODEC_ERR_IO; return; }
        memcpy(o.data, o.why, n);
        o.len = n;
    }
    out->block = (uint64_t)(uintptr_t)o.data;
    out->block_len = o.len;
    out->status = o.why[0] ? PE_CODEC_ERR_CORRUPT_DATA : PE_CODEC_OK;
}

/* Copies the block out and frees it. */
int32_t pe_codec_fbx_take(uint64_t block, uint64_t block_len, uint8_t *dst_ptr, uint64_t dst_len) {
    if (!block) return PE_CODEC_ERR_INVALID_ARG;
    bool fits = block_len == 0 || (dst_ptr && dst_len >= block_len);
    if (fits && block_len) memcpy(dst_ptr, (const void *)(uintptr_t)block, (size_t)block_len);
    free((void *)(uintptr_t)block);
    return fits ? PE_CODEC_OK : PE_CODEC_ERR_DST_TOO_SMALL;
}
