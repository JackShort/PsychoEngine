# Room depth

This page extends [multiplayer](network.md). It covers what bounds the size of a room.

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

## Tests

```sh
./scripts/with-env cargo test --locked -p engine --lib network::room
./scripts/with-env cargo test --locked -p engine --lib network::services
```
