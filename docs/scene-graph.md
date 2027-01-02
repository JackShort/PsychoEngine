# Composable Scene Graph

PsychoEngine's Scene Graph evolves flat entity lists into reusable, nested groups of things with per-node overrides, 3-way live propagation, deterministic tree traversal, hierarchy-scoped messaging, and uniform subtree simulation.

All runtime Scene Graph capabilities are opt-in via `game.play.sdk.sceneGraph: true` (or `game.play.sdk.version >= 2`), keeping every existing v1 game, recording, simulation ID and digest bit-identical.

## Things made of several things

In the [code of the scene](scene-recipes.md), something that stands in several places is a function. What belongs to it hangs `on` its root, and its parameters are what differs from copy to copy.

```venom
fn sliding_door(id: str, at: [f64; 3], turn: f64, lamp: str) needs { Scene } {
    place(id, runs("doorController"), at, turn: turn, tags: ["door"])
    let sides: Vec<(str, f64)> = [("left", -0.5), ("right", 0.5)]
    for (side, x) in sides {
        place("$id-$side", shape(box([1.0, 2.0, 0.15]), color: "#556677"), [x, 1.0, 0.0], on: "$id", tags: ["panel", "$side"], with: [steered(box([1.0, 2.0, 0.15])), runs("doorPanel")])
    }
    place("$id-lamp", light(lamp, 300.0, 5.0), [0.0, 2.3, 0.25], on: "$id")
}

pub fn scene() needs { Scene } {
    scripts_read(family: true)
    module("doorController")
    module("doorPanel")
    camera([0.0, 2.0, 9.0], [0.0, 1.0, 0.0])
    sliding_door("vault-door", [4.0, 0.0, -2.0], 90.0, "#ffaa00")
    sliding_door("side-door", [-4.0, 0.0, -2.0], 0.0, "#00ff88")
}
```

- A `prefab` has up to **64 levels** and **65,536 things**. Nothing may hang on itself by way of others (`prefab.cycle`, `prefab.depth`).
- A thing with others on it keeps the scale `[1, 1, 1]` (`transform.parent_scale`).
- Change the function, and all copies change with the next build. What somebody moved by hand in Studio stays as it is there.
- A function that several scenes need goes into a file of its own in `recipes`.

## Runtime tree traversal and hierarchy-scoped events

Enable `game.play.sdk.sceneGraph: true` (or `version >= 2`). On the frozen tick view, every behavior context `c` (and world `step(f)`) exposes deterministic, generation-safe traversal helpers:

| Method | Behavior |
|---|---|
| `c.parent(target?)` | Generation-checked handle of the live parent, or `null`. Defaults to `c.me`. |
| `c.children(target?)` | Ordered array of direct live child handles in stable tree order. |
| `c.ancestors(target?)` | Ordered array `[parent, grandparent, ...]` up to the root. |
| `c.descendants(targetOrOptions?, options?)` | Pre-order DFS array of live descendant handles. Optional `{ maxDepth?, tags?, tag? }`. Without `maxDepth` (1–32) it holds the whole tree. |
| `c.findChild(nameOrTag, target?)` | Breadth-first lookup matching direct children before deeper descendants by node name, path suffix, or tag. |

Hierarchy-scoped messaging queues schema-validated envelopes on the deterministic SDK message bus (identical across snapshots, seeks, restores, and native/Wasm parity):

- `c.sendUp(name, data?, { maxDepth?, tags?, target? })` — bubbles up the ancestor chain in bottom-up order to enabled subscribing bindings.
- `c.sendDown(name, data?, { maxDepth?, tags?, target? })` — broadcasts down descendants in deterministic pre-order tree order, bounded by optional `maxDepth` (1–32, the whole tree without it) and filtered by optional `tags` (any matching tag).

Both methods respect declared `publish` / `subscribe` permissions, event schemas, and the 4 KiB payload / 512 message queue budgets.

## Uniform subtree simulation

When `sceneGraph` is enabled, root-only restrictions are lifted so child entities simulate uniformly:
- Child `Transform` writes (`c.change` / `c.write(target, "Transform", ...)`) operate in **parent-relative local space** (`locals`).
- Before physics each tick, the engine composes authoritative world poses top-down along the parent chain and drives attached `Kinematic` and `Static` child `Body` colliders & sensors to their rotated world poses.
- `c.read(target, "Transform")` returns authoritative world `translation`, `rotation`, and `scale` plus `local: { translation, rotation, scale }`.
- Behaviors on any node automatically control all descendants in their own subtree without hardcoding child entity IDs in `Driver.bindings[].controls`, while component `write` capabilities remain strictly enforced.
- Child `Driver` behaviors, `Body` colliders & sensors, `Light`s, and `Emitter`s work identically whether at the root or nested under rotated/moving parents.
- A child with a `Visual` needs a `Driver` or `Body` for its model to show what a script writes to it. An empty `Driver` is enough. Without one, the model [follows the nearest ancestor](models.md) that has one, and `play.inspect` and `run.step` say so in `notices`.

## Atomic runtime subtree spawning

`pool` makes copies that wait until a script asks for one. It answers with their IDs, to hang more things on each:

```venom
scripts_read(family: true)
for id in pool("slidingDoor", shape(box([2.2, 0.1, 0.3]), color: "#3b3b3b"), 4) {
    place("$id-panel", shape(box([2.0, 2.0, 0.15]), color: "#556677"), [0.0, 1.0, 0.0], on: "$id", with: [steered(box([2.0, 2.0, 0.15]))])
}
```

All pooled roots and their descendant subtrees start inactive (hidden, physics disabled, generation 0). At runtime:
- `const h = c.spawn("slidingDoor", { translation: [6, 0, 2], rotation: [0, 0.7071, 0, 0.7071] }, { lamp: { Light: { color: "#00ff88" } } })` atomically activates the entire subtree, resets local transforms, teleports child colliders to the rotated world pose, applies per-node overrides, and returns the root handle.
- `c.destroy(h)` fires `onDisable` and `onDestroy` finalizers across the entire subtree and atomically retires root and descendants, invalidating all old handles.

## Streamed worlds, copies and buildings

- **Multi-cell streaming (`levels/stream/`):** `prefab("camp", { => … })` in the code of the scene keeps things and what hangs on them as a pattern, which `cells.stream.stamps` puts into streamed cells, and per-cell navigation tiles compose static child collider transforms automatically. See [cells.md](cells.md).
- **Copies and buildings:** `scattered`, `in_a_row` and `building` in the code of the scene make ordinary things, each with an ID of its own. See [geometry.md](geometry.md).
