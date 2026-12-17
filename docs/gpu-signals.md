# Opaque scene inputs for GPU extensions

A [GPU ABI 1](extension-gpu.md) pass with a requested and approved `gpu.scene` grant can read the current opaque geometry’s final world-space shading normal, object tag and material kind. Select only the needed inputs. Use the same bindings from compute and fragment shaders, on Standard, Compact and offline color samples.

| Resource | Shader view | Stored value | Recommended read |
|---|---|---|---|
| `@normals` | `texture_2d<f32>` | RGBA8-unorm. RGB stores `0.5 + 0.5 * n`. Alpha marks a shaded surface | `oe_scene_normal(textureLoad(normals, p, 0))` |
| `@ids` | `texture_2d<u32>` | R32Uint. First lane stores the renderer’s object tag | `textureLoad(tags, p, 0).x` |
| `@materialIds` | `texture_2d<u32>` | R32Uint. The first lane is the opaque material kind plus one. Zero denotes no surface. | `textureLoad(materials, p, 0).x` |

The engine links `oe_scene_normal(code:vec4f)->vec3f` when a pass binds `@normals`. It returns a unit vector or zero for sky. The normal includes shader detail maps and procedural surface perturbations. Coordinates are world-space, with positive Y up. The encoded channels have 8-bit precision. Use `textureLoad` to avoid blending unrelated surfaces across a silhouette.

Tags follow opaque visibility including alpha-tested cutouts. A zero tag denotes sky or untagged geometry. Use the cooked scene’s `scenery.json` labels or renderer actor table to resolve a tag for this level. Do not assume scene IDs survive a change to content or scene order. The tag is an unsigned integer distinct from a gameplay entity ID or a material index.

For `@materialIds`, check `plugin.inspect` for the key `host.simulation.gpuScene["@materialIds"]` before installing a graph that uses it. Kits through Core 214 only have normal and object attachments. An object can reference several materials, and many objects can share a material. Locate the intended surface using the material ID diagnostic from the same scene build. Test the value directly without subtracting one. Numeric IDs can change when an asset binding or level changes. These IDs do not convey a Fab listing, a stable asset name or a physical contact material.

## Read a pixel

These bindings belong in the consumer’s pass declaration. All default to `access:"read"`. The names in the shader come from the declaration.

```json
[
  {"resource":"@normals","name":"normals"},
  {"resource":"@ids","name":"tags"},
  {"resource":"@materialIds","name":"materials"}
]
```

In a post pass, an integer position addresses the internal shading grid from the upper left. This diagnostic compares world normal direction, opaque coverage and tag presence. Include the ordinary fullscreen vertex entry point and return the original radial distance from `@scene` when keeping temporal reconstruction.

```wgsl
@fragment fn fs_main(@builtin(position) pos:vec4f)->@location(0) vec4f {
    let p = vec2i(pos.xy);
    let n = oe_scene_normal(textureLoad(normals, p, 0));
    let tag = textureLoad(tags, p, 0).x;
    let material = textureLoad(materials, p, 0).x;
    let indicator = select(.05,.8,tag > 0u && material > 0u);
    return vec4f(abs(n.y),abs(n.z),indicator,4.);
}
```

For normalized `uv` in a compute pass, use `vec2i(clamp(uv * oe.screen.xy, vec2f(0.), oe.screen.xy - 1.))`. Choose the appropriate pass cadence. `compute` receives a new camera sample every rendered frame, including shutter samples of a repeated simulation tick. `update` follows observed simulation progress. The [ordering contract](gpu-order.md) controls relative scheduling among extensions.

## Scope and cost

These attachments describe opaque coverage and shading. They exclude translucent geometry, particles, water compositing, plugin draws and subsequent screen effects. A pass that writes depth can affect a later `@depth` sample. It cannot change these opaque inputs. Sample them before applying an overlay if its geometry must line up with the original depth.

Each signal allocates one shared attachment of four bytes per internal pixel regardless of the number of readers. At 1920 × 1080 this is 8,294,400 bytes for one signal, 16,588,800 bytes for two and 24,883,200 bytes for all three. The coverage pass writes object and material IDs, and the forward shader writes normals. Additional texture bandwidth and selected shader outputs apply only to requested signals. There is no snapshot copy, diagnostic rerender or readback in ordinary play.

A graph’s `plugin.inspect` estimate exposes `normalBytesPerPixel`, `idBytesPerPixel` and `materialIdBytesPerPixel`. The host catalog lives at `host.simulation.gpuScene`. At runtime, inspect `allocations` and the frame graph for `plugin.normals`, `plugin.ids` and `plugin.materialIds`. Resizing the renderer replaces these targets and refreshes every consumer binding. Same-size reallocation also invalidates stale views. Only a request to the extension's own resource can use extension readback.

## Reproduce

The [public fixture](../tests/gpu-signals.py) builds the same scene with every subset of the three optional inputs. A compute pass records eight locations in its own buffer. A separate post pass turns the signals into a scene-linear color. [Browser assertions](../tests/gpu-signals.mjs) compare those values with the engine's own independent signed-normal, object ID and material ID views, inspect actual stage reads and writes, and repeat from another camera.

```sh
python3 -B tests/gpu-signals.py target/opaque-check --browser
python3 -B tests/gpu-live.py target/opaque-check
```

### Recorded result

Release 171 passed [seven authorization and input rejections](evidence/gpu-order/signals.json) and [twelve browser runs](evidence/gpu-order/signals-browser.json) on Chromium 147 with Apple Metal WebGPU. Across 52 camera samples, every requested object tag agreed exactly with the ID view. The maximum vector distance between a requested normal and the independent normal view was 0.005545. Sky decoded to zero. The unrequested control allocated no optional attachment. Standard and Compact also switched resolution twice before the next submission to check stale bindings.

The [live Psychoscript query and MCP capture](evidence/gpu-order/signals-live.json) sampled the guest’s 128-byte measurement buffer in the same frame as HDR, pass order and gameplay tick. These checks cover the generic opaque, sky and procedural geometry paths in the fixture. They do not qualify any third-party visual effect or the visual quality of a game.
[Kit 215](evidence/sdk215/README.md) exercised independent material selection. Its eight declaration variants produced 24 WebGPU runs across both real-time profiles and offline film. The [live test](evidence/sdk215/live.json) preserved all sampled material and object IDs from the query to the later capture. The six terrain normals evolved between those frames.
