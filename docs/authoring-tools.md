# Installed authoring tools

A package can ship a **pure Wasm tool** that reads explicitly selected data, validates and compiles an editable asset, and returns a report and immutable products. A separate operation binds a product to a project revision. The agent decides what to inspect, compare and commit. The game ships the runtime module and the selected compiled input. The tool, receipts and editable documents stay in the authoring environment.

## Running a tool in a background job

Interactive `script.run` and queued `script.submit` resolve the same installed methods, release bytes and private library for a given actor, service root and state directory. A job stores its submitting namespace with the revision and grants. Use `plugin.package.list` and `plugin.tools` in the program, then pass the locked SHA-256 to `plugin.cook`. The job can use its installed packages without reading a checkout outside its project. The service still restricts new path-based operations in the job to that project. A different actor or service root has its own cache.

[The worker test](../tests/worker_namespace.py) checks both root configurations, job retries, library lookup and path access. Jobs queued before namespace recording continue to use their original project-scoped resolution.

## Package contract

The normal [package schema](../schemas/plugin.schema.json), release hash, lock, dependency checks, permissions and tests apply. Add `bin/cook.wasm` to `files` alongside the runtime module. Add this optional top-level `authoring` field in `plugin.json`.

```json
{
  "authoring": {
    "version": 1,
    "tools": {
      "compile": {
        "entry": "bin/cook.wasm",
        "description": "Validate a source document and emit its compiled input.",
        "inputs": ["application/json", "application/octet-stream"],
        "outputs": ["application/json", "application/octet-stream"],
        "limits": {"fuel": 1000000000, "memoryPages": 1024},
        "example": {"quality": "standard"}
      }
    }
  }
}
```

Each package may declare 1–32 tools. Tools can share one module. The authoring module supports no imports, WASI, start function, filesystem, clock or direct engine calls. Each invocation gets a fresh interpreter with a hard fuel and allocation ceiling. An approved runtime grant does not add an authoring import. The maximum is 4,000,000,000 fuel and 4,096 pages of 64 KiB. The default registry limit is 2 MiB per file, 4 MiB of package content, 5 MiB per archive. Keep large source content in the project.
## Wire format version 1

Export `memory`, `alloc(size:i32) -> i32` and `cook(ptr:i32, size:i32) -> i64`. The host writes the packet to `alloc`'s address. Return a packed unsigned value with the output pointer in bits 0–31 and its byte count in bits 32–63. The [Rust helper](../sdk/authoring/mod.rs) implements framing, allocation and output ownership. See [the VFX entry](../plugins/vfx/cook/lib.rs).

Packets contain a four-byte little-endian JSON header length, UTF-8 JSON, then the file bodies in header order. There is no padding. Both directions allow at most 32 MiB total and 1 MiB of header. Supply up to eight files with unique IDs. Each tool can allow `application/json`, `application/octet-stream`, `audio/wav` and `image/png`. Outputs must be nonempty, well-framed and valid for their declared type.

```json
{"version":1,"method":"compile","args":{"quality":"standard"},"files":[{"id":"source","mime":"application/json","bytes":17,"sha256":"<64 hex characters>"}]}
```

Return an object report and file list, or `{"version":1,"error":"field and reason"}`. An error or a trap leaves the project as it was.

```json
{"version":1,"report":{"count":1},"files":[{"id":"source","mime":"application/json","bytes":17},{"id":"config","mime":"application/octet-stream","bytes":64}]}
```

## Public workflow

Install a reviewed package in the project, then call `plugin.tools` with `id` or without a filter. Check the pinned `sha256`, declared media, limits and examples. Attach MCP to a specific session and enable the plugin toolset. Use the advertised `mcp` name, such as `pkg_vfx__describe`. A mismatched session, method or release is rejected. Generic `plugin_cook` remains available for clients that cache discovery.
The CLI accepts `engine --session SESSION plugin.cook --args -` with this shape on stdin. The session needs `read` and `execute`.

```json
{"id":"vfx","method":"report","sha256":"<reviewed release>","args":{"seconds":4,"params":{"flow":2}},"files":[{"id":"source","document":"falls"}],"requestKey":"verify-falls-1"}
```

Each entry in `files` requires an `id` for the tool and exactly one of `asset`, `document` or `artifact` for the lookup. Optional `sha256` checks the byte payload, distinct from the engine's content ID. Source documents are JSON. WAV and PNG assets keep their type. Other cooked assets arrive as octets. Artifacts retain their recorded media type. The host records the file origins, invocation arguments and output hashes. Read small JSON products via `artifact.read`. Binary and large products support offset and byte count.

For a new project with the VFX package installed, run this Psychoscript once through `script.run`. It returns a proposed edit for review.

```js
const vfx = (await studio().plugin("vfx")).methods
const result = await vfx.create({preset:"waterfall"})
const plan = {
  base:ctx.revision, id:"vfx", document:"falls",
  invocation:result.invocation.id, source:result.files.source.id,
  config:result.files.config.id
}
const review = await call("plugin.apply", {...plan, dryRun:true})
return {plan, review, cost:result.cost}
```

Call `plugin.apply` with the same plan plus a new `requestKey` to commit. Use `plugin.documents {id}` to list, `plugin.documents {id,document}` to read, and `expected` with the prior document digest to replace. The original invocation must target the same base revision, package and release. Use a new cook after an intervening change. A document holds a JSON object up to 512 KiB. The project can retain 256 with a combined 4 MiB ceiling. Use project asset or document inputs for edits. Private intermediate artifacts can be compared and evaluated without committing. Bind from a recomputed recipe with attributable project sources.
## Runtime binding

`source` is required. Supply `config` only for a runtime binding. Return the two products under exactly those names as JSON and raw octets respectively. For a compiled input, add `psy_v2.config` to `wasm.manifest.imports`, `config.read` to `wasm.manifest.capabilities` and the release's `permissions`. Authorize that grant during installation. In the simulation-v2 guest, call `config(0,0)` to learn the length. A zero-length input is unbound. Otherwise copy the **entire** value with `config(out,capacity)`. A short destination is an error. Validate the guest's own format and version before acting on the bytes.

One immutable input per guest is currently bound, at most 256 KiB per guest and 1 MiB for the project. Include your own index if one guest needs several records. `plugin.apply {base,id,clear:true,requestKey}` disconnects the input and retains the source. Removing a package releases its input, runtime and render graph. Keep optional provider lookups conditional. Scripts that depend on an extension can declare `play.extensionRequirements` to reject missing modules, missing inputs, changed method modes or missing passes before a project revision becomes playable.

To change a managed package while its document stays bound, use the [atomic recook option](plugin-packages.md#keep-a-required-input-live-during-an-update) on project updates and rollbacks. The host supplies the saved JSON to the reviewed tool, verifies source identity and compiles the replacement products inside one project edit. A `plugin_recook_required` error lists the affected input bindings before any authoring tools run.

Use `plugin.bake` for WAV and PNG outputs. Supply `base`, `id`, `invocation`, `product` (output name), `artifact`, a **new** `asset` ID, `author`, `license` and `requestKey`. A WAV may take `cue`. Distribution is off by default. The baked asset records its source chain. For distribution, editable recipe inputs are checked against their invocation digest and all inherited asset digests and grants. Missing, changed or restricted sources block the bake. A recipe built from conflicting versions of an asset must be refreshed. An authoring tool cannot award distribution rights.

### Project graphics

A package can use project-specific meshes, lookup tables and sprite sheets while keeping a single signed GPU graph. Pass a model or image by ID in `files`. Use the SHA-256 from `asset.import` under `details.sha256`, or call `asset.inspect {id,verify:true}` for an existing asset. `asset.digest` uses BLAKE3. A visual import can convert the original source to the engine model format, which gives the two files different hashes. For original PNG bytes choose `settings:{interface:true}`. A surface import produces a packed PBR resource.

Declare a read-only `product` on one GPU buffer per output. The guest emits each replacement as `application/octet-stream` together with `source` and `config`. All three kinds of output belong to a single invocation. For example, a graph whose buffer `forms` has `product:"geometry"` can bind a new mesh in Psychoscript.

```js
const bind = {base:ctx.revision,id:"vfx",document:result.report.id,
  invocation:result.invocation.id,source:result.files.source.id,
  config:result.files.config.id,buffers:{forms:result.files.geometry.id}}
if(result.files.sheet)bind.buffers.atlas=result.files.sheet.id
const check=await call("plugin.apply",{...bind,dryRun:true})
return {check,bind}
```

Set `expected` when replacing an existing document. Every emitted graph product needs its matching buffer key. The host rejects unknown slots, cross-invocation products, wrong product names and incomplete triangles before commit. Private preview bindings accept the same shape. A missing optional output uses the package initializer. `plugin.documents` includes the product name, actual size and SHA-256 of each replacement. After a clear or removal the exported build stays pinned to its original inputs.

The guest's `config` import still reads only the CPU plan. The input fingerprint covers the CPU plan and ordered GPU bindings. The project limit is 4 MiB across GPU products. Each must fit both its signed allocation and the 1,025 KiB per-buffer cap. See [project buffers](extension-gpu.md#project-buffers) for draw counts.

## Live replacement

Use [compiled input replacement](plugin-reload.md) to publish a recooked product without reloading unrelated guests. It covers static review, the control attachment, the private step, GPU staging and replay.

## Observation

Add `extensionQueries:[{plugin:"vfx",method:"stats",args:{emitter:245270637}}]` to `play.inspect`, `runtime.query`, `runtime.capture` or `render.sweep`. Up to 32 query calls share one committed tick and a 16 million fuel ceiling. Commands are refused. Inspect the returned tick, typed results and fuel for the read itself. See [live VFX inspection](../plugins/vfx/examples/probe-live.psy) for the corresponding presentation, GPU counters and sample ages.
## Checking a visual change

For each `render.sweep` tile, keep the `image` artifact ID in the session. Use `view.compare` with `left` and `right` set to those IDs. Supply `threshold` in display sRGB codes from 0 to 255. An optional `region` is `[x,y,width,height]` in pixels. The returned fraction and mean absolute difference describe image change. They do not by themselves establish a visual regression.

Require `conditionsMatch` before applying pixel tolerances. For individual sweep tiles the host checks saved profile and warm-up, device, browser, jitter, resolution, exposure, tick, lens, internal dimensions, seed, seat and command digest. It returns the build, candidate, simulation digest and frame identity of each side in `sweep`. Different candidate IDs or frame sequence numbers are expected for some comparisons. The caller must decide which authored inputs, builds and assets may change. Historical tiles without enough metadata are marked incompatible. Compare individual tiles before relying on a contact sheet.
