# Continuous audio and portable DSP nodes

For imported signal sources, see [WAV readers](sample-reader.md). To hear an edit while the game is running, use [live audition and capture](live-audio.md).

The graph runtime renders persistent voices at 48,000 source samples per second. Starts, stops and parameter changes use the same sample clock in replay, native `audio.render`, the browser worklet and film audio. Oscillator phase, noise state, filters, delay lines and reverberation live in the voice. They survive packet and device quantum boundaries. The AudioWorklet consumes a precompiled player module and converts the stream to the device rate. No guest WebAssembly or user JavaScript runs on the audio thread.

## Author a voice

Supply the following `play.audio` object to `game.set`. The continuous source has no duration. The finite [graph format](audio.md) and its clip baking path remain available.

```json
{
  "parameters": {"rpm":{"min":0,"max":1,"default":0.2,"smoothMs":10}},
  "graphs": {"motor":{
    "continuous":true, "bus":"effects", "fade":0.004,
    "nodes":[
      {"id":"tone","type":"oscillator","wave":"sawtooth","hz":{"parameter":"rpm","scale":320,"bias":110}},
      {"id":"filtered","type":"filter","input":"tone","hz":{"parameter":"rpm","scale":950,"bias":190}}
    ]
  }}
}
```

With `play.sdk` version 1, an authored behavior can drive it directly.

```js
return {step(f) {
  if (f.tick === 1) f.sound("motor", {instance:"tractor", offsetSamples:38})
  if (f.tick === 42) f.soundParameter("rpm", 1, 213)
  if (f.tick === 92) f.stopSound("tractor", 20)
  return {state:{rpm:f.soundValue("rpm")}}
}}
```

A tick contains 800 samples. Within a tick `offsetSamples` ranges from 0 to 799. A parameter update at sample s takes the previous ramp's exact value at s. It reaches its new target after `round(smoothMs × 48)` samples. Zero smoothing takes effect at s. The default scale is one and the default bias is zero. The compiler verifies that the entire declared parameter interval maps to a legal input range. Commands address global parameters and named voice instances independently.

A stopped instance fades over its graph's `fade`. Starting the same `instance` again during that release begins a new voice beside it. The release keeps its place and its occlusion, and later moves and stops go to the new start. Parameters are global, so both hear them. When voices run out, such a release is the first to go. Starting an instance that was not stopped replaces it at once.

Lower-level `audio.render` accepts the same events with `sample`, or with `tick` and `offsetSamples`.

```json
{"mix":{"samples":48000,"events":[
  {"sample":0,"cue":"motor","instance":"tractor"},
  {"sample":6000,"parameter":"rpm","value":1},
  {"sample":41000,"stop":"tractor"}
]}}
```

For run-based rendering a nonzero `fromTick` reconstructs continuous history before the crop. Use `mix.offset` to preserve all native mixer effects, including room tails. Keep film clips in temporal order when a stream extends across cuts. Moving to an unrelated time in the take does not implicitly synthesize earlier starts.

## Publish a reusable node

A version 1 DSP library lives at `manifest.dsp` on a `simulation-v2` plugin. Add `audio.dsp` to both capabilities and grants. A data-only library uses no imports, no guest module and no systems. The guest can have separate simulation hooks, subject to their normal limits. For compiled Rust audio plugins (`pe-audio`), see [PLUGINS.md](../PLUGINS.md).

```json
{
  "version": 1,
  "nodes": {
    "trim": {
      "inputs": [
        "dry"
      ],
      "controls": {
        "level": {
          "default": 0.25,
          "min": 0,
          "max": 1
        }
      },
      "nodes": [
        {
          "id": "out",
          "type": "gain",
          "input": "dry",
          "gain": {
            "control": "level"
          }
        }
      ],
      "output": "out"
    }
  }
}
```

After installation as `trimLib`, append this node to the motor graph.

```json
{"id":"level","type":"plugin","plugin":"trimLib","node":"trim",
 "inputs":{"dry":"filtered"},"controls":{"level":{"parameter":"rpm"}}}
```

The compiler isolates internal node names and preserves caller wiring. A library contains up to eight named definitions with at most eight inputs, eight controls and 24 primitive body nodes each. Recursive plugin calls, unused controls and external references in a body fail validation. A library may occupy 64 KiB and a linked graph may contain 48 nodes. Expanded configurations with graphs are capped at 256 KiB.

## Clock diagnostics

The worklet publishes a snapshot about every 100 ms. Inspect `mixer.graphs.continuous.timing` in a live audio query. Both `listener` and `transport` expose counts of received and late commands plus `lastLeadSamples`, `minLeadSamples` and `maxLateSamples`. These use the 48,000 Hz source clock even at a 44,100 Hz output rate. Positive lead means the worklet received a command before it needed to synthesize that sample. A late request is clamped to the next possible source sample and increments the existing aggregate `late` counter.

Live listener poses request at least 12 ms of lead or 256 output frames, whichever is longer. The graph reports that request as `listenerLeadSamples`. Actual observed lead varies with delivery time. Film listener scheduling keeps the exact authored time. The listener record also distinguishes camera cuts, reverse timestamps and the longest interval between pose messages.

The `device` fields count processing quanta, discontinuities, missing frames and repeated frames in output-clock units. A discontinuity means the worklet received a different `currentFrame` than it expected from the previous block length. Physical device underruns remain unmeasured. Counters accumulate across resets during the worklet's lifetime. A reset increments `epoch` and starts fresh frame and pose comparisons. See [captured interval diagnostics](live-audio.md#separate-listener-updates-from-sound-transport).

A worklet anchors to its first connected quantum. After a short gap it advances queued controls, oscillators, filters and delays through up to 1,024 missing source frames and discards those unavailable samples. It accounts for the resampler's carried frames exactly once. `device.catchUpSamples` counts the source frames synthesized during recovery. Longer gaps and repeated device frames re-anchor subsequent command offsets in constant time. Sound already queued inside the mixer continues relative to the preserved voice state in that case. `device.reanchors` and `device.lastAnchorShiftSamples` expose that fallback.

The controlled interruption test ran the actual Wasm bank and worklet at 44.1, 48 and 96 kHz with an injected processing clock. After 128 or 384 missing device frames, all output samples matched the corresponding uninterrupted reference. A two-second clock jump and a repeated block separately verified bounded re-anchoring of new starts. The fixture, since removed, controlled the audio timer and exercised DSP state. It did not induce a hardware underrun.

## Pause and muted sound

A continuous sound lasts through a pause. The mixer also follows named starts, stops, moves and parameters while nothing can be heard: sound turned off, no user gesture yet, or a hidden page. No audio context opens for this. When sound comes on during play, each sound still active starts with its usual fade, with file readers and oscillators where they would have been by that tick. Readers and oscillators assume the current value of a parameter that changes their speed. Filters, delays, reverbs and noise start fresh. One-shot cues missed in the meantime never play late. A new run, the menu or a result forgets the tracked sounds. After a load or a seek the mixer goes through the game's earlier events again: each sound active at that tick joins the same way and the others stop. One-shot cues from before that tick stay silent, and those after it play, even if they have been heard before. `inspect().sustained` lists the tracked sounds. The native player does the same, and also rejoins this way after a pause.

Browsers start sound only after a click, tap or key press. A menu's own sound switch works too, although its command comes back from the worker once the click is over. Chromium allows that at any time after the first click. The WebKit of Safari 27.2 allows it for about 5 seconds after each one: measured with a page that asks for sound 30 ms to 6 s after a real click. Should a browser be stricter, sound starts with the next click.

## Operational limits and verification

- Use named starts for sustained sound. Automatic ambient and music beds, clip playback cursors and random seeking require finite sources.
- The stream has its own bounded pool using `graphMix.voices` (1–4096, 64 by default). `limits` in the stream report shows the limits in use. Partitioned convolution `reverb` nodes (`ir` preset, procedural config, or bound WAV/stream) cost 12 units per sample and 8,192 delay frames, and `sample` nodes accept both PCM16 WAVs and block-streamed IMA-ADPCM/FLAC assets via a bounded two-block cache. Lower-priority voices can be stolen. Equal priority preserves the earlier voice. The stream report includes clipping, starts, stops, steals, drops, parameters and per-instance age.
- The Wasm `SoundBank` offers `stream(json,frames)`, `streamBuses(json,frames)`, `resetStream()` and `streamInspect()`. Under [`graphMix.spatial`](spatial-audio.md#reverb) `streamBuses` returns ten stereo lanes a frame instead of five. Schedule absolute 48 kHz samples for a maximum of 4,096 outstanding commands. Render 1–4,096 frames at a time. Separate lanes are frame-major stereo pairs in music, ambient, effects, dialogue and UI order.
- Live playback requires AudioWorklet on a secure origin, including localhost. It waits for sound activation. Film uses the same Rust stream in bounded offline packets routed directly to Web Audio buses. Device playback never enters authoritative simulation.


```sh
cargo test -p world audio::
python3 -B tests/plugins/audio.py --engine target/release/engine --client target/client --browser
```

**Verified 2026-12-16.** The release 179 fixture installed a data-only DSP plugin through the public API. It checked denial without grants, replayed two ramps and a named start and stop, and recovered the exact suffix starting at tick 20. The 48,800 native PCM frames and browser Wasm PCM had the same SHA-256. Rendering 127-frame packets and mixing the same source in the offline film adapter produced zero maximum absolute difference in both comparisons. The muted 44.1 kHz live worklet measured a 0.343 peak, one edit, one stop, no pending or late commands and no dropped voices. Physical speaker output remains unmeasured.

Thirteen isolated Rust tests also passed for finite graph regressions, graph linking, packet segmentation, interrupted smoothing, priority stealing, stem rendering and replay history. These results cover the tested graph and clock schedules.
