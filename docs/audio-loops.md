# Cut a measured, beat-length loop

[Audio loop](../examples/programs/audio-loop.psy) is an authoring program for the [Audio package](../plugins/audio/README.md). It keeps the requested duration and first retained frame, uses the preceding sound as a crossfade handle and compares stereo power **inside** the overlap. A low click at the wrap can hide a large level dip just before it. The program renders a conventional smooth repair alongside its selection so an agent can audition both.

The kit runs through `script.run` and the public package tools. The game receives an ordinary immutable stereo WAV and needs no editor. Package 0.1.0 release 09 is unchanged.

## Make a preview

Install Audio and import a WAV. Obtain the package release SHA-256 from `plugin.package.inspect` or its installed lock. Send the program text as `source` to `script.run`, supply a fresh request key and put the following fields in `input`. The SHA placeholders must contain the actual 64 lowercase hexadecimal digits.

```json
{
  "sha256":"<Audio release SHA-256>",
  "asset":"performance",
  "sourceSha256":"<WAV SHA-256>",
  "bpm":120,
  "beats":2,
  "firstFrame":8640,
  "overlapFrames":3840
}
```

`sourceSha256` is optional in a dry run. The reply pins the bytes used. All editing positions, including the handle, use the 48 kHz clock after sample rate conversion. A frame holds both channels. The example starts at 180 ms and loops for exactly 1 second, blending only the last 80 ms. The recording must extend at least through frame 56,639. An undersized handle or a short tail fails before rendering.

| Input | Meaning |
| --- | --- |
| `frames` | Exact period, 192 through 2,880,000 edit frames. Supply this field or a tempo and beat count. |
| `bpm` and `beats` | 30–300 BPM with up to three decimals and 1–256 integer beats. The nearest whole frame is used. |
| `firstFrame` | First retained frame. Requires at least `overlapFrames` of pre-roll. |
| `overlapFrames` | 96–8,192 frames, at most half the period. |
| `searchFrames` | Defaults to zero. Also score starts this many frames earlier and later, clipped to available handles. At most 2,048 frames and half an overlap. A nonzero value permits moving the downbeat. |
| `bridgeFrames` | Maximum displacement for the optional phase bridge, in frames. Defaults to the smaller of 384 and half the overlap. Limit 768 and half the overlap. Set to 0 to disable it. |
| `images` | Defaults to true. Set false to skip drawing the comparison PNGs. This option is part of the recipe pin. |

The [package limits](../plugins/audio/editing.md) on work, packet size, fuel and memory still apply. The kit needs project PCM frame metadata. For an older asset without it, import the PCM16 source under a new ID.

Inspect `result.ranked` for the search estimates. `result.before` and `result.after` rescan the exact WAV output over the whole overlap. `result.measurement` supplies peak, clipping, seam, spectrum, markers and loudness. The `files` entries `before` and `result` are playable WAV artifacts. `waveform` and `spectrogram` compare them on the same axes. Use `artifact.read` with each ID in chunks of at most 262,144 bytes. `files.source` is the complete pinned edit document. No project revision changes in a dry run.

## Save the exact reviewed edit

Repeat the request with a new key, the same options and the reported `sourceSha256`. Add this object to `input` using both hashes from the result. Choose names that are unused. Set the credits and distribution choice to match your rights.

```json
{
  "commit":{
    "document":"scoreLoop",
    "asset":"looped",
    "recipeSha256":"<reviewed recipe SHA-256>",
    "resultSha256":"<reviewed WAV SHA-256>",
    "author":"Studio",
    "license":"Original recording",
    "distribute":false
  }
}
```

The program repeats the search, checks both review pins and calls `plugin.apply`. It recooks the stored document using its exact digest and the original asset, checks the WAV hash and calls `plugin.bake`. These are two revision commits. A failed bake can leave the saved document at `documentRevision`. Inspect `plugin.documents` before retrying with different inputs. The original asset stays intact. `result.revision` identifies the new WAV revision. The [live preview workflow](live-audio.md) can audition that revision and restore the earlier sound.

For a score reader, supply the new file to `plugin.cook` with `method:"arrange"` under its asset ID and set the stem source to `{"type":"sample","file":"looped","beats":2}`. When `grid.fitRate` is true, the nearest frame is slightly off the exact rational period. Either change the beat grid or explicitly opt into `fitRate:true` on the reader and inspect the returned pitch and duration change. The kit never silently changes the reader rate.

## Selection and limits

The baseline and all direct candidates use the package's `loop` edit from `firstFrame - overlapFrames` up to the exclusive end `firstFrame + period`. Its overlap is consumed from the handle. At playback wrap the last and first samples were adjacent in the recording. The kit checks smooth, linear and equal-power weights at each allowed position.

Strong negative correlation can cancel all three direct fades. In that case an optional two-stage equal-power transition uses one nearby slice of the actual tail. The program searches short negative lags for low correlation to both endpoints. The intermediate waveform is continuous through the midpoint. The two transitions have a combined width equal to the requested overlap. This can move short transients and alter instantaneous pitch inside the join. For speech, drum attacks or tightly synchronized layers, keep `searchFrames` at zero, try `bridgeFrames:0` and inspect the waveform at the join.

The search samples up to 48 stratified frames in each of 16 bins. It compares the power in each adjacent pair with the linear interpolation of the two source powers. Power sums the squared left and right samples, which preserves opposite-polarity stereo. A −80 dBFS floor reduces the influence of quiet rounding noise. Lower scores favor small RMS and worst-window dB errors, small local slope residuals and the original start. A phase bridge and predicted overload both carry penalties. The final full-resolution pass checks every overlap sample. A worse result can revert to the baseline. A clipped equal-power result is rerendered with a complementary curve, and remaining clipping stops the operation. Sample peaks do not bound intersample peaks. The search does not guarantee a musically appropriate edit or seamless device playback.


## Reproduce

Run the independent [kit test](../plugins/audio/tests/kit/loops.py) on a fresh output path. Supply the installed Audio package directory containing `plugin.json` and the same SDK for the launcher, client and browser resources.

```sh
python3 -B plugins/audio/tests/kit/loops.py --sdk "$ENGINE_SDK" \
  --package "$AUDIO_PACKAGE" --out target/audio-loop-check
```

Use `--stage edit` for the native-only phase or `--stage audition` for the live comparison. A development host can use `--engine` and `--client` instead of `--sdk`. The browser trial is muted. It builds the scene with the conventional smooth repair, attaches to the running game, imports the original recorded instrument, obtains the kit draft, applies the reviewed recipe, bakes a new asset, compiles a score reader, previews the new sound and restores the original. The exact same cue, listener and events are measured on all three takes.

The fixtures contain only synthetic signals and the G18 test's [game instrument recording](../plugins/audio/tests/review/host188/source.wav). The independent check compares the maximum and minimum absolute peaks of sixteen consecutive 5 ms windows at the end of the loop. This simple envelope test suits sustained tones. It is separate from the kit's stereo power ranking.


## Measured result

The [reference run](../plugins/audio/tests/review/loops/report.json) used development host and player 188 with the same source-rate and worklet clock fixes as the [G18 qualification](../plugins/audio/verification.md). It did not use a sealed SDK. All three live taps completed on the first attempt with the same listener. Physical device playback was outside the test.

| Input | Smooth repair | Selected repair |
| --- | ---: | ---: |
| Live recorded tone, 5 ms peak range | 2.911 dB | 0.0035 dB |
| Recorded tone, worst stereo power error | 3.10 dB | 0.31 dB |
| Opposite-phase 220.5 Hz stereo, 5 ms peak range | 15.97 dB | 0.143 dB |
| Opposite-phase stereo, worst power error | 18.89 dB | 0.53 dB |
| In-phase stereo, worst power error | 0 dB | 0 dB |

The [smooth](../plugins/audio/tests/review/loops/smooth.wav), [selected](../plugins/audio/tests/review/loops/selected.wav) and [restored](../plugins/audio/tests/review/loops/restored.wav) captures each repeated on the same 48,000-frame interval. Restoration matched the first capture byte for byte. The 120 BPM two-beat score reader used rate 1 and zero pitch correction. The [recipe](../plugins/audio/tests/review/loops/selected-source.json) and [waveform pair](../plugins/audio/tests/review/loops/selected-waveform.png) retain the exact comparison.

The cancellation case uses mirrored left and right channels and an opposite-phase wrap. Compare the [smooth fade](../plugins/audio/tests/review/loops/opposite-before.wav) with the [two-stage fade](../plugins/audio/tests/review/loops/opposite-result.wav) in stereo. A separate one-channel, 44.1 kHz test at 123 BPM missed its exact period by −0.2683 frames. Strict score binding refused it. With explicit rate fitting the remaining error was −0.00033 frames. Tests also rejected short handles, bad hashes, conflicting duration controls and a reused bake ID.

