# Room depth

This page extends [multiplayer](network.md). It covers what bounds the size of a room, how a room survives the loss of its host, the datagram path next to the WebSocket, and `pe host`, a dedicated server that runs a room with no window and no operator.

## Rooms of up to 16 seats

`network.open` accepts one to 16 seats. Earlier releases stopped at eight. An army game still gets one seat per authored army, so two to four.

```js
const seats = Array.from({ length: 16 }, (_, i) => ({ axes: ["p" + i] }))
const opened = await call("network.open", {
  build: ctx.input.build, seats, requestKey: ctx.task + "/open"
})
```

Nothing in the wire format held the old limit. A seat index is a JSON number in the peer protocol and a `u8` in a recorded command, and seat ownership was never a bit mask. The limit was a policy check in four places, and these moved together:

| Bound | Up to 8 seats | 9 to 16 seats | Why |
|---|---|---|---|
| Seats in `network.open` and clients in `network.listen` | 8 | 16 | Policy only. |
| Client IDs a room remembers | 32 | 4 per seat, so 36 to 64 | A reconnect reuses its ID. A replacement after an expired reservation needs a new one. |
| Journal operations | 10,000 | 20,000 | Every accepted input is one operation, and twice the players send twice the inputs. The 8 MiB bound is unchanged. |
| Seats in a `lobby` [service record](network-services.md) | 8 | 16 | Matches the room. |

Three bounds did not move, and they shape a large room:

- All seats share 48 control fields, the size of one control record in the simulation. Sixteen seats can each own three axes. A seat with `ui: true` shares one field with every other such seat.
- A `ws` listener and a relay room each accept 32 WebSocket peers. Seated players, spectators and browsers still on the join screen all count. Sixteen seats and the default eight spectators leave eight sockets for the join screen. With `maxSpectators: 16` a full room has none, and a late visitor receives `503` until someone leaves.
- The host steps the authority and two replicas for each connected seat on every tick, so a full 16-seat room runs 33 simulations per tick where an 8-seat room runs 17.

### What holds the limit at 16

One constant sets it: `MAX_SEATS` in `crates/engine/src/network/config.rs`. `network.open`, the `clients` of `network.listen`, the `lobby` service record and `pe host --min-ready` all read it. Sixteen is where the room still fits the other bounds without moving them:

- **Sockets.** A `ws` listener and a relay room each accept 32 WebSocket peers (`MAX_WS_PEERS` in `ws.rs`, `MAX_PEERS_PER_ROOM` in `relay.rs`), and a datagram listener 32 sessions (`MAX_SESSIONS` in `datagram.rs`). Sixteen seats and the default eight spectators leave eight for the join screen.
- **Control fields.** The simulation reads at most 48 axes in one input record (`crates/world/src/arcade.rs`), shared by all seats. At 16 seats that is three axes each.
- **Host work.** The host steps the authority and two replicas, confirmed and predicted, for each connected seat.

Going higher needs no change to the wire, the journal or recordings: a seat index is a JSON number on the wire and a `u8` in a recorded command, where 255 means no player (`PLAYER_NONE`), so up to 255 seats fit. It does take these changes together:

1. Raise `MAX_SEATS`. The client-ID and journal-operation budgets already scale with the seat count.
2. Raise the peer and session caps above, and with them the live-connection caps (128 for a `ws` host, 33 per room for `pe relay`) and the `maxSpectators` cap of 16. Otherwise seats exist that no browser can reach.
3. Past 48 seats a seat cannot own even one axis. Raising the 48-axis input record changes the simulation's input format, so it is a new simulation version with new build fingerprints, and old recordings keep replaying on the old one.
4. Keep the host's per-tick cost in check: 32 seats would step 65 simulations per tick. The per-seat host replicas serve diagnostics and correction checks and would have to become optional first.
5. The journal's 8 MiB size bound does not scale with seats, so a long match with many players reaches it sooner. A full journal stops the clock.

### Compatibility

The handshake still reports `engine-local-v1`. Peer messages, snapshots, recordings and saves have the same fields as before. A journal or recording written by an earlier release loads unchanged, because every room of one to eight seats keeps its earlier budgets. An earlier release refuses to create a room with more than eight seats in `network.open`, and it stops a larger room's journal at 10,000 operations and 32 client IDs.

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
2. Each request carries the standby's own `url` and `wsUrl`. The host puts them in the roster as `successor`, so every player knows where to go while the host is still alive. A successor that has not asked for 10 s leaves the roster.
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

- 32 datagram sessions per listener and 64 QUIC connections including handshakes in progress. A connection over the limit is refused before its handshake.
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
- A standby can open its own datagram port with `datagram: true`, but the roster carries only its WebSocket address. After a host migration play continues on the WebSocket.
- The certificate is made when the listener starts, lives only in that process and is valid for 14 days. A listener lives at most one hour, and a [dedicated server](#dedicated-server) at most a day.

### Compatibility

The handshake still reports `engine-local-v1`. A listener without `datagram: true` opens no UDP port and behaves as before. `transport.json` and the result of `network.listen` gain an optional `datagram` object that older pages ignore. The WebSocket gains one optional client frame, `{"type":"datagrams","on":false,"invitation"}`. Peer messages are unchanged.

The engine gains two direct dependencies, `wtransport` 0.7.2 and `tokio`, and `Cargo.lock` gains 55 packages.

## Dedicated server

`pe host` runs one room in one process with no window, no player on that machine and no operator. It seals a build of the project, opens a room, exports the browser page, serves a lobby, and runs the match: players claim seats with the join code and ready up, the server keeps the clock running, and the room closes itself when the game is over or everyone has left.

```sh
pe host --project /srv/games/arena --bind 0.0.0.0:7777 --public-url https://play.example/arena/ \
  --join-code ARENA-2026 --room room.json
```

The room is the same authority that `network.listen` serves, behind the same WebSocket host or relay connection, so every bound in [multiplayer](network.md) applies unchanged: the 8 KiB header read, the live-connection caps, the 32 peers and the datagram limits.

The process writes two JSON lines on stdout and its progress on stderr. The first line is the result of `network.listen` with `dedicated: true`, `session`, `network`, `build`, `emptySeconds` and `lingerSeconds`, and without `invitations`, since the server holds no seat. It carries `url`, `wsUrl`, `joinCode` and `shareUrl` for players. The last line says how the room ended: `{"ended":true,"reason":"ended","network":"…","tick":2400,"result":{…}}`. The exit status is 0 whenever the room was closed.

| Option | Default | Meaning |
|---|---|---|
| `--project DIR` | required | The game. The server opens a private session on it. |
| `--build ID` | a new build | Serve a build this project already sealed instead of sealing one. |
| `--room FILE` | the build's seats | A JSON object of `network.open` arguments: `seats`, `seed`, `snapshotTicks`, `maxPrediction`, `graceTicks`, `lagTicks`, `link`. At most 64 KiB. It cannot set `session`, `build`, `network` or `requestKey`. |
| `--bind ADDR`, `--public-url URL`, `--allow-origin ORIGIN` | `0.0.0.0:7777` | The direct WebSocket listener, as in `network.listen`. `--allow-origin` repeats. |
| `--relay URL`, `--relay-token SECRET` | | Register with a `pe relay` instead of listening. The token can also come from `PSYCHOENGINE_RELAY_TOKEN`. |
| `--join-code CODE` | generated | The lobby's join code. |
| `--spectators N` | 8 | Spectator slots, 0 to 16. |
| `--min-ready N` | every seat | Ready players that start the match, 1 to 16. |
| `--datagram` | off | Open the [datagram port](#datagram-transport). Direct listener only. |
| `--standby` | off | Accept a standby for [host migration](#host-migration). The first line then carries `standbyToken`. |
| `--no-page` | page on | Skip the browser page. Players then need a page of their own. |
| `--ttl-seconds N` | 3600 | Listener lifetime, 30 to 86,400. |
| `--interval-ticks N` | 3600 | Ticks in each clock interval, 1 to 3,600. |
| `--empty-seconds N` | 60 | Close a started match after no player has been connected this long, 5 to 3,600. |
| `--linger-seconds N` | 30 | Keep a finished match readable this long before closing, 0 to 600. |

The page goes to `dist/host-<room>` in the project and is removed when the server ends.

### How an unattended room runs

The listener loop decides on every pass, with the same clock that `network.play` sets:

- Before the match starts the lobby waits for as long as the listener lives. The first interval starts when the players are ready, as `autoStartTicks` does.
- When an interval finishes, the server grants the next one at once, never past the game's tick limit or the listener's own expiry. A clock paused with `network.pause` from the server's session stays paused. Each grant is an ordinary `network.play` event in the project, marked `autoStart`.
- A started match keeps running while everyone is away, for `--empty-seconds`. A player who comes back starts that time again. Then the room closes with reason `empty`.
- A game with a result, or at its tick limit, stays readable for `--linger-seconds` and closes with reason `ended`.
- A clock that failed, for example on a full journal, cannot be continued. The room closes with reason `stopped` after the linger time. So does a room whose grant was refused five times in a row.
- A listener that reaches its lifetime closes the room with reason `expired`.
- `SIGTERM` or `SIGINT` closes the room with reason `closed`, so players are told the game ended. A second signal ends the process at once with status 130. A killed server gives no notice, and a standby treats that as a lost host.

The server never writes to a seat. Players' inputs reach the journal exactly as on any host.

### Behind a relay

With `--relay` the server connects outbound and needs no open port. A relay grants a room at most its `--max-ttl`, 3,600 s by default. The server then ends with the relay's room and says so on stderr. Start the relay with `pe relay --max-ttl 86400` for a room that lives a day. `--datagram` needs a direct listener.

### With a standby

`--standby` works as on `network.listen`. A player's machine, or another server, runs `network.standby` with the first line's `wsUrl` and `standbyToken`. The standby receives the unattended settings with the rest of the lobby, so after a takeover it keeps granting intervals and closes the room by the same rules. A standby's own listener lives at most an hour, so a promoted room ends no later than that. For the page, copy the server's `dist/host-<room>` directory into the standby's project while the server runs, and pass that path as `package`.

### In the browser

The roster of an unattended room carries `dedicated: {emptySeconds, lingerSeconds}`. The page shows **Dedicated server** in the lobby, and a player in a room that has not started sees **Waiting for players** where a hosted room says **Waiting for host**. An older page ignores the field.

### Limits

- One room per process. Run one server per room, each on its own port or relay room.
- The server does not terminate TLS. For `https:` pages put it behind a reverse proxy and pass `--public-url`, or use a relay with `wss:`.
- A build sealed by the server comes from the project's checked-out revision.

### Compatibility

No protocol, journal or recording format changed. The roster gains the optional `dedicated` field. The lobby settings a standby receives gain an optional `dedicated` object: an older standby ignores it and continues the room as a hosted one that needs an operator, and settings written without it still load.

Unix signal handling comes from the `signal` feature of `tokio`, which adds `signal-hook-registry` 1.4.8 and `errno` 0.3.15 to `Cargo.lock`. Both are `MIT OR Apache-2.0` and ship their licence texts in their crate archives, which the release assembler reads, so `licenses/third-party.json` needs no record for them.

## Tests

```sh
./scripts/with-env cargo test --locked -p engine --lib network::room
./scripts/with-env cargo test --locked -p engine --lib network::services
./scripts/with-env cargo test --locked -p engine --lib network::journal
./scripts/with-env cargo test --locked -p engine --lib network::standby
./scripts/with-env cargo test --locked -p engine --lib network::datagram
./scripts/with-env cargo test --locked -p engine --lib network::ws
./scripts/with-env cargo test --locked -p engine --lib network::lobby
./scripts/with-env cargo test --locked -p engine --lib network::dedicated
```

`network::ws` opens real WebTransport sessions against the listener from a Rust client. `network::lobby` checks the unattended clock and close rules, and `network::dedicated` the options of `pe host` and its room file.

The end-to-end check starts real engine processes: a 16-seat room over WebSocket, a host that is killed while two players are in a match, a room that is closed while a standby follows it, two players in headless Chromium on the datagram path, once clean and once with 30% of all datagrams dropped, and `pe host`. The dedicated part seals a build, plays a match from the lobby to its end over four clock intervals, kills a server whose standby then continues the room and closes it once it is empty, and stops a server with `SIGTERM`. Except on the datagram path the players are the exported browser client loaded in Node, or plain WebSocket connections. The datagram part needs Playwright and a Chromium, like the other browser checks.

```sh
./scripts/build.sh
./scripts/with-env node tests/network-depth.mjs
```

Pass `seats`, `migration`, `close`, `datagram` or `dedicated` to run one part. All but `datagram` need no browser: `node tests/network-depth.mjs seats migration close dedicated`.
