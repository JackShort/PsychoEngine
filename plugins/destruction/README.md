# Destruction

Two tools for things that break:

- **A finished model**, such as a detailed building, that takes direct or physics-collision damage, fractures with multi-material patterns, multi-level clustering, spatial fields, cross-entity cluster unions, GPU debris & water splashes, automatic NavMesh rebaking, dynamic TLAS mesh tracing, deterministic destruction caches, debug stress overlays, and projected multiplayer sync. One command prepares it. See [Break a finished model](BREAKABLE.md).
- **An assembly** of prepared parts that a game script controls one by one. This page and [RUNTIME.md](RUNTIME.md) describe it.

Walls, arches and vehicles that break into prepared pieces. A piece carries its mass and speed when it comes loose, and the support of the rest is computed again. Chips and dust are drawn on the GPU.

## Use it

- A model breaks with the part `breakable`, in the [code of the scene](../../docs/scene-recipes.md). Its pieces are made once by `destruction.breakable` with `"attach": false`:

```venom
place("tower", model("office"), [0.0, 0.0, -30.0], with: [solid(box([12.0, 30.0, 12.0])), breakable("office.broken", health: 4000.0, collapse: 0.2)])
breaking(solid_crumbs: true, crumbs: 4096.0)
```

- `breakable` names the pieces and says what the thing endures, when it collapses and how it falls apart. The model stands whole until it breaks. `breaking` has what holds for all things that break.
- `destruction.create` starts the recipe of an assembly, `destruction.fracture` splits a solid into pieces, and `destruction.compile` returns the binding: a body for each owner and its component records. Put those on the things with `component("PluginData", r#"{…}"#)`.
- Every command is listed by `./pe api`. `sdk.types` lists the methods of the game script with their arguments.
- In the game script, `f.plugin("destruction")` has the queries and commands. `query` answers at once with the state of the tick before. `call` takes a unique key first, and the answer is in `f.result(key)` on the next tick.

## Large buildings

An assembly can have thousands of parts, for example a building of 300 sections. Its arrays and its work per tick grow with its own parts and joins, so a small wall costs no more than before.

Above 32 parts, `destruction.compile` prepares one body for each part. Name the groups that should fall in one piece in `clusters`. Set `split: true` in the source, so that a loose group without a body of its own is divided between smaller bodies. Without `split` the plugin refuses such a break.

[RUNTIME.md](RUNTIME.md#more-than-32-parts) has the form of the data and the limits.

## Examples

- [use.venom](examples/use.venom) drops the free end of a stone lintel. It shows how the game script hands bodies over.
- [breakable.game.venom](examples/breakable.game.venom) is a game script that shells a building made by `destruction.breakable`.

Run `use.venom` with `script.run` in a blank project.

[RUNTIME.md](RUNTIME.md) describes loads, events, refusals and the handoff in the game script.

## 32,768 GPU Colliding Debris & Runtime Impact-Plane Slicer (`UE6-T3-A`)

Both features are opt-in in `DestructionConfig` (the word `breaking`) so default scenes and existing parity digests stay 100% unchanged:

- **32k GPU colliding debris (`breaking(solid_crumbs: true)`, optional `crumbs:` 1 to 32,768, which is also what it takes if you name no number; the fields `gpuDebris32k` and `maxDebris`):** Upgrades `DestructionPresentation` (`prepare_state` / `prepare`) and `DestructionRenderPlugin` to `GpuDebrisSim32k` (`shaders/debris_sim_32k.wgsl` + `WGSL_DEBRIS_DRAW_32K`), spawning colliding rigid debris chunks directly from fracture breaks, impacts, and runtime slices, uploading newly spawned chunk ranges incrementally without clobbering GPU-simulated chunks, and exposing `instance_buffer()`, `indirect_buffer()`, and `chunks_buffer()` for instanced `DrawIndexedIndirect` rendering.
- **Runtime impact-plane fracture slicer (`breaking(cuts: true)`, optional `cut_depth:` 1 to 8 and `cut_pieces:` 2 to 8, plus `cuts: true` in the `breakable` itself; the fields `runtimeSlice`, `runtimeSliceMaxDepth` and `runtimeSliceMaxPieces`):**
  - Gameplay script commands: `slice` / `runtimeSlice` (single-plane or multi-plane impact cuts on watertight meshes or existing child chunks in `< 1 ms`, stored in CoW `SimState` and serialized in snapshots/rollback + floating-origin `shift_frame`) and `clearSlices`.
  - Gameplay script queries: `slices` / `runtimeSlices` and `gpuDebris`.
  - Authoring command: `destruction.slice` (stateless watertight plane/impact preview returning child chunk volumes, mass properties, impulses, and `openEdges`).
