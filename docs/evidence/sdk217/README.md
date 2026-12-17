# Development kit 217

[636-entry receipt](receipt.json) · [Deformation](panel.json) · [Independent cloth case](cloth.json) · [Fuel samples](fuel.json) · [Camera plan](camera.json)

This is a local Apple Silicon development kit. Its `sdk.json` SHA-256 is `43d17b7ad7f05b149d3a0d8e26083c87c32dc671ca3c9d0a17b02a3f81533dbd`. The fixtures use Chromium 147.0.7727.15 on WebGPU. The GPU and simulation guest contracts retain their previous versions.

## Read a deformed mesh

The original query for tag 2001 trapped while interpreting a stream descriptor as a morph offset. The diagnostic now separates the stream flags and the shape index, reads the submitted GPU position ranges, and applies the same current and previous positions, transform, interpolation, weight and displacement bound. The diagnostic ID raster uses the deformed vertex path.

A fresh export of an isolated copy of the original synthetic scene kept the project revision and plugin lock. The original probe script received 61,707 object pixels at tick 2. The diagnostic query returned the same count within its six-second timeout, with no browser errors. `originalSdk` identifies the source fixture. `pin` identifies the new kit that produced the result.

An independent panel test displaces all 24 packed vertices six metres and moves the panel another half metre on the next tick. It checks **every pixel** of its diagnostic mask against the ID pass on Standard and Compact and verifies the world bounds to 0.1 mm. The 12 observations include interpolation at 0, 0.25, 0.75 and 1 and a rewind. The reference, unmodified, deformed and removed cases also cover film output. The diagnostic mask comparison itself runs on the two interactive profiles. Removing the stream restores the original build ID. Five invalid configurations were refused.

## Inspect peak fuel

`plugin.run` keeps the short trace for ticks 1 through 4 and the last tick. The separate `report.hookPeaks` summary covers all committed ticks. For a 13-tick fixture a post-physics hook reached 72 fuel at tick 7. Independent prefix runs agreed on all 13 values. CLI, MCP and Psychoscript matched. A separate unit test exercises the 600-tick boundary. The maximum is a fuel measurement, independent of elapsed time.

## Plan a clear camera path

[The camera planner](../../camera-arm.md) checked a recorded ride from build `b2d7ae93e0eb4e48b044`. Of 34 samples, 28 hit authored geometry and 32 changed with smoothing. The returned path had zero remaining hits and zero segment travel conflicts. Raising the minimum length in a separate two-sample control produced two unresolved conflicts. The query uses authored geometry at rest. It does not establish moving actor visibility, alpha-tested foliage coverage or a pleasing composition.

## Repeat from the source checkout

Set `ENGINE_HOME` to an absolute verified kit path and `TAKE` to the directory containing the same recorded ride. Use a fresh folder. The independent cloth scene is a private test input.

```sh
export ENGINE="$ENGINE_HOME/pe"
python3 -B tests/gpu-deformation.py target/my-panel --engine "$ENGINE"
node tests/gpu-deformation.mjs target/my-panel
python3 -B tests/plugin-peaks.py --engine "$ENGINE"
python3 -B tests/camera_arm.py "$ENGINE" "$SESSION" "$TAKE"
```
