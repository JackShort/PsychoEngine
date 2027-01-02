# Task: NPC Sight Occlusion & Causal Decisions

Build a testbed for a guard whose sight a wall can block:

1. In the code of the scene (`scene.build`) write a `void` land that is dry, controls to walk, gravity `[0, -9.81, 0]` and a game with the script `game`. Write for the NPCs:
   - the senses `guard` with a range of 20 m and a field of view of 160 degrees, that sense and decide in every tick,
   - the NPC `guard` with these senses and the target `player`,
   - an ambient light of 1.
2. Place four things:
   - `floor` at `[0, -0.25, 0]`: a solid box of 20 × 0.5 × 20 m.
   - `wall` at `[0, 1.5, -2.5]`: a solid box of 3 × 3 × 0.5 m. It hides `player` from `guard`.
   - `guard` at `[0, 0.9, -1]` and `player` at `[0, 0.9, -5]`: capsules with radius 0.3 m and a whole height of 1.8 m that the script steers.
3. Write the game script `game` (`script.set`):
   - It moves `player` along `+X` at 6 m/s times the input `moveX`, so that `player` can step out from behind `wall`.
   - It reads whom `guard` sees and records a decision for `guard`: `chase` if that is `player`, else `hold`.

Verify with `play.why` that `guard` first selects `hold` because `wall` blocks its sight, and `chase` after `player` has stepped out.
