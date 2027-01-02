# Task: Collectible Orbs & Live Portable JSX Score HUD

Build a playable collector loop with an interface in JSX:

1. In the code of the scene (`scene.build`) write a `void` land that is dry, controls to walk, and a game with the script `game` and the state `{"score": 0, "collected": [], "won": false}`.
2. Place four things:
   - `player` at `[0, 0, 0]`: a ball with radius 0.3 m that the script steers.
   - `orb_1` at `[1.5, 0, 0]`, `orb_2` at `[3, 0, 0]`, `orb_3` at `[4.5, 0, 0]`: balls with radius 0.35 m whose bodies are sensors (`"sensor": true`). The script can hide them and turn them off.
3. Write the game script `game` (`script.set`):
   - It moves `player` along `+X` at 6 m/s times the input `moveX`.
   - When `player` touches an orb that is not collected yet, it adds the ID to `collected`, adds 1 to `score`, and hides the orb and turns it off. `won` becomes true at a score of 3.
4. Write an interface in JSX (`ui.set`) that shows `Score: ` with the score, and `Victory` only when `won` is true.

Verify the interface with `ui.test` at tick 0 and in a run in which all three orbs are collected.
