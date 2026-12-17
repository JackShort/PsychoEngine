# Find and repair a short click

A loop can have a clean seam and a sharp click halfway through. Use the [Psychoscript program](examples/clicks.psy) to inspect its source and hear it on a running game's bus. Review the precise intervals before making a new asset. The program can audition that asset on the same instance and restore the original cue binding.

## Listen to gameplay

Install Audio 0.3.0 with the `audio.dsp` grant. Pass the program as `source` to `script.run`. Use a fresh request key on each invocation and supply the fields below in `input`. Replace all placeholder values with the inspected IDs and hashes. Allow sufficient time for three captures and analysis. The short example uses `timeoutMs:60000`.

```json
{
  "mode":"listen", "sha256":"<installed Audio release SHA-256>",
  "attachment":"<control attachment>", "bus":"effects", "frames":86400
}
```

Use a development game with sound activated and no other preview. `listen` records the next 2,048 to 96,000 samples per channel from one live bus. It sends no playback events. Try `master` or one of `effects`, `ambient`, `music`, `dialogue` and `ui`. The kit uses the camera listener and a 48 kHz output device. It never records a microphone.

Check `complete` before reviewing the result. Listen to `tap.wav` through `artifact.read`. Inspect the sample range, the two bounding simulation and frame stamps, bus meters and any stream discontinuities. `mix.clicks.candidates` uses frames relative to the capture. `intervals` places those same channel ranges on the live audio clock. A mix alone cannot identify the damaged file. **Never use bus intervals as edit positions**. Check the likely source separately.

## Replay a suspected source

```json
{
  "mode":"inspect", "sha256":"<installed Audio release SHA-256>",
  "asset":"motor", "attachment":"<control attachment>",
  "cue":"engineLoop", "bus":"effects", "repeats":2
}
```

With an attachment, **this plays the cue** twice on the running instance and captures its dry effects bus. Use a development game with sound already activated. The cue must explicitly name the file in the running revision, for example `{"file":"motor","bus":"effects","pitch":1}`. Omit the attachment, cue and bus to inspect just the file. Neither form writes to the project.

Read `clip.clicks.candidates` for the source and `before.clicks.candidates` for the captured bus. In `before.located`, each entry reports whether a candidate on that channel occurred within one frame of the corresponding range in each repeat. Unrelated voices, filtering, pan and quiet playback can obscure a click or create coincidences. Inspect the waveform and listen. A timing match alone cannot establish cause. A deliberate drum attack may look like a defect.

The program checks a unity-rate WAV cue, a 48 kHz stereo source and a 48 kHz output. It schedules one to eight repetitions between two 2,400-frame guards. The total must fit 384,000 frames. The optional `leadSamples` defaults to 8,192. For longer captures or another device rate, call `runtime.audioCapture` directly and give the complete WAV artifact to `analyze` as described below.

## Select the affected samples

Pass the returned `sourceSha256` and the reviewed `region` objects into a new request. This example replaces one sample on the left and four on the right. The example positions refer to the package test signal. Select the positions from your own recording.

```json
{
  "mode":"plan", "sha256":"<installed release>", "asset":"motor",
  "sourceSha256":"<source hash from inspect>",
  "regions":[{"channel":"left","start":7392,"end":7393},
             {"channel":"right","start":16512,"end":16516}]
}
```

Listen to `files.before` and `files.result`. Read the common-axis waveform and spectrogram PNGs with `artifact.read`. Inspect `before`, `after` and `difference`. Check the content and timing against the original, including any intentional transients. This step creates temporary artifacts only.

To keep a reviewed version, repeat that input with `mode:"save"` and add the following `commit` object. Supply your own attribution and set distribution according to the rights of the source and the new work.

```json
{
  "document":"motorRepair", "asset":"motorClean",
  "author":"<author>", "license":"<license>", "distribute":false,
  "recipeSha256":"<plan recipe hash>", "resultSha256":"<plan WAV hash>"
}
```

The program verifies both pins and the original bytes, saves the recipe, replays it and bakes a new immutable asset. Saving and baking are two explicit revision changes. A failed bake can leave the document saved. Inspect `plugin.documents` before retrying. Neither step replaces the source or rewires the running game.

## Compare and restore

Repeat the initial live input with `mode:"compare"`. Add `sourceSha256`, `candidate` and `candidateSha256` from the saved result. The game stays on its original build. The program captures the original, temporarily substitutes the candidate for new cue starts, restores the original in a `finally` block, then records the cue again. It checks the replacement hash, length and format before issuing playback. Use an idle cue. Both switching and restoring stop active voices of that cue, so keep other triggers of the same cue quiet during the comparison.

Check `complete`, `listenerMatched`, `changed`, `exactRestore`, `before.located` and `after.located`. Each take identifies its actual interval, scheduled events, meters and WAV, float and image artifacts. `comparison` contains playable A/B audio and paired plots of the two bus captures. Other activity can prevent exact restoration of the waveform even when the binding was restored. Retain interrupted receipts. After an interrupted request, check `runtime.audio` and restore a remaining preview through its owning attachment or detach it. Use a fresh key for a new comparison. The tap measures the game mixer, excluding physical speaker output.

## Cook directly

Use `scanClicks:true` with `analyze` or `edit`. For a private game capture supply `files:[{id:"take",artifact:id,sha256:hash}]` on `plugin.cook` with `args:{scanClicks:true}`. For project WAVs use the ordinary asset input. The [example recipe](examples/clicks.json) shows the `repairClicks` step. Source hashes, markers, loops, undo, branches and [editing limits](editing.md) follow the normal edit graph.

- All positions are half-open ranges on the decoded 48 kHz stereo edit clock. Changing a different-rate input to this clock can spread a one-sample click across neighbouring frames.
- The scan uses consecutive fourth differences in each channel, independent of the spectrogram's sparse windows. Both outer residuals must reach 0.02 of full scale and 10 times the RMS residual of the two local context windows. It groups up to four quiet residuals inside a transient, subtracts the four-frame difference tail and proposes runs of one to eight frames. The first and last 32 frames lack full context. Dense or masked events can go undetected. Counts in `excluded` describe rejected groups. `total` and `omitted` indicate when more than 64 candidates qualified.
- Each explicitly selected region needs 32 available frames on either side. Keep at least 32 unmodified frames between repairs on the same channel. Select `left`, `right` or `both`. Use up to 64 regions per step. Unknown channels, overlaps, insufficient context and invalid ranges fail preflight.
- The repair fits an eight-lag linear predictor to the two intact neighbourhoods. A regularized least-squares fit estimates all missing samples together from both directions, with a bound on extrapolated peaks. It only changes requested channel samples and preserves duration. The fitted values are estimates. This method does not restore prolonged dropouts, clipped passages or missing audio quanta.
