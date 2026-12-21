# Task: Sensor-Triggered Door

Build a simple interactive room in the blank PsychoEngine project:

1. Configure `terrain` as `void` (dry) and `game.play` with initial `state: { open: false }` and `controls: { move: true }`.
2. Create three entities:
   - `traveler` at `[0, 0, 0]` with a visible sphere (`size: [0.4, 0.4, 0.4]`) and a kinematic sphere `Body` (`radius: 0.2`, `terrain: false`).
   - `threshold` at `[1.5, 0, 0]` with a static sensor box `Body` (`sensor: true`, `halfExtents: [0.45, 1, 1]`, `terrain: false`).
   - `door` at `[2, 0, 0]` with a visible box (`size: [0.2, 2, 1.4]`).
3. Install a gameplay script `game` that:
   - Moves `traveler` along `+X` at `6 m/s` scaled by `f.input.moveX || 0`.
   - When `traveler` begins touching `threshold`, sets `state.open = true` and emits event `{ kind: "opened", detail: { entity: "door" } }`.
   - Keeps `door` at `[2, 0, 0]` while closed and slides/moves `door` to `[2, 3, 0]` when `state.open` is true.

Verify with a headless run that moving right opens the door and emits `game.opened`, while standing still keeps the door closed.
