# Static player startup

The player, exported scripts and sealed content have the same interfaces across Standard and Compact. Measure the complete startup bundle with a cold browser and a shared network limit. A game that transfers less by omitting actors, lighting or controls fails this test.

## What ships

The v5 packer retains original files, gzip and optional Brotli variants. The player module uses Brotli quality 10 with a 4 MiB window. Startup geometry, actor and interface files from 128 KiB through 2 MiB use the same setting. Other eligible resources keep quality 8. A Brotli variant is published only when smaller than gzip. Serve each asset according to `Accept-Encoding` and include `Vary: Accept-Encoding`. Set the MIME type for Wasm to `application/wasm`. Changing the encoder changes the build identity.

`engine verify` checks the SHA-256 and exact length of the original and each published encoding, then verifies the decoded bytes. A v4 manifest must still carry its gzip digests. Earlier exports without gzip pins are checked by decoding. Keep the original build manifest and seal if you need to verify a specific published revision.

On a clean export the high-ratio player encode takes additional CPU time. A controller with an existing private state directory keeps one replaceable `transfer-cache/player.bin` record. The record contains only the generic player. Each hit must match the encoder generation, source digest and stream digest and decompress to the identical input. A stale, damaged or unavailable cache falls back to normal encoding. Project-local sealed reuse still takes precedence for unchanged files.

## Browser handoff

* The HTML module preload hints let the browser fetch the shell's static imports alongside its entry point. The dedicated worker starts the Wasm transfer, bindings and local manifest together. It streams compilation when available. The selected manifest, length and content digest must all match before the worker uses the module. A failed fetch or integrity mismatch retries once with a clean cache. A host without streaming MIME support can compile the verified bytes.
* Portable games load their complete simulation, coarse geometry and materials, roster, selected sky, interface and controls before the first interactive frame. Close-up pages, texture mips and local sound files begin streaming as the opening controls become usable. Level transitions keep their established stream and cancellation behavior.
* Where a silent Web Audio context is supported, the browser prepares it with `sinkId: {type: 'none'}` in parallel with renderer creation. It stays disconnected from the mixer until activation. The first keyboard, pointer or accessibility action selects only the default output. No audio input, device enumeration, system volume adjustment or device selection dialog is needed. An unsupported or denied silent context falls back to opening ordinary audio at the user's gesture. A muted game stays muted.

## Reproduction

Use a fresh output directory for each benchmark trial. A trial reads a project and session from an `author.json` receipt. Use the same controller state and current host. The benchmark records the pinned build, transfer counts, startup timestamps, camera and input workload, roster and pacing samples.

```sh
python3 scripts/benchmark.py target/receipt --out target/cold --cold 5 --warm 0
CHECK_STARTUP=1 node tests/startup-trace.mjs target/receipt target/trace
node tests/startup-integrity.mjs target/receipt target/integrity.json
```

The second and third commands are instrumented diagnostics for an exported portable game with a start button. They also accept an export folder. The trace uses the same public controls and shaped link as the benchmark. It records browser and worker resource entries, frame callbacks, control transitions and Web Audio setup. The integrity check tests a transient or permanent module mismatch, an incomplete response, recovery after a missing response, a host without Wasm MIME, and unavailable silent output. It serves the unchanged game locally and injects faults only into test responses.

`wire` counts every startup item declared in the manifest, including the entry and the manifest itself, using the negotiated encoding. `observedBytes` counts HTTP response body bytes sent by the local link by the first interactive frame. Those totals can differ when the manifest conservatively counts an optional helper or if deferred loads begin behind the loading overlay. `firstMs` includes the first accepted gameplay action. Retain both byte counts and both the first interactive frame and first accepted action times.

The short cold route evaluates startup. Full G7 qualification additionally requires five warm 60-second routes and matched indirect-light measurements per qualified browser and device. Diagnostic traces never substitute for those measurements.

## Four Banners transfer comparison

Both sealed exports contain the same raw gameplay, geometry, actors, materials, interface and audio files. The browser shell, worker and compiled player changed. Both preserve 200 people, 40 horses, eight siege groups and 24 formations.

| Export | Wasm original | Wasm Brotli | Startup Brotli + gzip | Startup gzip only |
| --- | ---: | ---: | ---: | ---: |
| v4 · `8ee18fa9dfe924fe7ce8` | 18,309,172 | 3,739,282 | 5,869,661 | 7,535,060 |
| v5 · `4a612982aed1342efa11` | 18,334,677 | 3,372,492 | 5,434,739 | 7,544,262 |

These totals are bytes. Brotli support is necessary for this game to fit the Compact 6,000,000-byte transfer budget on these builds. The gzip fallback is independently verified and exceeds that particular budget. The new preferred startup bundle saves 434,922 bytes despite growth of the compiled player.

## Cold measurements

The [run index and raw samples](evidence/startup/report.json) identify both releases and pin the browser harness, links and workloads. Tests used a local Apple M2 Max, Metal and Chromium 147.0.7727.15. The earlier trial had two exploratory runs per profile. The v5 trial used five fresh browsers per profile during a reserved GPU interval on AC power. Thermal telemetry was unavailable. The trials have different sample sizes and renderer revisions.

| Export and profile | Median observed bytes | Median first interactive frame | Median input handling | Median first accepted input | Slowest acceptance |
| --- | ---: | ---: | ---: | ---: | ---: |
| v4 Standard | 7,322,636 | 3,739 ms | 300 ms | 4,052 ms | 4,171 ms |
| v4 Compact | 6,282,252 | 6,207 ms | 229 ms | 6,447 ms | 6,527 ms |
| v5 Standard | 5,429,538 | 3,207 ms | 63 ms | 3,279 ms | 3,338 ms |
| v5 Compact | 5,429,538 | 5,616 ms | 64 ms | 5,687 ms | 5,709 ms |

All ten v5 runs passed startup, roster and simulation progress checks. The three-second active windows still show pacing misses. Standard p95 ranged from 18.05 to 18.32 ms and GPU p95 exceeded 12 ms in two runs. Compact had one interval over 50 ms in two runs. Neither profile recorded an interval over 100 ms. These results cover startup on this machine only.

### Verification details

* [Release 169 cold repeat](evidence/startup/169/summary.json) checked Four Banners build `2367a63609cb8729760c` in ten fresh browsers. Both profiles used 5,457,892 declared bytes and 5,452,691 observed bytes. Median first accepted input was 3,349 ms on Standard and 5,730 ms on Compact. All ten startup checks passed. The three-second active sample still had one interval over 50 ms on Standard and two on Compact across the five trials per profile. There were no intervals over 100 ms. This exploratory run permits concurrent host activity and does not qualify warm frame pacing.

* [Original Compact trace](evidence/startup/166/compact-trace.json) and [updated Compact trace](evidence/startup/168/compact-trace.json) show the first deferred resource moving from 407 ms before menu readiness to 45 ms after it. The pointer-to-start command interval fell from 174 to 30 ms in those two diagnostic runs. [Standard trace](evidence/startup/168/standard-trace.json) shows one player request and a 31 ms pointer-to-command interval.
* [Six browser loader checks](evidence/startup/startup-168-integrity.json) exercise permanent rejection, clean-cache recovery and audio fallbacks. The [Witchlight shipping test](evidence/startup/startup-168-shipping.json) also covers an unavailable GPU, lost device, unavailable storage and save import in an independently authored game.
* [Cache audit](evidence/startup/cache-audit.json) verified both older and current seals with the same host. Two independent full exports of the unchanged project produced build `4a612982aed1342efa11` and identical manifest hashes. On this machine the first export took 19.22 seconds, including a new player encode. Repeating the export with the verified 3.37 MB controller cache took 6.54 seconds. These are authoring times.
