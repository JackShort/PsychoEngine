# PsychoEngine package registry

The first-party plugins in this repository use the [MIT license](LICENSE). Copyright (c) 2026 John Osman-Short. Each current package includes `LICENSE` and `THIRD-PARTY-NOTICES.txt`. Keep both files with a redistributed package. Earlier immutable archives retain their original metadata and checksums. Use the current entries in the [catalog](CATALOG.md) for new projects. External plugin authors choose their own terms.

Independently versioned, portable plugins for PsychoEngine. Each package has its own documentation, guest module, examples, tests, permissions and release ZIP. Read the [catalog](CATALOG.md) for discoverable metadata, versions and checksums.

Start with the [package guide](docs/plugin-packages.md). Set `ENGINE` to a reviewed launcher. The examples here use a local build from [the checkout](README.md). Run commands below from the PsychoEngine repository root. The core, guest SDK and independent packages share one checkout. The generated `index.json` and `CATALOG.md` list only reviewed packages. External GitHub and local registries use the same package API. The repository tools use public CLI calls in disposable service state. There is no dependency on engine source and no install-time compilation.

```sh
export ENGINE="$PWD/pe"
"$ENGINE" guide packages
"$ENGINE" describe plugin.package.publish
python3 -B tools/quickstart.py --engine "$ENGINE"
```

The [end-to-end walkthrough](tools/quickstart.py) uses a temporary directory and two private service states. It creates a guest, changes its arithmetic and tests, stages one ZIP, makes that release available globally, detaches the registry, and installs the pin with separate project approval. A four-tick Psychoscript game evaluates 39 + 3. The script exports and verifies a portable game and checks its score and replay digest in Node. Expect `authoringResult: 42`, `gameplayState.score: 42` and both WebAssembly restore checks to pass. This exercise leaves the SDK and the plugin checkout unchanged.

## First-party packages

The eleven domain packages below (part of the [catalog](CATALOG.md)'s fourteen first-party packages, alongside the three tutorial examples further down) use the public extension interfaces. Follow each package's guide for source inputs, sizing, permission review and examples. Versioned files retain the SDK names used at qualification. Ten packages include a simulation guest. The Audio package adds an offline authoring guest and a DSP library for the shared mixer. No marketplace media is required for the bundled synthetic checks.

| Package | Start here |
| --- | --- |
| [VFX](plugins/vfx/README.md) | Multi-emitter effects, particle programs, previews and baking |
| [Audio](plugins/audio/README.md) | Reversible sound edits, sustained synthesis, analysis and music |
| [Ocean](plugins/ocean/README.md) | Wave spectra, buoyancy, shoreline, wakes and spray |
| [Atmosphere](plugins/atmosphere/README.md) | Local conditions, clouds, precipitation, lightning and surface deposits |
| [Character animation](plugins/character-animation/README.md) | Pose control, motion selection and face animation |
| [Cloth](plugins/cloth/README.md) | Fabric, garments, sails and deformation bindings |
| [Vegetation](plugins/vegetation/README.md) | Plot simulation, growth, seasons and removal |
| [Crowds](plugins/crowds/README.md) | Formation, steering, grouped movement and route selection |
| [Vehicles](plugins/vehicles/README.md) | Power, control, contacts and detachable modules |
| [Destruction](plugins/destruction/README.md) | Fracture, support paths, physical separation and debris |
| [Fluids](plugins/fluids/README.md) | Fluid volumes, transfers, gas transport and effects, with an optional [detailed GPU layer](plugins/fluids/DETAIL.md) for fire, smoke, water and mud |

The `harbour` group in [compositions.json](compositions.json) exercises multi-package installation, export, seek and restore against the generated archives in a blank project.

## Register the official registry vs. source checkout default

When running `./pe` directly from a source checkout, `plugin search`, `plugin inspect`, `plugin install` and `plugin update` automatically prefer the checkout's local `plugins/` directory (registry `checkout`; also explicit via `--local` or `--registry checkout`). First-party manifests declare `"engine": ">=0.1.0, <1.0.0"` (and `plugin create` scaffolds `>=<version>, <1.0.0`) so plugins remain compatible across `0.x` engine releases without hitting a `<0.3.0` cliff. Existing projects remain strictly pinned to their `game.packageLock` SHA-256 and permissions until updated via `plugin.package.update`.

Check local checkout freshness with `./pe doctor` (`checkout.pluginsStale`, `checkout.stalePlugins`, `checkout.officialPinStale`) and rebuild/re-stage stale local plugins with `./scripts/build.sh --plugins`.

To test against or use the engine-pinned official first-party registry (`github:JackShort/PsychoEngine`, verified against the commit and canonical `index.json` SHA-256 built into `catalog::OFFICIAL`), register it with `--official --online` (or `--mirror DIR` offline) and pass `--registry official` when running inside a source checkout (installed releases use `official` by default):

```sh
"$ENGINE" registry add --official --online --key official-1
"$ENGINE" plugin search ocean --registry official
"$ENGINE" plugin inspect ocean --registry official
```

`--official` defaults the registry ID to `official` (or pass a custom ID before `--official`), requires explicit `--online` or `--mirror`, and rejects conflicting `--source`, `--commit`, `--sha256`, `--prefix` or `--layout` overrides. Works without GitHub CLI sign-in via bounded public HTTPS fallback, or uses an authenticated `gh` session when available. In MCP or Psychoscript, pass `{"official": true, "online": true, "requestKey": "official-1"}` to `registry.add`.

## Try the local registry

```sh
packages="$(mktemp -d)"
python3 -B tools/catalog.py --engine "$ENGINE" --check --require-examples --output "$packages"
"$ENGINE" registry add samples --source "$packages" --layout index --key samples-1
"$ENGINE" plugin search timing
"$ENGINE" plugin inspect rhythm --file examples/use.psy
"$ENGINE" plugin install rhythm --global --dry-run
```

Keep the local archive directory while using this registry. The catalog stages packages with a `plugin.json` manifest and ignores source-only workspaces. The index records the expected release paths and digests. Generating it does not upload archives or create tags.

Review the archive hashes, documentation and every requested permission in the plan. The two timing packages require the following exact permissions.

```sh
ALLOW='{"phase":["request.read","time.tick"],"rhythm":["request.read","result.write"]}'
"$ENGINE" plugin test rhythm --registry samples --allow "$ALLOW"
"$ENGINE" plugin install rhythm --global --registry samples --allow "$ALLOW" --key timing-1
"$ENGINE" plugin list --global
```

Project use requires separate approval. Create a fresh scratch project outside the plugin checkout for this example. Set `S` and `BASE` from the returned session and revision.

```sh
GAME="$(mktemp -d)/game"
"$ENGINE" project.create --path "$GAME" --template blank --key scratch-1
"$ENGINE" session.open --project "$GAME" --branch main --key open-1
```

```sh
"$ENGINE" --session "$S" plugin install rhythm --from-global --base "$BASE" --allow "$ALLOW" --key install-1
"$ENGINE" --session "$S" plugin test rhythm
"$ENGINE" --session "$S" plugin.run --id phase '{"args":[30],"tick":65}'
```

The returned phase is five. Set `REV` to the installed revision and export the game.

```sh
"$ENGINE" --session "$S" workspace.sync --base "$REV" --key checkout-1
"$ENGINE" export "$GAME" --output dist/web
"$ENGINE" verify "$GAME/dist/web"
```

Supply a fresh request key on each write. A previously used key always refers to its original request.

The repository includes a C11 [capacitor guest](plugins/capacitor/README.md) for simulation ABI 2, and two integer ABI 1 guests, [phase](plugins/phase/README.md) and [rhythm](plugins/rhythm/README.md). These examples use the same MIT license as the other first-party plugins. No purchased assets are included.

## Build and verify a package

```sh
"$ENGINE" plugin create tempo --path plugins/tempo --template integer-v1 --key tempo-1
"$ENGINE" plugin inspect --path plugins/tempo
```

Choose a new directory. Other templates are `simulation-v2` and `gpu`. Edit the manifest, sources, docs, examples and declarative fixtures. Keep every distributable file in the explicit `files` list. Update [permissions.json](permissions.json) only after a separate review of the requested host capabilities. Any change to released files requires a version bump. Related schemas cover [package metadata](schemas/plugin.schema.json), [fixtures](schemas/tests.schema.json) and the [index](schemas/index.schema.json).

```sh
python3 -B tools/catalog.py --engine "$ENGINE" --write --output out
python3 -B tools/catalog.py --engine "$ENGINE" --check
python3 -B tools/catalog.py --engine "$ENGINE" --check --changed plugins/phase/plugin.json
python3 -B tools/catalog.py --engine "$ENGINE" --check --targets
```

The first command regenerates the repository index and documentation, then leaves verified local archives in `out/archives`. Use a fresh output directory per review. The second verifies the full repository. The third exercises the changed package and transitive dependents, including rhythm. Tooling, schema or permission changes trigger a full check.

The fourth command verifies target builds. It opens only the staged ZIPs in a new service state, installs each graph into a fresh project, executes four headless ticks, exports a browser build, verifies the static manifest, then compares state digests after normal playback, seek and save restoration in the exported Wasm player via Node. Use Node 22 or later. GPU submissions and captures need a separate WebGPU check. This step does not render frames.

The [composition plan](compositions.json) also exercises several releases in one fresh project. The `tutorials` check installs `rhythm` with its `phase` dependency and then `capacitor` for 12 ticks. A change to any member triggers that check under `--targets`. The staged index contains the complete group, with separate SHA-256 and permission checks after each install. A reported fault or partial step fails verification even when a digest is available.

Add a named group with an ordered `roots` array, `ticks` and optional [project limits](docs/plugin-budgets.md) in `budgets`. Budget keys must belong to the resolved group. This covers mixed dependency and replay compatibility in an empty scene. Use separate test routes to check scene-specific behavior, GPU costs and the suitability of the limits for actual gameplay.

On hosts with the `examples` flag, catalog checks execute each declared `.psy` example in a constrained VM. The only calls available are `plugin.run` and `plugin.inspect` with an explicit ID in the package dependency closure. The context has no project session. Use at least one call per example. Set `--require-examples` for release checks. SDK preview 165 validates example files as text and reports `metadata-only`. It can run a reviewed example manually in a disposable session through `script.run`, which carries wider privileges.

```sh
python3 -B tools/compile_guest.py --engine "$ENGINE"
```

This optional maintainer check compiles the C source into a temporary Wasm module, using `psy_v2.h` from the engine's public guest SDK. It requires Clang with wasm32 and either `wasm-ld` or a Rust installation with `rust-lld`. Add `--exact` to require byte-identical output on the pinned toolchain. The `--write` option replaces the source package's compiled guest after its fixtures pass. Use it only while preparing a new version.

## Verify on the release Mac

Run the [local package check](scripts/verify-plugins.sh) from the repository root with a new local output directory. It verifies the index, examples, permissions, dependent packages and both runtime targets. Set `BASE_INDEX` to a reviewed prior index to check immutable history. Pass a NUL-delimited list of changed files using `CHANGED_FILES` for a focused development run. The release workflow uses the full check. Review the artifacts locally. The script makes no commits or uploads.

```sh
ENGINE_HOME="$PWD" ENGINE_BINARY="$PWD/target/release/engine" ./scripts/verify-plugins.sh "$PWD/target/my-package-review"
```

Each release has a unique tag such as `phase-v1.2.0`. The committed [index](index.json) retains historical release metadata. The current source catalog describes the versions available in this checkout. Historical archives belong to their individual GitHub releases. An offline snapshot needs the corresponding ZIP for every indexed row. A fresh partial CI staging folder contains the tested packages and their complete dependency closures.

## Publish plugins with the unified release CLI

Use `./scripts/release.sh` to validate, catalog, upload and pin first-party plugins in one verified workflow (always rehearse with `--dry-run` first — dry runs make zero Git commits, zero pushes, zero GitHub uploads and zero edits to tracked files):

```sh
# Dry-run all changed/unpublished plugins or one plugin ID
./scripts/release.sh plugins --dry-run
./scripts/release.sh plugin --id ocean --dry-run

# Publish all unpublished plugins (or one plugin), upload archives, and pin catalog::OFFICIAL
./scripts/release.sh plugins
./scripts/release.sh plugin --id ocean

# Publish pending plugins + pin catalog::OFFICIAL, then build, sign and publish the engine release
./scripts/release.sh all --bump minor --dry-run
./scripts/release.sh all --bump minor
```

Each plugin release keeps its own immutable `<id>-v<version>` tag and `<id>-<version>.zip` archive (with `--latest=false` so plugin tags never displace engine releases). After `tools/release.py --upload` publishes every missing archive for the pushed catalog commit, `release.sh` updates `OFFICIAL.commit` and `OFFICIAL.sha256` in `crates/engine/src/packages/catalog.rs`, runs `cargo test --locked -p engine --lib packages::tests`, and commits that pin update. See [the distribution guide](docs/distribution.md) for full details.

The lower-level offline plan helper remains available directly as well:

```sh
python3 -B tools/release.py --folder out --id phase --version 1.2.2 \
  --repository JackShort/PsychoEngine --commit "$COMMIT"
```

By default `tools/release.py` reads only local files. Publication requires separate authority, repository access, an already committed identical index and explicit `--upload`. The uploader verifies the pinned remote index, rechecks the staged ZIP and uses the GitHub CLI to create one release and its checksum. It has no overwrite, push or deletion operation. CI never calls it. Promote a registry commit for consumers only after all indexed archives are available.

This source tree was prepared and tested locally. No release or checkout was uploaded by these checks.
