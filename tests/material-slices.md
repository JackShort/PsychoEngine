# Testing high-resolution material uploads

The spatial game worker streams decoded 1024² and 2048² map pairs after the conventional tiers. The decoder owns decompression and mip generation. It transfers one complete MLV1 byte array to the presentation worker. The player accepts that JS array by reference and copies up to 2 MiB of whole rows per turn, plus a 16-byte header on the first turn. A 2048² pair takes 22 upload turns and a 1024² pair takes six. Ready geometry pages may run between turns. This bounds submitted bytes, not elapsed time.

Only the running transfer owns a 2 MiB Wasm scratch buffer. The pending GPU data occupies its final array slices within the level's normal 64 MiB detail allowance. The active slot still points to the previous resident maps. Only after writing every level of both arrays does the player publish new parameters and refresh material bindings, extension views and shadow state. An interruption may leave unused rows in an allocated bank. Those rows remain unreachable and are overwritten before a subsequent commit.

`Renderer.materialSlice(slot, edge, packet, offset)` is a worker interface. Offset zero starts or replaces an upload after validating the header, packet length, slot, dimensions and flags. The caller must keep the transferred array immutable until finished. Pass the same array and the exact returned offset to continue. Zero returned means the requested tier is resident. A material-set replacement drops the pending cursor and its buffer. Only committed tiers can be copied to a new level. A synchronous upload to the same slot supersedes the partial one.

Existing exported MAT1 assets, the MLV1 decoder format and the full `Renderer.materials` interface stay compatible. Compact and conventional maps retain their existing upload path. Clients that submit raw packets directly, including the network view and the fallback when a decoder worker cannot start, still use synchronous uploads.

## Checks

Run the row-coverage, validation and worker tests from the repository root.

```sh
cargo test --locked -p player --lib materials::detail::slices
node --test tests/material-queue.test.mjs tests/material-slices.test.mjs
```

For the browser test, export a spatial game containing a 2048² material in the opening level. Supply its `app-<build>` folder, a writable JSON report path and optionally a camera that fills the view with the material. The fixture uses the existing browser harness. For exact pixel comparison choose a deterministic shot. The probe runs in a temporary browser response and does not change the export.

```sh
node tests/material-slices.mjs "$APP" "$OUT/proof.json" '{"camera":{"eye":[0,1,2],"target":[0,1,0],"fov":45}}'
node tests/material-slices.mjs "$APP" "$OUT/replace.json" '{"modes":["full","sliced","replace","interrupt"],"interface":true}'
node tests/material-slices.mjs "$APP" "$OUT/timing.json" '{"modes":["time-full","time-sliced","time-sliced","time-full"]}'
```

The default cases exercise full uploads, bounded uploads and Standard → Compact → Standard during the second map. They compare the final full and sliced images, check incomplete residency, reject stale continuations and compare every GPU mip byte to the prepared payload. The optional `level` mode expects a test game with an automatic scene transition and 2048² materials before and after it. Set `switchTick` to its activation tick and `endTick` to the final simulation tick. The driver holds at the tick immediately before activation, starts the map pair and continues gameplay after 24 MiB.

The `replace` mode performs a synchronous complete upload midway through a partial upload. It requires rejection of the stale continuation and compares the resulting image with the full path. With `interface` enabled the driver initializes the same interface model in every mode and also compares the final post-interruption image. Use an unchanging HUD for this check.

Timing cases skip GPU readback and intermediate pixel capture. They use the same player with either the existing full upload path or the worker's sliced upload path. Each trace records synchronous upload time, worker and frame time, Wasm heap growth and submitted bytes. Compare maximum call latency and time to final residency separately. A lower peak can cost more frames before the finest mip appears.
