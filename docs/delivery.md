# Deliver a web player

A static export is a self-contained game directory. The entry point is `index.html`. `manifest.json` identifies a versioned `app-BUILD/` directory with the Wasm player, scripts, interface, world, compiled scripts, scene pages and prepared assets. Standalone games have no path to the authoring service. Networked players are an explicit separate [export](network.md).

Choose an unused location beneath the project's `dist/`. In an agent session call `build.create`, wait for a successful `job.wait`, check `build.verify` and call `export.web` with that build ID. The [example authoring client](../scripts/author.py) does this with `--browser` and retains an `author.json` receipt after each stage. A preview is deliberately distinguishable from an exported player. When the interface would [lose text](portable-ui.md#text-lost-to-full-pages), the build still succeeds and `result.warnings` says which screens and why.

```sh
./pe verify /absolute/path/to/game/dist/web
./pe serve /absolute/path/to/game/dist/web --port 4178
```

An export prepares its files in a folder named `cook-<process>-<time>` in the system's temporary directory and removes it at the end. If the engine is killed before that, the next export removes the folder. It leaves the folders of engines that still run.

Use an HTTP server on loopback, or HTTPS when hosting elsewhere. Ordinary file URLs cannot supply the worker and module environment. Put the root at a URL ending in a slash. A plain static host can deliver the uncompressed paths. To use precompressed copies on a host with content negotiation, preserve the original content types, serve `.gz` with `Content-Encoding: gzip` and `.br` with `Content-Encoding: br`, and vary responses by `Accept-Encoding`. Use `application/wasm` for Wasm and `text/javascript` for modules. Allow caching for versioned application paths. Revalidate the top-level index and manifest.

For a static host that limits the size of a file, choose a [delivery profile](#file-limits-and-hosted-verification). Cloudflare's free plan allows 25 MiB: use `--profile static-25mib`.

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

Lists stop at 32 rows, `shared` names at most 8 models per layer, and `omitted`, `omittedModels` and `omittedShared` count the rest. The report runs the same preparation and pooling as export, so it takes a few seconds on a large project.

An export over either limit fails with the five largest contributors in the message.

## File limits and hosted verification

Choose a limit for the size of a file with `deliveryProfile` in `export.web` or `--profile` on the CLI. The default `portable` has none. `static-10mib` and `static-25mib` allow 10 and 25 MiB. A custom `maxFileBytes` can lower a named limit.

With a limit the export decides for every file how it goes out:

* **Compressed only.** Static hosts compress text and send everything else as it is. The `static` profiles therefore write models, programs, interfaces, skies, materials and scene data as a `.br` stream alone where that saves at least an eighth. The page unpacks them itself, whatever headers the host sends. `compressedOnly` does the same without a limit. Text over the limit goes out this way too, because no host compresses the pieces of a file.
* **In pieces.** A file that is still over the limit lies on the host as `<name>.0`, `<name>.1` and so on. The page loads the pieces side by side and joins them. The manifest names their size as `piece`, and the length and SHA-256 there are those of the whole file, so a missing or damaged piece is noticed like any damaged file. A stream can have up to 1,000 pieces.

The page itself, its modules, styles, fonts and pictures cannot be split, because the browser loads those. One of them over the limit fails the export with its path and size.

```sh
./pe export ./game --output dist/site --profile static-25mib
./pe verify ./game/dist/site
# After preparing the static copy without negotiated gzip sidecars
./pe verify --hosted ./game/dist/site --profile static-25mib
```

Use the directory containing the player's `manifest.json`. The hosted check requires matching manifests, the HTML entry, declared originals and every declared Brotli stream. For `brotli.only` entries it requires only the stream and rejects an extra original or gzip copy. It verifies the decoded content and checks any remaining gzip sidecars. The report counts physical files and omitted gzip copies separately. Limits apply to the physical player files on disk. Check unrelated host assets, URL versioning and HTTP headers in the site's own build. Use the strict verifier for complete exports, collections and local serving.

Every file can be right and the game can still stop before its first picture. `./pe verify --play ./game/dist/site` checks the files, opens the export in a browser without a window, presses start and lets the game run for five seconds. It fails if the page reports an error, asks another server for something or the simulation stands still, and it says how long the first picture took. How fast the game runs decides nothing, use `profile.measure` for that. `--seconds 20` lets it run longer, `--start ID` names another start button than `begin`, and `--pictures DIR` keeps a picture of the menu and one of the running game.

See the [browser embedding SDK](embed.md) to mount the player inside a host page. To ship the same build as a desktop program instead, see the [native player](native-player.md).

## A loading page of your own

A browser shows a line of text and a bar until the first picture is there. To show something else, put it into a folder of the project and name that folder in the interface:

```json
{ "presentation": { "loading": "loading" } }
```

* `page.html` is what stands in the `#startup` element instead. Its first element holds the status text, which screen readers announce and which a slow connection changes. An `<i>` becomes the bar. `--done` on `#startup` goes from 0 to 1 for a bar of your own.
* `page.css` follows the style of the player. It is optional.
* Pictures (PNG, JPEG, WebP, AVIF, SVG) and fonts (WOFF2, TTF, OTF) in the folder go out with the build. Write `{{FILES}}/name.webp` in either text to use one.

The page comes before everything else, so keep it small. The folder can hold 16 MiB. A failure replaces the page with its message. Desktop programs have no such page and leave the folder out.

## The first picture in full detail

A game shows its first picture with coarse textures and distant models and replaces them as the detail arrives. The page learns which files the picture needs only once it has drawn one, and until then the connection lies idle for seconds. `--read-ahead` closes that gap:

```sh
./pe export ./game --output dist/site --read-ahead
```

It plays the finished export once in a browser without a window and names in the manifest, under `opening`, what the menu asked for (`view`) and what the first eight seconds of play added (`later`). The page then sets these files out while it still prepares the world, twelve at a time over HTTP/2 and two over HTTP/1. Every file is checked as always, one that is stored from an earlier visit is not sent again, and a file that the list lacks loads as before. Let the menu wait for the full picture with `presentation.startup.viewTimeoutMs`. Without a browser the export is made all the same and says in `warnings` that nothing is read ahead.

## Background jobs

The CLI and MCP server start workers for `script.submit`, `build.create` and film rendering. The submitting command may exit once it returns a job ID. Use `job.status` to observe progress without starting work. Use `job.wait` to wait for completion or resume an interrupted job in its original session. After a timeout, keep the same ID. Retrying the original request with its key is safe. A lease prevents a late worker from publishing over its replacement.

While a build runs, its `progress` says what it is at. `{"phase":"content"}` means that it prepares the content. `{"phase":"files","completed":3,"total":40}` means that three of the 40 files that have to be packed anew are done. The web player is the largest of them. After a new one, a busy computer can take several minutes. A preview or film that needs a build waits for it as long as a worker is at it, for up to an hour.

The detached job test starts a new CLI for each call. It requires completion before the first wait or retry. Library embedders use in-process threads by default and must keep their own host alive.

## Prepared player

A packaged installation supplies a verified compressed copy of the WebAssembly player. `pe cache warm` reports the current transfer policy, module and stream digests, sizes and origin. An installation hit avoids writing another copy to account state. A source build or an installation missing the matching record can prepare it in the controller cache. Both paths validate the decoded bytes against the current module. No project assets go into that record. The first-export test compares every file in two independent blank exports with and without the record.

## Incremental packaging

A queued `build.create` can reuse unchanged encoded payloads from the most recent sealed build of that project. The engine still checks asset permissions, cooks the current project, hashes its current data and verifies the final export. It checks the earlier manifest against its stored seal and requires the same wire format, logical path, source digest, size, media type and startup policy. It compares copied files to the sealed digests before installing them. Missing or corrupt copies fall back to normal encoding. Older exports remain readable and cannot supply unverified compressed content to this path.

The optimization applies to files at least 32 KiB in size. The copy may use filesystem cloning when available. An exported game stays independent of the original directory. Replacing or editing one copy leaves the others intact. Disk savings depend on the filesystem.

Inspect `job.wait` at `result.reuse`. The build ID under `source` names the prior manifest, `files` counts logical files, `inputBytes` counts matching uncompressed bytes and `outputBytes` includes the copies in each encoding. `failedCopies` counts fallback attempts after a match. The rebuild check compares two unchanged builds, a private scene change and a rebuild of the original revision. The [test of exports](../packages/engine/src/export_pack_tests.blood) also damages a stored file and checks recovery.

## Collect multiple independent exports

Use the same player binary and scripts for a collection. The optional [collection specification](../examples/collection.json) supplies title, category, control text and the name of an in-play screenshot for each game. Provide one `author.json` folder per project and its matching `-device` folder. A device test logs actual player actions and captures. A screenshot may be taken between two worker results, so the test records the tick and frame numbers on both sides of the screenshot. Use [live capture](live.md) when you need the GPU frame paired with one exact simulation observation.

```sh
./scripts/with-env python3 scripts/author.py examples/programs/periastron.venom \
  --session SESSION --out target/flight --browser
```

That example assumes a session on the local project with its licensed assets available. The program replaces the entities that its last run made, which have the tag `staged`, and leaves the rest of the project alone. For the complete collection, set the positional arguments to the five receipt directories in any order and run the following from the engine directory. Set `out` to an unused directory.

```sh
set -- target/four-banners12 target/periastron16 target/after-hours10 target/witchlight08 target/low-signal06
out="target/review-games"
python3 scripts/collection.py --spec examples/collection.json --out "$out" "$@"
./pe verify "$out"
./scripts/with-env node tests/e2e/delivery.mjs "$out" target/review-launch
python3 scripts/catalog.py --fab-only --out target/review-sources "$@"
```

For each player run `./scripts/with-env node tests/plugins/shipping.mjs "$out/games/ID" target/RECEIPT/shipping.json`. Then correlate all results.

```sh
python3 scripts/release.py --collection "$out" --browser target/review-launch/delivery.json \
  --provenance target/review-sources.json --out target/review-tests.json "$@"
```

The collection builder checks source build IDs, native and browser route verdicts, capture digests, recorded actions, engine manifests and compressed files. It copies only the current game's versioned paths. The launcher is a static page of links. Each game opens independently and uses its own portable interface. `pe verify` checks the collection index, covers, both manifests for each player, bytes, SHA-256 hashes and decompressed streams. It answers with the report of each game under `games[].player`, and takes `--hosted` with the limits of a host as for one game. Checksums detect mismatches. They do not establish the identity of a publisher.

The delivery test launches the actual CLI server, measures overflow at three viewport sizes, checks keyboard navigation and credits and starts each player. It checks that simulation advances and standalone pages and workers have no development hooks. The shipping check exercises missing resources, unavailable WebGPU, WebGPU device replacement, interrupted persistence, file recovery and incompatible recordings. `scripts/release.py` also compares the original sealed native and browser recordings, receipts, assertions and end states. Keep these private test files outside the public web directory.

## Test a change without editing the working checkout

The script for this example has since been removed. It created a private project branch at the supplied receipt, applied a patch, exported a new build and checked that the original revision stayed current. The example makes a very short match where all four rosters are still equal when time expires. Its result describes the fixture only. It never changes the normal time limit.

`REV` is the current revision, which `session.attach` returns as `revision`.

```sh
pe --session "$SID" scene.patch --base "$REV" --key short-match \
  --ops '[{"op":"game.set","field":"tickLimit","value":90}]'
```
