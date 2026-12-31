# Reading a WAV in a sound graph

A `sample` node plays one project WAV inside a graph. It can feed a filter, delay, envelope or another processor. Each voice owns a playback cursor. Voices that use the same file share the PCM.

## Make a variable-rate loop

Import the source with `asset.import`. Use the resulting asset ID for `file`. Keep the build's source and distribution permissions in force. A project that uses the following graph needs a WAV named `reed` with at least 2,205 source frames.

```json
{
  "parameters":{"speed":{"min":0.5,"max":2,"default":1,"smoothMs":9}},
  "graphs":{
    "pad":{
      "continuous":true,
      "bus":"effects",
      "nodes":[
        {"id":"clip","type":"sample","file":"reed","start":441,"end":2205,
         "loop":true,"rate":{"parameter":"speed"}},
        {"id":"low","type":"filter","input":"clip","hz":4500}
      ]
    }
  }
}
```

Set this as `play.audio` in `scene.patch`. With the Gameplay SDK enabled, a behavior controls the instance.

```venom
@derive(std.Json)
pub struct State { pub started: bool = false }

@derive(std.Json)
struct Start {
    instance: str
    offsetSamples: u32
}

pub fn step(mut s: State, mut f: pe.Frame) {
    if f.tick == 1u32 {
        f.sound("pad", Start { instance: "leaf", offsetSamples: 31u32 })
        s.started = true
    }
    if f.tick == 24u32 { f.sound_parameter("speed", 2.0, 235u32) }
    if f.tick == 52u32 { f.stop_sound("leaf", 42u32) }
}
```

To play a finite source, set a graph `duration` in seconds, omit `continuous` and use a constant or keyed rate. A nonlooping reader becomes silent at `end`. Later processors can still emit a tail. A continuous voice stays allocated until stopped or stolen.

## Clocks and limits

* `start` defaults to zero and `end` defaults to the frame count. Both are integers in the WAV's own sample rate. The interval includes the start and excludes the end. A stereo frame contains one left and one right sample. Mono feeds both channels.
* `loop` defaults to false. A loop wraps inside the selected interval. Place the boundaries on a repaired loop if a discontinuity is audible. This node never changes the stored source.
* `rate` defaults to 1 and accepts 0.0625 through 4, a curve or a continuous [parameter](continuous-audio.md). The reader multiplies its current rate by the voice pitch. This changes pitch and duration together. For independent pitch or time edits, bake a new source first.
* DSP runs at 48 kHz independent of the file and output clocks. Fixed-point positioning preserves native frame boundaries at unity speed. Four-point cubic interpolation wraps within a loop or clamps to the selected region. At extreme speed increases high frequencies can alias. Filter the source before speeding it up when this matters.
* Use PCM16 mono or stereo WAV at 8–96 kHz, or a cooked stream. By default the number, length and size of graph inputs are not limited. A project can set limits in `game.budgets.assets`: `maxAudioFiles`, `maxAudioSeconds`, `maxAudioFileBytes` and `maxAudioDecodedBytes` for WAV inputs, `maxFileBytes` and `maxAudioStreamBytes` for streamed ones. A `game.budgets.profile` such as `web` sets them all. `audio.inspect`, the build and both players enforce the same limits, and the error names the setting to raise. `samples.limits` in the report shows the limits in use. A reader costs six processing units per frame. Loaded source bytes are budgeted separately from finite graph caches and from decoded Web Audio cues. If a WAV also plays as a direct cue, account for the additional browser decode.
* Readers accept project IDs only. The native tools resolve verified immutable files. The portable player checks the sealed build manifest and byte digests. Missing files and out-of-range intervals fail inspection, build and rendering. A missing graph input has no preset fallback.


## Inspect and verify

`audio.inspect` returns `samples.files` keyed by the asset ID after DSP expansion. Inspect `sourceRate`, `frames`, `channels`, `pcmBytes` and encoded `bytes`. A build reports these costs under `graphSamples`. During play, `runtime.audio` exposes active reader positions at `mixer.graphs.continuous.state.active[].readers`. Each row gives the next source frame, fractional position, source rate, wrap count and completion flag.

A [version 1 DSP library](continuous-audio.md) may embed readers and expose rate as a control. It cannot open a file itself. A consuming graph resolves the input from its project. For a low-level host, compile a `GraphBank` and bind each required WAV once with `bind_sample(id, bytes)` in [bank_graph_samples.blood](../packages/sound/src/bank_graph_samples.blood). Bind all inputs before starting a voice.

The fixture authors one stereo signal with loud guard samples outside its crop. It tests exact loop boundaries, a bad crop, missing data, a DSP library, rate automation, 137-frame stream packets, the film mixer, a 44.1 kHz device context and rejection of a changed delivery file.


The 184b run matched native and Wasm PCM16 hashes. Packetized output and the offline film mixer both matched the reference float samples exactly across 48,000 stereo frames. A live 44.1 kHz AudioWorklet retained one active reader through five wraps and the speed change.


## Audition another recording

With an authorized control attachment, [try one or more revision-owned WAV files](live-audio.md#try-another-recording-in-a-graph) on the running graph. Supply the logical file IDs and the replacement asset IDs and SHA-256 pins in `runtime.audition.sampleBindings`. A successful substitution applies only to new starts of the selected cue. Other cues reading the original file are unaffected. The same page shows how to [compare three captures and restore the binding](live-audio.md#compare-two-revisions). Use the [beat-length edit program](audio-loops.md) to prepare an alternate clip with a matching period.

