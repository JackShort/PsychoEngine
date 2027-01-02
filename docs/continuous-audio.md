# Continuous audio and portable DSP nodes

For imported signal sources, see [WAV readers](sample-reader.md). To hear an edit while the game is running, use [live audition and capture](live-audio.md).

The graph runtime renders persistent voices at 48,000 source samples per second. Starts, stops and parameter changes use the same sample clock in replay, native `audio.render`, the browser worklet and film audio. Oscillator phase, noise state, filters, delay lines and reverberation live in the voice. They survive packet and device quantum boundaries. The AudioWorklet consumes a precompiled player module and converts the stream to the device rate. No guest WebAssembly or user JavaScript runs on the audio thread.

## Author a voice

Write this in the [code of the scene](scene-recipes.md). A sound that lasts `FOREVER` is continuous and has no duration. The finite [graph format](audio.md) and its clip baking path remain available.

```venom
dial("rpm", 0.0, 1.0, 0.2, smooth_ms: 10.0)
sound("motor", FOREVER, 0.35, oscillator(110.0, wave: "sawtooth").follow("hz", "rpm", scale: 320.0, bias: 110.0)
    .filter("lowpass", 190.0).follow("hz", "rpm", scale: 950.0, bias: 190.0), bus: "effects", fade: 0.004)
```

With `play.sdk` version 1, a game script can drive it directly.

```venom
@derive(std.Json)
pub struct State { pub rpm: f64 = 0.0 }

@derive(std.Json)
struct Start {
    instance: str
    offsetSamples: u32
}

pub fn step(mut s: State, mut f: pe.Frame) {
    if f.tick == 1u32 { f.sound("motor", Start { instance: "tractor", offsetSamples: 38u32 }) }
    if f.tick == 42u32 { f.sound_parameter("rpm", 1.0, 213u32) }
    if f.tick == 92u32 { f.stop_sound("tractor", 20u32) }
    s.rpm = f.sound_value("rpm") ?? 0.0
}
```

A tick contains 800 samples. Within a tick `offsetSamples` ranges from 0 to 799. A parameter update at sample s takes the previous ramp's exact value at s. It reaches its new target after `round(smoothMs × 48)` samples. Zero smoothing takes effect at s. The default scale is one and the default bias is zero. The compiler verifies that the entire declared parameter interval maps to a legal input range.

## Give one sound its own value

`f.sound_parameter` sets a parameter for every sound that uses it. To change it for one sound, name its instance:

```venom
f.tune_sound("tractor", "rpm", 0.8, 0u32)
```

The tractor glides from what it heard until then, over `smoothMs`. From then on it keeps its own value and no longer follows the shared one. The other sounds do not notice. A sound can also start with own values, which it has from its first sample on:

```venom
@derive(std.Json)
struct Tuning { rpm: f64 }

@derive(std.Json)
struct Start {
    instance: str
    parameters: Tuning
}

f.sound("motor", Start { instance: "car-7", parameters: Tuning { rpm: 0.3 } })
```

In JSON these are `{"parameter":"rpm","value":0.8,"instance":"tractor"}` and `"parameters":{"rpm":0.3}` in the cue. Own values end when the sound stops or is replaced. The next start with that name hears the shared values again. Only continuous graphs take `parameters`. The stream report lists the own values of each voice, and counts changes for an instance that did not play in `missedParameters`.

## Trigger a sound from the game

Declare a parameter as a trigger to start an envelope or step a counter in a sound that is already playing:

```venom
trigger("hit")
sound("drum", FOREVER, 0.5, oscillator(70.0).node("adsr", fields().number("attack", 0.002).number("decay", 0.2).number("sustain", 0.0)).follow("trigger", "hit"))
```

Setting it gives a pulse of one sample, for all sounds with `f.sound_parameter("hit", 1.0, 0u32)` or for one with `f.tune_sound("car-7", "hit", 1.0, 0u32)`. Use it where a node takes a trigger, such as `"trigger":{"parameter":"hit"}` in an [`adsr` or `counter`](sound-graph-nodes.md). The value is the strength of the pulse, 0 to 1 unless you declare `min` and `max`. A trigger has no `smoothMs`, and it does not fire again after a seek.

## Stops and restarts

A stopped instance fades over its graph's `fade`. Starting the same `instance` again during that release begins a new voice beside it. The release keeps its place and its occlusion, and later moves and stops go to the new start. Both hear the shared parameters. A change for that instance only reaches the new start. When voices run out, such a release is the first to go. Starting an instance that was not stopped replaces it at once.

Lower-level `audio.render` accepts the same events with `sample`, or with `tick` and `offsetSamples`.

```json
{"mix":{"samples":48000,"events":[
  {"sample":0,"cue":"motor","instance":"tractor"},
  {"sample":6000,"parameter":"rpm","value":1},
  {"sample":9000,"parameter":"rpm","value":0.4,"instance":"tractor"},
  {"sample":41000,"stop":"tractor"}
]}}
```

For run-based rendering a nonzero `fromTick` reconstructs continuous history before the crop. Use `mix.offset` to preserve all native mixer effects, including room tails. Keep film clips in temporal order when a stream extends across cuts. Moving to an unrelated time in the take does not implicitly synthesize earlier starts.

## Use the nodes of a plugin

A plugin of the build can offer DSP nodes. The Audio plugin has [six of them](../plugins/audio/synthesis.md#hold-a-note-in-a-game). A finite or continuous graph uses one like any other node. Append this one to the motor graph:

```json
{"id":"space","type":"plugin","plugin":"audio","node":"bloom",
 "inputs":{"dry":"filtered"},"controls":{"wet":0.3}}
```

`inputs` names a node of the graph for each input. `controls` takes a number or a parameter. A control that is left out has its default. The plugin needs no entry in `game.pluginConfigs`.

Before it compiles a graph, the engine replaces each such node by the plain nodes of its definition. Native rendering, the browser, films and `audio.render` all do that, so they play the same samples. No code of the plugin runs on the audio thread. The expanded graph may have 48 nodes. A node of a plugin that the build does not have is an error that names both.

To offer nodes from your own plugin, give the host a `pe_plugin.DspLibraryProvider`, as `dsp_library_provider` in [util.blood](../plugins/audio/src/util.blood) does. Its `lookup` returns the library for the id of the plugin. The format of a library is that of [dsp.json](../plugins/audio/dsp.json): `version` 1 and `nodes` by name, each with `inputs`, `controls`, up to 24 body `nodes` and the `output`. A body refers to its inputs by name and to a control with `{"control":"level"}`. It must use every control, and it can use neither plugin nodes nor samples. See [PLUGINS.md](../PLUGINS.md) for the rest of a plugin.

## Clock diagnostics

The worklet publishes a snapshot about every 100 ms. Inspect `mixer.graphs.continuous.timing` in a live audio query. Both `listener` and `transport` expose counts of received and late commands plus `lastLeadSamples`, `minLeadSamples` and `maxLateSamples`. These use the 48,000 Hz source clock even at a 44,100 Hz output rate. Positive lead means the worklet received a command before it needed to synthesize that sample. A late request is clamped to the next possible source sample and increments the existing aggregate `late` counter.

Live listener poses request at least 12 ms of lead or 256 output frames, whichever is longer. The graph reports that request as `listenerLeadSamples`. The desktop player hands the pose and the sounds of a tick to its mix together and needs 3 ms. Actual observed lead varies with delivery time. Film listener scheduling keeps the exact authored time. The listener record also distinguishes camera cuts, reverse timestamps and the longest interval between pose messages.

The `device` fields count processing quanta, discontinuities, missing frames and repeated frames in output-clock units. A discontinuity means the worklet received a different `currentFrame` than it expected from the previous block length. Physical device underruns remain unmeasured. Counters accumulate across resets during the worklet's lifetime. A reset increments `epoch` and starts fresh frame and pose comparisons. See [captured interval diagnostics](live-audio.md#separate-listener-updates-from-sound-transport).

A worklet anchors to its first connected quantum. After a short gap it advances queued controls, oscillators, filters and delays through up to 1,024 missing source frames and discards those unavailable samples. It accounts for the resampler's carried frames exactly once. `device.catchUpSamples` counts the source frames synthesized during recovery. Longer gaps and repeated device frames re-anchor subsequent command offsets in constant time. Sound already queued inside the mixer continues relative to the preserved voice state in that case. `device.reanchors` and `device.lastAnchorShiftSamples` expose that fallback.

The controlled interruption test ran the actual Wasm bank and worklet at 44.1, 48 and 96 kHz with an injected processing clock. After 128 or 384 missing device frames, all output samples matched the corresponding uninterrupted reference. A two-second clock jump and a repeated block separately verified bounded re-anchoring of new starts. The fixture, since removed, controlled the audio timer and exercised DSP state. It did not induce a hardware underrun.

## Pause and muted sound

A continuous sound lasts through a pause. The mixer also follows named starts, stops, moves and parameters while nothing can be heard: sound turned off, no user gesture yet, or a hidden page. No audio context opens for this. When sound comes on during play, each sound still active starts with its usual fade, with file readers and oscillators where they would have been by that tick. Readers and oscillators assume the current value of a parameter that changes their speed. Filters, delays, reverbs and noise start fresh. [Clocks and the counters on them](sound-graph-nodes.md#what-to-know) are where they would be. A sound keeps its own parameter values. One-shot cues missed in the meantime never play late. A new run, the menu or a result forgets the tracked sounds. After a load or a seek the mixer goes through the game's earlier events again: each sound active at that tick joins the same way and the others stop. One-shot cues from before that tick stay silent, and those after it play, even if they have been heard before. `inspect().sustained` lists the tracked sounds. The native player does the same, and also rejoins this way after a pause.

Browsers start sound only after a click, tap or key press. A menu's own sound switch works too, although its command comes back from the worker once the click is over. Chromium allows that at any time after the first click. The WebKit of Safari 27.2 allows it for about 5 seconds after each one: measured with a page that asks for sound 30 ms to 6 s after a real click. Should a browser be stricter, sound starts with the next click.

## Operational limits and verification

- Use named starts for sustained sound. Automatic ambient and music beds, clip playback cursors and random seeking require finite sources.
- The stream has its own bounded pool using `graphMix.voices` (1–4096, 64 by default). `limits` in the stream report shows the limits in use. Partitioned convolution `reverb` nodes (`ir` preset, procedural config, or bound WAV/stream) cost 12 units per sample and 8,192 delay frames, and `sample` nodes accept both PCM16 WAVs and block-streamed IMA-ADPCM/FLAC assets via a bounded two-block cache. [Voices that nobody hears](spatial-audio.md#voices-that-nobody-hears) take almost no time, but count towards the limit. Lower-priority voices can be stolen. Equal priority preserves the earlier voice. The stream report includes clipping, starts, stops, steals, drops, parameters and per-instance age.
- The Wasm `SoundBank` offers `stream(json,frames)`, `streamBuses(json,frames)`, `resetStream()` and `streamInspect()`. Under [`graphMix.spatial`](spatial-audio.md#reverb) `streamBuses` returns ten stereo lanes a frame instead of five. Schedule absolute 48 kHz samples for a maximum of 4,096 outstanding commands. Render 1–4,096 frames at a time. Separate lanes are frame-major stereo pairs in music, ambient, effects, dialogue and UI order.
- Live playback requires AudioWorklet on a secure origin, including localhost. It waits for sound activation. Film uses the same stream in bounded offline packets routed directly to Web Audio buses. Device playback never enters authoritative simulation.

```sh
./scripts/with-env venom test --release packages/sound/src/graph_tests.blood
./scripts/with-env venom test --release packages/sound/src/bank_parity_tests.blood
python3 -B tests/plugins/audio.py --engine target/release/engine --client target/client --browser
```
