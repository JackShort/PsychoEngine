# Room depth

This page extends [multiplayer](network.md). It covers what bounds the size of a room, how a room survives the loss of its host, the datagram path next to the WebSocket, and `pe host`, a dedicated server that runs a room with no window and no operator.

## Rooms of up to 64 seats

`network.open` accepts one to **64 seats** (lifted from 16). An army game still gets one seat per authored army, so two to four.

```js
const seats = Array.from({ length: 64 }, (_, i) => ({ axes: ["p" + i] }))
const opened = await call("network.open", {
  build: ctx.input.build, seats, mode: "projected",
  diagnostics: "off", checkpointJournal: true,
  requestKey: ctx.task + "/open"
})
```

Every scaling bound moved together cleanly while keeping rooms of 1–8 seats and v1 lockstep recordings 100% compatible:

| Bound | Up to 8 seats | 9 to 16 seats | 17 to 64 seats | Why |
|---|---|---|---|---|
| Seats in `network.open`, `network.listen`, `lobby` service, `pe host --min-ready` | 8 | 16 | 64 | Driven by `MAX_SEATS = 64`. |
| Client IDs a room remembers | 32 | 36 to 64 | 68 to 256 | 4 per seat (min 32) for reconnects & replacements. |
| WebSocket peers (`ws` / `relay`) & WebTransport datagram sessions | 128 | 128 | 128 | 64 seats + up to 32 spectators + 32 join-screen slots. |
| Live connections (`ws` / WebTransport) | 256 | 256 | 256 | Covers handshakes & short HTTP asset requests. |
| Control input record | v1 flat (≤ 48 fields) | v1 flat (≤ 48) or v2 compact | v2 per-seat compact (`{"v":2,"seats":{...}}`) | Removes the 48 shared-axis bottleneck (up to 32 axes/seat, 512/tick) while keeping v1 recordings bit-identical. |
| Host simulation stepping (`diagnostics`) | `all` (default) | `all` (default) | `off` (default; 1 sim/tick) | Optional host diagnostic replicas (`off`, `sampled`, `all`) avoid `2N + 1` host stepping on large rooms, projected rooms, and `pe host`. |
| Journal storage | 8 MiB / 10,000 ops | 8 MiB / 20,000 ops | Checkpointed ring journal (`checkpointJournal: true`) | Periodic verified zlib state checkpoints + compacted tail survive indefinitely past 8 MiB without stalling; optional `retainRecording: true` archives tails in SQLite. |

### Quantize-once dirty tick slab & `0xB1` binary deltas

On each authoritative tick the server runs `TickSlab::capture` **once** (`O(dirty objects)`, not `O(objects * clients)`), quantizing dirty entity positions to millimetres, rotations to 32-bit smallest-three quaternions, scales, animation clocks (only when a clip is active), styles, parent NetIDs, and components into a shared flat arena. Per-seat emitters then perform cheap integer/bitmask diffs against each seat's baseline and emit `0xB1` binary delta frames over WebTransport datagrams and binary WebSocket frames (~5–10× smaller than JSON text). Older peers that do not advertise `binaryDelta: true` automatically receive JSON fallback frames.

### Compatibility

The handshake still reports `engine-local-v1` (adding `"mode": "projected"` only when `mode: "projected"` is chosen). Lockstep rooms of 1–8 seats keep their exact earlier budgets, v1 flat input records, and build/recording digests. Old recordings replay unchanged.

## Client-side prediction & reconciliation (`mode: "projected"`)

Under `mode: "projected"`, the server emits per-seat input acknowledgment cursors on both JSON projected deltas (`ackSeq`, `lastAckSeq`, `ackTick`) and `0xB1` binary deltas (via optional tail flag `FLAG_ACK_SEQ = 1 << 7`, appended after `commits` only when present so legacy decoders see bit-identical frames).

In `web/network.mjs`, `ProjectedPredictor` (wired automatically into `NetworkPeer` when `mode === "projected"`) keeps local movement responsive even at 80–150 ms RTT:

1. **Bounded ring buffer:** Unacknowledged local inputs `(seq, tick, dt, input, predictedPose)` are stored in a bounded ring buffer (`maxPending = 128`).
2. **Immediate local prediction:** `peer.send(...)` advances the local seat's visual pose immediately from local axes (`moveX`, `moveY`/`moveZ`, `jump`, `sprint`, or a custom `stepFn`) before the network receipt returns.
3. **Authoritative reconciliation & smooth damping:** When a projected delta arrives with `ackSeq`, inputs `<= ackSeq` are dropped and the authoritative entity pose is compared against the predicted pose at `ackSeq`. On divergence beyond `epsilon`, remaining unacknowledged inputs (`> ackSeq`) are replayed on top of the authoritative pose. Small visual error offsets (`<= snapThreshold`) are absorbed into `errorOffset` and exponentially decayed over subsequent animation frames (`peer.stepPrediction(dt)`) instead of hard-teleporting; large teleports snap immediately.
4. **Telemetry:** `peer.prediction` exposes `{pendingInputs, lastAckSeq, reconciliations, mispredictions, maxErrorM, smoothingOffsetM}` (also surfaced in `session.mjs` `inspect()`).

## Spatial server sharding & cross-cell actor handoff

Large persistent worlds using `cells.stream` cell boxes can partition authoritative simulation across multiple shard hosts under the optional `game.play.network.shards` schema (`ShardTopology` / `ShardRegion`, omitted on serialization when `None` so existing build digests never change):

```json
{
  "cellSize": 64,
  "hysteresisCells": 0.25,
  "ghostBorderCells": 1,
  "regions": [
    {
      "id": "shard-west",
      "min": [-2, -1, -2], "max": [0, 1, 2],
      "url": "https://west.example/room/",
      "wsUrl": "wss://west.example/room/ws"
    },
    {
      "id": "shard-east",
      "min": [1, -1, -2], "max": [3, 1, 2],
      "url": "https://east.example/room/",
      "wsUrl": "wss://east.example/room/ws",
      "datagram": { "url": "https://east.example:7777/room/wt", "certificateHashes": ["..."], "maxFrameBytes": 8800 }
    }
  ]
}
```

- **Topology validation:** Rejects overlapping authoritative cell cores, inverted or out-of-range bounds, duplicate shard IDs, non-finite hysteresis, and invalid URLs.
- **Hysteresis & authenticated handoff:** Each shard monitors seated actors against its core box expanded by `hysteresisCells` (preventing rapid boundary ping-pong). Crossing past the hysteresis margin into a neighboring shard's core exports an atomic `ActorHandoff` bundle (actor/entity ID, seat, cell-local and world pose, velocity, authoritative state/SDK component payload, `nextSeq`, `ackSeq`, handle generation, `handoffTick`, `expiresTick`, SHA-256 content digest) signed with RFC 2104 **HMAC-SHA256** (`shd1_...` token) and pushes `{kind: "handoff", shard, url, wsUrl, datagram, handoffToken, handoffTick, nextSeq}` to the migrating client.
- **Destination import & replay protection:** Destination shards verify the HMAC-SHA256 tag in constant time, content digest, target shard ID, sealed build, and expiry tick, rejecting tampered, expired, wrong-shard, or duplicate-replayed tokens while allowing idempotent network retries carrying the matching `attempt` key.
- **Read-only border ghosts:** Adjacent shards export and ingest read-only `GhostEntity` snapshots for entities inside neighboring `ghostBorderCells` rings. Ghosts merge into `TickSlab` (never overwriting locally authoritative entities) so players approaching a seam see neighboring-shard actors before crossing.
- **Browser client handoff:** Receiving `{kind: "handoff", ...}` in `web/network.mjs` redirects the WebSocket (and rebinds WebTransport datagrams if advertised), authenticates via `handoff_accept`, fetches the destination baseline while preserving local visual smoothness, replays unacknowledged local inputs from `nextSeq`, and increments `peer.handoffs`.

## Live room hot-patching

Running rooms can apply deterministic, synchronized non-structural patches (`network.hotpatch`) without disconnecting peers or restarting the match:

```sh
./pe network.hotpatch '{"session":"s_…","network":"net_…","requestKey":"balance/2","delayTicks":120,
  "patch":{"patchId":"balance-2","tuning":{"scoreMult":2},"tables":{"rewards":{"bonus":25}}}}'
```

`delayTicks` counts from the tick at which the command arrives, so it also works while the room's clock runs. Give the patch an `applyTick` instead to name the tick yourself. Without a `version`, a patch gets the next one. The result, and `hotpatches` in `network.inspect`, say when it applies and which players have refused it. `network.hotpatch.rollback` with the `patchId` cancels it before then.

- **Upfront atomic validation:** A `HotPatch` carries `patchId`, monotonically increasing `version`, future `applyTick > currentTick`, optional SHA-256 `digest`, and any combination of updated Psychoscript `scriptSource` / `scriptBytecodeB64`, `tuning` parameter overrides, and non-structural `tables` patches. Scripts are compiled and preflight-checked in the Psychoscript VM *before* scheduling; invalid scripts, bad digests, or past ticks are rejected atomically with zero mutation to the running room.
- **Games with libraries or behaviors:** `scriptSource` replaces the game script and is linked with the libraries and behaviors that `game.play.sdk` names. A sealed build contains those only in compiled form, so a room opened from one refuses the source and names the missing script. Send the `orders.psbc` of a build of the changed game as `scriptBytecodeB64` instead. It holds the whole program, within the 256 KiB of a patch. A program that the running match cannot take over is refused when it is scheduled, unless other patches are due before it.
- **Journaled determinism & standby parity:** Accepted schedules are recorded in the room journal (and preserved across ring-journal checkpoints), so standby replicas and restarted hosts apply the exact same patch at `applyTick` and arrive at the identical world digest.
- **Peer delivery & verification:** Scheduling broadcasts `{kind: "hotpatch", ...}` to all connected peers, and active applied/pending patches are included in `sync` / `sync_projected` baselines for late-joining and reconnecting peers. `web/network.mjs` verifies the canonical SHA-256 digest before activating tuning/table overrides at `applyTick`, reporting acceptance or mismatch rejection telemetry via `hotpatch_ack`.

### Limitations

- Live hot-patching supports non-structural updates (Psychoscript logic, runtime parameter/tuning overrides, and state/component table values). Adding or removing physics bodies, collision topology, or compiled plugin inputs still requires a new build and room restart.
- Cross-shard handoff assumes every shard in a `ShardTopology` shares the same sealed build and pre-shared `shardSecret` (≥ 16 bytes).

## Host migration

A room has one authority, the engine process that `network.listen` started. Host migration adds a second engine process, the standby, that follows the room and takes it over when the host stops answering. The room keeps its ID, its seats, its invitations, its join code and every committed tick.

A standby is a native engine, not a browser. A browser cannot listen for connections, and the authority's simulation, journal and bounds live in the engine. One of the remaining players runs the standby on their own machine next to their browser, or it runs on any other machine that can reach the host.

```js
// On the host's machine.
const host = await call("network.listen", {
  network, clients: ["alice", "bob"], transport: "ws", bind: "0.0.0.0:7777",
  standby: true, requestKey: ctx.task + "/listen"
})
// On a player's machine, in a copy of the same project with the same build.
const next = await call("network.standby", {
  host: host.wsUrl, token: host.standbyToken,
  transport: "ws", bind: "0.0.0.0:7778", takeoverSeconds: 5,
  requestKey: ctx.task + "/standby"
})
```

`standby: true` needs the `ws` or `relay` transport. `network.listen` then returns a `standbyToken`. Treat it like an invitation. `network.standby` takes the host's `wsUrl` and that token, plus the listener options of `network.listen` for the standby's own address: `transport` (`ws` or `relay`), `bind`, `publicUrl`, `allowOrigins`, `relay`, `relayToken`, `package`, `presentation` and `ttlSeconds`. `takeoverSeconds` is from 2 to 120 and defaults to 5.

### What the standby needs

- The room's sealed build, under the same build ID. Build IDs are derived from content, so the same project revision built by the same engine release gives the same ID. `network.standby` fails at once when the build is missing or its manifest differs.
- A project that does not already hold the room. The host's own project is refused. Use a second checkout or a copy made before `network.open`.
- For a playable page, a copy of the directory that `network.export` wrote, at the same `dist/` path. The host names the manifest digest, and a copy with other content is refused when the standby starts. Without `package` the standby still continues the room for players whose page is already loaded.

### How the room moves

1. The standby connects to the host's WebSocket and asks for the journal from the operation it holds. The host answers with at most 256 KiB of operations per reply. The standby applies each one to its own copy of the room and compares the world digest with the host's. It asks again every 100 ms. No world state crosses the link, only the inputs a restarted host would read from its own disk.
2. Each request carries the standby's own `url`, `wsUrl`, and optional WebTransport `datagram` metadata (`url`, `certificateHashes`, `maxFrameBytes`). The host validates and publishes them in the roster as `successor` (and in `{kind: "migrate", successor}` pushes), so browsers seamlessly rebind UDP WebTransport datagrams to the promoted host instead of degrading permanently to WebSocket. A successor that has not asked for 10 s leaves the roster.
3. When the host has not answered for `takeoverSeconds`, the standby stores the journal as a room of its own session, registers its listener and continues the clock interval that was running. `network.play`, `network.pause`, `network.inspect` and `network.close` then work in the standby's session with the `listener` that `network.standby` returned.
4. A browser whose host connection fails retries once, then alternates between the successor and the old host until one answers as the authority. A standby that has not taken over answers `503`. The browser sends its confirmed tick and that tick's digest with every `sync`. The new authority replies with tick deltas when it committed the same digest at that tick, and with a full baseline when it did not.
5. The browser sends again every input the old host accepted but had not yet passed on. Sequence numbers continue from the new authority's count, so no input runs twice. `peer.onmigrate` reports `{host, tick, rewound, resent, lost}`, and `peer.migrations` and `peer.lostInputs` count across the session.

Players present the invitations the old host issued. The standby never receives them. It receives a SHA-256 digest of each one and binds a seat to the first connection that presents a matching invitation. A promoted standby returns a `standbyToken` of its own, so a new standby can follow it.

### What can be lost

The standby is at most one poll behind the host, so up to about 100 ms of the newest committed ticks may exist only on the host that died. The new authority commits those ticks again. They come out the same when every input in them reaches it again, and may differ when an input was lost with the host or lands on a later tick. A browser that held such ticks receives a baseline and `rewound: true`, and sound and goal cues from the replaced ticks are not replayed. Inputs a browser still holds are sent again, as described above. An input is lost only if the new authority refuses it, for example because it named a tick that has passed.

A seat claimed through the lobby during the last poll before the host died is unknown to the standby. That player joins again with the join code.

### Two hosts at once

A standby can lose its link to a host that is still serving players. It then takes over while the old host lives. The promoted standby keeps reporting to the old host every 2 s, with its count of connected players, until the two agree:

- The old host yields when it has no connected player, or fewer than the standby has. It sends `{kind: "migrate", successor}` to everyone still connected and closes its copy of the room.
- Otherwise the old host keeps the room. A tie stays with the old host, which has the longer journal.
- A refused standby with no players closes its copy 10 s after taking over. A refused standby with players waits 75 s, because the old host can count a dead connection as a player for up to 60 s. If the old host still refuses then, the standby sends its players back and closes.

The copy that closes loses what happened on it after the split. Its players receive a baseline from the copy that remains.

`network.close` ends the room for the standby too. The host tells the standby before its listener stops, and the standby exits without taking over. Closing the host's session, stopping its process or losing its machine all count as the host leaving.

### Limits

- The browser fails over on the `ws` and `relay` transports. The loopback `http` and `tcp-json` transports serve one machine, where a second host adds nothing.
- A page served over HTTPS can only reach a successor with a `wss:` address.
- One standby follows a host at a time. A second one is refused while the first is reporting. A standby that the host refuses exits and never takes over.
- The standby replays the whole journal when it starts. Start it before a long match, not during one: `network.standby` waits 30 s for the standby to catch up.
- A failed takeover is recorded as a `network.promote.failed` event in the standby's project. A successful one records `network.adopt` and `network.promote`.

### Compatibility

The handshake still reports `engine-local-v1`. The additions are optional fields and new messages:

| Addition | Where | An older peer |
|---|---|---|
| `digest` in a `sync` request | Browser to host | An older host ignores it and answers as before. |
| `rewound` in a `sync` reply | Host to browser | Sent only with a baseline, which an older browser already applies. |
| `successor` in the roster | Host to browser | An older browser ignores it and does not fail over. |
| `{kind: "migrate"}` push | Host to browser | An older browser ignores a push that is not for its seat. |
| `standby` and `promoted` requests | Standby to host | An older host rejects the standby token as an unknown invitation. |

The journal format did not change. A promoted standby stores the same document the host held, and either engine can load it.

## Datagram transport

A `ws` listener can open a UDP port next to its TCP port. Browsers then send input and receive tick deltas as unreliable datagrams, and keep the WebSocket for everything that must arrive.

```js
const host = await call("network.listen", {
  network, clients: ["alice", "bob"], transport: "ws", bind: "0.0.0.0:7777",
  datagram: true, requestKey: ctx.task + "/listen"
})
// host.datagram: { url: "https://192.168.1.20:7777/<room>/wt",
//                  certificateHashes: ["<base64 SHA-256>"], maxFrameBytes: 8800 }
```

The UDP port takes the number of the TCP port when it is free. The exported page reads the same object from `transport.json` and needs no other setting. `NetworkPeer.connect` and `LobbyClient.open` take it as `options.datagram`.

### Why WebTransport and not WebRTC data channels

The browser client always dials an address the host or the relay published, and the host is a process that can listen. That is the shape of WebTransport: one HTTP/3 session from a browser to a URL. WebRTC data channels are built for two peers that cannot listen. They need an offer and an answer carried over some other channel, ICE candidates, and in practice STUN or TURN servers, and the server side is three protocols (ICE, DTLS, SCTP) where WebTransport is QUIC with the TLS library the engine already links. A browser also accepts a WebTransport certificate by its hash, so a host on a LAN address or on localhost needs no certificate from an authority.

WebTransport has costs. The page must be a secure context, so localhost or HTTPS. A browser without `WebTransport` keeps the WebSocket for everything, with no error. QUIC and HTTP/3 come from the `wtransport` crate, which brings `quinn` and a `tokio` runtime. That runtime is one thread that accepts sessions and reads datagrams. The room loop is unchanged.

### What travels where

| Frame | Path | Why it may be lost, repeated or reordered |
|---|---|---|
| `input` and its receipt | Datagram first. The same request goes out on the WebSocket when no receipt arrives within three round trips (80 to 400 ms). | An input names its sequence number. The host stores one receipt per sequence number and answers any repeat with it. |
| Tick delta while a clock runs | Datagram, when the seat has a session and the frame is at most 8,800 bytes. | A delta names the ticks it covers. The browser applies commits only in tick order and checks every digest. One that sees a gap asks for the missing ticks with `sync` on the WebSocket. |
| A delta that reports a clock starting, pausing or ending | WebSocket | It may be the last frame for a while, and nothing later would reveal its loss. |
| Handshake, baselines, roster, lobby, reconnect, host migration, media | WebSocket | These must arrive once and in order. |

A frame is the same JSON text the WebSocket carries. It is split over at most eight datagrams of 1,100 payload bytes, each with seven bytes of header: `0xD1`, a 32-bit frame number, this datagram's index and the count. The receiver puts a frame together from datagrams in any order and delivers it once.

### Why the simulation and the journal stay exact

The journal records what the room loop accepted, in the order it accepted it. A datagram is one more way for a request to reach that loop:

- A lost input never arrived, so it is not in the journal. The browser sends it again on the WebSocket with the same sequence number.
- A repeated input finds its receipt and is journaled once. Both end-to-end runs below finish with every sequence number acknowledged exactly once.
- Inputs cannot overtake each other. A browser has one input in flight per seat, and the room accepts sequence numbers only in order.
- A replica never skips a tick. It applies a delta only when the delta starts at or before its confirmed tick, and it checks the digest of every commit. Late and repeated deltas are ignored.

With two paths a snapshot can arrive after a receipt the host wrote later. The browser therefore moves its input counters only forward, except when a seat is renewed or a new authority takes over.

### Bounds

- 128 datagram sessions per listener and 256 QUIC connections including handshakes in progress. A connection over the limit is refused before its handshake.
- A handshake has 10 s. A session with no traffic for 10 s is closed, and the listener sends a keep-alive every 3 s.
- A session delivers at most 240 frames a second to the room. A receiver holds at most 16 unfinished frames of at most 8,800 bytes.
- Only the room's own `/<room>/wt` path is accepted, from the origins the WebSocket accepts.
- A session can be bound only to an invitation the room has already accepted on a WebSocket connection, so the room decides who is a player. The only request a session may carry is `input`.

The browser pings the datagram path once a second. After 3.5 s without any datagram it tells the host on the WebSocket to stop sending deltas into that path, and it tries the path again 15 s later.

### Diagnosing loss

`datagramLoss` takes 0 to 90 and drops that share of all datagrams in both directions, in a fixed pattern. Use it to see a game under loss on one machine. `peer.traffic` reports `datagram` (a session is bound), `datagramsSent`, `datagramsReceived`, `datagramPushes`, `datagramFallbacks` and `datagramRttMs`.

### Limits

- The relay forwards WebSocket frames only. `datagram: true` needs `transport: "ws"`.
- The datagram port is reached directly. Behind a reverse proxy the address is the host name of `publicUrl` with this machine's UDP port, and that port must be open.
- A standby opened with `datagram: true` advertises its validated `datagram` endpoint inside `roster.successor` and `{kind: "migrate"}` pushes, and browsers rebind UDP WebTransport datagrams automatically on failover (`peer.traffic.datagramRebinds`).
- The certificate is made when the listener starts, lives only in that process and is valid for 14 days. A listener lives at most one hour, and a [dedicated server](#dedicated-server-single-room-and-multi-room-pe-host) at most a day.

### Compatibility

The handshake still reports `engine-local-v1`. A listener without `datagram: true` opens no UDP port and behaves as before. `transport.json` and the result of `network.listen` gain an optional `datagram` object that older pages ignore. The WebSocket gains one optional client frame, `{"type":"datagrams","on":false,"invitation"}`. Peer messages are unchanged.

The engine gains two direct dependencies, `wtransport` 0.7.2 and `tokio`, and `Cargo.lock` gains 55 packages.

## Dedicated server (single-room and multi-room `pe host`)

`pe host` runs one or multiple isolated rooms in one process with no window, no player on that machine and no operator. It seals (or reuses) a build of each project, opens rooms with `diagnostics: "off"` by default (stepping 1 simulation per tick per room), exports the browser page, serves lobbies, and runs matches: players claim seats with the join code and ready up, the server keeps the clock running, and each room closes itself when the game is over or everyone has left.

```sh
# Single-room dedicated host (unchanged CLI compatibility)
pe host --project /srv/games/arena --bind 0.0.0.0:7777 --public-url https://play.example/arena/ \
  --join-code ARENA-2026 --room room.json

# Multi-room host on one TCP/TLS + WebTransport UDP port with server-projected mode
pe host --project /srv/games/arena --rooms 4 --mode projected --datagram \
  --tls-cert /etc/tls/fullchain.pem --tls-key /etc/tls/privkey.pem --drain-seconds 15
```

In multi-room mode (`--rooms N` or `--rooms-file FILE`), one shared `WsMux` listener mounts each room at `/<slug>/...` (`/<slug>/ws`, `/<slug>/wt`, `/<slug>/transport.json`) and serves a live discovery index at `GET /rooms.json` and readiness probe at `GET /healthz` (returning `503` once draining starts). Finished rooms unmount cleanly without disturbing sibling rooms on the same port.

| Option | Default | Meaning |
|---|---|---|
| `--project DIR` | required (unless all `--rooms-file` entries set `project`) | The game. The server opens a private session on it. |
| `--build ID` | a new build | Serve a build this project already sealed instead of sealing one. |
| `--room FILE` | the build's seats | A JSON object of `network.open` arguments (`seats`, `seed`, `mode`, `diagnostics`, `relevancy`, `checkpointJournal`, etc.). At most 64 KiB. |
| `--rooms N` | single room | Host `N` (1 to 32) isolated rooms (`room-1`..`room-N`) on one shared listener port, reusing one sealed build. Direct listener only. |
| `--rooms-file FILE` | single room | JSON array (1 to 32 entries, ≤ 256 KiB) of per-room objects (`slug`, optional `project`, `build`, `room`, `joinCode`, `spectators`, `minReady`, `mode`, `diagnostics`, `emptySeconds`, `lingerSeconds`, `intervalTicks`, `page`). |
| `--bind ADDR`, `--public-url URL`, `--allow-origin ORIGIN` | `0.0.0.0:7777` | The direct WebSocket listener, as in `network.listen`. `--allow-origin` repeats. |
| `--tls-cert FILE`, `--tls-key FILE` | plain HTTP/WS | Terminate TLS directly (PEM certificate chain + PKCS#8/PKCS#1/SEC1 private key) for `https://` and `wss://`. Direct listener only. |
| `--relay URL`, `--relay-token SECRET` | | Register with a `pe relay` instead of listening (single-room). Token can also come from `PSYCHOENGINE_RELAY_TOKEN`. |
| `--mode lockstep\|projected` | `lockstep` | Replication mode (`lockstep` or server-projected `projected`). |
| `--diagnostics off\|sampled\|all` | `off` | Host diagnostic replica mode (defaults to `off` on `pe host` for 1 sim/tick). |
| `--join-code CODE` | generated | The lobby's join code (single-room or `--rooms 1`). |
| `--spectators N` | 8 | Spectator slots, 0 to 32. |
| `--min-ready N` | every seat | Ready players that start the match, 1 to 64. |
| `--datagram` | off | Open the [datagram port](#datagram-transport) (shared across rooms in multi-room mode). Direct listener only. |
| `--standby` | off | Accept a standby for [host migration](#host-migration). |
| `--no-page` | page on | Skip the browser page. |
| `--ttl-seconds N` | 3600 | Listener lifetime, 30 to 86,400. |
| `--interval-ticks N` | 3600 | Ticks in each clock interval, 1 to 3,600. |
| `--empty-seconds N` | 60 | Close a started match after no player has been connected this long, 5 to 3,600. |
| `--linger-seconds N` | 30 | Keep a finished match readable this long before closing, 0 to 600. |
| `--drain-seconds N` | 15 | Graceful drain window (0 to 300 s) on `SIGTERM`/`SIGINT` (`Ctrl+C`/`Ctrl+Break` on Windows) in multi-room mode while active rooms close cleanly. |

The page goes to `dist/host-<room>` in the project and is removed when the server ends.

### How an unattended room runs

The listener loop decides on every pass, with the same clock that `network.play` sets:

- Before the match starts the lobby waits for as long as the listener lives. The first interval starts when the players are ready, as `autoStartTicks` does.
- When an interval finishes, the server grants the next one at once, never past the game's tick limit or the listener's own expiry. A clock paused with `network.pause` from the server's session stays paused. Each grant is an ordinary `network.play` event in the project, marked `autoStart`.
- A started match keeps running while everyone is away, for `--empty-seconds`. A player who comes back starts that time again. Then the room closes with reason `empty`.
- A game with a result, or at its tick limit, stays readable for `--linger-seconds` and closes with reason `ended`.
- A clock that failed, for example on a full journal, cannot be continued. The room closes with reason `stopped` after the linger time. So does a room whose grant was refused five times in a row.
- A listener that reaches its lifetime closes the room with reason `expired`.
- `SIGTERM` or `SIGINT` closes the room with reason `closed`, so players are told the game ended. A second signal ends the process at once with status 130. A killed server gives no notice, and a standby treats that as a lost host. On Windows, which has no `SIGTERM`, `Ctrl+C`, `Ctrl+Break`, closing the console window, logging off and shutting down ask for the same. Windows ends the process a few seconds after the last three, and `taskkill /F` gives no notice.

The server never writes to a seat. Players' inputs reach the journal exactly as on any host.

### Behind a relay

With `--relay` the server connects outbound and needs no open port. A relay grants a room at most its `--max-ttl`, 3,600 s by default. The server then ends with the relay's room and says so on stderr. Start the relay with `pe relay --max-ttl 86400` for a room that lives a day. `--datagram` needs a direct listener.

### With a standby

`--standby` works as on `network.listen`. A player's machine, or another server, runs `network.standby` with the first line's `wsUrl` and `standbyToken`. The standby receives the unattended settings with the rest of the lobby, so after a takeover it keeps granting intervals and closes the room by the same rules. A standby's own listener lives at most an hour, so a promoted room ends no later than that. For the page, copy the server's `dist/host-<room>` directory into the standby's project while the server runs, and pass that path as `package`.

### In the browser

The roster of an unattended room carries `dedicated: {emptySeconds, lingerSeconds}`. The page shows **Dedicated server** in the lobby, and a player in a room that has not started sees **Waiting for players** where a hosted room says **Waiting for host**. An older page ignores the field.

### Limits

- Multi-room hosting (`--rooms` / `--rooms-file`) and direct TLS (`--tls-cert` / `--tls-key`) require a direct listener (not `--relay`).
- A build sealed by the server comes from the project's checked-out revision.

### Compatibility

No protocol, journal or recording format changed. The roster gains the optional `dedicated` field. The lobby settings a standby receives gain an optional `dedicated` object: an older standby ignores it and continues the room as a hosted one that needs an operator, and settings written without it still load.

Unix signal handling comes from the `signal` feature of `tokio`, which adds `signal-hook-registry` 1.4.8 and `errno` 0.3.15 to `Cargo.lock`. Both are `MIT OR Apache-2.0` and ship their licence texts in their crate archives, which the release assembler reads, so `licenses/third-party.json` needs no record for them.

## Tests

```sh
./scripts/with-env cargo test --locked -p world --lib network_view
./scripts/with-env cargo test --locked -p pe-network --lib room
./scripts/with-env cargo test --locked -p pe-network --lib relevancy
./scripts/with-env cargo test --locked -p pe-network --lib codec
./scripts/with-env cargo test --locked -p pe-network --lib shard
./scripts/with-env cargo test --locked -p pe-network --lib hotpatch
./scripts/with-env cargo test --locked -p pe-network --lib services
./scripts/with-env cargo test --locked -p pe-network --lib journal
./scripts/with-env cargo test --locked -p pe-network --lib standby
./scripts/with-env cargo test --locked -p pe-network --lib datagram
./scripts/with-env cargo test --locked -p pe-network --lib ws
./scripts/with-env cargo test --locked -p pe-network --lib lobby
./scripts/with-env cargo test --locked -p pe-network --lib dedicated
./scripts/with-env node tests/unit/network-prediction-sharding.test.mjs
```

`ws` opens real WebTransport sessions against the listener from a Rust client. `lobby` checks the unattended clock and close rules, and `dedicated` the options of `pe host` and its room file.

The end-to-end suite starts real engine processes to exercise server-projected replication, redaction, parent-before-child ordering, `0xB1` binary deltas, multi-room `pe host` routing and `SIGTERM` drain, live failover datagram rebind, and networked 3D spatial audio worklet + occlusion wiring:

```sh
./scripts/build.sh
./scripts/with-env node tests/e2e/network-projected.mjs
```

Pass `projected`, `multiroom`, `migration` or `spatial` to run one part.
