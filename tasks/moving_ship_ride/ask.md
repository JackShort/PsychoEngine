# Task: Walkable Moving & Spinning Ship Deck

Build a scene with a body that carries others in its own moving frame (`frame` of a body, and `moveAndSlide` with `localSpace`):

1. In the code of the scene (`scene.build`) write a `void` land that is dry, gravity `[0, -9.81, 0]` and a game with the script `game`.
2. Place three things that the script can move or read:
   - `ship` at `[0, 10, 0]`: a deck, a box of 12 × 0.5 × 12 m that the script steers.
   - `walker` at `[0, 11.15, 0]`: a capsule with radius 0.3 m and a whole height of 1.8 m that the script steers. Its body has the frame `ship`.
   - `crate` at `[2, 10.75, 0]`: a loose box of 1 × 1 × 1 m with a mass of 5 kg. Its body has the frame `ship`.
3. Write the game script `game` (`script.set`). In every tick it
   - moves `ship` along `+X` at 12 m/s and turns it around `+Y` at 0.6 rad/s,
   - moves `walker` by `[0, -0.02, -0.05]` in the space of the ship, with `moveAndSlide`, `localSpace: true` and `carryRotation: true`.

Verify over 60 ticks that `walker` goes along `-Z` of the ship without falling off or drifting to the side, and that `crate` stays where it is on the deck while the ship flies and turns.
