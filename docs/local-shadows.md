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

## Inspect the result

Open a [development session](live.md) and query `renderer.localShadows`. Each assignment identifies its light, face, matrix layer, range, world-space texel size at one metre, score, validity and age. Faces 0 through 5 look along +X, −X, +Y, −Y, +Z and −Z. A cone uses 0 along its own axis. Check `requests`, `updated`, `cached`, `fallback` and `updateBudget` as well as depth bytes. An optional timestamp includes its own frame number. A missing measurement has an explanation.

```sh
python3 scripts/author.py tests/fixtures/shadows.psy --out target/shadow-study --browser
node tests/shadows.mjs target/shadow-study
```

The test measures linear light at the center of the panel. The moving mesh has `gi: false`, so the transport hierarchy cannot supply its silhouette. It also measures allocation overflow and moves the source. Use a fresh output directory on each run.

## Limits

An angled bias and bilinear depth comparison reduce acne. Fine contacts can detach, sub-texel details can be lost and point-light face seams can be visible. A large scene or a rapidly moving light can leave some receivers on proxies. The priority system has no guarantee of eventual assignment for every requested view. The shadow mesh follows the normal caster distance and material rules. Animated formations and wind-driven scenery can conservatively invalidate multiple views. Camera experiments that replace the light list or inject extra proxy geometry bypass cached visibility for that frame.
