# PsychoEngine development kit 224

[660 verified files](receipt.json) · [First export](transfer.json) · [Browser pacing](pacing.json)

## Programmable effects

The [0.12.0 evidence](vfx.json) records 67 completed steps, 26 discovered tools and 81 files checked against their hashes. The waterfall received 640 requests and reported 530 impacts at tick 241. The CPU and GPU custom module results differed by at most 3.73 × 10⁻⁹. The 24 and 60 fps waterfall bakes agreed on simulation state at all 25 shared centers and published rows at 75 shutter samples. Mean RGB difference was 1.104 levels out of 255. The largest pair mean was 2.245 against a limit of 8.

The verifier covered all eight examples, including the unfiltered branch. The last three steps ran with a copy of the original browser harness after the working harness changed. The film reused the completed 24 fps render after checking both plans and all 48 schedules. The package and SDK remained unchanged. This local run checks a self-contained transfer, one weighted skin attachment and selected gameplay values. It does not measure sustained performance on other hardware.

## Prepared WebAssembly player

The installer can ship the already compressed player. The [first-export comparison](../../../tests/installation-cache.py) used two copies, two blank games and independent controllers. The first build, verification and export took 12.30 s with the record and 37.09 s without it. All 49 exported files matched. This pair still included a worker restart delay. [Core 225](../sdk225/README.md) corrects that delay and retests identical artifacts.

The case with preparation reused 3,420,208 compressed bytes for the 15,162,785-byte module. The decoder verifies those bytes against the module before packaging. The [damage test](../../../tests/player_cache.py) checks corrupt and stale seed data, controller fallback and replacing a module. A private game cannot add content to this installation record.

## Frame caps

The [profile command](../../profiling.md#browser-frame-pacing) observed the same Four Banners build, `3309771a2e25dbd04a63`, on a shared M2 Max with Chromium 147 and WebGPU. Each 24-second Standard run requested a particular cap through the game's own settings. The recorded submission target, simulation progress, roster, errors and GPU associations checked out in each run. These short measurements do not replace the full 60-second trials.

| Cap in Hz | Submitted frames | Mean submissions per second | p95 interval in ms | p99 in ms | Misses |
|---|---:|---:|---:|---:|---|
| 90 | 1,799 | 75.0 | 18.040 | 23.485 | p95 |
| Auto | 1,635 | 68.1 | 24.985 | 26.935 | p95 and p99 |
| 120 | 1,854 | 77.2 | 18.105 | 25.065 | p95 and p99 |
| 60 | 1,438 | 59.9 | 18.170 | 18.510 | p95 |

The record also reconstructs main-thread input and worker reply intervals from the raw timestamps. A separate trial let the main thread submit a frame shortly after a missed callback. At the 120 Hz cap, throughput rose from 77.8 to 87.4 frames/s, but p95 reply spacing worsened from 19.175 to 20.455 ms. The shipping scheduler is unchanged. All timings describe the browser and worker. Physical display timing is unavailable.
