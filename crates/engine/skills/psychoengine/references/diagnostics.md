# Visual Diagnostics & Reference Look-Dev

Use the engine's built-in visual evidence tools to diagnose lighting, material, framing, and shading differences objectively before editing scenes or shaders.

## Available Operations

| Tool | What it measures |
| --- | --- |
| `view.diagnose` | Renders one committed tick in isolation and in context with lossless passes (`color`, `albedo`, `normals`, `material`, `direct`, `indirect`, `specular`, `shadow`, `fog`, `emission`, `depth`, `ids`, `cost`, `wireframe`) and overlays (`bounds`, `colliders`, `skeleton`, `joints`, `navigation`). |
| `view.buffer` | Samples exact numeric values or region statistics from any lossless `view.diagnose` channel (e.g., world position, exact material/object IDs, scene-linear RGB). |
| `view.compare` | Compares two captured PNGs (`left`, `right`) OR a captured PNG against a project-local external reference PNG (`left`, `reference`). Reports pixel error (`meanAbsolute`, `peak`, `changed`, `fraction`) plus objective `analysis` (`exposureStops`, `contrastRatio`, `channelBias`, `edgeAlignment`). |
| `material.measure` | Measures region sRGB mean, luminance, RMS contrast, clipped highlights, and crushed blacks on a capture. |
| `grade.inspect` / `sky.inspect` | Predicts display transfer and calibrated HDR sky/IBL contributions analytically. |
| `runtime.capture` (`hdrPoints`) | Reads pre-tonemap scene-linear HDR samples at normalized `[u, v]` canvas points from a live frame. |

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
