# Listening to a running game

Use [live attachment](live.md) to hear a change in context. `runtime.audio` reads the current game's mixer. `runtime.audioCapture` taps the live Web Audio render graph. `runtime.audition` can trigger cues, temporarily replace one cue and restore it. Each operation is available through the CLI, MCP and Psychoscript.

The tap is scoped to the game. It never opens a microphone, records another tab, changes device settings or unblocks sound on its own. An ordinary exported game has no privileged attachment or preview route.

## Observe first

Open a development instance with `controls:true` when testing interactions. A read attachment can inspect the clock, listener and routing. A separate `access:"control"` attachment plus the session's execute grant is required for a capture or an audition. Use the normal in-game sound and start controls. If sound has yet to be activated, the observer reports why it is unavailable.

```js
const watch = await call("runtime.attach", {
  instance:ctx.input.instance, requestKey:ctx.input.id + "/watch"
})
const info = await call("runtime.audio", {attachment:watch.attachment})
return {
  ready:info.available, reason:info.unavailable, rate:info.sampleRate,
  at:info.clock.sample, pose:info.listener, routes:info.routing,
  finite:info.voices, continuous:info.mixer?.graphs?.continuous?.state?.active
}
```

The current listener ID is `camera`. A missing spatial pose is explicit in `listener.spatial`. Unknown listeners report `available:false`. The mixer also reports loaded files, tracked and virtual voices, decoder memory, event history, declines and errors. Parameter values and [reader cursors](sample-reader.md) live under the continuous stream state. Monitor `previewStream` separately during a graph audition.

## Capture the actual signal

The game context defines the output clock. Use integer stereo frame numbers at the reported sample rate. Request the next `frames` with optional `leadSamples` (default 4,096, maximum 96,000), or a half-open absolute `range:[first,end]`. Each request covers 1–384,000 frames and must end within the next 12 seconds. A range in the past cannot be reconstructed from this tap. For a production retake from replay, use the [film mixer](cinema.md).

Omit `events` to capture gameplay untouched. Supply ordered events when comparing the same triggers at the same point in each capture. The event `offset` is in output frames relative to the requested start. This differs from a simulation event's `offsetSamples`, which counts 48 kHz samples within a tick.

```js
const link = await call("runtime.attach", {
  instance:ctx.input.instance, access:"control", requestKey:ctx.input.id + "/control"
})
const attachment = link.attachment
const info = await call("runtime.audio", {attachment})
if (!info.available) return info
const take = await call("runtime.audioCapture", {
  attachment, listener:"camera", buses:["effects","dialogue"],
  frames:2 * info.sampleRate, leadSamples:7000, requestKey:ctx.input.id + "/take"
})
return {attachment, take}
```

* `["master"]` taps the game's stereo output after master volume, sends and compressor.
* Select any subset of `music`, `ambient`, `effects`, `dialogue` and `ui` for a dry post-fader sum. Music includes ducking. The sum excludes room returns and master processing. Duplicate names and combinations with master are rejected.


An AudioWorklet reads only those nodes. Its extra output is silent, so tapping a bus does not double the sound. The worklet keeps only contiguous samples. A missed render quantum stops the take and reports the omitted interval in `droppedRanges`. Inspect `requested`, actual `range`, `frames`, `missingFrames`, `complete` and `diagnostics.captureDiscontinuity` before comparing takes. An unavailable source returns no audio artifact. Repeat an incomplete measurement with a fresh request key and keep the original partial report.

## Compare two revisions

Supply the existing WAV cue, the proposed revision, the replacement's immutable WAV asset ID and optionally its SHA-256. The original build and current project head stay unchanged. Applying a recipe or changing authored bindings is a separate project edit.

```js
const {attachment, id, revision, cue, asset, sha256} = ctx.input
const info = await call("runtime.audio", {attachment})
if (!info.available) return info
const spec = {
  attachment, listener:"camera", buses:["dialogue"],
  leadSamples:7000, frames:3 * info.sampleRate,
  events:[{cue, bus:"dialogue", offset:2400, repeat:2}]
}
const take = suffix => call("runtime.audioCapture", {...spec, requestKey:id + suffix})
const before = await take("/a")
if (!before.complete) return before
const change = await call("runtime.audition", {
  attachment, action:"preview", cue, revision, asset, sha256, requestKey:id + "/bind"
})
if (!change.preview) return change
let after
try {
  after = await take("/b")
} finally {
  await call("runtime.audition", {
    attachment, action:"restore", preview:change.preview.preview, requestKey:id + "/undo"
  })
}
return {before, after, restored:await take("/a2")}
```


Use a fresh `id` per comparison. Set the duration to include both repetitions and the release. Compare the same pose, channel layout and bus selection. Capturing while the listener moves is valid, but the change in pose can influence the result. Stamps give the observed eye, target, roll, tick, displayed frame, sample and voice count over the measurement interval.

For graph revisions, supply `graph` instead of `asset`. The existing cue must already address a graph. Parameters on a continuous replacement need compatible declarations. Omitted graph inputs keep the running build's original source bytes. To audition [repaired loops](audio-loops.md) or new WAVs on the running cue, explicitly bind the revised samples as shown below.

Only one substitution may be active. The owner can undo it by token. Detaching the owner removes the substitution. Restoration changes the cue binding for subsequent starts. It cannot rewind a voice already played, undo a scheduled parameter change or recreate a listener trajectory. Save chosen changes through the regular project revision workflow.

### Try another recording in a graph

The following program fragment replaces the sample named `recorded` inside the graph `pad` with the WAV asset `looped` from the selected project revision. The recording can have been imported or baked after the game started. Run [the complete A/B program](../examples/programs/audio-graph-ab.psy) through `script.run` to capture the original, preview and restored signals.

```js
const {attachment,revision}=ctx.input
const {sha256}=await call("asset.inspect",{id:"looped",revision,verify:true})
const candidate=await call("runtime.audition",{
  attachment,action:"preview",revision,cue:"pad",graph:"pad",
  sampleBindings:{recorded:{asset:"looped",sha256}},
  requestKey:ctx.task+"/preview"
})
```

Bind by the `file` ID after DSP expansion. Every matching reader in the selected graph uses those bytes. Another graph sharing that file retains its own input. New cue starts receive the preview. Sustained instances already playing are not retimed. Stop and restart the instance to hear the new attack. The `preview` receipt lists the verified binding under `sampleBindings.recorded` and the effective frame count, channel count and source rate under `samples.files.recorded`. The top-level preview `sha256` identifies the complete graph packet. It can pin a later identical request. Each inner hash identifies one original WAV.

Every replacement requires its own asset ID and exact SHA-256 from the selected immutable revision. If the revision uses a changed or previously absent file ID, supply an explicit binding for it, even when the logical and replacement IDs are identical. Existing source-frame crops must remain valid. A different sample rate changes the duration of a fixed frame crop. The original graph, sibling readers, project head and build remain unchanged. An earlier player without sample library v1 rejects the replacement. It can still audition ordinary revisions using shipped files.

The active graph uses its usual limit of 32 file IDs and 8 MiB of encoded WAVs. The temporary packet, including graph data, pinned identities and replacement bytes, must also fit 8 MiB. Unknown bindings, unverified or missing assets, invalid intervals, read-only attachments and incorrect restore tokens fail. The host loads revision-owned assets and verifies the selected bank before sending any data. The development page verifies the packet and individual WAV bytes before installing the replacement. A shipped game has no development control endpoint.

For the A/B program supply `attachment`, `cue`, `graph`, `sampleBindings`, `frames`, `buses` and `events` in `input`. `revision` defaults to the current authoring revision. Capture offsets use the reported output rate. For instance, on a 48 kHz device try `frames:62400`, `buses:["effects"]` and `events:[{cue:"pad",instance:"trial",offset:1920},{stop:"trial",offset:59040}]`. Check `complete`, `listenerMatched`, `changed` and `exactRestore` along with the three WAV, float and image artifact IDs. Natural changes in a playing scene can prevent exact PCM restoration even when the binding is correctly restored. If the host or script stops during the trial, inspect `runtime.audio` and restore the token or detach the owner.

### Schedule a control

`runtime.audition` with `action:"play"` accepts either a cue name or the same event list as a capture. Use a stable instance name for a continuous graph. Playback runs through the ordinary voice allocator. Overrides obey the usual gain, pitch, distance, bus and priority limits.

```json
[
  {"cue":"pad","instance":"trial","offset":0},
  {"parameter":"speed","value":2,"offset":12000},
  {"stop":"trial","offset":36000}
]
```

Use one of `cue`, `parameter` or `stop` per row. Include `value` for a parameter. Schedule at most 64 ordered triggers. A WAV row can use `repeat` from 1 to 8. Repetition uses source frames, source rate and pitch. Each repeat starts at `offset + round(index × frames × outputRate / (sourceRate × pitch))`. The engine computes absolute boundaries, avoiding cumulative rounding. Preview PCM16 keeps the original source rate and must fit the 24 MiB bank alongside files held for restoration. The receipt reports `preview.decodedFrames` and `preview.rate`. The 64-event limit includes expanded repeats. Allow at least 15 ms before the first scheduled trigger. A control directed at a running graph can affect other voices using the same parameter.


## Evidence

A successful observation retains three private artifacts. Read them by `id` through `artifact.read` in chunks up to 262,144 bytes. Verify `metadata.sha256`.

| Field | Content |
| --- | --- |
| `artifact` | Playable stereo WAV at the observed sample rate. The 16-bit copy rounds and clamps to PCM range. |
| `floatArtifact` | Exact little-endian stereo float32 frames from the tap, interleaved L R. Values above full scale remain measurable. |
| `visual` | PNG of each channel's min/max envelope and a shared log-frequency spectrogram. Red marks samples at or above full scale. |

Use `analysis.axes` for pixel coordinates, seconds, frequency and level range. The spectrum uses 1,024-sample Hann windows and mean stereo power. A peak is the strongest measured FFT bin. Its frequency resolution is `sampleRate / 1024`. Compare the same number of captured samples at the same rate for common axes.

`analysis.levels` reports sample peak and RMS in dBFS, channel peaks, the count of samples at or above full scale, and ungated K-weighted stereo loudness in LKFS over the whole reported interval. A null logarithmic value denotes silence. This analysis does not estimate intersample peaks or program-gated loudness.

Check `meters` for each selected bus and `scheduled` for the requested and actual event sample. `clock` holds the browser's context timestamp and available latency estimates. `setupMs`, `elapsedMs` and `analysis.analysisMs` cover observer setup, capture wall time and native analysis. Per-quantum tap timing and over-budget counts require an exposed high-resolution worklet clock. `tapProcessing` is null otherwise. Late DSP commands and captured render discontinuities are observable. Physical speaker output, hardware underruns and full device processing cost remain unmeasured.


## Separate listener updates from sound transport

During a moving-camera take, inspect `diagnostics` before deciding which commands need more lead. The following counters are differences between two snapshots of the continuous worklet. They are null when the worklet cannot report both values.

| Observation | Meaning |
| --- | --- |
| `listenerCommands`, `lateListenerCommands` | Listener poses and the subset received after their stream sample. |
| `transportCommands`, `lateTransportCommands` | Starts, stops and parameter edits in the continuous stream, with the same lateness rule. |
| `lateStreamCommands` | Sum of both late counters, retained for earlier clients. |
| `listenerCuts`, `listenerClockReversals` | Explicit hard pose changes and out-of-order pose timestamps. |
| `streamDiscontinuities`, `streamResets` | Device frame counter jumps between processing quanta and explicit restarts. |
| `streamCatchUpSamples`, `streamReanchors` | Unavailable source frames advanced through the DSP and count of larger clock changes requiring a new anchor. |
| `clockLagAtMessage`, `clockBracketed` | How many output frames the sampled main-thread clock lagged the end of the tap when data arrived, then whether observed timestamps span the interval. |

The worklet posts status at about 10 Hz. Adjacent snapshots can include a command just outside a short tap. Read the actual `range`, `complete`, `droppedRanges` and `diagnostics.captureDiscontinuity` for tap continuity. A worklet can finish an interval before the context publishes the final clock value. The observer waits up to 100 ms for a real closing timestamp and keeps the original sample range. If `clockBracketed` is false, the timestamps alone do not substantiate that interval.

For example, `lateListenerCommands:1` with `lateTransportCommands:0` means one pose reached the worklet late. It gives no evidence of a missed cue. [The continuous stream guide](continuous-audio.md#clock-diagnostics) explains the lead and timing units.

## Verified scope

```sh
python3 -B tests/live-audio.py --engine target/release/engine --client target/client --browser
```

The [182 run](evidence/live-audio-182.json) authored a fresh game through public commands, including MCP. Nine complete 48 kHz live taps covered two synthesized test WAVs, substitution and restore, continuous parameter edits, simultaneous sample and graph voices, a graph revision, an absolute post-limiter interval and two keyboard-driven captures of the same sustained voice. The restored PCM16 hash matched the original. Read-only access, a wrong digest, an invalid control and restoration by the wrong attachment were rejected. The original export contained no development audio hook.

A separate private regression in [live-game-loop.py](../tests/live-game-loop.py) used an authorized recorded game source and a loop repair. Three complete stereo takes of 127,200 frames each were observed at 48 kHz. Restoring the original cue reproduced the first playable PCM16 hash. The tested repair lowered the measured source seam residual from 0.01144 to 0.000244. Its licensed media, project and capture artifacts stay private.

The 182 charts use machine-readable axes. The newer source also prints calibrated labels around the same sample-bearing pixels. The rendering test uses a synthesized antiphase signal to guard against accidental mono cancellation in the spectrum.


The [187 timing checks](evidence/audio-clock-187.json) cover a 103,200-frame score and three 20,640-frame acoustic probes in a muted local browser. All four captures had positive listener lead and zero late transport or listener commands. A separate 44.1 kHz fixture deliberately submitted one stale pose and one stale edit. The counters advanced independently and their sum was two. A first attempt at the nine-tap synthetic test exposed an interrupted absolute master range missing 5,824 frames. A fresh run captured all nine complete ranges. Neither clock diagnostics nor a successful tap establish physical output quality.

### Evidence for sample substitution

The [sample substitution test](../plugins/audio/tests/kit/graph.py) uses the unmodified Audio 09 package in a blank game. The [development receipt](../plugins/audio/tests/review/graph/report.json) identifies the debug host, player 193, graph module and private harness. The first cold debug build exceeded the fixture's five-minute wait during player compression. The successful trial used the engine's byte-verified generic player transfer cache from a 193 build. It completed eight direct captures on their first attempts and a further three captures through Psychoscript. The proof does not certify a sealed SDK or physical output.

A continuous reader looped the [smooth version](../plugins/audio/tests/review/graph/before.wav). After launch the test imported the [selected edit](../plugins/audio/tests/review/loops/selected-result.wav) from the loop kit and previewed that recording on the same reader. The [preview](../plugins/audio/tests/review/graph/selected.wav) reduced the last 80 ms peak range from 2.911 to 0.0035 dB on 5 ms windows. The [restored recording](../plugins/audio/tests/review/graph/restored.wav) matched the initial PCM exactly. Both versions repeated after 48,000 samples.

A finite graph used two readers. Replacing one with a mono 44.1 kHz recording brought in 440 Hz while the unmodified 48 kHz reader retained its 660 Hz tone. Replacing both moved the second tone to 880 Hz. A separate sibling cue sharing the original file remained byte-identical during the continuous audition. The test also verifies the packet pin, wrong-owner refusal, cleanup on detach, previewing a graph with a previously unshipped logical file ID and an unchanged static manifest.

```sh
python3 -B plugins/audio/tests/kit/graph.py --sdk "$ENGINE_SDK" \
  --package "$AUDIO_PACKAGE" --out target/audio-graph-check
```

