# Environment lighting

A level can use a sky image for visible background, glossy reflections and diffuse ambient illumination. An omitted sky selects the procedural environment. A sky with only a tint and no asset supplies a constant background. The sun, local lights, atmospheric effects, live indirect light and camera exposure have separate controls.

```sh
pe --session "$SID" scene.patch --base "$REV" --key skyline-1 --ops '[
  {"op":"game.set","field":"environment.sky","value":{
    "asset":"skyline", "yaw":1.7, "brightness":0.92, "ambient":1.54,
    "tint":"#ffffff", "filter":"ggx"
  }}
]'
```

`REV` is the `revision` of `session.attach`, and `skyline` is the ID of an imported sky asset. Yaw is in radians. Brightness and ambient are multipliers. Ambient affects illumination without brightening the visible sky. For the complete authored setup see [Witchlight](../examples/programs/witchlight.venom). Its second level rotates the same imported environment, shifts its color and reduces its energy.

Outdoor landscapes, cliffs, caves, and roads are authored as [Partitioned 3D Mesh Terrain](terrain.md) (`pe-terrain`).

## Cooking and inspection

The default `ggx` cook preserves both sharp backdrop levels. It integrates the lower five reflection levels in linear light with 32, 96, 256, 512 and 1,024 directional samples per texel. A split-sum BRDF lookup handles view angle and material roughness. It occupies the otherwise unused alpha channel of a 128 × 64 level. The Compact profile omits the largest sky image. The nine real spherical-harmonic coefficients describe three bands of diffuse illumination. The diffuse calculation weights rows by solid angle and folds in the cosine kernel. This provides directional ambient light beyond the live irradiance grid.

The packaged image uses the DME2 format. The optional `box` filter retains the DME1 source for comparisons. The player can load either. With both, matt surfaces, fog, water, effects and clouds get the light of the picture, and only what rough surfaces mirror is plainer with `box`. Switching back requires the original asset. A cooked convolution discards information. The background, image allocation and project source do not change when the cook filter changes. Stored bytes and illumination can change.

```sh
pe --session "$SID" sky.inspect --directions '[[1,0,0],[0,1,0],[0,0,-1]]' --roughness 0.25
```

`pe describe sky.inspect` shows all fields. The same operation works through MCP and in a Venom script. Provide 1 to 128 nonzero vectors. For a picture the result identifies the cooked bytes, levels, orientation and tint, and `roughness` picks the level that a surface mirrors. The rows are linear RGB before exposure, visibility and direct lighting. Diffuse is irradiance divided by π. They sample decoded colors on the CPU. WebGPU interpolates the logarithmic representation, so compare with a tolerance. [Procedural skies](atmosphere.md) and constant tints also report direction samples. They add the sun, the moon and the resolved `clouds` (`resolved`, `overcastFactor`, `meanTransmittance`). Supply `eye`, `seconds` and a `profile` to preview procedural lighting at one moment. When procedural sky and planet-scale volumetric clouds are both active, the renderer composites the cloud deck into a 128 × 64 (64 × 32 Compact) equirectangular HDR sky reflection dome (`sky.cloudSkyBytes`) and projects overcast sky bounce into three diffuse spherical-harmonic bands (`sky.diffuseBands = 3`), so water, glossy PBR surfaces and DDGI probes reflect live clouds while authored panoramas remain unchanged unless `clouds.enabled: true` is set. For a measurement in context use the renderer’s `specular`, `indirect` and `cloud` diagnostics.

## Compare a build

The scripts of this comparison have since been removed. The browser check alternates box, GGX, GGX and box on the same WebGPU device. It holds the simulation digest and camera fixed, reads actual linear specular pixels, stores captures and timestamp samples and tries a truncated replacement. The previous map must keep rendering. The host check compares script, CLI and MCP responses with the actual packaged image digest.

## Box-projected local reflections

A window or polished surface can reflect an object behind the camera. Add volumes to `environment.reflectionProbes` per level. They can overlap. Use the same project operation from CLI, MCP or a Venom script. This example updates the existing environment without replacing the other weather and sky fields.

```sh
pe --session "$SID" scene.patch --base "$REV" --key hall-1 --ops '[
  {"op":"game.set","field":"environment.reflectionProbes","value":[{
    "id":"hall","center":[0,1.65,2.8],"halfExtents":[4.5,2.2,3.2],
    "capture":[1.1,1.65,2.8],"fade":0.25,"strength":0.8
  }]}
]'
pe --session "$SID" reflection.inspect --profile standard \
  --samples '[{"point":[0,1.65,0],"direction":[0,0,1],"roughness":0.08}]'
```

- Use world metres and a unique ID. `center` and `halfExtents` describe an axis-aligned box. Put the capture in open space inside the box. Its default is the center. A point inside an opaque object can lose the reflected scene.
- `fade` measures the inner edge falloff, with a default of 0.5 m or the smallest half extent if smaller. `strength` is 0–1 with default 1. The sum of overlapping weights is capped at one, so overlaps cannot double the energy. The local term fades from roughness 0.32 to 0.68.
- Inspection accepts up to 128 positions with outgoing reflection directions. It reports the direction from each capture to the ray’s wall crossing. Each weight predicts geometric coverage. Only a rendered frame knows whether an occluder was hit.
- The renderer traces a six-face map using the terrain, current light sources, shadows, emissive proxies and the previous diffuse field. It projects each reflected ray onto the box before sampling. Coverage misses use the distant environment. The full screen-space pass can add finer reflected details. Geometry uses the same simplified scene as diffuse GI. Thin silhouettes, self-intersections and mirror-close inspection can reveal the approximation.

Each Standard probe is a cube of six 18 × 18 faces. This schedules 1,944 rays and uses 15,552 bytes of half-float RGBA. Each Compact probe has six 8 × 8 faces, 384 rays and 3,072 bytes. High and Ultra have 64 × 64 faces. An unused array is 48 logical bytes. A level can have more probes than the device holds at once. The renderer then keeps those nearest to the camera. The allocation figures omit driver overhead.

Inspect `renderer.lighting.reflections` through a live connection for the active volumes, scheduled rays and bytes. Use `passes.graph` to follow the shared `localRadiance` texture from the indirect pass into forward shading. The indirect timestamp includes the reflection updates. The `localRadiance` diagnostic is the weighted linear color reaching the base surface before its specular response, exposure, clear coat and screen-space composition. Inspect `specular` to see its effect together with other glossy light.

In a level with [baked light](baked-light.md#polished-surfaces) a bake replaces these maps by traced ones with 64 texels a side, and the renderer schedules no rays for them. `renderer.lighting.reflections.baked` says so.

### Reproduce the occlusion check

```sh
./scripts/with-env python3 scripts/author.py tests/fixtures/reflections.venom --out target/hall --browser
```

The [test scene](../tests/fixtures/reflections.venom) reflects a red light source and a blue one, both outside the view, then passes a shutter between the source and panel. It checks actual ID coverage, the first rendered response, the local and specular terms and a no-source control. The API test compares predictions from all three host interfaces, rejects invalid input and reads a center pixel through `view.buffer`. The edge study records the top edge of a straight reflected source across the middle of the screen. It keeps raw pixel rows and GPU samples alongside the build and simulation digest.
