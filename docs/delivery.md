# Deliver a web player

A static export is a self-contained game directory. The entry point is `index.html`. `manifest.json` identifies a versioned `app-BUILD/` directory with the Wasm player, scripts, interface, world, compiled Psychoscript, scene pages and prepared assets. Standalone games have no path to the authoring service. Networked players are an explicit separate [export](network.md).

Choose an unused location beneath the project's `dist/`. In an agent session call `build.create`, wait for a successful `job.wait`, check `build.verify` and call `export.web` with that build ID. The [example authoring client](../scripts/author.py) does this with `--browser` and retains an `author.json` receipt after each stage. A preview is deliberately distinguishable from an exported player. When the interface would [lose text](portable-ui.md#text-lost-to-full-pages), the build still succeeds and `result.warnings` says which screens and why.

```sh
./engine verify /absolute/path/to/game/dist/web
./engine serve /absolute/path/to/game/dist/web --port 4178
```

An export prepares its files in a folder named `cook-<process>-<time>` in the system's temporary directory and removes it at the end. If the engine is killed before that, the next export removes the folder. It leaves the folders of engines that still run.

Use an HTTP server on loopback, or HTTPS when hosting elsewhere. Ordinary file URLs cannot supply the worker and module environment. Put the root at a URL ending in a slash. A plain static host can deliver the uncompressed paths. To use precompressed copies on a host with content negotiation, preserve the original content types, serve `.gz` with `Content-Encoding: gzip` and `.br` with `Content-Encoding: br`, and vary responses by `Accept-Encoding`. Use `application/wasm` for Wasm and `text/javascript` for modules. Allow caching for versioned application paths. Revalidate the top-level index and manifest.

For static hosts with a per-file size limit (such as Cloudflare Workers Static Assets at 25 MiB), pass `--max-file-bytes 26214400` or `--compressed-only` to `pe export` (or `maxFileBytes` / `compressedOnly` to `export.web`). Eligible binary assets (`.mesh`, `.act`, `.wasm`, `.pui`, `.sky`, `.mat`, `.psbc`, `scenery.json`, `levels.json` up to 64 MiB uncompressed) are written only as standalone `.br` payloads (`brotli.only: 1`, `brotli.direct: 1`), served as `application/octet-stream` without `Content-Encoding`, and decoded and SHA-256-verified in the browser worker via `transfer.mjs` even when the host negotiates `Content-Encoding: br` on other files.

## Check the asset and texture budget before a build

`build.plan` with `usage:true` reads the project and reports what its assets use, without building:

```sh
./pe build.plan --session s_… --usage
```

Part of the report for a game with 99 assets, with most rows left out:

```json
{"usage": {
  "source": {"bytes": 277242964, "limit": null, "over": 0, "assets": 99,
    "largest": [{"asset": "ground", "format": "model", "bytes": 18318204, "users": 1}],
    "omitted": {"count": 67, "bytes": 66214297}},
  "textures": {"limit": 2016, "stored": 315, "unique": 120, "free": 1896, "over": 0,
    "browser": {"limit": 256, "needs": 120},
    "surfaces": {"layers": 1, "assets": ["impact-chip"]},
    "models": [
      {"asset": "prowler", "layers": 8, "onlyHere": 8},
      {"asset": "infected-cairn", "layers": 8, "onlyHere": 6}],
    "omittedModels": {"count": 46, "layers": 124},
    "shared": [{"layer": "crt-bar/0", "copies": 14, "modelCount": 14, "models": ["crt-bar", "crt-bullet"]}],
    "omittedShared": 18}
}}
```

`usage.source` counts every asset in the project, used or not. `limit` is `game.budgets.assets.totalBytes`, or `null` when the project sets none. `users` is the number of places that refer to the asset; one with 0 can be removed.

`usage.textures` counts material layers. A build holds 2,016 unique ones. **WebGPU guarantees 256**. The browser player requests as many as the adapter supports, up to 2,016. It keeps that device across level changes and live edits. Each scene allocates only the layers it needs.

`browser.limit` is the portable baseline. `browser.needs` is the largest layer count required by any level. It can exceed `unique` because unused slots below the highest slot count too. A device with fewer layers than a scene needs cannot load it and reports `scene needs … material layers, device supports …`.

Three places warn when a scene exceeds the baseline, unless `game.budgets.target` is `"native"`: `webPortabilityWarnings` of `build.plan` with `usage:true`, and `warnings` of a finished build and of `export.web`. The first two name the models and surfaces with the most layers. The build still succeeds. Test the largest scene on each target device.

- `stored` counts each model's layers separately. `unique` is what remains once export has pooled identical layers, and is the number the limit applies to. `over` is the excess.
- Models are listed if a `Visual` in the scene uses them, as in export. `layers` is what the model stores and `onlyHere` how many of those no other model has. Models are sorted by `onlyHere`, since removing or merging those layers is what frees slots.
- `shared` lists the layers stored more than once, with the models that hold them. `layer` is the ID the layer gets in the exported `scenery.json`.
- `surfaces` are imported `surface` assets, which each hold a fixed slot.
- With [levels](levels.md) each level has slots of its own. The report covers the fullest level, names it in `level` and gives the totals of the others in `levels`.

Lists stop at 32 rows, `shared` names at most 8 models per layer, and `omitted`, `omittedModels` and `omittedShared` count the rest. The report runs the same preparation and pooling as export, so it takes a few seconds on a large project. Export can also place one derived [leaf cluster](foliage.md) layer in a slot that is still free. That layer is not in the count and does not exceed the limit.

An export over either limit fails with the five largest contributors in the message.

## File limits and hosted verification

Choose a per-file ceiling with `deliveryProfile` in `export.web` or `--profile` on the CLI. The default `portable` has no ceiling. `static-10mib` and `static-25mib` set limits of 10 and 25 MiB respectively. A custom `maxFileBytes` can lower a named limit. Use `compressedOnly` to prefer smaller standalone transfers even when the original fits. A file that cannot be delivered within the chosen limit fails the export with its path and size.

```sh
./pe export ./game --output dist/site --profile static-25mib
./pe verify ./game/dist/site
# After preparing the static copy without negotiated gzip sidecars
./pe verify --hosted ./game/dist/site --profile static-25mib
```

Use the directory containing the player's `manifest.json`. The hosted check requires matching manifests, the HTML entry, declared originals and every declared Brotli stream. For `brotli.only` entries it requires only the stream and rejects an extra original or gzip copy. It verifies the decoded content and checks any remaining gzip sidecars. The report counts physical files and omitted gzip copies separately. Limits apply to the physical player files on disk. Check unrelated host assets, URL versioning and HTTP headers in the site's own build. Use the strict verifier for complete exports, collections and local serving.

### What a returning visitor loads

Every build has a folder of its own, so after an update every address is new to the browser. The page therefore keeps the game's files by their contents, in the browser's Cache Storage. A visitor who comes back after an update loads the lists of the build and the files that changed. Sounds are not kept this way.

- Files are copied after the start, about 120 a second, from the browser's own cache. The first start waits for nothing. A host that sends `Cache-Control: no-store` is obeyed, and nothing is kept.
- Each file is checked against the build before it is used, and a damaged one is loaded again.
- After a start with a new build, files that it doesn't list are removed. The store takes at most a quarter of the space that the browser gives the site. The page never asks the visitor for more. A store of the same site that no game opened for 30 days is removed too.
- It needs HTTPS. On the computer's own addresses, such as `localhost`, nothing is kept, so previews and games in the editor leave nothing behind.
- Keep the address of the folder that holds `index.html` from one version to the next. The store belongs to it.
- A page that [embeds a game](embed.md) turns this off with `keep: false`.

Some hosts limit the number of files as well. Cloudflare allows 20,000 for a free site and 100,000 for a paid one. A city of 40 dense offices has 39,600 files with its compressed copies and 19,800 with `--compressed-only`.

See the [browser embedding SDK](embed.md) to mount the player inside a host page. To ship the same build as a desktop program instead, see the [native player](native-player.md).

## Background jobs

The CLI and MCP server start workers for `script.submit`, `build.create` and film rendering. The submitting command may exit once it returns a job ID. Use `job.status` to observe progress without starting work. Use `job.wait` to wait for completion or resume an interrupted job in its original session. After a timeout, keep the same ID. Retrying the original request with its key is safe. A lease prevents a late worker from publishing over its replacement.

While a build runs, its `progress` says what it is at. `{"phase":"content"}` means that it prepares the content. `{"phase":"files","completed":3,"total":40}` means that three of the 40 files that have to be packed anew are done. The web player is the largest of them. After a new one, a busy computer can take several minutes. A preview or film that needs a build waits for it as long as a worker is at it, for up to an hour.

The detached job test starts a new CLI for each call. It requires completion before the first wait or retry. Library embedders use in-process threads by default and must keep their own host alive.

## Prepared player

A packaged installation supplies a verified compressed copy of the WebAssembly player. `pe cache warm` reports the current transfer policy, module and stream digests, sizes and origin. An installation hit avoids writing another copy to account state. A source build or an installation missing the matching record can prepare it in the controller cache. Both paths validate the decoded bytes against the current module. No project assets go into that record. The first-export test compares every file in two independent blank exports with and without the record.

## Incremental packaging

A queued `build.create` can reuse unchanged encoded payloads from the most recent sealed build of that project. The engine still checks asset permissions, cooks the current project, hashes its current data and verifies the final export. It checks the earlier manifest against its stored seal and requires the same wire format, logical path, source digest, size, media type and startup policy. It compares copied files to the sealed digests before installing them. Missing or corrupt copies fall back to normal encoding. Older exports remain readable and cannot supply unverified compressed content to this path.

The optimization applies to files at least 32 KiB in size. The copy may use filesystem cloning when available. An exported game stays independent of the original directory. Replacing or editing one copy leaves the others intact. Disk savings depend on the filesystem.

Inspect `job.wait` at `result.reuse`. The build ID under `source` names the prior manifest, `files` counts logical files, `inputBytes` counts matching uncompressed bytes and `outputBytes` includes the copies in each encoding. `failedCopies` counts fallback attempts after a match. The rebuild check compares two unchanged builds, a private scene change and a rebuild of the original revision. The [native test](../crates/engine/src/pack_reuse.rs) also changes individual raw, gzip and Brotli bytes and checks recovery.

## Collect multiple independent exports

Use the same player binary and scripts for a collection. The optional [collection specification](../examples/collection.json) supplies title, category, control text and the name of an in-play screenshot for each game. Provide one `author.json` folder per project and its matching `-device` folder. A device test logs actual player actions and captures. A screenshot may be taken between two worker results, so the test records the tick and frame numbers on both sides of the screenshot. Use [live capture](live.md) when you need the GPU frame paired with one exact simulation observation.

```sh
./scripts/with-env python3 scripts/author.py examples/programs/periastron.psy \
  --session SESSION --out target/flight --browser
```

That example assumes a session on the local project with its licensed assets available. For the complete collection, set the positional arguments to the five receipt directories in any order and run the following from the engine directory. Set `out` to an unused directory.

```sh
set -- target/four-banners12 target/periastron16 target/after-hours10 target/witchlight08 target/low-signal06
out="target/review-games"
python3 scripts/collection.py --spec examples/collection.json --out "$out" "$@"
./engine verify "$out"
./scripts/with-env node tests/e2e/delivery.mjs "$out" target/review-launch
python3 scripts/catalog.py --fab-only --out target/review-sources "$@"
```

For each player run `./scripts/with-env node tests/plugins/shipping.mjs "$out/games/ID" target/RECEIPT/shipping.json`. Then correlate all results.

```sh
python3 scripts/release.py --collection "$out" --browser target/review-launch/delivery.json \
  --provenance target/review-sources.json --out target/review-tests.json "$@"
```

The collection builder checks source build IDs, native and browser route verdicts, capture digests, recorded actions, engine manifests and compressed files. It copies only the current game's versioned paths. The launcher is a static page of links. Each game opens independently and uses its own portable interface. `engine verify` checks the collection index, covers, both manifests for each player, bytes, SHA-256 hashes and decompressed streams. Checksums detect mismatches. They do not establish the identity of a publisher.

The delivery test launches the actual CLI server, measures overflow at three viewport sizes, checks keyboard navigation and credits and starts each player. It checks that simulation advances and standalone pages and workers have no development hooks. The shipping check exercises missing resources, unavailable WebGPU, WebGPU device replacement, interrupted persistence, file recovery and incompatible recordings. `scripts/release.py` also compares the original sealed native and browser recordings, receipts, assertions and end states. Keep these private test files outside the public web directory.

## Test a change without editing the working checkout

The script for this example has since been removed. It created a private project branch at the supplied receipt, applied a Psychoscript patch, exported a new build and checked that the original revision stayed current. The example makes a very short match where all four rosters are still equal when time expires. Its result describes the fixture only. It never changes the normal time limit.

```sh
  '[{"op":"game.set","field":"tickLimit","value":90}]'
```
