# Forward lighting on WebGPU

The player selects shader paths when it connects to a world. One WGSL override marks resources that cannot be present in that world. Switching levels keeps every path available because a later scene may supply a different environment, lamp list or terrain. The same programs serve live play and in-engine film rendering.

Read `forwardFeatures` from the renderer report to inspect the retained branches. A true value means the pipeline supports that resource, even when the current frame has zero contributions.

| Key | Resource checked at connection | Behavior that stays dynamic |
| --- | --- | --- |
| `volumeCells` | Declared atmosphere volumes | Field-provider density, cloud shading, scattering, wind, sun and weather |
| `terrainLayers` | Terrain surface declarations | Per-pixel procedural terrain and authored material response |
| `reflectionBoxes` | Local reflection probes | Irradiance updates, roughness and distant reflections |
| `localShadowAtlas` | Any lamp requesting mapped shadows | Live lamp positions, temporary light overrides, proxy visibility and both directional cascades |
| `skyImage` | A sky declaration, including a constant tint | Ambient and direct intensity, solar direction, horizon and atmospheric lookup updates |

Activation follows resource declarations. A dark mapped lamp can turn on later. An image can finish streaming after connection. A weather guest can publish or release a sampled field at any tick. None of these events requires a new surface pipeline. Optional opaque normal and object ID outputs still use the same coverage pass and bind groups. Dynamic GI, sample counts, field layout, both profile scales, geometry and material inputs are unchanged.

## Verification

```sh
cargo test -p player forward_features
cargo test -p player --test forward_features
python3 -B tests/forward_features.py --engine target/release/engine --client target/client --browser
```

The Rust checks cover connection-time decisions, projected levels and binding layouts for three fragment entry points. The browser fixture exports two projects that both install a weather publisher and a GPU extension reading opaque normals and object IDs. The two profiles inspect HDR, probes and attachments at publication, field release, camera override, restoration and sunset.

To measure paired costs on a verified full-roster authoring receipt, run the regular benchmark.

```sh
python3 scripts/benchmark.py target/four-banners \
  --out target/overview-study --profiles standard --cold 0 --warm 0 \
  --shot overview --scale .88 --pairs 192
```

The combined GI metric is the signed full forward time minus the matched direct control, plus the full probe update. Keep negative differences, tail samples and timestamp coverage. Frame pacing and cold start use separate trials.

The [sealed Standard study](evidence/lighting/README.md) records all nine 192-pair runs on the M2 Max, including two over budget. The median trial p95 was 2.648 ms. For the same three-run protocol, supply `--shot overview` three times and repeat with fresh output directories. The linked [feature captures](evidence/lighting/features.json) cover twenty state and image checks across two environments and both profiles.

The [probe gather order comparison](evidence/lighting-order/README.md) evaluates a later scheduling change in a development player. The earlier gather reduced median forward time by about 0.52 ms across a 64-pair comparison with two controls. The report includes linear HDR and probe field comparisons, a prior hash mismatch and the limits of this short trial.

The [paired probe reads](evidence/lighting-order/README.md#loading-adjacent-probes-at-each-tap) kept the same arithmetic and reduced combined GI p95 in both trial orders. In the reverse sequence the optimized shader measured 2.285 and 2.287 ms around a 2.383 ms control. Probe fields matched across all six trials. Repeated runs of the same shader can still produce small differences in the linear image.
