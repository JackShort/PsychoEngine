# Multiplayer

The Rust authority advances the same fixed-step world as local play. Every native client has a confirmed world and a separate speculative world. Browser players can join an exported game with its sealed WebAssembly simulation, WebGPU renderer, compiled interface, audio and controls. The host supports replaceable transports: loopback HTTP (`http`), message-only TCP (`tcp-json`), direct LAN/reverse-proxied WebSocket with server push (`ws`), and an outbound NAT-friendly room relay (`relay` paired with standalone `pe relay`). Only the server commits input.

The host can step explicitly or grant a listener a bounded interval of real-time play. Standalone single-player exports contain no listening endpoint. Hosted matchmaking and public account services remain outside the engine; `pe relay` provides a self-hostable zero-trust room relay for LAN and online play.

See [verification against P0-07 and chapter 18](#verification-against-p0-07-and-chapter-18) for measured results and open deployment requirements.

## Export and play a local game

Use [network-game.psy](../examples/programs/network-game.psy) with a sealed build. The same program works with different games and rosters. For example, save the following input for a Periastron build. Replace the build ID with the one returned by `job.wait`.

```json
{
  "build": "<build ID>",
  "path": "dist/local-flight",
  "players": [{ "client": "pilot" }, { "client": "systems" }],
  "seats": [
    { "axes": ["moveX", "moveY", "lookX", "lookY", "boost", "lift"], "entities": ["flight"] },
    { "axes": ["track", "fire"] }
  ],
  "effects": { "game.down": { "label": "Relay clear", "durationMs": 1700 } },
  "ttlSeconds": 300
}
```

Run the program with a private session for that project. The result contains per-player invitations. Keep it private.

```sh
target/release/engine --session "$SESSION" script.run examples/programs/network-game.psy \
  --key flight/launch --input "$(cat local-flight.json)"
```

1. Open `result.host.url` in two local browser windows. Enter the corresponding value from `result.host.invitations` in each window. Give players only their own invitation. The loopback address works on the host machine.
2. After each player sees the game, use the returned `result.network` and `result.host.listener` to start the clock. The following grant runs for 30 simulation seconds.
3. The pilot can move with WASD. The systems operator can hold F and Space together. Press F2 or open **Session** to see your controls, change game audio or disconnect. The host clock continues while the panel is open.
4. Select **Reconnect** in the same tab before the reservation expires. The client restores the same seat with a new generation. The previous invitation expires. If the tab was lost, the host can use `network.reconnect` for a disconnected seat and issue a fresh invitation with `network.listen`.
5. Pause the host clock with `network.pause`, schedule another interval with a fresh request key or end the room with `network.close`. Session and listener expiry also stop local access.

```sh
target/release/engine --session "$SESSION" network.play --network "$NETWORK" \
  --listener "$LISTENER" --ticks 1800 --key flight/play
```

For After Hours, choose a different build and path. Assign `["moveX", "moveY"]` to one seat and `["shoot"]` to another. Hold Space or the primary pointer button to charge, then release in the green zone. For an army game, omit `seats` and specify the zero-based army index in each player's `seat`. A player can also have `link` and `interest` settings. Use a build whose player supports the current portable interface and seat ownership.

For games that initialize local controls through menus, pass `seatMenus` as a list of semantic node IDs per seat. For Four Banners use `[["choose-oak","begin"],["choose-sun","begin"],["choose-river","begin"],["choose-thorn","begin"]]`. The browser follows this authored path before play and accepts local camera and selection changes. The authority has already committed the seat. No menu command can restart it or load a save.

### Game package and runtime

The packaged game uses the [compiled Rust player](../crates/render/src/network_client.rs) for the network client and simulation. The browser supplies device events, a clock, timers, sockets, asset transfers, the canvas and audio output. It also presents the lobby and the session dialog. The player decides what those controls can do.

- The [seat controller](../crates/render/src/network_client/seat.rs) filters the game's checked action map by the assigned axes and `ui` permission. It releases held controls on focus changes, limits queued interface events and waits at six unconfirmed submissions. A spectator can inspect the roster and change the camera. Claiming an open seat installs the server's new map before input resumes.
- The [room client](../crates/render/src/network_client/membership.rs) checks roster updates, reservations, reconnects, migration and shard handoffs. The server has final authority over seat ownership, input order and the clock. Reconnecting invalidates the previous invitation.
- The [page controller](../crates/render/src/network_client/page.rs) chooses prediction, polling, readiness, camera and recovery actions. The browser carries those actions out through the platform APIs. The compiled player also tracks committed events and filters duplicate deliveries across corrections.

`network.export` writes an opt-in local network package under a fresh `dist/` directory. It pins the source build and seat layout, adds the browser runtime and copies the cooked player, world, bytecode, renderer assets, portable interface, audio, credits and, if the build has them, the [finished path tiles](streaming.md#precomputing-named-cells) of a streamed world. A peer asks its host for those tiles only when the world has a `navigationCacheKib`, and bakes its own when the host has none. It excludes authoring credentials, invitations, project source and the host executable. `network.verify` checks the manifest against its local export receipt and checks the listed file digests. Reuse the package with another compatible room by passing its project-relative path to `network.listen` as `package`. A different build, seat layout or shell needs a separate directory. Serve this package through the local host. The ordinary static export remains independent.

The packaged interface accepts keyboard, pointer and mapped gamepad input. Authored touch controls use the same interface command path. Any seat with `ui: true` can send interface events; the server merges `uiEvents` from all such seats in seat order and tags each event with its originating `seat` index. The portable model exposes `seat`, `client`, `slot`, `generation`, `status`, `confirmed`, `serverTick`, `caption` and a small recent event list under `network`. The browser also announces committed captions in an accessible live region. Session actions affect the local view. The client cannot load an arbitrary save, restart the room or change the host clock.

Committed events have stable IDs. Each newly verified event is delivered through the document's `network-event` custom event once, even if prediction is corrected. Its detail includes the game event, ID and recovery indicator. The compiled mixer plays the game's audio cues. A bank with `graphMix.spatial` uses the predicted world for occlusion and the confirmed tick for playback. The audio worklet supplies the resulting stereo samples to the device. See [Spatial audio](spatial-audio.md). The optional `effects` map adds a caption or a game cue to a named event. Use the exact committed kind. For example, a game script that emits `release` produces `game.release` on the wire. Labels accept `durationMs` from 250 to 5,000. The audio mixer and captions skip transients more than 12 ticks old. A returning client still receives their committed event IDs. New players start at the current baseline without replaying historical sounds.

Import `inspect` from `./network-session.mjs` for a read-only browser report. It includes controls, interface semantics, clock, acknowledgment, speculative and confirmed ticks, renderer metrics, event counts, recovery, audio scheduling and errors. It excludes invitations. When a client outpaces its prediction allowance the status bar displays **Catching up**. A failed exchange offers a retry. A disconnected player sees the reservation deadline in host ticks.

## Larger rooms, server-projected replication, host migration, datagrams and dedicated servers

[Room depth](network-rooms.md) covers single-shard rooms up to **254 seats** (with versioned per-seat compact inputs, optional host diagnostic replicas via `diagnostics: "off" | "sampled" | "all"`, checkpointed ring journals past 8 MiB, quantize-once dirty tick slabs, multi-threaded per-seat projection, and `0xB1` binary deltas), host migration with **WebTransport datagram continuity**, and single-room or **multi-room `pe host`** dedicated servers with optional TLS termination and graceful drain. For multi-server world meshing across cooperating shards, see [Layer 2 multi-server world meshing](network-mesh.md).

### Server-Projected Replication (`mode: "projected"`)

The default deterministic lockstep/rollback mode (`mode: "lockstep"`, `engine-local-v1`) remains 100% intact for small/symmetric games and v1 recordings. Games with secret state, asymmetric visibility, nested scene hierarchies, or large player counts can opt into **Server-Projected Replication** (`mode: "projected"`):

- **Declarative visibility (`all | owner | team | serverOnly`):** Set `visibility` on a `Driver` or entity `Components` block, and optional per-component `componentVisibility` overrides on `Driver`. Set `team` on seats in `network.open`. The authority runs a single deterministic 60 Hz simulation and projects a filtered wire view per seat—never sending `serverOnly` data, another seat's `owner` state, or opposing-team components over the wire.
- **Spatial relevancy, LOS occlusion & dormancy (`play.network.relevancy` or `network.open` `relevancy`):** Configure `cellSize` (3D spatial hash grid cell width in metres), `radius` (interest radius), `occlusion` (optional physics raycast line-of-sight culling), `dormancyTicks` (skip unchanged/sleeping entities until dirty again), `byteBudget` (per-seat byte cap per tick), and `viewConeBoost` / `ownerBoost` / `starvationRate`.
- **Deterministic prioritizer & byte-budget pacing:** Each tick scores candidate entities deterministically by distance, view cone, ownership, and accumulated starvation across ticks, packing up to the per-seat byte budget so busy frames smoothly pace updates without overflowing QUIC datagram frames or starving distant entities.
- **Parent-before-child hierarchy ordering (Scene Graph ready):** Whenever a relevant entity has a `parent`, the parent is promoted into the view and emitted before its children in both JSON and `0xB1` binary deltas (and removals emit children before parents), so nested hierarchies never produce orphan children on clients.
- **Quantize-once tick slab & `0xB1` binary deltas:** Dirty entity transforms and visual properties are quantized **once per tick** (`O(dirty objects)`) into a shared flat slab (millimetre positions, smallest-three 32-bit quaternions, bitmask changed fields, varint IDs/ticks) and pushed over WebTransport datagrams or binary WebSocket frames (`0xB1` framing, ~5–10x smaller than JSON), with automatic JSON fallback for older peers.

## Optional host services

[Local service contracts and measured results](network-services.md) cover identities, lobbies, release channels, leaderboards, save conflicts and the durable write queue. The game host opts in through `network.enqueue`, `network.flush`, `network.cancel` and `network.services`. Single-player and local multiplayer both work with these services disabled.

## Reproduce the diagnostic check

Build Periastron, then start a private session. The Psychoscript example takes the sealed build ID returned by `job.wait`.

```sh
target/release/engine session.open --project "$PWD/examples/periastron" --key demo/open
target/release/engine --session "$SESSION" build.create --key demo/build
target/release/engine --session "$SESSION" job.wait --job "$JOB"
target/release/engine --session "$SESSION" script.run examples/programs/network-check.psy \
  --key demo/network --input "{\"build\":\"$BUILD\"}"
```

The example assigns movement to a pilot and the other controls to a systems operator. Each client runs the entire game. The two players share the existing ship. It checks a delayed input, correction to the server history and convergence before any intervention. Next it offsets one replica's `flight` presentation pose by 0.125 m at tick 18. The engine compares committed state before repair, locates the differing field and rebuilds that replica. The example verifies replay and event digests after repair. The server and original project never receive the transform change.

Add `--traffic` for a longer transport check. Two independent browser clients submit controls during 600 host ticks with seeded latency, jitter and 15% simulated loss in both directions. It checks per-peer event uniqueness, corrections from local checkpoints, acknowledged sequences, clock completion, identical recorded inputs and final convergence. Timings include the browser's sync, optional submission and prediction. They exclude the wait between polls. The actual wall clock determines which tick receives a live action. Repeatability is checked against the resulting recording.

## Author through the registry

Use the same names in the CLI, Psychoscript `call` and the MCP `call` tool. Load the `network` domain to expose the corresponding direct MCP tools such as `network_inspect`. The whole domain requires the session's `execute` grant. Every mutation needs a request key. Retry with the same key and arguments for the same intent. Use a new key for a new operation. A room belongs only to the creating session.

```js
const opened = await call("network.open", {
  build: ctx.input.build,
  seats: [
    { axes: ["moveX", "moveY"], entities: ["pilot"] },
    { axes: ["otherX", "otherY"], entities: ["copilot"] }
  ],
  snapshotTicks: 3, maxPrediction: 12, lagTicks: 24,
  requestKey: ctx.task + "/new"
})
const network = opened.network
for (const [seat, client] of ["one", "two"].entries()) {
  await call("network.join", {
    network, client, seat, handshake: opened.handshake,
    link: { seed: 14 + seat, latency: 2, jitter: 1, retry: 5, loss: 0.08 },
    requestKey: ctx.task + "/join-" + seat
  })
}
await call("network.input", {
  network, client: "one", sequence: 1, tick: 1, input: { moveX: 1 },
  requestKey: ctx.task + "/move"
})
const result = await call("network.advance", {
  network, ticks: 20, settle: true, requestKey: ctx.task + "/step"
})
return { network, result }
```

Use actor names and axis names from the project. The example above assumes two scripted characters. Projects can expose independent characters by reading different named axes, or assign subsets of a shared control surface. Declare one to **254 seats**. Rooms up to 48 total fields keep the v1 flat control record (100% compatible with v1 recordings); larger rooms or `compactInputs: true` / `mode: "projected"` automatically use versioned v2 per-seat compact input records (`{"v": 2, "seats": {...}}`) so each seat can own up to 32 axes (up to 512 active axes per tick). Multiple seats may opt into interface events with `ui:true`; the server merges all seats' `uiEvents` per tick in seat order and tags each event object with its `seat` index. An input replaces only the sender's held axes. An empty object releases that seat's controls. The server merges the resulting controls once per tick and validates them with the same game logic as local input. A client cannot supply entity state, choose another seat's axes or generate seat-assignment commands.

With no seat declaration a scripted game gets one seat using its declared controls. A journey has one walker. An army world uses each authored army's original ownership. A human seat suspends automatic orders for that army. A server-generated `take_seat` command records changes to the human seat set. The optional `controlledSeats` list is absent from single-player recordings. For a multi-army browser replay, build the player with current multiplayer support.

## Clocks, correction and diagnostics

| Operation | Contract |
|---|---|
| `network.open` | Pin simulation, build revision, manifest digest and seed. An omitted seed uses the game seed. Snapshot spacing defaults to 3 ticks, speculation to 12 ticks, reconnect grace to 180 ticks and historical queries to 24 ticks. |
| `network.join` | Reserve one zero-based seat for a stable client ID. A repeated claim fails. Pass the handshake to reject a different build or protocol. Late joins reconstruct a checked baseline at the current tick. |
| `network.input` | Pass `input` for a control map or `command` for an order. Sequence numbers start at 1 and increase by one. Send at most one request per future tick in increasing order. Optionally add `delayTicks` to this message only. Late input takes the next available tick. |
| `network.advance` | Step up to 3,600 ticks per request at 60 Hz. `settle:true` also gives reliable channels up to 600 transport ticks to finish delivery while simulation time is held fixed. Inspect `pending`, `converged` and `confirmedTick`. Future commands stay pending. |
| `network.play`, `network.pause` | Start a bounded interval on a live local listener, or stop the current interval at its next committed batch. See the clock section below. |
| `network.link` | Replace a client's transport settings. `latency`, `jitter` and `retry` are integer transport ticks. `loss` is a probability between 0 and 1. A fixed seed reproduces the same per-direction attempts, delays and drops for the same request sequence. |
| `network.inspect` | Inspect the server, or a client's `confirmed` or `predicted` world. Supply up to 64 JSON pointers in `fields`. Missing fields have explicit status. Larger values return a digest. |
| `network.actors` | Read paginated transforms. Set a client, `view:"replicated"` and `alpha` in [0,1] to interpolate the previous and current visible actor sets. |
| `network.history` | Select a client, a half-open tick range and a kind such as `traffic`, `replication`, `input`, `decision`, `prediction`, `rollback`, `divergence` or `repair`. Returns a cursor and a count of discarded rows. The latest 8,192 rows are kept. |
| `network.compare` | Find the earliest differing committed field before repair. Predicted differences have their own history. A repaired mismatch remains inspectable even when the clients have converged. |
| `network.inject` | Mark one future private replica tick as a diagnostic experiment. Add a finite offset to `translation.x`, `translation.y` or `translation.z` on a scripted actor, or X/Z of a formation. Up to 128 interventions. |
| `network.hotpatch`, `network.hotpatch.rollback` | Change the script, tuning or tables of a running room without disconnecting anyone, or cancel such a patch before its tick. See [live room hot-patching](network-rooms.md#live-room-hot-patching). |
| `network.query` | Resolve a scripted physics query against a past authoritative tick in the lag window. Return the sample tick, age and digest, leaving current state untouched. |
| `network.disconnect`, `network.reconnect` | Release controls, reserve the seat through the grace interval, then restore a fresh confirmed baseline with a new invitation generation. In-flight proposals are discarded and acknowledged inputs never run twice. |
| `network.recording` | Return the committed input record and event digest from an authority or confirmed client. Pass this recording and the same build to `sequence.validate` or `film.plan`. Request `lossless: true` for exact `recordingText` when crossing a JavaScript boundary. |
| `network.export`, `network.verify` | Export or check a local game with `network` and `path`. Export accepts optional `effects` and `seatMenus`. Verification returns the manifest SHA-256 and file count. |
| `network.listen`, `network.close` | Listen for selected `clients` (or omit `clients` when `lobby:true`) with an optional `ttlSeconds` (`5..=900` for loopback `http`/`tcp-json`, `5..=3600` for `ws`/`relay`). Choose `transport` as `http`, `ws`, `relay` or `tcp-json`. Pass `bind`, `publicUrl` and `allowOrigins` with `ws`, or `relay` (`ws://` / `wss://`) and optional `relayToken` with `relay`. Pass `lobby:true` (with optional `joinCode`, `maxSpectators`, `autoStartTicks` and `minReady`) for shareable join-code seat claiming, ready-up, live roster updates and read-only spectators. Browser transports accept a verified `package` or `presentation:true`. Close ends the room and leaves its diagnostics in the session. |

## What crosses the wire

Each recorded proposal names a sequence number and intended simulation tick. Omit the tick on submission for the next available slot after both the current server tick and the seat’s last request. Server rules decide acceptance. Snapshots acknowledge the last processed proposal. The receiver advances an independent confirmed simulation through the contiguous commands in each delta and checks both the state digest and event IDs for each tick. On a prediction error it restores the confirmed state, discards the speculative suffix and reapplies unresolved inputs. Each client publishes a committed event ID once. Under high latency it retains the last confirmed state and stops predicting at the configured bound.

A mismatch reports the first differing committed tick, system, entity and component. Use `first.path` in the `fields` array of `network.inspect`. It is a JSON pointer. The historical record preserves `expected` and `actual` from before correction. The flags `expectedPresent` and `actualPresent` distinguish a missing key from an explicit null. In a gameplay SDK world, a component change identifies its authored component name. A behavior change can also identify `generation`, `module`, `binding` and `timer`. For example, a timer for binding `echo` on actor `pilot` uses a pointer such as `/play/sdk/timers/pilot~1echo~1wait/due`.

Reported traffic counts serialized application bytes in each direction, including retry attempts. They exclude TCP and browser overhead. The deterministic loopback transport forces reliable ordering even when jitter reorders packet arrivals. A 100% loss setting leaves the channel stalled until a link change or reconnect. Diagnostics compare actual replica states at the same committed tick. They distinguish a speculation error from an intervention or implementation divergence.

At join time, `interest:{entity:"pilot",radius:20}` follows a moving anchor in world metres. A constant `center:[x,y,z]` works as well. Supply `ids` for an explicit filter. The server sends changed poses and removals and always includes a seat's own visible entities. Interest reduces presentation traffic. The deterministic clients still need the simulation and its command stream, so this design should not be used to hide secret game state.

A proposal can include `condition:{tick:52,observer:"pilot",target:"beacon",meters:4}`. On arrival the server reconstructs that tick from its own confirmed history and checks the distance in metres from an entity owned by the seat. A missing subject, stale observation or failed check rejects the proposal. A passing check still goes through the usual game rules. This can compensate for latency in a range-gated interaction while preserving all previously committed ticks.

### Replace the host transport

The [public Rust host contract](../plugins/network/src/host.rs) exposes `pe_network::{HostTransport, HostRequest, HostReply, run_local_host}`. An adapter declares an opaque `Ticket`, `name()` and local `address()`. Its `receive(wait)` returns an optional ticket and request within the time budget. Its `respond(ticket,reply)` queues the reply without blocking the clock. Keep both queues bounded. The request variants represent an invited JSON message, a request for a cooked file, or invalid framing. A reply has status, media type and immutable bytes. The adapter receives no session object.

A Rust host calls `run_local_host(db, session, args, adapter, ready)` with the same arguments as `network.listen`. The ready callback receives private listener information once. The runtime retains invitation checks, seat generations, the 32 KiB message bound, game logic, replay, pacing, package checks and expiry. The [HTTP adapter](../plugins/network/src/http.rs) and [TCP adapter](../plugins/network/src/tcp.rs) both use this contract.

With `transport:"tcp-json"`, each native connection sends one line of UTF-8 JSON, such as `{"invitation":"<private>","message":{"op":"sync","handshake":{...}}}`, followed by a newline. The response contains `status` and `body`, followed by a newline and connection close. TCP mode serves messages only. For a reconnect send `disconnect`, then `rejoin` with the handshake and a new random `attempt` string. If that reply is lost, repeat the exact request with the original attempt ID to recover the rotated invitation.

### Direct WebSocket (`transport: "ws"`) and Room Relay (`pe relay` + `transport: "relay"`)

For cross-machine LAN, Tailscale, or reverse-proxied online play, use `transport: "ws"` or `transport: "relay"` on `network.listen`. Both use RFC 6455 WebSockets (`ws://` or `wss://`), binary-framed media transfers, RTT pings, and non-blocking **server-pushed authoritative tick deltas** (eliminating client HTTP polling latency while keeping `HostTransport` isolated from sessions and databases):

- **Direct LAN / Reverse-Proxy WebSocket (`transport: "ws"`):** Defaults to `bind: "127.0.0.1:0"` for safety. Pass an explicit interface such as `bind: "0.0.0.0:0"` or `bind: "100.x.x.x:7800"` (plus optional `publicUrl: "https://..."` behind Caddy/Nginx/Tailscale Serve and `allowOrigins`) to accept remote browser peers on a single port serving static files, `transport.json`, HTTP fallback, and `GET /<prefix>/ws`.
- **Zero-Trust Room Relay (`pe relay` + `transport: "relay"`):** Run `pe relay --bind 0.0.0.0:7777 [--public-url https://...] [--token <secret>]` on any reachable machine or VPS. The game host connects **outbound** via `network.listen` with `transport: "relay"`, `relay: "ws://..."` (or `"wss://..."` via `rustls`), and optional `relayToken` — requiring zero open inbound ports on the host. The relay holds no game state, sessions, or authoring authority; it enforces bounded room/peer/frame limits and forwards opaque peer frames, HTTP asset reads, binary media, and server-pushed deltas until the host closes or TTL expires.
- **Connection limits:** Both listeners read at most 8 KiB of HTTP headers per request and cap live connections of any kind: 256 for a `ws` host (up to 128 WebSocket peers), and 129 per configured room plus 256 for `pe relay` (reported as `maxConnections` in its startup line). A connection past the cap receives `503` with `Retry-After: 1`.
- **Browser SecureContext on plain LAN (no TLS certs required):** Browsers require a secure context (`https://` or `http://127.0.0.1`) for WebGPU (`navigator.gpu`). Remote LAN peers without TLS can serve the exported `dist/` bundle locally on `http://127.0.0.1:<port>` and pass `?ws=ws://<host-or-relay>:<port>/.../ws` (or enter the WebSocket URL under *Remote host or relay URL* on the join screen). Static core assets load locally while live RPCs, server pushes, and `media/*` stream directly over the remote WebSocket.

```sh
# 1. Start the standalone relay on a LAN box or VPS
pe relay --bind 0.0.0.0:7777 --token "$RELAY_SECRET"

# 2. On the host machine (behind NAT), attach a room outbound
pe --session "$SESSION" network.listen \
  --network "$NETWORK" --clients '["pilot","systems"]' \
  --transport relay --relay ws://relay.example.com:7777 --relay-token "$RELAY_SECRET" \
  --package dist/local-flight --ttl-seconds 600 --key flight/listen
```

### Room lobby, join codes, spectators and live player roster

Pass `lobby: true` to `network.listen` (on `http`, `ws`, or `relay`) to open a shareable room without pre-minting per-player CLI invitations:

- **Join codes & share links:** Omit `joinCode` to auto-generate an unambiguous 8-character code (e.g. `H7KM-4XPQ`), or provide a custom 4–32 character alphanumeric code. `network.listen` returns `joinCode` and `shareUrl` (`<url>?code=<joinCode>`). Remote LAN peers using local SecureContext `dist/` can open `?ws=<wsUrl>&code=<joinCode>&name=<DisplayName>`. Unauthenticated `transport.json` advertises `lobby: true` / `spectators: true` without ever exposing the join code; invalid codes are constant-time checked and rate-limited (`403` / `429`).
- **Live seat claiming & roster pushes:** Browsers entering the lobby receive real-time seat occupancy, online presence, ready state and spectator updates over WebSocket push (`kind: "roster"`). Claiming an open seat commits an ordinary `network.join` entry to the room journal, mints a private `peer_...` token, and upgrades the same WebSocket connection into live gameplay.
- **Ready-up & host-authorized auto-start:** Seated players can mark **Ready** from the footer or the Session (`F2`) dialog. Pass `autoStartTicks` (`1..=3600`) and optional `minReady` (`1..=seats.len()`) on `network.listen` so the host automatically grants that real-time clock interval once every seated player (meeting `minReady`) is ready—keeping clock authority strictly host-controlled.
- **Read-only spectator mode & hot promotion:** Up to `maxSpectators` (default `8`, max `32`) browsers can watch live at 60 Hz with `spec_...` tokens. Spectators receive the exact committed tick deltas (or public `visibility: "all"` projections in `mode: "projected"`), WebGPU rendering, 3D spatial Web Audio and camera cycling (`[` / `]` or the camera selector) with zero mutations to the authoritative room or input journal, and server-enforced read-only isolation (`403` on input/ready). Spectators can leave cleanly or claim any open seat mid-match from the live roster dialog (`peer.claimSeat`) without reloading.

```sh
# Open a lobby room over a relay with auto-start when 2 players ready up
pe --session "$SESSION" network.listen \
  --network "$NETWORK" --transport relay --relay ws://relay.example.com:7777 \
  --relay-token "$RELAY_SECRET" --package dist/local-flight \
  --lobby true --max-spectators 4 --auto-start-ticks 1800 --ttl-seconds 600 --key flight/lobby
```

## Browser transport

Serve `network.mjs` alongside the matching `player.js` and `player_bg.wasm`. An HTTP or HTTPS import initializes the player before the lobby or invitation form opens. The same WebAssembly instance handles transport decisions and game calls. The adapter passes sockets, buffers and timers across this boundary.

`network.listen` takes an existing room, a `clients` array and optional `ttlSeconds` from 5 to 900. Open its local URL separately for each browser peer. Give each page only that client's invitation and the returned handshake. The host retains control of `network.advance`. An invitation expires when the room closes, the session ends, the client reconnects with a new generation, or the listener reaches its deadline.

```js
const { NetworkPeer } = await import("./network.mjs")
const peer = await NetworkPeer.connect(invitation, handshake)
await peer.send({ moveX: 0.8 })
peer.predict(peer.serverTick + 3)
const ack = await peer.sync()
const pose = peer.actor("copilot", 0.5)
peer.close()
```

For a Node test or an embedding that has already initialized the player, call `connectNetwork(player, module)` before constructing a transport. This uses the public bindings and the same compiled module that the game loads. The following setup assumes the three files are in the same folder.

```js
import {readFileSync} from "node:fs"
import * as player from "./player.js"
import {connectNetwork} from "./network.mjs"

const bytes = readFileSync(new URL("./player_bg.wasm", import.meta.url))
const module = new WebAssembly.Module(bytes)
player.initSync({module})
connectNetwork(player, module)
```

The player owns datagram fragmentation and reassembly, retries, replica baselines and prediction. `NetSession` keeps each peer's command history and replay state separate. The browser uses `WebSocket`, `WebTransport` or `fetch` to deliver the selected messages. See the [live peer tests](../tests/e2e/network-projected.mjs) for a Node client attached to a local listener.

The browser SDK also accepts a transport object with an asynchronous `exchange(message)` method instead of an invitation. The provided adapter posts JSON to the same origin. The local HTTP service exposes the player simulation, its sealed world and bytecode, and the peer protocol. It accepts `input`, `sync`, `disconnect` and `rejoin`. Implement `media(name)` for a custom renderer source and `authorize(invitation)` for credential rotation. Call `await peer.disconnect()` to reserve a seat and `await peer.reconnect()` before expiry. It cannot modify source, deliver arbitrary files, set the server clock or run authoring commands. The SDK starts with rendering disabled. A verified package enables rendering automatically.

Calls to `send` and `sync` on one peer execute in order, including concurrent submissions from different UI callbacks. A rejected submission leaves its sequence available to the next proposal. New input within an existing prediction recomputes that suffix. If a reply is lost, the browser repeats the identical message once, holding later inputs in order. The authority returns its original receipt even if the input already ran. `peer.retries` counts these attempts separately from the simulated packet losses. A replaceable transport can signal this condition by throwing an error with `retryable: true`. Input validation errors do not trigger a retry. After a prolonged connection drop, sync before making another proposal to pick up the server's sequence watermark. `peer.recording()` always returns the verified command history, even with speculative frames on screen. `peer.recordingText()` retains the exact serialized numbers for replay through another tool.

`peer.reconciliation` counts received baselines and verified delta commits. When the server moves beyond an intact prediction, the peer applies the extra commands directly to its visible game. `forwardTicks` counts those steps. The renderer can retain GI history in this case. `restores` counts full rebuilds from a confirmed recording and `restoreTicks` sums the replayed lengths. For scripted games, an ordinary correction seeks the last confirmed checkpoint, discards speculative controls and replays just the verified suffix plus pending input. `branches` counts successful local corrections. `rewindTicks` measures the speculative interval removed and `correctionTicks` counts reapplied server ticks. A missing checkpoint, incompatible player or changed digest triggers a full recording restore and increments `branchFallbacks`. Army and walker corrections use the verified recording. Use these counters together with `peer.corrections` when measuring a long session.

A gap longer than 180 confirmed ticks triggers a fresh baseline on sync. A returning peer receives up to 4,096 missed committed event IDs with `recovered: true` on each restored event. The cumulative `peer.eventGap` counts older IDs skipped by this limit. A late join begins at the current tick. `peer.eventOrigin` counts events that were already part of its initial baseline.

### Host a real-time interval

The host keeps the session and listener ID. Give the browser peers time to connect and load media, then issue the following through Psychoscript or the equivalent CLI or MCP calls.

```js
const started = await call("network.play", {
  network, listener: opened.listener, ticks: 600, requestKey: ctx.task + "/play"
})
return started.clock
```

Here `opened` is the result of `network.listen`. The call queues ten seconds of 60 Hz simulation and returns immediately. Choose 1 to 3,600 ticks within the remaining game and listener lifetime. `network.inspect` and browser `peer.sync()` expose `clock` with its ID, start, target, last committed tick, state and maximum scheduling lag in ticks. On the local server a monotonic clock schedules batches of three fixed steps, or up to six to catch up. The last batch drains replication. A slow device can extend wall time. The server executes every step in order, and ordinary recordings require no clock when replayed.

Stop early with `network.pause` and the room ID. Pass `clock: started.clock.id` to protect a newer interval from a stale stop. At most one clock can advance a room. Use `network.advance` while paused or after completion. `network.close` stops the room and listener. A crashed listener's lease can expire or the host can pause it. For reproducibility under simulated loss and jitter use explicit ticks. Wall-time arrivals can vary between live sessions.

Each browser can independently call `peer.sync()` and `peer.predict(peer.serverTick + 2)`. Use `peer.send(action)` to assign the next free input tick on arrival. The host alone starts and stops the clock. Peer submissions cannot request more simulation time.

### View a predicted game

Set `presentation: true` when calling `network.listen`. The listener then permits invited peers to read the build's cooked sky, materials, actors and geometry. It checks each file against the pinned manifest. Present the predicted state on a fresh HTML canvas or OffscreenCanvas.

```js
const view = await peer.attach(canvas, { width: 960, height: 540, compact: true })
peer.predict(peer.serverTick + 2)
view.draw()
const before = view.report()
await peer.sync()
view.draw({ alpha: 1 })
const after = view.report()
view.close()
```

Use `draw({camera,alpha,cut})` to override the game camera, set sub-tick interpolation from 0 to 1, or signal a discontinuity. Correction invalidates previous image history. The view never advances time or emits game commands. Read `displayed`, `confirmed`, `predicted`, `corrections` and the renderer statistics from `view.report()`. Use `view.resize(width,height,scale)` to set dimensions from 64 to 16,384 pixels and internal scale from 0.5 to 2, subject to device limits. `compact` defaults to true and uses 256-pixel material tiles. Standard loads 512 first and can then stream [optional 1K or 2K material pairs](material-detail.md).

The view loads the active level before its first draw. This traffic appears in `peer.traffic.mediaBytes`. On a level change, `view.ready()` returns false while the renderer prepares the destination using a private simulation copy. The last complete image stays visible. Read `view.level` for the resident scene. A packaged game requests `portable:true` and uses the compiled interface. The bare SDK leaves input, interface, audio and presentation pacing to its caller. Use a fresh canvas when reattaching after closing a view.

When `draw` receives no camera override, the compiled view selects the game camera or the scene fallback. A camera cut or corrected replica revision resets the relevant temporal history on the next draw.

## Persistence and limits

The room stores a versioned operation journal under the session's project database. Reopening the CLI reconstructs the worlds and verifies the authority digest. By default the server bounds an uncompacted journal at 8 MiB and 10,000 operations (another 10,000 for every further eight seats). Pass `checkpointJournal: true` on `network.open` to enable periodic verified state checkpoints and ring-compacted input tails so long or 64-seat matches never stall at the 8 MiB ceiling (set `retainRecording: true` to archive pruned tails in SQLite for full recording export). A room supports up to **254 seats** and remembers four client IDs per seat, at least 32. See [larger rooms](network-rooms.md#rooms-of-up-to-254-seats). A new client receives a verified input baseline (or projected baseline in `mode: "projected"`). Incremental packets carry a contiguous tick interval, state digests, pose/entity deltas (JSON or `0xB1` binary), event IDs and acknowledgments. Recovery does not accept saved world objects from the client.

This approach favors repeatability for local tests. Long histories increase reconstruction time. Large-scale internet operation, real-time scheduling guarantees and secret-state replication have not been qualified. The `network.recording` result pins the simulation bytes of the sealed build. Recompiling a historical source revision with a changed Psychoscript compiler can produce a different fingerprint. Always use the original build to validate an archived take.

## Verification against P0-07 and chapter 18

**P0-07 is verified on the local Rust authority and independent local clients.** The broader chapter 18 deployment and service requirements remain partial. This assessment covers the December 16, 2026 run.

### Diagnostic gate

| Required check | Result |
| --- | --- |
| Independent worlds and ownership | The pilot and systems operator ran separate copies of Periastron build `2717501c74fa07d693db`. Both inspected the same seat assignments. The pilot's speculative tick 1 included `moveX = 900` in fixed-point controls. The field was absent on the authority. |
| Prediction and reconciliation | The pilot's first input was delayed nine transport ticks. The native client recorded four corrections and a maximum position error of 0.538 m. Both clients matched the server at confirmed tick 16 before any injected fault. |
| Earliest committed difference | [The Psychoscript check](../examples/programs/network-check.psy) shifted one private replica by 0.125 m at tick 18. The engine identified system `presentation`, entity `flight`, component `Transform`, field `translation.x` and pointer `/play/poses/flight/translation/0`. The repaired mismatch remained inspectable. All three worlds agreed again at tick 28, including the command and event ledgers. Repeating the same requests reproduced the result. |
| Late arrival and interpolation | The independent diagnostics check used build `8073bb80a8873e974601`. One mismatch occurred at tick 5 and was observed first. Another occurred at tick 3 and arrived at tick 11. Comparison correctly chose tick 3. Both clients converged at tick 20. The measured midpoint of a remote pose was within 0.00000003 m of the arithmetic midpoint. |
| Seeded impairment and traffic | The 600-tick test applied three ticks of latency, two of jitter and 15% loss in both directions. Browser clients submitted 34 and 25 actions. Their simulated links dropped 48 and 35 state packets. Clients recorded 54 and 47 corrections with zero full-recording fallbacks during ordinary checkpoint repairs. Both reached the same server digest and recording. |
| Browser replicas | Two independent Chromium 147.0.7727.15 contexts lost and retried one reply, recovered after a 186-tick gap and matched at tick 346. Repeated sync delivered no duplicate events. Their verified recording drove a three-frame film preview. |
| Army seats | Four independent browser clients controlled Four Banners build `e56d81e897269b7c99b7`. One reconnected with generation 2. Five orders were confirmed through tick 48 with matching recording integrity. The read-only peer view retained the full scene. |

The reported traffic separates simulated packet sizes from actual HTTP application bytes. Clock-driven tests measure a local run. The 95th-percentile client update took 15.1 ms on each peer in this sample, excluding the wait between polls. The deterministic check repeats an explicit input schedule. The timing of live browser submissions depends on the local machine.

### Exported multiplayer games

On December 16, 2026, the public game test ran the same [Psychoscript launch program](../examples/programs/network-game.psy) for five projects. It used the CLI and the direct MCP `network_verify` tool, loaded each resulting package in independent Chromium 147.0.7727.15 contexts and played through the shipped controls. The host was release 148. Each sealed source included the Web146 player.

| Game and build | Browser result |
| --- | --- |
| Periastron `9923e2bd4bf64b725a5b` | Keyboard pilot and systems operator shared one ship. Each predicted separately before confirmation. With complete simulated link loss, one client held tick 118 while the host reached 134 and the player saw **Catching up**. A separate HTTP outage displayed **Try again**. Both peers matched at 138. |
| After Hours `d31ffaf2a1e5934297a7` | A keyboard guard moved while a pointer user charged and released the shot. The guard disconnected for 188 ticks. On rejoin the guard had recovered eight event IDs, including one basket. Earlier audio did not repeat. Both peers matched at 337. |
| Four Banners `3f3a5f00476e38e12712` | Four players selected formations 0, 6, 12 and 18 and issued independent orders. River used the follow camera and resumed the same army at generation 2. Four clients then advanced the battle to tick 980 on a live host clock. Each observed 135 committed events, including 74 morale events from tick 300 onward. |
| Witchlight `0b51737c94ea36e7d00f` | Three players split movement, casting and sprinting. The caster used a virtual gamepad. All three switched from the wood to the summit, received two kindling events and matched at 539. |
| Low Signal `eec1d845baaa23578c07` | A keyboard scout moved while an operator used emulated touch. They restored two breakers, repelled one encounter and triggered one escape. The pair matched at 472. |

All 13 clients converged with zero committed mismatches and zero duplicate audio events. Audio checks cover the running audio contexts, event delivery, scheduling and suppression of stale transients. They do not measure physical speakers. Controller and touch checks used Chromium emulation. All five independent single-player manifests excluded the network shell. Each temporary multiplayer package rejected a changed file before the test restored it.

A separate native transport trial confirmed two inputs through tick 25. Repeated input, disconnect and rejoin requests returned their original receipts. Reconnection invalidated the previous invitation. Across 24 local TCP exchanges the client sent 7,293 JSON bytes and received 30,521 bytes. Wall time from request setup to connection end measured 0.736 ms median and 2.945 ms at the 95th percentile. These local observations do not predict internet latency.

The game tests also exposed a pre-existing single-player HUD defect. An absolutely positioned text sibling of a top-level screen occupied the viewport. The interface now measures that text at its intrinsic size. The single-player regression loaded a fresh, separate After Hours build `5fa58aa9842fb082eabb` using Web150. It delivered the same synthetic audio event twice through the ordinary mixer. One caption appeared in a 136 × 33 box inside the game's 800 × 454 viewport. Earlier sealed games retain their earlier UI runtime until rebuilt. The opt-in network player renders its own accessible caption region.

The scripts of these runs have since been removed.

### Broader scope and remaining work

| Requirement | Status | Implemented boundary and remaining work |
| --- | --- | --- |
| Rust authority, input ownership and tick ordering | Verified locally | The server assigns seats, checks the handshake, sequences commands and applies the same authored transition logic as single-player. Tests reject a duplicate seat, stale invitation, unowned control or formation, invalid axis value, repeated tick, wrong sequence, incompatible simulation and mismatched manifest. The browser has no authoring authority. |
| Join, disconnect and reconnect | Verified locally | A late peer joined at tick 4. A disconnected seat stayed reserved during its grace interval. Reconnection replaced the invitation and transferred the sequence watermark. A stale invitation failed. A replacement could join after expiry. |
| Replication, interest and interpolation | Verified locally | Baselines use verified recordings. Deltas carry committed commands, digests, acknowledgment, events and changed or removed poses. Explicit actor lists and a radius around an anchor filter presentation updates. Browser and native clients can interpolate remote poses. Each client still simulates the full game. Secret-state filtering and selective world streaming are unavailable. |
| Prediction, reconciliation and rollback | Verified locally | Scripted browsers rewind to a local checkpoint and reapply confirmed commands and pending input. Army and walker recovery uses the verified recording. A stalled client retains its last acknowledgment, stops at the configured prediction bound and reports `degraded`. The packaged player displays **Catching up**. The server never rewrites committed history. |
| Event delivery | Verified locally in five games | The client deduplicates by committed event ID. A resync can recover up to 4,096 missed IDs and reports a gap beyond that limit. The package tests checked Web Audio scheduling, basketball goals, army morale and the absence of repeat events after corrections. |
| Lag compensation | Verified for historical queries and range checks | The authority reconstructs a tick in its configured window. It accepted a valid historical check and rejected a stale observation, an out-of-range target and an unowned observer. A caller can add a range condition. The game must define its own mandatory resource costs, distance limits and legal actions on the server. |
| Replaceable transport & room lobby | Verified locally and cross-machine | The host contract runs HTTP, TCP, direct WebSocket (`ws`), and outbound room relay (`relay` + `pe relay`) adapters, plus opt-in join-code lobbies, live WS roster pushes, ready-up auto-start, read-only spectators, and mid-match spectator-to-player promotion. Verified in browser tests, since removed, and in live Mac (Apple M2 Max Metal 3) ↔ Linux (`omarchy` AMD RDNA 3 Vulkan) Tailscale matches with byte-identical digests across authority, players, and spectators. |
| Diagnostic scope | Verified locally | `network.inspect`, `network.history`, `network.compare` and `network.recording` expose each world, errors, bytes, corrections and authority history. Fault injection runs in a private native replica. The browser independently checks each digest and stops on an unexpected committed mismatch. It does not upload field-level browser state. Historical comparison retains up to 512 divergences. The general history retains 8,192 rows. |
| Independent single-player and network exports | Verified locally | Five standalone games omit the network runtime. The optional browser packages reuse their cooked assets, interface and audio. Local multiplayer requires a separate active host. No public service or host credential ships in a game. |
| Optional services | Verified with [local adapters](network-services.md) | Identity labels, occupied lobby seats, scores, verified content delivery, a persistent queue and divergent saves from two local device IDs are covered. Public identity, cloud infrastructure, distributed trust and external recording delivery remain unavailable. |

Run `./scripts/with-env cargo test --locked -p pe-network` for the rooms, transports, relay, lobby and standby, and `./scripts/with-env node tests/e2e/network-projected.mjs` for real engine processes with browser peers.
