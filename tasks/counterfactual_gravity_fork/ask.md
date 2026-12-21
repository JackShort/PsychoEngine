# Task: Counterfactual Gravity Drop Testbed

Build a deterministic drop testbed suitable for counterfactual gravity interventions (`run.fork` + `run.intervene`):

1. Configure `terrain` as `void` (dry) and `game.play` with `physics: { gravity: [0, -9.81, 0] }` and `state: { maxDrop: 0 }`.
2. Create two solid entities:
   - `floor` at `[0, -0.25, 0]`: static box (`halfExtents: [8, 0.25, 8]`, `terrain: false`).
   - `ball` at `[0, 6, 0]`: dynamic sphere (`radius: 0.4`, `mass: 2`, `restitution: 0.2`, `terrain: false`).
3. Install a gameplay script `game` that updates `state.maxDrop = Math.max(f.state.maxDrop || 0, 6 - f.actors.ball.translation[1])`.

Verify that under Earth gravity `ball` drops noticeably farther over 30 ticks than in a forked lunar-gravity experiment (`[0, -1.62, 0]`), while preserving determinism.
