# Baked light

`scene.bake` follows the light of a level once with the path tracer. What arrives at fixed surfaces is kept as an asset, and every build lays it into that level. The game samples it and traces nothing. A game without a bake holds nothing of this.

- Baked: bounced light, the sky with its shadows, light of glowing surfaces.
- Things that move read probes that the bake leaves in the air, half a metre apart (`probeSpacing`, 0 for none).
- Reflection volumes of the environment get a traced picture (`reflectionEdge` 64, 0 for none), for polished surfaces.
- Live as before: the sun, lamps and their shadows.

```
scene.bake {base, texelsPerMeter:12, samples:256, background:true, requestKey}
job.wait {job}
render.capture {...}            the level with its new light
render.capture {..., pathTrace:true}   the same view as it should be
```

Which parts take baked light: opaque `Visual` parts that stand still, unless their model asks for clusters. The answer lists the others under `left` with the reason. They read the probes in the air.

A bake holds for the scene it was made in. After a change to geometry, materials, lamps, the sun or the sky the level goes back to the live light until you bake again. `scene.bakes` says what changed, and a build warns with `baked_light_old`. So bake late, when a level stands.

Settings: `texelsPerMeter` decides over size and detail. Start with 4 for a large level or 12 for rooms. `shared` halves the bytes, but coloured light from one side then loses its colour in grooves. More `samples` make less noise and take longer in proportion. The next bake keeps the settings of the last.

`noise` in the answer is the usual error of a texel before the filter. `dropped` is the share of light that single rare paths brought, such as the image of a lamp in a pane. It is left out, as it would show as spots. Above 0.02, raise `samples`.

A bake after a change keeps the light wherever the change did not reach and traces the rest. `kept` counts the parts left alone, `traced` the texels that were not.

`worst` in the answer is the place that is farthest from the traced picture, with its camera. The picture beside it has the game on the left, the traced picture in the middle and the difference on the right. Look at it: a dark or bright seam asks for more `texelsPerMeter`, blotches ask for more `samples`. `compare: false` skips it.

A stopped bake carries on: send the same settings again, and only unfinished parts are traced.
