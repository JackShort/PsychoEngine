![Psycho Engine etched into frosted glass beside a flaming skull](docs/assets/psycho-engine-banner.png)

# Psycho Engine

An agent-first engine for **games, real-time simulation, and film**. Agents write [Psychoscript](https://github.com/anomalyco/psychoscript). Psycho Engine builds, simulates, and renders the rest.

[Try the interactive bunker demo at psychoengine.ai](https://psychoengine.ai/) or [explore the source and run it locally](landing/bunker/).

### Engine Trailer — rendered in-engine

[![Psycho Engine Trailer](https://img.youtube.com/vi/1MDqYNEf3Xg/maxresdefault.jpg)](https://youtu.be/1MDqYNEf3Xg)

No visual editor, no cloud service, no arbitrary host code: agents get a confined language, transactional revisions, warm WebGPU previews, and one deterministic 60 Hz 3D world with three outputs:

- **Play it** — real-time WebGPU games exported as standalone static browser builds (interpolated up to 120 FPS; no backend or LLM required).
- **Simulate it** — faster-than-real-time headless physics, counterfactual forks (`run.fork`, `run.intervene`), and telemetry sweeps (`run.measure`).
- **Film it** — 24 FPS multi-shot virtual production with lens/DoF/shutter control, shot lighting, actor direction, and linear OpenEXR + stereo WAV masters.

Runs on Linux x86_64, macOS (Apple silicon and Intel), and Windows x64.

[Live runtime inspection](docs/live.md): discover running development worlds, attach read-only, stream committed frames and inputs, and sample HDR buffers. Also in this repo: the [plugin guide](PLUGINS.md).

Psycho Engine and its first-party plugins are available under the [MIT license](LICENSE). Copyright (c) 2026 John Osman-Short. Third-party code, fonts and other assets keep their own terms. See the [software notices](licenses/README.md) for what to retain when distributing an engine build, plugin or game.

## Install

Linux / macOS:

```sh
curl -fsSL https://github.com/JackShort/PsychoEngine/releases/latest/download/install.sh -o install.sh
sh install.sh
```

Windows x64 (PowerShell):

```powershell
Invoke-WebRequest -UseBasicParsing https://github.com/JackShort/PsychoEngine/releases/latest/download/install.ps1 -OutFile install.ps1
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

In a sandbox where the default state directory isn't writable, run `pe` with `ENGINE_STATE=/tmp/psychoengine`.

See [install and version management](docs/install.md) for version pinning (`pe pin`), rollbacks (`pe rollback`), and offline installs, or [build from source](#build-from-source) when running from a checkout (`./pe`).

## Set up your agent

Paste this to your agent:

```text
Set up Psycho Engine, an agent-first Rust and WebGPU engine for games, simulation, and film
(https://github.com/JackShort/PsychoEngine):
1. Install it:
   Linux/macOS:
     curl -fsSL https://github.com/JackShort/PsychoEngine/releases/latest/download/install.sh -o install.sh && sh install.sh
   Windows (PowerShell):
     Invoke-WebRequest -UseBasicParsing https://github.com/JackShort/PsychoEngine/releases/latest/download/install.ps1 -OutFile install.ps1; powershell -ExecutionPolicy Bypass -File .\install.ps1
   From a source checkout, run `./scripts/build.sh` and use `./pe` instead of `pe`.
2. Add the skill: run `pe skill` and copy the returned `path` directory into
   your skills folder as `psychoengine`. Check that "psychoengine" is listed.
   If it's missing, refresh the skill list or ask the user to do so.
3. Connect it: use the `pe` CLI, or add the stdio MCP server "psychoengine":
   {"mcpServers":{"psychoengine":{"command":"pe","args":["mcp"]}}}
   Point `command` to the full path to `pe` if the host does not inherit PATH.
   For OpenCode, use this global mcp.servers.psychoengine entry to share one
   process across folders with independent sessions:
   {"type":"local","command":["pe","mcp"],"cwd":"~","pool":true}
   Pass `--session <id>` to bind one session, or leave it unbound and pass
   `session` on every project call.
   Default MCP exposes core discovery (`guide`, `search`, `describe`), session
   tools (`session_open`, `session_list`, `session_attach`), `script_run`, and
   the generic `call` tool (`{"name":"...","session":"...","args":{...}}`).
   Create a project with `call({name:"project.create", args:{path, template:"blank", requestKey}})`
   using an absolute path, then open a private branch with
   `session_open({project, requestKey})`.
   Reconnect across restarts with `session_list({})` and
   `session_attach({session})` — never by reopening. Set a unique `requestKey`
   on every write and reuse it only for an identical retry.
   Load domain schemas on demand with `toolset.list` and `toolset.load`, or
   start MCP with `--tools geometry,ui` or `--direct`. For direct tools,
   `--no-output-schema` reduces catalog size; keep output schemas for code mode.
   Merge private branches (`branch.merge`) and write to disk (`workspace.sync`)
   before exporting, or build and export a session directly (`build.create`,
   `job.wait`, `export.web`). Close only your own session with `session.close`.
   The server also offers MCP resources (`psychoengine://…` for guides, the
   project summary, scripts, artifacts and runs) and prompts, under the same
   grants as the tools. See [MCP resources and prompts](docs/mcp-resources.md).
4. Check it: run `pe doctor` and `pe version` (standard `render.capture`,
   `render.sweep`, and `view.diagnose` run natively on the warm headless GPU
   worker with zero browser download; run `pe browser status` / `pe browser install`
   only when you need explicit browser parity, live browser sessions, or film).
5. Learn it from the tool: `pe guide psychoengine`, `pe guide terrain`, `pe guide`,
   `pe --help`, `pe search "<query>"`, `pe describe <command>`. Over MCP, call
   `guide` with a topic (e.g. `{"topic":"preview"}`, `{"topic":"terrain"}`,
   `{"topic":"gameplay"}`, `{"topic":"directing"}`), `search`, or `describe`.
```

## Authoring and rendering

A Rust host validates project edits, tracks transactional revisions on private session branches, compiles rules, and cooks assets. A WebAssembly player runs deterministic 60 Hz simulation (interpolated up to 120 FPS on screen), portable JSX UI, animation, audio, and WebGPU rendering. The same core runs faster-than-real-time headless routes and experiments (`run.step`, `run.fork`, `run.intervene`, `run.measure`), warm agent previews, live development inspection, and standalone static browser exports. No visual editor, cloud service, or language model is needed to run an exported game or simulation.

Every mutation checks its base revision and requires a fresh `requestKey` (reuse a key only for an identical retry). Private branches isolate concurrent writers; `branch.merge` promotes changes to `main` and `workspace.sync` writes checked files to disk.

### Review an edit in one script

Put scene edits, camera captures, visual diffs, and rollbacks in a single `.psy` Psychoscript body and run it with `pe --session "$SID" script.run light.psy --key light-1`:

```js
const {scene, render} = studio()
const shot = {camera: "camera", tick: 160, resolution: [960, 540]}
const before = await render.capture(shot)
await scene.update([{op: "game.set", field: "environment.sunStrength", value: 4.7}])
const after = await render.capture(shot)
const diff = await render.compare(before, after)
await scene.undo()
return {diff, revision: scene.snapshot()}
```

By default (`backend: "auto"`), captures run natively on a warm headless `psychoengine-player` GPU worker (Metal/Vulkan/D3D12) using lightweight revision staging (skipping full Wasm/Brotli sealing) and tiered in-place GPU hot-reloads across scripts, lighting, materials, models, and scenes—with zero Chromium download required. Pass `backend: "browser"` (or pin a `build` ID) when checking browser parity. Idle preview workers expire after three minutes, or release early with `render.close`. CLI results list PNG paths in `previews`; MCP attaches up to four inline JPEG thumbnails (plus inline PNGs for `terrain.inspect` topographic maps).

Interactive `script.run` defaults to 10M steps and 64 MiB heap (up to 20M / 128 MiB). Use `script.submit` with `await checkpoint(pct, cursor)` for long generators (up to 500M steps / 512 MiB), then track or stop work with `job.status`, `job.wait`, and `job.cancel`. See [preview and authoring jobs](.agents/skills/psychoengine/references/preview.md).

### Make and export a game

Run [Echo](tests/fixtures/echo.psy) in a fresh directory to exercise the full pipeline — creating a blank project, adding a reverse-time copy mechanic with two pressure plates, assembling portable UI, playing native and browser test routes, and exporting a verified web player (hold Space, walk right with D, stop on the far switch, release Space):

```sh
./scripts/with-env python3 scripts/author.py tests/fixtures/echo.psy --out target/my-echo --browser
./pe verify target/my-echo/echo/dist/web
./pe serve target/my-echo/echo/dist/web --port 4181
```

`target/my-echo/author.json` records the session, revision, build, export path, input hashes, and checks with their results. Pass `ENGINE_STATE="$PWD/target/my-echo/state"` to continue that session, omit `--browser` for native routes alone, or pass `--preview` to keep builds in the project store.

To defer browser testing, omit `--browser`, then run `./scripts/with-env python3 scripts/replay-routes.py --engine target/release/engine target/my-echo` with the original session and build. The script verifies both copies of the build, compares recorded commands, checks and final digests, and updates `author.json` only after every route agrees. Repeat the command to check the recorded results again without replaying completed routes.

For direct CLI authoring:

```sh
pe guide
pe search "trigger a door"
pe describe scene.patch
pe project.create --path "$PWD/passage" --id passage --template blank --key create-passage
pe session.open --project "$PWD/passage" --key open-passage
# Set SID from the returned session field.
pe --session "$SID" session.attach
pe --session "$SID" script.run build.psy --key first-pass
pe --session "$SID" build.create --key build-passage
# Set JOB from the returned id field.
pe --session "$SID" job.wait "$JOB"
pe --session "$SID" export.web dist/web --key export-passage
pe verify "$PWD/passage/dist/web"
pe serve "$PWD/passage/dist/web" --port 4180
```

Inside any `script.run` body, `ctx.revision`, `ctx.input`, and `ctx.task` are available alongside `await call(name, args)` for public operations:

```js
const r = await call("scene.query", {component: "Light", limit: 4})
return {revision: ctx.revision, lights: r}
```

For on-disk projects you can also run `pe dev.route PROJECT --route NAME`, `pe cook PROJECT --output dist/core`, or `pe export PROJECT --output dist/web`. An exported player runs on any static host with WebAssembly and JavaScript MIME types in a secure context; preserve paths and precompressed encodings, cache only build-specific files long-term, and keep projects, source assets, receipts, and dev services private. To ship a desktop program instead of a page, build the player once with `scripts/native.sh` and run `pe export PROJECT --target native --output dist/native`, or call `export.native` in a session. A Mac can also export for Windows: build with `scripts/native.sh --target windows-x64` and export with `--target windows-x64`. See the [native player](docs/native-player.md).

### Direct offline film

Use `studio().film` in Psychoscript (or `film.direct` and `sequence.*` over CLI/MCP) to direct deterministic stills, multi-shot cuts, and encoded movies directly from any scene or recorded gameplay take:

```js
const {film} = studio()
const shot = film.shot({camera: "camera", tick: 160, duration: 3, aperture: 2.8, focus: 8})
const proof = await shot.preview()
const still = await shot.still({quality: "master", resolution: "1080p"})
return {plan: proof.plan, still}
```

Sequences support 36 mm lens and crop settings, keyframed camera rails, speed ramps, dissolves, 180° shutter multi-sample motion blur, multi-subject [focus solving](docs/cinema-focus.md), overhead [horizon stabilization](docs/cinema-motion.md), per-shot [key/rim/fill lighting](docs/cinema-lighting.md), and layered [actor poses, IK, and camera clearance](docs/cinema-actors.md) — without changing the recorded physics or continuity.

`estimate` benchmarks cost before rendering, `preview` generates labeled contact sheets, `film.diff` reports changed frames before re-rendering, and `promote` pins the approved revision, build, replay, and clock for final delivery in linear OpenEXR (beauty + separate passes), PNG, WebM, or MP4 (AVFoundation on macOS or FFmpeg) with stereo PCM16 WAV audio. Interrupted jobs resume with `film.resume`, and `film.replay` cryptographically verifies every rendered tick against the simulation ledger. See [cinematic direction](.agents/skills/psychoengine/references/directing.md) and [film reference](docs/cinema.md).

### Live inspection, browser runtime, and local daemon

`runtime.open` launches a sealed build in a local development browser with an in-memory observer (no inspection hooks enter static exports). Discover instances with `runtime.list`, attach read-only with `runtime.attach` (control input requires explicit `controls: true` and an `execute` grant), stream committed frames, events, and inputs with `runtime.subscribe` and `runtime.poll`, and sample scene-linear HDR buffers before tonemapping. See [live inspection](docs/live.md).

Standard authoring captures (`render.capture`, `render.sweep`, and `view.diagnose`) run natively on the bundled headless `psychoengine-player` GPU worker with no browser downloads. Browser tooling (Node, Playwright Core, and Chrome for Testing) is provisioned on demand only for explicit browser parity checks (`backend: "browser"`), live browser development sessions, or browser film verification—project creation, headless routes, native captures, and static exports need no downloads. Inspect or pre-stage the browser runtime with `pe browser status`, `pe browser install`, and `pe browser verify`, or configure `PSYCHOENGINE_BROWSER_CACHE`, `PSYCHOENGINE_BROWSER_OFFLINE=1`, and `PSYCHOENGINE_BROWSER_ARCHIVES` for managed or offline hosts. See [browser runtime](docs/browser-runtime.md).

The OS user account is the local service boundary. Narrow access with `--root DIR` and `--grants read,stage,commit,execute` (`acquire` and `native` are opt-in). To share one daemon over a private socket, start `pe daemon --socket /absolute/path.sock` with root and grant limits applied at the daemon, and pass `--socket /absolute/path.sock` (or `ENGINE_SOCKET`) to CLI or MCP clients. On Windows the address is a named pipe, `\\.\pipe\NAME`, limited to the current user. Toolset selection never grants access. See [local daemon](docs/daemon.md).

### Plugins and asset provenance

First-party plugins live in `plugins/` as Rust crates that are compiled into the engine and the players: VFX, audio, ocean, atmosphere, character animation, cloth, vegetation, crowds, vehicles, destruction, fluids, cinema, importers, navigation, network, NPCs, procedural content, 3D mesh terrain (`pe-terrain`), and interface. A project that doesn't use a plugin doesn't pay for it, and `pe build --custom` builds stripped players linking only the plugins a game uses. Kits in `kits/` hold portable gameplay libraries, prefabs and scenes. See the [plugin guide](PLUGINS.md).

A `blank` project works with no marketplace downloads. Licensed Fab assets require explicit user consent recorded locally via `pe fab.accept`, and raw source packs stay outside exported games. See [Fab acquisition](docs/fab.md).

Use [the Fab export audit](docs/fab.md#static-export-checks) to check the licensed sources used by each local project. An acquisition receipt applies to the named project. It does not travel with a copy of the source tree. No raw Fab catalog or downloadable source packs belong in an export. The four games also use engine-generated geometry, effects, layout, motion and behavior.

## Example games

The four example programs in `examples/programs/` include their Psychoscript, scenes, UI, and asset metadata.

| Game | Controls | Program |
|---|---|---|
| Periastron | Fly with WASD, track with F, fire with Space, boost with Shift. | [periastron.psy](examples/programs/periastron.psy) |
| After Hours | Move with WASD. Hold Space or mouse button and release in the green zone. | [after-hours.psy](examples/programs/after-hours.psy) |
| Witchlight | Walk with WASD, drag to look, run with Shift, hold Space at shrines. | [witchlight.psy](examples/programs/witchlight.psy) |
| Low Signal | Move with WASD, drag to look, E at switches, Space for a brighter beam, Shift for quieter steps. | [low-signal.psy](examples/programs/low-signal.psy) |

Verify and serve any exported player or packaged collection locally with:

```sh
./pe verify <export-or-collection-dir>
./pe serve <export-or-collection-dir> --port 4180
```

For the separately built reference collection, use `../outputs/play213` as the directory and open [the collection](http://127.0.0.1:4180/) in a WebGPU-capable browser. Use Ctrl+C to stop the server.

## Build from source

Requires Cargo and Rust (`wasm32-unknown-unknown` target), matching `wasm-bindgen-cli`, and a C/C++ compiler. The checkout is pinned to Rust 1.99.1, `wasm-bindgen-cli` 0.2.130, and [our fork](https://github.com/JackShort/psychoscript/tree/engine) of Psychoscript 0.10.3, by commit in `Cargo.toml`. Local browser checks use Node 24.24, Playwright 1.62.1, and Python 3.9+ (none are needed by exported games). Film MP4 encoding on non-macOS hosts additionally uses FFmpeg.

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked wasm-bindgen-cli --version 0.2.130
./scripts/build.sh
./pe doctor
./pe --version
```

On Windows, install the Visual Studio C++ build tools and Python 3, and run these scripts in Git Bash. In PowerShell, use `target\release\engine.exe` in place of `./pe`.

`./pe` wraps `scripts/with-env` to adapt paths to the checkout and existing toolchain caches without global installs. Point `NODE_LIB` at an existing `node_modules` containing Playwright (or install `package.json` devDependencies) and set `CHROMIUM` if overriding the browser binary. Hardware WebGPU requires a compatible browser, OS, and GPU adapter; CPU checks alone cannot verify image output or frame times. See [local distribution](docs/distribution.md) and [cross-builds](docs/cross-build.md) for release packaging.

### Run checks

```sh
./scripts/check.sh              # Tier 1: Clippy correctness + strict contract lints, Rust tests, CPU Node/Python suites, manifest & privacy checks
./scripts/check.sh --verify     # Isolated verify/ workspace: property-based (PBT) and stateful model-based (MBT) suites with shrinking
./scripts/check.sh --headless   # Tier 1 + verify/ + release engine/Wasm build + headless CLI/MCP/daemon/SDK checks
./scripts/check.sh --gpu        # Tier 3: hardware WebGPU / Playwright browser acceptance suites
python3 -B scripts/run-tests.py --list --tier unit-node --tier unit-py --tier e2e
```

Tests are organized under [tests/](tests/) (`unit/`, `e2e/`, `runtime/`, `plugins/`, `fixtures/`), indexed in [tests/manifest.json](tests/manifest.json), and guarded against drift by `tests/unit/manifest.test.mjs`. Cargo tests default `ENGINE_STATE` into `target/test-state` via [.cargo/config.toml](.cargo/config.toml) so local runs stay isolated from live sessions. `run-tests.py` passes a test the arguments in its `run` field of the manifest, names the tests that it can't run without arguments of yours, and prints below a passed test what that test left out. For packaged collections, run `./scripts/with-env node tests/e2e/delivery.mjs <collection-dir> target/delivery-proof`.

The Rust tests of `render` and the plugins that open a graphics card of their own say so and are left out on a machine without one. With `PSYCHOENGINE_TESTS_NEED_GPU=1` they fail there instead. They always fail when there is a card that does not open. `WGPU_BACKEND=vulkan` or `dx12` picks the graphics interface.

Tests on the graphics card take turns, since a driver can fail under a device for each processor thread and take the computer down with it. One test program of the whole computer has the card at a time, and at most four of its tests open devices together. A new test that opens an adapter calls `card_turn::take()` first, and one that starts a player calls `card_turn::take_all()`. See [card-turn](crates/card-turn/src/lib.rs). `cargo test -p card-turn` needs no card. Games and the scripts in `tests/e2e` take no turn, so run those one at a time. On macOS the system breaks off work that keeps the card from its windows. A test that lost work that way runs again on its own when the others are done, so open devices with `render::broken_off::request_device`, which notices it.

Use fresh output directories for independent runs. The default Rust suite excludes a slow optional faction distribution sweep. Inspect [raw performance measurements](docs/profiling.md) on a quiet machine with browser and GPU adapter recorded.

## Guides and reference

Browse the [complete documentation index](docs/INDEX.md) for every guide in `docs/`, or jump by topic:

| Topic | Docs |
|---|---|
| Setup | [Docs index](docs/INDEX.md) · [Install & versions](docs/install.md) · [Browser runtime](docs/browser-runtime.md) · [Live inspection, hot-swap & F1 debugger](docs/live.md) · [Distribution](docs/distribution.md) · [Cross-builds](docs/cross-build.md) |
| Gameplay | [SDK](docs/sdk.md) · [Shared rules](docs/libraries.md) · [Save slots](docs/saves.md) · [Progress](docs/progress.md) · [Inventory](docs/inventory.md) · [Quests](docs/quests.md) · [Dialogue](docs/dialogue.md) · [NPC perception](docs/npc.md) · [Physics](docs/physics.md) · [Navigation](docs/navigation.md) · [Gameplay queries](docs/scene-queries.md) |
| Presentation | [Portable JSX UI](docs/portable-ui.md) · [3D diegetic UI](docs/portable-ui.md#perspective-controls) · [Audio](docs/audio.md) · [Spatial audio & occlusion](docs/spatial-audio.md) · [2D rendering](docs/planar.md) · [2D physics](docs/physics-planar.md) · [Gameplay capture](docs/gameplay-recording.md) · [Offline review](docs/presentation-review.md) · [Contact comparisons](docs/locomotion.md#checking-two-movement-policies) |
| Extensions | [Plugin guide](PLUGINS.md) · [Isolated forks](docs/engine-forks.md) · [Zero-plugin proof](docs/base-game.md) |
| Worlds | [3D Mesh Terrain](docs/terrain.md) · [Geometry & splines](docs/geometry.md) · [Districts](docs/district.md) · [Levels](docs/levels.md) · [Cells](docs/cells.md) · [Streamed worlds](docs/streaming.md) · [Water](docs/water.md) · [Atmosphere](docs/atmosphere.md) |
| Assets | [Fab](docs/fab.md) · [Modeler](docs/modeler.md) · [Smoke and fire](docs/fluid-studio.md) · [Baked light](docs/baked-light.md) · [Models](docs/models.md) · [Materials](docs/materials.md) · [Motion](docs/locomotion.md) · [Animation graphs](docs/animation-graph.md) · [Characters](docs/characters.md) · [MetaHuman](docs/metahuman.md) · [Cloth](docs/cloth.md) · [Dependencies](docs/dependencies.md) |
| Rendering | [WebGPU](docs/graphics.md) · [First-person viewmodels](docs/first-person.md) · [Environment lighting](docs/environment.md) · [Local shadows](docs/local-shadows.md) · [Light profiles](docs/light-profiles.md) · [Lighting depth](docs/lighting-depth.md) · [Projected decals](docs/lighting-depth.md#decals) · [Sun detail](docs/sun-detail.md) · [Film particles](docs/particle-sheets.md) · [Binding budget](docs/binding-budget.md) · [Color & focus](docs/grading.md) · [HDR output](docs/hdr-output.md) · [Mobile](docs/mobile.md) · [Spatial diagnostics](docs/visual-diagnostics.md) · [Debug draw](docs/debug-draw.md) · [Geometry streaming](docs/clustered-geometry.md) · [Measurements](docs/profiling.md) |
| Production | [Film](docs/cinema.md) · [Audio](docs/audio.md) · [Spatial audio](docs/spatial-audio.md) · [VFX](plugins/vfx/README.md) · [Networking](docs/network.md) · [Local services](docs/network-services.md) · [Kits](docs/kits.md) · [Delivery](docs/delivery.md) |
