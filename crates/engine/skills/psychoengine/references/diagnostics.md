# Visual Diagnostics & Reference Look-Dev

Use the engine's built-in visual evidence tools to diagnose lighting, material, framing, and shading differences objectively before editing scenes or shaders.

## Available Operations

| Tool | What it measures |
| --- | --- |
| `runtime.open` (`editable: true`) / `pe play --edit` | Launches a local development browser with the interactive **F1** 60 fps live GPU buffer inspector, free-fly camera, 1-pixel GPU picker, entity isolation, X-ray overlays, and Sun cache readout (dev-only; never bundled in standalone exports). |
| `runtime.edit` / `runtime.selection` | Programmatically toggles live-edit pause, free-fly camera, any of the 20 GPU buffer `viewMode` channels, spatial overlays, `xray`, `isolate`, GPU picking, and annotated selection captures. |
| `runtime.graphics` | Reads or changes live graphics and display settings on a running game (quality tier, resolution, render scale, anti-aliasing, frame cap, shadows, AO, reflections, geometry LOD, surface detail, post-processing) in sync with the F1 **Graphics** drawer. |
| `runtime.graphics` | Reads or changes live graphics and display settings on a running game (quality tier, resolution, render scale, anti-aliasing, frame cap, shadows, AO, reflections, geometry LOD, surface detail, post-processing) in sync with the F1 **Graphics** drawer. |
| `view.diagnose` | Renders one committed tick in isolation and in context with lossless passes (`color`, `albedo`, `normals`, `material`, `direct`, `indirect`, `specular`, `shadow`, `fog`, `emission`, `depth`, `ids`, `cost`, `wireframe`) and overlays (`bounds`, `colliders`, `skeleton`, `joints`, `navigation`). Defaults to `backend: "auto"` on the warm native headless GPU worker directly from `revision` (no sealed `build` or Chromium required); pass `backend: "browser"` for browser parity. |
| `terrain.inspect` | Audits authored Partitioned 3D Mesh Terrain (`pe-terrain`): pad flatness & flood margin, road max-grade compliance, river monotonicity, cave vertical headroom, 3D landmark sightlines, elevation profiles, slope histograms, and renders an annotated 2×2 composite or single-channel topographic PNG (`topo: true`, attached inline over MCP). |
| `scene.audit` | Runs deterministic spatial & gameplay checks across an authored revision or live run: `floating`, `overlaps`, `clearance`, `sightlines`, `reachability`, and `terrain`. |
| `view.buffer` | Samples exact numeric values or region statistics from any lossless `view.diagnose` channel (e.g., world position, exact material/object IDs, scene-linear RGB). |
| `view.compare` | Compares two PNGs of one size, `left` and `right`, each the ID of a capture or the path of a file in the project (`reference` names a file as well). Reports pixel error (`meanAbsolute`, `peak`, `changed`, `fraction`) plus objective `analysis`: `summary` in words, `psnr`, `ssim`, `exposureStops`, `contrastRatio`, `colorCast`, `channelBias`, `edgeAlignment` and `shift` in pixels. |
| `material.measure` | Measures a capture, a project-local PNG, or a region of either: sRGB mean, luma, `light` in linear light, RMS contrast, `colorCast`, clipped highlights, and crushed blacks. |
| `grade.inspect` / `sky.inspect` | Predicts display transfer and calibrated HDR sky/IBL contributions analytically. |
| `runtime.capture` (`hdrPoints`) | Reads pre-tonemap scene-linear HDR samples at normalized `[u, v]` canvas points from a live frame. |

## Interactive F1 Live GPU Buffer Debugger

Launch a local development session with `pe play <project> --edit` or `runtime.open({build, controls: true, editable: true, visible: true})`, then press **F1** to freeze simulation and open the live GPU inspector. Zero inspection code or GPU overhead ships in exported games.

- **Free-fly camera**: RMB drag to look, `WASD`/Arrows + `Q`/`E` to move, `Shift` to boost, scroll wheel to adjust speed, `F1` to resume gameplay.
- **20 live GPU buffer inspector modes** (cycle with `[` / `]`, press `1` to return to `presented`, or drive via `runtime.edit({attachment, viewMode})`):
  - **Surface & G-Buffer**: `color`, `albedo`, `normals`, `material` (roughness, metallic, AO)
  - **Lighting & Atmosphere**: `direct`, `indirect`, `bounce`, `specular`, `shadow`, `fog`, `emission`, `localRadiance`, `airVisibility`, `cloud`
  - **Geometry, Motion & Cost**: `depth`, `velocity`, `ids`, `materialIds`, `wireframe`, `cost` (overdraw heatmap)
  - The first use of a mode compiles its shaders in the background, which can take many seconds on a cold cache. The game's own picture stays up and `viewCompiling` is true until the mode is ready. `runtime.selection({attachment, capture: true})` and `runtime.capture` wait for it, for up to 80 seconds.
- **1-pixel GPU picker & multi-select**: Hover or click any pixel (`Shift+click` for multi-select up to 64 entities, `F` to frame, `Esc` to clear) to read exact entity ID, render tag, material slot/class, world position, and axial/device depth directly from the GPU (`livePick`). From an agent, call `runtime.edit({attachment, pick: {u, v, select: true}})` and `runtime.selection({attachment, capture: true, annotate: true})`.
- **Entity isolation & X-ray overlays**: Press **I** (`isolate: true`) to isolate selected entities on the GPU without re-running the scene. Press **X** (`xray: true`) to draw overlays through opaque geometry, and toggle spatial overlays (`bounds`, `colliders`, `navigation`, `skeleton`, `joints`) from the bar or `runtime.edit({attachment, overlays, xray, isolate})`.
- **Sun shadow cache inspector (`F1 → Sun cache`)**: Shows estimated GPU memory, cached cascade layer counts/names, reuse and eviction counters, and separate near/far GPU timings when timestamp queries are supported. Toggle **Show in play** to keep a compact HUD readout during gameplay, or switch between **Auto**, **Off**, and fixed MiB budgets.
- **Live graphics drawer (`F1 → Graphics`)**: Adjusts quality tier, resolution, render scale, anti-aliasing, frame cap, shadows, AO, reflections, geometry LOD, surface detail, and post-processing toggles session-scoped in the running window, staying in sync with `runtime.graphics`.
- **Live graphics drawer (`F1 → Graphics`)**: Adjusts quality tier, resolution, render scale, anti-aliasing, frame cap, shadows, AO, reflections, geometry LOD, surface detail, and post-processing toggles session-scoped in the running window, staying in sync with `runtime.graphics`.
- **Activity Feed & live revert (`H`)**: Opens revision diffs, `view.compare` visual diffs, and transactional one-click revert + `runtime.apply` live hot-swap (see `docs/live.md`).

## Comparing Against an External Reference Render

1. Place the reference PNG inside the project folder (e.g., `refs/shot-01.png`) at matching resolution.
2. Capture the PsychoEngine frame at the matching camera lens, aspect, and tick (`render.capture` or `view.diagnose`).
3. Call `view.compare` with `left` (capture artifact ID) and `reference` (project-relative PNG path):

```js
const diff = await call("view.compare", {
  left: capture.image.id,
  reference: "refs/shot-01.png",
  threshold: 4
})
return { verdict: diff.verdict, difference: diff.difference, analysis: diff.analysis }
```

## Interpreting `analysis` Before Changing Anything

1. **Check framing first (`analysis.edgeAlignment`):**
   - `edgeAlignment` is the normalized correlation of luminance edge gradients in `[-1, 1]`.
   - Values well below `0.8` indicate camera position, focal length, crop, or silhouette mismatch. Fix camera/framing before tuning lights or materials.
2. **Check exposure and dynamic range (`analysis.exposureStops`, `analysis.contrastRatio`):**
   - Positive `exposureStops` means `left` (engine capture) is brighter than `right`/`reference`; negative means darker.
   - Compare `left.clippedFraction` and `left.blackFraction` against `right` before moving `environment.exposure` or `grade.stops`.
3. **Check color shift (`analysis.channelBias`):**
   - `[dR, dG, dB]` is `left - right` in display sRGB (0–255). Large warm/cool bias usually points to sky tint, lamp color temperature, or `grade.whiteBalance`.
4. **Attribute cause with `view.diagnose` passes (never guess from RGB alone):**
   - Inspect `direct`, `indirect`, `specular`, `shadow`, `albedo`, `normals`, and `fog` passes via `view.buffer` on the affected region.
   - Run controlled A/B edits (e.g., toggling one lamp or adjusting roughness) and re-run `view.compare` to verify the delta moved in the right direction.
