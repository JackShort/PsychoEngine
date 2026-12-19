# Room depth

This page extends [multiplayer](network.md). It covers what bounds the size of a room and how a room survives the loss of its host.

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

## Tests

```sh
./scripts/with-env cargo test --locked -p engine --lib network::room
./scripts/with-env cargo test --locked -p engine --lib network::services
./scripts/with-env cargo test --locked -p engine --lib network::journal
./scripts/with-env cargo test --locked -p engine --lib network::standby
```

The end-to-end check starts real engine processes: a 16-seat room over WebSocket, a host that is killed while two players are in a match, and a room that is closed while a standby follows it. The players are the exported browser client loaded in Node, so it needs the release engine and the web player but no browser.

```sh
./scripts/build.sh
node tests/network-depth.mjs
```

Pass `seats`, `migration` or `close` to run one part.
