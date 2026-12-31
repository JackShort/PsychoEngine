# Find and repair a short click

A loop can have a clean seam and a sharp click halfway through. `audio.analyze` with `scanClicks:true` finds such clicks, and the step `repairClicks` of `audio.edit` replaces the frames that you name. The project does not change.

```sh
./pe --session "$SID" audio.analyze '{"args":{"scanClicks":true},"files":[{"id":"take","asset":"motor"}]}'
```

The result is in `report.after.clicks`. Each entry of `candidates` has a channel and a range of frames. A drum attack can look like a defect, so listen and look at the waveform before you choose. This repairs one frame on the left and four on the right. The positions belong to one recording. Take them from your own.

```sh
./pe --session "$SID" audio.edit '{"files":[{"id":"take","asset":"motor"}],"includeBase64":true,
  "args":{"revision":"clean","compare":"take","output":"clean","steps":[{"id":"clean","op":"repairClicks","input":"take","regions":[
    {"channel":"left","start":7392,"end":7393},{"channel":"right","start":16512,"end":16516}]}]}}'
```

`report.difference` compares the two sounds, and `products.result.base64` is the repaired WAV. Listen to the products `before` and `result`, and compare the waveforms. To keep the result, write it to a WAV file and import it with `asset.import` under a new ID. [clicks.json](examples/clicks.json) is a full recipe.

To check a running game, record a bus with `runtime.audioCapture` and pass that WAV to `audio.analyze`. The positions in such a recording belong to the mix, so do not use them to edit a file. Voices, filters and quiet playback can hide a click.

## How it works

- All positions are half-open ranges on the decoded 48 kHz stereo edit clock. Changing a different-rate input to this clock can spread a one-sample click across neighbouring frames.
- The scan uses consecutive fourth differences in each channel, independent of the spectrogram's sparse windows. Both outer residuals must reach 0.02 of full scale and 10 times the RMS residual of the two local context windows. It groups up to four quiet residuals inside a transient, subtracts the four-frame difference tail and proposes runs of one to eight frames. The first and last 32 frames lack full context. Dense or masked events can go undetected. Counts in `excluded` describe rejected groups. `total` and `omitted` indicate when more than 64 candidates qualified.
- Each explicitly selected region needs 32 available frames on either side. Keep at least 32 unmodified frames between repairs on the same channel. Select `left`, `right` or `both`. Use up to 64 regions per step. Unknown channels, overlaps, insufficient context and invalid ranges fail preflight.
- The repair fits an eight-lag linear predictor to the two intact neighbourhoods. A regularized least-squares fit estimates all missing samples together from both directions, with a bound on extrapolated peaks. It only changes requested channel samples and preserves duration. The fitted values are estimates. This method does not restore prolonged dropouts, clipped passages or missing audio quanta.
