# Audio

Turn a recording into a loop, design a new instrument, or compare two clips on one time scale. Audio runs inside the engine's authoring sandbox. It consumes named project files by value. It has no device, microphone or network access.

- [Edit and compare](editing.md) covers the frame clock, branching, WAV formats, operators, analysis and cost limits.
- [Repair an interior click](clicks.md) locates short impulses in a clip and the live game bus. Review an exact channel and range, save a new asset and listen on the same running instance.
- [Generate and sustain](synthesis.md) covers seeded sources, reusable DSP nodes and sample-clock automation.
- [Arrange a game mix](arrangements.md) covers adaptive scores, sample readers, acoustic probes, arrival timing and room returns.
- [Sound in motion](arrangements.md#sound-in-motion) follows a passing motor and its wake with two sustained voices. Inspect the pitch ratio, the selected path and any clamping on each tick.

## First sound

Inspect a local package with `plugin.package.inspect`. Review the release SHA-256 and the single `audio.dsp` grant. Install that exact release with `plugin.package.install`. A project that already has Audio can call `plugin.tools` with `{"id":"audio"}` to obtain the pin, methods and MCP aliases. Pass the reviewed pin on each call.

This Psychoscript program renders a glass chord in a fresh project with Audio installed. Run it with `script.run`. Put the reviewed SHA-256 in `input.sha256`. Every request key is local to this program invocation.

```js
const run = async (method, args, tag) => call("plugin.cook", {
  id:"audio", method, args, sha256:ctx.input.sha256,
  revision:ctx.revision, requestKey:ctx.task+"/"+tag
})
const about = await run("describe", {}, "inspect")
const recipe = about.report.examples.generated
const check = await run("validate", recipe, "plan")
const take = await run("edit", recipe, "render")
return {plan:check.report.plan, metrics:take.report.after,
        files:take.files, invocation:take.invocation}
```

Use `artifact.read` on `files.result.id` for the playable stereo WAV. `waveform` and `spectrogram` are PNGs, `source` is the complete JSON recipe and `before` is the dry chord. The render leaves the project unchanged. The [example score](examples/chord.json) fits in one request.

## Edit a recording

Import a WAV with explicit attribution using `asset.import`. The [loop example](examples/loop.json) expects at least 45,600 edit frames. Supply `files:[{id:"take",asset:"myRecording"}]` on `plugin.cook` and pass that example as `args` to `edit`. The bake trims the sound, blends an 80 ms overlap, normalizes to −3 dBFS and writes a forward loop. Its reference is the trimmed sound before repair.

Before baking a reusable asset, listen to both versions and inspect `report.difference`. For a scene comparison, use a control attachment to the development game. Preview a separately baked version through `runtime.audition`. Capture both takes using `runtime.audioCapture` at an identical listener, bus set and interval. Pass those two private WAV artifacts to `analyze`. Restore the preview, inspect the capture status and retain the exact hashes. Audio's own analysis measures offline PCM. Only the capture receipt provides live timing, voice activity and any missing intervals.

The plugin ships no audio recordings. Distribution of derived media still depends on the rights to every source.

