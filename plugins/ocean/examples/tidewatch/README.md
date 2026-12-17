# Tidewatch water comparison

Use the public OuterEngine SDK and a locally built copy of Ocean. Set `ENGINE_HOME` to the SDK and `ENGINE` to its launcher. The browser checks need Node, Playwright and WebGPU. Point `NODE_LIB` and `CHROMIUM` at local installations if necessary. Each invocation creates fresh service state inside a new output folder. Run from the Ocean directory.

```sh
# Pristine, zero-plugin reference
python3 -B tests/tidewatch.py /tmp/tidewatch-reference --control-only --browser

# Short visual check with sparse screenshots, full simulation and GPU history
python3 -B tests/tidewatch.py /tmp/tidewatch-check --browser --stride 16

# Both players, both graphics profiles, every frame
python3 -B tests/tidewatch.py /tmp/tidewatch-pair --browser
```

Omit `--browser` for CLI, portable replay and verified exports alone. Select `--profile standard` or `--profile compact` for one capture profile. No packages or assets are fetched online. The paired run registers only this local package, checks permissions, pins its archive digest and installs it with Psychoscript. Tests use the engine SDK as supplied.

The two `tidewatch*.psy` files are byte-for-byte copies of the original four-wave control. The generator checks both hashes. It reuses the original packet geometry, lights, terrain bed, environmental settings, route and shot anchors. The generated game source, release pin and assembled author are kept in the new `ocean/` output folder. Ocean replaces the control water, wake boxes and particle emitters. A kinematic hull supplies the real position and orientation to the plugin. Its scripted path follows the original four-wave motion with the same two-tick sample age. A separate dynamic test is required to assess flotation.

Start the sealed browser games from `control/tidewatch/dist/web` and `ocean/tidewatch/dist/web` using `engine serve` on either folder. Enter starts the game and Space cycles cameras. F switches spray height in the control. In Ocean, F switches bow and stern emission off and on. Existing spray continues its flight. The comparison route leaves spray on throughout.

## What to inspect

Open the paired run's `review-standard.html` or `review-compact.html` directly from disk. Keep its two sibling capture folders together. The viewer reads the unmodified JPEG pairs, can step individual captured frames, and provides shot jumps. All views use a 60 Hz simulation, 20 Hz rendering, full internal scale, and the same smooth moving path around the original camera anchors. The nine-second clip cuts at input ticks 181 and 391. The first rendered ticks of the shots are 3, 183 and 393. Standard captures 1152 × 648 and Compact 768 × 432. These are comparison resolutions, with no claim about full-screen performance.

- `trial.json` identifies the runtime, package, release, matching geometry, lamps, lighting and controls. The native crossing tests the F key separately from the comparison replay.
- `route.json` compares the hull at all 540 committed ticks, with a 10 micrometre translation limit. It checks the portable player against native digests at ticks 180, 390 and 540, including seek, restore and continuation.
- `capture-both.json` contains the trajectory and per-profile comparison checks. Each `capture.json` includes per-frame camera, state, image digest, timing and memory data. GPU timestamps are joined by submitted frame number. Pass timers are delayed, can overlap and may be unavailable. Counts distinguish partial coverage. GPU timings omit screenshot and file I/O.
- `play/` inside each variant contains real keyboard and standalone menu checks. Their ticks follow browser scheduling and are separate from the fixed-rate comparison.

## Why Ocean uses seed 255

This is a fitted visual comparison. With the packet locked to the original trajectory, an arbitrary phase can leave the stern above the moving water. To reduce this mismatch, we screened 2,048 Ocean seeds from 0 through 2047 without changing wind, fetch, current, swell directions, amplitudes, wavelengths or wave physics. For the 180 rendered ticks we compared the bow and aft heights at X = 7.5 m and −7 m, Z = 0. We minimized root-mean-square difference plus one quarter of the largest absolute difference.

| Phase screen | RMS difference | Peak difference |
| --- | ---: | ---: |
| Original seed 11 | 1.813 m | 4.104 m |
| Median across the 2,048 candidates | 1.508 m | 3.391 m |
| Selected seed 255 | 0.641 m | 1.429 m |

The screen compared Ocean's low-frequency sampler at the capture time with the control ledger's previous-tick hits. The initial matched-time seed 11 browser run measured 1.806 m RMS and 4.085 m peak. See [phase.json](phase.json) for the screening record. The paired report recomputes differences from both games at the same committed sample times. Wind-driven short waves and local interaction textures contribute additional visible displacement. These fitted images cannot establish unbiased accuracy, dynamic flotation or shoreline behavior.

## Contact measurements

The control uses eight bow emitters 8.5 cm above the last delivered water query. Its report separates the intended offset from the additional lag. Ocean records GPU particle births at the initial frame and every tenth rendered frame. At each sampled bow or stern release, the harness independently reconstructs the waterline from three half-float FFT textures, the coastal correction and mean level. It measures foam and propwash in nine sections up to 32 m astern. Inspect spray attachment and wake continuity in motion and record human review separately.
