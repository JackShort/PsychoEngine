# Controllers, split screen and multi-view rendering

This page covers several controllers on one machine, controller rumble from gameplay, rendering one committed frame from several cameras, local split-screen play and stereo output.

## Several controllers

The player polls every connected controller on each display frame. Nothing needs to be selected in a menu.

| Shell | Behavior with more than one controller |
|---|---|
| Portable interface (`platform.mjs`) and network seat (`network/controls.mjs`) | Every controller drives the game. Buttons combine through the same action queue as the keyboard. Each stick axis takes the larger deflection. A portable game that declares `players` gives each controller its own player instead, as described under [Split screen](#split-screen). |
| DOM shell (`arcade.mjs`) | One controller is in use at a time. Press a button on another one while the first rests to switch. |

A controller that connects while a button is held, or with a stick off centre, stays silent until that control returns to neutral. Unplugging a controller releases only what it held. In the DOM shell, unplugging the controller in use pauses the game, as before. A different device appearing on the same browser index is treated as a new controller.

`inspect().input.pads` in the portable shell lists the connected controllers with their browser index, device name, seat, whether they have been used and whether they expose a rumble motor. `changes` keeps the last 32 connect, join, rejoin and disconnect records.

## Rumble

A world `step` can return `rumble` beside `sounds` and `events`.

```js
return {
  step(f) {
    const out = { state: f.state }
    if (f.pressed.fire) out.rumble = [{ strong: 0.8, weak: 0.3, ticks: 12 }]
    return out
  }
}
```

| Field | Meaning |
|---|---|
| `strong` | Low-frequency motor, 0 to 1. Defaults to 0. |
| `weak` | High-frequency motor, 0 to 1. Defaults to 0. |
| `ticks` | Duration in 60 Hz ticks, 1 to 300. Required. |
| `seat` | Zero-based local seat, 0 to 3. Omit it to reach every controller in use. |

A tick accepts up to eight requests. An unknown field, a value out of range or a ninth request rejects the tick like any other invalid step result, and nothing from that tick is committed.

Each request becomes one `haptic` event with the same fields in its detail. The request is never stored in the game state, so the state digest and a recording are identical with and without it. The event stream stays deterministic: a replay, a seek and a restore reproduce the same `haptic` events at the same ticks.

The page plays an event on the controllers of the named seat. It plays only cues from live play that are at most 12 ticks old. Replays, seeks, restores, a paused or unfocused page and repeated state messages stay silent, and leaving play stops any running effect. The `haptics` platform command with `{"enabled": false}` turns rumble off for the player and stores the choice in `localStorage`.

In a network game the seat is the peer's seat number. A cue with a seat shakes the controllers of that peer only. A cue without one reaches every peer.

Rumble uses the browser's `vibrationActuator.playEffect("dual-rumble")`, or the older `hapticActuators[0].pulse` when that is all a browser has. A controller with neither is counted under `unsupported` and skipped.

Limits of this version:

- Rumble is available from the world `step` result, in plain and SDK games. Behavior callbacks have no `c.rumble` call. That would change `crates/world/src/sdk/api.psy`, which is compiled into every SDK game and is part of its simulation id.
- Trigger motors are not addressed.
- No physical controller was attached while this was built. The tests drive the real browser polling path with synthetic `Gamepad` objects and a recording actuator.

## Several views of one frame

`Renderer.draw` accepts a `views` list in its options. Each entry is a camera with its own area of the display. Every view shows the same committed tick at the same `alpha`, so the views cannot disagree about the game.

```js
renderer.draw(game, JSON.stringify({scale: 1, alpha, seconds, views: [
  {eye: [-4, 3, 8], target: [-4, 0.5, 0], fov: 50, rect: [0, 0, 0.5, 1]},
  {eye: [4, 3, 8], target: [4, 0.5, 0], fov: 50, rect: [0.5, 0, 0.5, 1]},
]}))
```

| Field | Meaning |
|---|---|
| `eye`, `target`, `fov`, `roll` | The camera, as for a single view. `fov` is vertical, in degrees. |
| `rect` | Left, top, width and height as fractions of the display. Defaults to the whole display. |
| `orientation` | Optional unit quaternion `[x, y, z, w]`. It replaces the direction to `target` and `roll`. `target` still sets the focus distance and the lighting anchor. |
| `tangents` | Optional frustum edges at unit distance: left, right, bottom, top. They replace `fov` and the aspect ratio and may be off axis. |
| `cut` | Restart this view's temporal history, as after a teleport. |

The list holds at most four views. Each must cover at least 8 by 8 display pixels. A view's internal size is its share of the resolve size, times `scale`. An invalid list rejects the draw call and nothing is drawn.

Work is split like this:

| Done once for the frame | Done for each view |
|---|---|
| Scene extraction: crowd poses, prop instances, streamed clusters and models. A part that any view sees is kept and refined for the view that sees it largest. | Targets at the view's own size, cluster culling and the depth pyramid |
| Sun cascades, local shadow maps, the probe update and the particle simulation step | Temporal history, motion vectors and reprojection |
| Sky and weather state | Eye adaptation, froxel fog history, weather sprites around the eye |
| | Bloom, depth of field, motion blur, grading and output into the view's rectangle |

The sun cascades and the probe volume are placed once for all views. With one view they follow its target, as before. With several, they are centred between the targets and the near cascade grows until it reaches every target, up to the far cascade's 148 metres. Two views far apart therefore get coarser sun shadows than one view alone.

Interface nodes anchored in the world follow a single camera, so they are hidden while views are set. Screen-space interface is drawn once over the whole display.

Without `views`, `draw` takes the original single-view path. A frame with views cannot be combined with a film (offline) scene, and a render extension package draws only one view.

`renderer.viewLayout()` returns each view's display rectangle, internal size and history length. `renderer.viewPixels(k, resolved)` reads back view `k` as scene-linear RGB floats. `renderer.report()` lists each additional view's memory as `view1`, `view2` and `view3` under `allocations`.

### Cost

Measured by `tests/views.mjs` on `bench-courtyard` and the battle demo at 1280 by 720 on this Mac (Apple GPU, Chromium WebGPU), with bloom, depth of field, motion blur and eye adaptation on. The figures are frame throughput, not paced frame time.

| Scene | Without `views` | One view in `views` | Two half views | Four quarter views |
|---|---|---|---|---|
| `bench-courtyard` | 6.6 ms | 6.8 ms | 6.7 ms | 9.2 ms |
| Battle demo (`demo`), crowd of soldiers | 9.1 ms | 9.0 ms | 10.9 ms | 19.7 ms |

Views share the extraction, shadows and probes, so two half-size views cost about as much as one full view in the courtyard. Each view culls and draws the geometry it sees, so a scene with large animated crowds pays more per view.

Each additional view at a quarter of the display adds about 24 MB of targets and history.

Single-view output is unchanged. `tests/view-baseline.mjs` replays the same ticks, clocks and cameras on the build before this work and on this build, for 21 shots across the battle demo and both bench scenes. Every final canvas, resolved HDR image and opaque HDR image is bit for bit identical.

| Scene | Shots | GPU p50, before | GPU p50, after | CPU p50, before | CPU p50, after |
|---|---|---|---|---|---|
| Battle demo | 7 | 7.04 ms | 7.01 ms | 0.99 ms | 0.99 ms |
| `bench-courtyard` | 7 | 5.05 ms | 5.04 ms | 0.16 ms | 0.14 ms |
| `bench-canopy` | 7 | 4.51 ms | 4.59 ms | 0.20 ms | 0.20 ms |

The figures are means over the shots of each shot's median, from four interleaved rounds per build. GPU pass timestamps are quantized at about 0.066 ms on this machine. The `bench-canopy` row is the one difference. In four separate runs this build measured 1.3 to 2.4 percent slower there, about 0.06 ms, all of it in the sky and forward pass. In one run with three builds interleaved, the build before this work and the structural commit that shares scene extraction between views both measured 4.30 ms and this build 4.37 ms. An identical copy of the earlier build measured 0.4 percent apart from it in another run. The images are bit for bit identical and no single-view pass records different work, so the cause was not found. It is within one or two timestamp ticks.

## Split screen

A scripted game with the portable interface can seat two to four players on one display. Each player gets a camera and an area of the screen, and every player's input travels in the one input record of each tick.

Declare the number of players in the game's controls:

```js
const controls = {move: true, players: 2, actions: [{id: "fire", key: "Space", button: 0}]}
```

Player one is the keyboard, plus any controller that joins it. Players two to four are controllers. Each of them sends the same actions and sticks under its own names, with the suffix `P2`, `P3` or `P4`. Player two's stick arrives as `moveXP2` and `moveYP2` and its button as `fireP2`, so the step reads `f.input.moveXP2` and `f.pressed.fireP2`. Player one keeps the plain names. These are ordinary input axes. They are recorded, replayed and checked like any other, and the 48-axis limit of an input record applies to all seats together. A declared action whose name collides with another seat's name, such as `fireP2` beside `fire` with two players, is rejected.

A controller joins on its first press after it has been at rest. That press does not reach the game. Controllers fill players two to four first and then share player one with the keyboard. An unplugged controller's place stays reserved for the same device, which rejoins it without a press. Another controller takes a reserved place only when no other is free. `inspect().input.pads` lists the number of seats, each controller's zero-based seat and the reservations.

The world `step` returns one camera per player as `views`:

```js
return {state, actors, views: [
  {eye: [a[0], 4.5, a[2] + 6], target: a, fov: 50},
  {eye: [b[0], 4.5, b[2] + 6], target: b, fov: 50},
]}
```

| Field | Meaning |
|---|---|
| `eye`, `target`, `fov` | Required. `fov` is vertical, 5 to 155 degrees. `eye` and `target` must differ. |
| `roll` | Optional, in radians. |
| `cut` | Optional. Restart this view's temporal history, as after a teleport. |

The list holds up to four views and is committed with the tick, like `camera`, so a replay or a restored save shows the same split. The views are interpolated between ticks. A list of a different length starts in place. The list stays until a step returns a new one, and an empty list goes back to the single `camera`. A `camera` lock holds the list as it holds `camera`. A game that never returns `views` stores nothing new, so its state digests are unchanged.

| Players | Layout |
|---|---|
| 2 | Side by side on a landscape display, stacked on a portrait one |
| 3 | Two by two, the fourth corner left dark |
| 4 | Two by two |

While views are shown, interface nodes anchored in the world are hidden, because they follow one camera. The rest of the interface is drawn once over the whole display, so per-player panels belong in the game's own layout. `inspect().metrics.presented.views` gives each view's display rectangle.

A rumble request with a zero-based `seat` reaches only that player's controllers. `seat: 1` is player two, so in the example below player two's button shakes only player two's controller.

```js
if (f.pressed.fireP2) out.rumble = [{seat: 1, strong: 0.6, weak: 0.3, ticks: 12}]
```

Limits of this version:

- Split screen needs the portable interface (`platform.mjs`). The DOM shell (`arcade.mjs`) keeps one seat. In a network game each peer is one seat and `players` has no effect.
- The keyboard always plays player one. There is no keyboard layout for a second player.
- A film sequence, an explicit presentation camera and the planar renderer show one view. While views are shown, a spring-arm request on `camera` is not solved.

## Tests

Run these from the repository root. `./scripts/with-env` finds the local Node, Playwright and Chromium.

```bash
./scripts/with-env cargo test --locked -p world --lib -- arcade::haptics arcade::seats
./scripts/with-env cargo test --locked -p interface --lib controls
./scripts/with-env cargo test --locked -p player --lib lens
./scripts/with-env node --test tests/pads.test.mjs
```

The browser tests need the player built into `target/client` and three web exports under `target/`: the Four Banners battle demo as `demo`, and exports of `tests/fixtures/bench-courtyard.psy` and `tests/fixtures/bench-canopy.psy` as `bench-courtyard` and `bench-canopy`.

```bash
./scripts/with-env scripts/wasm.sh web
./scripts/with-env node tests/views.mjs
./scripts/with-env node tests/views.mjs --content=demo --apart=50 --out=target/views-demo
```

`tests/view-baseline.mjs` compares single-view images and timing with an earlier build. Build that build's player into `target/client-baseline` first, then save its images and compare.

```bash
./scripts/with-env node tests/view-baseline.mjs --clients=client-baseline --rounds=1 --save=target/view-baseline/base
./scripts/with-env node tests/view-baseline.mjs --clients=client-baseline,client --rounds=4 --against=target/view-baseline/base
```

`tests/couch.mjs` drives two virtual controllers through a sealed export of `tests/fixtures/couch.psy`. Write the export with `scripts/author.py` and pass its folder as `REPORT`.

```bash
./scripts/with-env python3 -B scripts/author.py tests/fixtures/couch.psy --engine target/release/engine --out target/couch
REPORT=target/couch ./scripts/with-env node tests/couch.mjs
```

`tests/split.mjs` plays the two-player fixture `tests/fixtures/split.psy` with the keyboard and one virtual controller.

```bash
./scripts/with-env python3 -B scripts/author.py tests/fixtures/split.psy --engine target/release/engine --out target/split
REPORT=target/split ./scripts/with-env node tests/split.mjs
```
