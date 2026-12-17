# Rigid animation cache

Record a Destruction collection once and deliver a separate animation-only game.
The offline film worker and browser consume the same sealed WebGPU build. No
solver guest, rigid bodies, navigation, project server or private inspection
endpoint is required by that game. The source project remains playable.

## From a project to a shot

Use a fresh shot directory. In the plugin repository the pinned SDK launcher,
registry helpers and the published materials are the only build dependencies.
Start Python from the Destruction directory with `PYTHONPATH=tests`.

```python
from pathlib import Path
from game import gb, start, stop
from bridge import scene
from cache import record, bake, sample, timeline, exposure, render

out = Path("take-one").resolve()
with gb.sandbox() as p:
    asset, binding, revision = scene(p, authored=True)
    run = start(p, revision)
    # Queue any deterministic inputs before recording.
    tape = record(p, asset, binding, run, revision=revision, end=100, seed=1)
    stop(p, run, 100)
    cut = bake(p, asset, binding, tape, out)

before = sample(tape, 50)
after = sample(tape, 51)
shots = [
    dict(id="crossing", startTick=0, frames=36),
    dict(id="rewind", startTick=80, frames=8, speed=-1),
    dict(id="repeat", startTick=60, frames=16, speed=.5),
    dict(id="hold", startTick=73, frames=4, speed=0),
]
sequence, ledger = timeline(cut, fps=24, shots=shots)
subframes = exposure(tape, sequence, frame=20, temporal=3)
delivery = render(cut, out/"fps24", fps=24, shots=shots, temporal=3, sampling_seed=0x0D35C710)
print(delivery["root"], ledger)
```

Set `sampling_seed` to the same unsigned 32-bit value when comparing shots across package builds. It fixes the renderer’s sample sequence independently of a changed plan identity. Keep the camera, frame rate, sample counts, resolution and passes fixed for a pixel comparison. Leaving it unset keeps the engine default.

For another scene supply the prepared asset, its actual runtime binding with
published Visuals, and a fresh tick-zero run. Pass the original material table
as `materials=` when publishing the cached game. The built-in examples use the
default static fixture environment with a dry, empty terrain. Set
`environment=`, `terrain=`, `eye=`, `focus=` and `fov=` for other compositions.
The default camera comes from the source at tick zero. A shot may specify
additional engine tracks for lenses, camera keys, exposure and lighting.

The collector queries authored Visuals and rigid transforms, including static
scenery. Every Driver with a Visual is tracked unless `actors=[...]` selects
additional tracks by ID alongside the collection. This includes the courier in
both road tests. The current scope is a single collection with root-level rigid
actors, constant scales, resident project geometry and authored primitive
scenery. Custom clip animation, arbitrary imported scene dependencies, particle
simulation, skinning and dynamic weather are outside this cache. Additional
trusted static authoring source can be passed as `extras=`. Keep solver logic
and interactive objects in the original project.

## Clocks, integrity and replay

- `record` advances the source run to `end` inclusive, in blocks of eight
  through the public `script.run`, `run.step`, `play.inspect` and
  `play.actors` operations. It checks full, exclusive visible ownership at
  each tick. The source run remains under the caller's control. The simulation
  and input ledger, per-tick digests, actor IDs, rigid positions in metres,
  XYZW rotations, visibility changes, separation ticks and stable event IDs
  are stored in `cache.json`. A missing visible pose means that track is hidden.
- The recorder reads the collection's committed journal on every tick,
  including the final tick. A script need not copy events into gameplay
  state. If more than 96 notices arrive during one tick, capture stops at
  the gap. Use the explicit `events="myLedger"` option for a pre-existing
  game-owned array with IDs, sequence, tick, point, kind and availability.
  Those arrays may see events one step later. The cue interval is half-open,
  so a crossing at the final recorded pose is available for inspection and
  re-edits. Include the following tick to hear it in a forward edit.
- `validate(tape, dependencies(p, asset, binding, seed=1))` checks a reloaded
  cache before use. The manifest binds the source revision, asset hash,
  binding, solver version, locked guest package version and archive hash,
  seed and 60 Hz sample clock. The integrity digest covers the full recording.
  A `cache.stale` diagnostic identifies the changed field. `bake` runs this
  check before publishing. Delivery is pinned to the resulting build and
  cache hash. Editing the live project never rewrites a sealed shot.
- For a fractional time `t`, the public film camera selects the committed
  snapshot at `ceil(t)` with interpolation `1 + t - ceil(t)`. The active set
  comes from that snapshot. Stable actors interpolate translation and
  orientation within their own local frames. New owners snap directly to
  their first committed pose. Retired actors disappear. `sample` follows
  that convention with shortest-arc normalized quaternion interpolation.
  It performs no simulation or event dispatch. Use `exposure` to request the
  centered, stratified shutter samples of an arbitrary frame.
- The cached game embeds only changed poses and visibility. A tick-zero
  scene supplies the initial state. The browser and native replay apply the
  same deterministic Driver changes from `cache.psy`. There are no Body or
  Extensions components. A seek replays cached decisions, never a live solve.
  Browser scrubbing stays silent. Sound belongs to the film edit.
- Use `frames`, `startTick` and constant `speed` per contiguous shot. Speeds
  from −8 to 8 include reverse and hold. Forward shots schedule each selected
  event ID at most once across the sequence, even on a repeated crossing.
  Reverse, hold and `muteEvents=True` shots schedule no triggers. At normal
  speed one source tick occupies 800 stereo sample frames. Each cue gets an
  explicit frame and integer offset in the 48 kHz master. The default maps
  break, restore and first landing to synthesized sounds. Supply `sounds=`
  and `audio=` to replace the mapping and cue definitions together.
- `render` submits a build-specific plan with `film.plan` and `film.render`,
  waits through the public MCP job API, then checks `film.verify`,
  `film.replay` and every page of `film.audio`. It returns the engine master
  folder. Use `encode(cut, delivery, out/"fps24")` for a verified local WebM.
  An optional `format="mp4"` selects the engine's configured MP4 adapter.
  Encoding is separate from in-engine rendering and never solves physics.

## Reproduce the proof

With the verified SDK, Node, Playwright and its browser available locally, run
from the package directory. Set `ENGINE` to the SDK launcher and `ENGINE_HOME`
to its directory. The Python authoring helpers use the plugin registry's
`tools/` directory. Keep all output in a new private project area.

```sh
"$ENGINE_HOME/scripts/with-env" python3 -B tests/cinema.py "$JOB/proof" --webm
```

Use `--scene bridge`, `--scene village` or `--scene asteroid` for one case.
Omit `--webm` to skip optional viewing copies and HTML review. Per case the
test emits the following evidence.

- `cache.json` contains every authoritative pose, the input recording and the
  source digest per tick. `playback.json` identifies the independent export
  at `cached/theatre/dist/web` and its model and material bindings.
- `browser/report.json` records the running WebGPU device, every cached
  digest, maximum pose deviation, save/restore continuation and scrambled
  seek results. The PNGs beside it are untouched browser captures.
- `fps24/` and `fps60/` contain the edits, cue ledger, playback evidence and
  measurements. `edit.json` gives the master path relative to
  `cached/theatre`. Both rates use a 180° shutter, with three temporal samples
  at 24 fps and two at 60 fps. The small 320 × 180 review films retain the
  original PNGs, scene-linear beauty EXRs, depth, object and material IDs,
  albedo, direct light, normals, motion and synchronized stereo PCM.
- `analysis.json` checks every object-ID image and a stated subset of deeper
  layers against the frame receipt. It compares six identical held poses
  across rates, including immediately before and after ownership changes.
  Shadow evidence uses changing direct light on stationary upward-facing
  receiver pixels. Motion checks require movement, cut resets and cross-rate peak speed
  agreement within 10% in pixels per second. The arch
  and bridge consist of joined blocks. The oblique asteroid supplies actual
  section faces. Its projected linear albedo distinguishes the exposed
  interior from the exterior even though both share a material ID.
- `result.json` reports the stale dependency probes, cross-rate match,
  repeat-event suppression and local costs. The landing cue is counted
  separately from restore events on distinct pieces.

The native collector favours inspectable evidence. The current CLI replays
the run for individual pose queries. Recording cost can grow faster than
shot length. Stage short clips, keep the original cache, and iterate cameras
and delivery rates on the sealed build. This helper uses integer frame rates
dividing 48 kHz, a 60 Hz source, at most 256 observed actors, and the public
script and scene budgets. It does not stream unbounded takes.
