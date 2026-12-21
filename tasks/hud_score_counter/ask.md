# Task: Collectible Orbs & Live Portable JSX Score HUD

Build a playable collector loop with a portable JSX HUD:

1. Configure `terrain` as `void` (dry), `game.play` with initial `state: { score: 0, collected: [], won: false }`, and `controls: { move: true }`.
2. Create four entities:
   - `player` at `[0, 0, 0]`: kinematic sphere (`radius: 0.3`, `terrain: false`).
   - `orb_1` at `[1.5, 0, 0]`, `orb_2` at `[3.0, 0, 0]`, `orb_3` at `[4.5, 0, 0]`: static sensor spheres (`sensor: true`, `radius: 0.35`, `terrain: false`).
3. Install a gameplay script `game` that:
   - Moves `player` along `+X` at `6 m/s` scaled by `f.input.moveX || 0`.
   - When `player` touches an uncollected orb (`orb_1`, `orb_2`, `orb_3`), records it in `state.collected`, increments `state.score`, disables and hides that orb, and sets `state.won = true` once `state.score >= 3`.
4. Install a portable JSX interface (`ui.set`) that displays `"Score: " + score` and displays `"Victory"` only when `won` is true.

Verify via `ui.test` on tick 0 and on a live run after collecting all 3 orbs.
