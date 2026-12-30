# Destruction

Two tools for things that break:

- **A finished model**, such as a detailed building, that takes direct or physics-collision damage, fractures with multi-material patterns, multi-level clustering, spatial fields, cross-entity cluster unions, GPU debris & water splashes, automatic NavMesh rebaking, dynamic TLAS mesh tracing, deterministic destruction caches, debug stress overlays, and projected multiplayer sync. One command prepares it. See [Break a finished model](BREAKABLE.md).
- **An assembly** of prepared parts that a game script controls one by one. This page and [RUNTIME.md](RUNTIME.md) describe it.

Walls, arches and vehicles that break into prepared pieces. A piece carries its mass and speed when it comes loose, and the support of the rest is computed again. Chips and dust are drawn on the GPU.

## Use it

- `destruction.configure` turns the plugin on for a project and `destruction.clear` removes it. `destruction.create` starts a recipe, `destruction.fracture` splits a solid into pieces, and `destruction.compile` returns the binding: a body for each owner and its component records.
- Every command is listed by `engine api`. `sdk.types` lists the methods of the game script with their arguments.
- In the game script, `f.plugin("destruction").methods` has the queries and commands. A query answers at once with the state of the tick before. A command takes a unique key first and answers in `f.results[key]` on the next tick.

## Large buildings

An assembly can have thousands of parts, for example a building of 300 sections. Its arrays and its work per tick grow with its own parts and joins, so a small wall costs no more than before.

Above 32 parts, `destruction.compile` prepares one body for each part. Name the groups that should fall in one piece in `clusters`. Set `split: true` in the source, so that a loose group without a body of its own is divided between smaller bodies. Without `split` the plugin refuses such a break.

[RUNTIME.md](RUNTIME.md#more-than-32-parts) has the form of the data and the limits.

## Examples

- [use.psy](examples/use.psy) binds a small wall and strikes it.
- [lintel.psy](examples/lintel.psy) drops a stone lintel when its support breaks. It shows how the game script hands bodies over with [handoff.psy](examples/lib/handoff.psy) and [control.psy](examples/lib/control.psy).

Run `use.psy` with `script.run` in a blank project. The others are whole scenes. This builds one, plays its routes and opens a preview.

```sh
./scripts/with-env python3 scripts/author.py plugins/destruction/examples/lintel.psy --out target/scene --preview
```

[RUNTIME.md](RUNTIME.md) describes loads, events, refusals and the handoff in the game script.

## 32,768 GPU Colliding Debris & Runtime Impact-Plane Slicer (`UE6-T3-A`)

Both features are opt-in in `DestructionConfig` (`destruction.configure`) so default scenes and existing parity digests stay 100% unchanged:

- **32k GPU colliding debris (`"gpuDebris32k": true`, optional `"maxDebris": 1..=32768`, default `false` / `2048`):** Upgrades `DestructionPresentation` (`prepare_state` / `prepare`) and `DestructionRenderPlugin` to `GpuDebrisSim32k` (`shaders/debris_sim_32k.wgsl` + `WGSL_DEBRIS_DRAW_32K`), spawning colliding rigid debris chunks directly from fracture breaks, impacts, and runtime slices, uploading newly spawned chunk ranges incrementally without clobbering GPU-simulated chunks, and exposing `instance_buffer()`, `indirect_buffer()`, and `chunks_buffer()` for instanced `DrawIndexedIndirect` rendering.
- **Runtime impact-plane fracture slicer (`"runtimeSlice": true`, optional `"runtimeSliceMaxDepth": 1..=8`, `"runtimeSliceMaxPieces": 2..=8`, plus per-breakable `"runtimeSlice": true`):**
  - Gameplay script commands: `slice` / `runtimeSlice` (single-plane or multi-plane impact cuts on watertight meshes or existing child chunks in `< 1 ms`, stored in CoW `SimState` and serialized in snapshots/rollback + floating-origin `shift_frame`) and `clearSlices`.
  - Gameplay script queries: `slices` / `runtimeSlices` and `gpuDebris`.
  - Authoring command: `destruction.slice` (stateless watertight plane/impact preview returning child chunk volumes, mass properties, impulses, and `openEdges`).
