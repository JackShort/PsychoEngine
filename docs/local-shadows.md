# Shadows from local lights

Use `Light.shadow` to select a visibility method in a scene edit or project program. Omitting the field selects `"proxy"`, the same occlusion hierarchy used by indirect lighting. Choose `"map"` when a source casts a recognizable silhouette, especially from an animated character, an opening or alpha-tested foliage. Use `"none"` for an unshadowed fill.

```js
entity("window", [2, 3, 1], {
  Driver: {},
  Light: {
    shadow: "map", color: "#ffdeb4", lumens: 390, radius: 7,
    spot: {direction: [-2, -3, -1], inner: 21, outer: 35}
  }
})
```

The [complete project](../tests/fixtures/shadows.psy) uses the `scene` helper, a small game program, a moving caster and both kinds of light. A spot uses one perspective view. A point light can use six. The direct surface and participating medium shaders compare receiver depth to the same cached depth images. Diffuse bounce and reflection-probe transport retain the proxy hierarchy. The selection is part of project data and its build identity. It stays out of script observations and driven state hashes.

| Profile | Depth array maximum | Views refreshed per frame | Depth storage maximum |
|---|---:|---:|---:|
| Standard | 12 × 256 × 256 | 3 | 3 MiB |
| Compact | 6 × 128 × 128 | 2 | 384 KiB |

The renderer ranks views by projected coverage, source power, orientation and previous selection. It reserves layers for the highest ranked views. Reuse requires the same projection and relevant caster data. For example, changing color alone leaves an assigned depth map valid. Moving the source can require new views. An invalid or unallocated view uses proxy visibility immediately. A stale depth image cannot keep a dark patch on a wall once the caster has moved.

## Rotated supports and thin panels

The default proxy path first tests axis-aligned bounds. For an opaque rigid piece at least 90 cm long with a longest dimension at least twice its shortest, the renderer can perform a second test against the six transformed faces of its local box. The normals account for reflection, nonuniform scale and shear. This keeps an inclined support from casting a large rectangle through empty space. Mapped lights falling back to proxies, shared plugin lighting, irradiance rays, probe relocation and reflections use the same representation.

When at least 16 dynamic leaves need a plane test, the renderer evaluates eight spatial bins along each axis before partitioning the hierarchy. It favors splits with less projected surface area and falls back to the median for groups with fewer than four leaves or no useful split. Rays skip a whole group on a miss. A ray reaching a rotated leaf first tests its world bounds, then clips against the transformed planes. The same occluder data feeds indirect probes and the [public lighting functions](extension-gpu.md#read-scene-lighting).

Each qualifying leaf may use one spare 48-byte row in the existing 8,192-row hierarchy allocation. Ordinary nodes take priority. Compare `geometry.visuals.orientedCandidates` with `lighting.orientedLeaves` and `lighting.orientedFallbacks`. Under pressure, the remaining leaves still provide their original world bounds. Skinned, masked, blended and deformed shapes continue through the existing proxy paths. Individual boxes approximate the original surface. Choose a depth map when the silhouette inside a box is important.

```sh
python3 scripts/author.py tests/fixtures/beam.psy --out target/tilted-support
node tests/beam.mjs target/tilted-support
```

The fixture compares an inclined beam with a clear light path, a distant control, a real obstruction and a return to the first pose. It samples the direct term in both graphics profiles.

## Inspect the result

Open a [development session](live.md) and query `renderer.localShadows`. Each assignment identifies its light, face, matrix layer, range, world-space texel size at one metre, score, validity and age. Faces 0 through 5 look along +X, −X, +Y, −Y, +Z and −Z. A cone uses 0 along its own axis. Check `requests`, `updated`, `cached`, `fallback` and `updateBudget` as well as depth bytes. An optional timestamp includes its own frame number. A missing measurement has an explanation.

```sh
python3 scripts/author.py tests/fixtures/shadows.psy --out target/shadow-study --browser
node tests/shadows.mjs target/shadow-study
```

The test measures linear light at the center of the panel. The moving mesh has `gi: false`, so the transport hierarchy cannot supply its silhouette. It also measures allocation overflow and moves the source. Use a fresh output directory on each run.

## Limits

An angled bias and bilinear depth comparison reduce acne. Fine contacts can detach, sub-texel details can be lost and point-light face seams can be visible. A large scene or a rapidly moving light can leave some receivers on proxies. The priority system has no guarantee of eventual assignment for every requested view. The shadow mesh follows the normal caster distance and material rules. Animated formations and wind-driven scenery can conservatively invalidate multiple views. Camera experiments that replace the light list or inject extra proxy geometry bypass cached visibility for that frame.
