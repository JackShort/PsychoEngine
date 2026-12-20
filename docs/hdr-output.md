# HDR output

On a display that can show light brighter than SDR white, the player can present to an extended-range surface. Highlights that an SDR image clips at white then reach the display's headroom. Midtones, exposure, eye adaptation and the interface stay as they are in SDR. Where the display or platform has no extended range, the player presents SDR, and the image is the same as before this feature, pixel for pixel.

The desktop player uses Metal's extended dynamic range, and the browser uses a canvas with `toneMapping: {mode: "extended"}`. Both take an `Rgba16Float` surface in extended sRGB. SDR white is 1.0 on both surfaces, and values above 1 are brighter than white.

Direct3D 12 and most Vulkan drivers on Windows and Linux offer `Rgba16Float` only in linear extended sRGB (scRGB). Where that is all the surface offers, the player writes linear values to it. On Windows, where scRGB 1.0 is 80 nits, it scales them so that SDR white lands at the desktop's SDR white level. That path has run only on this Mac, where `PSYCHOENGINE_HDR_ENCODING=linear` selects it. [Windows and Linux checks](platform-checks.md) lists what to check on those platforms.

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
* **Interface, captions and debug drawing** show at SDR white in both modes. They write encoded values from 0 to 1, or on an scRGB surface the same colours in linear light times SDR white.
* **Film grain** is a share of one encoded step. On an scRGB surface it goes through the encoding and back, so it is as fine in the shadows as on any other surface.
* **Headroom.** The desktop player reads the display's headroom, re-reads it every 30 frames and eases toward the new value over about half a second. The headroom follows the brightness setting, ambient light and the display holding the window. On Windows the same reading refreshes the SDR white level of an scRGB surface. A browser reports no headroom, so the renderer assumes 3 unless the host passes `headroom`. `grade.inspect` accepts the same `headroom`, as [color and focus](grading.md) describes.
* **Headsets.** A stereo frame reaches the headset through an 8-bit copy, so it keeps the SDR transform on an HDR surface.
* **Film and offline frames** use the SDR transform. Beauty EXR stays scene-linear, as before.

## Report

`renderer.report().output` reports the live mode. The browser worker's `statistics` message carries the same object under `output`, and the desktop player's inspection under `metrics.graphics.output`.

| Field | Meaning |
| --- | --- |
| `requested`, `mode` | The setting and the mode it resolved to: `sdr` or `hdr` |
| `reason` | Why: `requested`, `the display reports a high dynamic range`, `the display reports a standard range`, `the display's range is unknown` or `the surface has no extended-range format` |
| `displayRange` | `high`, `standard` or `unknown` |
| `format`, `colorSpace` | The surface format, and `srgb`, `extended-srgb` or `extended-srgb-linear` (scRGB) |
| `surfaceWhite` | SDR white on an scRGB surface: the desktop's SDR white level over 80 nits on Windows, otherwise 1 |
| `headroom`, `targetHeadroom`, `headroomSource` | The value the transform uses now, the value it is easing toward, and `display`, `setting` or `assumed`. Both are 1 in SDR. |
| `surfaceBytes` | Bytes of one surface image. The platform keeps two or three. |
| `timing.presentMs` | GPU time of the present pass, from timestamp queries |

A desktop capture of an HDR frame clips at white in its PNG. A capture from an scRGB surface is encoded first, so its PNG and sidecar read as they would from the encoded surface. The player writes `<name>.hdr.json` beside it with the frame's linear `peak`, the share of pixels above white, the share above 1.5, 2, 3, 4 and 8 times white, and the output report. In the browser, `Renderer.capturePresented()` and `presentedPixels()` read back an extended frame for tests.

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

**Switching while a game runs.** [The output-switch fixture](../tests/fixtures/output-switch.psy) has eight coloured boxes and eight white boxes whose emission triples from one to the next. Its game screen has three buttons that send `command("output", …)`. `tests/output-switch.mjs` plays the exported page in headless Chromium 147. It presses HDR, SDR and Auto, then changes the page's `(dynamic-range: high)` answer with Auto chosen, then presses SDR and HDR again.

* Every change reconnected the renderer and kept the game running. The tick went on, nothing recovered, and the game's `requested → mode` line matched the report.
* From the press to the first frame in the new mode took 0.11 to 1.23 s over four runs, measured in steps of the page's statistics messages. The worker's frame counter starts again at each reconnect.
* After HDR and back to SDR, the 16 boxes matched the frames before the switch. The largest box difference was 1.26 to 2.46 codes over runs, with a mean between −0.23 and −0.08. Four-frame means of the lit boxes wander by about that much without a switch.
* In HDR, the white boxes on the SDR shoulder rose by up to 10 codes in the capture, which clips at white. No box fell by more than 2.3 codes.
* The stored choice opened the reloaded page in HDR.
* Started with `--force-color-profile=hdr10`, Chromium reports a high range. There `auto` gave HDR, with the assumed headroom of 3.

`tests/output_switch.py --desktop` presses the same buttons through `--script` in the exported desktop player on the XDR display:

| Step | Mode | Format | Headroom 45 frames later | Surface image |
| --- | --- | --- | --- | ---: |
| Start (scripted runs start in SDR) | sdr | Bgra8Unorm | 1 | 8,294,400 bytes |
| HDR | hdr | Rgba16Float, extended sRGB | 1.86 to 2.08, easing toward 2.17 to 2.48 | 16,588,800 bytes |
| SDR | sdr | Bgra8Unorm | 1, a report identical to the start | 8,294,400 bytes |
| Auto | hdr, from the display's high range | Rgba16Float, extended sRGB | 10.75 | 16,588,800 bytes |

macOS reports the headroom the display has now, and it climbs once a window presents extended values. 150 frames after the HDR press the player read 10.74, easing toward 10.75. The last choice, `auto`, was stored for the next start.

**A window moving between displays.** This Mac has one display, so no window was moved between an HDR and an SDR display. A unit test feeds the desktop player's headroom tracking the reports such a move gives. Going from 10.75 to 1, the transform eases to the SDR picture in 60 to 100 frames and ends on the SDR parameters exactly. It never brightens on the way, and it returns to 10.75 when that is reported again. A report of NaN keeps the last figure. In the browser, an `auto` choice follows the media query's change, as above.

**scRGB.** `tests/output_switch.py --desktop` also captures the HDR frame twice: once through Metal's encoded extended sRGB and once through linear scRGB, with `PSYCHOENGINE_HDR_ENCODING=linear`. The report gave `extended-srgb-linear` and a `surfaceWhite` of 1, since macOS scRGB is relative. Over an 8 × 10 grid of cells, the two frames differed by at most 1.99 codes. That was in the row of interface text, whose antialiased edges blend in linear light on scRGB. Two runs of the encoded surface differ by up to 1 code in the lit cells. The peaks were 8.59 and 8.59 times SDR white, and the shares above white 11.89% and 11.88%. With grain at 16 in a variant of the fixture, a dark background had the same mean, 25.42 codes, and spread, 4.64, in both.

## Limits

* A browser reports whether the display has a high range but not how much. The renderer assumes three times SDR white unless the host passes `headroom`. A display with less clips the brightest highlights, not the image.
* Chrome for Testing 147 on this Mac reports a standard range in both headless and windowed runs on the XDR display. So `auto` gave SDR in every browser run here, and the browser's HDR path was tested by requesting `hdr`. A browser that reports a high range was not tested.
* A translucent interface panel over a highlight blends in encoded values. The highlight shows through above white, scaled by the panel's transparency. On an scRGB surface the interface blends in linear light, as it does on an `*Srgb` SDR surface. Antialiased text edges then differ from the encoded surface by up to 56 codes, while flat areas match.
* A change of mode reconnects the renderer, which took up to 1.2 s in Chromium.
* No window was moved between displays, because this Mac has one. The unit test above covers the desktop player's response, and a scripted media query covers the browser's.
* The desktop player chooses its mode and colour space when it connects. A window that starts in HDR keeps its extended surface on an SDR display and runs the SDR transform there. An `auto` window that starts in SDR re-reads nothing, so it stays SDR on an HDR display until the choice changes or the player restarts.
* Headsets get the SDR picture.
* Film output and offline frames use the SDR transform.
* PNG captures clip at white. The `.hdr.json` sidecar describes what lies above it.
* Only Metal and Chromium's WebGPU ran. The Windows desktop player is built and linked from this Mac and the Linux one type-checks. Neither has run, so HDR on Direct3D 12 and Vulkan is untested. On Linux, wgpu reports no display range or headroom, so `auto` gives SDR and `hdr` assumes a headroom of 3. On Windows, nobody has seen whether the scRGB white matches SDR windows beside the game. A surface with neither extended color space falls back to SDR, with the reason `the surface has no extended-range format`. [Windows and Linux checks](platform-checks.md) lists what to check.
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
python3 tests/output_switch.py --desktop
```

The Rust tests cover the transform below and above each knee, gamma and contrast in HDR, the choice of mode, the display range, and decoding a read-back surface. The support test covers the stored choice and the display range a page sends. `tests/settings-output.mjs` checks the battle page's settings choice. `tests/hdr-output.mjs` writes `hdr/summary.json` and `hdr/display.json` to the fixture folder. `tests/hdr_output.py` reads `display.json` and writes `hdr/prediction.json`. `tests/output_switch.py` authors the output-switch fixture into `target/output-switch` and runs `tests/output-switch.mjs`. With `--desktop` it also runs the desktop player's switches and the scRGB comparison, and writes `switch.json` and `desktop.json`. The Rust tests also cover a window's move to an SDR display and back, and the scRGB white and capture encoding.
