# Spatial audio and occlusion

Add `play.audio.graphMix.spatial` to place positional sounds in three dimensions. The block opts the native graph mixer and the continuous stream into a head model for headphones, distance models, air absorption, Doppler shift, occlusion measured against the physics world and sound that travels between reverb zones through openings. Without the block the mixer keeps its stereo panner and every mix, report and request fingerprint is the same as before.

Everything here runs in the deterministic mixer described in [Procedural sound](audio.md). The same request gives the same samples natively and in WebAssembly.

```json
"graphMix": {
  "spatial": {
    "panning": "binaural",
    "distance": {"model": "inverse", "min": 1, "max": 60, "rolloff": 1},
    "occlusion": {
      "materials": {"masonry": {"transmission": 0.08, "lowpass": 700}, "oak": {"transmission": 0.3, "lowpass": 1800}},
      "surfaces": {"wall-north": "masonry", "door": "oak"}
    },
    "portals": [{"id": "doorway", "zones": ["hall", "vault"], "center": [4.5, 1.5, 0], "halfExtents": [0.5, 1.5, 1]}]
  },
  "zones": [
    {"id": "hall", "center": [0, 1.5, 0], "halfExtents": [4.5, 1.5, 4], "fade": 0.5, "send": 0.15, "room": 0.2, "damping": 0.7},
    {"id": "vault", "center": [9, 1.5, 0], "halfExtents": [4.5, 1.5, 4], "fade": 0.5, "send": 0.6, "room": 0.95, "damping": 0.15}
  ]
}
```

## Listener settings

| Field | Default | Meaning |
| --- | --- | --- |
| `panning` | `binaural` | `binaural` renders for headphones. `pan` keeps the equal-power stereo fold for loudspeakers. |
| `headRadius` | 0.0875 | Metres, 0.05–0.15. Sets the interaural delay and the shadow corner. |
| `speedOfSound` | 343 | Metres per second, 100–2000. Used by the head model and Doppler. |
| `distance` | none | Default distance model of every source. Without one a source keeps the legacy `range` curve. |
| `air` | 1 | Scale of air absorption, 0–8. Zero turns it off. |
| `doppler` | 1 | Scale of Doppler shift, 0–4. Zero turns it off. |
| `occlusion` | on | Materials, rays and budget. See below. |
| `portals` | none | Up to 32 openings between zones. See below. |

A listener key may add `velocity` in metres per second. Without one the mixer takes the listener's velocity from the movement between keys. A `cut` key has no velocity.

## Source settings

A graph, a cue alias or one trigger can carry a `spatial` object. Each level replaces only the fields it names: trigger over alias over graph over the listener defaults.

| Field | Meaning |
| --- | --- |
| `panning` | `binaural` or `pan` for this source. |
| `distance` | `{model, min, max, rolloff}`. |
| `air` | Air absorption scale, 0–8. |
| `doppler` | Doppler scale, 0–4. |
| `occlusion` | How much of the measured obstruction applies, 0–1. Zero also skips the rays. |
| `reverb` | Scale of the send into the source's zone, 0–4. |

A trigger may also give `velocity: [x,y,z]` in metres per second, up to 1000. The source leaves `at` in a straight line at that velocity. Only a sound with `at` is positional. A sound without a position plays as before.

```js
c.sound("siren", {at: [40, 2, -6], velocity: [-22, 0, 0], spatial: {doppler: 1, distance: {model: "inverse", min: 2, max: 200}}})
c.sound("engine", {instance: "truck", at: [0, 1, 0], velocity: [8, 0, 0]})
c.moveSound("truck", [4, 1, 0], {velocity: [8, 0, 0]})
```

`c.moveSound(instance, at, {velocity, offsetSamples})` moves a playing continuous instance. It glides to the new place over the next 256 samples and then follows the given velocity, or stays there without one. Call it each tick for a source that turns.

### Distance

`min` is the reference distance (0.01–10000 m), `max` the distance beyond which the level stops falling (up to 100000 m) and `rolloff` the steepness (0–16, or 0–1 for `linear`). The distance `d` is clamped to `min`–`max` first. The definitions match OpenAL and Web Audio.

| Model | Gain |
| --- | --- |
| `inverse` | `min / (min + rolloff × (d − min))` |
| `linear` | `1 − rolloff × (d − min) / (max − min)` |
| `exponential` | `(d / min) ^ −rolloff` |
| `range` | The legacy curve `1 / (1 + (d / range)²)` with the source's `range`. This is the default when no model is given. |

### Air absorption

High frequencies are lost with distance. The mixer fits the pure-tone loss of ISO 9613-1 at 20 °C and 50 % humidity, which grows close to the square of frequency (29.4 dB per kilometre at 4 kHz), with a second-order low-pass. Its corner is `sqrt(3 / (1.8375e-9 × d × air))` Hz: about 20 kHz at 4 m, 4 kHz at 100 m and 1.3 kHz at 1 km. A test mixes noise at 100 m and 300 m and holds the loss at 2, 4 and 8 kHz to the standard within a fifth plus 0.8 dB.

### Doppler

The playback rate is multiplied by `(c − v_listener · n) / (c − v_source · n)` where `n` points from the source to the listener. A finite clip that moves keeps a longer voice slot for the slowest rate it could reach. The ratio is limited to 0.5–2 and to the range the declared speeds allow. A sound that follows a [sound cursor](sound-cursors.md) is never shifted, so its source position stays exact.

## The head model

`binaural` uses a parametric head model, not a measured data set. It follows the structural model of Brown and Duda (IEEE Transactions on Speech and Audio Processing, 1998):

- **Interaural delay.** Woodworth's rigid sphere formula, `(a / c) × (θ + sin θ)` for the far ear, applied with a fractional delay line. At 90° and the default head it is 0.66 ms.
- **Head shadow.** A one-pole, one-zero filter per ear whose high-frequency gain runs from +6 dB facing the source to −20 dB at the far side, with the corner at `c / a`.
- **Pinna.** Five short reflections whose delays depend on elevation and whose gains depend on azimuth, giving notches between 6 and 17 kHz that rise as the source rises.
- **Rear.** A source behind the head loses up to 30 % more high frequencies in both ears.

The model was chosen over a measured set for three reasons. It needs no data file, so nothing new ships and no licence notice is required. It is a handful of multiplications per sample, so 32 voices stay cheap and the arithmetic is the same on every target. And it has no measurement grid, so a moving source never crosses between measured directions. A measured set gives better elevation and front-back cues for a listener whose ears resemble the measured ones. Left-right position, which carries most of localisation, is equally well served by the model.

The tests in `crates/world/src/audio/acoustics/tests.rs` hold the model to these cues:

| Cue | Measured in the test |
| --- | --- |
| Interaural delay | Equal to the Woodworth value at every 15° from ahead to the side, mirrored on the other side. The lag measured in rendered noise agrees to one sample. |
| Level difference | Under 3 dB between 150 and 400 Hz at every angle. Between 5 and 8 kHz it grows by more than 1 dB at each 20° step to 60° (18 dB there) and stays above 12 dB to the side. |
| Front and back | The same source behind arrives with the same delay and at least 1.5 dB less energy between 6 and 12 kHz in both ears. |
| Elevation | The deepest pinna notch climbs from about 9.7 kHz at −30° to 17 kHz at +60°. |

Use `"panning": "pan"` for loudspeakers. Headphone rendering over loudspeakers sounds thin because the two ear signals mix in the air.

## Occlusion

A sound behind geometry is quieter and duller. Each obstacle between the listener and the source multiplies the direct path by its material's `transmission` and leaves a low-pass at its `lowpass` corner. Several obstacles in a row multiply, up to eight per ray, and the lowest corner applies.

| Field | Default | Meaning |
| --- | --- | --- |
| `enabled` | true | False skips every ray. |
| `materials` | none | Up to 64 named `{transmission 0–1, lowpass 20–20000 Hz}`. `lowpass` defaults to 900. |
| `surfaces` | none | Physics body ID to material name. |
| `layers` | none | `[{mask, material}]`. The first rule whose mask shares a bit with the body's collision layer applies. |
| `default` | 0.12, 900 Hz | Any other body. |
| `terrain` | 0.03, 500 Hz | The ground. |
| `ignore` | none | Body IDs that never block, such as the player's own capsule. |
| `rays` | 5 | Rays per measurement, 1–9. The first goes to the source. The others fan out on a disc of `radius` around it so an edge closes gradually. |
| `radius` | 0.35 | Metres. |
| `clearance` | 0.5 | Hits this close to the source or the listener are ignored, so a source's own collider does not muffle it. |
| `budget` | 96 | Rays per simulation tick shared by every voice. |
| `smoothMs` | 90 | Time constant of the glide toward a new measurement. |
| `layer`, `mask` | all | Collision filter of the rays. |
| `diffraction` | off | `{enabled, margin, maxDetour, maxEdges}`. When `enabled: true`, estimates bent paths around blocking colliders' silhouette edges when direct sight is occluded and no portal connects source and listener (`margin` 0.02–2 m default 0.2, `maxDetour` 0.5–100 m default 16, `maxEdges` 1–8 default 4). |

A body is one obstacle however thick it is. Sensors never block.

### How it is measured

The mixer does not touch the physics world. Obstruction reaches it as `mix.acoustics` rows, so a mix stays a pure function of its request.

```json
{"voice": "siren-1", "tick": 12, "transmission": 0.08, "lowpass": 700, "portalTransmission": 1, "portalLowpass": 20000, "diffraction": {"edge": [5, 1.5, 0.9], "length": 9.8, "gain": 0.42, "lowpass": 1900}}
```

`voice` is the trigger's `id`, or the `instance` of a continuous sound. An instance that starts more than once can have two starts sounding at a time, the release of one and the next. `start` picks one, counted from 0 in time order. Without it a row belongs to the latest start at that time. Two rows for one start at the same sample are refused. A time is a `sample` or a `tick`. The value of the first row holds from the start of the voice, the last row holds to its end and values between rows are interpolated, then smoothed by `smoothMs`. Optional `diffraction` carries the diffracting silhouette edge position (`edge`), total bent path length (`length`), diffraction attenuation (`gain`) and low-pass cutoff (`lowpass`), steering the apparent virtual source toward the corner as direct sight closes. A voice with no rows is unobstructed. Up to 65536 rows fit in one request.

`audio.render` with a `run` writes these rows for you. During the private replay it casts rays from the camera to every positional voice through the [scene query](scene-queries.md) index of that tick, the same queries NPC hearing uses. The reply's `source.acoustics` reports `voices`, `rows`, `probes`, `rays`, `peakRaysPerTick`, `deferred` and `budget`.

Each tick the rays are shared out under `budget`. A voice that has just started is measured first, then the voices measured longest ago. With five rays and one opening a measurement costs seven rays, so the default budget measures 13 voices a tick and 32 voices about every third tick. A voice waits at most a few ticks for its first measurement and, since the rows are known before the mix starts, it begins already muffled. Results change on a 256-sample control lattice with linear ramps on every gain, corner and delay, so a wall edge never clicks.

In a release build on an Apple M-series laptop, measuring 32 voices behind a wall for 60 ticks under a budget of 40 rays took 1.1 ms in total, and mixing that second of 32 binaural voices took 64 ms.

For your own tools, `world::audio::Probe` does the same from Rust: `Probe::new(&bank, &request)`, `probe.tick(sample, eye, &physics, &terrain)` once per tick, then `probe.finish(&mut request)`. `world::audio::Tracer` measures one path.

A host that learns of each voice as it starts uses `Probe::live(&bank)` instead: `track` a trigger under a name, `moved` and `halt` it, `tick` as above and `drain` the rows after each tick. `observe` takes a game's sound packet and does the right one of the three. The browser player does this, as the next section describes.

## Zones and portals

A zone can describe its own room and its walls.

| Zone field | Default | Meaning |
| --- | --- | --- |
| `room` | 0.42 | Size of this zone's algorithmic reverb, 0–1 (when `ir` is omitted). |
| `damping` | 0.45 | High-frequency damping of the algorithmic reverb, 0–1. |
| `ir` | none | Optional deterministic partitioned FFT convolution reverb impulse response: a preset name (`"room"`, `"chamber"`, `"hall"`, `"cathedral"`, `"plate"`, `"vault"`, `"cavern"`), a procedural IR object (`{preset?, decay, damping, predelay, density, width, seed, maxSeconds, normalize, gain}`), or an imported WAV/stream asset (`{file, maxSeconds?, normalize?, gain?}`), bounded to 0.05–4.0 seconds at 48 kHz. |
| `wall` | 1 | Transmission of the zone's boundary where no portal opens, 0–1. Use it for a room with no colliders. Leave it at 1 when physics occlusion already measures the walls. |
| `wallLowpass` | 700 | Corner the boundary leaves, in Hz. |

A portal is an axis-aligned opening: `{id, zones, center, halfExtents, gain}`. `zones` names the two zones it joins, or one zone that it opens to the outside. `gain` (0–1, default 1) is how open it is. When one of its zones is [tied to an entity](audio.md#rooms-that-follow-an-entity), the opening is given in that entity's space too, and moves, comes and goes with the room. With two tied zones it follows the first.

With `spatial`, a positional source excites every zone whose box or `fade` region contains it, using equal-power L2-normalized weights times each zone's `send` times the source's `reverb`. Crossing between zones smoothly crossfades wet sends across the boundary without resetting or cutting off the outgoing zone's reverb tail. Each zone has its own algorithmic or partitioned convolution reverb. The listener hears it in two ways:

- **Inside the zone** it is diffuse, at full level, fading out across the zone's `fade` distance.
- **Outside the zone** it radiates from the nearest point of the opening that leads to it. It is placed there by the head model, falls off with distance from the opening and passes through up to four openings in a row.

The source itself is heard on two paths. The direct path carries the measured obstruction. When the source is in another zone and the direct path is obstructed, a second path bends through the openings. It appears to come from the opening, is as long as the bent route and loses level and high frequencies with the angle it turns. It fades in as the direct path closes and out as it clears. The measurement casts rays along **every leg** of the portal chain — source to first opening, every intermediate leg between openings, and last opening to listener — so doors and barriers anywhere along a multi-hop corridor muffle the bent path too. When no portal route connects source and listener and `occlusion.diffraction.enabled` is true, the probe estimates bounded obstacle-edge diffraction around the blocking collider's silhouette, applying Fresnel extra-path-length attenuation, low-pass dulling and an apparent virtual source at the diffracting corner.

Sounds without a position, and every sound when `spatial` is absent, still feed the listener's own zone as described in [Procedural sound](audio.md).

## Measured example

`crates/world/src/audio/acoustics/scene_tests.rs` builds the scene at the top of this page with physics colliders and measures the mix. The listener stands in the hall facing the dividing wall. Levels are RMS in dB relative to full scale for the same one-second noise source. Right minus left is the level difference between the ears.

| Case | Level | 150–400 Hz | 4–8 kHz | Right − left |
| --- | --- | --- | --- | --- |
| Same room, 2 m ahead | −17.0 | −63.9 | −61.7 | 0.0 |
| Next room, in view through the doorway, 9.2 m | −28.5 | −77.8 | −74.7 | +12.1 |
| Next room, 9 m dead ahead behind the wall | −36.2 | −79.6 | −84.1 | +7.5 |
| The same with no portal declared | −66.9 | −98.9 | −131.9 | 0.0 |
| In view, oak door closed | −44.6 | −83.7 | −99.7 | +5.5 |
| Behind the wall, oak door closed | −52.5 | −88.1 | −110.4 | +2.4 |
| Behind the wall, vault reverb on | −29.6 | −75.9 | −79.1 | +8.9 |

The source behind the wall is heard from the doorway on the right, 7.7 dB below the source in view and 7.6 dB duller in the 4–8 kHz band than in the low band. Without the portal only the masonry's 8 % remains, dead ahead and 38 dB down. A clap behind the wall leaves the vault's long tail in the hall at −41.9 dB between 0.3 and 1 s, 8.2 dB louder in the right ear. Between 0.1–0.3 s and 0.5–1 s that tail falls 10.7 dB. A clap in the hall's own short room falls 50.8 dB over the same span.

Run it with `cargo test --locked -p world --features compiler --lib audio::acoustics -- --nocapture`.

## Reports

Each voice of a spatial mix reports `spatial`: `panning`, the starting `azimuth` and `elevation` in degrees, `distance`, `attenuation`, the lowest direct `transmission`, the loudest bent path `routed` and the lowest and highest Doppler `rate`.

## Live play in the browser

With a `spatial` block the browser player renders every positional graph sound in its audio worklet, with the same Rust code as the offline mixer. That holds for continuous graphs and for finite clips: a trigger with `at` no longer uses the browser's stereo panner. A sound with no position, and every sound of a bank with no `spatial` block, plays exactly as before.

A positional clip starts a one-shot voice in the stream. It reads the clip the bank baked, at the trigger's pitch times the Doppler ratio, and ends when the clip does. While neither the source nor the listener moves it is the offline mix sample for sample. Once either moves, the clip is read through a resampler that reserves headroom for the source's own speed and a listener at up to 60 m/s. A faster listener is clamped to that. One-shots and continuous voices share the stream's `graphMix.voices` and its processing budget. A one-shot costs 2 units.

### Live occlusion

A probe runs beside the simulation, in the player's worker. After each simulation step it reads the sound packets the game emitted, follows every positional voice and casts rays from the camera against the game's colliders under `occlusion.budget`. The rows go to the page with that step's state and from there to the stream as `{voice, obstruction: [transmission, lowpass, portalTransmission, portalLowpass]}` commands. `voice` is a name the player gives each positional start, so a sound that restarts under one `instance` keeps the measurements of its release apart. The first row travels with the start and applies from the same sample, so a voice never opens clear and then closes. That also holds for a sustained sound that starts again after a pause or when sound is switched back on: it takes its last row along. Later rows glide over `smoothMs`.

The probe reads the game and never writes to it. It is not part of the authoritative state, so state digests, recordings and replays are the same with it on or off. The live rows themselves are not recorded. `audio.render` measures a recorded run again from its replay, on every tick boundary, which the live probe only approximates when the simulation catches up several ticks in one step. `render.capture` with sound runs the probe on every tick too, with either backend.

Sounds the game starts with `sound(...)` are measured, and so is a cue that `audio.events` maps from a game event when the mapping gives it an `at`, with the mapping's `minTicks` spacing applied as the mixer applies it. If the probe cannot start, sound plays without occlusion.

A network peer runs the same probe on its page, beside `NetworkEffects`. It measures the committed sound events against the colliders of the peer's predicted game and times them by the confirmed tick, so a prediction that rewinds does not restart it. Those are the colliders the player sees, up to the room's `maxPrediction` ticks ahead of the sounds. The page compiles the player once and gives the same module to the game and to the audio worklet.

`streamInspect().active[]` shows each 3D voice's `obstruction` as it is heard now, zone walls included, and `once: true` for a one-shot.

### Reverb

The stream returns ten stereo lanes under `spatial`: the five buses, then the five again for 3D voices and zone returns. The page sends the first five to its own rooms as before. The second five take each bus's level and skip both of the page's rooms, because those voices already carry their zone's reverb. A positional source is therefore heard through its zone's room only, as in `audio.render`. Without zones it is dry: the built-in `reverb` room no longer applies to it.

### Film

The film mix runs the same page code offline, so under `spatial` it also renders positional clips and footfalls in the stream, with the camera keys as the listener. For a still camera the result equals `audio.render` of the same events sample for sample, zone reverb included, and two renders are identical. `tests/spatial-live.py` checks both. On a tracking shot the two are not sample-identical: the stream glides the listener between camera keys and reads a clip through its Doppler resampler while anything moves. How far they differ there has not been measured.

Film measures occlusion as well. While it builds the mix input, the film clock replays the take a second time and runs `Probe::live` along the cut. Each listener window, the frames heard from one shot, is measured every 800 film samples from that frame's camera eye against the colliders of the source tick the shot shows at that moment. A clip that rings across a cut is measured again in the next shot, against that shot's tick. When a later shot cuts back in the take and repeats a sound, the repeat is a clip of its own, measured in that shot. Each window spends at most `occlusion.budget` rays per 800 film samples. The replay only reads the world and must end on the take's recorded digest.

Every graph sound that starts with `at` is named in its event's `voice`, `film.v0`, `film.v1` and so on in mix order, and the stream plays it under that name. The input's `acoustics` holds the rows on the film clock:

```json
{"voice": "film.v0", "sample": 16000, "obstruction": [0.2, 1000, 1, 20000]}
```

`soundtrack()` queues each row on the stream at its sample plus the 432-sample guard, after the sound's own start. A sound's first row applies from its start, as in `audio.render`, so it never opens clear. A row between two equal neighbours is left out because the stream interpolates between rows. The input's `occlusion` reports `voices`, `rows`, `measured`, `rays`, `peakRaysPerTick`, `deferred`, `budget` and `unmeasuredShots`, and the plan's `mix.json` keeps it. A mix holds up to 32768 rows.

A bank with no `spatial` block, or with `occlusion.enabled: false`, gets no `voice`, `acoustics` or `occlusion`, and no second replay. Its mix input and master are what they were before film measured occlusion.

A shot whose source time runs backwards cannot be served by one forward replay. It is listed in `unmeasuredShots`, and a voice heard during it keeps its last row. Sounds that follow a sound cursor use the browser's stereo panner and are not measured.

## Where it applies

| Path | Spatial rendering |
| --- | --- |
| `audio.render`, `SoundBank.mix` and `world::audio::render` | Complete, for finite and continuous sounds. Occlusion is measured during the replay of a run. |
| Graph sounds in the browser, live | Finite clips with `at` and continuous graphs are rendered by the same Rust code in the audio worklet: head model, distance, air, Doppler, portals and zone reverb. Occlusion is measured each simulation step. |
| Graph sounds in a network session | The same as live play, in both deterministic lockstep and server-projected (`mode: "projected"`) rooms. Each peer compiles the player WebAssembly module once for the Rust `AudioWorklet` and measures live raycast occlusion against its own game, as described under [Live occlusion](#live-occlusion). A page that is not a secure origin, such as a LAN address over plain HTTP, has no audio worklet, so the last row applies. |
| Graph sounds in film | The same renderer, offline. Occlusion is measured shot by shot from a second replay of the take, except during reverse shots. |
| WAV-file and preset cues, and sounds that follow a sound cursor | Unchanged. They use the browser's stereo panner and the legacy `range` curve. |
| Any sound when the audio worklet is unavailable | Positional clips fall back to the stereo panner. Continuous graphs are silent, as before. |

A web export keeps the audio worklet when the bank has a `spatial` block or a continuous graph.

## Checks

- `cargo test --locked -p world --features compiler --lib audio::acoustics` runs the model tests, the determinism checks and the measured scene. Add `-- --nocapture` for the tables.
- `node tests/e2e/spatial-audio-wasm.mjs target/client` mixes `tests/fixtures/spatial-audio.json` in the built Wasm player. A native unit test mixes the same file. Both must reach the digests stored in it: a two-second mix with Doppler, both panning modes, portals, zone reverb and obstruction rows, its effects stem, and a continuous stream rendered in packets as the audio worklet does.
- `python3 -B tests/spatial-audio.py --engine target/release/engine` authors a project with a boxed-in source, records a run and checks that `audio.render` measures the colliders during the replay, including a continuous sound that `moveSound` carries behind them.
- `python3 -B tests/spatial-live.py --engine target/release/engine --trace target/release/examples/trace --client target/client --browser` exports a game with a boxed-in source, steps it in a muted browser as the player's worker does and plays it through the real worklet at 48 kHz and 44.1 kHz. The clip behind the colliders must arrive quieter and duller than its mirror image in the open, a source to the right must be louder in the right ear, and the film mix must equal the Rust mixer. A cue mapped from a game event behind the colliders must be measured like a scripted one. It then opens the exported player itself and checks that a voice behind the colliders is heard obstructed. Last, `tests/spatial-network.mjs` plays the same game in a local room through the network package's own page and checks that every positional sound reached the worklet and that the three behind the colliders were obstructed. On the reference machine the boxed clip arrived 27 dB down and the right-hand source 15 dB louder in the right ear.
- `python3 -B tests/spatial-film.py --engine target/release/engine --client target/client --browser` exports a game with a boxed-in source and renders film masters of three shots: the second cuts back in the take and the third runs backwards. With occlusion the boxed clip must be at least 10 dB quieter and half as rough as with `occlusion.enabled: false` in both shots, the clips in the open must be sample-identical, two plans that differ only in title must render byte-identical masters, the reverse shot must be reported in `unmeasuredShots`, and the disabled plan's input must carry no `voice` or `occlusion`. On the reference machine the boxed clip arrived 27.8 dB down in both shots.
- `node tests/worklet-clock.mjs target/client` drives the worklet through device dropouts, with five outputs and with the ten of a spatial bank.

## Limits

- Occlusion sees colliders, not render meshes. A wall without a body does not block. Use a zone `wall` for that.
- Obstacle-edge diffraction (`occlusion.diffraction.enabled`) is opt-in and checks single-bounce silhouette bypasses around the primary blocking collider under `occlusion.budget`; live browser `AudioWorklet` forwarding through `web/audio-graphs.mjs` carries `[transmission, lowpass, portalTransmission, portalLowpass]` without separate edge coordinates, while native `audio.render` and Wasm `SoundBank` apply full virtual edge direction.
- Sound takes no time to arrive. Doppler comes from velocity alone.
- Film keeps each voice's last row through a reverse shot, as described under [Film](#film). Live occlusion only approximates the replay's, as described under [Live occlusion](#live-occlusion).
- In the browser the stream and the page's own clip voices each allow `graphMix.voices`, so a spatial bank can sound up to twice that many at once.
- A continuous sound that started before `fromTick` is replayed to the start of the take without its zone reverb, so a tail from before the cut is missing.
