# Forward lighting on WebGPU

The player selects shader paths when it connects to a world. One WGSL override marks resources that cannot be present in that world. Switching levels keeps every path available because a later scene may supply a different environment, lamp list or terrain. The same programs serve live play and in-engine film rendering.

Read `forwardFeatures` from the renderer report to inspect the retained branches. A true value means the pipeline supports that resource, even when the current frame has zero contributions.

| Key | Resource checked at connection | Behavior that stays dynamic |
| --- | --- | --- |
| `volumeCells` | Declared atmosphere volumes | Density, cloud shading, scattering, wind, sun and weather |
| `terrainLayers` | Terrain surface declarations | Per-pixel procedural terrain and authored material response |
| `reflectionBoxes` | Local reflection probes | Irradiance updates, roughness and distant reflections |
| `localShadowAtlas` | Any lamp requesting mapped shadows | Live lamp positions, temporary light overrides, proxy visibility and both directional cascades |
| `skyImage` | A sky declaration, including a constant tint | Ambient and direct intensity, solar direction, horizon and atmospheric lookup updates |
| `lamps` | Any lamp in the scene or in a prefab, and lights that a cutscene brings along | Everything about those lamps |
| `lampShapes` | Any of these lamps with a `source`, such as a tube | Its shape and size |
| `tracedModels` | The standard profile. The compact one never walks the triangles of models | Whether rays are switched on |

Activation follows resource declarations. A dark mapped lamp can turn on later. An image can finish streaming after connection. None of these events requires a new surface pipeline.

The two lamp keys can also turn true later. A script may give a lamp a `source` where no lamp had one, and a request may bring `lights` for one picture. A still or a film then waits for the new pipelines. A running game compiles them behind the picture. Until they are ready, a lamp with a shape lights like a point, and lights of a request stay dark. A game that will need shapes later can keep a prefab with such a lamp. An edit of the running game that brings anything from the table for the first time, such as the first lamp of a scene, waits for its pipelines.

Code that never runs still costs time on some graphics cards. On an M2 Max at 1080p, a scene without lamps takes 13.5 to 14 ms a frame without the code for them and took 15 to 16 ms with it. With a clear pane that fills the picture it takes 27 instead of 31 ms, and 19 instead of 22 ms on the compact profile. Shapes make up most of the difference where nothing is see-through. Optional opaque normal and object ID outputs still use the same coverage pass and bind groups. Dynamic GI, sample counts, field layout, both profile scales, geometry and material inputs are unchanged.

## Verification

```sh
cargo test -p render forward_features
cargo test -p render --test forward_features
```

The Rust checks cover connection-time decisions, projected levels and binding layouts for three fragment entry points. The browser fixture exports two projects that both install a weather publisher and a GPU extension reading opaque normals and object IDs. The two profiles inspect HDR, probes and attachments at publication, field release, camera override, restoration and sunset.

To measure paired costs on a verified full-roster authoring receipt, run the regular benchmark.

```sh
python3 scripts/benchmark.py target/four-banners \
  --out target/overview-study --profiles standard --cold 0 --warm 0 \
  --shot overview --scale .88 --pairs 192
```

The combined GI metric is the signed full forward time minus the matched direct control, plus the full probe update. Keep negative differences, tail samples and timestamp coverage. Frame pacing and cold start use separate trials.

Across all nine 192-pair runs of the sealed Standard study on the M2 Max, including two over budget, the median trial p95 was 2.648 ms. For the same three-run protocol, supply `--shot overview` three times and repeat with fresh output directories.

A probe gather order comparison evaluated a later scheduling change in a development player. The earlier gather reduced median forward time by about 0.52 ms across a 64-pair comparison with two controls.

Paired probe reads kept the same arithmetic and reduced combined GI p95 in both trial orders. In the reverse sequence the optimized shader measured 2.285 and 2.287 ms around a 2.383 ms control. Probe fields matched across all six trials. Repeated runs of the same shader can still produce small differences in the linear image.
