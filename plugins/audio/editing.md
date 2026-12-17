# Non-destructive editing

Use `plugin.cook` with `id:"audio"`, the installed release `sha256`, a project `revision` and a unique `requestKey`. The same method arguments work in Psychoscript, CLI and MCP. The package never overwrites an asset.

| Method | What it does |
|---|---|
| `describe` | List methods, signal units, limits, examples and DSP definitions. Send empty arguments and no files. |
| `validate` | Plan a recipe, hash sources and check headers, ranges, references and active work. Decoding, signal levels and actual VM cost require a render. |
| `edit` | Render, measure and return a complete pinned recipe, WAVs and optional charts. |
| `analyze` | Measure one WAV or compare a pair. Send WAVs only. Name `compare` and `output` for an explicit A/B order. |

Use `files:[{id:"take",asset:"recording"}]` for a project asset. Use `{id:"take",artifact:"..."}` for a temporary capture. A file entry can pin a SHA-256. A private capture can be measured directly. To bind a document, first materialize permitted recordings as licensed project assets.

## Two clocks

The working clock is 48,000 stereo frames per second. Each frame holds left and right samples. A frame interval includes `start` and excludes `end`. Every coordinate in a recipe uses this clock except `sources.*.range`. That optional range selects native frames before conversion. A range of `{start:44100,end:88200}` selects the second second of a 44.1 kHz source and yields 48,000 edit frames.

The decoder accepts mono and stereo RIFF/WAVE PCM at 8, 16, 24 or 32 bits and 32- or 64-bit floating point at 8–192 kHz. Input from the public asset or capture route must also meet its media requirements. A mono channel feeds both stereo channels. Sample rate conversion uses a windowed sinc with mirrored boundaries. Stereo signals share all edit positions. The floating point working signal keeps headroom until PCM16 delivery.

## Sources and branches

A version 1 recipe contains a `revision`, `steps` and optionally `name`, `sources`, `compare` and `output`. File IDs and step IDs share one namespace. Names and revisions use 1–96 ASCII letters, digits, dots, hyphens or underscores. The reserved file ID `recipe` supplies an earlier JSON document.

Source records pin the original SHA-256, encoding, sample rate, channels, layout, bit depth, original frame count, native range and converted frame count. Supplied pins must agree. Optional fields include `origin` with `imported`, `recorded`, `generated` or `capture`, extra markers and loops, and up to 8 KiB of `provenance`. These annotations come from the caller. Use the engine's invocation receipt for source asset identity and rights.

With no explicit selection, an edit outputs its last step. A single input with no steps is a valid analysis. A comparison can select any node, including an earlier edit. Unselected branches stay in the saved recipe and are checked for cycles, invalid lengths and missing links. Only paths to the output and comparison are rendered.

### Save, branch and restore

1. Call `edit` with the [loop recipe](examples/loop.json) and the `take` file.
2. Use `plugin.apply` with `id:"audio"`, `base` equal to the cooked project revision, `document:"circle"`, `source` equal to `files.source.id` and `invocation` equal to `invocation.id`. An existing document requires its previous `digest` in `expected`.
3. Use the new project revision for further calls. Supply the original WAV again and add `{id:"recipe",document:"circle",sha256:documentDigest}` to `files`. Empty `args` replay the recipe.
4. To branch, supply the arguments below. To save a parallel version, use a fresh document ID. Its `parent` and `parentHash` identify the earlier revision and exact document bytes.

```json
{
  "revision":"high-v2",
  "name":"raised",
  "append":[{"id":"up","op":"pitch","input":"looped","semitones":5}]
}
```

On this branch, `{"revision":"undo","output":"looped"}` restores the earlier PCM. `{"revision":"redo","output":"up"}` reapplies the pitch change. New recordings require entries in the branch's `sources` object and the corresponding files. A branch cannot replace inherited source IDs. Start another root recipe to intentionally change the recording.

To create an immutable project asset, render the chosen document against the current revision. Call `plugin.bake` with `id:"audio"`, `base`, `invocation`, `product:"result"`, `artifact` equal to `files.result.id`, a new `asset` ID, `author` and `license`. Add `cue` if it differs from the new ID. Supply `distribute:true` only when every input and the result may be included in that build. The operation rejects a stale base or a reused asset ID. `plugin.apply` and `plugin.bake` each advance the project revision, so a subsequent operation needs a fresh cook.


## Edit operators

Each entry requires an `id` and `op`. It reads `input` unless the table supplies other source fields. Curves accept `smooth`, `linear` or `equalPower`. Smooth uses complementary raised cosines. Equal-power overlaps can exceed the original peak on correlated signals.

| Operator | Fields and behavior |
|---|---|
| `trim` | Retain `[start,end)`. |
| `split` | Divide at `at`. The left side uses the step ID and `right` names the second output. |
| `splice` | Replace `[start,end)` with optional `insert` clip. Omit it for deletion. Use equal endpoints for insertion. |
| `concat` | Join `inputs` in order. |
| `crossfade` | Combine `left` and `right` with `frames` of overlap and an optional `curve`. |
| `fade` | Set `fadeIn` or `fadeOut` in frames and optional `curve`. Nonzero fades need at least two frames. |
| `reverse` | Reverse both channels and reflect cue and loop positions. |
| `repairClicks` | Replace only the named frames in the selected channels. Use `regions` with 1–64 entries, each containing `start`, `end` and `channel`. [See detection and context limits](clicks.md). |
| `gain` | Apply `db` from −120 to 48. |
| `normalize` | Scale to peak `targetDbfs` from −96 to 0, default −1. Digital silence stays silent. |
| `pitch` | Change `semitones` from −24 to +24 with exactly the original frame count. |
| `stretch` | Change duration by `factor` from 0.25 to 4 while maintaining nominal pitch. |
| `filter` | Set `kind` to `lowpass`, `highpass`, `bandpass` or `notch` and supply `hz` and optional `q`. |
| `eq` | Set `kind` to `peak`, `lowShelf` or `highShelf`. Set `db` from −36 to 36, `hz` and optional `q`. |
| `compress` | Stereo-linked peak detection with `thresholdDb` and `ratio`. Optional `attackMs` 8, `releaseMs` 120, `kneeDb` 6 and `makeupDb` 0. |
| `distort` | Soft saturation with `driveDb` from −12 to 60 and `mix` from 0 to 1. |
| `delay` | Set `delayMs` from 0.1 to 5000. Optional `feedback` from −0.98 to 0.98, `pingPong`, `mix` and `tailFrames`. |
| `reverb` | Eight-line stereo feedback network with `decaySeconds` from 0.1 to 20, `damping` from 0 to 0.98, `predelayMs` from 0 to 500, `mix` and `tailFrames`. |
| `layer` | Combine `layers` of `{input,at,gainDb,pan}`. Offset, gain in dB and pan default to zero. Pan spans −1 to 1. Optional `frames` can extend the result. |
| `markers` | Append `markers` of `{frame,name}` and `loops` of `{start,end}`. Use `replace:true` to clear the earlier set. |
| `loop` | Supply `crossfade` in frames, an optional `curve` and optional `start` and `end` boundaries. |
| `synth` | Generate a named recording from scheduled voices. See [synthesis](synthesis.md). |

Filter and EQ frequency spans 10–23,400 Hz and Q spans 0.1–24. Delay and reverb default to 30% wet with no added tail. Set `tailFrames` explicitly to preserve late arrivals. Pitch and stretch need at least 256 frames for a nonidentity operation. The waveform-similarity algorithm matches overlapping stereo grains using a common displacement. Strong transients and very short or dense polyphonic material can sound smeared at large changes.

## What the loop repair does

The result spans `end - start - crossfade` frames. A crossfade must occupy 2 frames through half the selected range. The middle plays first. Then the final overlap blends the tail into the original head. Across playback wrap, the last and first samples are adjacent samples from the original head. A periodic wave can have a nonzero step there. Compare `seam.residual` with the local `neighborRmsStep` and audition several repeats.

WAV cues and labels use `cue ` and `LIST/adtl`. Forward integral loops use `smpl`. Markers are translated, scaled or reflected through edits. Overlap markers remain at their corresponding sample positions. Loops intersected by a crop are clipped to the retained range. A repair sets one loop over the complete shortened result. A reader that ignores loop metadata can loop this file from frame zero.


## Measurements and limits

- `after` and `before` measure the final PCM. Peak and RMS are in dBFS. `clippedSamples` counts samples outside PCM16 after rounding, and `fullScaleSamples` counts samples on either output rail. The chart marks both rails. Sample peaks are distinct from reconstructed intersample peaks.
- Set `scanClicks:true` for candidate impulses on each measured clip. `clicks.candidates` supplies 48 kHz frame ranges for review. The scan is optional and runs independently of image generation.
- Integrated loudness uses stereo K-weighting with 400 ms blocks, a 100 ms hop, a −70 LUFS absolute gate and a relative gate 10 LU below the accepted block mean. Very short clips or gated silence return a null result and a reason. `ungatedLufs` covers the whole clip.
- The spectrum uses a Hann window and 4096-point FFT, with up to 96 uniformly distributed windows. Stereo power preserves anti-phase material. The logarithmic chart covers 24 Hz through 24 kHz with a −90 to 0 dBFS scale. Window spacing grows on long clips, so isolated short transients can fall between windows.
- `difference` measures the change from the reference to the output. Its waveform difference and correlation use frame zero through the end of the shorter signal. It applies no automatic lag correction. Charts use the same time axis. Set `images:false` to omit both charts and `referenceAudio:false` to omit the reference WAV.
- Up to eight named inputs share a 32 MiB packet. A recipe can have 96 steps, 32 inputs per merge, 256 markers and 32 loops per clip. An individual clip spans at most 60 seconds. Active work is limited to 96 million weighted units and peak planned working data to 160 stereo seconds. Actual Wasm fuel, memory and engine playback budgets also apply. `cost` in the public receipt reports the executed operation.

