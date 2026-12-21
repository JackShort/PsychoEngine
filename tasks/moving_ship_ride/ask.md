# Task: Walkable Moving & Spinning Ship Deck

Build a scene using PsychoEngine's local moving reference frames (`Body.frame` + `moveAndSlide` `localSpace: true`):

1. Configure `terrain` as `void` (dry) and `game.play.physics.gravity` as `[0, -9.81, 0]`.
2. Create three solid entities:
   - `ship` at `[0, 10, 0]`: kinematic box deck (`halfExtents: [6, 0.25, 6]`, `terrain: false`).
   - `walker` at `[0, 11.15, 0]`: kinematic capsule (`radius: 0.3`, `halfHeight: 0.6`, `terrain: false`, `frame: "ship"`).
   - `crate` at `[2, 10.75, 0]`: dynamic box (`halfExtents: [0.5, 0.5, 0.5]`, `mass: 5`, `terrain: false`, `frame: "ship"`).
3. Install a gameplay script `game` that every tick:
   - Translates `ship` forward along `+X` at `12 m/s` while rotating it smoothly around `+Y` (`0.6 rad/s`).
   - Moves `walker` along ship-local `-Z` (`[0, -0.02, -0.05]`) using `moveAndSlide` with `localSpace: true` and `carryRotation: true`.

Verify over 60 ticks that `walker` advances cleanly along ship-local `-Z` without falling off or drifting sideways, and `crate` remains resting on its local deck spot despite the ship's motion and spin.
