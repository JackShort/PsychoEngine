# PsychoEngine development kit 226

[663 verified files](receipt.json) · [Build, simulation and WebGPU checks](sky.json)

## Higher resolution skies

The [sky importer](../../atmosphere.md) can keep a 4096 × 2048 background separate from the 2048 × 1024 lighting data. The test used a previously licensed panorama in a space game. The source, maps and game are excluded from the SDK.

Two independently verified exports shared 57 file hashes, including the lighting environment, meshes, shaders and gameplay. Only `world.json` and `scenery.json` changed. The new `background.sky` is optional. Startup rose from 4,708,728 to 4,708,849 bytes. The Standard player fetched an additional 1,602,807 bytes during play. Compact never requested the extra file.

[Matched draws](../../../tests/panorama.mjs) use an unjittered 1920 × 1080 camera at tick 16. Both direct runs gave the same PNG hashes. The optional upload adds 32 MiB on the GPU and temporarily holds 32 MiB plus 36 bytes of decoded data. Each of the first 31 calls submitted 64 rows. With 1984 rows ready, the old image was still bit-identical. Only the final slice changed the background. Returning to the base sky recovered the original PNG and memory counters.

* 1,817,844 of 1,902,020 sky pixels changed in the forward target. None of the 171,580 foreground samples changed there. The simulation and object IDs agreed.
* Comparing HDR after composition showed 37 changes at reflective pixels and three at silhouettes. The [screen pass](../../../crates/player/src/shaders/screen.wgsl) can sample neighboring sky pixels. Post-composition equality would be the wrong test for underlying lighting.
* [Standalone recovery](../../../tests/sky-stream.mjs) exercised Standard, Compact, HTTP 404 and corrupt content in transit. Each failure tried the optional payload twice, reported the problem and continued at 2048 with zero detail allocation.
* Two offline Psychoscript preview plans at 24 fps and 960 × 540 used sampling seed 32459. Both plans agreed on all schedules at frames 0, 5, 6 and 11, the replay state, and the event stream. The four PNGs changed. This was a preview comparison, separate from master film qualification.

Reproduce with a licensed project that uses `settings.backgroundWidth:4096` and has a gameplay camera at tick 16. Set `GAME` to the standalone export directory.

```sh
node tests/panorama.mjs "$GAME" target/sky-check/standard standard
node tests/panorama.mjs "$GAME" target/sky-check/compact compact
for mode in standard compact missing corrupt
do
  node tests/sky-stream.mjs "$GAME" target/sky-check/live "$mode"
done
```

This kit also includes the [paired texture reads](../support/material-pair.md). The measurement there covers the forward pass. The full indirect-light timing gate remains open.
