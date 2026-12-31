# Optional local game services

The trusted game host can opt into identities, lobby seats, high scores, release channels and versioned save slots. A standalone game starts without any provider or account. The built-in `local` adapter stores these records in the project's private SQLite journal. Each authoring identity and service namespace has separate data. Browser peers have no service endpoint, database path, account credentials or authoring session. The engine never uploads diagnostics, shares recordings or sends background writes. Remote providers, identity verification across machines and public deployment are outside this implementation.

## Use the public operations

Every operation requires the `execute` grant. Use the same command names in Venom scripts, the CLI and the MCP registry. The optional `space` defaults to `default`. Each logical change has its own durable `operation` ID. Each API call also has a `requestKey`. Repeating an identical request returns its original receipt. To inspect current status, use `network.services` with a query of kind `operation`.

```sh
pe --session "$SID" network.enqueue --space playtest --operation register-host \
  --change '{"kind":"identity","profile":"host","display":"North"}' --key host/register
pe --session "$SID" network.flush --space playtest --operation register-host --key host/commit
pe --session "$SID" network.services --space playtest
```

Enqueue persists the proposal and returns `pending`. Nothing flushes on its own. After process or session restart the same author can read `{kind:"pending"}` and flush a specific operation. A failed validation at flush leaves that write pending. Retry after the dependency is ready, or call `network.cancel` for the pending ID. A successful flush, cancellation or recorded conflict is final for that ID. A new request key cannot apply it twice. An ID cannot be repurposed.

### Write contracts

Use these objects as `change` in `network.enqueue`, then flush the ID.

| Kind | Fields and effects |
| --- | --- |
| `identity` | `profile`, `display`. Create or rename a local display identity. No sign-in is involved. |
| `lobby` | `lobby`, `build`, `host`, `seats` from 1 to 1,024. Seat 0 goes to the host. The host is a registered `identity`. |
| `join`, `leave`, `close` | Choose `lobby`. Join takes a registered `profile` and a `seat` counted from 0. Leave takes `profile`. Close takes `host`. A seat that is taken refuses a second claim. |
| `publish` | `channel`, `build`, `path` from `network.export` and `base`, the current version of the channel, 0 at first. Checks the export receipt and its stored manifest, and moves the channel to this package. Nothing leaves the machine. |
| `score` | `board`, `profile`, integer `points`. Keep the highest score for each profile. Break ties by profile ID. The trusted host should submit a score derived from authoritative state. |
| `save` | `profile`, `slot`, `device`, `base` version and JSON object `data`. An empty slot starts at version 0. The same data again changes nothing. |
| `resolve` | `conflict` ID, current `version`, `keep` set to `current` or `incoming`. Resolve only after inspecting both versions. |

### Inspect and use a result

Pass the following `query` objects to `network.services`. Omitting the query reports counts, pending writes, unresolved conflicts and local access policy.

| Query | Result |
| --- | --- |
| `{kind:"pending"}`, `{kind:"operation",operation}` | Pending IDs in queue order, or status and receipt. |
| `{kind:"identity",profile}`, `{kind:"leaders",board,limit:10}` | Display identity, or the best scores in order, 10 unless `limit` asks for up to 100. |
| `{kind:"lobbies"}`, `{kind:"lobby",lobby}` | Open rooms with their free seats, or the players by seat and the build. Pass those players to `network.join` after opening a room of that build. |
| `{kind:"channel",channel}` | Version, package path, build and SHA-256 of the manifest. Pass `result.path` as `package` to `network.listen`, which checks the files before it serves them. It fails when the package was exported again since. |
| `{kind:"save",profile,slot}`, `{kind:"conflict",conflict}` | Current version and payload, or both sides: the `proposal`, and the `current` save of the slot. |

If two devices start from one save and produce divergent data, the first flush advances the slot. The second returns `status:"conflict"` and retains the proposal under its operation ID. The host can surface both versions to a player. A stale resolution fails if the head changed during review. Keeping the incoming branch creates a fresh version. Replaying the original conflicting request always returns its conflict receipt. A current query reports the resolution.

## Replace the local adapter

The local adapter is `LocalGameServices` in [game_services.blood](../plugins/network/src/game_services.blood). `enqueue`, `flush` and `cancel` hold its rules, and [author_services.blood](../plugins/network/src/author_services.blood) connects it to the operations. A different provider replaces those two places. A failed flush leaves the write pending. The local adapter has no external credentials.

A change supports up to 64 KiB, a provider document up to 4 MiB and a namespace up to 64 pending writes and 8,192 operation records. Save data stays local. The implementation does not automatically bind a browser save to a remote account or distribute a recording.

## Verification

The public integration test ran release host 151c against temporary After Hours build `5fa58aa9842fb082eabb`. A write survived session renewal. Read-only access and a duplicate seat were rejected. Concurrent local processes committed two different device proposals based on version 1. One advanced to version 2, the other created a conflict. The test changed the current head, rejected a stale resolution, chose the incoming proposal against the latest head and verified version 4 after a replay. It checked the package before and after publication, fetched the actual manifest over local HTTP, and compared the final CLI and MCP reports. All 18 operation records were settled. Two simulated device IDs and independent local connections exercised conflict semantics. A second run on release host `e50390a2eb6b` reproduced the same delivery hash and all queue, lobby, save and conflict results. Both runs used local storage and loopback HTTP.

```sh
./scripts/with-env venom test --release plugins/network/src/game_services_tests.blood
```

It covers the queue, lobby seats, the order of a leaderboard, a save conflict and its resolution. `network_tests.blood` publishes an export to a channel.
