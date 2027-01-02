# Task: Dynamic Navmesh Gate Blocker

Build a room that a wall divides, with a doorway that a gate closes:

1. In the code of the scene (`scene.build`) write a `void` land that is dry, controls to walk with one more action `open` on `KeyE`, and a game with the script `game` and the state `{"gateOpen": false}`. Write the navigation from `[-6, -6]` to `[6, 6]` with cells of 0.5 m, with `gate` as a blocker.
2. Place the solid things, and somebody who walks:
   - `floor` at `[0, -0.25, 0]`: 12 × 0.5 × 12 m
   - `wall_north` at `[0, 1, -3.5]` and `wall_south` at `[0, 1, 3.5]`: 0.5 × 2 × 5 m each
   - `gate` at `[0, 1, 0]`: 0.5 × 2 × 2 m. It closes the doorway, and the script can turn it off.
   - `walker` at `[-3.5, 0.9, 0]`: a capsule with radius 0.38 m and a whole height of 1.8 m that the script steers
3. Write the game script `game` (`script.set`). When the input `open` is greater than 0 it turns `gate` off (or lifts it out of the doorway) and sets `gateOpen` to true.

Verify in a run that `walker` cannot get to `[3.5, 0, 0]` while `gate` is closed, and can after the input `open: 1`.
