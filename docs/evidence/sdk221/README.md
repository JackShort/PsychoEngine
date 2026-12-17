# PsychoEngine development kit 221

[Verified inventory](receipt.json) · [Update and rollback](upgrade.json) · [Package API](../../plugin-packages.md) · [Camera arm](../../camera-collision.md)

## Rebuilding required inputs during a package change

The [public test](../../../tests/package_recook.py) creates two blank projects with VFX 0.10.0. It makes a saved, active effect mandatory, then updates to 0.11.0 and rolls back. One effect uses a 576-byte surface table and the other has no GPU product. The 71,456-byte config and original source digest survive both transitions. Both guests rebuild the same bytes for these documents.

Across the four transitions the test checked 40 refusals, preview agreement with the actual commit, retries and matching gameplay digests at tick 15. A second full run in fresh projects produced the same JSON digest, `eaec905b7d01c63ff9add2a6f8b8288fcda82526cf881489bac641af4ec2f1f1`. The proof uses authored [test input](../../../plugins/vfx/tests/decals.psy) with SHA-256 `e8d06abd5f4f1f3a5d284716e37d6ef69f9c11f55d16282e8d93a708b5908f93`. To repeat, unpack the two reviewed releases in separate folders and use the matching test source.

```sh
python3 -B tests/package_recook.py "$OLD" "$NEW" --engine "$ENGINE_HOME/pe"
```

[Four more cases](vfx-recook.json) vary the material and presentation products independently. Existing runs pinned to their original revisions remained playable while new runs used the updated inputs. See the [comparison protocol](../../../plugins/vfx/tests/materials/README.md).

Updating a package can change its algorithms or output format. Pin the intended compiled result after preview. Projects that need a different source schema must separately migrate the editable document. The upgrade test covers local package data and simulation. Pixel and sound comparisons run separately.
## Follow camera

[The paired test](../../../tests/camera_prediction.mjs) ran the controller in export `55810dfed115612c4b90` on the recorded requests from `525b1d827b657e66b80e`. Every baseline distance and field of view matched. The omitted horizon and explicit zero returned identical results. A separate path sampled 32 committed ticks at 10 Hz for the image comparison. Gameplay digests matched between profiles and the images were drawn without advancing the simulation.

| Profile | Requests | Largest inward step, contact → 0.24 s lead | Largest field-of-view increase | Live framing checks |
|---|---:|---:|---:|---:|
| Standard | 502 | 1.473 → 0.164 m | 10.62° → 1.97° | 520 / 520 |
| Compact | 522 | 1.527 → 0.168 m | 6.13° → 2.11° | 523 / 523 |

[Distances, masks and checksums](prediction.json) also show a tradeoff. The central quarter of the image contained more foreground tree pixels with prediction in three of the 32 slower samples per profile. At tick 193, Standard dropped from 1,771 central tree pixels to zero. Performance samples on this route are development readings under shared load.

## Eleven active plugins

[Harbour](harbour.json) brought up all nine simulation packages plus Audio and VFX in one project. Build `95478af3b0e99cc29d2d` matched all 21 native states per profile over 120 ticks, five restored checkpoints and seven captured frames per profile. Both profiles executed 41 graph passes on the final frame. The route reserved 15,920,000 out of 16,000,000 system fuel units. The level exercises integration at a fixed load. Follow the [reproduction steps](../../../tests/harbour/README.md#eleven-active-packages) in a clean directory.
## VFX playback, offline film and recovery

[The complete 0.11.0 check](vfx.json) covers 67 successful steps and 81 verified artifacts. Two WebGPU profiles each produced 879 births in 450 ticks and passed 144 pose checks, including restoration to tick 197. The installed package exposes 26 tools. Its eight documentation examples include a material filter and the same projection without the filter. The verifier requires both when the package declares the optional render variant.

The cinema test checked 451 ticks. Across 24 matching frame times, mean absolute pixel difference was 0.64 on an 8-bit scale, with a peak frame mean of 1.13. The separate 24 and 60 fps waterfall caches matched the published world data at all 75 subframes and all 25 center states. The highest mean image difference was 2.82 out of 255.

[Moving forces in 0.12.0](vfx-frames.json) used a separate comparison on this kit. The 0.11.0 run above only qualifies its own package digest.
