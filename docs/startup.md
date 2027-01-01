# Static player startup

The player, exported scripts and sealed content have the same interfaces across Standard and Compact. Measure the complete startup bundle with a cold browser and a shared network limit. A game that transfers less by omitting actors, lighting or controls fails this test.

## What ships

The v7 packer retains the original payloads, gzip and optional standard Brotli variants. The player module uses Brotli quality 11 with a 4 MiB window for modules at least 1 MiB in size. Startup geometry, actor and interface files from 128 KiB through 2 MiB retain quality 10 and the same window. Other eligible resources keep quality 8. A Brotli variant is published only when smaller than gzip. Serve each asset according to `Accept-Encoding` and include `Vary: Accept-Encoding`. Set the MIME type for Wasm to `application/wasm`. Changing the encoder changes the build identity.

Production `web` and `release` builds omit the optional WebAssembly `name` section. The development and verification profiles retain function names. The stripped module has a different hash. Pin its hash in the SDK, package, cache and game manifest. Keep existing releases and replay records attached to their original bytes. The symbols check uses the original linker output and matching bindgen version to recreate a private module with function names. It verifies that every other section, including all executable bytes, and the JavaScript bindings are identical. Keep the linker output or save this private copy before replacing your build.

`engine verify` checks the SHA-256 and exact length of the original and each published encoding, then verifies the decoded bytes. The v4, v5 and v6 generations still require their gzip digests. The verifier preserves the original v6 rules for explicit delivery and keeps each older build on its own manifest. Earlier exports without gzip pins are checked by decoding. Keep the original build manifest and seal if you need to verify a specific published revision.

New development kits and binary installers include one verified `target/client/player.transfer`. The packager encodes the final stripped module once and checks it through the native decoder. The file belongs to the installation. Games still ship the ordinary raw module and its web encodings, with no separate transfer record.

`pe cache warm` verifies the installation copy or prepares the controller cache on an unbundled build. It reports the selected source (`installation`, `controller` or `encoder`), sizes and hashes. It only uses the engine's generic player, never authored content. A different Wasm build, encoder generation, digest mismatch, symlink or invalid decoded bytes disqualifies an installation record. Games remain exportable when the seed is missing.

When no valid prepared copy exists, a clean export pays the full encoder cost. A controller with an existing private state directory keeps one replaceable `transfer-cache/player.bin` record. The record contains only the generic player. Each hit must match the encoder generation, source digest and stream digest and decompress to the identical input. A stale, damaged or unavailable cache falls back to normal encoding. Project-local sealed reuse still takes precedence for unchanged files.

## Gzip-only origins

If a static host lacks HTTP Brotli negotiation, expose the streams marked `brotli.direct: 1` at their literal `.br` paths. Set `Content-Type` to `application/octet-stream` and omit `Content-Encoding` for these copies. The built-in static server already does this. Continue to serve canonical paths with their original MIME types and gzip where available. A resource marked `brotli.only: 1` ships only as a sidecar.

[Optional 4096 sky detail](atmosphere.md#photographed-backgrounds) adds a separate deferred file. The player first draws the ordinary sky. The Standard stream waits for conventional and finer material transfers to drain before decoding that background. Compact skips it entirely.

The packer considers modules, geometry, scene descriptions, level indexes, scripts, actors, interfaces, skies and materials from 32 KiB through 512 MiB for standalone delivery. An explicit copy must save at least 8 KiB over gzip. For files up to 2 MiB that save at least 32 KiB over an uncompressed response, the minimum saving over gzip is 1 KiB. These streams may reference the standard Brotli dictionary.

The worker checks the encoded length and SHA-256 before decoding. It checks the decoded length and SHA-256 before handing the result to the player. An optional sidecar can fall back to the canonical URL on a missing, denied or unsupported response. Compressed-only resources require a usable sidecar. A repeated integrity failure blocks startup.

### Distribution

`scripts/wasm.sh web` builds an import-free Venom decoder at `target/client/transfer.wasm`. Install it beside `player.js` and `player_bg.wasm`. The browser binding in `web/transfer.mjs` checks the compiled interface and uses the decoder in an isolated memory. The exporter verifies the helper, records its size and SHA-256, and always includes its ordinary URL so a static host can serve it before any decoder is available. A custom client can use the standard helper from `target/client` when it has no copy. The [release inventory](release-licenses.md) records the decoder and its license.

The browser loads the decoder on demand. It can decode the player before compiling that player, including on hosts without shared memory. Each input and output is capped at 512 MiB. The adapter transfers the result through a 256 KiB window and releases Wasm arenas above 32 MiB after use. Desktop uses the same decoder with a 4 GiB output ceiling and verifies both representations. These limits apply per file.

### Measuring transfer

Read all three totals on a static export. Each counts the entry, one manifest and every startup file, including the helper even when unused.

| Field | Deployment |
| --- | --- |
| `initialTransferBytes` | Native HTTP Brotli where smaller, otherwise gzip |
| `initialDirectBytes` | Marked binary copies served directly, remaining resources over gzip |
| `initialGzipBytes` | Canonical URLs over gzip only, with no explicit copies |

The [profiler](profiling.md) charges each observed startup representation at its response size. A separate delivery test lists direct copies, checks both decoders, reconciles the actual responses and compares an independent `delivery.declared` calculation with the measured wire cost. Interpret `initialDirectBytes` only where the explicit response paths are available. A retry or a server without those paths can exceed that forecast.

An export also says whether `initialTransferBytes` meets the Standard budget of 8,000,000 bytes (`standardTarget`) and the Compact one of 6,000,000 (`compactTarget`). The full player alone takes 6.0 MB of that. A game that should meet the Compact budget needs a player of its own with only the plugins it uses, from `pe build --custom PROJECT --target web`: without any plugin that player takes 4.5 MB. The profile `web` in `Cargo.toml` builds the player for size, except for the code that runs in every frame, and custom players take that profile over. They build the plugins from `--add-plugin` for speed too.

## Browser handoff

* The HTML module preload hints let the browser fetch the shell's static imports alongside its entry point. The worker starts the required world response, bindings and manifest together. It uses the observed encodings of known assets to retain native streaming compilation where supported. On an explicit transfer it can overlap decoder work and compilation with the final coarse texture download. The selected manifest, length and content digest must all match before the worker uses the module. A failed fetch or integrity mismatch retries once with a clean cache. A host without streaming MIME support can compile the verified bytes.
* Portable games load their complete simulation, coarse geometry and materials, roster, selected sky, interface and controls before the first interactive frame. Close-up pages, texture mips and local sound files begin streaming as the opening controls become usable. Level transitions keep their established stream and cancellation behavior.
* Where a silent Web Audio context is supported, the browser prepares it with `sinkId: {type: 'none'}` in parallel with renderer creation. It stays disconnected from the mixer until activation. The first keyboard, pointer or accessibility action selects only the default output. No audio input, device enumeration, system volume adjustment or device selection dialog is needed. An unsupported or denied silent context falls back to opening ordinary audio at the user's gesture. A muted game stays muted.

## Shader programs

A browser and a driver read a whole shader module for every program made from it. The engine's texts are linked from shared files, so each module used to bring all lighting along, also for a surface that takes no light. The device (`packages/pe-gpu-abi/src/programs.blood`) now keeps the declarations of all texts once and writes a module per entry point:

* It holds what the entry point reaches, without comments.
* Branches that hang on a constant of the pipeline are decided first, so a program for unlit smoke has no lighting in it. A condition that calls something that writes stays where it is.
* A pipeline that takes its layout from the shader keeps every binding of the undecided program.
* Programs with the same text share a module.

The renderer asks for the programs of the ground and its props only when the scene has some. Lighting the ground takes a program as long as the one for all models. In a scene made of models alone, the four programs took 6.9 s to compile in Chromium 151 on Direct3D 12 and nothing drew with them.

The device makes no module before a pipeline needs one, so a mistake in a function that no entry point reaches goes unnoticed. `GpuDevice.create_whole_module` hands a text over as it is, and `GpuDevice.whole_programs = true` does so for all texts that follow. A text that the reader does not understand goes to the card whole, and so does one with two declarations of the same name or with an unknown entry point. The card then reports the mistake.

The opening of a match with 210 pipelines from 69 texts, made in Chrome 159 on an M3 Max with a warm cache:

| | Characters | All pipelines ready |
|---|---:|---:|
| Whole texts | 10.2 million | 3.6 s |
| One module per entry point, branches decided | 7.4 million | 1.15 s |

Reading all texts takes the device about 30 ms, and writing the modules 10 ms, both measured natively.

## Reproduction

Use a fresh output directory for each benchmark trial. A trial reads a project and session from an `author.json` receipt. Use the same controller state and current host. The benchmark records the pinned build, transfer counts, startup timestamps, camera and input workload, roster and pacing samples.

```sh
python3 scripts/benchmark.py target/receipt --out target/cold --cold 5 --warm 0
```

The linked actor test runs the published player from the encoded bytes, compares ordinary and compressed-only desktop playback with the browser module, and checks that a damaged world fails to open. With `--browser`, Chromium starts the game twice under a policy that permits WebAssembly compilation and blocks evaluation of script strings. One host negotiates HTTP Brotli. The other serves direct copies alongside gzip. The test checks the request count and response encoding for the player, interface and scenery.

`wire` counts every declared startup item, including the entry and the manifest, using the delivered representations. It also reserves the estimated response size of declared helpers missing at the first frame. `delivery.declared` independently totals all published startup responses for the tested host. `observedBytes` counts HTTP response body bytes sent by the local link by the first interactive frame. Those totals can differ when the manifest conservatively counts an optional helper or if deferred loads begin behind the loading overlay. `firstMs` includes the first accepted gameplay action. Retain both byte counts and both the first interactive frame and first accepted action times.

The short cold route evaluates startup. Full G7 qualification additionally requires five warm 60-second routes and matched indirect-light measurements per qualified browser and device. Diagnostic traces never substitute for those measurements.

For a controlled release comparison, use the matching toolchain and a fresh private output directory. The old and new exports should use identical project inputs and source gameplay. Each browser command opens a separate cold test.

```sh
scripts/wasm.sh web
node --test tests/unit/startup-transfer.test.mjs tests/unit/compressed-only-runtime.test.mjs
scripts/with-env python3 -B tests/e2e/linked_actors.py --browser
```

## Four Banners transfer comparison

Both sealed exports contain the same raw gameplay, geometry, actors, materials, interface and audio files. The browser shell, worker and compiled player changed. Both preserve 200 people, 40 horses, eight siege groups and 24 formations.

| Export | Wasm original | Wasm Brotli | Startup Brotli + gzip | Startup gzip only |
| --- | ---: | ---: | ---: | ---: |
| v4 · `8ee18fa9dfe924fe7ce8` | 18,309,172 | 3,739,282 | 5,869,661 | 7,535,060 |
| v5 · `4a612982aed1342efa11` | 18,334,677 | 3,372,492 | 5,434,739 | 7,544,262 |

These totals are bytes. Brotli support is necessary for this game to fit the Compact 6,000,000-byte transfer budget on these builds. The gzip fallback is independently verified and exceeds that particular budget. The new preferred startup bundle saves 434,922 bytes despite growth of the compiled player.

## Cold measurements

Tests used a local Apple M2 Max, Metal and Chromium 147.0.7727.15. The earlier trial had two exploratory runs per profile. The v5 trial used five fresh browsers per profile during a reserved GPU interval on AC power. Thermal telemetry was unavailable. The trials have different sample sizes and renderer revisions.

| Export and profile | Median observed bytes | Median first interactive frame | Median input handling | Median first accepted input | Slowest acceptance |
| --- | ---: | ---: | ---: | ---: | ---: |
| v4 Standard | 7,322,636 | 3,739 ms | 300 ms | 4,052 ms | 4,171 ms |
| v4 Compact | 6,282,252 | 6,207 ms | 229 ms | 6,447 ms | 6,527 ms |
| v5 Standard | 5,429,538 | 3,207 ms | 63 ms | 3,279 ms | 3,338 ms |
| v5 Compact | 5,429,538 | 5,616 ms | 64 ms | 5,687 ms | 5,709 ms |

All ten v5 runs passed startup, roster and simulation progress checks. The three-second active windows still show pacing misses. Standard p95 ranged from 18.05 to 18.32 ms and GPU p95 exceeded 12 ms in two runs. Compact had one interval over 50 ms in two runs. Neither profile recorded an interval over 100 ms. These results cover startup on this machine only.

### Verification details

* A release 169 cold repeat checked Four Banners build `2367a63609cb8729760c` in ten fresh browsers. Both profiles used 5,457,892 declared bytes and 5,452,691 observed bytes. Median first accepted input was 3,349 ms on Standard and 5,730 ms on Compact. All ten startup checks passed. The three-second active sample still had one interval over 50 ms on Standard and two on Compact across the five trials per profile. There were no intervals over 100 ms. This exploratory run permits concurrent host activity and does not qualify warm frame pacing.

* The original and updated Compact traces show the first deferred resource moving from 407 ms before menu readiness to 45 ms after it. The pointer-to-start command interval fell from 174 to 30 ms in those two diagnostic runs. The Standard trace shows one player request and a 31 ms pointer-to-command interval.
* Six browser loader checks exercise permanent rejection, clean-cache recovery and audio fallbacks. The Witchlight shipping test also covers an unavailable GPU, lost device, unavailable storage and save import in an independently authored game.
* A cache audit verified both older and current seals with the same host. Two independent full exports of the unchanged project produced build `4a612982aed1342efa11` and identical manifest hashes. On this machine the first export took 19.22 seconds, including a new player encode. Repeating the export with the verified 3.37 MB controller cache took 6.54 seconds. These are authoring times.
