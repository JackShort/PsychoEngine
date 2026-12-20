# Native authoring extensions

The engine can run a reviewed CPU query in a separate native process. A project can consume its output as a baked transform, an initial gameplay state value or a tested [simulation-v2](simulation-extensions.md) query. A native-only dependency blocks the web target. Opening a project, validating it, inspecting a pin, loading the browser player and rendering a film never launch the native program.

**This host requires trusted code.** The process has the local operating system user's privileges. The protocol bounds communication and elapsed time. It provides no filesystem, network or memory sandbox. Only approve a standalone, reviewed executable that performs pure computation, starts no descendants and has no external effects. The host can discard a proposed project change. It cannot undo operations a native program performed outside the protocol.

## Access and discovery

| Operation | Purpose | Launches a guest |
| --- | --- | --- |
| `native.inspect` | Inspect this revision or normalize an uninstalled candidate. Pass `sdk:"c"` to retrieve the [C SDK](../sdk/native/guest.h), [example](../examples/native/offset.c) and matching [Wasm query](../examples/native/offset.wat) in `host.files`. | Never |
| `native.install` | Pin a manifest, selected grants and web plan. Validate the operator approval and executable. | Never |
| `native.run` | Invoke one approved method on the active revision and return typed results, byte counts and elapsed microseconds. | Yes |
| `native.bake` | Run the declared bake, compare a second pass after reset and atomically write the mapped values. | Except in dry run |
| `native.verify` | Repeat each case and compare native results with an installed portable substitute. | Except in dry run |
| `native.remove` | Remove a pin and its proof. Retain baked scene data and any separately installed Wasm plugin. | Never |

Use `engine guide native`, `engine describe native.install`, Psychoscript `call("native.inspect", {sdk:"c"})` or the MCP `native_inspect` tool. Each command uses the same registry. The MCP domain is `native`. The default session omits the native capability. Open a dedicated authoring session with `["read","stage","commit","execute","native"]`. The service's grant ceiling still applies. Inspection only needs read access. Removal uses the ordinary project edit grants so a project can drop a revoked dependency.

### Operator preauthorization

1. Review the executable and its dependencies independently. Measure the SHA-256 of its exact bytes and review the typed contract. The project identifies an artifact by digest and has no field for a host path or command.
2. Use `native.inspect` with `id` and `manifest` to see the normalized contract, required method grants, ordered fields, word counts, tokens and `candidate.manifestSha256`. This digest covers the ID and normalized manifest. Inspecting the candidate does not grant it permission.
3. The operator controls a private policy file **outside the project**. Only the process starting the local CLI service or daemon sets `ENGINE_NATIVE_POLICY` to its canonical absolute path. No operation can register an executable path or edit the policy. A native guest may run only under one matching approval for actor, canonical project root, extension ID, version, exact binary digest, contract digest and a superset of the project grants.
4. Put the separately reviewed executable outside the project as well. Use absolute canonical paths to regular single-link files. The policy must have no group or other permissions. The executable must be owner-executable, without set-ID bits or group/other write permissions. Neither file's containing directory may be writable by group or others. The policy holds at most 256 entries and 256 KiB. The launcher accepts native Mach-O on macOS and ELF on other supported Unix hosts, up to 64 MiB.

An illustrative operator record uses placeholders for independently verified paths and digests.

```json
{
  "version": 1,
  "allow": [{
    "actor": "local",
    "project": "/absolute/project",
    "id": "garden.offset",
    "version": "1.0.0",
    "binarySha256": "<sha256 of the reviewed binary>",
    "manifestSha256": "<sha256 of the reviewed id and manifest>",
    "executable": "/private/operator/guest",
    "grants": ["call.offset", "bake.transform"]
  }]
}
```

Compute the contract digest as SHA-256 of compact UTF-8 JSON for `{"id":id,"manifest":normalizedManifest}` with recursively sorted object keys and engine JSON number encoding. The normalized manifest contains defaults and sorted set members. The project pin also includes effective grants and delivery bindings. Use that pin for `expected`. The independent policy digest stays unchanged when a project reduces its grants. Changing the manifest or image requires a version change and new operator approval.

Every launch rechecks the policy and reads and hashes the image. The host writes only those verified bytes into a fresh private temporary directory and launches the copy with an empty environment, no arguments, a dedicated process group and that directory as its working directory. Use a self-contained executable that does not require adjacent files. The process receives binary standard input and standard output. Standard error is discarded. The host checks the close acknowledgement, EOF and successful exit, removes the private image, and terminates and reaps the immediate child on failure.

## Bake a transform

This Psychoscript example assumes a reviewed copy of the sample C guest, the operator approval above and a scene entity called `marker`. Supply the reviewed binary digest in `ctx.input.binary`. Use distinct request keys for each new intent.

```js
const id="garden.offset"
const vector={type:"vec3"}
const manifest={
  abi:1,profile:"native-process-v1",version:"1.0.0",
  binarySha256:ctx.input.binary,
  limits:{timeoutMs:700,inputBytes:8192,outputBytes:8192},
  capabilities:["bake.state","bake.transform"],
  methods:{
    offset:{mode:"query",params:{delta:vector,point:vector},results:{position:vector}}
  }
}
const web={kind:"bake",method:"offset",outputs:{
  position:{target:"transform",entity:"marker",property:"translation"}
}}
const installed=await call("native.install",{
  base:ctx.revision,id,manifest,web,grants:["call.offset","bake.transform"],
  requestKey:"register-offset"
})
const expected=installed.details.pin
const args={delta:[1.5,.25,-1],point:[2.25,1,0]}
const check=await call("native.run",{
  revision:installed.revision,id,expected,method:"offset",args,requestKey:"check-offset"
})
const applied=await call("native.bake",{
  base:installed.revision,id,expected,args,requestKey:"bake-offset"
})
return {position:check.result.position,revision:applied.revision,report:applied.details.report}
```

The example writes `[3.75,1.25,-1]` into the entity's local translation. Acceptable transform fields are `translation` and `scale` for `vec3` and `rotation` for a unit XYZW `quat`. A state binding such as `{target:"state",key:"origin"}` writes the typed output into `game.play.state.origin` and requires `bake.state`. It can contain a fixed-length array. Bind each declared output exactly once. A target field can have only one native producer.

For review, use `dryRun:true` to check authority, types and budgets without a process. Use `stage:true` to run an approved bake or comparison and hold the proposed result for `tx.commit`. The original revision is preserved after a failed process, validation error or stale base. Use `revision.revert` to undo a published change. Completed operations have normal request receipts. A guest must tolerate repeated computation after an interruption or concurrent edit.

## Deliver a portable query

Install a compatible [Wasm module](../examples/native/offset.wat) through `plugin.install` or a versioned package. Enable `game.play.sdk.version` 1 for gameplay method access. The portable manifest uses ABI 2, profile `simulation-v2`, both `headless` and `web` targets and the same version as the native manifest. Set `simulation.methods` to the exact enabled native signatures. Pure substitutes can import `psy_v2.param` and `psy_v2.result` with the usual `method.read` and `method.write` grants. They cannot attach systems, components, persistent state, channels or GPU passes.

The following snippet assumes that `garden.shift` is the installed Wasm query. Supply its BLAKE3 bytecode digest from `plugin.inspect` and a previously reviewed native manifest. If replacing an existing pin, pass `expected` from `native.inspect`.

```js
const id="garden.offset"
const installed=await call("native.install",{
  base:ctx.revision,id,manifest:ctx.input.manifest,grants:["call.offset"],
  web:{kind:"portable",plugin:"garden.shift",digest:ctx.input.wasmDigest},
  requestKey:"register-portable-offset"
})
const cases=[
  {method:"offset",args:{point:[2.25,1,0],delta:[1.5,.25,-1]}},
  {method:"offset",args:{point:[-.25,5,8],delta:[.25,-1,2]}}
]
return await call("native.verify",{
  base:installed.revision,id,expected:installed.details.pin,cases,
  requestKey:"compare-offset"
})
```

Cover each granted method with at least one case. The verifier executes two native passes with reset between calls and compares the canonical output words with the actual Wasm interpreter. The revision records the typed cases, results and fingerprint of the portable module, grants, manifest and any matching package pin. Matching tests establish agreement on those inputs only. Changing the module, lock, grants or contract invalidates that agreement.

Use the portable plugin's own public name at runtime. Headless play and the browser execute the same Wasm module.

```js
return {step(f){
  const args={point:[2.25,1,0],delta:[f.tick/16,.25,-1]}
  const sample=f.extension("garden.shift").methods.offset(args).position
  return {state:{sample},actors:{marker:{translation:sample}}}
}}
```

The source stores the pin under `game.nativeExtensions`. Inspection reports the dependency path and current proof status without starting either implementation. Web preflight rechecks all baked values and runs the portable tests from the proof. It reports `native_target` for unavailable or stale dependencies, including the path to the affected plugin. The cooker removes all native metadata before writing `world.json`. The player receives ordinary values and any separately installed portable module. The proof is revision data for reproducibility. Operator authorization is always external.

## Process ABI 1

All frame fields and payload words are unsigned 32-bit little-endian values. The host sends exactly one request at a time. The guest replies before reading the next request. The seven header words have fixed positions.

| Word | Request | Response |
| --- | --- | --- |
| 0 | ASCII bytes `OENG`, numeric 0x474e454f | Same |
| 1 | Version 1 | Same |
| 2 | 1 open, 2 call, 3 reset, 4 close | Request opcode with bit 31 set |
| 3 | Sequence starting at zero | Same |
| 4 | Method token for call, otherwise zero | Same |
| 5 | Payload length in words | Exact result width for successful calls, otherwise zero |
| 6 | Zero | Zero on success, 1 protocol, 2 method, 3 shape, 4 refusal or 5 failure |

Open sends the extension ID token, granted method count, then three words per enabled method in lexical name order. The triple gives the method token and the parameter and result widths in words. Tokens use 32-bit FNV-1a over exact UTF-8 name bytes. Method token collisions are rejected. Call sends fields in lexical name order. Reset clears temporary guest state before the next call. Close asks the guest to finish and exit. Lifecycle acknowledgements carry no payloads. Extra data, premature EOF, reordered frames, incorrect widths and unsuccessful exits abort the operation.

The method record uses the [same compiler-side field codec](../crates/world/src/plugins/simulation/exchange.rs) as simulation-v2. Signed integers use two's complement. `bool` uses 0 or 1. A finite IEEE 754 binary32 occupies one word, with negative zero canonicalized to zero. Vectors and unit XYZW quaternions use consecutive float words. Optional `count` creates a fixed-length sequence in array order. Optional numeric `min` and `max` apply to each scalar. Supply each input without a declared default. No raw pointers, host handles, scene references, host callbacks or persistent guest memory cross this interface. The guest owns its buffers until the call completes. Use portable simulation components and migrations for durable state.

A pin supports up to 16 methods, a method up to 64 fields per direction, a field up to 1,024 words and a record up to 4,096 words. Verification accepts 1–16 cases. Declared budgets cover the complete lifecycle, including repeats. They allow 128–262,144 bytes per direction and 10–2,000 ms from process launch through exit. Reading and validating the policy, hashing and staging the executable and checking portable Wasm run separately. Source limits are 64 KiB per manifest, 512 KiB per pin including proof and 16 pins or 2 MiB in total.

## Reproduce the checks

Build the host and browser player from matching sources. Use a fresh private test directory. The fixture compiles only the two reviewed C sources in this tree. It creates a dedicated test policy and state directory and discards any inherited native policy or daemon address. No installed settings, packages or network access are required.

```sh
python3 -B tests/native_extensions.py --engine target/debug/engine --out target/native-proof
node tests/native-extensions.mjs target/native-proof
cargo test --locked -p engine --lib native_extensions::
cargo test --locked -p world --features compiler --lib exchange::tests
```

The [public API test](../tests/native_extensions.py) exercises operator denials, omitted grants, a substituted binary, idempotent retries, staging and rollback, revocation and delivery. The [fault fixture](../tests/native-fixture.c) demonstrates timeout, refusal, incorrect framing, nonfinite or out-of-range output, differing repeats, failed close, trailing data and failed exit. All nine failures must preserve the earlier revision and proof. A deliberate subtracting Wasm method must also fail parity. The [browser test](../tests/native-extensions.mjs) checks the exported WebGPU actor, baked values, gameplay digest, seek and restore without a native host.

The macOS arm64 check completed 147 public requests, including 39 expected denials and all nine rollback cases. Build `4cf9d714b60a168a0604` verified 21 files. Three native and Wasm query cases agreed on every output word. The native comparison used six calls, five resets, 528 input bytes and 436 output bytes. Chromium 147 with Apple Metal on the Compact profile reproduced native digests at ticks 1, 27 and 61. The translated marker covered 3,801, 3,372 and 3,934 ID pixels respectively at 512 × 320. Seeking to 27 and replaying to 61 restored the same digests and serialized state. The fixture writes `proof.json` and `browser.json` inside the selected output directory.
