# Audio verification

## Core 213 playback and editing

The [six-stage result](../../docs/evidence/sdk213/g18.json) uses Audio 0.3.0 with a sealed macOS arm64 host and a WebGPU player. The recording came from an original instrument in a running, muted browser game. The edit produced a 48,000-frame loop from 60,000 frames at 48 kHz. Each live comparison recorded 128,160 frames. The edited capture changed, and restoring the source reproduced the first WAV byte for byte. Read-only and bad-checksum writes were denied. The sustained graph received two edits, with one start, one stop and no dropped events. The film and block comparisons measured zero sample error. These checks do not measure the output device.

## Click repair in Audio 0.3.0

The [click test](tests/clicks.py) installs Audio on a sealed SDK in a blank project and imports a synthetic stereo phrase with two known faults. Use a fresh path for the first command. The second reopens the prepared game on the same SDK and needs Chromium, WebGPU, Web Audio and Playwright. Both commands use the installed [Psychoscript program](examples/clicks.psy).

```sh
python3 -B plugins/audio/tests/clicks.py --sdk "$ENGINE_SDK" \
  --package "$AUDIO_PACKAGE" --out target/audio-clicks
python3 -B plugins/audio/tests/clicks.py --sdk "$ENGINE_SDK" \
  --package "$AUDIO_PACKAGE" --out target/audio-clicks --browser
```

Start with `source.wav`, `repaired.wav` and `reference.wav`. The source contains one damaged sample on the left and four on the right. Only the damaged source enters the repair. The independent clean reference scores the result. `prepared.json` records each repaired sample's absolute error in PCM16 codes. `matrix/matrix.json` covers 64 separate regions of one to eight frames on swept tones. A separate check rejects overlapping selections and stale source, recipe and output hashes before saving.

Listen to `before.wav`, `after.wav` and `restored.wav` at the same volume. Each is a 52,800-frame effects-bus recording of two scheduled plays with 50 ms guards. The fixture locates the defects in both repeats, saves the approved document and baked candidate during play, tests read-only control denial, switches one cue and restores it. `compare.json` contains the camera, sample interval, bounding frame stamps, scheduled events and live levels for each recording. The test compares both PCM16 and float audio on restoration and checks that the ambient voice continues through the audition.

Finally, a gameplay key starts a recurring sound. `listen.json` and `gameplay.wav` cover a separate 1.8-second tap without scheduled playback events. This test checks the spacing and channels of the two impulses through the actual game route. `report.json` records the instance ID, the build and revision pins, the continuing voice and the number of incomplete attempts. When present, `interrupted.json` retains those incomplete intervals. The fixture measures the running mixer in a muted browser. It makes no claim about speaker output or sound-device health.

On SDK 213 the scheduled pair contained four detected impulses before repair and zero during preview. Ten channel samples changed across the two repeats. The original and restored waveforms matched byte for byte. The peak moved from −4.38 to −13.27 dBFS while full-window ungated loudness moved from −20.02 to −20.09 LKFS. The waveform image uses gated integrated loudness, which can differ from those live meter values. A separate gameplay capture contained four pairs of impulses at the expected 9,120-frame separation. The sweep test recovered all 288 damaged samples to within one PCM16 code and left 47,712 samples unchanged. These figures apply to the synthetic inputs in this test.

## Moving sources in Audio 0.2.0

The [Doppler test](tests/doppler.py) installs the local release on a matching sealed SDK. Use fresh output for the first command. The second command reopens that exact exported project, mixes the same events through the player and film mixer, then uses a muted browser on loopback. It needs Chromium, WebGPU, Web Audio and Playwright. The browser fixture taps only the running game's effects bus.

```sh
python3 -B plugins/audio/tests/doppler.py --sdk "$ENGINE_SDK" \
  --package "$AUDIO_PACKAGE" --out target/audio-motion
python3 -B plugins/audio/tests/doppler.py --sdk "$ENGINE_SDK" \
  --package "$AUDIO_PACKAGE" --out target/audio-motion --browser
```

Listen to `control/control.wav` and `flyby/flyby.wav` on the same volume setting. The second pass drops in pitch as it crosses the listener. The stereo trajectory, room sends, instruments and gain definitions are identical. Compare `waveform.png` and `spectrogram.png` on shared axes. The peak, clipping and loudness measurements in `comparison.json` come from those two offline files.

The calibrated reader uses a 44.1 kHz loop at 440 Hz. On SDK 212 its 48 kHz mix measured 533.286 and 374.491 Hz with a source approaching and receding at 60 m/s, 478.484 and 401.516 Hz with the listener moving at 30 m/s, and 440.000 Hz when they moved together. The absolute schedule, restored state and cropped suffix matched the game PCM. The exported player matched all 16 native checkpoints. A separate two-door fixture checks the first and last leg of the path, switching between open and closed routes without inducing pitch changes when both endpoints are still.

The nine-voice case exercises six score starts, a section change and three moving emitters together. It expects 32 commands, one deferred pitch target and its recovery on the next tick. The regular flyby uses two voices. The `report.json` file identifies the guest release, player, build and schedule results. The optional browser run writes `film.json` and `live.json`. Its three measured intervals follow one held reader at rest, moving away and moving together. Inspect `interrupted`, sample ranges, source wraps and the unchanged voice start. A recorded game bus cannot establish physical speaker quality or device latency.

## Sealed SDK 197

**All six G18 phases passed on the same public SDK and Audio 0.1.0 package.** The [receipt](tests/review/core197/report.json) and [phase records](tests/review/core197/progress.json) pin the host, player, module, scripts and captured data. The test used a muted browser on the local Mac. It measured the in-game sample stream. Physical speaker output and other devices remain unmeasured.

[Original live capture](tests/review/core197/before.wav) · [Edited loop](tests/review/core197/after.wav) · [Restored source](tests/review/core197/restored.wav) · [Waveforms](tests/review/core197/pair-waveform.png) · [Spectra](tests/review/core197/pair-spectrogram.png)

The agent recorded a sound from the running game, applied a non-destructive recipe, auditioned the result and restored the original. The before and restored WAV files have identical SHA-256 hashes. The [held note](tests/review/core197/sustain.wav) moved from 221.75 to 449.25 Hz with one voice start and one stop. The tests also checked 21 editing operators, core sound events without plugins, propagation timing, room transitions, score automation, removal and replay. Rendered film PCM and the fixed-block reference matched exactly.

## Qualified development pair

**Passed on December 17, 2026 UTC.** The [G18 report](tests/review/host188/report.json) covers six phases of one uninterrupted run. The [fixture manifest](tests/review/host188/progress.json) records Audio 0.1.0 package SHA-256 `f85b284925e62c04fa6bbe86a5192dab7881453aef56468410b813a82a9a8a06`, host 188, player 188 and a private snapshot of the updated web runtime including the source-rate decoder and worklet clock correction. This qualifies the identified combination. Host 188 predates the source-rate correction in CLI decode-memory estimates. A new sealed SDK needs its own run.

All ten requested game captures completed in full on their first attempts in this run. Earlier development attempts encountered interrupted browser quanta. The runner rejected those intervals and retained separate receipts. A physical audio device was outside the test.

The adaptive game held three voices. The one-second repaired loop repeated with zero measured difference across the 103,200-frame music tap. The requested and observed onset separation both measured 723 samples. The section change landed on its requested beat. The worklet reported zero late listener and transport commands over this game. The separate 72,800-frame adaptive score matched its film timing with 17 edits. The 44.1 kHz worklet completed all three voices. The zero-plugin scene promoted a virtual voice at source frame 3,200, then a separate one-slot test reproduced two drops and one steal. Source edits, invalid input rejection, five independent pitch or duration probes and all 21 operators passed.

### Listening review on host 188

This run used the [recording](tests/review/host188/source.wav) of a generated instrument from a running game. The clip contains 60,000 stereo frames at 48 kHz. I removed a normalization step after it raised the preview by about 10 dB. Matching both takes at −22.42 dBFS peak isolates the effect of the repair. The [saved recipe](tests/review/host188/edit-source.json) retains frames 4,800 through 56,639 and applies an 80 ms crossfade to produce a [one-second bake](tests/review/host188/edit-result.wav).

| Live capture | Interval | What to listen for |
| --- | --- | --- |
| [Original](tests/review/host188/before.wav) · [plot](tests/review/host188/before.png) | 2.67 s | The held tone falls silent briefly between the two starts. |
| [Repaired](tests/review/host188/after.wav) · [plot](tests/review/host188/after.png) | 2.67 s | The tone continues through the join at 1.04 s. A shallow dip in the crossfade is visible in the paired waveform. The two shorter repeats finish earlier. |
| [Restored](tests/review/host188/restored.wav) | 2.67 s | The original gap returns. The WAV matches the first capture byte for byte. |

[Compare waveforms](tests/review/host188/pair-waveform.png) or [compare spectra](tests/review/host188/pair-spectrogram.png). All three takes used the same game instance, camera listener and dialogue bus. The change from one sample to the next at the repair seam was 0.001495 of full scale. Its difference from the mean adjacent slope was 0.0000153. The source hash stayed intact. Removing the plugin preserved all 100,800 frames of a separate replay of the baked loop.

The [held note](tests/review/host188/sustain.wav) changes from 221.75 Hz to 449.25 Hz. Compare the [reference](tests/review/host188/sustain-reference.wav) and [simultaneous recorded voice](tests/review/host188/simultaneous.wav). The control starts at sample 14,641. The measured shift was zero frames and the relative RMS difference after fitting gain was 0.0155%. The film mix and 137-frame stream matched the player reference exactly over 35,040 frames. A prior missed and repeated 128-frame quantum occurred outside the selected note interval. Both were visible in the worklet counters.

## G18 with an installed package

The [G18 runner](tests/g18.py) uses fresh blank projects, a packaged Audio release and one matching public CLI and web player. It opens muted Chromium on loopback, captures only the running game's own stereo mix and never opens a microphone. Use Python 3.9 or newer with assertions enabled, Node, Playwright Chromium with WebGPU and Web Audio, and a host that allows local browser automation. Run from the engine root. No compilation or download is required.

```sh
python3 -B plugins/audio/tests/g18.py \
  --engine target/host188/engine --client target/host188/client \
  --package target/audio-package-09 --out target/audio-cook/g18-run
```

A sealed SDK supplies its launcher, native binary, player, live tools and film mixer together. The runner checks hashes of the selected runtime files against `sdk.json`. The package and output paths stay outside that read-only directory.

```sh
export ENGINE_SDK=/path/to/PsychoEngineSDK/core-N
export AUDIO_PACKAGE="$PWD/target/audio-package-09"
"$ENGINE_SDK/scripts/with-env" python3 -B plugins/audio/tests/g18.py \
  --out "$PWD/target/audio-cook/g18-N"
```

`--sdk` also selects a seal. For development runs, `HOST` and `CLIENT` supply the binary and player when command-line paths are omitted. Loose builds use this checkout's `web` and `tools/live` directories. Set `AUDIO_TEST_HOME` to a private snapshot containing `web`, `tools`, `scripts` and `tests` to hold those resources steady while developing other features. The runner fingerprints the selected files. `progress.json` records package, player, CLI, test harness, runtime and evidence digests. Each phase uses its own temporary project and state directory. A phase publishes receipts and media to a subdirectory, then removes its temporary game. Interrupted takes retain separate receipts. No missing audio is filled in. The two allowed comparison retries add 37 and 74 frames of pre-roll to move the start off a repeated device quantum. Neither the measured duration nor any requested event offset changes. Use `--resume` with the same paths after a transient failure. Fingerprint changes require fresh output. `--stage NAME` runs a single diagnostic. Only the complete run issues `report.json` at the root.

| Phase | What must pass |
| --- | --- |
| `edit` | Inspect and install the package with the sole `audio.dsp` grant. Test the packaged examples, all 21 operators, invalid inputs, exact undo and redo, source integrity, markers, independent pitch and duration, DSP on arbitrary block boundaries and a native seek. |
| `pulse` | Confirm two 44.1 kHz one-shot launches 799 frames into their ticks. Check propagation after 2 m, both arrival samples, audible room returns and natural releases. |
| `events` | Use zero plugins. Replay a weighted, conditional, nonrepeating sequence through restore and a second seed. Check offsets and duplicates. In Chromium verify that the virtualized voice resumes at its elapsed source position. Overload one graph slot and reproduce the same two drops and priority steal. |
| `audition` | Make a fresh live recording of the plugin instrument. Hash and import that WAV unchanged. Construct a second scene with this recording, trim it, crossfade its loop, bake a new asset, replay the recipe and verify a denied preview. Capture the original, authorized preview and restoration on the same playing instance. Sweep one sustained note, play a recording with it and render the same note automation with the film mixer. Remove Audio and play the unchanged bake through core. |
| `score` | Verify the music change and acoustic transition against a manual sample schedule, two sample rates, obstruction, portal routing, four saved states, exported Wasm and exact movie timing. Run the 44.1 kHz worklet and a catch-up timing probe. |
| `game` | Start a game through keyboard input and move between two rooms. Verify four live bus captures with no injected events, the repaired loop period, sample-reader cursors, shared stem starts and score changes. |

### Listening and interpretation

Play `audition/source.wav` for the recording, `audition/edit-result.wav` for the baked asset and `audition/before.wav`, `after.wav` and `restored.wav` for the in-game comparison. The matching PNGs use common time, frequency and level axes. `audition/pair-waveform.png` and `pair-spectrogram.png` show the Audio plugin's independent analysis. `sustain.wav` and `sustain-reference.wav` contain the live and reference note. `score/mix.wav`, `score/score.wav` and `score/effects.wav` separate the programmed performance and stems. The `game` directory contains the unobstructed and blocked captures.

A comparison capture requests the same listener, bus, offsets and repetitions on every take. The second start follows each file's own length. Loudness in the live receipts uses a K-weighted, ungated stereo sum in LKFS over the complete interval. The plugin analyzer separately reports integrated LUFS and the gate parameters. Browser main-thread block measurements use `performance.now()` around the Wasm `SoundBank.stream` call. Worklet command lateness, missing stream quanta, capture gaps, CPU processing time and physical speaker latency are different quantities. Device underruns and physical latency remain unmeasured. A null timing field means that clock was unavailable.

### What the live checks caught

An early development run exposed a loop error. The preview passed a 48,000-frame WAV through a 44.1 kHz decoder which returned 44,099 frames. The next trigger arrived after 47,999 device frames. The subsequent source-rate decoder keeps each WAV's declared rate and frame count. G18 now checks both the original period and the 48,000-frame loop, compares levels within 0.05 dB, and measures the wrap in recorded samples, including each adjacent slope.

A separate run exposed a clock slip. The tap reported correct command positions, but the actual held note arrived 128 samples late after an earlier missing render quantum. The worklet now advances bounded gaps in the stream and records clock re-anchoring. The [diagnostic comparisons](tests/timing-regressions.json) preserve these observations. The runner measures the audible waveform against the reference, fitting a single positive gain and a single signed frame offset. The offset must stay within one device frame, and the relative RMS error must stay below 2.5%. Repeated, stalled or interrupted takes remain visible in the receipts. A changed runtime during a run disqualifies that run even when its waveform passes.

## Optional development checks

These tests use deterministic synthetic signals and fresh blank projects. They do not require an asset pack, network access or microphone. Run from the engine root after building a matching public host and web client. Set `HOST` and `CLIENT` to test a sealed pair. The example keeps its guest Cargo products separate from the engine.

```sh
export CARGO_TARGET_DIR="$PWD/target/audio-cook"
HOST="${HOST:-$PWD/target/release/engine}"
CLIENT="${CLIENT:-$PWD/target/client}"
cd plugins/audio
python3 -B build.py
cargo test --locked --offline --lib --manifest-path cook/Cargo.toml
cargo build --locked --offline --release --example cook --manifest-path cook/Cargo.toml
python3 -B tests/parity.py
run=$(mktemp -d "$CARGO_TARGET_DIR/check-XXXXXXXX")
python3 -B tests/project.py --engine "$HOST" --client "$CLIENT" --out "$run/edit"
python3 -B tests/pulse.py --engine "$HOST" --out "$run/pulse"
python3 -B tests/arrange.py --engine "$HOST" --client "$CLIENT" --out "$run/arrange" --browser
python3 -B tests/live.py --engine "$HOST" --client "$CLIENT" --out "$run/live"
```

The last two commands require a local browser, WebGPU, Web Audio and permission to listen on loopback. They run muted. Omit `--browser` on `arrange.py` to run the export and Wasm checks without the film and worklet probes. Pass `--procedural` with a fresh output path to replace the score readers with patch voices. If the live game was sealed and the browser could not start, pass `--resume` with the same private output path to retry against the same build, host and plugin.

## What the tests measure

| Test | Evidence |
| --- | --- |
| Rust unit tests | Half-open editing, marker and loop remapping, spectral and loudness probes, seed replay, stereo phase, derivative pitch and length, waveform effects, invalid references, path bounds and stale pins |
| `parity.py` | Exact native and import-free Wasm packet bytes including diagnostics, WAVs, both PNGs, generated code and rejection results. Also checks PNG chunks and measures pitch by rising crossings |
| `project.py` | Public install, tool discovery, grant and budget checks, preserved source, apply, undo, redo, bake, continuous DSP, native seek and Wasm blocks from 1 to 4,096 frames |
| `pulse.py` | Two 44.1 kHz one-shots sent on the last sample of their ticks, 2 m propagation, natural releases and audible return tails |
| `arrange.py` | Public Psychoscript installation, sample pinning, closed and open routes, separate stem renders, manual sample schedule, four restored checkpoints, portable state and exported playback |
| `film.mjs` | Actual packaged sound bank, engine film mixer and muted 44.1 kHz worklet. A separate clock probe exercises fresh scheduling, steady cadence and the oldest and newest ticks in a 12-tick catch-up |
| `live.py` | A running game starts three voices. A key changes rooms and score. Four actual game-bus captures use zero injected events. The test checks the sample-loop period, every reader cursor, common voice start times, elapsed ticks, bus changes, preview denial and analysis of captured WAVs |

The raw phase receipts are private verification records. [Earlier development results](tests/evidence.json) cover the original host 184b package and include the native and Wasm product digests used by the current editing test. All media in the test projects is generated locally. No licensed game assets belong in a package or these fixtures.

## Reading clock evidence

The deterministic transport uses 48,000 frames per second. `requested` is the original game sample, `graphScheduled` the browser's mapped audio-clock sample, and `workletStarted` the Rust processor's sample relative to its own start. Compare differences between voices on the same clock. A rebase can change the mapping across batches after a delayed render. `observedBeatDelta` measures the distance of the live gain edit from the nearest intended beat relative to the held stems. Offline sample schedules are checked separately.

`late` and `dropped` count delayed commands and refused voices. The live tap also reports discontinuities and dropped frame ranges. Retries keep interrupted receipts separate. Neither a gap-free capture nor an on-time queue measures the physical audio device, speaker latency or device underruns.

## Companion authoring tests

Two further programs use the same installed release. Neither changes Audio 09.

- [Loop selection](../../docs/audio-loops.md) matches a requested frame or beat period and compares the overlap, including opposite-polarity audio. [The native and live receipt](tests/review/loops/report.json) measures a 2.911 to 0.0035 dB reduction in 5 ms peak variation on the recorded instrument. The selected reader matched the two-beat score at unity rate.
- [Graph substitution](../../docs/live-audio.md#evidence-for-sample-substitution) previews new revision-owned recordings on a live continuous or finite graph. The [development receipt](tests/review/graph/report.json) covers changed sample rates, two simultaneous substitutions, a sibling cue unaffected by the preview, refusal and exact restoration. These tests have separate host and browser fingerprints from the six-phase G18 qualification above.

