# Sound playback cursors

A named sound has a simulation-owned clock. It advances at 60 Hz in the original source's PCM sample frames. A mono frame and a stereo frame each advance that counter by one. Use this clock for synchronization across scripts, headless runs, saves and films. It cannot measure speaker latency or indicate whether the player has enabled audio.

## Start and inspect

Import an authorized local WAV with `asset.import`, `id:"recording"`, the usual provenance fields and `settings:{cue:"line"}`. The importer measures channel count, original sample rate and frame count in the file and stores them under `settings.pcm`. Reimport older files that lack those fields to use named playback. See [playback budgets](audio.md). An authored [procedural graph](audio.md) supplies its own length at 48 kHz.

Add this cue to `play.audio` with `scene.patch` and `game.set`. Keep gameplay cue IDs separate from UI-only preset aliases.

```json
{"cues":{"line":{"file":"recording","bus":"dialogue","caption":"Count"}}}
```

With `play.sdk.version=1`, a world or entity behavior can control a voice and inspect its clock.

```venom
@derive(std.Json)
pub struct State { pub seconds: f64 = 0.0 }

@derive(std.Json)
struct Start { instance: str }

@derive(std.Json)
struct Seek { sourceSample: u32 }

@derive(std.Json)
struct Rate { rate: f64 }

@derive(std.Json)
struct Cursor {
    sourceSample: f64
    sourceFraction: f64
    sourceRate: f64
}

pub fn step(mut s: State, mut f: pe.Frame) {
    let voice = f.sound_cursor<Cursor>("narrator")
    if f.tick == 1u32 { f.sound("line", Start { instance: "narrator" }) }
    if f.tick == 32u32 { f.sound_control("narrator", "pause", pe.Plain {}) }
    if f.tick == 40u32 { f.sound_control("narrator", "seek", Seek { sourceSample: 22050u32 }) }
    if f.tick == 46u32 { f.sound_control("narrator", "resume", pe.Plain {}) }
    if f.tick == 65u32 { f.sound_control("narrator", "rate", Rate { rate: 1.5 }) }
    s.seconds = if voice is .Some(v) { (v.sourceSample + v.sourceFraction) / v.sourceRate } else { 0.0 }
}
```

This example uses a recording longer than two seconds at 22.05 kHz. The seek at tick 40 lands one second from the start without resuming early.

A script with `step(state: str, input: str)` finds the same cursors under `soundCursors` in its input and returns commands as ordinary sound entries in its JSON. For example, `"sounds":[{"cue":"line","instance":"narrator"}]` starts playback and `"sounds":[{"instance":"narrator","action":"seek","sourceSample":22050}]` seeks. Without an instance, existing one-shot cues, preset layers, music and ambience work as before.

| Operation | Contract |
|---|---|
| `play` or omitted | Requires `cue` and `instance`. Accepts `sourceSample`, `rate`, `loop`, `gain`, `bus` and `at`. Replaying an instance replaces that voice and increments its generation. |
| `pause`, `resume` | Change between playing and paused. Pausing keeps subframe phase. |
| `seek` | Requires an integer `sourceSample` within the source. Clears fractional phase, preserves pause and restarts a naturally ended voice. |
| `rate` | Requires absolute playback speed `rate` between 0.22 and 4, rounded to one part per million. Defaults to the cue's pitch at play. Playback changes pitch with speed. |
| `stop` | Retains the last position. Use `play` to restart. |

Treat IDs as stable names. There are at most 32 active or paused instances. Stopped and ended snapshots occupy spare slots and the oldest terminal record yields first. A non-looping voice ends at `sourceSample === frames`. A loop wraps with its fractional phase intact. Invalid rates, unknown targets, reserved IDs, token collisions and out-of-range positions fail the tick.

## Tick order and persistence

The previous interval finishes before the tick's scripts run. Each script reads an independent copy of this snapshot via `f.sound_cursor<T>(instance)`, also in a batch. Missing instances return `.None`. Commands commit after script evaluation. `play.inspect` observes committed controls at the same tick. The command `run.events` filtered to `kind:"audio"` shows each applied control and its immediate cursor. `play.inspect.soundCursors` and the HUD expose the latest map, including progress between controls. In a streamed world, `at` in events and in the HUD counts [from where the level opened](streaming.md#floating-frame).

Each record has `tick`, `instance`, `cue`, `generation`, `revision`, `sourceSample`, `sourceFraction`, `sampleRemainder`, `sourceRate`, `frames`, `rate`, `loop`, `status`, `playing`, `paused`, `ended`, `frozen`, `gain` and optional `at` and `bus`. The precise source position equals `sourceSample + sampleRemainder / 60000000`. The increment per tick in those units is `sourceRate * round(rate * 1000000)`. Integer accumulation prevents drift. Save, restore, seek and replay preserve that phase. A simulation audio freeze suspends advancement and suppresses controls until release. Muting the local device leaves the game clock untouched.

## Presentation and rendering

The browser preserves the WAV sample rate and frame count. It starts playback in seconds derived from the original sample clock and the output device resamples as required. Earlier builds decoded through a 44.1 kHz buffer. Late decode and reactivation join the current position. A changed revision, generation, authoritative seek or accumulated local drift of at least 1/30 second can rebind the source. Control packets are excluded from ordinary one-shot playback. Device latency, decoded resampling and limits on live voices can still affect what a player hears.

Native `audio.render` replays graph intervals. It reports file cues separately as `nonGraphCues`. A direct graph trigger may supply `window:{sourceSample:125.5,rate:1.25,loop:true,untilSample:9600}` for an absolute source position and exclusive mixer end. Omit `pitch` when using a window.

Films schedule only the playing intervals in the replay. Each shot enters at the correct source position even after a cut into speech. The dominant listener selects a single copy during a dissolve. Constant shot speed multiplies the playback rate. Animated positive speed integrates over each 128-sample Web Audio control block, with up to 524,288 changes per mix. Holds and reverse shots require `muteEvents:true`. Shutter samples issue no controls. Inspect `film.audio` with `view:"cues"` for the cursor, shot, source tick, effective rate and exclusive end of each scheduled interval.

## Measured result

These results come from release 174, native and film, and Chromium 147. The script of this comparison has since been removed. The 22,050 Hz source contained 661,500 frames. All 72 tone onsets were within four output samples of their authored positions after 44.1 kHz decoding and 48 kHz playback. The browser matched native digests at 34 checkpoints through tick 1801, including repeated restore and rewind checks. The live game delivered 17 controls, dropped no sounds, paused and resumed, and needed no drift correction.

The 12-frame test film rendered four shots, including a speed ramp, a cut into speech and a looping interval. The dialogue stem matched 1,767 independently predicted signal windows with zero mismatches. The committed mix contained 144,000 stereo samples per channel, with zero measured scheduling offset. The checks used muted Chromium and offline PCM. Speaker output remains unmeasured.

## Source-rate verification

On Core 191, across the command-line, Psychoscript and MCP checks and a muted Chromium run, real stereo buffers at 8, 16, 22.05, 44.1, 48 and 96 kHz retained every decoded frame and both channels. The 48,000-frame loop retained its one-second period on the source clock. The cursor test covered 17 controls, 7 rebindings and 3 drift corrections. In a 144,000-frame film stem, 1,767 sampled gate windows matched the authored intervals with zero measured cue drift. This proof observes the digital mix. Device output latency is unmeasured.
