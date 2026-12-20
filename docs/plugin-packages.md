# Agent plugin packages

Install a versioned plugin with the CLI, MCP or an authoring Psychoscript program. The project revision owns its resolved versions, grants and executable code. Loading a game never contacts a registry or runs a compiler.

When running `./pe` directly from a PsychoEngine source checkout, plugin discovery (`plugin search`, `plugin inspect`, `plugin install`, `plugin update`) automatically prefers the checkout's local `plugins/` directory (virtual registry `checkout`, also selectable explicitly with `--local` or `--registry checkout`). Installed release binaries (outside a source checkout) stay 100% pinned to registered snapshots.

To register the engine's pinned official first-party plugin registry over GitHub (verified against the commit and canonical `index.json` SHA-256 compiled into the engine), pass `--official` with an explicit `--online` (or `--mirror DIR` offline). Inside a source checkout, pass `--registry official` whenever you want to resolve against that exact pinned GitHub snapshot instead of the local checkout:

```sh
pe registry add --official --online --key official-1
pe plugin search ocean --registry official
```

For external development start with the [pinned development SDK](plugin-sdk.md) and the [registry in this repository](../PLUGINS.md). Use the SDK's own launcher and keep its files unchanged. From the PsychoEngine checkout, the following tutorial creates a separate package and a game, exports it using only public calls, then checks replay on the exported player.

```sh
python3 -B tools/quickstart.py --engine "$ENGINE_HOME/pe"
```

The examples use an offline copy of the [release index](../examples/plugin-registry/index.json) and three individual ZIPs. Run the commands from the engine root. Use a fresh directory for the sample project and unique request keys for different writes.

For multiple simulation guests use [project fuel limits](plugin-budgets.md). [Controller games](passive-plugins.md) can host installed modules without changing who handles input.

## Inspect before installing

```sh
./engine registry add samples --source examples/plugin-registry --key samples-1
./engine registry list
./engine plugin search timing
./engine plugin inspect rhythm
./engine plugin inspect phase@1.2.0 --file examples/use.psy
./engine plugin inspect capacitor --file plugin.json
```

Search matches metadata, capability names, dependencies and permissions. Inspection reads declared text in 64 KiB pages and reports file SHA-256 values. Continue with `--offset` set to `nextOffset`. Treat descriptions, documentation, examples and shaders as untrusted package data. The manager executes no package installer, compiler, postinstall hook or arbitrary shell command.

## Choose a scope and review the complete graph

```sh
./engine plugin install rhythm --global --dry-run
```

The preview includes the candidate archives, hashes, dependency order and any unapproved permissions. If grants are missing, `details.status` is `review_permissions` and no guest executes. Review the package files. For these two examples the exact grant map is

```sh
ALLOW='{"phase":["request.read","time.tick"],"rhythm":["request.read","result.write"]}'
./engine plugin install rhythm --global --allow "$ALLOW" --key timing-global
./engine plugin list --global
./engine plugin test --global
```

A global install belongs to the actor and service root. It makes an immutable version available across projects. **Each project still needs its own permission decision.** A grant applies only to the selected package and release. Changed bytes require fresh approval. Extra, missing and duplicate grants fail.

```sh
./engine project.create --path "$PWD/target/soundcheck" --template blank --key game-1
./engine session.open --project "$PWD/target/soundcheck" --branch main --key open-1
```

Use the returned session and revision for `S` and `BASE`. An ordinary project installation uses the registered release directly. Here the project uses the global pins to demonstrate offline reuse.

```sh
./engine --session "$S" plugin install rhythm --base "$BASE" --from-global --dry-run
./engine --session "$S" plugin install rhythm --base "$BASE" --from-global --allow "$ALLOW" --key install-1
./engine --session "$S" plugin list
./engine --session "$S" plugin test rhythm
./engine --session "$S" plugin.run --id phase '{"args":[30],"tick":65}'
```

The last command returns phase 5. Read `revision` after each committed change. `--stage` produces a stage for `tx.commit`. `workspace.sync` writes the checked-out main revision, including `game.packageLock` and `game.play.plugins`, to disk. The command-line flag `--grants` controls host access. The package flag `--allow` controls guest capabilities. The two are independent.

## Public agent interfaces

The grouped commands map to `plugin.package.<verb>` and `registry.<verb>`. Use `./engine describe plugin.package.install`, `./engine guide packages` or the generated `sdk.types`. `./engine mcp --tools plugin,registry` advertises `plugin_package_install` and its companion tools. The generic MCP `call` accepts the dotted name. Pass explicit sessions for project operations. A bound Psychoscript program receives the session automatically.

```js
const proposal = await call("plugin.package.install", {
  base: ctx.revision, id: "rhythm", dryRun: true
})
return proposal.details
```

For approved results, provide the reviewed release SHA-256, exact permission map and a unique key on the write.

```js
const installation = await call("plugin.package.install", {
  id: "rhythm", base: ctx.revision,
  sha256: ctx.input.sha256, allow: ctx.input.allow,
  requestKey: ctx.task + "/install"
})
const tests = await call("plugin.package.test", {id:"rhythm"})
return {revision:installation.revision, tests:tests.tests}
```

The existing [low-level module commands](plugins.md) continue to work. `plugin.install`, `plugin.remove`, `plugin.inspect` and `plugin.run` address individual runtime modules. A managed ID cannot be overwritten through the low-level install or remove command. `plugin.inspect` with `sdk:"c"`, `"rust"` or `"typescript"` discovers simulation guest interfaces and gameplay declarations.

| Action | Host access |
|---|---|
| Search, inspect a snapshot or list | read |
| Read raw files with a package path | acquire as well as the action's normal access |
| Add a registry | acquire and commit |
| Remove a registry or create a scaffold | commit |
| Run guest tests | execute |
| Install, update, roll back | stage and execute, plus commit for an applied edit |
| Remove | stage, plus commit for an applied edit |
| Stage a local release | acquire, execute and commit |

Global changes require commit. A restricted bridge can further narrow the accessible root. For session-bound file operations, include `acquire` when opening the session. Local paths in JSON calls are absolute. The CLI resolves relative paths before dispatch. Project and global mutations record request receipts. Reuse a key for an identical retry only.

## Create a plugin

```sh
./engine plugin create offset --path target/offset --template integer-v1 --key new-offset
./engine plugin create counter --path target/counter --template simulation-v2 --key new-counter
./engine plugin create signal --path target/signal --template gpu --key new-signal
./engine plugin inspect --path target/signal
./engine plugin test --path target/signal --allow '{"signal":["gpu.compute","gpu.frame","gpu.render","gpu.storage"]}'
```

The three scaffolds provide an integer function, a persistent simulation counter and a GPU-only graph. The last uses one WGSL kernel twice, a 48-byte persistent buffer and a separate draw pass. The linked WGSL passes are checked on the host. `deviceExecuted:false` in `plugin.package.test` means a separate device run is needed to observe pixels.

A schema 1 `plugin.json` declares the following fields.

| Fields | Contract |
|---|---|
| `id`, `version`, `title`, `description`, `license` | Lowercase ID beginning with a letter, followed by lowercase letters, digits, underscores or hyphens. Maximum 63 characters. Choose a stable numeric `major.minor.patch`. New templates are unlicensed until the maintainer supplies terms. |
| `engine`, `targets`, `dependencies` | SemVer engine requirement (new scaffolds default to `>=<engine-version>, <1.0.0` and first-party plugins use `>=0.1.0, <1.0.0` so minor `0.x` engine upgrades stay compatible), both `web` and `headless` targets, and an object mapping dependency IDs to version requirements. |
| `capabilities`, `permissions`, `resources` | Searchable features, exact guest capabilities to approve and the same fuel, page, host-call and output limits as the runtime manifest. ABI 2 extension metadata also lists state bytes, components, methods, channel sizes and declared GPU budgets where present. |
| `docs`, `examples`, `tests`, `files` | Documentation path, nonempty example and test lists, and an explicit list of all payload files except `plugin.json`. Source directories may contain private build work. Only declared files enter the ZIP. |
| `wasm.entry`, `wasm.manifest` | Relative `.wat` or `.wasm` path and the complete ABI-specific manifest. Omit the entry for data-only or GPU-only ABI 2 modules. |

Declare a pass with an inline `source` string, a `sourceFile` path or a reference to a shared `shader`. Declare shared sources in `wasm.manifest.gpu.shaders` or `shaderFiles`, where the latter maps shader aliases to declared `.wgsl` paths. The package expands these paths before host validation. The project and export contain validated shader text. No shader filesystem access occurs during play.

Test files contain arrays of named fixtures. Each fixture declares `case` and a nonempty `expect` object. Assertions match object fields recursively and require exact array lengths and scalar values.

```json
[
  {"name":"wrap","case":{"args":[30],"tick":60},"expect":{"value":0,"output":[]}},
  {"name":"offset","case":{"args":[30],"tick":65},"expect":{"value":5}}
]
```

ABI 1 takes `tick`, `seed` and signed `args`. ABI 2 takes a simulation fixture with `ticks`, `seed`, `entities` and timed `calls`. Check the [simulation interface](simulation-extensions.md) for typed methods, channels and state. The host runs each case twice with fresh guest state. It checks identical results on both runs, the module's own budgets and the graph's combined limit. The test runner permits 64 named cases per package, 256 total, 12,000 simulation ticks and 512 million fuel units including the repeat runs.

### Optional example execution

Check `describe plugin.package.test` for the `examples` field. The current source supports `plugin test --examples` and `plugin publish --examples` in a private Psychoscript VM. Preview 165 predates this feature. Installation never runs these scripts. The only host calls in the VM are `plugin.run` and `plugin.inspect`, each with an explicit ID in the example's dependency closure. Each file must be a `.psy` program up to 64 KiB with at least one supported host call. A rejected call fails the check even if the example catches the exception. Limits include 100,000 steps and five seconds per script, 64 files, 128 host calls, 2,048 ticks and 128 million guest fuel units across the graph.

Use the isolated profile to validate runnable samples such as the following authoring probe.

```js
const reply = await call("plugin.run", {id:"phase",tick:65,args:[30]})
if (reply.report.result.value !== 5) throw new Error("unexpected phase")
return reply.report.result
```

## Resolve, update and roll back

The `game.packageLock` map pins a registry name, version, release SHA-256, runtime fingerprint, dependency ranges, approved permissions and any direct request. New pins include `source` with the engine range, exact ABI and target set. Direct files use the archive SHA-256 as identity. Local snapshots use the canonical index SHA-256, so two identical copies share an identity. A GitHub source retains the commit and index pin and hashes the normalized repository, path prefix and layout. Its kind distinguishes an offline mirror from a remote fetch. A refresh keeps the original source of an unchanged pinned release. Existing checkouts without the optional source record remain readable. Direct `game.set` edits to the lock are refused.

`rhythm@1.0.0` selects one exact version. `'rhythm@^1.0.0'` allows compatible minor and patch updates. Use `--sha256` to pin the selected ZIP and `--expected` to compare the current lock digest from `plugin list`. Existing slots remain pinned during install. A targeted update may advance its dependency closure. Updates without an ID consider all direct roots. The solver uses stable ID order and descending versions, checks at most 4,096 choices and refuses cycles, conflicting version ranges, ambiguous sources and implicit downgrades. Use `--registry` to choose a source when multiple registries offer the same ID.

```sh
./engine --session "$S" plugin update rhythm --base "$BASE" --dry-run
./engine --session "$S" plugin update rhythm --base "$BASE" --expected "$LOCK" --allow "$ALLOW" --key update-1
./engine --session "$S" plugin rollback "$PRIOR_REVISION" --base "$BASE" --allow "$ALLOW" --key rollback-1
./engine --session "$S" plugin remove rhythm --base "$BASE" --key remove-1
./engine plugin rollback "$PRIOR_GLOBAL_DIGEST" --global --allow "$ALLOW" --key rollback-global
```

Use the current base and the applicable grant map for each command. Pass grants only for IDs in the desired graph. Removal rejects an ID still needed by a dependent and drops dependencies that become unreachable. Project rollback revalidates the complete package set from an ancestor and preserves unrelated project edits. Global rollback uses an earlier actor-local digest. Check `plugin list --global` for the most recent 32 changes. A stale base, validation failure, denied permission or failing fixture aborts the edit. A revision pinned by a running simulation remains usable. Saved simulations still require their compatible guest and state layout.

## Keep a required input live during an update

An active document belongs to one exact package release. An explicit recook lets the engine recompile its source in the same edit that changes the package. The game can keep `extensionRequirements[id].input` enabled throughout.

1. Preview a project `plugin.package.update` or `plugin.package.rollback`. Review the new releases, permissions and authoring tools in the plan and package metadata. With read access, `details.activeInputs` lists affected source bindings including transitive packages. A response marked `review_permissions` has run no guest code.
2. Give `recook` an entry for each affected package ID. Include the **target archive** `sha256`, its `method`, the current `document` ID and the current source SHA-256 in `expected`. The input file ID defaults to `source`. Use `input` to override it and `args` for method-specific JSON. The top-level `expected` continues to mean the installed lock digest.
3. Preview with the reviewed `allow` map, inspect `details.recooked` and optionally pin `expectedCompiled` for each binding. Commit against the same base with a unique request key. Staging and retry work as for other edits. For rollback, pass `to` and the target archive SHA-256 from the ancestor. This recompiles the current document, preserving unrelated edits.

This Psychoscript example receives the approved update proposal, permission map and archive digest. The same requests work in the CLI and MCP.

```js
const {proposal, allow, sha256} = ctx.input
const op = "plugin.package.update"
const plan = {...proposal, id:"vfx", base:ctx.revision, sha256}
const review = await call(op, {...plan, dryRun:true})
const bound = review.details.activeInputs?.vfx
if (!bound || bound.sha256 !== sha256) throw Error("Review the changed package plan")
const {document, expected} = bound
const recook = {vfx:{document, expected, method:"create", sha256}}
const request = {...plan, allow, recook}
const preview = await call(op, {...request, dryRun:true})
if (preview.details.status !== "preview") throw Error("Review the permission map")
recook.vfx.expectedCompiled = preview.details.recooked.vfx.compiled
return await call(op, {...request, requestKey:ctx.task+"/update"})
```

Recooking needs project read, stage and execute access plus the normal commit and local path grants where applicable. Grant checks and package tests precede authoring. The sandbox receives one verified JSON document and only the additional pinned inputs selected by the caller. Methods share a ceiling of four billion fuel, each within its own limits. A method must return the same JSON `source` and a binary `config`. The host binds emitted binary products to declared GPU slots and verifies sizes and fingerprints. It keeps the original asset references and distribution restrictions. The receipt records code and request hashes, compiled digest, product hashes, sizes, memory and fuel. The operation publishes one project revision or leaves the previous one untouched. No intermediate artifacts become project files.

### Rebuild an input that depends on mesh or texture files

Supply `recook.<package>.files` only when the method also needs project assets. Each of the one to seven rows has a tool input `id`, a project `asset` ID and the lowercase `sha256` returned by `asset.inspect({id,verify:true})`. The document already occupies one file slot. Use unique file labels, including the document label. Asset IDs can differ from tool labels. The document dependency digest and the SHA-256 of the cooker input serve different checks.

Insert this block after constructing `recook` above when the caller has authorized the specific file bindings in `ctx.input.bindings`.

```js
const files = []
for (const {id,asset,sha256} of ctx.input.bindings) {
    const source = await call("asset.inspect",{id:asset,revision:ctx.revision,verify:true})
    if (!source.asset.distribute || source.asset.digest !== bound.assets?.[asset] ||
        sha256 !== source.sha256) throw Error("Review asset "+asset)
    files.push({id,asset,sha256})
}
recook.vfx.files = files
```

The first review exposes `activeInputs.<package>.assets` for documents with dependencies. Supplying an unrelated asset, private artifact or path fails even when the bytes match a listed source. The permission review checks references and byte limits without invoking the new package. The authorized preview and commit both verify the current blob, input SHA-256, declared MIME types and packet size. All additional asset bytes together must fit 32 MiB per edit. Each invocation must also fit its ordinary 32 MiB limit including the document and header. `details.recooked.<package>.files` identifies the verified inputs. The original provenance remains attached.

For a changed source schema, new asset dependencies or a tool requiring more input slots, create a private branch. There, clear the old binding, update the package, explicitly migrate and bind the source, restore any requirements and run project checks before merging. The original branch stays playable.

## Stage a release

```sh
./engine plugin publish --path target/signal --output target/releases \
  --allow '{"signal":["gpu.compute","gpu.frame","gpu.render","gpu.storage"]}' --key stage-signal
./engine registry add localbuild --source target/releases --key registry-local
./engine plugin inspect signal --registry localbuild
```

The command verifies the graph, writes `archives/signal-1.0.0.zip` and updates the local `index.json` atomically. The response contains `destination:"local"` and `uploaded:false`. Publish each dependency separately into the same output or make it available through a registered source. A changed file, including an example or README, requires a new version. The archive digest covers the entire ZIP. The runtime fingerprint covers the expanded manifest, granted permissions and compiled guest. A stable hash verifies content against a trusted pin. It does not authenticate the publisher.

A package contains up to 255 declared payloads plus `plugin.json` (127 payloads on SDK 191 and earlier). The manager enforces 2 MiB per file, 4 MiB expanded and 5 MiB archived. It validates relative paths, reads ordinary files and opens ZIP members in memory. Limits per snapshot are 256 entries, 2 MiB of index metadata and 64 MiB of archives. There are at most 32 registered sources per actor and service root.

## Register local or GitHub sources

To snapshot the engine-pinned official first-party plugin registry (`JackShort/PsychoEngine` at its verified commit and canonical `index.json` SHA-256), pass `--official` together with either `--online` or an offline `--mirror`:

```sh
pe registry add --official --online --key official-1
pe registry add --official --mirror "$SNAPSHOT" --key official-mirror-1
```

`--official` defaults the registry ID to `official` (pass a custom positional ID before `--official`, or `--id`, to register under another name) and refuses explicit `--source`, `--commit`, `--sha256`, `--prefix` or `--layout` overrides so the pinned coordinates cannot be silently redirected. Network access stays opt-in: `--official` still requires an explicit `--online` or `--mirror` (never both). In MCP and Psychoscript, call `registry.add` with `{"official": true, "online": true, "requestKey": "official-1"}`. When a newer engine release advances the pinned official snapshot, refresh it with `--expected "$CURRENT_INDEX_DIGEST"` and a new request key.

### Source checkout default (`checkout` / `--local`)

When running `./pe` from a source checkout (detected the same way `pe doctor` detects `checkout` mode: no `distribution.json` or `sdk.json`, with `Cargo.toml` and `plugins/`), package commands without a custom registry automatically prefer the checkout's local `plugins/` under registry name `checkout`. You can also pass `--local` (or `--registry checkout`) explicitly on `plugin search`, `plugin inspect`, `plugin test`, `plugin install`, `plugin update`, or `registry add --local --key local-1`.

- `--official --online` and `--registry official` continue to work identically so you can always test against the exact pinned GitHub `catalog::OFFICIAL` snapshot.
- Existing projects remain strictly pinned to their `game.packageLock` SHA-256, registry origin and permissions until explicitly updated via `plugin.package.update`.
- `pe doctor` reports `checkout.pluginsStale`, `checkout.stalePlugins` and `checkout.officialPinStale` whenever local plugin sources are newer than built `.wasm` artifacts or `index.json`, or when `index.json` differs from `catalog::OFFICIAL`. Run `./scripts/build.sh --plugins` to rebuild and re-stage stale local plugins into `target/plugins`.

For custom or local sources, use a local package directory, single ZIP, monorepo with `plugins/<id>/plugin.json` or directory containing `index.json` and `archives/`. Choose `--layout package`, `sources` or `index` to override detection. A local `sources` scan includes immediate `plugins/<id>/` folders with a `plugin.json`. Source projects that have yet to generate a manifest are skipped. Malformed manifests, links, inaccessible entries and mismatched IDs fail the snapshot. A source tree with no packages is rejected. Adding a source copies and verifies its content into the actor's private state. Repeat registration with a new request key and `--expected "$CURRENT_INDEX_DIGEST"` to refresh it. Optionally provide the new canonical index digest as `--sha256`. A changed ZIP under the same registry, ID and version is refused even after removal.

For a reviewed offline mirror, set `COMMIT` to its actual 40-character lowercase Git commit and `SNAPSHOT` to its index and archives directory.

```sh
./engine registry add official --source github:JackShort/PsychoEngine \
  --commit "$COMMIT" --mirror "$SNAPSHOT" --sha256 "$INDEX_SHA256" --key mirror-1
./engine registry remove official --expected "$INDEX_SHA256" --key forget-1
```

A mirror records the supplied commit as a declaration. It cannot establish its relationship to GitHub offline. The trusted index pin and archive digests verify its contents. For an individual repository, select `--layout package` and optionally `--prefix plugins/phase` to locate `plugin.json`. GitHub registry addresses also accept `https://github.com/owner/repository`. The online adapter requires an explicit `--online` in place of `--mirror`; it uses an authorized local GitHub CLI when available (supporting private repositories) and falls back to bounded public HTTPS (`raw.githubusercontent.com` and `github.com/.../releases/download/...`) for public repositories when `gh` is absent or unauthenticated. It reads a pinned index and retrieves individual `<id>-v<version>` release assets, or reads only declared source files for package layout. No credentials enter the project, export or registry records.

Removing a registry detaches it from discovery. Pinned archives stay in the private content store for offline testing and rollback. A new machine can play and export a checked-out project without that store. To re-run package fixtures, register a trusted snapshot that contains the pinned archive digests.

## Inspect a GPU plugin in play

Use either `runtime.query` or `runtime.capture` with a live attachment. [GPU extension documentation](extension-gpu.md) covers pass ordering, byte limits and resource formats.

```js
const frame = await call("runtime.query", {
  attachment: ctx.input.attachment,
  parts: ["renderer", "passes", "gameplay"],
  hdrPoints: [[0.5, 0.5]],
  gpuRanges: [
    {plugin:"signal",resource:"vertices",x:0,y:0,width:48,height:1}
  ]
})
return {stamp:frame.stamp, vertices:frame.gpuRanges[0]}
```

For a buffer, `x` and `width` are byte offsets and lengths aligned to four bytes, with `y:0` and `height:1`. Textures take rectangles in texels. Decode the base64 payload in little-endian order. Check the returned `tick` and `gpuFrame` against the corresponding stamp before comparing simulation and shader values. An absent resource reports its unavailability.

## Verified locally

Preview 165 passed a complete developer workflow using the pinned SDK launcher and standalone package tools. The SDK's 410-file manifest was identical before and after the checks. Two independent tutorial runs generated the same archive and state digest. The authored guest returned 42 in the authoring probe and in gameplay. All three tutorial packages installed from separately staged archives, exported, and produced matching headless and Wasm digests after playback, seek and restore. The SDK's C header produced the same 790-byte guest as the source checkout.

In the same run the exported player rejected tampering with the ABI, source identity, target set, permissions, dependencies and runtime fingerprint. The incompatible C migration still left the original project and live run available.

A local CI run used a separate development host with the isolated example API and the preview 165 player. Example programs exercised their own modules and declared dependencies. A test accessing registry information and another accessing an undeclared guest both failed. The full matrix exercised all three packages. The targeted rhythm check staged both rhythm and its phase dependency, then verified the resulting export. The workflow definition is prepared for a private runner with a matching SDK. These are local runs.

Earlier GPU and packaging checks used host and WebAssembly release pair 164.

* The package workflow exercised registry discovery, Psychoscript, MCP, legacy ABI 1, guest fixtures, update, rollback and offline web parity. The [index](../examples/plugin-registry/index.json) and the individual archives alongside it can be used without a network.
* The C guest check covered a byte-identical Clang and LLD rebuild against the public C header, installation from a detached global pin and equal simulation, save and seek results on the native host and exported Wasm player. At tick 9, the typed method returned 80 across two cells after eight completed updates. Candidate 1.1.0 passed standalone tests and failed project validation. The earlier simulation advanced to tick 10. A compatible update to 1.2.0 followed by rollback to 1.0.0 reproduced the original digest.
* The Chromium GPU check observed a generated triangle while installed and after removal through public browser attachment controls. The same camera saw center depth of 6.004 m with the plugin and 58.875 m after removal. The two captures were taken at ticks 48 and 46 in separate builds. The first showed moving vertex bytes and three plugin passes. The second had no corresponding passes or resource.

Run these from an engine checkout with a matching host, web player and the independently versioned packages in `plugins/`. The C check needs Clang with wasm32 and a Wasm linker. Use `--exact` for its pinned toolchain. The device check needs local WebGPU-capable Chromium.

```sh
cargo test --offline -p engine --lib packages::
python3 -B tests/plugins/plugin_packages.py --engine target/release/engine --web
```

GitHub transport tests use a local mirror and a simulated read adapter. These runs made no GitHub connections or uploads. The separate plugin repository includes its own catalog generation, CI definition and maintainer release tooling.
