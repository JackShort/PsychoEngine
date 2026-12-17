# Sound playback cursors

A named sound has a simulation-owned clock. It advances at 60 Hz in the original source's PCM sample frames. A mono frame and a stereo frame each advance that counter by one. Use this clock for synchronization across Psychoscript, WebAssembly, headless runs, saves and films. It cannot measure speaker latency or indicate whether the player has enabled audio.

## Start and inspect

Import an authorized local WAV with `asset.import`, `id:"recording"`, the usual provenance fields and `settings:{cue:"line"}`. The importer measures channel count, original sample rate and frame count in the file and stores them under `settings.pcm`. Reimport older files that lack those fields to use named playback. See [playback budgets](audio.md). An authored [procedural graph](audio.md) supplies its own length at 48 kHz.

Add this cue to `play.audio` with `scene.patch` and `game.set`. Keep gameplay cue IDs separate from UI-only preset aliases.

```json
{"cues":{"line":{"file":"recording","bus":"dialogue","caption":"Count"}}}
```

With `play.sdk.version=1`, a world or entity behavior can control a voice and inspect its clock.

```js
return {step(f){
  const voice=f.soundCursor("narrator")
  if(f.tick===1)f.sound("line",{instance:"narrator"})
  if(f.tick===32)f.soundControl("narrator","pause")
  if(f.tick===40)f.soundControl("narrator","seek",{sourceSample:22050})
  if(f.tick===46)f.soundControl("narrator","resume")
  if(f.tick===65)f.soundControl("narrator","rate",{rate:1.5})
  return {state:{seconds:voice?(voice.sourceSample+voice.sourceFraction)/voice.sourceRate:0}}
}}
```

This example uses a recording longer than two seconds at 22.05 kHz. The seek at tick 40 lands one second from the start without resuming early.

A direct game `step` can read the same `f.soundCursor` and return commands as ordinary sound entries. For example, `sounds:[{cue:"line",instance:"narrator"}]` starts playback and `sounds:[{instance:"narrator",action:"seek",sourceSample:22050}]` seeks. Without an instance, existing one-shot cues, preset layers, music and ambience work as before.

| Operation | Contract |
|---|---|
| `play` or omitted | Requires `cue` and `instance`. Accepts `sourceSample`, `rate`, `loop`, `gain`, `bus` and `at`. Replaying an instance replaces that voice and increments its generation. |
| `pause`, `resume` | Change between playing and paused. Pausing keeps subframe phase. |
| `seek` | Requires an integer `sourceSample` within the source. Clears fractional phase, preserves pause and restarts a naturally ended voice. |
| `rate` | Requires absolute playback speed `rate` between 0.22 and 4, rounded to one part per million. Defaults to the cue's pitch at play. Playback changes pitch with speed. |
| `stop` | Retains the last position. Use `play` to restart. |

Treat IDs as stable names. There are at most 32 active or paused instances. Stopped and ended snapshots occupy spare slots and the oldest terminal record yields first. A non-looping voice ends at `sourceSample === frames`. A loop wraps with its fractional phase intact. Invalid rates, unknown targets, reserved IDs, token collisions and out-of-range positions fail the tick.

## Tick order and persistence

The previous interval finishes before the tick's scripts run. Each script reads an independent copy of this snapshot via `f.soundCursor(id)`, `c.soundCursor(id)` or the batch frame. Missing instances return `null`. Commands commit after script evaluation. A guest's pre- or post-physics system and `play.inspect` observe committed controls at the same tick. The command `run.events` filtered to `kind:"audio"` shows each applied control and its immediate cursor. `play.inspect.soundCursors` and the HUD expose the latest map, including progress between controls.

Each record has `tick`, `instance`, `cue`, `generation`, `revision`, `sourceSample`, `sourceFraction`, `sampleRemainder`, `sourceRate`, `frames`, `rate`, `loop`, `status`, `playing`, `paused`, `ended`, `frozen`, `gain` and optional `at` and `bus`. The precise source position equals `sourceSample + sampleRemainder / 60000000`. The increment per tick in those units is `sourceRate * round(rate * 1000000)`. Integer accumulation prevents drift. Save, restore, seek and replay preserve that phase. A simulation audio freeze suspends advancement and suppresses controls until release. Muting the local device leaves the game clock untouched.

## Read from a portable guest

Declare `psy_v2.sound_cursor` in imports and `audio.read` in capabilities and grants. The ABI takes a stable instance token, an aligned output pointer and three zero words. Unknown instances return 0. Success writes 48 little-endian bytes and returns 1. The ordinary host-call, memory, visit and copy budgets apply. No writable guest transport or device permission is involved.

```c
#include "psy_v2.h"
PsySoundCursor voice;
int found = psy_v2_sound_cursor(psy_key("narrator"), (uintptr_t)&voice, 0, 0, 0);
```

Rust guests call `sound_cursor(key("narrator"))`. The [shared layout](../sdk/simulation/types.rs) and [generated C header](../sdk/simulation/psy_v2.h) define the `SoundCursor` version 1 fields and flag constants.

| Bytes | Contents |
|---|---|
| 0–15 | `version`, `tick`, FNV-1a tokens for `instance` and `cue` |
| 16–31 | `source_sample`, `source_rate`, `frames`, `rate` as f32 |
| 32–47 | `flags`, `generation`, `revision`, `sample_remainder` |

All words other than `rate` are u32. Flags are playing 1, paused 2, ended 4, looping 8, stopped 16 and frozen 32. Stopped voices also report ended. Use the integer position for exact alignment. The f32 speed is descriptive.

## Presentation and rendering

The browser preserves the WAV sample rate and frame count. It starts playback in seconds derived from the original sample clock and the output device resamples as required. Earlier builds decoded through a 44.1 kHz buffer. Late decode and reactivation join the current position. A changed revision, generation, authoritative seek or accumulated local drift of at least 1/30 second can rebind the source. Control packets are excluded from ordinary one-shot playback. Device latency, decoded resampling and limits on live voices can still affect what a player hears.

Native `audio.render` replays graph intervals. It reports file cues separately as `nonGraphCues`. A direct graph trigger may supply `window:{sourceSample:125.5,rate:1.25,loop:true,untilSample:9600}` for an absolute source position and exclusive mixer end. Omit `pitch` when using a window.

Films schedule only the playing intervals in the replay. Each shot enters at the correct source position even after a cut into speech. The dominant listener selects a single copy during a dissolve. Constant shot speed multiplies the playback rate. Animated positive speed integrates over each 128-sample Web Audio control block, with up to 524,288 changes per mix. Holds and reverse shots require `muteEvents:true`. Shutter samples issue no controls. Inspect `film.audio` with `view:"cues"` for the cursor, shot, source tick, effective rate and exclusive end of each scheduled interval.

## Reproduction

```sh
python3 -B tests/sound-cursors.py target/clock-proof --browser --long --film
```

Use a fresh output directory. The test authorizes an original, generated 30-second WAV with 72 timed bursts and no external media. It exercises the public CLI, an SDK behavior and a direct rules module, a restricted Wasm guest, simultaneous graph and WAV sources, checkpoint restoration, rewind and the sealed browser player. The muted browser checks exact guest bytes against the independent native snapshot and measures rendered PCM against the source timing.

## Recorded result

The [174 native and film receipt](evidence/sound/mix-174.json) and [Chromium 147 check](evidence/sound/browser-174.json) cover build `fd8d536ce2d9f0dd1a0e`. The 22,050 Hz source contained 661,500 frames. All 72 tone onsets were within four output samples of their authored positions after 44.1 kHz decoding and 48 kHz playback. The browser matched native digests and guest bytes at 34 checkpoints through tick 1801, including repeated restore and rewind checks. The live game delivered 17 controls, dropped no sounds, paused and resumed, and needed no drift correction.

The 12-frame test film rendered four shots, including a speed ramp, a cut into speech and a looping interval. The dialogue stem matched 1,767 independently predicted signal windows with zero mismatches. The committed mix contained 144,000 stereo samples per channel, with zero measured scheduling offset. The checks used muted Chromium and offline PCM. Speaker output remains unmeasured.
## Source-rate verification

[Core 191 source clocks and film alignment](evidence/pcm-sources-191.json) records the command-line, Psychoscript and MCP checks and a muted Chromium run. Real stereo buffers at 8, 16, 22.05, 44.1, 48 and 96 kHz retained every decoded frame and both channels. The 48,000-frame loop retained its one-second period on the source clock. The cursor test covered 17 controls, 7 rebindings and 3 drift corrections. In a 144,000-frame film stem, 1,767 sampled gate windows matched the authored intervals with zero measured cue drift. This proof observes the digital mix. Device output latency is unmeasured.
