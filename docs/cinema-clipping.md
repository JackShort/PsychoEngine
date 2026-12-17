# Camera clipping planes

Use `tracks.nearMeters` and `tracks.farMeters` to choose the depth interval for a shot. Distances are metres measured along the viewing axis. The clipping planes are perpendicular to that axis. Moving the near plane through a foreground object can reveal the subject behind it while the camera stays fixed.

## Choose the range

```js
const {film}=studio()
const pass=film.sequence([{
  id:"insert", camera:"camera", duration:1, tick:0,
  tracks:{
    eye:[0,2,0], target:[0,2,-5],
    nearMeters:{keys:[{frame:0,value:.012},{frame:23,value:.81}]},
    farMeters:18,
    focusMeters:{keys:[{frame:0,value:.045},{frame:23,value:3}]},
    focalMm:35, aperture:4
  }
}], {build:ctx.input.build,fps:24,resolution:[640,400]})
return await pass.preview({frames:[0,6,12,18,23]})
```

A short-form `film.shot` can set fixed `nearMeters` and `farMeters` beside `camera`, or inside its inline camera object. Place each value in one location. A version 1 timeline keeps them under `tracks`. Both accept scalar keys, ramps, cubic curves and additive layers through the standard track evaluator. The [inspection program](../examples/programs/cinema-clipping.psy) takes a build, eye, target, subjects and optional ranges. It returns the scheduled planes, near-plane contacts and each subject's depth classification without rendering a frame.

The defaults are 0.07 m and 490 m. Omitting both leaves the old projection, render schedule and receipts unchanged. Setting either enables the directed depth path and supplies the usual default for the other. A matching player with `filmClipVersion()` is required. Keep the near plane at or above 0.01 m and the far plane at or below 10,000 m. Far must exceed near by at least 0.01% of near. The maximum far/near ratio is 100,000 to limit depth quantization. A wider ratio loses precision rapidly. For macro work, shorten the far distance. For a distant skyline, move the near plane away from the lens.

Clipping and focus are independent. Lowering the near plane permits a correspondingly closer focus below 7 cm. The focus plane can lie outside the visible interval during a rack focus. The receipt reports `focusOutsideClip`. Moving a clip plane does not move the camera or change a motion vector for a stationary point. A clipping boundary animated during the exposure can show more than one layer in the integrated beauty. Reference geometry passes describe the dominant camera at the centre of the exposure.

## Inspect the result

* Use `sequence.validate` for frame centres and `film.plan` for all requested shutter phases. The latter catches out-of-range values between valid keys. `film.schedule` returns `camera.filmClip` as the pair of metre values used for each exposure.
* With an authored plane, `sequence.sample` returns `camera.nearMeters`, `camera.farMeters` and each bounded subject's `depthClip`. Its values are `inside`, `beforeNear`, `beyondFar`, `near`, `far` and `both`. The final three indicate intersected bounds. A projected anchor can still lie outside the frame. Check `composition.violations` for the breached sides and depth limits.
* Compare `boundsPx`, the full projected box, with `depthBoundsPx`, the portion of the box within the clip interval. The latter includes intersections along the twelve edges even if all eight corners lie outside the interval. Its four numbers are left, top, right and bottom before cropping to the screen. `depthBounds` gives the same coordinates normalized by frame dimensions. A completely clipped box has null depth bounds.
* Request `clearance` or `meshClearance` to measure collision and the actual near rectangle. The solver respects depth limits when fitting two subjects. A clipped object still exists in the scene and can collide with the camera or cast a shadow.
* With directed planes and a clearance check, `physicalSightLine` tests the path from eye to anchor. `sightLine` and obstruction review start at the near plane and omit obstacles cut from the image. An anchor outside the depth interval reports `beforeNear` or `beyondFar` and contributes no obstruction. Distances including `startMeters` and `firstHitMeters` are measured along the ray from the eye. An oblique ray travels farther than `nearMeters` to reach the near plane. Without directed planes the original eye-to-anchor `sightLine` remains unchanged.
* Use `visibility` on a rendered shot to distinguish occlusion from clipping. An object fully outside the depth interval produces no isolated pixels. Its visible fraction is null. A partly clipped object is measured against the remainder of its isolated silhouette.

## Depth signals

The opaque EXR `depth.Z` channel contains axial metres at the front rasterized surface and zero for empty space. Half-float raster precision is preserved in its float output. Screen-space contact shading, reflections and particle fade convert device depth using the shot planes. Hydrology traces an interval along the original eye ray. Near clipping changes the first permitted intersection without moving the origin of distance or wave filtering. Local volumes use the same near and far distances. Atmospheric attenuation of a visible opaque surface retains its full optical path to the eye.

A GPU extension receives updated `OEFrame.clip`, `previous` and `inverseClip` matrices in the existing frame layout. `@depth` contains hardware depth from zero to one. `@scene` alpha is radial distance to the composed scene in metres, which can stop at the water surface. The two values need not describe the same surface or distance. For an inverse projection and a sampled hardware depth, divide by the homogeneous W component.

```wgsl
let clip=vec4f((uv-.5)*vec2f(2.,-2.),deviceZ,1.);
let world=oe.inverseClip*clip;
let axialMeters=1./world.w;
let worldPoint=world.xyz/world.w;
```

Geometry behind a clip plane is still available to simulation, lights, sound and shadows. Extending the far plane does not extend authored draw-distance rules or the reach of a shadow map.

## Recorded checks

[Build 199 results](evidence/film-clipping-199.json) cover a new blank project at 256 × 160, 24 fps, with the same eye position, geometry and timestamp across four frames. Only the depth and focus tracks change. The author placed each layer directly behind the last to expose clipping errors in the center pixel. The isolated ID masks agreed with the visible pixel counts.

| 0.012 m near | 0.07 m near | 0.81 m near | 3.20 m near |
| --- | --- | --- | --- |
| ![Green foreground](evidence/film-clipping-199-0.png) | ![Red gate](evidence/film-clipping-199-1.png) | ![Yellow panel](evidence/film-clipping-199-2.png) | ![Blue wall](evidence/film-clipping-199-3.png) |
| 0.036 m to surface | 0.71 m | 2.95 m | 9.90 m |

The telephoto shot recorded an island at 563 m in the half-precision depth target, against 563.5 m measured independently in the plugin. Reducing the far plane from 700 to 520 m removed it. The test also sampled every shutter phase in a 16-sample movement. It rejected an invalid cubic interpolation between two legal frame centers before queuing the job.

| Water included, near 0.15 m | Water clipped, near 2.50 m |
| --- | --- |
| ![Ocean above sand](evidence/film-clipping-199-8.png) | ![View of the sand](evidence/film-clipping-199-9.png) |
| Scene distance 2 m, opaque depth 4 m | Scene distance 4 m, opaque depth 4 m |

Two additional pairs varied near distance without removing visible layers. Object IDs and depth agreed throughout. Beauty RMSE in the central 160 × 120 region was 0.00000144 for contact shading and 0.00000332 for water. The largest absolute change in the atmosphere pass was 0.000244.

[Native inspection on host 200](evidence/film-clipping-200.json) reused the same sealed build and player. With a 0.74–0.76 m slab, the gate projected to 114.35 pixels across after clipping, down from 119.19. Its physical line met the cap at 0.036 m. Its directed line was clear. Moving the start to 0.50 m on the wall shot reported the gate at 0.71 m. Both sealed triangles and fallback bounds agreed. This follow-up did not rerender the images. Host 202 later verified all 227 files across the four original plans, 5,916,237 bytes in total.

Three shots omitted both controls and used the same sealed game as build 198. All three schedules, object ID, motion and depth files were identical. Each decoded channel passed `film.compare`. The PNGs differed by at most one 8-bit code value, and the largest linear beauty difference was 0.000244. The overall comparison reports `sameRenderer:false` and `match:false` because the binaries changed.

Reproduce with [tests/film-clipping.py](../tests/film-clipping.py). Give the script a new output directory and a matching host and player. Add `--headless` for the CPU checks only. For a version comparison, run the older pair first with `--baseline-only`, then use the new pair against the same directory. The optional `--legacy-player` points to the previous client directory for the incompatible-player rejection. The test uses `ENGINE_HOME` and `ENGINE_CINEMA_CLIENT` when set. It never opens an existing game project outside the output directory.
