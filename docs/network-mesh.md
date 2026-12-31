# Layer 2 Multi-Server World Meshing

PsychoEngine's networking is stacked in two compatible layers:

1. **Layer 1 — Iris-style Server-Projected Replication ([network.md](network.md), [network-rooms.md](network-rooms.md)):**
   Single-shard rooms scale up to **1,024 seats** (`0..=1023`), **8,192 control axes**, **2,048 WebSocket peers (every seat and spectator)**, quantize-once `TickSlab`, multi-threaded `project_seats_simpool` in [relevancy.blood](../plugins/network/src/relevancy.blood) (the same bytes for any number of threads), `0xB1` binary deltas, and WebTransport UDP datagrams. Single-player exports and v1 lockstep recordings remain 100% standalone and unchanged.
2. **Layer 2 — Multi-Server World Meshing ([mesh.blood](../plugins/network/src/mesh.blood)):**
   Splits one continuous 3D cell-streamed world (`cells.stream`) across multiple cooperating shard authorities behind an Edge Replication Proxy (`pe proxy` / `pe mesh proxy`) and a Coordinator (`pe mesh coordinator`) that knows which shard owns which cells.

```text
  Clients (1 WebSocket connection to the proxy)
         │                                       │
         ▼                                       ▼
  ┌──────────────────────────────────────────────────────┐
  │  MeshProxyServerCli (`pe proxy` / `pe mesh proxy`)   │
  │  • RFC 6455 WebSocket /ws + HTTP /healthz            │
  │    and /rooms.json                                   │
  │  • Bijective GlobalNetId <-> u32 wire ID table       │
  │  • Epoch-fenced multi-shard SlabFrame merge          │
  └───────────────▲──────────────────────▲───────────────┘
                  │ SlabFrames           │
         ┌────────┴────────┐    ┌────────┴────────┐
         │ Shard A         │    │ Shard B         │  ◄── Framed TCP S2S (`mesh_runtime.blood`)
         │ `pe mesh shard` │    │ `pe mesh shard` │      actor handoff with a new authority epoch
         └────────┬────────┘    └────────┬────────┘
                  └──────────┬───────────┘
                             ▼
     Coordinator (`pe mesh coordinator`)
     (topology ownership, idle standby shards)
```

## CLI Entrypoints

Set `PSYCHO_MESH_TOKEN` (or pass `--token SECRET`) to authenticate all S2S links with constant-time `Hello`/`Welcome` verification.

```sh
# 1. Start the topology coordinator
pe mesh coordinator --bind 127.0.0.1:7000 --token "$PSYCHO_MESH_TOKEN" --cell-size 64

# 2. Start adjacent cell-partitioned shards + an optional hot-standby shard
pe mesh shard --shard 0 --bounds -1,0,-1:-1,0,1 --bind 127.0.0.1:7100 --coordinator 127.0.0.1:7000
pe mesh shard --shard 1 --bounds  0,0,-1:0,0,1  --bind 127.0.0.1:7101 --coordinator 127.0.0.1:7000
pe mesh shard --shard 2 --standby               --bind 127.0.0.1:7102 --coordinator 127.0.0.1:7000

# 3. Start the Edge Replication Proxy
pe proxy --bind 0.0.0.0:7777 --coordinator 127.0.0.1:7000
```

The coordinator changes the cells by itself. A shard, or whatever watches it, reports its load after its `hello` in a `{"type":"shardHealth"}` message: `shard`, `tick`, `seats`, `ownedEntities`, `ghostEntities` and `tickMsP95`. When a shard is over `--split-seats` (or the limits for entities and tick time) and a standby is waiting, the standby gets half of its cells. Two neighbours under `--merge-seats` become one again. `--cooldown-ticks` is the time between two changes. The answer names the change, and `{"type":"topology"}` lists the shards with their bounds.

On the proxy a `slabFrame` needs the same token as the other links, because players connect to that port too. `--max-clients` (default 512) limits its connections.

Each command keeps running and prints one JSON line when it is ready. `--ttl-seconds N` ends it after that time. A shard process holds entities and answers the mesh protocol; it does not load a project. `pe mesh --help` lists every option.

## Components

| Module | Role |
|---|---|
| [seats.blood](../packages/world/src/seats.blood), [schema.blood](../plugins/network/src/schema.blood) | `MAX_SEATS = 1024` and `MAX_TOTAL_AXES = 8192`. |
| [relevancy.blood](../plugins/network/src/relevancy.blood), [room.blood](../plugins/network/src/room.blood), [room_host.blood](../plugins/network/src/room_host.blood) | Per-seat projection of a room, and `project_seats_simpool`, which projects many seats on several threads. |
| [mesh.blood](../plugins/network/src/mesh.blood) | Signed `ActorHandoff`, `GlobalNetId`, `CellBounds`, `MeshEntity`, `SlabFrame`, `ShardHealth` and `RebalancePlan`. `MeshCoordinator` keeps the cells of the shards disjoint and plans hot-cell splits and cold-cell merges. `MeshProxy` gives each entity a stable client wire ID and resolves conflicts by `(authority_epoch DESC, authoritative DESC, owner_shard ASC)`. |
| [mesh_runtime.blood](../plugins/network/src/mesh_runtime.blood) | `MeshShardNode`: owned entities, border ghosts, handoffs and `CrossShardIntent`. `MeshTcpListener` and `MeshTcpConnection`: framed TCP with constant-time auth. |
| [mesh_frames.blood](../plugins/network/src/mesh_frames.blood) | The `"PM"` binary frames of up to 64 MiB: `Hello`/`Welcome`, `SlabFrame`, `GhostSync`, `HandoffOffer`/`HandoffAck`, `ShardHealth`, `CrossShardIntent` and `RebalancePlan`. |
| [cli_net_mesh.blood](../targets/pe/src/cli_net_mesh.blood), [cli_net_proxy.blood](../targets/pe/src/cli_net_proxy.blood) | The `pe mesh` and `pe proxy` servers. |

## Verification

```sh
./scripts/with-env venom test --release plugins/network/src/network_tests.blood
./scripts/with-env venom test --release targets/pe/src/cli_dist_net_tests.blood
```

The first covers handoffs, splits, merges, the proxy and the parallel seat projection. The second starts a coordinator, a shard and a proxy and talks to them over loopback.
