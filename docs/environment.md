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

## Import a measured sky

A measured sky is a picture of everything that surrounds a place, twice as wide as high, with the real brightness of each point. Import the file itself:

```sh
pe --session "$SID" asset.import --base "$REV" --id dusk --path assets/in/dusk_8k.exr \
  --author "Name" --license CC0-1.0 --distribute true --key dusk-1
```

| File | What it brings |
| --- | --- |
| `.exr` (OpenEXR) | The full brightness. Every usual compression works, in rows or in tiles. Of a file with several pictures the first one with red, green and blue counts. Deep files and colors stored at half resolution are refused with a reason. |
| `.hdr` (Radiance) | The full brightness. |
| `.jpg`, `.png` | An ordinary picture, which ends at white. Its sun lights nothing, and the answer warns of it. Say `"kind":"sky"`, because such a file could be a texture as well. |
| `.zip` | The one picture in it, or the one that `settings.file` names. Say `"kind":"sky"`. |
| `.sky` | A sky that this engine made before. |

[`fab.import`](fab.md) makes the same of a file from Fab with `--kind sky`.

| Setting | Meaning |
| --- | --- |
| `strength` | Multiplies the light, 1 without it. One stop of exposure is a factor of 2. Use it to bring a file to the brightness of the scene once. `brightness`, `tint`, `ambient` and `yaw` belong to the scene and can differ in every level. |
| `sun` | `auto`, `lamp` or `sky`, see [below](#the-sun-in-the-picture). `auto` without it. |
| `backgroundWidth` | 2048 leaves out the [finer picture](atmosphere.md#photographed-backgrounds) that a file wider than 2048 brings. |

A picture is 128 to 32,768 points wide. A few missing rows do no harm, another shape is refused. Each point of the stored sky is the mean of all points of the file that lie under it, so a small sun keeps its light. The answer has a `report`:

| Entry | Meaning |
| --- | --- |
| `brightest`, `mean` | The brightest value, and the mean over the whole sphere for red, green and blue. |
| `above` | The part of the light from all around that comes from points brighter than 64. Above that the stored picture ends. Matt surfaces still get all of this light, also in the path tracer. Mirrors and the visible sky show 64 there. |
| `sun` | The sun or moon that was found: `kind`, `direction` in the picture, `light` on a surface that faces it, `degrees` across half of that light, `share` of the light on level ground, and `lamp`, whether it became one. |
| `warnings` | What the file could not give. |

### The sun in the picture

Light from all around throws no sharp shadow. So the import looks for the sun or moon of an `.exr` or `.hdr` file, and makes a lamp of it. A scene with that sky and no sun of its own gets this lamp as its sun, with the direction, the color and the strength of the picture. `yaw` turns it, `brightness` and `tint` of the sky change it, and `ambient` does not. What the lamp gives is taken out of the light from all around. Both together are the light of the file, so nothing is counted twice. The sky and mirrors still show the sun, in the place where the lamp is.

A scene that says where its sun is keeps it: with `sun`, with a `dayCycle`, or with a moon or an orbit in `atmosphere.optics`. Then the sun of the picture does not shine there, because a place has one. The answer of the import names these scenes. Take `sun` and `sunStrength` out of `environment` to use the one of the picture. `sunStrength` alone makes that one stronger or weaker, and 0 puts it out.

| The import finds | It makes of it |
| --- | --- |
| One small, clear light, at least a degree above the horizon | A lamp |
| A bright place more than 1.6 degrees wide, such as a sun behind clouds | No lamp. A hard shadow would be wrong there. Its light stays in the sky. |
| A light that gives less than a tenth of what falls on a surface facing it | No lamp |
| Several lights of about the same strength, such as street lamps or windows | No lamp |
| A sun wider than a sun is, because the camera could not hold its brightness | A lamp as strong as the file says, and a warning. Raise `sunStrength`. |

Each time the answer says what was found and why. `"sun":"lamp"` takes the strongest light in the cases in between, and `"sun":"sky"` leaves every light in the sky. `sky.inspect` shows the lamp as the scene has turned it, and whether it shines. A `.sky` file carries its lamp along into another project.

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
