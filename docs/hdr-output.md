# HDR output

On a display that can show light brighter than SDR white, the player can present to an extended-range surface. Highlights that an SDR image clips at white then reach the display's headroom. Midtones, exposure, eye adaptation and the interface stay as they are in SDR. Where the display or platform has no extended range, the player presents SDR, and the image is the same as before this feature, pixel for pixel.

The desktop player uses Metal's extended dynamic range, and the browser uses a canvas with `toneMapping: {mode: "extended"}`. Both take an `Rgba16Float` surface in extended sRGB. SDR white is 1.0 on both surfaces, and values above 1 are brighter than white.

## Choosing the mode

The setting has three values:

| Value | Result |
| --- | --- |
| `auto` | HDR when the surface has an extended-range format and the display reports a high range. Otherwise SDR. The players use this by default. |
| `sdr` | Always SDR. |
| `hdr` | HDR wherever the surface has an extended-range format, whatever the display reports. |

* **Desktop player.** Pass `--output auto|sdr|hdr`, or let the stored preference `game.renderer.output` in the player's data folder decide. Without either the player uses `auto`. A `--script` run uses `sdr` unless `--output` is given, so a scripted capture does not depend on the display it runs on.
* **Browser.** Each page passes the stored choice (`game.renderer.output` in local storage, default `auto`) and the page's `(dynamic-range: high)` media query to the render worker. A worker cannot query media features itself. When the window moves to a display with a different range, an `auto` choice reconnects the renderer.
* **Battle page.** Settings has a Display range choice: Automatic, Standard (SDR) and High (HDR). It is stored where every page reads it.
* **From a game.** `command("output", {mode: "hdr"})` changes the setting, stores it and reconnects the renderer, as `frameLimit` does in [measurements](profiling.md). `ui.game.display.output` gives `requested` and the live `mode`.
* **`Renderer.connect`.** The options are `output`, `displayRange` (`high` or `standard`) and `headroom` (1–64). Without `output` the renderer presents SDR, so every caller written before this feature, the test fixtures included, is unchanged.

## What changes in HDR

Only the display transform changes. The transform takes a headroom: the multiple of SDR white the display reaches. A headroom of 0 (the SDR case) runs the SDR arithmetic unchanged.

* **Curves.** `film` keeps its SDR curve and adds a highlight share above scene value 0.48: `(H − 1)·t²`, where `t = e / (e + H/2)` and `e` is the value above 0.48. `neutral` starts its shoulder at 0.72 as in SDR and rolls toward the headroom instead of white. `linear` passes values through up to the headroom. Below each knee, HDR and SDR give the same values.
* **Colour above the knee.** In SDR, `neutral` fades bright colours toward white so they fit under it. In HDR they fade less. A bright saturated panel keeps more of its colour, and its weaker channels can be lower than in SDR.
* **Grade controls.** Contrast, saturation, gain and lift work as in SDR, then values are clamped to the headroom. Gamma shapes only the SDR range, so it changes no highlight above white.
* **Exposure and eye adaptation** measure scene light before the display transform. They are the same in both modes.
* **Interface, captions and debug drawing** write encoded values from 0 to 1, so they show at SDR white in both modes.
* **Headroom.** The desktop player reads the display's headroom, re-reads it every 30 frames and eases toward the new value over about half a second. The headroom follows the brightness setting, ambient light and the display holding the window. A browser reports no headroom, so the renderer assumes 3 unless the host passes `headroom`. `grade.inspect` accepts the same `headroom`, as [color and focus](grading.md) describes.
* **Headsets.** A stereo frame reaches the headset through an 8-bit copy, so it keeps the SDR transform on an HDR surface.
* **Film and offline frames** use the SDR transform. Beauty EXR stays scene-linear, as before.

## Report

`renderer.report().output` reports the live mode. The browser worker's `statistics` message carries the same object under `output`, and the desktop player's inspection under `metrics.graphics.output`.

| Field | Meaning |
| --- | --- |
| `requested`, `mode` | The setting and the mode it resolved to: `sdr` or `hdr` |
| `reason` | Why: `requested`, `the display reports a high dynamic range`, `the display reports a standard range`, `the display's range is unknown` or `the surface has no extended-range format` |
| `displayRange` | `high`, `standard` or `unknown` |
| `format`, `colorSpace` | The surface format, and `srgb` or `extended-srgb` |
| `headroom`, `targetHeadroom`, `headroomSource` | The value the transform uses now, the value it is easing toward, and `display`, `setting` or `assumed`. Both are 1 in SDR. |
| `surfaceBytes` | Bytes of one surface image. The platform keeps two or three. |
| `timing.presentMs` | GPU time of the present pass, from timestamp queries |

A desktop capture of an HDR frame clips at white in its PNG. The player writes `<name>.hdr.json` beside it with the frame's linear `peak`, the share of pixels above white, the share above 1.5, 2, 3, 4 and 8 times white, and the output report. In the browser, `Renderer.capturePresented()` and `presentedPixels()` read back an extended frame for tests.

## Profiles

All three profiles make the same choice and run the same transform. The cost is the surface: 8 bytes per pixel instead of 4. The renderer's `memoryEstimate` counts its own memory, not the platform's surface, so it is the same in both modes.

| | Standard | Compact | Mobile |
| --- | --- | --- | --- |
| Output setting | auto, sdr, hdr | auto, sdr, hdr | auto, sdr, hdr |
| Surface bytes per pixel, SDR / HDR | 4 / 8 | 4 / 8 | 4 / 8 |

## Measured behaviour

The [grading fixture](../tests/fixtures/grading.psy) has eight coloured panels and eight white panels whose emission doubles from one to the next. `tests/hdr-output.mjs` draws the same frames over three connections: no `output` option, `auto`, and `hdr` with a headroom of 4. It runs in headless Chromium 147 with WebGPU on an Apple M3 Max, at 960 × 540. Each grade set is the one `tests/grading.mjs` measures.

**SDR is unchanged.** Chromium reports a standard range here, so `auto` resolved to SDR. Its five frames matched the frames without an `output` option exactly: the largest code difference was 0. The existing grading tests (`grading.mjs`, `grading.py`, `grade-film.py`) passed unchanged with 0 code error.

**HDR against SDR** on the same frames:

| Grade | Largest midtone difference | Clipped SDR samples above white in HDR | Peak | Pixels above white |
| --- | ---: | ---: | ---: | ---: |
| Environment (neutral) | 0.46 codes | none clipped | 1.85 × white | 5.5% |
| Film | 0.47 codes | 1 of 1 | 1.79 × | 5.5% |
| Linear | 0.41 codes | 2 of 2 | 3.11 × | 5.5% |
| Neutral | 0.51 codes | none clipped | 2.06 × | 5.5% |
| Film, eye adaptation | 0.00 codes | 1 of 1 | 2.96 × | 34.9% |

A midtone is a sample below 0.6 in the SDR frame. No frame passed the headroom. Scene values before the display transform matched between modes. Eye adaptation changed its frame by up to 97 codes against the same frame at a fixed exposure, and by the same amount in both modes. `tests/hdr_output.py` predicts each presented HDR value with `grade.inspect` at headroom 4. Over 64 points, 8 of them above white, the largest error was 0.22 to 0.25 codes of SDR white.

**Interface.** The game's menu over the film frame changed 475,991 pixels. Over the 270,022 that lie on midtones, HDR and SDR differed by at most 1 code. No menu pixel was brighter than both SDR white and the scene beneath it. The brightest, 300 codes (1.18 × white encoded), is a highlight seen through a translucent panel.

**The shipped page.** Loaded with no stored choice, the exported page asked for `auto` and presented SDR, with the reason `the display reports a standard range`. With `hdr` stored it presented to an `Rgba16Float` canvas in extended sRGB, with the assumed headroom of 3.

**Cost.** The present pass took 2.10 ms (median of 288 frames) on the SDR canvas and 1.97 to 2.10 ms on the HDR canvas over runs. Chromium's timestamps step in 0.066 ms. The whole frame took 2.56 ms in both. One surface image is 2,073,600 bytes in SDR and 4,147,200 in HDR.

**Desktop player.** The grading build ran in a 960 × 540 window on the M3 Max's built-in Liquid Retina XDR display: Standard, 1690 × 950 internal pixels, a 1920 × 1080 surface.

| `--output` | Mode | Reason | Format | Headroom | Present pass |
| --- | --- | --- | --- | ---: | ---: |
| `hdr` | hdr | requested | Rgba16Float, extended sRGB | 10.74, from the display | 1.61 ms |
| `auto` | hdr | the display reports a high dynamic range | Rgba16Float, extended sRGB | 10.75, from the display | 1.60 ms |
| `sdr` | sdr | requested | Bgra8Unorm | 1 | 1.66 ms |
| none, `--script` | sdr | requested | Bgra8Unorm | 1 | 1.64 ms |

Present times are medians of three readings. One surface image is 16,588,800 bytes in HDR and 8,294,400 in SDR. The renderer's memory estimate was 181,440,720 bytes in every mode. In HDR the frame peaked at 4.05 times SDR white. 32.2% of its pixels were above white, 5.4% above twice white and 0.33% above four times white. The menu's pause button had the same codes in the SDR and HDR captures. The measurements are in [the browser summary](evidence/hdr-output/browser.json) and [the desktop runs](evidence/hdr-output/desktop.json).

## Limits

* A browser reports whether the display has a high range but not how much. The renderer assumes three times SDR white unless the host passes `headroom`. A display with less clips the brightest highlights, not the image.
* Chrome for Testing 147 on this Mac reports a standard range in both headless and windowed runs on the XDR display. So `auto` gave SDR in every browser run here, and the browser's HDR path was tested by requesting `hdr`. A browser that reports a high range was not tested.
* A translucent interface panel over a highlight blends in encoded values. The highlight shows through above white, scaled by the panel's transparency.
* No test changes the mode while a game runs. The tests choose it when the renderer connects: from a stored choice, from `--output` or from `Renderer.connect`. The `output` action, the worker's reconnect and the desktop's `set_output` are untested.
* The desktop player chooses its mode when it connects. A window moved from the XDR display to an SDR one keeps its extended surface. The headroom it reads should fall to 1, which runs the SDR transform. This was not tested.
* Headsets get the SDR picture.
* Film output and offline frames use the SDR transform.
* PNG captures clip at white. The `.hdr.json` sidecar describes what lies above it.
* Only Metal and Chromium's WebGPU were tested. Elsewhere `auto` and `hdr` fall back to SDR, with the reason `the surface has no extended-range format`, when the surface offers no extended sRGB format. Windows and Linux desktops were not tested.
* Phones were not measured. HDR doubles the surface's bytes and the bandwidth of writing it, which weighs more on a phone than on this Mac.

## Tests

```sh
cargo test --locked -p world grading
cargo test --locked -p player --lib output
node --test tests/support.test.mjs
python3 scripts/author.py tests/fixtures/grading.psy --out target/grade-study --browser
node tests/hdr-output.mjs target/grade-study
python3 tests/hdr_output.py target/grade-study
node tests/settings-output.mjs
```

The Rust tests cover the transform below and above each knee, gamma and contrast in HDR, the choice of mode, the display range, and decoding a read-back surface. The support test covers the stored choice and the display range a page sends. `tests/settings-output.mjs` checks the battle page's settings choice. `tests/hdr-output.mjs` writes `hdr/summary.json` and `hdr/display.json` to the fixture folder. `tests/hdr_output.py` reads `display.json` and writes `hdr/prediction.json`.
