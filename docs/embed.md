# Embedding a web export

Serve the exported directory over HTTPS or localhost on the same origin as the host page. The module is in the export's versioned app directory. You can also copy just `web/embed.mjs` into your site's own JavaScript bundle and supply the export directory in `url`. Keep the complete worker module tree in the export.

```html
<div id="game" style="width: 100%; aspect-ratio: 16/9"></div>
<script type="module">
  import {mount} from '/scripts/embed.mjs'

  const container = document.querySelector('#game')
  const player = mount(container, {
    url: '/games/demo/',
    quality: 'standard',
    speed: 0,
    readyWhen: 'detail',
    onDeviceLost({tick}) { console.warn('Restoring graphics at tick', tick) },
    onEvent(event) {
      if (event.type === 'notice') console.warn(event.text)
      if (event.type === 'error') container.textContent = event.reason
    }
  })
  try {
    await player.ready
    player.setSpeed(1)
  } catch (error) {
    console.error(error)
  }
  // In a component, call player.destroy() when unmounting.
</script>
```

To use the export's own SDK, load its manifest, then import the versioned module. The module resolves its worker relative to itself when no URL is provided.

```js
const root = new URL('/games/demo/', location.href)
const manifest = await (await fetch(new URL('manifest.json', root))).json()
const {mount} = await import(new URL(manifest.files['embed.mjs'].path, root))
const player = mount(document.querySelector('#game'))
await player.ready
```

## Architecture boundary

`embed.mjs` is a **thin web page container** for mounting an exported PsychoEngine game inside a website, landing page, or interactive showcase — it is **not** an external JavaScript gameplay engine. Keep authoritative simulation (fixed-step game rules, state, timers, inventory, quests, UI state, input handling, and audio triggers) inside Psychoscript (`game.play` and `ui/game.jsx`), and use `embed.mjs` only for page lifecycle, viewport sizing, quality selection, host-declared parameter/trigger bridges, and sequence playback.

If you build gameplay simulation in host browser JavaScript outside `game.play`, you forfeit the engine's deterministic 60 Hz runtime and built-in subsystems:

- **Deterministic physics & scene queries** — rigid bodies, joints, capsule `moveAndSlide`, and synchronous `c.scene` rays/sweeps/overlaps ([physics](physics.md), [scene queries](scene-queries.md))
- **3D navigation & crowd steering** — baked navmeshes, dynamic obstacles, jump/climb links, and cooperative avoidance ([navigation](navigation.md))
- **Spatial audio & occlusion** — binaural HRTF, Doppler, air absorption, physics collider occlusion, diffraction, reverb zones, and portals ([spatial audio](spatial-audio.md))
- **NPC perception & utility AI** — line-of-sight/hearing/proximity sensing, typed memory, declarative policies, and scored spots ([NPC](npc.md))
- **Animation graphs, IK, FBIK & ragdolls** — state machines, blend trees, inertialization, two-bone IK, multi-effector FBIK, rig constraints, foot-planting, and active ragdolls ([animation graphs](animation-graph.md), [locomotion](locomotion.md))
- **Projected PBR decals** — entity-attached, shadow-receiving surface decals ([lighting depth](lighting-depth.md#decals))
- **Diegetic 3D world-space UI** — depth-tested, physics-occluded interactive `surface={...}` panels and `world={[x,y,z]}` markers ([portable UI](portable-ui.md#perspective-controls))
- **Replay, headless QA, multiplayer & offline film** — deterministic verification, `qa.playtest`, authoritative rollback/projected multiplayer, and `film.direct`

## Lifecycle

Each mount creates an independent module worker, transfers one canvas and allows one frame in flight. WebGPU and `transferControlToOffscreen` are required. The SDK leaves input mapping, menus, audio and fallback UI to the host.

- `player.canvas` is created and removed by the SDK by default. To supply your own unused canvas, pass `canvas` and size it in CSS. The host owns that element after teardown. Use a fresh canvas for a new mount because the original surface has already been transferred. After a graphics recovery the SDK shows the game on another canvas in the same place, because a browser may never show the old one again. `player.canvas` stays on top of it, invisible, and still receives focus and pointer events.
- `player.ready` resolves with `{build, device, quality, frame, tick}` after a successful draw. The raw worker `ready` event arrives earlier, after renderer initialization. The default `readyWhen: 'frame'` permits coarse assets. Use `'detail'` to wait for a draw after the current view's detail stream settles; if any optional mesh, material or sky download failed, `player.ready` includes `failedDetail` listing the failed pages alongside the emitted `notice` events. Use `readyWhen: 'detail-strict'` (or `{readyWhen: 'detail', strictDetail: true}`) to reject readiness if any visible detail page fails. Call `await player.retryDetail()` to clear failed detail entries and re-request them.
- `timeout` limits the whole start in milliseconds, up to the frame that resolves `player.ready`. Without it, a start fails when nothing has been heard from the runtime for 60 seconds, or for 75 seconds after its last `load` or `ready` event. Compiling shaders can take several minutes on a first visit. After a minute of it, the runtime sends `load` events with `slow: true` and a `caption` to show, and the start then fails only when 10 minutes pass without another one.
- `player.resize(width, height)` sets the viewport in CSS pixels and returns its backing dimensions. The SDK respects device pixel ratio and the chosen profile's bounds. Call `resize()` to resume automatic container sizing. Set `scale` in (0, 1] at mount to adjust internal resolution.
- `await player.setQuality('compact')` waits for graphics reconnection on the same game. `player.quality` reports the last confirmed profile: `standard`, `compact` or `mobile`. [Mobile](mobile.md#quality-tiers) loads Compact's content with smaller renderer targets and no lens passes. Detail can continue streaming afterward.
- `player.setSpeed(0)` keeps drawing with simulation paused. The speed range is 0–2, default 1. `player.setActive(false)` suspends scheduling after startup. Resume with `setActive(true)` without advancing by the whole hidden interval.
- Supply a fixed `camera` with `eye`, `target` and `fov`, or use the synchronous `frame({now, elapsed, width, height})` callback. Return any of `camera`, `clip`, `cut`, `input`, `pulse`, `interface` and `time`. Use the exported project's input and UI schemas. `now` is the animation timestamp in milliseconds. `elapsed` and an optional explicit presentation `time` are seconds. Omit `time` to use simulation time.
- `onEvent` receives worker events including `load`, `world`, `ready`, `state`, `frame`, `statistics`, `notice`, `recovering`, `recovered` and terminal `error`. `onDeviceLost` runs when graphics recovery begins. A graphics profile change can also emit `recovered`. The worker attempts at most two device recoveries. Terminal failures release resources and reject outstanding requests.
- `player.destroy()` cancels startup, detaches resize and animation callbacks, terminates the worker and rejects pending operations. It is safe to call repeatedly.

## Camera depth

A single live 3D view uses a Reverse-Z depth buffer and defaults to a near plane of 0.07 m and a far plane of 490 m. Set `clip` to extend the far plane beyond 490 m for aerial or overview cameras, or to tighten the clip range. Moving the near plane outward as far as the closest visible object allows provides even more depth precision at extreme distances.

```js
const player = mount(container, {
  camera: {eye: [0, 600, 530], target: [0, 0, 0], fov: 49},
  clip: [12, 1600]
})
```

Both distances are in metres along the camera's forward axis. A `clip` pair returned from `frame()` overrides the mount setting for that frame. Set it alongside `camera`. The renderer requires `near >= 0.01`, `near * 1.0001 <= far <= 10000` and `far / near <= 100000`. Split views and headset views use their own projections. Offline film shots keep their existing `filmClip` option.

## Game controls

The following bridge is conditional on a matching Wasm player. Older builds can render while rejecting unavailable controls. The SDK reports errors directly. It does not synthesize parameter values or simulate sequence playback on the page.

| Async SDK method | Synchronous Wasm Game call | SDK result |
| --- | --- | --- |
| `describeParams()` | `describe_params()` | Parsed parameter and trigger declarations, slots and live values |
| `setParam(name, value)` | `set_param(name, valueJson)` | Accepted tick |
| `setParamPreview(name, value)` | `set_param_preview(name, valueJson)` | Immediate presentation override |
| `clearParamPreview(name?)` | `clear_param_preview(name)` | Removes an override, or all overrides when omitted |
| `trigger(name, payload = null)` | `trigger(name, payloadJson)` | Accepted tick |
| `sequence(request)` | Native sequence methods below | Parsed status or sample |

Use finite JSON values. The game validates the project-specific names, types and supported operations. Requests issued before readiness wait for `player.ready`. Await acceptance before scheduling dependent work. An accepted tick alone does not indicate that a frame has been presented.

For example, a project declaring a host-writable `fuse.progress` parameter and an `explosion` trigger can preview the fuse while paused. Commit and trigger once when playback resumes.

```js
player.setSpeed(0)
await player.setParamPreview('fuse.progress', 0.75)
// During scrubbing, send the next preview value on each change.
// To cancel, call await player.clearParamPreview('fuse.progress').
await player.setParam('fuse.progress', 1)
const tick = await player.trigger('bunker.ignite', {source: 'host'})
player.setSpeed(1)
```

Preview writes update the following draw without advancing the simulation or entering replay history. A committed write clears that parameter's preview. Both committed writes and triggers enter the journal for the next simulation tick, so a paused game must advance to apply them. Until then `describeParams()` still gives the old `value` and adds the new one as `pending`.

For a host that already owns a Wasm Game instance, `import {gameControls} from './embed.mjs'` and call `gameControls(game)` to get the same methods without mounting a canvas.

## Sequence playback

The stock web player includes sequence playback. For a custom web player, include `cinema` in `--plugins` when building the export. Players built without it report that sequence playback is unavailable.

Sequence parameter tracks appear in `sample.params`. Read this field to present an authored value at the current frame. Seeking and stepping leave the game's parameter state unchanged. The Venom player's `Game.params()` returns game values directly, while the Rust player also reports parameter metadata and trigger counts. A sample's `triggers` array reports sequence crossings on both players.

Pass one request object to `await player.sequence(request)`. Wasm owns the sequence clock, interpolation and event evaluation. The SDK translates requests to these methods.

| Request | Game method | Result |
| --- | --- | --- |
| `{op:'load', sequence:doc}` | `load_sequence(JSON.stringify(doc))` | Paused status at frame zero |
| `{op:'play'}` or `{op:'pause'}` | `sequence_play()` or `sequence_pause()` | Status |
| `{op:'status'}` | `sequence_status()` | Status, or `{loaded:false}` |
| `{op:'seek', seconds:0.5}` | `sequence_seek(0.5)` | Sample |
| `{op:'seek', frame:12.5}` | `sequence_seek_frame(12.5)` | Sample |
| `{op:'speed', rate:-1}` | `sequence_set_speed(-1)` | Status, signed rate from −8 to 8 |
| `{op:'loop', looping:true}` | `sequence_set_looping(true)` | Status |
| `{op:'step', seconds:0.025}` | `sequence_step(0.025)` | Sample, delta from 0 to 10 seconds |
| `{op:'clear'}` | `sequence_clear()`, then `sequence_status()` | `{loaded:false}` |

```js
const doc = {
  version: 1,
  fps: [24, 1],
  shots: [{id:'opening', range:[0, 96]}],
  markers: [{frame:48, label:'midpoint'}]
}
await player.sequence({op:'load', sequence:doc})
await player.sequence({op:'seek', frame:12})
player.setSpeed(1)
await player.sequence({op:'play'})
```

A shot can [follow and look at things](cutscenes.md#follow-look-at-and-focus-on-things) by the same fields as in a cutscene. `dampingFrames` and the fields for focus have no effect here, and neither do `gain` tracks. [`framing`](cutscenes.md#keep-two-things-in-the-picture) and [`stabilization`](cutscenes.md#look-straight-down) work, but a sequence of the page keeps nothing from frame to frame. So `transport` is no better here than the axis it starts with. Use `worldUp`. It can also have [lights of its own](cutscenes.md#light-a-shot).

A game can play [cutscenes](cutscenes.md) of its own. If the page has a sequence loaded, the page's one has the picture. The game's stays in the state, moves only when the game's ticks do, and shows again after `clear`.

While loaded, the sequence owns the simulation even during a pause or after reaching the end. The worker uses the evaluated camera, lighting, alpha and seconds for each draw. Ordinary gameplay stepping resumes after clearing. Successful worker resets and restores also clear playback.

In a mount, the worker automatically steps a playing sequence once per scheduled draw, using elapsed time multiplied by the host speed. For manual stepping, set `player.setSpeed(0)`, keep the sequence playing, and call `step` with the desired delta. The direct `gameControls(game)` adapter always leaves scheduling to the caller. Use `seek` for exact positioning while paused. Supply either seconds or a frame, never both.

Status contains the current `sample` when loaded, and as `subtitle` the [line](cutscenes.md#subtitles) of the frame. It is a text, one for each language, or null. The page draws it. Samples include track values and arrays of `cues`, `markers` and `triggers`. Mounted hosts receive `onEvent({type:'sequence', frame, seconds, cues, markers, triggers, finished})` when a step crosses events or finishes playback. Seeking and reading status do not dispatch these events. The host decides how to present cues.

A loop includes the destination frame and excludes the starting frame. When a step crosses frame zero, each event list follows playback order, including in reverse. Events sharing a frame keep their authored order. Each authored row appears at most once per step, even if a large step spans multiple revolutions. For example, with markers at frames 0, 1, 4 and 9 in a ten-frame loop, a forward step from 8.5 to 1.5 reports 9, 0 and 1. A reverse step from 1.5 to 8.5 reports 1, 0 and 9 unless the destination shot mutes reverse events.

## Verification

Run `./scripts/with-env node --test tests/unit/embed.test.mjs` for the bridge, worker dispatch and lifecycle tests. `tests/e2e/graphics-loss.mjs EXPORT` drives an embedded game in a real browser through device recovery and a quality change. Check resizing by hand after a change to it.
