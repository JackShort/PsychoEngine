# Controllers, split screen, multi-view rendering and stereo

This page covers several controllers on one machine, controller rumble from gameplay, rendering one committed frame from several cameras, local split-screen play and stereo output.

## Several controllers

The player polls every connected controller on each display frame. Nothing needs to be selected in a menu.

| Shell | Behavior with more than one controller |
|---|---|
| Portable interface (`platform.mjs`), the desktop player and network seat (`network/controls.mjs`) | Every controller drives the game. Buttons combine through the same action queue as the keyboard. Each stick axis takes the larger deflection. A portable game that declares `players` gives each controller its own player instead, as described under [Split screen](#split-screen). |
| DOM shell (`arcade.mjs`) | One controller is in use at a time. Press a button on another one while the first rests to switch. |

A controller that connects while a button is held, or with a stick off centre, stays silent until that control returns to neutral. Unplugging a controller releases only what it held. Unplugging the controller in use pauses the game, so that it does not go on without its player. With one seat that is the controller that gave the last input, unless a key, a button of the mouse or a finger did since. With several seats it is any controller that holds one. An online game goes on. A different device appearing on the same browser index is treated as a new controller.

`inspect().input.pads` in the portable shell and the desktop player lists the connected controllers with their browser index, device name, seat, whether they have been used and whether they expose a rumble motor. `changes` keeps the last 32 connect, join, rejoin and disconnect records.

### Names of the buttons

A game's controls name a button by its number, which goes by place: 0 is the lowest of the four on the right, on every make. What is printed there differs. It is A on an Xbox controller, Cross on a PlayStation controller and B on a Nintendo one. `u.game.controller` has the names of the controller that was used last, in every phase, on a page, in the desktop player and in an online seat:

```jsx
const pad = u.game.controller
{near && <text>{"Press " + (pad?.inUse ? pad.buttons[2] : "E") + " to open"}</text>}
```

| Field | Meaning |
|---|---|
| `family` | `xbox`, `playstation`, `nintendo`, or `other` for a maker the player doesn't know. Use it to choose pictures of the buttons. |
| `buttons` | The names of the 16 buttons in English, by number. A controller of an unknown maker gets those of `xbox`. |
| `inUse` | False once a key, a button of the mouse or a finger gave the last input. |
| `seats` | Only with several [seats](#split-screen): the `family` and `buttons` of each seat's controller, or `null`. |

It is `null` without a controller. The first one counts until another is used. As soon as a button is pressed on another controller, or in play its stick is moved, the names are those of that one. The make is known by the numbers of the USB maker and product, or by the device's name where a browser hides them.

Accept in a menu is always button 0 and Back is button 1, so on a Nintendo controller they are B and A.

The make belongs to the player and its screen. The simulation never sees it, so recordings and digests are the same with every controller. Don't send it to a `step`.

## Rumble

A world `step` can ask for rumble with `f.rumble`, which takes a list of requests.

```venom
@derive(std.Json)
pub struct State {}

@derive(std.Json)
pub struct Shake { pub strong: f64, pub weak: f64, pub ticks: u32 }

pub fn step(mut s: State, mut f: pe.Frame) {
    if f.pressed("fire") {
        let shakes: Vec<Shake> = [Shake { strong: 0.8, weak: 0.3, ticks: 12 }]
        f.rumble(shakes)
    }
}
```

| Field | Meaning |
|---|---|
| `strong` | Low-frequency motor, 0 to 1. Defaults to 0. |
| `weak` | High-frequency motor, 0 to 1. Defaults to 0. |
| `ticks` | Duration in 60 Hz ticks, 1 to 3,600. Required. A controller shakes for at most 300 ticks (5 seconds) for one request, so ask again for longer. |
| `seat` | Zero-based local seat, 0 to 3. Omit it to reach every controller in use. |
| `hand` | Optional WebXR hand target: `"left"`, `"right"`, or `"both"`. Routes to the matching WebXR controller's `gamepad.hapticActuators[0].pulse` (and falls back to connected gamepads when omitted or `"both"`). |

A tick accepts up to 64 requests. An unknown field, a value out of range or a 65th request rejects the tick like any other invalid step result, and nothing from that tick is committed.

Each request becomes one `haptic` event with the same fields in its detail. The request is never stored in the game state, so the state digest and a recording are identical with and without it. The event stream stays deterministic: a replay, a seek and a restore reproduce the same `haptic` events at the same ticks.

The page plays an event on the controllers of the named seat. It plays only cues from live play that are at most 12 ticks old. Replays, seeks, restores, a paused, hidden or unfocused player, an open modal and repeated state messages stay silent. Leaving play, opening a modal, hiding the window and changing the list of local seats stop any running effect. The `haptics` platform command with `{"enabled": false}` turns rumble off for the player and stores the choice in `localStorage`.

In a network game the seat is the peer's seat number. A cue with a seat shakes the controllers of that peer only. A cue without one reaches every peer.

Rumble uses the browser's `vibrationActuator.playEffect("dual-rumble")`, or `hapticActuators[0].pulse` on WebXR controllers and older browsers. During an active WebXR session, cues carrying `hand` (`"left"`, `"right"`, or `"both"`) pulse the matching headset controller(s). A controller with neither interface is counted under `unsupported` and skipped.

Limits of this version:

- Rumble is available in the world `step`, in plain and SDK games. A behavior cannot call `f.rumble`.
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

A renderer draw call accepts up to 16 views. Each must cover at least 8 by 8 display pixels. A view's internal size is its share of the resolve size, times `scale`. An invalid list rejects the draw call and nothing is drawn.

The local multiplayer limit is four seats. A gameplay step can therefore commit up to four cameras. A scene can also have up to 16 independent `RenderTarget` cameras for images on surfaces. The `render.capture` command accepts up to eight views for a still contact sheet and one camera for a clip.

Work is split like this:

| Done once for the frame | Done for each view |
|---|---|
| Scene extraction: crowd poses, prop instances, streamed clusters and models. A part that any view sees is kept and refined for the view that sees it largest. | Targets at the view's own size, cluster culling and the depth pyramid |
| Sun cascades, local shadow maps, the probe update and the particle simulation step | Temporal history, motion vectors and reprojection |
| Sky and weather state | Eye adaptation, froxel fog history, weather sprites around the eye |
| | Bloom, depth of field, motion blur, grading and output into the view's rectangle |

The sun cascades and the probe volume are placed once for all views. With one view they follow its target, as before. With several, they are centred between the targets and the near cascade grows until it reaches every target, up to the far cascade's 148 metres. Two views far apart therefore get coarser sun shadows than one view alone.

World-anchored interface nodes (`world={[x,y,z]}` and `surface={...}` panels) are projected and rendered into every view using each view's exact view-projection matrix, viewport, and scene depth texture. In split screen, screen-space HUD is still drawn once over the whole display; in stereo WebXR, flat 2D screen-space HUD is skipped during active play and projected onto a diegetic 3D headset panel whenever a menu, pause screen, dialog, or result screen is open.

Without `views`, `draw` takes the original single-view path. A frame with views cannot be combined with a film (offline) scene, and a render extension package draws only one view.

`renderer.viewLayout()` returns each view's display rectangle, internal size and history length. `renderer.viewPixels(k, resolved)` reads back view `k` as scene-linear RGB floats. `renderer.report()` lists each additional view's memory as `view1`, `view2` and `view3` under `allocations`.

### Cost

Measured on `bench-courtyard` and the battle demo at 1280 by 720 on this Mac (Apple GPU, Chromium WebGPU), with bloom, depth of field, motion blur and eye adaptation on. The figures are frame throughput, not paced frame time.

| Scene | Without `views` | One view in `views` | Two half views | Four quarter views |
|---|---|---|---|---|
| `bench-courtyard` | 6.6 ms | 6.8 ms | 6.7 ms | 9.2 ms |
| Battle demo (`demo`), crowd of soldiers | 9.1 ms | 9.0 ms | 10.9 ms | 19.7 ms |

Views share the extraction, shadows and probes, so two half-size views cost about as much as one full view in the courtyard. Each view culls and draws the geometry it sees, so a scene with large animated crowds pays more per view.

Each additional view at a quarter of the display adds about 24 MB of targets and history.

Single-view output is unchanged. The same ticks, clocks and cameras were replayed on the build before this work and on this one, for 21 shots across the battle demo and both bench scenes. Every final canvas, resolved HDR image and opaque HDR image was bit for bit identical.

| Scene | Shots | GPU p50, before | GPU p50, after | CPU p50, before | CPU p50, after |
|---|---|---|---|---|---|
| Battle demo | 7 | 7.04 ms | 7.01 ms | 0.99 ms | 0.99 ms |
| `bench-courtyard` | 7 | 5.05 ms | 5.04 ms | 0.16 ms | 0.14 ms |
| `bench-canopy` | 7 | 4.51 ms | 4.59 ms | 0.20 ms | 0.20 ms |

The figures are means over the shots of each shot's median, from four interleaved rounds per build. GPU pass timestamps are quantized at about 0.066 ms on this machine. The `bench-canopy` row is the one difference. In four separate runs this build measured 1.3 to 2.4 percent slower there, about 0.06 ms, all of it in the sky and forward pass. In one run with three builds interleaved, the build before this work and the structural commit that shares scene extraction between views both measured 4.30 ms and this build 4.37 ms. An identical copy of the earlier build measured 0.4 percent apart from it in another run. The images are bit for bit identical and no single-view pass records different work, so the cause was not found. It is within one or two timestamp ticks.

## Split screen

A scripted game with the portable interface can seat two to four players on one display. Each player gets a camera and an area of the screen, and every player's input travels in the one input record of each tick.

Declare the number of players in the game's controls, `play.controls`:

```json
{"move": true, "players": 2, "actions": [{"id": "fire", "key": "Space", "button": 0}]}
```

Player one is the keyboard, plus any controller that joins it. Players two to four are controllers. Each of them sends the same actions and sticks under its own names, with the suffix `P2`, `P3` or `P4`. Player two's stick arrives as `moveXP2` and `moveYP2` and its button as `fireP2`, so the step reads `f.input("moveXP2")` and `f.pressed("fireP2")`. Player one keeps the plain names. These are ordinary input axes. They are recorded, replayed and checked like any other, and the 48-axis limit of an input record applies to all seats together. A declared action whose name collides with another seat's name, such as `fireP2` beside `fire` with two players, is rejected.

A controller joins on its first press after it has been at rest. That press does not reach the game. Controllers fill players two to four first and then share player one with the keyboard. An unplugged controller's place stays reserved for the same device, which rejoins it without a press. Another controller takes a reserved place only when no other is free. `inspect().input.pads` lists the number of seats, each controller's zero-based seat and the reservations.

The world `step` gives one camera per player with `f.views`. Here `a` and `b` are the entities of the two players:

```venom
@derive(std.Json)
pub struct State {}

@derive(std.Json)
pub struct View { pub eye: [f32; 3], pub target: [f32; 3], pub fov: f32 }

priv fn behind(at: [f32; 3]) -> View {
    View { eye: [at[0], 4.5, at[2] + 6.0], target: at, fov: 50.0 }
}

pub fn step(mut s: State, mut f: pe.Frame) {
    let a = f.translation("a")
    let b = f.translation("b")
    f.views([behind(a), behind(b)])
}
```

| Field | Meaning |
|---|---|
| `eye`, `target`, `fov` | Required. `fov` is vertical, 5 to 155 degrees. `eye` and `target` must differ. |
| `roll` | Optional, in radians. |
| `cut` | Optional. Restart this view's temporal history, as after a teleport. |

The list holds up to four views and is committed with the tick, like `camera`, so a replay or a restored save shows the same split. The views are interpolated between ticks. A list of a different length starts in place. The list stays until a step gives a new one, and an empty list goes back to the single `camera`. A `camera` lock holds the list as it holds `camera`. A game that never calls `f.views` stores nothing new, so its state digests are unchanged.

| Players | Layout |
|---|---|
| 2 | Side by side on a landscape display, stacked on a portrait one |
| 3 | Two by two, the fourth corner left dark |
| 4 | Two by two |

While views are shown, world-anchored interface nodes (`world={[x,y,z]}` and `surface={...}` panels) render cleanly into every split-screen view using each view's own camera projection and depth buffer. Screen-space interface is drawn once over the whole display, so per-player HUD panels belong in the game's own layout. `inspect().metrics.presented.views` gives each view's display rectangle.

A rumble request with a zero-based `seat` reaches only that player's controllers. `seat: 1` is player two, so in the example below player two's button shakes only player two's controller.

```venom
@derive(std.Json)
pub struct SeatShake { pub seat: u32, pub strong: f64, pub weak: f64, pub ticks: u32 }

// in step
if f.pressed("fireP2") {
    let shakes: Vec<SeatShake> = [SeatShake { seat: 1, strong: 0.6, weak: 0.3, ticks: 12 }]
    f.rumble(shakes)
}
```

Limits of this version:

- Split screen needs the portable interface (`platform.mjs`) or the [desktop player](native-player.md). The DOM shell (`arcade.mjs`) keeps one seat. In a network game each peer is one seat and `players` has no effect.
- The keyboard always plays player one. There is no keyboard layout for a second player.
- A film sequence, an explicit presentation camera and the planar renderer show one view. While views are shown, a spring-arm request on `camera` is not solved.

## Stereo (WebXR)

A portable game can run full interactive VR in a WebXR headset with 6DoF controllers, articulated hand tracking, per-hand haptics, `local-floor` room-scale standing height, and diegetic 3D stereo UI. No physical headset was attached while this was built. Everything below was verified in unit tests and with simulated headsets and controllers in headless Chromium, as described under [What has not run on a device](#what-has-not-run-on-a-device).

### Entering, comfort, and keeping VR alive across menus

Browsers require a user gesture to open a WebXR session. Offer a button that triggers the `xr` platform command:

```jsx
<button id="enter-vr" xr="enter" onPress="xr">Enter VR</button>
```

```js
command("xr")                              // open a session (keeps VR alive across menu/pause/result)
command("xr", {exit: true})                // close the session
command("xr", {recenter: true})            // recenter horizontal position and heading (preserves local-floor height)
command("xr", {snapTurn: 1, angleDeg: 30}) // immediate comfort snap-turn (+1 right, -1 left)
command("xr", {comfort: {snapTurn: true, snapAngleDeg: 30}})
command("xr", {diegetic: {mode: "auto", distance: 1.5, width: 1.5, curvatureRadius: 2.0, segments: 8}})
```

To guarantee user-gesture validity when entering VR from portable UI (whose events normally round-trip through the worker), buttons carrying `xr="enter"`, `onPress="xr"`, or `action="xr"` are pre-flighted synchronously inside the browser's trusted `pointerup`, `keydown` (`Enter`/`Space`), or assistive `click` handler while transient user activation is still live. If a dynamic `command("xr")` ever hits a strict browser gesture rejection (`SecurityError` / `NotAllowedError`), the player marks `display.xr.pending = true` (`inspect().xr.pendingGesture`) and automatically consumes the next trusted gesture within 5 seconds.

`ui.game.display.xr` exposes `{supported, active, space, diegetic, hands, pending}` to JSX views. An embedding page can also call `enterXR(options)`, `exitXR()`, and `recenterXR()` directly from `web/platform.mjs`. `inspect().xr` reports support, active space, diegetic panel pose, comfort settings, active laser pointer, errors, and session frame/haptic counters.

Sessions stay open across `menu`, `playing`, `paused`, `replay`, and `result` phases. Pausing or opening a dialog never kicks the player out of VR: the portable JSX interface is automatically projected onto a **diegetic 3D curved or planar headset panel** anchored 1.5 m in front of the viewer (with level horizon) at pause/menu entry. Set `diegetic.curvatureRadius: 0` for a flat panel, `diegetic.follow: "head"` to follow head yaw, or `diegetic.mode: "always"` / `"off"`.

### 6DoF controllers, hand tracking, haptics, and deterministic replay

On each XR frame `web/xr.mjs` reads `session.inputSources` in the active reference space (with comfort origin/yaw offsets applied):

- **6DoF poses**: left and right controller target-ray (`aim`) and `grip` poses (`position` and unit quaternion `orientation`), plus head pose (`head`).
- **Controller inputs**: `Gamepad` thumbstick axes, analog `trigger` and `squeeze` (`0..1`), button bitmask (`buttons`), and WebXR `selectstart`/`selectend`/`squeezestart`/`squeezeend` events (`select`, `squeezePressed`).
- **WebXR Hand Tracking**: when `"hand-tracking"` is exposed by the runtime, extracts `wrist`, `thumb-tip`, and `index-finger-tip` 6DoF poses plus thumb-to-index `pinch` strength (`0..1`) with Schmitt-trigger `pinching` hysteresis (`>= 0.72` engage, `<= 0.45` release).
- **Per-hand haptics**: gameplay `rumble` requests with `hand: "left" | "right" | "both"` route through `web/input.mjs` (`Haptics`) to each matching controller's `gamepad.hapticActuators[0].pulse(intensity, durationMs)`.

`web/input.mjs` (`XrInput`) quantizes every XR pose and axis (0.1 mm position, 1/10000 unit quaternion, 1/1000 analog levels) and pipes `xr` through the normal fixed-step simulation input journal (`packages/world/src/xr.blood`):

- `f.xr<T>()` inside `step` reads `{space, yawOffset, head, left, right}` into a struct `T` of your own, with normalized `aim.direction`, `grip`, `trigger`, `squeeze`, `thumbstick`, `buttons`, `select`, `squeezePressed`, `pressed`/`released` edges, and `hand` (`wrist`, `thumbTip`, `indexTip`, `pinch`, `pinching`).
- `f.input(name)` also gives normalized left-stick movement (`moveX`, `moveY`), right-stick look (`lookX`, `lookY`, or discrete comfort `xrSnapTurn` when `comfort.snapTurn` is enabled), right trigger/grip/A mapped to actions 0/1, left trigger/grip/X mapped to actions 2/3, and normalized XR axes (`xrLeftTrigger`, `xrRightTrigger`, `xrLeftSqueeze`, `xrRightSqueeze`, `xrLeftPinch`, `xrRightPinch`, `xrLeftStickX/Y`, `xrRightStickX/Y`).
- Non-XR games omit `xr` completely so their state serialization and digests are untouched. XR sessions record every quantized XR snapshot in the deterministic input journal, replaying and restoring bit-for-bit across native and Wasm.

### 3D laser-pointer interaction in VR

While a diegetic panel or world-space UI is active in VR, `XrInput` emits `xrRay` pointer and wheel events from the active input source:

1. **Controller aim ray** (`device: "xr-controller"`): uses the dominant controller's `targetRaySpace`; pressing trigger or `select` on the opposite hand automatically switches the dominant laser hand.
2. **Hand pinch ray** (`device: "xr-hand"`): uses the tracked hand's aim ray with pinch engage/release driving press/click/drag.
3. **Gaze cursor fallback** (`device: "xr-gaze"`): when a diegetic panel is open with no controllers or hands present, casts from the head pose forward vector.

The secondary controller button (`B` on right / `Y` on left, bit 5) sends `Back` to toggle pause/resume, and thumbstick Y scrolls scrollable containers under the active ray. `packages/interface/src/pick.blood` performs deterministic 3D ray-vs-surface intersection against curved/planar diegetic panels, world-space `surface={...}` panels, and `world={[x,y,z]}` billboards (respecting backface culling and committed terrain/physics occlusion) and renders a per-eye reticle quad at the hit point.

### How a frame reaches the headset

The session exists on the page, and the WebGPU device lives in the game worker. A WebXR session cannot be moved to a worker, and the player does not request an XR-compatible adapter. The WebXR/WebGPU binding (`XRGPUBinding`) therefore cannot be used, and the player takes this path instead:

1. On each headset frame the page reads the viewer pose and `session.inputSources`. Each eye becomes a position, an orientation, frustum tangents, display rect, and optional `floorOffset`.
2. The worker transforms any XR-space diegetic panel and `xrRay` pointer events through the same world-space stereo `Rig`, draws every eye side by side as views of one frame (including per-eye world-anchored and diegetic 3D UI), and copies the result into an `ImageBitmap` (keeping the page canvas as a mirror).
3. The page uploads the picture to a WebGL 2 texture and flips it into the session's `XRWebGLLayer`.

The page asks for a new picture only after the last one arrives. The 2D canvas transfer step works around a Chromium 147 crash when uploading a bitmap taken from a WebGPU canvas into WebGL.

### Reference spaces (`local-floor` with `local` fallback)

`Stereo.start` requests `"local"` as required and `"local-floor"` + `"hand-tracking"` as optional features. It acquires `"local-floor"` first for room-scale standing height (setting `floorOffset = 1.6` m so standing eye height aligns with `camera.eye`, while crouching lowers the viewpoint naturally) and falls back automatically to `"local"` (`floorOffset = 0`) if the runtime does not support `"local-floor"`. The reference space origin is turned to the camera's horizontal heading so the horizon stays level regardless of camera pitch or roll.

The renderer's `stereo` draw option replaces `views` and accepts up to 16 eyes. Each entry describes one eye.

| Field | Meaning |
|---|---|
| `position` | Metres in the reference space, within 1 km. |
| `orientation` | Unit quaternion `[x, y, z, w]` in the reference space. |
| `tangents` | Frustum edges at unit distance: left, right, bottom, top. |
| `rect` | Left, top, width and height of the eye's part of the picture, as fractions. |
| `floorOffset` | Optional standing floor offset in metres (`-10..=10`, default `0`; `1.6` for `local-floor`). |

A headset frame has no depth of field and no motion blur, whatever the grade asks for. World-anchored (`world={[x,y,z]}`), `surface={...}`, and diegetic 3D panels render into every eye using each eye's exact projection matrix and scene depth texture.

### What has not run on a device

These were tested in unit tests and with simulated `navigator.xr`, `XRInputSource`, `XRHand`, and `XRWebGLLayer` objects in headless Chromium on Apple Metal, not on physical headset hardware:

- real headset tracking latency, optical distortion, and comfort at 72–120 Hz;
- real device consent prompts and WebXR `hand-tracking` joint fidelity on Quest Browser / VisionOS / SteamVR;
- GPU cost at native headset resolutions (for example two 1832 by 1920 eyes).

## Tests

Run these from the repository root. `./scripts/with-env` finds the local Node, Playwright and Chromium.

```bash
./scripts/with-env venom test --release packages/world/src/haptics.blood
./scripts/with-env venom test --release packages/world/src/xr.blood
./scripts/with-env venom test --release packages/world/src/control_plan_tests.blood
./scripts/with-env venom test --release packages/interface/src/text_editing_xr_tests.blood
./scripts/with-env venom test --release packages/render/src/render_tests.blood
./scripts/with-env node --test tests/unit/pads.test.mjs tests/unit/xr.test.mjs
```

The browser test needs the player built into `target/client` and a web export of `tests/fixtures/bench-courtyard.venom` as `target/bench-courtyard`.

```bash
./scripts/with-env scripts/wasm.sh web
```

`tests/e2e/stereo.mjs` draws a headset-like pair of eyes on `bench-courtyard`, compares each eye with the same eye drawn alone, verifies `local-floor` standing alignment vs crouch displacement, checks eye/floorOffset validation, and exercises deterministic 6DoF XR controller/hand input on `Game.controls`.

`tests/fixtures/couch.venom` is a small game with one box to push and a button that rumbles. Export it and play it by hand:

```bash
./scripts/with-env python3 -B scripts/author.py tests/fixtures/couch.venom --engine target/release/engine --out target/couch
```

`tests/fixtures/split.venom` is a split-screen game for the keyboard and one controller. Export it to play it in a browser:

```bash
./scripts/with-env python3 -B scripts/author.py tests/fixtures/split.venom --engine target/release/engine --out target/split
```

`tests/e2e/desktop_split.py` plays the same fixture in the desktop player. Build the player with `scripts/native.sh` first.

```bash
./scripts/with-env python3 -B tests/e2e/desktop_split.py --out target/desktop-split
```

`tests/e2e/headset.mjs` opens a simulated `local-floor` headset session with 6DoF right controller and left articulated hand on the same export. It checks eye layout, upright layer presentation, 6DoF trigger gameplay input, pausing via controller B without closing VR, aiming the laser pointer at the curved diegetic 3D panel's Resume button to return to play with zero keyboard/mouse, and clean `exitXR()`.

```bash
REPORT=target/split ./scripts/with-env node tests/e2e/headset.mjs
```
