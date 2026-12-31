# Cut a measured, beat-length loop

[Audio loop](../examples/programs/audio-loop.venom) is an authoring program that uses the [Audio plugin](../plugins/audio/README.md). It keeps the requested duration and first retained frame, uses the preceding sound as a crossfade handle and compares stereo power **inside** the overlap. A low click at the wrap can hide a large level dip just before it. The program renders a conventional smooth repair alongside its selection so an agent can audition both.

Run it with `script.run`. The game gets an ordinary stereo WAV.

## Make a preview

Import a WAV with `asset.import` and a `settings.cue`. Send the text of the program as `source` to `script.run` and put these fields in `input`.

```json
{
  "asset":"performance",
  "bpm":120,
  "beats":2,
  "firstFrame":8640,
  "overlapFrames":3840
}
```

All editing positions, including the handle, use the 48 kHz clock after sample rate conversion. A frame holds both channels. The example starts at 180 ms and loops for exactly 1 second, blending only the last 80 ms. The recording must extend at least through frame 56,639. An undersized handle or a short tail fails before rendering.

| Input | Meaning |
| --- | --- |
| `frames` | Exact period, 192 through 2,880,000 edit frames. Supply this field or a tempo and beat count. |
| `bpm` and `beats` | 30–300 BPM with up to three decimals and 1–256 integer beats. The nearest whole frame is used. |
| `firstFrame` | First retained frame. Requires at least `overlapFrames` of pre-roll. |
| `overlapFrames` | 96–8,192 frames, at most half the period. |
| `searchFrames` | Defaults to zero. Also score starts this many frames earlier and later, clipped to available handles. At most 2,048 frames and half an overlap. A nonzero value permits moving the downbeat. |
| `bridgeFrames` | Maximum displacement for the optional phase bridge, in frames. Defaults to the smaller of 384 and half the overlap. Limit 768 and half the overlap. Set to 0 to disable it. |
| `images` | Defaults to true. Set false to skip drawing the comparison PNGs. |

The [limits](../plugins/audio/editing.md#measurements-and-limits) of the plugin still apply. Add `sourceSha256` to refuse a changed recording. The program needs project PCM frame metadata. For an older asset without it, import the PCM16 source under a new ID.

Inspect `result.ranked` for the search estimates. `result.before` and `result.after` rescan the exact WAV output over the whole overlap. `result.measurement` supplies peak, clipping, seam, spectrum, markers and loudness. The `products` entries `before` and `result` are WAVs in `base64`. `waveform` and `spectrogram` compare them on the same axes. `recipe` is the edit. The project does not change.

## Use the loop

Listen to both WAVs. Then write `products.result.base64` to a file and import it under a new ID. This does it from a shell in one go, with `input.json` as above and `SESSION` as the project session.

```sh
python3 - <<'PY'
import base64, json, subprocess
source = open("examples/programs/audio-loop.venom").read()
request = json.dumps({"source": source, "input": json.load(open("input.json")), "requestKey": "loop-1"})
reply = subprocess.run(["pe", "--session", "SESSION", "script.run", "--args", "-"],
                       input=request, capture_output=True, text=True, check=True)
open("looped.wav", "wb").write(base64.b64decode(json.loads(reply.stdout)["result"]["products"]["result"]["base64"]))
PY
```

Move `looped.wav` to the `assets/` folder of the project. Import it with `asset.import` and `"settings":{"cue":"looped"}`. The [live preview workflow](live-audio.md) can play it in the running game and restore the earlier sound.

For a score reader, supply the new file to `audio.arrange` under its asset ID and set the stem source to `{"type":"sample","file":"looped","beats":2}`. When `grid.fitRate` is true, the nearest frame is slightly off the exact rational period. Either change the beat grid or explicitly opt into `fitRate:true` on the reader and inspect the returned pitch and duration change. The kit never silently changes the reader rate.

## Selection and limits

The baseline and all direct candidates use the `loop` edit of the plugin from `firstFrame - overlapFrames` up to the exclusive end `firstFrame + period`. Its overlap is consumed from the handle. At playback wrap the last and first samples were adjacent in the recording. The kit checks smooth, linear and equal-power weights at each allowed position.

Strong negative correlation can cancel all three direct fades. In that case an optional two-stage equal-power transition uses one nearby slice of the actual tail. The program searches short negative lags for low correlation to both endpoints. The intermediate waveform is continuous through the midpoint. The two transitions have a combined width equal to the requested overlap. This can move short transients and alter instantaneous pitch inside the join. For speech, drum attacks or tightly synchronized layers, keep `searchFrames` at zero, try `bridgeFrames:0` and inspect the waveform at the join.

The search samples up to 48 stratified frames in each of 16 bins. It compares the power in each adjacent pair with the linear interpolation of the two source powers. Power sums the squared left and right samples, which preserves opposite-polarity stereo. A −80 dBFS floor reduces the influence of quiet rounding noise. Lower scores favor small RMS and worst-window dB errors, small local slope residuals and the original start. A phase bridge and predicted overload both carry penalties. The final full-resolution pass checks every overlap sample. A worse result can revert to the baseline. A clipped equal-power result is rerendered with a complementary curve, and remaining clipping stops the operation. Sample peaks do not bound intersample peaks. The search does not guarantee a musically appropriate edit or seamless device playback.

## Measured result

These numbers come from one recorded instrument tone and from synthetic signals. The peak range compares sixteen windows of 5 ms at the end of the loop.

| Input | Smooth repair | Selected repair |
| --- | ---: | ---: |
| Live recorded tone, 5 ms peak range | 2.911 dB | 0.0035 dB |
| Recorded tone, worst stereo power error | 3.10 dB | 0.31 dB |
| Opposite-phase 220.5 Hz stereo, 5 ms peak range | 15.97 dB | 0.143 dB |
| Opposite-phase stereo, worst power error | 18.89 dB | 0.53 dB |
| In-phase stereo, worst power error | 0 dB | 0 dB |

The cancellation case has mirrored left and right channels. A separate one-channel, 44.1 kHz test at 123 BPM missed its exact period by −0.2683 frames. Strict score binding refused it. With explicit rate fitting the remaining error was −0.00033 frames.
