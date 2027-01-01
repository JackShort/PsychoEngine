# Composable Scene Graph

PsychoEngine's Scene Graph evolves flat entity lists into reusable, nested multi-entity prefabs with per-node overrides, 3-way live propagation, deterministic tree traversal, hierarchy-scoped messaging, and uniform subtree simulation.

All runtime Scene Graph capabilities are opt-in via `game.play.sdk.sceneGraph: true` (or `game.play.sdk.version >= 2`), keeping every existing v1 game, recording, simulation ID and digest bit-identical.

## Nested multi-entity prefabs

`prefab.define` accepts either legacy flat `components` or a hierarchical `tree`:

```json
{
  "op": "prefab.define",
  "prefab": "slidingDoor",
  "tree": {
    "tags": ["door"],
    "components": {
      "Driver": { "bindings": { "ctrl": { "module": "doorController" } } }
    },
    "children": {
      "leftPanel": {
        "at": [-0.5, 1.0, 0.0],
        "tags": ["panel", "left"],
        "components": {
          "Visual": { "kind": "box", "size": [1.0, 2.0, 0.15], "color": "#556677" },
          "Body": { "kind": "kinematic", "shape": { "type": "box", "halfExtents": [0.5, 1.0, 0.075] } },
          "Driver": { "bindings": { "slide": { "module": "doorPanel" } } }
        }
      },
      "rightPanel": {
        "at": [0.5, 1.0, 0.0],
        "tags": ["panel", "right"],
        "components": {
          "Visual": { "kind": "box", "size": [1.0, 2.0, 0.15], "color": "#556677" },
          "Body": { "kind": "kinematic", "shape": { "type": "box", "halfExtents": [0.5, 1.0, 0.075] } },
          "Driver": { "bindings": { "slide": { "module": "doorPanel" } } }
        }
      },
      "lamp": {
        "prefab": "wallLamp",
        "at": [0.0, 2.3, 0.25],
        "overrides": { "": { "Light": { "color": "#00ff88" } } }
      }
    }
  }
}
```

Constraints enforced at definition and project validation time:
- Up to **64 levels** of hierarchy and nested `prefab` composition depth, strictly **cycle-checked** (`prefab.cycle`, `prefab.depth`).
- Up to **65536 expanded nodes** per prefab (`prefab.tree`).
- An override names single fields of a part by its path, and `null` takes a field or a component away.
- Non-leaf parent nodes must keep unit scale `[1, 1, 1]` (`transform.parent_scale`).
- `prefab.define` with `entity` and `recursive: true` captures an existing scene subtree into a reusable tree prefab.
- Legacy flat prefabs continue to serialize identically in `scene.prefabs`.

## Per-node instance overrides and 3-way live propagation

Instantiate a tree prefab with optional compact per-node overrides:

```json
{
  "op": "prefab.instantiate",
  "prefab": "slidingDoor",
  "id": "vaultDoor",
  "at": [4, 0, -2],
  "rotation": [0, 0.70710678, 0, 0.70710678],
  "overrides": {
    "lamp": { "Light": { "color": "#ffaa00" } }
  }
}
```

The instance record in `scene.instances.vaultDoor` tracks:
- `nodes`: stable mapping from relative node path (`""`, `"leftPanel"`, `"lamp"`, `"lamp/bulb"`) to concrete entity IDs (`"vaultDoor"`, `"vaultDoor--leftPanel"`, …).
- `originals`: per-node baseline snapshots for three-way refresh.
- `overrides`: compact per-node override map kept synchronized across `prefab.instantiate`, `set`, `component.set`, and `component.remove`.
- `removed`: explicit user deletion tombstones so deleted children are not resurrected on refresh.

Re-defining a source prefab (or any nested sub-prefab it embeds) live-propagates unchanged fields across all instances:
- Unedited fields update in place.
- Explicit per-instance overrides survive refresh.
- Newly added child nodes are created with parent links wired.
- Removed child nodes are deleted cleanly when unmodified, or detached as preserved orphans when hand-edited.
- `revision.diff` and three-way `branch.merge` diff and merge disjoint prefab children, instance overrides, and child deletion tombstones cleanly.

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

Reserve multi-entity prefab pools with `prefab.pool`:

```json
{ "op": "prefab.pool", "prefab": "slidingDoor", "count": 4, "prefix": "doorPool" }
```

All pooled roots and their descendant subtrees start inactive (hidden, physics disabled, generation 0). At runtime:
- `const h = c.spawn("slidingDoor", { translation: [6, 0, 2], rotation: [0, 0.7071, 0, 0.7071] }, { lamp: { Light: { color: "#00ff88" } } })` atomically activates the entire subtree, resets local transforms, teleports child colliders to the rotated world pose, applies per-node overrides, and returns the root handle.
- `c.destroy(h)` fires `onDisable` and `onDestroy` finalizers across the entire subtree and atomically retires root and descendants, invalidating all old handles.

## Integration with world streaming, PCG and interiors

- **Multi-cell streaming (`levels/stream/`):** `cells.stream.stamps` can stamp nested Scene Graph prefabs directly into streamed cells, and per-cell navigation tiles compose static child collider transforms automatically. See [cells.md](cells.md).
- **Composable PCG (`geometry.pcg`):** Declarative `sample -> filter -> transform -> spawnPrefab` graphs scatter nested Scene Graph prefabs with per-node overrides and 3-way tombstones. See [geometry.md](geometry.md).
- **Walkable 3D interiors (`geometry.interior`):** Compiles multi-storey 2D floorplans (rooms, walls, doorway/window cutouts, connected walkable staircases, fixtures) directly into reusable nested Scene Graph prefabs. See [geometry.md](geometry.md) and [district.md](district.md).
