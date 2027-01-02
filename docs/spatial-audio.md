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

A listener key may add `velocity` in metres per second. Without one the mixer takes the listener's velocity from the movement between keys. A `cut` key has no velocity. In play, clips and films the listener cuts where the game's camera does, and in the first tick, where that camera takes over from the scene's.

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

```venom
@derive(std.Json)
struct Distance { model: str, min: f32, max: f32 }

@derive(std.Json)
struct Spatial { doppler: f32, distance: Distance }

@derive(std.Json)
struct Passing { at: [f32; 3], velocity: [f32; 3], spatial: Spatial }

@derive(std.Json)
struct Engine { instance: str, at: [f32; 3], velocity: [f32; 3] }

@derive(std.Json)
struct Motion { velocity: [f32; 3] }

pub fn step(mut s: pe.Plain, mut f: pe.Frame) {
    if f.tick == 1u32 {
        f.sound("siren", Passing {
            at: [40.0, 2.0, -6.0], velocity: [-22.0, 0.0, 0.0]
            spatial: Spatial { doppler: 1.0, distance: Distance { model: "inverse", min: 2.0, max: 200.0 } }
        })
        f.sound("engine", Engine { instance: "truck", at: [0.0, 1.0, 0.0], velocity: [8.0, 0.0, 0.0] })
    }
    if f.tick == 30u32 { f.move_sound("truck", [4.0, 1.0, 0.0], Motion { velocity: [8.0, 0.0, 0.0] }) }
}
```

`f.move_sound(instance, at, options)` moves a playing continuous instance. Its options are `velocity` and `offsetSamples`. It glides to the new place over the next 256 samples and then follows the given velocity, or stays there without one. Call it each tick for a source that turns.

### Distance

`min` is the reference distance (0.01–10000 m), `max` the distance beyond which the level stops falling (up to 100000 m) and `rolloff` the steepness (0–16, or 0–1 for `linear`). The distance `d` is clamped to `min`–`max` first. The definitions match OpenAL and Web Audio.

| Model | Gain |
| --- | --- |
| `inverse` | `min / (min + rolloff × (d − min))` |
| `linear` | `1 − rolloff × (d − min) / (max − min)` |
| `exponential` | `(d / min) ^ −rolloff` |
| `range` | The legacy curve `1 / (1 + (d / range)²)` with the source's `range`. This is the default when no model is given. |

### Air absorption

High frequencies are lost with distance. The mixer fits the pure-tone loss of ISO 9613-1 at 20 °C and 50 % humidity, which grows close to the square of frequency (29.4 dB per kilometre at 4 kHz), with a second-order low-pass. Its corner is `sqrt(3 / (1.8375e-9 × d × air))` Hz: about 20 kHz at 4 m, 4 kHz at 100 m and 1.3 kHz at 1 km. In a test that mixed noise at 100 m and 300 m, the loss at 2, 4 and 8 kHz stayed within a fifth plus 0.8 dB of the standard.

### Doppler

The playback rate is multiplied by `(c − v_listener · n) / (c − v_source · n)` where `n` points from the source to the listener. A finite clip that moves keeps a longer voice slot for the slowest rate it could reach. The ratio is limited to 0.5–2 and to the range the declared speeds allow. A sound that follows a [sound cursor](sound-cursors.md) is never shifted, so its source position stays exact.

## The head model

`binaural` uses a parametric head model, not a measured data set. It follows the structural model of Brown and Duda (IEEE Transactions on Speech and Audio Processing, 1998):

- **Interaural delay.** Woodworth's rigid sphere formula, `(a / c) × (θ + sin θ)` for the far ear, applied with a fractional delay line. At 90° and the default head it is 0.66 ms.
- **Head shadow.** A one-pole, one-zero filter per ear whose high-frequency gain runs from +6 dB facing the source to −20 dB at the far side, with the corner at `c / a`.
- **Pinna.** Five short reflections whose delays depend on elevation and whose gains depend on azimuth, giving notches between 6 and 17 kHz that rise as the source rises.
- **Rear.** A source behind the head loses up to 30 % more high frequencies in both ears.

The model was chosen over a measured set for three reasons. It needs no data file, so nothing new ships and no licence notice is required. It is a handful of multiplications per sample, so 32 voices stay cheap and the arithmetic is the same on every target. And it has no measurement grid, so a moving source never crosses between measured directions. A measured set gives better elevation and front-back cues for a listener whose ears resemble the measured ones. Left-right position, which carries most of localisation, is equally well served by the model.

Tests of the model measured these cues:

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
| `budget` | 96 | Rays per simulation tick for the straight lines and the portals, shared by every voice. `diffraction.budget` comes on top. |
| `smoothMs` | 90 | Time constant of the glide toward a new measurement. |
| `layer`, `mask` | all | Collision filter of the rays. |
| `diffraction` | on | `{enabled, budget, margin, maxDetour, maxEdges}`. A blocked sound also comes [around the corner](#around-corners). `budget` 0–65536 rays per tick on top, default a quarter of `occlusion.budget`. `margin` 0.02–2 m default 0.2, `maxDetour` 0.5–100 m default 16, `maxEdges` 1–8 default 4. `{"enabled": false}` switches it off. |

A body is one obstacle however thick it is. Sensors never block.

Walls and corners are both on in every game that places its sounds in space. A sound that simply stops at a wall seems like a fault to a player, above all in a doorway, and measuring the way around costs little.

#### Around corners

A sound that something blocks is also heard around it: past a pillar, through a door, over a hill. That second path comes from the corner. It is the quieter and duller the longer the detour and the sharper the bend. It applies when no portal connects source and listener, since a portal has a path of its own.

- **The edges of the blocking body come first.** They give the exact way around a crate or a wall that stands alone. A way costs 2 rays for each edge that is tried, and a known edge is checked alone for the next 7 turns.
- **Otherwise the sound looks into the open.** This is for a hall that is one body, and for the ground. Each look is one ray from the listener or the source, in a fixed order without chance. Where two looks meet there is a way. It is pulled tight, checked each turn and moved along as somebody walks. It takes up to 48 rays to find one. A sound that has found its best way rests at 2 to 4 rays a turn, and one that finds none at 4 rays every eighth turn.
- **Changes glide.** A sound goes over to another way in a quarter of a second, and a way that something stands in fades out while it looks for the next. A sound that starts is at once as loud as it stays. It takes over the way of a sound that came from within 3 m of it before.

**What it costs.** One tick casts at most `occlusion.budget` rays for the straight lines and `diffraction.budget` for the corners, by default 96 and 24. What the straight lines leave over goes to the corners. They never take a ray from the straight lines, so those are measured as often as without them. When many sounds are blocked their turns go around, longest waiting first, and a sound keeps its last way until its next turn. With `"budget": 0` corners only get what is left over. In a hall of 32,000 triangles that is one body, 100 sounds of which about 30 are blocked took 0.26 ms a tick in a release build on a busy Apple M-series laptop, and 0.20 ms with corners switched off.

### How it is measured

The mixer does not touch the physics world. Obstruction reaches it as `mix.acoustics` rows, so a mix stays a pure function of its request.

```json
{"voice": "siren-1", "tick": 12, "transmission": 0.08, "lowpass": 700, "portalTransmission": 1, "portalLowpass": 20000, "diffraction": {"edge": [5, 1.5, 0.9], "length": 9.8, "gain": 0.42, "lowpass": 1900}}
```

`voice` is the trigger's `id`, or the `instance` of a continuous sound. An instance that starts more than once can have two starts sounding at a time, the release of one and the next. `start` picks one, counted from 0 in time order. Without it a row belongs to the latest start at that time. Two rows for one start at the same sample are refused. A time is a `sample` or a `tick`. The value of the first row holds from the start of the voice, the last row holds to its end and values between rows are interpolated, then smoothed by `smoothMs`. Optional `diffraction` carries the diffracting silhouette edge position (`edge`), total bent path length (`length`), diffraction attenuation (`gain`) and low-pass cutoff (`lowpass`), steering the apparent virtual source toward the corner as direct sight closes. A voice with no rows is unobstructed. Up to 65536 rows fit in one request.

`audio.render` with a `run` writes these rows for you. During the private replay it follows every positional voice, also one that a sound cursor plays, and casts rays from the camera through the [scene query](scene-queries.md) index of that tick, the same queries NPC hearing uses. It is the probe of [live play](#live-occlusion) with the same budget, so walls, portals and corners are heard as in the game. The reply's `source.acoustics` reports `voices`, `rows`, `probes`, `rays`, `peakRaysPerTick`, `deferred`, `budget` and `cornerBudget`. `peakRaysPerTick` is at most the sum of the two budgets. When a zone is [tied to an entity](audio.md#rooms-that-follow-an-entity), the replay also writes `mix.rooms`, and `source.rooms` counts its reports.

Each tick the rays are shared out under `budget`. A voice that has just started is measured first, then the voices measured longest ago. With five rays and one opening a measurement costs seven rays, so the default budget measures 13 voices a tick and 32 voices about every third tick. A voice waits at most a few ticks for its first measurement and, since the rows are known before the mix starts, it begins already muffled. Results change on a 256-sample control lattice with linear ramps on every gain, corner and delay, so a wall edge never clicks.

In a release build on an Apple M-series laptop, measuring 32 voices behind a wall for 60 ticks under a budget of 40 rays took 1.1 ms in total, and mixing that second of 32 binaural voices took 64 ms.

A host that learns of each voice as it starts uses `LiveProbe` in [probe_live.blood](../packages/sound/src/probe_live.blood) instead: `LiveProbe.new(bank)`, then `probe.measure(bank, game, tick, listener, events)` after each tick. It takes the game's sound packets, follows the voices that they start, move and stop, and returns the rows. `WorldHearing` in [live_cues.blood](../packages/sound/src/live_cues.blood) does this for the native player. The browser player does the same in its worker, as [Live occlusion](#live-occlusion) describes.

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

A test built the scene at the top of this page with physics colliders and measured the mix. The listener stands in the hall facing the dividing wall. Levels are RMS in dB relative to full scale for the same one-second noise source. Right minus left is the level difference between the ears.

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

## Reports

Each voice of a spatial mix reports `spatial`: `panning`, the starting `azimuth` and `elevation` in degrees, `distance`, `attenuation`, the lowest direct `transmission`, the loudest bent path `routed` and the lowest and highest Doppler `rate`.

## Live play in the browser

With a `spatial` block the browser player renders every positional graph sound in its audio worklet, with the same code as the offline mixer. That holds for continuous graphs and for finite clips: a trigger with `at` no longer uses the browser's stereo panner. A sound with no position, and every sound of a bank with no `spatial` block, plays exactly as before.

A positional clip starts a one-shot voice in the stream. It reads the clip the bank baked, at the trigger's pitch times the Doppler ratio, and ends when the clip does. While neither the source nor the listener moves it is the offline mix sample for sample. Once either moves, the clip is read through a resampler that reserves headroom for the source's own speed and a listener at up to 60 m/s. A faster listener is clamped to that. One-shots and continuous voices share the stream's `graphMix.voices` and its processing budget. A one-shot costs 2 units.

### Live occlusion

A probe runs beside the simulation, in the player's worker. After each simulation step it reads the sound packets the game emitted, follows every positional voice and casts rays from the camera against the game's colliders under `occlusion.budget`. The rows go to the page with that step's state and from there to the stream as `{voice, obstruction: [transmission, lowpass, portalTransmission, portalLowpass]}` commands, with the `diffraction` of a row of `mix.acoustics` where a way around an edge was found. `voice` is a name the player gives each positional start, so a sound that restarts under one `instance` keeps the measurements of its release apart. The first row travels with the start and applies from the same sample, so a voice never opens clear and then closes. That also holds for a sustained sound that starts again after a pause or when sound is switched back on: it takes its last row along. Later rows glide over `smoothMs`.

The probe reads the game and never writes to it. It is not part of the authoritative state, so state digests, recordings and replays are the same with it on or off. The live rows themselves are not recorded. `audio.render` measures a recorded run again from its replay, on every tick boundary, which the live probe only approximates when the simulation catches up several ticks in one step. `render.capture` with sound runs the probe on every tick too, with either backend.

Sounds the game starts with `sound(...)` are measured, and so is a cue that `audio.events` maps from a game event when the mapping gives it an `at`, with the mapping's `minTicks` spacing applied as the mixer applies it. If the probe cannot start, sound plays without occlusion.

A network peer runs the same probe on its page, beside `NetworkEffects`. It measures the committed sound events against the colliders of the peer's predicted game and times them by the confirmed tick, so a prediction that rewinds does not restart it. Those are the colliders the player sees, up to the room's `maxPrediction` ticks ahead of the sounds. The page compiles the player once and gives the same module to the game and to the audio worklet.

`streamInspect().active[]` shows each 3D voice's `obstruction` as it is heard now, zone walls included, and `once: true` for a one-shot.

### Voices that nobody hears

A voice of a sound bank that is too quiet to hear rests, which saves nearly all of its time. This holds for `audio.render`, live play in the browser and in the native player, and film. There is nothing to set. By the levels a player can't hear it:

- A voice rests once its level has stayed 84 dB below full scale or lower for a quarter of a second, or from its start if it begins that quiet. The level is an upper estimate from the graph or what is left of the clip, its parameters and envelopes, distance, walls and the gain of its bus. A graph that rings on, for example through a delay, first gets the time for that. With more than 64 `graphMix.voices` the limit is lower.
- Its clock goes on. File readers, oscillators, envelopes, moves and parameters stand where they would have been. It is back in the sample in which it could be heard again, with its filters already ringing, so there is no fade and no missing start. A listener who jumps next to it hears it at once.
- A jump into a crowd brings back the loudest voices at once and the others within the next blocks of 5 ms, each with a fade of one block. How many fit into a block depends on how long their graphs ring. By default it is about 15 to 30, and more with a higher `graphMix.voices`. Clips and sounds without a place never wait.
- The decision depends only on the game and the mix clock and never on how busy the computer is, so two renders have the same samples, and the size of the blocks makes no difference.
- A voice in a zone goes on feeding that zone's reverb, wherever the listener is. Only the paths to the ears rest then. The same goes for a graph with a `reverb` node, a long `delay` or an oscillator with a `modulator`.

To let distant sounds rest, let them fall silent. With `"model": "linear"` and `rolloff` 1 a sound is silent from `max` on. With `inverse` it stays as loud beyond `max` as it is there: with `min` 1 and `max` 60 that is 36 dB down, which can be heard. A sound that a script or a parameter turns down to 0 rests too, wherever it is.

In `streamInspect().active[]` a resting voice has `quiet`: `"asleep"` when only its clock runs, and `"unplaced"` when its graph still runs. In the report of `audio.render` such a stretch counts as silence in the levels of the voice.

On an M2 Max shared with other programs:

| | Before | Now |
| --- | --- | --- |
| 48 graph voices, all in earshot, one sample | 2.9 µs | 2.9 µs |
| The same with 40 of them out of earshot | 2.4 µs | 0.65 µs |
| The same in the browser's build, run in Node | 5.6 µs | 1.4 µs |
| Busy scene of the native player with files and three rooms, five of six sounds 3 km away, 128 samples | 0.41 ms | 0.22 ms |

The price is a jump to many voices, whose filters are filled when they come back. On an M3 Max the longest 128 samples around a jump to 48 voices take 0.36 ms natively, 0.26 without rest, and 0.6 ms in the browser's build, where the voices then take 0.4 all the time. 128 samples play for 2.7 ms.

Against a mix in which nothing rests, a fast approach, a jump to the sound or into its room, and voices that swing around the limit differed by at most 94 dB below full scale, and by 109 dB on average. Where nothing but far sounds plays, what is left out can be the whole mix: 63 voices just under the limit add up to 77 dB below full scale.

### Reverb

The stream returns ten stereo lanes under `spatial`: the five buses, then the five again for 3D voices and zone returns. The page sends the first five to its own rooms as before. The second five take each bus's level and skip both of the page's rooms, because those voices already carry their zone's reverb. A positional source is therefore heard through its zone's room only, as in `audio.render`. Without zones it is dry: the built-in `reverb` room no longer applies to it.

### Film

`film.render` mixes with the player of the game, offline. Under `spatial` it therefore renders positional clips and footfalls in the stream too, with the camera keys as the listener, the head model, distance, air and the reverb of the zones. Two renders are identical. The stream glides the listener between camera keys and reads a clip through its Doppler resampler while anything moves, so on a tracking shot a film is not sample-identical to `audio.render`.

A film hears walls, portals and corners as the game does, and a zone that is [tied to an entity](audio.md#rooms-that-follow-an-entity) moves along. For that the render plays the take once more, from its start to the last tick that the film shows, with the scripts and plugins of the filmed build. It measures with the probe of [live play](#live-occlusion) and the same budgets. Each shot listens from its own camera in the ticks that it shows, so slow motion, a retimed shot and one that runs backwards hear the walls of their own moments. A film without a recording is measured in the scene as it starts. When the game comes to another state than the one in the plan, the render stops with `stale_plan`.

The film's `mix.json` and the `audio.report` of its manifest have `occlusion` with `voices`, `rows`, `measured`, `rays`, `peakRaysPerTick`, `deferred`, `budget` and `cornerBudget`, and `rooms` counts the reports of moving zones. A game without walls or moving zones to hear is not played again, and its film sounds as before. A sound that follows a [sound cursor](audio.md) is not measured.

## Where it applies

| Path | Spatial rendering |
| --- | --- |
| `audio.render` and `SoundBank.mix` | Complete, for finite and continuous sounds. Occlusion is measured during the replay of a run. |
| Graph sounds in the browser, live | Finite clips with `at` and continuous graphs are rendered by the same code in the audio worklet: head model, distance, air, Doppler, portals and zone reverb. Occlusion is measured each simulation step. |
| Graph sounds in a network session | The same as live play, in both deterministic lockstep and server-projected (`mode: "projected"`) rooms. Each peer compiles the player WebAssembly module once for the `AudioWorklet` and measures live raycast occlusion against its own game, as described under [Live occlusion](#live-occlusion). A page that is not a secure origin, such as a LAN address over plain HTTP, has no audio worklet, so the last row applies. |
| Graph sounds in film | The same renderer, offline. Occlusion and the zones that follow an entity are measured while the take plays again, see [Film](#film). |
| WAV-file and preset cues, and sounds that follow a sound cursor | Unchanged. They use the browser's stereo panner and the legacy `range` curve. |
| Any sound when the audio worklet is unavailable | Positional clips fall back to the stereo panner. Continuous graphs are silent, as before. |

A web export keeps the audio worklet when the bank has a `spatial` block or a continuous graph.

## Checks

- `./scripts/with-env venom test --release packages/sound/src/probe_tests.blood` checks the rays: direct, through a portal, around an edge and against the terrain.
- `node tests/e2e/spatial-audio-wasm.mjs target/client` mixes `tests/fixtures/spatial-audio.json` in the built Wasm player. `packages/sound/src/bank_parity_tests.blood` mixes the same file natively. Both must reach the digests stored in it: a two-second mix with Doppler, both panning modes, portals, zone reverb and obstruction rows, its effects stem, and a continuous stream rendered in packets as the audio worklet does.
- Checks that have since been removed exported a game with a boxed-in source and compared `audio.render`, the browser's worklet at 48 kHz and 44.1 kHz, a room of the network package, and film masters. On the reference machine the boxed clip arrived 27 dB down, a source to the right was 15 dB louder in the right ear, and the film mix equalled the Rust mixer.

## Limits

- Occlusion sees colliders, not render meshes. A wall without a body does not block. Use a zone `wall` for that.
- A sound finds its way around one corner, not around two in a row. Live play and `audio.render` place the sound at the edge in the same way.
- Sound takes no time to arrive. Doppler comes from velocity alone.
- Live occlusion only approximates the replay's, as described under [Live occlusion](#live-occlusion).
- In the browser the stream and the page's own clip voices each allow `graphMix.voices`, so a spatial bank can sound up to twice that many at once.
- A continuous sound that started before `fromTick` is replayed to the start of the take without its zone reverb, so a tail from before the cut is missing.
