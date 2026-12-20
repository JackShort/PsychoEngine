# Adaptive scores and room acoustics

A score can keep two stems in phase while the player changes rooms. A source in the next room can reach the listener through a wall or an open doorway. Gameplay chooses sections, listener poses and portal states. Audio computes the beat boundaries, checks the physical scene and drives continuous voices.

## Install a score

1. Start with a playable project and the installed Audio release. Review its pin with `plugin.tools`. Choose a new library name.
2. Read [hall.json](examples/hall.json). It plays two procedural stems and an oscillator. It requires no WAVs. The optional wall has the physical body ID `partition`.
3. Run [install.psy](examples/install.psy) with `script.run`. Supply `input.sha256` from the installed package and `input.args` containing the arrangement. Omit `input.commit` to obtain the generated script, graph definitions, workload and scene plan. Inspect those before applying them.
4. Run it again with `input.commit:true` and, optionally, `input.document` for a custom source ID. It saves the recipe with `plugin.apply`, then links the program and graphs in one `scene.patch`. The two revision IDs are returned. If linking fails, the saved document remains available.
5. Call the library once per simulation tick from the game script. [hall.psy](examples/hall.psy) is a complete example for an empty project. Existing games should retain their other state and merge the controller call into their own step.

```js
return {step(f){
  const hall = useLibrary("hall")
  const inside = f.tick >= 180
  const audio = hall.step(f, f.state.audio, {
    listener:{at:inside?[2,1,0]:[-2,1,0],room:inside?"nave":"street"},
    portals:{gate:f.tick>=90},
    section:inside?"crossing":"waiting"
  })
  return {state:{...f.state,audio}}
}}
```

Inspect `play.inspect.state.audio` to see the pending beat, last transition, probe hits, selected routes, attenuations and in-flight arrivals. The controller uses caller-owned serializable state. Restoring a game checkpoint retains that state. A changed arrangement has a distinct digest, so initialize it with an empty prior state.

## Authoring contract

The `arrange` method of `plugin.cook` accepts a version 1 document with `name`, `revision` and at least one of `music` and `acoustics`. Library, room, portal, stem, section and emitter names use up to 32 ASCII letters, digits and underscores and begin with a letter. Avoid object prototype names. Project asset and body IDs use normal engine IDs. The compiler returns a canonical `source` product and a report with the code and graphs under `install`. The generated library consists of bounded data and a fixed Psychoscript implementation.

When a graph reads project audio, submit the WAVs in `files`. Use entries such as `{"id":"drone","asset":"drone"}`. IDs must match. Supply `sha256` to check a specific file before compilation. The arrangement pins all loaded bytes. Replaying a saved document uses empty arguments and an additional `{"id":"recipe","document":"hall"}` input. A branch supplies a new `revision` and replaces `music`, `acoustics` or both. It records the parent SHA-256, accepts unused assets being removed and refuses different bytes under a retained ID. Choose a new ID for replacement audio. Thirty-two files fit in one authoring request including the recipe. For thirty-two WAVs, submit the full document in `args`.

The example installer refuses graph, parameter, script and library collisions. For an existing installation, compare the newly compiled `report.install` with the current bindings and stage explicit replacements. Retain unrelated graphs, parameters, SDK libraries and cues. The installer does not overwrite the game's own step script.

### Sources

- `{"type":"patch","node":"reed","controls":{"hz":220}}` plays an Audio instrument. `reed`, `glass` and `air` accept the controls in [synthesis.md](synthesis.md). Omitted controls use the instrument defaults.
- `{"type":"oscillator","hz":330}` produces a reference tone at 0.1–20,000 Hz.
- `{"type":"sample","file":"drone","start":0,"end":48000,"beats":2}` plays native sample frames in the half-open range. Omit `start` and `end` to use the entire file. Select at least four frames. Use mono or stereo PCM16 WAV at 8–96 kHz, up to 180 seconds per file and 8 MiB combined. Convert other recordings through `edit` and `plugin.bake` first. Pulse emitters play once. Other readers loop.

## Score clock

`music` defines one to sixteen named `stems`. A stem has a `source` and optional `pan` from −1 to 1. One to thirty-two `sections` assign gains from 0 to 2 to those names. Missing gains mean zero. Set `initial` to the section to play first. All stems start at the same sample and keep advancing, including silent stems. Each consumes a continuous voice.

| Field | Range and interpretation |
| --- | --- |
| `bpm` | 30–300, up to three decimal places |
| `beatsPerBar` | 1–16, default 4 |
| `quantizeBeats` | 1–64, default 1. Set to the meter to switch at a bar boundary |
| `offsetSamples` | 0–799 from the first active tick, default 0 |
| `fadeBeats` | Gain ramp in beats, default 1. Its duration must fit in 0–10 seconds |

A sample stem declares `beats` from 1 to 256. At 120 BPM, two beats occupy exactly one second. Both 44,100 source frames at 44.1 kHz and 48,000 at 48 kHz meet that requirement. Repairing a loop shortens it by the crossfade. Account for that duration when trimming. Off-tempo samples are refused unless `fitRate:true` explicitly allows playback-rate and pitch changes. The `readers` report gives playback rate, semitone change and per-loop timing error. Stretch offline for constant pitch. Prefer exact lengths for long scores.

The controller computes each boundary from the original sample anchor and integer milli-BPM. It rounds the absolute beat location once, avoiding the drift of summing rounded beat lengths. Call `sampleAt(beat,anchor)` or `boundary(now,anchor,quantum)` on the library to preview the clock. For the supplied example the first active tick is 1, the anchor is 917 and the next boundary is 24,917. A transition requested on tick 8 therefore changes gains on tick 31 at offset 117. The 0.25 beat ramp ends at sample 30,917.

Send `section` to change the pending destination or repeat the current section to cancel it. Optional `quantizeBeats` overrides the quantum for a new destination. `music:false` stops all stems and clears pending transitions. `music:true` restarts them on a new common anchor. The simulation and film share a 48 kHz timeline. The browser schedules ahead on its own output clock. Inspect late commands, clock rebases and actual voice starts when comparing wall-clock playback.

## Acoustic routing

Define one to sixteen `rooms` with `send` in 0–1 and either `size` in 0–1 or a convolution reverb preset `ir` (`"room"`, `"chamber"`, `"hall"`, `"cathedral"`, `"plate"`, `"vault"` or `"cavern"`). `size` blends a short damped algorithmic return and a larger, brighter algorithmic return with equal-power weights; `ir` routes the room through a deterministic zero-latency partitioned stereo convolution `reverb` node. `send` sets the wet level. When the listener enters a new room the wet gains ramp over `roomMs`. Both outgoing and incoming processors remain active, preserving their reverb tails.

Supply `listener.at` in metres and `listener.room` on every tick. The listener's `right` direction defaults to +X. Give `listener.body` to exclude its collision body. Choose the room from gameplay state or triggers. The library uses those explicit poses. For a camera-following mix, supply the camera pose in the same coordinate system.

Each of one to sixteen `emitters` needs a `source`, `room` and position `at`. `body` excludes the source's own collider. Adjust `gain` in 0–2, apparent `radius` in 0–50 m, `range` in 0.1–10,000 m and `reference` from 0.05 m to the range. Gain follows inverse distance beyond the reference distance and fades smoothly to zero at the range.

- A sustained source defaults to `enabled:true`. Change `sources.organ.enabled`, `at` or `room` on step. Changes persist.
- A pulse needs a sample source and `pulse:true`. Set `sources.organ.trigger:true` for a single tick. Its non-looping reader stops after the sample and `tailMs` for the returns, by default 1,200 ms and at most 10,000 ms. Re-triggering reuses the emitter's voice. Use separate emitters for overlapping events.
- `sources.organ.offsetSamples` can place an edge 0–799 frames into its tick. The controller delays each start and stop by the selected path's length divided by `speedMps`, 343 by default, with a range of 50–3,000. A pulse sent at sample 3,199 over 2 m arrives at sample 3,479. Up to 32 arrivals may be in flight per source. To keep changed paths from reordering edges, the queue emits at most one edge per tick. `adjustment` records any extra delay.

Use `barriers` keyed by physical entity ID, including `@terrain` when applicable. Each material has `lossDb` and `cutoffHz`. `unknown` describes unlisted hits and defaults to 18 dB and 1,250 Hz. `mask` selects collision layers. `terrain` defaults to true. Set `rays` to 1, 3 or 5 for direct or area probes. Hits attenuate successive layers of each ray. The fan combines transmitted powers, so partial cover gives intermediate levels. Each ray keeps up to eight results. Check `facts.hitLimit` and refine the scene mask if necessary.

A `portal` connects two rooms in either direction. Supply `from`, `to`, a waypoint `at`, optional initial `open`, `lossDb` and `cutoffHz`. The compiler enumerates simple paths up to four hops, with at most thirty-two portals and three alternative paths per room pair. Set `portals.gate` to a boolean to change its state. If the direct path is obstructed, the controller tests open routes that might be louder. It checks individual segments against the physical scene and uses the loudest transmitted path. The first waypoint supplies the apparent direction. A closed portal still allows transmission through materials on the direct path.

Probes run every `everyTicks` ticks, default 3 and range 1–60. Room, portal and gate changes can force a fresh reading. `motionMs` smooths direct controls over 0–1,000 ms, default 45. `roomMs` allows 0–10,000 ms, default 220. The reported `budget` includes graph units, sample bytes, parameters, voices, script bytes (up to 128 KiB) and a conservative ray count. Existing game logic shares the scene query allowance and the 384-unit continuous processor budget (128 global parameters). Check `audio.inspect`, `run.profile` and runtime voice counts after linking.

This is geometric, single-path propagation for gate timing. Ongoing gain, pan and filtering follow the current probe, while room `ir` presets run full partitioned stereo convolution. Listener assignment and portal changes remain explicit gameplay choices. For automatic obstacle-edge diffraction and listener-relative binaural portals on the spatial graph mixer, see [Spatial audio and occlusion](../../docs/spatial-audio.md).

## Sound in motion

Audio 0.2.0 can shift a sustained sound as its emitter and listener move. Try [flyby.json](examples/flyby.json) as the arrangement in the installation steps above and [flyby.psy](examples/flyby.psy) as the game's step script. The motor and its wake cross an open terrace at 69 m/s. Both voices share the path and retain their own synthesis state. No recording is required. The same arrangement is available under `examples.flyby` in the `describe` cook result.

Put `"doppler":{}` on any sustained emitter to enable the effect. Omitting it keeps the original pitch and consumes no additional parameter. The object accepts two optional numbers.

| Field | Meaning |
| --- | --- |
| `maxRatio` | Maximum upward ratio, from 1.01 to 2. The default is 1.5. The lower bound is its reciprocal. Both limits round inward to one part per million. |
| `smoothMs` | Sample ramp from the previous value in milliseconds, from 0 to 1,000. The default is 24. A stable target lets the ramp finish. |

For an imported loop, set `source` to `{"type":"sample","file":"motor"}` and supply that project's WAV to `arrange`. A single continuous reader advances faster on approach and slower on departure, including across loop boundaries. The original asset and any music stem sharing that file keep their original clocks. Filter source highs before large increases to reduce aliasing. A one-shot pulse has a fixed natural stop and tail. The compiler rejects `doppler` on pulses.

An oscillator shifts its frequency. The reed and glass patches shift oscillator frequencies and modulation depth together, the reed cutoff follows the tone, and the air patch shifts its resonance. The compiler checks every affected control across the full declared range. If it rejects a source near a limit, adjust that control or narrow `maxRatio`.

Supply both positions in metres on each 60 Hz tick. A source position holds until changed. For a teleport, include `cut:true` in that tick's source or listener options. A cut forces a new probe and targets unity pitch for one tick. The initial observation, coincident endpoints closer than 1 mm, and steps at or above 95% of the configured sound speed also target unity. Ramps still apply.

```js
const audio = useLibrary("flyby").step(f, f.state.audio, {
  listener:{at:ear, room:"terrace", cut:cameraJump},
  sources:{motor:{at:vehicle}, wake:{at:vehicle}}
})
```

Inspect `play.inspect.state.audio.sources.motor.doppler` when storing the returned state under `audio`. The record contains the committed tick, source `at`, listener `ear`, target `ratio`, `limited` flag and `reason`. Direct and portal observations include `sourceAwayMps`, `listenerTowardMps` and the `unclamped` ratio. Inspect the actual graph parameter ending in `_rate` with `runtime.audio` for the smoothed playback value. An inactive source keeps its last pose and sends no update.

The ratio is `(speedMps + listenerTowardMps) / (speedMps + sourceAwayMps)`. On a direct path, both velocities project onto the direction from the listener to the source. For a portal path, the listener uses the direction to the first waypoint and the source uses the direction away from the last waypoint. Opening a stationary door alone causes no pitch swing. Motion updates every tick using the most recently probed route, with no extra rays for velocity. A cut can trigger a probe earlier than `everyTicks`.

The model assumes stationary air and fixed portal locations. It estimates velocity from consecutive poses and uses current endpoint directions. It preserves the existing propagation delay for gate edges. It does not reconstruct the source pose at the earlier emission time, simulate sonic booms or propagate multiple paths at once.

Each moving voice adds one graph parameter and at most one extra command per tick. With Doppler enabled, the returned `audio.commands` counts the arrangement's commands on this tick. The controller gives existing starts, stops, room controls and score changes priority over new pitch targets. If the arrangement reaches 128 commands, `doppler.deferred` flags a deferred pitch change. On the next tick the controller tests the latest target again. The counter covers only this arrangement. Leave space for other gameplay events when composing controllers.
