# Procedural sound

A sound graph synthesizes a stereo source. The same graph produces the same 48 kHz floating point samples in native runs, WebAssembly, exported games and film renders. Give it a stable name under `play.audio.graphs` and trigger it with `f.sound` in a game script. A graph can share the game's buses with WAV files and existing presets.

## A signal and a reply

For pause, seek, rate changes and synchronization to a stable recording or graph instance, see [sound playback cursors](sound-cursors.md).

In a blank project, apply this `scene.patch` with a `script.set` for the `game` module below. A filtered noise bed starts with play. The bell sounds on tick 3, with an extra delay of 120 samples (2.5 ms). Press Space for a higher reply.

```json
[
  {"op":"game.set","field":"play","value":{
    "state":{},"sdk":{"version":1},
    "controls":{"move":false,"actions":[{"id":"reply","key":"Space"}]},
    "audio":{
      "reverb":0,"graphMix":{"voices":4,"gains":{"music":0.65}},
      "ambient":{"graph":"air","gain":0.12},
      "cues":{"answer":{"graph":"bell","gain":0.65,"pitch":1.25,"bus":"ui","caption":"Reply"}}
    }
  }},
  {"op":"game.set","field":"environment.vegetation","value":0},
  {"op":"terrain.configure","value":{"form":"flat","water":"dry"}},
  {"op":"create","id":"beacon","at":[2,1,0],"components":{"Driver":{},
    "Visual":{"kind":"sphere","size":[1,1,1],"color":"#F7AD48"}}},
  {"op":"audio.set","id":"bell","value":{
    "duration":0.74,"gain":0.33,"bus":"effects","seed":17,
    "nodes":[
      {"id":"mod","type":"oscillator","hz":4.2},
      {"id":"strike","type":"oscillator","wave":"triangle",
       "hz":{"keys":[[0,920],[0.018,660],[0.7,630]]},"modulator":"mod","depth":8},
      {"id":"hiss","type":"noise","color":"pink"},
      {"id":"soft","type":"gain","input":"hiss","gain":0.07},
      {"id":"sum","type":"mix","inputs":["strike","soft"]},
      {"id":"tone","type":"filter","input":"sum","mode":"lowpass","hz":3500},
      {"id":"v","type":"envelope","input":"tone","attack":0.003,"decay":0.18,
       "sustain":0.02,"release":0.16,"duration":0.36},
      {"id":"echo","type":"delay","input":"v","seconds":0.108,
       "feedback":0.22,"mix":0.23,"pingPong":true},
      {"id":"room","type":"reverb","input":"echo","mix":0.14}
    ]
  }},
  {"op":"audio.set","id":"air","value":{
    "duration":1,"gain":0.1,"bus":"ambient","fade":0.022,"seed":23,
    "nodes":[
      {"id":"airflow","type":"noise","color":"brown"},
      {"id":"breeze","type":"filter","mode":"lowpass","input":"airflow","hz":580}
    ]
  }}
]
```

```venom
@derive(std.Json)
pub struct State {}

@derive(std.Json)
struct Strike {
    at: [f32; 3]
    offsetSamples: u32
}

pub fn step(mut _s: State, mut f: pe.Frame) {
    if f.tick == 3u32 { f.sound("bell", Strike { at: [2.0f32, 1.0f32, 0.0f32], offsetSamples: 120u32 }) }
    if f.pressed("reply") { f.sound("answer", pe.Plain {}) }
}
```

A script with `step(state: str, input: str)` can return `"sounds":[{"cue":"answer"}]` in its JSON instead. To alert NPCs to a sound, also call `f.emit_sound(category, intensity, options)`. NPC hearing and sound playback have separate purposes and budgets. A muted player can still play a game with NPC hearing.

## Build a source

Set `duration` in seconds, a `nodes` array and optionally an `output` node ID. The last node is the default output. Every edge names an ID, including forward references. All nodes must contribute to the output. The compiler rejects duplicate names, cycles, missing edges, disconnected branches, unknown fields and invalid parameter ranges. Feedback stays inside the delay and reverb processors.

`gain` defaults to 0.35 and accepts 0–4. `pan` spans −1 (left) to +1 (right) with equal-power balance. `fade` tapers both ends for 0.002 seconds by default. It can be zero or up to half the duration. Allocate time for any echo tail inside `duration`. A `seed` is an unsigned 32-bit integer. Each noise node derives a stream from the graph seed and its ID, so moving a node in the array preserves its output.

A control accepts either a number or `{"keys":[[0,440],[0.12,660],[0.4,550]]}`. Use 2–32 time/value pairs at increasing sample positions inside the graph. Values interpolate linearly at the sample clock and hold outside the keys. Parameters called controls in the table accept this form. All time values use seconds.

| Node type | Required | Controls and options |
| --- | --- | --- |
| `oscillator` | `hz` | `hz` and `depth` are controls from 0 to 21600 Hz. Use `sine`, `triangle`, `square` or `sawtooth` for `wave`. `phase` is in turns. A `modulator` ID applies frequency modulation with the specified depth. |
| `noise` | — | `color` selects `white`, `pink` or `brown`. An explicit `seed` overrides the named stream. |
| `gain` | `input` | `gain` control −16 to 16, `pan` control −1 to 1. |
| `multiply` | `a`, `b` | Multiply the two signals per channel for amplitude or ring modulation. |
| `mix` | `inputs` | Add 2–16 signals. Set gain separately for headroom. |
| `envelope` | `input` | A gate starts at `start`, default 0. `duration` includes `attack`, `decay` and `release`, leaving the remaining time at `sustain` (0–1, default 0.7). Outside the gate the signal is zero. |
| `filter` | `input`, `hz` | `mode` selects `lowpass`, `highpass`, `bandpass` or `notch`. The cutoff control spans 10–21600 Hz. `q` spans 0.15–16. |
| `delay` | `input`, `seconds` | Delay one sample to 3 s. `feedback` spans −0.98 to 0.98. `pingPong` swaps channels in feedback. `mix` is a 0–1 control. |
| `reverb` | `input` | Four delay lines with damped feedback (`room`, `damping`, `mix` in 0–1), or deterministic zero-latency partitioned stereo FFT convolution when `ir` is set (preset `"room"|"chamber"|"hall"|"cathedral"|"plate"|"vault"|"cavern"`, procedural config `{decay, damping, predelay, density, width, seed, maxSeconds, normalize, gain}`, or imported WAV/stream `{file, maxSeconds?, normalize?, gain?}`, up to 4 seconds). |
| `drive` | `input`, `amount` | Soft saturation. `amount` is a 0–32 control and `mix` a 0–1 control. |

More nodes play notes and rhythms on their own: clocks, counters, chance, triggered envelopes, maths, a mixer, a stereo delay and grains. With them a control can also follow another node, for example `"hz":{"node":"lfo","scale":200,"bias":440}`. See [clocks, triggers and envelopes](sound-graph-nodes.md).

Source duration is 0.005–3600 seconds. The number of graphs, nodes and seconds in a catalog is not limited, so no setting has to be raised for a large one. Every finite graph is rendered to stereo 32-bit PCM when the player starts, about 0.37 MiB for each second of output, and a player holds more than one copy. `audio.inspect` reports the processing cost and memory per source. The renderer checks each intermediate sample for overflow and reports the node and sample number.

`play.audio` can hold up to 128 KiB of JSON when it has `graphs`, or 32 KiB without. A larger one is refused with its size in bytes, the limit and the largest parts.

## Bind and route cues

A graph's own ID is a cue. Add aliases in `play.audio.cues` with `graph`, optional `bus`, `gain`, `pitch`, `priority`, `range`, `duck`, `caption` and `captionMs`. Bind one source type per alias. An alias can reuse a graph name only if it points to that same graph. Use aliases when sounds differ only in these settings. For example, `"growl-low":{"graph":"growl","pitch":0.941}` plays the `growl` graph slower and takes far less space than a copy of the graph with another sample `rate`. This works for finite and continuous graphs. A source defaults to the `effects` bus and 20 metres of range. Use `music` for one looping entry and `ambient` for one or up to four. Their `rise` (−1 to 3) multiplies level by `1 + rise × tension` as the scripted UI changes `tension` from 0 to 1. For example, `{"graph":"air","gain":0.15,"rise":0.7}`.

- A trigger can supply `id`, `at`, `offsetSamples`, `bus`, `priority`, `range`, `gain` and `pitch`. Use a fresh ID for each intended occurrence or omit it. Positions are `[x,y,z]` in world metres. The listener uses camera eye, target and roll. Positional voices pan to the listener's right vector, attenuate by distance and filter high frequencies behind the camera. Add `graphMix.spatial` for headphone rendering with a head model, distance models, air absorption, Doppler, occlusion and sound between zones. A trigger can then also supply `velocity` and `spatial`. See [Spatial audio and occlusion](spatial-audio.md).
- Trigger gain multiplies cue gain up to 3. Pitch factors multiply and clamp to 0.22–4. Loops cap gain at 2 and pitch at 0.4–2. A trigger can override `range` (0.1–10000 metres) and `priority` (0–5). Dialogue defaults to priority 3, UI to 2, other cues to 1 and beds to 5.
- `graphMix.voices` sets 1–4096 graph voices, 64 by default, including beds. It bounds the mixing work however many graphs there are. A new source can replace the oldest voice of the lowest strictly smaller priority. Simultaneous cues with equal priority keep their slots in submission order. `graphMix.gains` sets `master`, `music`, `ambient`, `effects`, `dialogue` and `ui` gains from 0 to 4. A [cutscene can turn them up or down](cutscenes.md#turn-the-music-down) while it shows. Dialogue or `duck:true` attenuates music toward `graphMix.duck`, default 0.34.
- Set up to 128 `graphMix.zones` to feed room returns while the camera moves through a space. For example, `[{"id":"hall","center":[8,2,-4],"halfExtents":[5,3,7],"fade":2,"send":0.35,"ir":"hall"}]`. A zone is axis-aligned in world metres, or [tied to an entity](#rooms-that-follow-an-entity). Its send fades linearly across the specified distance outside the box. When zones omit `ir`, the strongest overlapping send feeds a shared stereo room; when any zone binds `ir` (a convolution preset, procedural IR or imported WAV/stream file), each zone runs its own deterministic partitioned stereo convolver with equal-power crossfading and preserved tails across zone boundaries. Effects feed the room at this level and music at 70% of it. Reflections decay after a cut. Set `play.audio.reverb` to zero to turn off the player's separate global room. With `graphMix.spatial` a zone may add `room`, `damping`, `ir`, `wall` and `wallLowpass`, and positional sources smoothly crossfade wet sends across overlapping zones.
- `play.audio.events` can also map a game event kind to `{"cue":"bell","minTicks":12}`. A script can issue up to 32 sounds per tick. `offsetSamples` adds 0–799 stereo frames within a tick. A simulation tick lasts exactly 800 frames at 48 kHz.

## Agent commands

Use `pe <operation> '<JSON>'`, a call in a Venom script or the corresponding MCP tool with underscores, such as `audio_inspect`. CLI and MCP requests include the session. Edits accept the usual `base`, `requestKey` and optional `dryRun`. Multiple edits can share one `scene.patch` so aliases and their graphs arrive atomically.

| Operation | Inputs | Output |
| --- | --- | --- |
| `audio.set` | `id`, `value` | Add or replace one graph in the current `play.audio`. |
| `audio.remove` | `id` | Remove a graph. Update any dependent aliases or beds in the same transaction. |
| `audio.inspect` | Optional `revision`, `id`, `source`, `bake` or a proposed full `value` | Source order, bindings, loops, memory, costs and file budget. Baking adds each clip's peak, RMS, clipped samples and floating point digest. |
| `audio.render` | `requestKey`, optional `revision`, `mix`, `run`, `fromTick` | A private WAV artifact, schedule, mix and bus meters, drops, active count, first signal, source details and floating point digest. |
| `artifact.read` | `id`, optional `offset` and `bytes` | Base64 WAV bytes, up to 262144 bytes per call. Continue at `next` until null. |

A Venom script can make an audition in one go. It uses the current session and revision.

```venom
@deterministic
pub fn run(_state: str, _input: str) -> Result<str, str> {
    .Ok(r#"{
      "calls": [
        {"op":"audio.inspect", "args":{"bake":true}},
        {"op":"audio.render", "args":{"requestKey":"$task/bell-take", "mix":{
          "samples":72000,
          "listeners":[
            {"sample":0, "eye":[0,1,3], "target":[0,1,0]},
            {"sample":48000, "eye":[4,1,3], "target":[4,1,0], "gains":{"effects":0.8}}
          ],
          "events":[
            {"id":"signal", "cue":"bell", "sample":2400, "at":[2,1,0]},
            {"id":"echo", "cue":"answer", "tick":39, "offsetSamples":200}
          ]
        }}}
      ],
      "return": {"files":"$calls.0.files", "wav":"$last.artifact.id", "report":"$last.report"}
    }"#)
}
```

`mix.samples` counts stereo frames, default 48000. `mix.offset` runs a pre-roll before the retained output, including active voices, filter history, room reflections and ducking. Its length has no fixed limit, but the whole mix is returned at once and needs 12 bytes of memory per frame, about 35 MB per minute. Scheduled times and the first signal use absolute positions on this clock. A time is a `sample` or a `tick`. Triggers may add `offsetSamples`. Events are sorted automatically by time. Up to 4096 listener keys must increase and may specify `eye`, `target`, `up`, `roll` in radians, `tension`, `gains` and `cut`. An optional `up` is a nonzero world vector perpendicular or oblique to the viewing direction. The mixer builds screen right before applying roll. To match a [stabilized film lens](cinema-motion.md), pass the sampled `camera.stabilization.up` with `roll:0`. The renderer interpolates spatial parameters and gains, holding the prior listener until a cut. Beds start at the `tension` of the first key and swell towards that of each later key from its time on, with the time constant of 0.31 s that they have in play. With no listener the camera is at the origin looking down −Z.

One mix may use 2119 million voice units, which bounds how long the call takes. Each frame of a sounding voice costs 1 unit, 2 more with `at`, 8 more under `graphMix.spatial` and 12 more when pitch or Doppler resamples it. That is 64 voices, all placed in 3D and pitched, for 30 seconds, or seven of them for four and a half minutes. A larger request is refused before anything is mixed, with the units it needs and what to reduce. The largest mix takes about 3 seconds natively on an Apple M-series laptop and at least five times as long in WebAssembly. Continuous sounds are not counted.

`mix.acoustics` carries measured obstruction rows for a [spatial](spatial-audio.md#occlusion) mix. Use `loops:false` to omit beds, `loopOrigin` for their starting phase in sample frames, or `stem:"effects"` to retain one bus with the original voice policy and ducking intact. The native graph mix uses windowed-sinc pitch conversion and no final limiter. Meters count individual channel samples above unit magnitude. Both a digest of unclamped floating point stereo and the 16-bit PCM WAV are available for comparisons.

For a gameplay take, pass `run` to `audio.render`. The tool reads the current cursor and rebuilds listener keys in a private replay. Leave out explicit events, listeners, acoustics, rooms and loop origin. With `graphMix.spatial` the replay also measures [occlusion](spatial-audio.md#occlusion) against each tick's colliders and reports it as `source.acoustics`. Rooms that follow an entity are read from the game at each tick, and `source.rooms` counts how often they changed. The default spans tick zero through the cursor. One take has a listener key per tick, so it can span up to 4096 ticks (68 seconds). `fromTick` starts a fresh segment, preserves loop phase and excludes earlier triggers. Use an earlier `fromTick` and `mix.offset` to retain a tail across a cut. `source.nonGraphCues` lists sample or preset events outside this procedural mix. In-engine film and live playback also play legacy samples and presets.

### Rooms that follow an entity

Give a zone the ID of an actor in `entity` when the room streams in with a cell, moves, or stands somewhere else in every layout:

```json
{"id":"clinic","entity":"clinic-7","center":[0,1.5,0],"halfExtents":[4,1.5,3],"fade":1,"send":0.4}
```

`center` and the box are now in the actor's own space, in metres, and turn with it. The actor's scale is ignored. The room is there while the actor is loaded, visible and its body enabled, and follows it when a streamed world shifts its frame. It comes in and goes over a quarter of a second. A tail that already sounds rings out after the room has gone. Two levels can each have a clinic with the same ID, or one zone each. All zones count toward the 128, also those whose actor is away, so that a project fails when it is checked and not when a player reaches a crowded place. A room that isn't there costs almost nothing.

Only an actor has a pose to follow: an entity with a `Driver`, a `Body` or a behavior, or part of a scene graph. Give a building without one an empty `Driver`. `project.validate` names a zone that is tied to anything else. A zone without `entity` stays where it is, counted from where the level opened, also after a streamed world has [shifted its frame](streaming.md#floating-frame). Tie the rooms of a streamed world to entities, so that they load and leave with their cells.

Live play, `audio.render` with a `run` and [films](spatial-audio.md#film) read the rooms from the game. For a mix without a run, place them by hand with `mix.rooms`, for example `[{"tick":0,"rooms":[{"zone":"clinic","at":[40,0,8],"rotation":[0,0,0,1],"level":1}]},{"tick":90,"rooms":[]}]`. Each report holds until the next, and a tied zone it leaves out is gone. `velocity` in metres per second carries a room on between reports. Where such a mix moves to another frame, set `cut` on the listener key of the same tick.

### Files and playback

`audio.inspect.files` and the build receipt's `audio` field report the cooked WAV budget. The player visits music, four ambient slots and then cues in JavaScript enumeration order, loading each unique ID once. By default the number, length and size of these files are not limited. A project can set limits in `game.budgets.assets`: `maxAudioFiles`, `maxAudioSeconds`, `maxAudioFileBytes`, `maxAudioDecodedBytes` and `maxAudioStreamBytes`. `game.budgets.profile:"web"` sets 32 files, 180 seconds and 8 MiB each, 24 MiB decoded and 48 MiB of streams. The export manifest states the limits as `audioLimits`, and the web and desktop players skip a file over them with an error that names the setting. Cooked PCM16 keeps each file’s original 8–96 kHz clock. The player converts one signed sample to one Float32 value. The exact buffer budget is `sourceFrames × channels × 4` bytes. Device conversion happens at playback. `decodePolicy` is `source` and `decodeRates` lists loaded frequencies. `decodeRate` is their common rate, or null for mixed rates or an empty bank. Each row identifies the cue names, current budget, estimated cost, suggested maximum duration and `wouldLoad`. Check `verdict` and `issues` before export. A long recording imported with `settings.stream:true` (using IMA ADPCM or lossless `codec:"flac"`) stays encoded in the player, counts three seconds of samples against the decode budget, shares a separate encoded stream budget, and drives music beds, ambient beds, one-shot cues, sound cursors and graph `sample` nodes through windowed block decoding. See [streamed long audio](import-formats.md#streamed-long-audio). Optional media with a preset fallback can still build. The player verifies file size and SHA-256 before decoding.

A graph-enabled build starts a dedicated worker with the verified player module. It renders once, transfers source buffers to Web Audio and exits. The player anchors incoming ticks to the audio clock, retaining sample offsets within catch-up batches. Pause, restart and seek reset this anchor. The live mixer uses the browser's panner, resampler, global room and limiter. Offline film uses a fixed 48 kHz context and the same source samples. Use the native mixer for bitwise comparison of complete graph mixes.

Player inspection exposes `audio.files`, `decodedFiles`, `decodedBytes`, `decodedRate`, `decodedRates`, `decodePolicy`, `outputRate` and `errors`. `audio.graphs` contains clip digests, active voices, cue history, drop reasons, clock rebases, routing, room send and bus meters. The live meters cover the latest 1024 mono samples before device limiting. A scheduled event certifies a schedule. A meter records an internal signal. Physical speaker output remains `unmeasured`.

For embedded clients, make a `sound.SoundBank` with `SoundBank.new(config)` in Venom or a `new SoundBank(JSON.stringify(config))` in the initialized player module. In WebAssembly, `clip(id)` and `mix(JSON.stringify(request))` return interleaved stereo `Float32Array` values. `inspect()`, `clipInfo(id)` and `report()` return JSON strings. Release the Wasm handle with `free()`.

## Checks

Run the tests of the mixer and the sound graphs.

```sh
./scripts/with-env venom test --release packages/sound/src/graph_tests.blood
./scripts/with-env venom test --release packages/sound/src/bank_parity_tests.blood
./scripts/with-env venom test --release packages/sound/src/parity_tests.blood
```

The second includes the spatial models. The third checks that a mix gives the same digest again. With a built engine and web client, `python3 -B tests/plugins/audio.py --client target/client --browser` authors this example through public commands. It checks graph rejection and transaction rollback, sample capture, replay isolation, native/Wasm parity, worker playback, a local WAV and a live reply in the exported page. The browser runs muted.


### Indexed audio in the Venom players

The Venom player uses the `wav` asset type and the sealed file name `audio/<id>.wav` for PCM and indexed streams. It reads the codec from the contents. The live mixer keeps the source sample rate and channels. FLAC and IMA-ADPCM use a two-block cache per sample node, so several effects and a looping bed can read different parts of one file. On desktop, `audio.streams` reports the codec, channels, frame count, rate, encoded size and budgeted window for each stream.

The standard web player binds sealed samples through `SoundBank.bindSample(id, bytes)`. For an embedded host driving the game session’s stereo output directly, call the WebAssembly export `pe_game_audio_bind_sample(handle, idPtr, idLen, dataPtr, dataLen)` for each referenced graph sample before the first game tick. The ID is UTF-8. The data is the sealed recording. Success returns 1. A rejected binding returns -1 and leaves the mixer unchanged. The session checks project limits, retains the sample across resets and renders interleaved stereo at 48 kHz through `pe_game_audio_render`.
