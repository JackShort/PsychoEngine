# Room depth

This page extends [multiplayer](network.md). It covers what bounds the size of a room, how a room survives the loss of its host, the UDP port for the desktop player, and `pe host`, a dedicated server that runs a room with no window and no operator.

## Rooms of up to 1,024 seats

`network.open` accepts one to **1,024 seats**, numbered 0 to 1023. The limit is `MAX_SEATS` in [seats.blood](../packages/world/src/seats.blood). Each of the seats can own actors, send input, vote on skipping a cutscene, and is saved, restored and shown. In room records, rosters and messages a number is always a seat, and a spectator has `null`. An army game still gets one seat per authored army, so two to four.

```sh
# BUILD is a sealed build, the `build` that `job.wait` returns after `build.create`.
SEATS="$(python3 -c 'import json; print(json.dumps([{"axes": ["p%d" % i]} for i in range(64)]))')"
pe --session "$SID" network.open --build "$BUILD" --seats "$SEATS" --mode projected \
  --diagnostics off --checkpoint-journal true --key arena/open
```

Every scaling bound moved together cleanly while keeping rooms of 1–8 seats and v1 lockstep recordings 100% compatible:

| Bound | Up to 8 seats | 9 to 16 seats | 17 to 1,024 seats | Why |
|---|---|---|---|---|
| Seats in `network.open`, `network.listen`, `lobby` service, `pe host --min-ready` | 8 | 16 | 1,024 | Driven by `MAX_SEATS = 1024`. |
| Client IDs a room remembers | 32 | 36 to 64 | 68 to 4,096 | 4 per seat (min 32) for reconnects & replacements. |
| WebSocket peers in one room (`ws`, `relay`, `pe host`) | 2,048 | 2,048 | 2,048 | Every seat and every spectator a room can have (`MAX_ROOM_PEERS`), so a listener never fills up before its room does. |
| Live connections of a listener or relay | 2,305 | 2,305 | 2,305 | Per room: its peers and the connection of its host. 256 more (`TRANSIENT_CONNECTIONS`) cover handshakes and short HTTP requests. |
| Control input record | v1 flat (≤ 48 fields) | v1 flat (≤ 48) or v2 compact | v2 per-seat compact (`{"v":2,"seats":{...}}`) | Removes the 48 shared-axis bottleneck (up to 32 axes/seat, 8,192 in a room) while keeping v1 recordings bit-identical. |
| Host simulation stepping (`diagnostics`) | `all` (default) | `all` (default) | `off` (default; 1 sim/tick) | Optional host diagnostic replicas (`off`, `sampled`, `all`) avoid `2N + 1` host stepping on large rooms, projected rooms, and `pe host`. |
| Journal storage | 8 MiB / 10,000 ops | 8 MiB / 20,000 ops | Checkpointed ring journal (`checkpointJournal: true`) | Periodic verified zlib state checkpoints + compacted tail survive indefinitely past 8 MiB without stalling; optional `retainRecording: true` archives tails in SQLite. |

Each connection needs an open file of its own, so the system must allow the process as many: `ulimit -n` shows how many it may have, and `ulimit -n 4096` before the start allows a full room. A listener that runs out waits and takes the next connection when one ends.

### Quantize-once dirty tick slab & `0xB1` binary deltas

On each authoritative tick the server runs `TickSlab.capture` **once** (`O(dirty objects)`, not `O(objects * clients)`), quantizing dirty entity positions to millimetres, rotations to 32-bit smallest-three quaternions, scales, animation clocks (only when a clip is active), styles, parent NetIDs, and components into a shared flat arena. Per-seat emitters then perform cheap integer/bitmask diffs against each seat's baseline and emit `0xB1` binary delta frames over binary WebSocket frames (~5–10× smaller than JSON text). Older peers that do not advertise `binaryDelta: true` automatically receive JSON fallback frames.

### Compatibility

The handshake still reports `engine-local-v1` (adding `"mode": "projected"` only when `mode: "projected"` is chosen). Lockstep rooms of 1–8 seats keep their exact earlier budgets, v1 flat input records, and build/recording digests. Old recordings replay unchanged.

## Client-side prediction & reconciliation (`mode: "projected"`)

Under `mode: "projected"`, the server emits per-seat input acknowledgment cursors on both JSON projected deltas (`ackSeq`, `lastAckSeq`, `ackTick`) and `0xB1` binary deltas (via optional tail flag `FLAG_ACK_SEQ = 1 << 7`, appended after `commits` only when present so legacy decoders see bit-identical frames).

The [compiled predictor](../plugins/network/src/predict.blood) runs inside the player. `NetworkPeer` creates it automatically for a projected room. `ProjectedPredictor` is the browser adapter for that predictor and the player’s read-only collision queries.

1. The predictor keeps up to `maxPending` inputs, defaulting to 128. Each entry records the sequence, tick, elapsed time, local controls and predicted pose.
2. `peer.send(...)` moves the local visual pose before the receipt arrives. The packaged client uses the built-in movement rules. An embedding can supply a custom `stepFn` through the SDK.
3. When `ackSeq` arrives, the predictor compares the confirmed pose with the prediction for that sequence. It retires acknowledged inputs and replays the remaining ones when the error exceeds `epsilon`. `peer.stepPrediction(dt)` eases corrections up to `snapThreshold`. Larger corrections snap immediately.
4. Inspect `peer.prediction` or `inspect().prediction` for `pendingInputs`, `lastAckSeq`, `reconciliations`, `mispredictions`, `maxErrorM` and `smoothingOffsetM`.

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
- The [compiled room client](../plugins/network/src/client_room.blood) checks the destination, accepts the handoff and selects the inputs to replay from `nextSeq`. The browser reconnects the WebSocket, and a WebTransport session if the shard offers one. The peer fetches the new baseline and updates `peer.handoffs`.

## Live room hot-patching

Running rooms can apply deterministic, synchronized non-structural patches (`network.hotpatch`) without disconnecting peers or restarting the match:

```sh
./pe network.hotpatch '{"session":"s_…","network":"net_…","requestKey":"balance/2","delayTicks":120,
  "patch":{"patchId":"balance-2","tuning":{"scoreMult":2},"tables":{"rewards":{"bonus":25}}}}'
```

`delayTicks` counts from the tick at which the command arrives, so it also works while the room's clock runs. Give the patch an `applyTick` instead to name the tick yourself. Without a `version`, a patch gets the next one. The result, and `hotpatches` in `network.inspect`, say when it applies and which players have refused it. `network.hotpatch.rollback` with the `patchId` cancels it before then.

- Each patch names a `patchId`, increasing `version` and future `applyTick`. The room validates the patch and its digest before scheduling it.
- The Venom player applies `tuning` and `tables` at the agreed tick. The host can include a script digest in the schedule. To change the compiled gameplay implementation, build and serve a new game.

- **Journaled determinism & standby parity:** Accepted schedules are recorded in the room journal (and preserved across ring-journal checkpoints), so standby replicas and restarted hosts apply the exact same patch at `applyTick` and arrive at the identical world digest.
- A `hotpatch` broadcast and the `sync` or `sync_projected` baseline both feed the compiled player. It verifies the canonical SHA-256 digest, schedules tuning and table changes for `applyTick` and returns acceptance or rejection through `hotpatch_ack`.

### Limitations

- Changes to physics bodies, collision topology or compiled plugin inputs require a new build.
- Cross-shard handoff assumes every shard in a `ShardTopology` shares the same sealed build and pre-shared `shardSecret` (≥ 16 bytes).

## Host migration

A room has one authority, the engine process that `network.listen` started. Host migration adds a second engine process, the standby, that follows the room and takes it over when the host stops answering. The room keeps its ID, its seats, its invitations, its join code and every committed tick.

A standby is a native engine, not a browser. A browser cannot listen for connections, and the authority's simulation, journal and bounds live in the engine. One of the remaining players runs the standby on their own machine next to their browser, or it runs on any other machine that can reach the host.

```sh
# On the host's machine. NETWORK is the `network` that `network.open` returned.
pe --session "$SID" network.listen --network "$NETWORK" --clients '["alice","bob"]' \
  --transport ws --bind 0.0.0.0:7777 --standby true --key match/listen

# On a player's machine, in a copy of the same project with the same build.
# HOST_WS and STANDBY_TOKEN are the `wsUrl` and `standbyToken` that the host's `network.listen` returned.
pe --session "$SID" network.standby --host "$HOST_WS" --token "$STANDBY_TOKEN" \
  --transport ws --bind 0.0.0.0:7778 --takeover-seconds 5 --key match/standby
```

`standby: true` needs the `ws` or `relay` transport. `network.listen` then returns a `standbyToken`. Treat it like an invitation. `network.standby` takes the host's `wsUrl` and that token, plus the listener options of `network.listen` for the standby's own address: `transport` (`ws` or `relay`), `bind`, `publicUrl`, `allowOrigins`, `relay`, `relayToken`, `package`, `presentation` and `ttlSeconds`. `takeoverSeconds` is from 2 to 120 and defaults to 5.

### What the standby needs

- The room's sealed build, under the same build ID. Build IDs are derived from content, so the same project revision built by the same engine release gives the same ID. `network.standby` fails at once when the build is missing or its manifest differs.
- A project that does not already hold the room. The host's own project is refused. Use a second checkout or a copy made before `network.open`.
- For a playable page, a copy of the directory that `network.export` wrote, at the same `dist/` path. The host names the manifest digest, and a copy with other content is refused when the standby starts. Without `package` the standby still continues the room for players whose page is already loaded.

### How the room moves

1. The standby connects to the host's WebSocket and asks for the journal from the operation it holds. The host answers with at most 256 KiB of operations per reply. The standby applies each one to its own copy of the room and compares the world digest with the host's. It asks again every 100 ms. No world state crosses the link, only the inputs a restarted host would read from its own disk.
2. Each request carries the standby's own `url`, `wsUrl`, and its optional `datagram` offer (`url`, `certificateHashes`, `maxFrameBytes`, `protocol`). The host validates and publishes them in the roster as `successor` (and in `{kind: "migrate", successor}` pushes). A successor that has not asked for 10 s leaves the roster.
3. When the host has not answered for `takeoverSeconds`, the standby stores the journal as a room of its own session, registers its listener and continues the clock interval that was running. `network.play`, `network.pause`, `network.inspect` and `network.close` then work in the standby's session with the `listener` that `network.standby` returned.
4. A browser whose host connection fails retries once, then alternates between the successor and the old host until one answers as the authority. A standby that has not taken over answers `503`. The browser sends its confirmed tick and that tick's digest with every `sync`. The new authority replies with tick deltas when it committed the same digest at that tick, and with a full baseline when it did not.
5. The browser sends again every input the old host accepted but had not yet passed on. Sequence numbers continue from the new authority's count, so no input runs twice. `peer.onmigrate` reports `{host, tick, rewound, resent, lost}`, and `peer.migrations` and `peer.lostInputs` count across the session.

Players present the invitations the old host issued. The standby never receives them. It receives a SHA-256 digest of each one and binds a seat to the first connection that presents a matching invitation. It does receive the lobby: the join code, the limits, the names and who is ready. Spectators join again with the code. A promoted standby returns a `standbyToken` of its own, so a new standby can follow it.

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

A `ws` listener can open an encrypted UDP port next to its TCP port. Browsers and the desktop player send their input there, and the desktop player also hears where things are and carries voice. A lost packet then costs one packet, where a TCP connection would hold everything back until it came again.

```sh
pe --session "$SID" network.listen --network "$NETWORK" --clients '["alice","bob"]' \
  --transport ws --bind 0.0.0.0:7777 --datagram true --key match/listen
```

The result names the port, and holds an invitation for each player:

```json
{"invitations": {"alice": "peer_..."},
 "datagram": {"url": "https://192.168.1.20:7777/<room>", "port": 7777, "protocol": "pe-dtls",
  "certificateHashes": ["<base64 SHA-256>"], "maxFrameBytes": 65536, "player": "192.168.1.20:7777#<hash>"}}
```

A page of the room takes the offer by itself. Start the desktop player with `player` and the invitation:

```sh
PE_NET_HOST='192.168.1.20:7777#<hash>' PE_NET_INVITATION=peer_... PE_NET_ENTITY=p0 ./game
```

`PE_NET_HOST` takes an IPv4 address or `localhost`. What follows the `#` is the hash of the host's certificate, and without it the player does not connect. Each listener makes a new certificate. The invitation is a secret, so it comes from the environment only. `PE_NET_ENTITY` names the player's own entity.

The game in the player stands until the host's clock runs (`network.play`, or a lobby that starts by itself). The player then takes over the host's tick and stays a few ticks ahead of it, so that an input is there in time. It does the same after a long gap, and when it joins a game that is already running.

### How the port is protected

- Everything a player says is encrypted with DTLS 1.2 through OpenSSL. A listener without OpenSSL fails to start with `datagram: true`. There is no plain port to fall back to. On Windows OpenSSL is `libssl-3.dll` and `libcrypto-3.dll` beside the program. The build and the export put them there, and they load with the first encrypted connection.
- The host's certificate is its own, so no authority vouches for it. The offer names its SHA-256 hash, and a player compares the two before saying anything. Whoever changes the offer on its way can name a certificate of their own, so send the offer and the invitation over a connection that you trust: serve the page over HTTPS with `wss://`.
- A player first knocks with a signed STUN check. The name and password for it come from the hash in the offer. Anybody else gets no answer, and the port keeps nothing about them.
- The player needs no certificate. The invitation says who they are, inside the encrypted connection.

### Browsers

A page opens an ordinary WebRTC data channel to the port, unordered and without repetition. It needs no signalling server, no STUN and no TURN server, because the offer has everything that the browser has to know. This also works on a page without HTTPS.

Only inputs go there. An input whose answer does not come in time goes out again on the WebSocket with the same number, and the host counts it once. When the port cannot be reached, the page stays on the WebSocket and tries again after 15 s. `traffic.datagram` of the peer says whether the port is in use.

The page can use WebTransport when something else provides it, such as a proxy in front of the room. The `datagram` object given to `NetworkPeer.connect` or `LobbyClient.open` then says `"protocol": "webtransport"`, or names no protocol.

### What the port answers

Each message is a JSON text. The desktop player puts one into each encrypted datagram. A browser sends and gets frames split over at most eight messages of 1,100 bytes, each with seven bytes of header: `0xD1`, a 32-bit frame number, the index of this message and the count.

| Message | Answer |
|---|---|
| `{"type":"hello","invitation"}` | `bound`, and for a player of this room `seat`, `tick` and `running` |
| `{"type":"input","invitation","seq","tick","input"}` | `{"type":"state"}` with `tick`, `running`, `ack` (the last `seq` it took), `digest` (lockstep rooms only) and `poses` |
| `{"type":"req","id","invitation","message"}` | The answer of the WebSocket to the same `message`. Only `input` is allowed. |
| `{"type":"ping","t"}` | `{"type":"pong","t"}` |
| A voice packet | None. The other players on the port get it. |

- The invitation decides the seat. A message without a valid one changes nothing and learns nothing about the game.
- An input holds only the axes that the seat owns. Others are left out.
- Only the host's clock moves the game. An input for a tick that has passed counts for the next one, and one that comes twice counts once.
- `poses` holds only what the seat may see, its own entities first. When not everything fits into one datagram, the others take turns.
- Voice carries the seat of the player who sent it, whatever the packet says.

Handshake, baselines, tick deltas, roster, lobby, reconnect, host migration and media stay on the WebSocket.

### Bounds

- 256 connections on the port. One that has been silent for 10 s gives its place to a new one. When the port is full, one that has shown no valid invitation does so at once.
- 240 messages a second from each player. The rest is dropped.
- The port holds at most 64 unfinished frames of a browser, of at most 8,800 bytes. A larger input goes over the WebSocket.

### Diagnosing loss

`datagramLoss` takes 0 to 90 and drops that share of all datagrams in both directions, in a fixed pattern. Use it to see a game under loss on one machine.

### Limits

- The relay forwards WebSocket frames only. `datagram: true` needs `transport: "ws"`.
- The port is reached directly. Behind a reverse proxy the address is the host name of `publicUrl` with this machine's UDP port, and that port must be open.
- `port` takes the number of the TCP port when it is free, and another one otherwise.
- A standby opened with `datagram: true` names its own port in `roster.successor` and in `{kind: "migrate"}` pushes.

## Dedicated server (single-room and multi-room `pe host`)

`pe host` runs one or multiple isolated rooms in one process with no window, no player on that machine and no operator. It seals (or reuses) a build of each project, opens rooms with `diagnostics: "off"` by default (stepping 1 simulation per tick per room), serves the browser page that `network.export` wrote, serves lobbies, and runs matches: players claim seats with the join code and ready up, the server keeps the clock running, and each room closes itself when the game is over or everyone has left.

```sh
# Single-room dedicated host
pe host --project /srv/games/arena --bind 0.0.0.0:7777 --public-url https://play.example/arena/ \
  --join-code ARENA-2026 --room room.json --package dist/arena

# Multi-room host on one port with server-projected mode
pe host --project /srv/games/arena --rooms 4 --mode projected --package dist/arena
```

Pass `--tls-cert FILE` and `--tls-key FILE` (PEM) to serve `https://` and `wss://` directly. Without them the server speaks plain HTTP and WebSocket. You can also put a reverse proxy with TLS in front of it and pass its address as `--public-url`. A `pe` on Windows without `libssl-3.dll` and `libcrypto-3.dll` beside it refuses a certificate with `tls_unavailable`.

In multi-room mode (`--rooms N` or `--rooms-file FILE`), one shared listener mounts each room at `/<slug>/...` (`/<slug>/ws`, `/<slug>/transport.json`) and serves a live discovery index at `GET /rooms.json` and readiness probe at `GET /healthz` (returning `503` once draining starts). A page that cannot use a WebSocket sends its messages to `POST /<slug>/messages` with its invitation as `Authorization: Bearer`.

On `SIGTERM` or `Ctrl+C` the server takes no new players. Matches that are being played go on until they end, for at most `--drain-seconds`. Then the server closes every connection and exits. An option that the server does not know is refused, and so is a value that is not a number where one is needed.

| Option | Default | Meaning |
|---|---|---|
| `--project DIR` | required (unless all `--rooms-file` entries set `project`) | The game. The server opens a private session on it. |
| `--build ID` | a new build | Serve a build this project already sealed instead of sealing one. |
| `--package DIR` | no page | The directory in the project that `network.export` wrote for the same build and seats. |
| `--room FILE` | the build's seats | A JSON object of `network.open` arguments (`seats`, `seed`, `relevancy`, `checkpointJournal`, etc.). At most 64 KiB. |
| `--rooms N` | single room | Host `N` (1 to 32) isolated rooms (`room-1`..`room-N`) on one shared listener port, reusing one sealed build. |
| `--rooms-file FILE` | single room | JSON array (1 to 32 entries, ≤ 256 KiB) of per-room objects (`slug`, optional `project`, `build`, `package`, `room`, `joinCode`, `spectators`, `minReady`, `mode`, `diagnostics`, `emptySeconds`, `lingerSeconds`, `intervalTicks`). |
| `--bind ADDR`, `--public-url URL` | `0.0.0.0:7777` | The address to listen on, and the address players reach it at. |
| `--mode lockstep\|projected` | `lockstep` | Replication mode (`lockstep` or server-projected `projected`). |
| `--diagnostics off\|sampled\|all` | `off` | Host diagnostic replica mode (defaults to `off` on `pe host` for 1 sim/tick). |
| `--no-page` | off | Answer `GET /` with 404, for a server whose players load the page from elsewhere. The files a player needs (`world.json` and others) are still served. |
| `--allow-origin ORIGIN` | the origin of `--public-url` | A page from here may play too. Repeat it for several. A page of the server itself always may, any other gets `403`. |
| `--tls-cert FILE`, `--tls-key FILE` | no TLS | Certificate chain and private key in PEM. |
| `--join-code CODE` | generated | The lobby's join code (single-room or `--rooms 1`). |
| `--spectators N` | 0 | Spectator slots, 0 to 1,024. |
| `--min-ready N` | 1 | Ready players that start the match, 1 to 1,024. |
| `--ttl-seconds N` | 3600 | Listener lifetime. |
| `--drain-seconds N` | 15 | How long matches may go on after the server was asked to stop, 0 to 300. |
| `--interval-ticks N` | 3600 | Ticks between two saves of a running room, 1 to 3,600. |
| `--empty-seconds N` | 60 | Close a started match after no player has been connected this long, 5 to 3,600. |
| `--linger-seconds N` | 30 | Keep a finished match readable this long before closing, 0 to 600. |

### How an unattended room runs

The listener loop decides on every pass:

- Before the match starts the lobby waits for as long as the listener lives. The clock starts when enough players are ready.
- A started match keeps running while everyone is away, for `--empty-seconds`. A player who comes back starts that time again. Then the room ends.
- A game with a result stays readable for `--linger-seconds`. When every room has ended and waited that long, the server ends with reason `completed`.
- A listener that reaches its lifetime ends the server with reason `expired`.
- `SIGTERM` or `SIGINT` closes the connections and ends the server with reason `drained`. A killed server gives no notice.

The server never writes to a seat. Players' inputs reach the journal exactly as on any host.

### In the browser

The roster of an unattended room carries `dedicated: {emptySeconds, lingerSeconds}`. The page shows **Dedicated server** in the lobby, and a player in a room that has not started sees **Waiting for players** where a hosted room says **Waiting for host**. An older page ignores the field.

### Limits

- A build sealed by the server comes from the project's checked-out revision.

### Compatibility

No protocol, journal or recording format changed. The roster gains the optional `dedicated` field. The lobby settings a standby receives gain an optional `dedicated` object: an older standby ignores it and continues the room as a hosted one that needs an operator, and settings written without it still load.

## Tests

Build the native host and matching WebAssembly player before running the Node checks. The browser tests use the installed bindings, including the compiled seat controller, transport, page model, event cursor and scene planner.

```sh
./scripts/build.sh
./scripts/with-env node tests/unit/network-prediction-sharding.test.mjs
./scripts/with-env node tests/e2e/network-projected.mjs projected multiroom migration spatial
```

Run the process suite without arguments to include compiled gameplay, seat ownership, default controls, verified packages and voting. The listener binds to loopback and the tests use temporary projects.
