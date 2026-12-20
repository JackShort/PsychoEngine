# Capture a gameplay take for presentation review

Use this optional desktop test on a trusted local export with game audio enabled. It starts the exported player on loopback and sends ordinary user inputs. It records the game's canvas and Web Audio output without using a microphone, screen sharing or desktop audio. Keep private media and build receipts in your own output directory. The shipping player and the review pack need none of this tooling.

## Prepare a recipe

Use the same local Node, Playwright and full Chromium installation as the other WebGPU tests. The browser needs WebGPU, MediaRecorder with VP8 and Opus, the typed array Base64 methods and WebM playback. Use an installed FFmpeg with WebM demux and mux support. Set `FFMPEG` to an explicit executable path if needed. FFmpeg copies both tracks and adds a duration and seek index.

Pin the expected game, build and lowercase SHA-256 of the exported `manifest.json` using the release receipt. Record semantic button IDs, keys and gameplay conditions from a successful device test. Adapt this example to the chosen game.

```json
{
  "game": "example",
  "build": "0123456789abcdef0123",
  "manifestSha256": "REPLACE_WITH_EXPORT_SHA256",
  "profile": "standard",
  "width": 1280,
  "height": 750,
  "seconds": 8,
  "setup": [
    ["phase","menu"], ["click","begin"], ["phase","playing"], ["tick",60]
  ],
  "play": [
    ["down","w"], ["wait",1200], ["up","w"]
  ]
}
```

- `profile` is `standard` or `compact`. The width and height are even CSS pixel counts at device scale 1. Keep their product at or below 2,073,600 pixels. Optional `scale` and `cadence` set the normal resolution and pacing preferences.
- `setup` runs before recording. Activate audio with a real input. `play` runs during the take and may be omitted. Keep it shorter than `seconds`, a real-time interval from 2 to 20 seconds.
- `phase` waits for a named phase and `tick` waits until the simulation reaches a tick. `click` waits for an enabled semantic control and clicks its center. `point` takes two absolute viewport coordinates. `down`, `up` and `press` take Playwright key names. `wait` takes milliseconds. Input timing and video frame delivery can vary with load.

## Record and check

```sh
node tests/gameplay-record.mjs EXPORT recipe.json take
```

Choose a fresh output directory outside the export. The test checks the manifest, entry, listed files and available compressed variants. It reads the player's public `inspect()` and stores input observations plus a sampled timeline of camera, phase, frame, tick and audio state. Recordings must stay in gameplay. The test rejects a missing audio bus, empty or silent decoded sound, missing video, static or black samples and inconsistent durations. Only use takes with a completed `receipt.json` and a successful command exit.

| File | What it records |
| --- | --- |
| `take.webm` | Game canvas with embedded stereo Opus. Capture requests up to 30 frames per second. |
| `mix.wav` | The same recorded Opus track decoded to 48 kHz stereo PCM16. Lossy encoding has already occurred. |
| `recipe.json`, `timeline.json` | Input recipe and observed state. Samples bracket the take and do not identify every encoded frame. |
| `receipt.json` | Capture identity, actions, tick interval, hashes, browser, audio levels, durations and video seek samples. |
| `raw.webm` | Original browser stream before remux. It can lack a finite duration and seek index. |

The current browser harness observes the existing analyser connection to the audio destination during page startup. It restores the original Web Audio method immediately and taps the game mix after the limiter. The player files are served unchanged. The test mutes output only in its own browser. Speaker output, subjective clarity, lip sync and visual quality still need a human check. Recording and encoding add overhead, so these captures cannot qualify frame-time budgets.

Add two named assets to a [presentation plan](presentation-review.md). Give both the same game, build, profile and case. Use `take.webm` with `receipt.hashes.video` and `mix.wav` with `receipt.hashes.audio`. Record the tick interval and audio source in each note. Retain the matching collection with its export manifest digest. Then verify the compiled pack with the same browser version.

```sh
python3 -B tools/collect_presentation.py plan.json pack
python3 -B tools/collect_presentation.py --check pack
node tests/presentation_view.mjs pack
node tests/gameplay-review.mjs pack take
```

The last test opens the local review with networking and GPU rendering disabled, plays the video through to the end, exercises seeking and standalone audio playback, and re-decodes the reviewed video audio. Its PCM bytes must match the WAV payload. Other decoders can round samples differently. The reported frame counts describe offline playback only. Machine collection and human approval remain separate.
