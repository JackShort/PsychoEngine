# Task: Sensor-Triggered Door

Build a simple interactive room in the blank PsychoEngine project:

1. In the code of the scene (`scene.build`) write a `void` land that is dry, controls to walk, and a game with the script `game` and the state `{"open": false}`.
2. Place three things:
   - `traveler` at `[0, 0, 0]`: a visible ball with radius 0.2 m that the script steers.
   - `threshold` at `[1.5, 0, 0]`: a body without a look, a box of 0.9 × 2 × 2 m that is a sensor (`"sensor": true`).
   - `door` at `[2, 0, 0]`: a visible box of 0.2 × 2 × 1.4 m that the script can move.
3. Write the game script `game` (`script.set`):
   - It moves `traveler` along `+X` at 6 m/s times the input `moveX`.
   - When `traveler` begins to touch `threshold`, it sets `open` to true and emits the event `opened` with `{"entity": "door"}`.
   - It keeps `door` at `[2, 0, 0]` while it is closed, and at `[2, 3, 0]` when `open` is true.

Verify in a run that walking right opens the door and emits `game.opened`, and that the door stays closed if nobody moves.
