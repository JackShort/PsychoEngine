# Focus in output pixels

Two actors 0.5 m apart can both be sharp in a wide shot and visibly blur in a close-up. To check an insert, supply `subjects` and `focusTolerancePx` to `sequence.sample`. Choose the intended frame dimensions. The result predicts the diameter of the defocus circle at each anchor, in those output pixels. The test is geometric. It can be run before a render starts.

## Review a shot

```js
const request={
  build:ctx.input.build,sequence:ctx.input.sequence,
  subjects:["rider","companion"],focusTolerancePx:1,
  frame:ctx.input.frame,width:3840,height:2160
}
const result=await call("sequence.sample",request)
const view=result.views[0]
return {
  interval:view.depthOfField.clippedRangeMeters,
  proposal:view.depthOfField.anchors,
  actors:view.subjects.map(s=>({
    id:s.id,depth:s.depthMeters,defocus:s.depthOfField
  }))
}
```

Use the [runnable Psychoscript example](../examples/programs/cinema-focus.psy) with a build, an eye position, a target and a list of subject IDs. It computes a shared focus, tries the result on an inline shot and requests a pinned estimate. Set `coverBounds:true` to cover the whole depth of the estimated boxes. The program declines a proposal if any selected subject is missing from the requested range or if the aperture would exceed f/128. It leaves the saved camera, recording and scene unchanged.

You can also use `measures:["depthOfField"]` for the 1 px default. `focusTolerancePx` accepts 0.01–4096 pixels and enables the measure on its own. It is independent of `measures:["focus"]`, which reports absolute axial focus error in metres.

## Read the measurements

Each camera in a dissolve has its own result. The following names are relative to one view.

| Field | Meaning |
| --- | --- |
| `depthOfField.rangeMeters` | Nearest and farthest axial distances meeting the pixel criterion at the center of the exposure. Null at the far end means infinity. |
| `depthOfField.clippedRangeMeters` | The interval above, intersected with the active near and far planes. Null means no part of the interval survives clipping. |
| `subjects[].depthOfField.diameterPx` | Predicted circle of confusion at the anchor. An anchor outside the depth interval has a reason and a null measurement. |
| `subjects[].depthOfField.bounds` | Worst diameter across the depth of the surviving box, plus the axial range tested. A partly clipped box can have a valid measurement even when the anchor is clipped. |
| `minimumFNumber` | Lowest f-number that satisfies the criterion at the assessed depth or range with the same focus. Values above 128 are infeasible. The lens floor is f/0.5. |
| `depthOfField.anchors.suggestion` | Minimax focus distance and required f-number across all included anchors. |
| `depthOfField.bounds.suggestion` | The same calculation across the visible depth range of all included boxes. |

Each proposal reports how many subjects were included or excluded. Its diameter uses the proposed focus at the current f-number. Adjust `tracks.focusMeters`, then stop down to at least `minimumFNumber` as needed. A subject can be too blurred without being obstructed, or perfectly focused while behind a wall. Check framing, obstruction and rendered masks separately. The measurement uses every selected subject inside the depth range, including off-axis anchors outside the screen.

The summary reports the worst anchor diameter, first violation, number of violating frames and duration. A violation means an in-range anchor exceeded the pixel budget. Missing and out-of-range anchors have unavailable measurements. Bounds are separate diagnostics. For a finished plan use `film.metrics` with `subject` and fields `["defocusPx","boundsDefocusPx","minimumFNumber"]` to locate soft intervals. Metrics are null if the original plan omitted depth-of-field inspection.

## From a pinhole preview to a master

The same inputs work with `film.plan`, `film.preview`, `film.direct` and the `studio().film` options. In `film.direct`, include them at the render level. A preview promoted with the same criterion uses the final resolution for its measurements. Doubling the output dimensions doubles each diameter. If matching preview and master quality by eye, choose proportionally scaled pixel limits.

The response and frame receipt include `apertureSampling`. The `film.schedule` command reports it under `center` for the requested pass.

| Mode | Result |
| --- | --- |
| `singlePinhole` | One beauty sample. The aperture is centered and adds no defocus. A fast preview can therefore look sharper than the predicted final exposure. |
| `integrated` | More than one spatial × temporal sample per view. The pupil is sampled independently of the subpixel pattern. More samples generally reduce noise in large out-of-focus highlights. |
| `geometryReference` | A single center ray for a geometry pass such as depth, motion or IDs. Geometry channels preserve edges and discrete IDs. |

## Model and limits

At focal length `f` in metres, f-number `N`, focal length `P` in output pixels and focus distance `F` in metres, the projected diameter at axial depth `z` is

```text
diameterPx = (f / N) × P × |1/z − 1/F|
```

This follows the film integrator's parallel-axis circular pupil with a compensating shift at the focus plane. Crop, sensor width, zoom and frame dimensions affect `P`. A shared focus minimizes the largest diameter at the midpoint of the extreme reciprocal depths. The reciprocal midpoint explains why a linear focus pull in metres behaves differently from the existing `focusMix` track.

The estimate is for the center of a shutter. It does not predict motion blur, occlusion, diffraction, aliasing, post effects, the exact appearance of finite pupil samples or the shape of a moving subject between exposures. A single frame of focus advice does not guarantee sharpness throughout a shot.

## Verified shot

The [recorded trial](evidence/film-focus-202.json) used native host 202, WebGPU player 200 and a blank game containing five simple objects. It checked CLI discovery, the MCP `sequence_sample` tool, a Psychoscript focus proposal, actual render schedules, a two-frame film and receipt metrics. These are development binaries. The native and MCP view reports agreed. Repeating the CPU checks in a second, newly created project returned the same projections, rack focus results and proposed tracks. The test reprojected three anchors through sixteen pairs of actual f/1.25 and f/16 pupil samples in a cropped, banked camera. Subtracting matching jitter samples recovered the predicted diameters within 0.00000001 px. A second calculation from sensor width agreed at all 108 anchor positions across 36 combinations of focal length, aperture and focus distance.

At 256 × 160 with a 35 mm lens, all three anchors met a one-pixel criterion after the script set focus to 1.39535 m at f/5.372. Including their full boxes required 1.32673 m and f/5.704. In a separate focus pull from 0.75 to 3 m, both anchors reached 2.178 px at the reciprocal midpoint of 1.2 m. The report correctly found two violating frames at a 2.4 px threshold even when the request included a repeated frame and reversed the order.

The following images use the same gate, eye, 35 mm focal length and f/1 aperture. The gate's front surface is 0.71 m away and the anchor is at 0.75 m. Both frames integrate sixteen pupil samples. The geometry passes use a single central sample.

| Focus on the front surface at 0.71 m | Focus beyond the gate at 9.9 m |
| --- | --- |
| ![Sharp red gate](evidence/film-focus-202-0.png) | ![Defocused red gate](evidence/film-focus-202-1.png) |
| Anchor diameter 0.654 px | Anchor diameter 10.735 px |
| One partially covered row | Nine partially covered rows |

The test decoded the linear emission EXRs to measure the top edge of the gate independently of sky brightness and tone mapping. At each pixel it compared measured coverage to the fraction of scheduled rays hitting the projected face. The largest absolute coverage error was 0.000228. A finite pupil sample set need not reach the full theoretical diameter.

To reproduce, run [tests/film-focus.py](../tests/film-focus.py) with `--engine` and a new `--out` directory, or reuse the output directory of [the clipping test](cinema-clipping.md). Add `--render` to run the two WebGPU frames and EXR checks.
