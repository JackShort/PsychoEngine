# Portable WebAssembly plugins

For discovery, versioned archives, grants, dependency resolution, release staging and rollback, see [Agent plugin packages](plugin-packages.md).

For operator-approved CPU authoring in a separate process, see [Native extensions](native-extensions.md). That host can bake portable data or compare a native query against a simulation-v2 substitute.

For persistent systems, typed per-entity components, forces, inspection, channels and native guest bindings, see [simulation-v2](simulation-extensions.md). This page describes the compatible integer-v1 profile.

A scripted game can call small, versioned Wasm modules from Psychoscript. Native headless runs and browser play use the same pinned Wasmi interpreter, eager translation and fuel accounting. Each call gets fresh globals and memory. Scripts retain any durable result in world or binding state. Browser hosts never instantiate these guests as JavaScript modules.

## Install a small function

Start from a game with `game.play` enabled. The following operation can join a `scene.patch` transaction, or call `plugin.install` directly with the same fields plus `base` and `requestKey`. Use `dryRun:true` to verify a module without changing a revision.

```json
{
  "op":"plugin.install",
  "id":"score",
  "manifest":{
    "version":"1.0.0",
    "abi":1,
    "profile":"integer-v1",
    "targets":["headless","web"],
    "imports":["psy_v1.arg","psy_v1.tick","psy_v1.emit"],
    "capabilities":["request.read","time.tick","result.write"],
    "limits":{"fuel":10000,"memoryPages":0,"hostCalls":3,"outputs":1}
  },
  "grants":["request.read","time.tick","result.write"],
  "wat":"(module (import \"psy_v1\" \"arg\" (func $arg (param i32) (result i32))) (import \"psy_v1\" \"tick\" (func $tick (result i32))) (import \"psy_v1\" \"emit\" (func $emit (param i32))) (func (export \"run\") (param i32) (result i32) local.get 0 call $emit i32.const 0 call $arg call $tick i32.add))"
}
```

Run `plugin.run` with `{"id":"score","args":[42],"tick":12}`. The isolated call returns `report.result.value` equal to 54 and `report.result.output` equal to `[1]`. The report includes fuel and host-call counts. The count of input arguments is passed as the sole parameter to the exported function.

```js
function step(f) {
  const quote = f.plugins.total
  if (f.tick === 1) return {plugins:{total:{plugin:"score",args:[42]}}}
  if (quote) return {state:{score:quote.value,words:quote.output}}
  return {}
}
return {step}
```

Each request key identifies the result on the next tick. The response contains `plugin`, `value` and `output`. Subsequent ticks discard unread responses. A trapped call rejects the entire tick, including other actor, state and event changes. Read the failure in `run.inspect` and restore a known recording after correcting the project.

## Bindings and capabilities

For a behavior, add `"plugins":["score"]` to its `game.play.sdk.behaviors` entry. Call `c.request("total",{type:"plugin",plugin:"score",args:[42]})` and read `c.results.total` on the next tick. An undeclared behavior cannot invoke the module. These results use the owner's SDK query mailbox. They never populate a different binding's mailbox.

The contract admits only the following host functions. Module imports, manifest declarations and the project's explicit grant list must agree. Unsupported permissions, excess grants, missing grants, undeclared imports and mismatched signatures fail validation, even for unused guest functions.

| Import | Capability | ABI and purpose |
|---|---|---|
| `psy_v1.arg` | `request.read` | `(i32) -> i32` reads a zero-based signed input word. An invalid index traps. |
| `psy_v1.emit` | `result.write` | `(i32) -> ()` appends one signed output word. |
| `psy_v1.tick` | `time.tick` | `() -> i32` gives the current 60 Hz simulation tick. |
| `psy_v1.seed` | `world.seed` | `() -> i32` gives the run seed's 32 bits. |

The required entry point is `run(argc: i32) -> i32`. A module may use integer arithmetic, internal functions and private wasm32 linear memory within its declared limits. This profile excludes floating-point operations, shared memory, tables, start functions, WASI, clocks, threads, files, sockets and engine object pointers. No guest can mutate the world directly. The simulation consumes validated Psychoscript changes.

## Budgets and revision binding

- Declare `version` as three unsigned decimal components, `abi:1`, `profile:"integer-v1"` and both `web` and `headless` targets. Native-only dependencies fail before publication.
- Supply either standard base64 `wasm` or `wat` source. WAT compilation is an authoring operation. Each binary may contain up to 128 KiB and each source up to 256 KiB. A game permits 16 plugins and up to 4 MiB of base64 code in total across both ABIs. See [project limits](plugin-budgets.md).
- Each request accepts up to 256 signed i32 words. A call may declare 1–250,000 fuel, 0–16 memory pages of 64 KiB, 0–1,024 host calls and 0–256 output words. Stack and recursion ceilings are 64 KiB and 128 frames. Stack overflow, out-of-range access, memory growth beyond the limit, fuel exhaustion and excess emissions trap.
- Each tick reserves the declared fuel before execution. The world and SDK batches each admit 16 calls and 1,000,000 reserved fuel. SDK calls also count toward the shared query limit. Fuel measurements remain diagnostic.
- `plugin.inspect` lists installed versions, BLAKE3 bytecode digests, declared imports, grants and host ceilings. Installation and removal accept an optional `expected` previous digest. Use `plugin.remove` together with removal of SDK dependencies. Code and grants are part of the simulation fingerprint. Changing them requires a new run.
- The source project and sealed world retain the validated binary and declarations. No network registry or native dynamic loading is involved.

`cargo test -p world --features compiler --lib plugins` covers undeclared capabilities, target and signature refusals, malformed memory, deterministic fuel, fresh instances, ownership, atomic traps and replay. The end-to-end checks in [levels.md](levels.md) exercise the same module inside a sealed browser build.
