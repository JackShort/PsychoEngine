# Task: Dynamic Navmesh Gate Blocker

Build a navigable room divided by a wall with a doorway controlled by a dynamic blocker `gate`:

1. Configure `terrain` as `void` (dry), `game.play.controls` with `{ move: true, actions: [{ id: "open", key: "KeyE" }] }`, and `game.play.navigation` with `bounds: [-6, -6, 6, 6]`, `cell: 0.5`, `blockers: ["gate"]`.
2. Create static room geometry on `floor` (`[0, -0.25, 0]`, `halfExtents: [6, 0.25, 6]`):
   - `wall_north` (`[0, 1, -3.5]`, `halfExtents: [0.25, 1, 2.5]`)
   - `wall_south` (`[0, 1, 3.5]`, `halfExtents: [0.25, 1, 2.5]`)
   - `gate` (`[0, 1, 0]`, `halfExtents: [0.25, 1, 1.0]`, static solid Body closing the 2 m doorway)
   - `walker` (`[-3.5, 0.9, 0]`, kinematic capsule `radius: 0.38`, `halfHeight: 0.52`)
3. Install a gameplay script `game` that sets `gate` `enabled: false` (or lifts it out of the doorway) when `f.input.open > 0` and records `state.gateOpen = true`.

Verify via live `scene.audit` `reachability` from `walker` to `[3.5, 0, 0]` that the destination is unreachable while `gate` is closed and becomes reachable once `open: 1` is sent.
