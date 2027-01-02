# Color and focus

A project can assign a grade to `environment.grade`. A `Camera` component, a scripted camera or a film shot can supply its own `grade`. An override replaces the whole grade, with omitted fields taking the engine defaults. A film track changes one property over time. The controls affect the image after lighting and before portable UI. Changing a render query cannot change the simulation.

## Inspect before editing

```sh
pe --session "$SID" grade.inspect --fov 38 --height 1080 \
  --grade '{"curve":"neutral","stops":0.35,"whiteBalance":[1.03,1,0.95],
            "saturation":0.92,"contrast":1.04,"bloom":0.08,"vignette":0.65}' \
  --optics '{"focusMeters":4,"aperture":2.8,"sensorHeightMm":24}' \
  --samples '[{"rgb":[0.18,0.18,0.18],"depthMeters":4},
              {"rgb":[2.1,1.8,0.5],"uv":[0.1,0.9],"depthMeters":1.2}]'
```

The input is scene-linear sRGB with D65 white. One scene unit is one metre. `uv` ranges from the upper left `[0,0]` to the lower right `[1,1]`. Depth is positive along the optical axis. Supply a camera ID to inherit its settings. Use `level` to select another scene. Supply `exposure` when comparing a time-varying environment. Omitting samples returns a four-point gray ramp.

Read `rgb8` for expected sRGB code values and `linearDisplay` to inspect highlights before final clamping. Pass `headroom`, from 1 to 64, to predict an [HDR display](hdr-output.md) that reaches that multiple of SDR white. Each row then adds `encoded`, the extended sRGB values the surface receives with SDR white at 1, and `atPeak`, which channels reach the headroom. The default, 1, is the SDR picture. The API predicts a single sample after spatial filters. Bloom, sharpening, depth gathering, noise and UI need more information than one pixel contains. For a strict comparison set `bloom`, `sharpen` and `grain` to zero, omit lens blur and use a post-reconstruction HDR sample from the same frame. The measurement test uses `resolvedPixels` to read that history.

## Controls

| Field | Default | Range and effect |
|---|---:|---|
| `curve` | `film` | `film` retains the engine’s original toe, shoulder and split tone. A color beyond its limit passes its light on to the others, so a bright pure red reaches white too. `neutral` keeps midtones linear and rolls the brightest channel above 0.72 smoothly toward white. `linear` leaves values uncompressed for calibration. `aces2` keeps a color’s hue while the display can show it; a brighter one turns to white past its neighbor, fire past orange and yellow. `agx` fades every color early and softly, and `agxPunchy` is the same with more contrast and color. |
| `stops` | 0 | −10 to +10 EV. Each stop doubles the scene exposure multiplier. |
| `whiteBalance` | [1,1,1] | 0.05–8 per channel before the curve. |
| `contrast`, `saturation` | 1 | 0–3. Contrast pivots around 18% gray. Shadows get darker and highlights brighter, and neither end is cut off. See [contrast of an older project](#contrast-of-an-older-project). Saturation blends from luminance toward the mapped color. |
| `gain`, `lift` | [1,1,1], [0,0,0] | Per-channel multipliers 0–8 and offsets −1 to 1 in display-linear space. |
| `gamma` | 1 | 0.2–5. A value above 1 lightens intermediate values. |
| `vignette` | 1 | 0–4. Zero disables edge falloff. |
| `bloom`, `bloomThreshold` | 0.129, 0.884 | Amount 0–4 and scene-linear brightness threshold 0–256. |
| `sharpen` | 0.234 | 0–1. Limits the local contrast enhancement per channel. |
| `grain` | 1 | 0–16 code values, peak to peak. Zero disables the dither. |

### Contrast of an older project

Contrast used to take the same amount of light away from every shadow. A value of 1.06 already turned all that was darker than 26 of 255 into black, and 1.137 all below 40. Now the same number does less in the shadows. There are two ways to adjust a grade with a contrast of `k`:

- **The same picture as before, exactly.** Set `contrast` to 1, multiply each `gain` by `k`, and take `0.18 * (k - 1)` times the old `gain` away from each `lift`. This is the right way for a grade that lifts its blacks again, because the old contrast and the lift cancelled each other out.
- **The new contrast at the same strength.** Take 1.4 times the distance from 1. Shadows then keep their detail, and below 80 of 255 the picture is brighter than before.

| Before | Now | Largest difference between 80 and 220 of 255 |
|---:|---:|---:|
| 1.02 | 1.03 | 1 |
| 1.05 | 1.07 | 1 |
| 1.1 | 1.14 | 2 |
| 1.137 | 1.19 | 3 |
| 1.15 | 1.21 | 4 |
| 1.2 | 1.28 | 5 |

The numbers are for the grade of a scene, a camera or a shot.

For calibration use `curve:"linear", bloom:0, sharpen:0, vignette:0, grain:0` with an exposure of 1. The `film` curve retains its own slight color adjustment at the default values. Use `neutral` or `linear` for an achromatic ramp.

## Real-time optics

A script can set a camera with its own grade and focus settings.

```venom
@derive(std.Json)
struct Lens { eye: [f32; 3], target: [f32; 3], fov: f32, grade: Grade, optics: Optics }
@derive(std.Json)
struct Grade { curve: str, bloom: f32 }
@derive(std.Json)
struct Optics { focusMeters: f32, aperture: f32, sensorHeightMm: f32, maxRadiusPx: f32 }

pub fn step(mut _s: State, mut f: pe.Frame) {
    f.camera(Lens {
        eye: [0.0f32, 1.4f32, 4.0f32], target: [0.0f32, 1.4f32, 0.0f32], fov: 38.0f32
        grade: Grade { curve: "neutral", bloom: 0.09f32 }
        optics: Optics { focusMeters: 4.0f32, aperture: 2.8f32, sensorHeightMm: 24.0f32, maxRadiusPx: 10.0f32 }
    })
}
```

The circle of confusion uses vertical field of view, output resolution, sensor height, aperture and depth. `focusMeters` ranges from 0.05 to 10,000 and must exceed the focal length. `aperture` ranges from f/0.5 to f/128. Sensor height accepts 1–100 mm and defaults to 24. The gather radius is capped at `maxRadiusPx`, 0–24 output pixels, with a default of 10. Real-time defocus samples nearby pixels and can show holes or halos at silhouettes. It cannot see hidden detail. Without `optics` the existing `focus` effect remains available.

## Film

Use `grade` on the shot or author tracks like `"grade.stops":{keys:[{frame:0,value:-0.25},{frame:48,value:0.5}]}`. Each numeric control can be keyed. Use a three-component track for `gain`, `lift` or `whiteBalance`. Curve changes use separate shots. Exposure stays independent of the grade. Offline motion and depth of field use shutter and pupil samples. Lens blur from the player is disabled. A dissolve integrates scene lighting first, then blends the two display transforms in linear space. The view receipt retains both settings.

Beauty EXR is scene-linear before display processing. PNG and the viewing copies use the display transform. Film and play share grade arithmetic. Bloom filtering, aperture sampling, dither and reconstruction can differ. Read [film delivery and recovery](cinema.md) before resuming an older version.

## HDR displays

On a display with headroom above SDR white, the player can present highlights brighter than white. The grade keeps its meaning: midtones, exposure and eye adaptation are unchanged, and only the highlights above each curve's knee rise. Read [HDR output](hdr-output.md) for the setting, the report and measurements.

## Reproduce

```sh
python3 scripts/author.py tests/fixtures/grading.venom --out target/grade-study --browser
node tests/e2e/grading.mjs target/grade-study
python3 tests/e2e/grading.py target/grade-study
python3 tests/e2e/grade-film.py target/grade-study
```

The fixture checks a bracketed gray ramp and colored panels. It measures the change in edge energy when shifting focus, exercises interpolated camera controls and compares two three-frame film plans against the same replay.
