![Psycho Engine etched into frosted glass beside a flaming skull](docs/assets/psycho-engine-banner.png)

# Psycho Engine

An agent-first **Venom and WebGPU** engine for **games, real-time simulation, and film**. Agents author scenes and gameplay in confined pure-Venom scripts (`pe run *.venom`). Psycho Engine compiles, simulates, and renders the rest.

[Try the interactive bunker demo at psychoengine.ai](https://psychoengine.ai/) or [explore the source and run it locally](landing/bunker/).

### Engine Trailer — rendered in-engine

[![Psycho Engine Trailer](https://img.youtube.com/vi/1MDqYNEf3Xg/maxresdefault.jpg)](https://youtu.be/1MDqYNEf3Xg)

No visual editor, no cloud service, no arbitrary host code: agents get compile-time confined Venom scripts (`caps: []` + `@deterministic` + `--fuel`), transactional revisions, warm WebGPU previews, and one bit-exact deterministic 60 Hz 3D world with three outputs:

- **Play it** — real-time WebGPU games exported as standalone static browser builds (100% pure-Venom `wasm32` with `0` host imports, interpolated up to 120 FPS; no backend or LLM required) or native `SDL3` + `wgpu` desktop apps.
- **Simulate it** — faster-than-real-time headless physics (`SimPool` spin-then-park solver), counterfactual forks (`run.fork`, `run.intervene`), and telemetry sweeps (`run.measure`).
- **Film it** — 24 FPS multi-shot virtual production with lens/DoF/shutter control, shot lighting, actor direction, and linear OpenEXR + stereo WAV masters.

**Shipping platform matrix:** `macos-arm64` (Apple Silicon), Linux `x86_64` / `arm64` (glibc), `windows-x64`, and browser `wasm32` WebGPU. *(macOS Intel and static Linux `musl` are not targeted.)*

[Live runtime inspection](docs/live.md): discover running development worlds, attach read-only, stream committed frames and inputs, and sample HDR buffers. Also in this repo: the [plugin guide](PLUGINS.md).

Psycho Engine and its first-party plugins are available under the [MIT license](LICENSE). Copyright (c) 2026 John Osman-Short. Third-party code, fonts and other assets keep their own terms. See the [software notices](licenses/README.md) for what to retain when distributing an engine build, plugin or game.

## Venom Architecture & Verified Footprint

Psycho Engine runs on the **Venom v4** compiler toolchain (`~/.blood/bin/venom`, source fork of `anomalyco/blood` at `/Users/aster/Documents/venom`) across a **51-package workspace** at repo root ([`workspace.blood`](workspace.blood)) (`386,722` LOC Pure Venom retiring ~711k LOC of legacy Rust), preserving all **234 `.wgsl` shaders** (`58` core render shaders in `packages/render/shaders/`, `1` material stdlib in `packages/world/shaders/stdlib.wgsl`, and `175` plugin shaders under `plugins/*/`), `web/` host modules, and bit-exact 60 Hz determinism across native and browser `wasm32`:

- **Core & Plugins (`packages/*`, `plugins/*`):** 100% pure Venom (`caps: []`, zero `std.Unsafe`, zero FFI) with `--fp-strict` IEEE-754 determinism, `@deterministic` effect enforcement, `--fuel` step metering, `@pod`/`@gpu_layout` + `@derive(abi.Wgsl)` lockstep, `@component`/`@state`/`@world_coord` floating-origin rebasing, `@derive(std.SoA4)` + `SimPool` parallel physics, and all **22/22 compiled Tier 1 plugins**, **6/6 pure-Venom Tier 2 kits (`pe-kits`)**, **4/4 shipped example games (`pe-examples`)**, and **`pe-verify`** (finite-state model checking + shrinking PBT).
- **Pure-Venom Scripting (`packages/pe-script/`):** Retires Psychoscript completely in favor of `pe run *.venom` scripting — boilerplate-free `.venom` modules compiled into BLAKE3-cached `cdylib`s (`.dylib`/`.so`/`.dll`) with `world.ScriptAbiTag` / `--state-type` layout guards, `dlopen`ed in-place under atomic `checkpoint()` + rollback, confined via `caps: []` + `@deterministic`, and bounded by deterministic `--fuel` loop-backedge step metering.
- **Isolated Native FFI (`ffi/*`):** Thin `allow_ffi: true` shims strictly for native `wgpu` (`ffi/wgpu/native`, the one Rust library), `SDL3`, author-only codecs, audited TLS/QUIC, and OS crash/SEH handlers — **zero FFI and zero Rust staticlibs on `wasm32`**.

| Metric | Legacy Rust Baseline | Venom v4 (`blood/`) | Improvement |
| --- | ---: | ---: | ---: |
| `pe` CLI + MCP host (22/22 plugins, `macos-arm64`) | `103.47 MiB` | **`10.27 MiB`** | **`10.08×` smaller (`-90.1%`)** |
| `player-web.wasm.br` (15 runtime plugins + full `render` + `interface`) | `4.42 MiB` (`392` host imports) | **`1.28 MiB`** (**`0` host imports**) | **`3.47×` smaller (`-71.2%`)** |
| `player-desktop` (`SDL3` + `wgpu`, 15 runtime plugins) | — | **`6.86 MiB`** (`20.93 s` build) | Native Metal/Vulkan/D3D12 |
| Cold `--release` build (`pe`) | `416 s` | **`56 s`** (warm `5.98 s`) | **`7.43×` faster (`-86.5%`)** |
| Warm workspace typecheck (`venom check`) | `41.0 s` (`cargo check`) | **`1.81 s`** (cold `22.4 s`) | **`22.6×` faster warm** |

## Install

Linux (`x86_64` / `arm64` glibc) / macOS (`arm64`):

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
Set up Psycho Engine, an agent-first Venom and WebGPU engine for games, simulation, and film
(https://github.com/JackShort/PsychoEngine):
1. Install it:
   Linux (x64/arm64 glibc) / macOS (arm64):
     curl -fsSL https://github.com/JackShort/PsychoEngine/releases/latest/download/install.sh -o install.sh && sh install.sh
   Windows (x64 PowerShell):
     Invoke-WebRequest -UseBasicParsing https://github.com/JackShort/PsychoEngine/releases/latest/download/install.ps1 -OutFile install.ps1; powershell -ExecutionPolicy Bypass -File .\install.ps1
   From a source checkout, run `./scripts/build.sh` and use `./pe` instead of `pe`.
2. Add the skill: run `pe skill` and copy the returned `path` directory into
   your skills folder as `psychoengine`. Check that "psychoengine" is listed.
   If it's missing, refresh the skill list or ask the user to do so.
3. Connect it: use the `pe` CLI (including `pe run <script.venom>`), or add the
   stdio MCP server "psychoengine":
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
5. Learn it from the tool: `pe guide start`, `pe guide scripts`, `pe guide plugins`,
   `pe --help`, `pe search "<query>"`, `pe describe <command>`. Over MCP, call
   `guide` with a topic, `search`, or `describe`.
```

## Authoring, scripting, and rendering

The compiled **Venom** host (`targets/pe` + `packages/engine`) validates project edits, tracks transactional revisions on private session branches, compiles confined `.venom` scripts via `pe-script`, and cooks assets. A freestanding **pure-Venom WebAssembly player** (`targets/player-web`, `0` host imports) and **native `SDL3` + `wgpu` desktop player** (`targets/player-desktop`) run identical bit-exact 60 Hz simulation (interpolated up to 120 FPS on screen), portable UI (`interface`), animation, spatial audio, and WebGPU rendering through `pe-gpu-abi`. The same core runs faster-than-real-time headless routes and experiments (`run.step`, `run.fork`, `run.intervene`, `run.measure`), warm agent previews, live development inspection, and standalone static browser exports. No visual editor, cloud service, or language model is needed to run an exported game or simulation.

Every mutation checks its base revision and requires a fresh `requestKey` (reuse a key only for an identical retry). Private branches isolate concurrent writers; `branch.merge` promotes changes to `main` and `workspace.sync` writes checked files to disk.

### Run a pure-Venom script (`pe run *.venom`)

Psychoscript is retired. Write boilerplate-free, compile-time confined `.venom` scripts (`caps: []`, `@deterministic`) exposing `pub fn run(state: str, input: str) -> Result<str, str>` (or `pub fn step(...)` for gameplay modules) and execute them directly with `./pe run`:

```blood
/// Confined pure-Venom script (`caps: []`, `@deterministic`, `--fuel` metered).
@deterministic
pub fn run(state: str, input: str) -> Result<str, str> {
    let _ = state
    .Ok("{\"applied\":${input},\"sunStrength\":4.7}")
}
```

```sh
./pe run light.venom --state '{}' --input '{"sunStrength":4.7}'
```

`pe-script` compiles `.venom` scripts into a **BLAKE3-cached native `cdylib`** (`.dylib` / `.so` / `.dll`), verifies layout compatibility via `world.ScriptAbiTag` / `--state-type`, hot-loads in-place with `dlopen` (sub-20 ms on warm cache hit), enforces deterministic **`--fuel` step budgets** (default 10M steps / 64 MiB heap interactive, up to 500M steps / 512 MiB for background `script.submit` jobs), and executes against an atomic `ProjectStore.checkpoint()` with automatic rollback on failure.

For visual review inside a session, combine `scene.patch`, `render.capture`, `render.compare`, and `revision.revert` (or `script.run` / `script.submit`):

```sh
./pe --session "$SID" render.capture --camera camera --tick 160 --resolution '[960,540]' --key before-1
./pe --session "$SID" scene.patch --base "$REV" --ops '[{"op":"game.set","field":"environment.sunStrength","value":4.7}]' --key light-1
./pe --session "$SID" render.capture --camera camera --tick 160 --resolution '[960,540]' --key after-1
```

By default (`backend: "auto"`), captures run natively on the warm headless `psychoengine-player` GPU worker (Metal/Vulkan/D3D12) using lightweight revision staging (skipping full Wasm/Brotli sealing) and tiered in-place GPU hot-reloads across scripts, lighting, materials, models, and scenes—with zero Chromium download required. Pass `backend: "browser"` (or pin a `build` ID) when checking browser parity. Idle preview workers expire after three minutes, or release early with `render.close`. CLI results list PNG paths in `previews`; MCP attaches up to four inline JPEG thumbnails (plus inline PNGs for `terrain.inspect` topographic maps). See [preview and authoring jobs](.agents/skills/psychoengine/references/preview.md).

### Make and export a game

Verify the pure-Venom G12 `EchoGame` conformance suite (all 4 deterministic routes) directly from the CLI, or run the full project authoring-to-export pipeline:

```sh
./pe verify --echo
```

For direct CLI authoring:

```sh
./pe guide start
./pe search "trigger a door"
./pe describe scene.patch
./pe project.create --path "$PWD/passage" --id passage --template blank --key create-passage
./pe session.open --project "$PWD/passage" --key open-passage
# Set SID from the returned session field.
./pe --session "$SID" session.attach
./pe run build.venom --state '{}' --input '{"project":"passage"}'
./pe --session "$SID" build.create --key build-passage
# Set JOB from the returned id field.
./pe --session "$SID" job.wait --job "$JOB"
./pe --session "$SID" export.web dist/web --key export-passage
./pe verify "$PWD/passage/dist/web"
./pe serve "$PWD/passage/dist/web" --port 4180
```

For on-disk projects you can also run `pe dev.route PROJECT --route NAME`, `pe cook PROJECT --output dist/core`, `pe pack`, or `pe export PROJECT --output dist/web`. An exported player runs on any static host with WebAssembly and JavaScript MIME types in a secure context; preserve paths and precompressed encodings, cache only build-specific files long-term, and keep projects, source assets, receipts, and dev services private. To ship a desktop program instead of a page, build the native player once with `./scripts/native.sh` and run `pe export PROJECT --target native --output dist/native`, or call `export.native` in a session. A Mac can also export for Windows: build with `./scripts/native.sh --target windows-x64` and export with `--target windows-x64`. See the [native player](docs/native-player.md).

### Direct offline film

Use `film.direct` and `sequence.*` over CLI/MCP (or `pe-cinema` APIs in Venom scripts) to direct deterministic stills, multi-shot cuts, and encoded movies directly from any scene or recorded gameplay take:

```sh
./pe --session "$SID" film.direct --action still --camera camera --tick 160 --quality review --key still-1
./pe --session "$SID" film.direct --action preview --camera camera --duration 2 --quality review --key proof-1
./pe --session "$SID" film.direct --action render --from-preview "$PLAN" --format webm --wait-ms 0 --key deliver-1
./pe --session "$SID" job.wait --job "$JOB" --timeout-ms 120000
```

Sequences support 36 mm lens and crop settings, keyframed camera rails, speed ramps, dissolves, 180° shutter multi-sample motion blur, multi-subject [focus solving](docs/cinema-focus.md), overhead [horizon stabilization](docs/cinema-motion.md), per-shot [key/rim/fill lighting](docs/cinema-lighting.md), and layered [actor poses, IK, and camera clearance](docs/cinema-actors.md) — without changing the recorded physics or continuity.

`estimate` benchmarks cost before rendering, `preview` generates labeled contact sheets, `film.diff` reports changed frames before re-rendering, and `promote` pins the approved revision, build, replay, and clock for final delivery in linear OpenEXR (beauty + separate passes), PNG, WebM, or MP4 (AVFoundation on macOS or FFmpeg) with stereo PCM16 WAV audio. Interrupted jobs resume with `film.resume`, and `film.replay` cryptographically verifies every rendered tick against the simulation ledger. See [cinematic direction](.agents/skills/psychoengine/references/directing.md) and [film reference](docs/cinema.md).

### Live inspection, browser runtime, and local daemon

`runtime.open` launches a sealed build in a local development browser with an in-memory observer (no inspection hooks enter static exports). Discover instances with `runtime.list`, attach read-only with `runtime.attach` (control input requires explicit `controls: true` and an `execute` grant), stream committed frames, events, and inputs with `runtime.subscribe` and `runtime.poll`, and sample scene-linear HDR buffers before tonemapping. See [live inspection](docs/live.md).

Standard authoring captures (`render.capture`, `render.sweep`, and `view.diagnose`) run natively on the bundled headless `psychoengine-player` GPU worker with no browser downloads. Browser tooling (Node, Playwright Core, and Chrome for Testing) is provisioned on demand only for explicit browser parity checks (`backend: "browser"`), live browser development sessions, or browser film verification—project creation, headless routes, native captures, and static exports need no downloads. Inspect or pre-stage the browser runtime with `pe browser status`, `pe browser install`, and `pe browser verify`, or configure `PSYCHOENGINE_BROWSER_CACHE`, `PSYCHOENGINE_BROWSER_OFFLINE=1`, and `PSYCHOENGINE_BROWSER_ARCHIVES` for managed or offline hosts. See [browser runtime](docs/browser-runtime.md).

The OS user account is the local service boundary. Narrow access with `--root DIR` and `--grants read,stage,commit,execute` (`acquire` and `native` are opt-in). To share one daemon over a private socket, start `pe daemon --socket /absolute/path.sock` with root and grant limits applied at the daemon, and pass `--socket /absolute/path.sock` (or `ENGINE_SOCKET`) to CLI or MCP clients. On Windows the address is a named pipe, `\\.\pipe\NAME`, limited to the current user. Toolset selection never grants access. See [local daemon](docs/daemon.md).

### Plugins and asset provenance

All **22 first-party Tier 1 plugins** live under `plugins/*` as pure-Venom packages (`caps: []`, zero `std.Unsafe`, zero FFI; preserved `.wgsl` shaders remain intact under `plugins/*/`): VFX, audio, ocean, atmosphere, character animation, cloth, vegetation, crowds, vehicles, destruction, fluids, navigation, NPCs, portable UI, networking, cinema, procedural content (`pe-pcg`), 3D mesh terrain (`pe-terrain`), importers, procedural modeler (`pe-modeler`), fluid studio (`pe-fluid-studio`), and light baker (`pe-light-baker`). A project that doesn't use a plugin doesn't pay for it, and `pe build --custom --plugins=...` emits pruned Venom targets linking only the plugins a game uses. Pure-Venom Tier 2 kits live in `packages/pe-kits/` (with manifests/assets in `kits/`). See the [plugin guide](PLUGINS.md).

A `blank` project works with no marketplace downloads. Licensed Fab assets require explicit user consent recorded locally via `pe fab.accept`, and raw source packs stay outside exported games. See [Fab acquisition](docs/fab.md).

Use [the Fab export audit](docs/fab.md#static-export-checks) to check the licensed sources used by each local project. An acquisition receipt applies to the named project. It does not travel with a copy of the source tree. No raw Fab catalog or downloadable source packs belong in an export. The four games also use engine-generated geometry, effects, layout, motion and behavior.

## Example games

The four shipped example games are compiled in pure Venom (`caps: []`, `@deterministic`, bit-exact Native == Wasm32) in [`packages/pe-examples/`](packages/pe-examples/package.blood), alongside their scenes, UI, and asset metadata in `examples/`:

| Game | Controls | Pure-Venom Module |
|---|---|---|
| Periastron | Fly with WASD, track with F, fire with Space, boost with Shift. | [periastron.blood](packages/pe-examples/src/periastron.blood) |
| After Hours | Move with WASD. Hold Space or mouse button and release in the green zone. | [after_hours.blood](packages/pe-examples/src/after_hours.blood) |
| Witchlight | Walk with WASD, drag to look, run with Shift, hold Space at shrines. | [witchlight.blood](packages/pe-examples/src/witchlight.blood) |
| Low Signal | Move with WASD, drag to look, E at switches, Space for a brighter beam, Shift for quieter steps. | [low_signal.blood](packages/pe-examples/src/low_signal.blood) |

Verify and serve any exported player or packaged collection locally with:

```sh
./pe verify <export-or-collection-dir>
./pe serve <export-or-collection-dir> --port 4180
```

For the separately built reference collection, use `../outputs/play213` as the directory and open [the collection](http://127.0.0.1:4180/) in a WebGPU-capable browser. Use Ctrl+C to stop the server.

## Build from source

Requires the **Venom toolchain** named in `scripts/venom.pin`. Run `scripts/get-venom.sh` once to install it (override with `VENOM_BIN` / `BLOOD_STD_STORE`). Also needed are `wasm-ld` (LLD) for `wasm32-unknown-unknown` browser builds, and a C/C++ compiler with native `SDL3` / OpenSSL libraries for native targets. Rust 1.88 or newer builds the graphics library of the desktop player, `scripts/wgpu.sh`; browser builds need no Rust. Local browser checks optionally use Node 24+, Playwright, and Python 3.9+ (none are needed by exported games). Film MP4 encoding on non-macOS hosts additionally uses FFmpeg.

```sh
./scripts/build.sh              # Build release Venom `pe` CLI + 0-import `player-web` Wasm player
./scripts/wasm.sh               # Build freestanding `player-web` wasm32-unknown-unknown (.wasm / .wasm.br)
./scripts/native.sh             # Build native `player-desktop` (SDL3 + wgpu) & headless preview worker
./pe doctor
./pe --version
```

You can also invoke the Venom v4 compiler directly inside `blood/`:

```sh
venom load --stage-only .
venom check --all-errors packages/ plugins/ ffi/ targets/
venom lint packages/ plugins/ ffi/ targets/
venom test --release packages/ plugins/ ffi/ targets/
```

On Windows (`windows-x64`), install the Visual Studio C++ build tools, Venom v4, and Python 3, and run the build scripts in Git Bash. In PowerShell, invoke the compiled `pe` executable in place of `./pe`.

`./pe` wraps `scripts/with-env` to adapt paths to the checkout and existing toolchain caches without global installs. Point `NODE_LIB` at an existing `node_modules` containing Playwright (or install `package.json` devDependencies) and set `CHROMIUM` if overriding the browser binary. Hardware WebGPU requires a compatible browser, OS, and GPU adapter; CPU checks alone cannot verify image output or frame times. See [local distribution](docs/distribution.md) and [cross-builds](docs/cross-build.md) for release packaging.

### Run checks

```sh
./scripts/check.sh              # Tier 1: Venom typecheck + lint (`blood/`), unit tests, CPU Node/Python suites, manifest & privacy checks
./scripts/check.sh --verify     # Pure-Venom `pe-verify` suite: 8 exhaustive BFS models (5,378 states), 32 shrinking PBT properties (4,560 trials), 8 fail-first mutation gates
./scripts/check.sh --headless   # Tier 1 + `pe-verify` + release `pe` & `player-web` build + headless CLI/MCP/daemon/SDK checks
./scripts/check.sh --gpu        # Tier 3: hardware WebGPU / Playwright browser acceptance suites
python3 -B scripts/run-tests.py --list --tier unit-node --tier unit-py --tier e2e
```

Tests are organized at the workspace root (`*_tests.blood`, `packages/pe-verify/`) and [tests/](tests/) (`unit/`, `e2e/`, `runtime/`, `plugins/`, `fixtures/`), indexed in [tests/manifest.json](tests/manifest.json), and guarded against drift by `tests/unit/manifest.test.mjs`. Local checks default `ENGINE_STATE` into `target/test-state` so test runs stay isolated from live sessions. `run-tests.py` passes a test the arguments in its `run` field of the manifest, names the tests that it can't run without arguments of yours, and prints below a passed test what that test left out. For packaged collections, run `./scripts/with-env node tests/e2e/delivery.mjs <collection-dir> target/delivery-proof`.

Tests that open a graphics card take turns via `card-turn` so a driver does not stall under concurrent devices across threads. One test process holds the card at a time, and at most four of its tests open devices together. A new test that opens an adapter calls `card_turn.take()` first, and one that starts a player calls `card_turn.take_all()`. See [card-turn](packages/card-turn/src/lib.blood). `venom test -p card-turn` needs no card. Games and the scripts in `tests/e2e` take no turn, so run those one at a time.

Use fresh output directories for independent runs. Inspect [raw performance measurements](docs/profiling.md) on a quiet machine with browser and GPU adapter recorded.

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
