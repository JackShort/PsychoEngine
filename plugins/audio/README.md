# Audio

Turn a recording into a loop, design a new instrument, compare two clips on one time scale, or mix rooms, doors and music for a game. The tools read sounds of the project and return new ones. They never change a sound, and they use no microphone or network.

- [Edit and compare](editing.md) covers the frame clock, branching, WAV formats, operators, analysis and cost limits.
- [Repair an interior click](clicks.md) finds short clicks in a clip and repairs the exact frames that you choose.
- [Generate and sustain](synthesis.md) covers seeded sources, reusable DSP nodes and sample-clock automation.
- [Arrange a game mix](arrangements.md) covers adaptive scores, sample readers, acoustic probes, arrival timing and room returns.
- [Sound in motion](arrangements.md#sound-in-motion) follows a passing motor and its wake with two sustained voices. Inspect the pitch ratio, the selected path and any clamping on each tick.

## First sound

This program renders a glass chord. Run it with `script.run`. The project does not change.

```venom
@deterministic
pub fn run(_state: str, _input: str) -> Result<str, str> {
    .Ok(r#"{"calls":[
      {"op":"audio.describe","args":{}},
      {"op":"audio.validate","args":{"args":"$calls.0.examples.generated"}},
      {"op":"audio.edit","args":{"args":"$calls.0.examples.generated","includeBase64":true}}
    ],"return":{"plan":"$calls.1.plan","metrics":"$calls.2.report.after","wav":"$calls.2.products.result.base64"}}"#)
}
```

The product `result` is the stereo WAV. `waveform` and `spectrogram` are PNGs, `source` is the complete recipe and `before` is the dry chord. Without `includeBase64` each product only has its type, size and SHA-256. The recipe is [chord.json](examples/chord.json).

[Install a score](arrangements.md#install-a-score) shows a whole example with a game: a walk from a street into a hall with music.

The mix rules, music and rooms that the plugin applies by itself while the game runs are `setting("pluginConfigs.audio", …)` in the [code of the scene](../../docs/scene-recipes.md).

## Edit a recording

Import a WAV with explicit attribution using `asset.import`. The [loop example](examples/loop.json) expects at least 45,600 edit frames. Call `audio.edit` with that example as `args` and `files:[{id:"take",asset:"myRecording"}]`. The bake trims the sound, blends an 80 ms overlap, normalizes to −3 dBFS and writes a forward loop. Its reference is the trimmed sound before repair.

Before baking a reusable asset, listen to both versions and inspect `report.difference`. For a scene comparison, use a control attachment to the development game. Preview a separately baked version through `runtime.audition`. Capture both takes using `runtime.audioCapture` at an identical listener, bus set and interval. Pass those two WAVs to `audio.analyze` as `files:{a:"<base64>",b:"<base64>"}`. Restore the preview, inspect the capture status and retain the exact hashes. `audio.analyze` measures files. Only the capture receipt provides live timing, voice activity and any missing intervals.

The plugin has no recordings. Distribution of derived media still depends on the rights to every source.
