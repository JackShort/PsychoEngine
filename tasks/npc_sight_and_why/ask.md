# Task: NPC Sight Occlusion & Causal Decisions

Build a stealth sightline testbed with declarative NPC perception:

1. Configure `terrain` as `void` (dry) and `game.play` with `controls: { move: true }`, `physics: { gravity: [0, -9.81, 0] }`, and `npc`:
   - Profile `guard`: `range: 20`, `fov: 160`, `senseEvery: 1`, `decideEvery: 1`.
   - Agent `guard`: `profile: "guard"`, `targets: ["player"]`.
   - `ambient: 1.0`.
2. Create four solid entities:
   - `floor` at `[0, -0.25, 0]`: static box (`halfExtents: [10, 0.25, 10]`, `terrain: false`).
   - `wall` at `[0, 1.5, -2.5]`: static box (`halfExtents: [1.5, 1.5, 0.25]`, `terrain: false`) occluding direct sight from `guard` to `player`.
   - `guard` at `[0, 0.9, -1.0]`: kinematic capsule (`radius: 0.3`, `halfHeight: 0.6`, `terrain: false`).
   - `player` at `[0, 0.9, -5.0]`: kinematic capsule (`radius: 0.3`, `halfHeight: 0.6`, `terrain: false`).
3. Install a gameplay script `game` that:
   - Moves `player` along `+X` at `6 m/s` scaled by `f.input.moveX || 0` (so moving right steps out from behind `wall`).
   - Reads `f.npc.agents.guard.visible` and records an NPC decision for `guard`:
     - `selected: "chase"` when `player` is visible,
     - `selected: "hold"` when `player` is occluded.

Verify with `play.why` that `guard` initially selects `"hold"` because `wall` blocks sight, and switches to `"chase"` once `player` moves out from cover.
