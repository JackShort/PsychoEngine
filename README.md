# PsychoEngine

[Install and connect an agent](docs/install.md) · [Local release procedure](docs/distribution.md) · [Plugin registry](PLUGINS.md)

Build a game with Psychoscript, run it headlessly, play the same fixed-tick world in a WebGPU browser, or direct an offline film. A Rust host validates project edits, compiles rules and cooks assets. A WebAssembly player runs simulation, UI, animation and rendering. Authoring uses the CLI, MCP and Psychoscript. No visual editor, cloud service or language model is needed to run an exported single-player game.

See the [verification records](docs/evidence/) for measured results and the checks completed on each build.

This is the development repository. Start with `./scripts/build.sh` and `./pe doctor`. A new `blank` project works without marketplace downloads. The five example projects include their Psychoscript, scenes, UI and asset metadata. Licensed source files, cooked derivatives, sessions and standalone game builds are kept separately. See [Fab acquisition](docs/fab.md) before downloading assets.

The [plugin registry](PLUGINS.md) lives in the same repository. [Browse the generated catalog](CATALOG.md), then use the [public package commands](docs/plugin-packages.md) from a development project. Each plugin has its own version, release archive and explicit permissions.

## Play locally

If you have the separately built reference collection, use a terminal for the local game server. Open [the collection](http://127.0.0.1:4179/) in a WebGPU-capable browser. Use Ctrl+C to stop the server.

```sh
./pe verify ../outputs/play193
./pe serve ../outputs/play193 --port 4179
```

| Game | Play | Project program |
|---|---|---|
| [Four Banners](http://127.0.0.1:4179/games/four-banners/) | Select a side, then a company and a point on the ground. F follows and V returns to the valley. | [Battle](examples/programs/four-banners.psy) |
| [Periastron](http://127.0.0.1:4179/games/periastron/) | Fly with WASD, track with F, fire with Space and boost with Shift. | [Flight](examples/programs/periastron.psy) |
| [After Hours](http://127.0.0.1:4179/games/after-hours/) | Move with WASD. Hold Space or the mouse button and release in the green zone. | [Court](examples/programs/after-hours.psy) |
| [Witchlight](http://127.0.0.1:4179/games/witchlight/) | Walk with WASD, drag to look, run with Shift and hold Space at shrines. | [Adventure](examples/programs/witchlight.psy) |
| [Low Signal](http://127.0.0.1:4179/games/low-signal/) | Move with WASD, drag to look, use E at switches, Space for a brighter beam and Shift for quieter steps. | [Pursuit](examples/programs/low-signal.psy) |

`./pe serve` also accepts an individual player directory. It verifies the package and listens on loopback. A player can run on an ordinary static server with WebAssembly and JavaScript MIME types and a secure context. Preserve paths and precompressed file encodings. Long-lived HTTP caching applies only to build-specific files. Keep projects, source assets, receipts and development services private.

## Build from source

The local checkout has a launcher, `./pe`. `scripts/with-env` adapts paths to the checkout and any existing toolchain cache without installing global software. To rebuild you need Cargo and Rust with the `wasm32-unknown-unknown` target, the matching `wasm-bindgen-cli`, and a C/C++ compiler. The local build uses Rust 1.99.1 and wasm-bindgen 0.2.130. The lockfile pins Psychoscript 0.10.0. Node and Playwright drive browser work. Python 3 runs the build environment helper and example clients. The delivered player uses none of these developer tools. Film encoding additionally uses FFmpeg.

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked wasm-bindgen-cli --version 0.2.130
./scripts/build.sh
./pe --version
```

Use an existing Playwright package via `NODE_LIB` set to its containing `node_modules` directory, or install the pinned development package in `package.json`. Set `CHROMIUM` to an installed Chromium executable if needed. The local probes use Node 24.24, Playwright 1.62.1 and Python 3.9.6. The launcher selects the available local browser with normal GPU settings. Hardware WebGPU requires a compatible browser, operating system and adapter. CPU checks alone cannot verify the image or frame time.

## Make a game

Run this in a fresh output directory. [Echo](tests/fixtures/echo.psy) creates a blank project, adds a reverse-time copy mechanic with two pressure plates, assembles its interface and plays its test routes on native and browser targets. Hold Space, walk right with D, stop on the far switch and release Space.

```sh
./scripts/with-env python3 scripts/author.py tests/fixtures/echo.psy --out target/my-echo --browser
./pe verify target/my-echo/echo/dist/web
./pe serve target/my-echo/echo/dist/web --port 4180
```

The project lives in `target/my-echo/echo`. Its `author.json` receipt in the parent folder identifies the session, revision, build, export path, input hashes, computed checks and evidence. Use `ENGINE_STATE="$PWD/target/my-echo/state"` when continuing that temporary session. Omit `--browser` for native routes alone. Use `--preview` to keep the result in the project build store. For an on-disk project run `./pe dev.route PROJECT --route NAME`, `./pe cook PROJECT --output dist/core` or `./pe export PROJECT --output dist/web`.

To start at the lower-level protocol, discover a recipe and create a session.

```sh
./pe guide
./pe search "trigger a door"
./pe describe scene.patch
./pe project.create --path "$PWD/target/passage" --id passage --template blank --key create-passage
./pe session.open --project "$PWD/target/passage" --key open-passage
./pe session.list
```

Pass the returned ID as `--session ID`. Read `session.attach` for the current revision. Use that revision as the base for a change. Give each mutation a fresh request key and reuse it only for an identical retry. An authored `script.run` function body receives `ctx.revision`, `ctx.input` and `ctx.task`. Use `await call(name, args)` for public operations. Each successful mutation has its own receipt and transaction. Save through `workspace.sync` to update project files.

```js
const r = await call("scene.query", {component:"Light", limit:4})
return {revision:ctx.revision, lights:r}
```

## Connect an agent

Use `/absolute/path/to/engine/engine` as the stdio server command and `["mcp"]` as its arguments. The default catalog supplies basic discovery and a generic call operation. Select domains with `--tools geometry,ui` or change a session's selection through `toolset.list`, `toolset.load`, `toolset.unload` and `toolset.refresh`. `sdk.types` generates declarations. Use `--direct` for the full operation catalog. Keep schemas for code mode. `--no-output-schema` reduces the direct tool catalog. An optional `--session ID` binds a session. Reconnect to existing sessions with `session.list` and `session.attach`.

The local operating-system account is the service boundary. Limit access with `--root` and `--grants`. Read, stage, commit, execute and acquire are separate. For a local daemon, give `./pe daemon --socket ABSOLUTE_PATH` an unused private socket path and add `--socket ABSOLUTE_PATH` to the client. Apply root and grant limits at the daemon. Acquisition is opt-in per session. A toolset selection never grants access.

For a live development browser use `runtime.open`, then discover it with `runtime.list`, attach read-only, inspect committed frames, subscribe, detach and reconnect. Read [live inspection](docs/live.md) before requesting controls. Privileged development attachment is separate from static delivery.

## Interfaces and evidence

| Topic | Guides |
|---|---|
| Gameplay | [SDK](docs/sdk.md) · [Shared rules](docs/libraries.md) · [NPC perception](docs/npc.md) · [Physics](docs/physics.md) · [Navigation](docs/navigation.md) · [Gameplay queries](docs/scene-queries.md) |
| Presentation | [Portable JSX UI](docs/portable-ui.md) · [Audio](docs/audio.md) · [2D rendering](docs/planar.md) · [2D physics](docs/physics-planar.md) |
| Extensions | [Pinned development SDK](../OuterEngineSDK/README.md) · [Packages](docs/plugin-packages.md) · [Simulation ABI](docs/simulation-extensions.md) · [GPU graph](docs/extension-gpu.md) · [Provider slots](docs/providers.md) · [Native host](docs/native-extensions.md) · [Isolated engine forks](docs/engine-forks.md) · [Zero-plugin proof](docs/base-game.md) |
| Worlds | [Geometry and splines](docs/geometry.md) · [Districts](docs/district.md) · [Levels](docs/levels.md) · [Streaming](docs/cells.md) · [Water](docs/water.md) · [Atmosphere](docs/atmosphere.md) |
| Assets | [Fab](docs/fab.md) · [Models](docs/models.md) · [Materials](docs/materials.md) · [Motion](docs/locomotion.md) · [Characters](docs/characters.md) · [Cloth](docs/cloth.md) · [Dependencies](docs/dependencies.md) |
| Rendering | [WebGPU](docs/graphics.md) · [Environment lighting](docs/environment.md) · [Local shadows](docs/local-shadows.md) · [Color and focus](docs/grading.md) · [Spatial diagnostics](docs/visual-diagnostics.md) · [Geometry streaming](docs/clustered-geometry.md) · [Measurements](docs/profiling.md) |
| Production | [Film](docs/cinema.md) · [Networking](docs/network.md) · [Local services](docs/network-services.md) · [Kits](docs/kits.md) · [Wasm plugins](docs/plugins.md) · [Delivery](docs/delivery.md) |

The [Fab inventory](../outputs/fab-provenance.md) records the licensed sources used in these local projects. An acquisition receipt applies to the named project. It does not travel with a copy of the source tree. No raw Fab catalog or downloadable source packs belong in an export. The five games also use engine-generated geometry, effects, layout, motion and behavior.

## Run checks

```sh
./scripts/with-env cargo test --locked --workspace --no-fail-fast
node --test tests/cadence.mjs tests/resolution.mjs tests/gi-cost.test.mjs tests/live-worker.test.mjs tests/arcade-unit.mjs tests/storage.mjs
python3 tests/reference.py
./scripts/with-env python3 tests/agent.py --socket --browser
./scripts/with-env python3 tests/sdk.py --folder target/sdk-validation
./scripts/with-env node tests/delivery.mjs ../outputs/play target/delivery-proof
```

Use new output directories for independent runs. The default Rust suite excludes a slow, optional faction distribution sweep. Inspect [raw performance measurements](docs/profiling.md) separately with a quiet machine and record the browser and adapter. Development measurements and offline film timings describe different workloads.
