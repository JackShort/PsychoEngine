# Shore, wake and foam checks

Run the test from the Ocean package with the pinned SDK and its headless Chromium environment. Set `ENGINE_HOME` to the SDK root and `ENGINE` to the engine executable. The output directory must be new.

```sh
python3 -B tests/coast.py /path/to/new-output
```

The driver creates a blank project, installs a GPU-only fixture through the public CLI, verifies its build and exports a sealed player. The browser uses the SDK fixture and reads the solver textures from that player. To build and run separately, pass `--build-only` and then run `node tests/coast.mjs /path/to/new-output`.

The test runs five copies of the production solver on the same GPU frame. One enables every source. Each other copy disables exactly one of wind foam, surf foam, hull wakes or impact ripples. The input shader replaces the offshore spectrum with known wave trains and supplies a controlled vessel packet and elevation buffer. This isolates wave propagation and accumulation. The complete Ocean build separately exercises FFT input, real terrain sampling, body dynamics and final rendering.

## What the test measures

* Two transects 40 m apart receive the same incident phase. One is 12 m deep and the other has a 12% slope. The test compares RMS elevation and the angle of the RMS surface gradient with respect to the beach normal. It uses offshore height plus the solver correction at grid nodes.
* The waterline is the first node with more than 25 mm of water. Advance is measured relative to the static shoreline. Retreat counts only movement back toward the sea after an earlier crest. The full range is reported separately. Sand wetness is read at a previously inundated point after water recedes.
* An underwater bar rises and falls independently of the beach. The fixture compares depth, shoaling gain, integrated phase offset and surface displacement before, during and after.
* A moving pressure field follows a quarter turn and stops emitting. The test measures remaining wake energy, peak displacement, propwash coverage and foam on both legs. A second draw with a camera cut at the same tick must preserve history.
* Two simultaneous rings interfere at their midpoint. Their height is compared with twice the isolated ring height at the same radius. A fourth pulse arrives between presented frames. The retained packet must inject each impact only once.
* A steep local wave packet produces foam. At 35 s its source is disabled while the wind and current continue. The test tracks its centroid, remaining coverage and exponential decay time.

`fixture.json` records the build, executable and player hashes, shader hashes and removed source bits. `samples.json` includes observations every six simulation ticks in the relevant windows, device capabilities and a sample of pass timings. `measurements.json` contains the summary. A nonzero process status indicates a failed assertion. Timing entries may be unavailable at device timer precision.

Coverage integrates a unitless fill fraction over a line in metres or an area in square metres. Energy is a spatial integral of the linear wave norm ½(v² + c²|∇η|² + 0.12η²) with c² = 9.81 × 0.72 in the deep-water sample region. Use this proxy to compare residual motion between runs. The test does not estimate the physical mass of foam or the energy in joules.

## Production model and limits

The 256 × 256 grid samples a 128 m patch at 0.5 m spacing. Nine RGBA16F textures and one terrain buffer use 4,980,736 bytes. Seven dispatches cost 458,752 invocations per observed update. The final 6.25 m taper to the offshore spectrum. Terrain is fixed while the level is loaded. Tides and registered rock caps can vary during play. Only the controlled fixture replaces the terrain resource with an updated elevation buffer.

A short upwave integration of depth-dependent slowness bends incident crests, and conservation of approximate energy flux increases their amplitude. The solver limits crest height by depth. A local-inertial finite-volume model then moves the wet and dry front, limiting flux by available water and accounting for drag and drainage. The approximation uses one dominant incident bearing and a finite shoaling band. It does not resolve overturning air-water interfaces.

The short-wave solver has its own signed perturbation and speed field. It advects history by the current and applies hull pressure and timestamped impact sources. Foam and propwash follow surface drift, with exponential losses. Wetness stays on the bed when water retreats. Four substeps bound the Courant number. Motion integrates at most 0.28 s per observed update after long presentation stalls. Foam decay uses elapsed committed time. Channel impulses that expire before any render update cannot be recovered from GPU history.

All shoreline history is presentation state. Restoring gameplay, recreating a device or reversing time reinitializes it. This solver never feeds GPU data back into the deterministic CPU force model.
