# Optional local game services

The trusted game host can opt into identities, lobby seats, high scores, release channels and versioned save slots. A standalone game starts without any provider or account. The built-in `local-v1` adapter stores these records in the project's private SQLite journal. Each authoring identity and service namespace has separate data. Browser peers have no service endpoint, database path, account credentials or authoring session. The engine never uploads diagnostics, shares recordings or sends background writes. Remote providers, identity verification across machines and public deployment are outside this implementation.

## Use the public operations

Every operation requires the `execute` grant. Use the same command names in Psychoscript, CLI and the MCP registry. The optional `space` defaults to `default`. Each logical change has its own durable `operation` ID. Each API call also has a `requestKey`. Repeating an identical request returns its original receipt. To inspect current status, use `network.services` with a query of kind `operation`.

```js
const space = "playtest"
const operation = "register-host"
await call("network.enqueue", {
  space, operation, requestKey: ctx.task + "/register",
  change: { kind: "identity", profile: "host", display: "North" }
})
const receipt = await call("network.flush", {
  space, operation, requestKey: ctx.task + "/commit"
})
return { receipt, state: await call("network.services", { space }) }
```

Enqueue persists the proposal and returns `pending`. Nothing flushes on its own. After process or session restart the same author can read `{kind:"pending"}` and flush a specific operation. A failed validation at flush leaves that write pending. Retry after the dependency is ready, or call `network.cancel` for the pending ID. A successful flush, cancellation or recorded conflict is final for that ID. A new request key cannot apply it twice. An ID cannot be repurposed.

### Write contracts

Use these objects as `change` in `network.enqueue`, then flush the ID.

| Kind | Fields and effects |
| --- | --- |
| `identity` | `profile`, `display`. Create or rename a local display identity. No sign-in is involved. |
| `lobby` | `lobby`, `build`, `host`, `seats` from 1 to 16. Reserve seat 0 for the host. |
| `join`, `leave`, `close` | Choose `lobby`. Join takes `profile` and zero-based `seat`. Leave takes `profile`. Close takes `host`. Occupied seats reject duplicate claims. |
| `score` | `board`, `profile`, integer `points`. Keep the highest score for each profile. Break ties by profile ID. The trusted host should submit a score derived from authoritative state. |
| `publish` | `channel`, `build`, `path` from `network.export` and `base` channel version, initially 0. Verify the package and atomically advance a local reference. The service sends nothing outside the machine. |
| `save` | `profile`, `slot`, `device`, `base` version and JSON object `data`. An empty slot starts at version 0. |
| `resolve` | `conflict` ID, current `version`, `keep` set to `current` or `incoming`. Resolve only after inspecting both versions. |

### Inspect and use a result

Pass the following `query` objects to `network.services`. Omitting the query reports counts, pending writes, unresolved conflicts and local access policy.

| Query | Result |
| --- | --- |
| `{kind:"pending"}`, `{kind:"operation",operation}` | Pending IDs in queue order, or status and receipt. |
| `{kind:"identity",profile}`, `{kind:"leaders",board,limit:10}` | Display identity or up to 100 ranked scores. |
| `{kind:"lobbies"}`, `{kind:"lobby",lobby}` | Open rooms with available seats, or the ordered player list and build. Pass those players to `network.join` after opening a compatible room. The simulation checks ownership independently. |
| `{kind:"channel",channel}` | Version, verified local package path, build and SHA-256. Pass `result.path` as `package` to `network.listen`. The listener separately verifies the game and seat layout before serving bytes. |
| `{kind:"save",profile,slot}`, `{kind:"conflict",conflict}` | Current version and payload, or both the incoming proposal and the current head. |

If two devices start from one save and produce divergent data, the first flush advances the slot. The second returns `status:"conflict"` and retains the proposal under its operation ID. The host can surface both versions to a player. A stale resolution fails if the head changed during review. Keeping the incoming branch creates a fresh version. Replaying the original conflicting request always returns its conflict receipt. A current query reports the resolution.

## Replace the local adapter

The [Rust contract](../crates/engine/src/network/services/mod.rs) exposes `engine::network::services::{ServiceAdapter, Change, Query, ServiceResult, dispatch_with}`. Supply a stable provider name to isolate its state and receipts. Implement `apply` to return a new local document and a small summary, and `read` to derive a response. The host owns the durable queue, consent boundary, package validation and session checks. A failed apply rolls back the document and leaves the write pending. Keep these callbacks bounded and free of external I/O. The [reference adapter](../crates/engine/src/network/services/local.rs) has no external credentials.

A change supports up to 64 KiB, a provider document up to 4 MiB, an apply result up to 16 KiB and a namespace up to 64 pending writes and 8,192 operation records. Save data stays local. The implementation does not automatically bind a browser save to a remote account or distribute a recording.

## Verification

[The public integration test](../tests/network-services.mjs) ran release host 151c against temporary After Hours build `5fa58aa9842fb082eabb`. The [portable record](evidence/network-services.json) contains the host and delivered manifest digests. A write survived session renewal. Read-only access and a duplicate seat were rejected. Concurrent local processes committed two different device proposals based on version 1. One advanced to version 2, the other created a conflict. The test changed the current head, rejected a stale resolution, chose the incoming proposal against the latest head and verified version 4 after a replay. It checked the package before and after publication, fetched the actual manifest over local HTTP, and compared the final CLI and MCP reports. All 18 operation records were settled. Two simulated device IDs and independent local connections exercised conflict semantics. A second run on release host `e50390a2eb6b` reproduced the same delivery hash and all queue, lobby, save and conflict results. Both runs used local storage and loopback HTTP.

```sh
cargo test --offline -p engine --lib network::services
NETWORK_SERVICE_REPORT=target/network-services.json node tests/network-services.mjs
```

Set `NETWORK_SERVICE_PROJECT` and `NETWORK_SERVICE_BUILD` to point at an existing After Hours checkout and sealed build. With no overrides, the test creates a build in the example project. It uses a new service namespace and removes its own temporary delivery package when complete.
