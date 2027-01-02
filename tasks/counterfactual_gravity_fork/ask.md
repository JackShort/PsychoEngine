# Task: Counterfactual Gravity Drop Testbed

Build a deterministic drop testbed for experiments with another gravity (`run.fork` and `run.intervene`):

1. In the code of the scene (`scene.build`) write a `void` land that is dry, gravity `[0, -9.81, 0]` and a game with the script `game` and the state `{"maxDrop": 0}`.
2. Place two things:
   - `floor` at `[0, -0.25, 0]`: a solid box of 16 × 0.5 × 16 m.
   - `ball` at `[0, 6, 0]`: a loose ball with radius 0.4 m, mass 2 kg and restitution 0.2. The script can read it.
3. Write the game script `game` (`script.set`). It keeps in `maxDrop` how far `ball` has fallen from 6 m, and never lowers it.

Verify that in 30 ticks `ball` falls noticeably farther under the gravity of the Earth than in a fork with the gravity of the Moon (`[0, -1.62, 0]`).
