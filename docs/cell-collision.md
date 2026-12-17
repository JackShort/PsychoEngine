# Physical crossings between world cells

A bridge deck, road cut or wall often straddles a level boundary. Enable `cells.collision` in a [world cell catalog](cells.md) to give a controller the neighboring surface before the destination level becomes active. The same static geometry serves rigid bodies, casts, controller previews and the walk mesh. Leave it out for local-only collision. Use `cells.visibility` separately for distant scenery.

## Build the crossing

Add this to the `cells` block in `level.configure`. Tag the bridge's static root in each cell with `bridge`. Keep the actor in `shared`.

```json
{
  "collision": {
    "tags": ["bridge"],
    "margin": 3,
    "limit": 64,
    "maxTriangles": 16384,
    "maxVertices": 32768
  },
  "visibility": {"tags": ["bridge"], "limit": 128}
}
```

Each tagged root needs an enabled, solid `Body` with `kind:"static"`. A standalone `Collider` in a strategy scene does not supply that body. Sphere, box, capsule and triangle mesh shapes all use their real pose, dimensions, material, collision layer and mask. A level owns the root for its entire lifetime. Shared entities, descendants, drivers, players, formations, animated visuals, moving bodies and sensors cannot supply a borrowed surface. The mode requires 3D physics. Keep moving gates, triggers and moving platforms under local control.

The engine checks the eight neighboring cells on the same vertical layer. It transforms each source into the active local frame using integer cell addresses, rotates its shape, then tests its horizontal bounds against the cell plus the margin on each side. This includes overhangs with pivots beyond the margin. Unreferenced mesh vertices do not expand the bounds. A selected body retains its full shape. A tagged object one cell farther away requires its own activation or level-local representation.

With `cells.terrain`, put the pivot inside its owner's cell. The active and destination terrain patches then sample the same lattice height at that point. Without tiled ground, the source level supplies its local terrain height. The visual stand-in and physical copy both retain this elevation.

| Setting | Default | Scope |
|---|---|---|
| `tags` | Required | Match any of 1–32 root tags. |
| `margin` | 2 m | 0 through the cell size. |
| `limit` | 128 | 1–256 additional static solids per active cell. |
| `maxTriangles` | 32,768 | 1–131,072 borrowed mesh triangles per active cell. |
| `maxVertices` | 65,536 | 3–262,144 borrowed mesh vertices including unused positions per active cell. |

Selection is deterministic. A budget overflow rejects the catalog before activation and identifies the level and offending ID. The local bodies and additional solids together must fit the physics limit of 4,096. Visual limits have no effect on these checks. Choose enough margin for the actor's radius, maximum travel between requesting and committing the transition, and any desired look-ahead distance. Check the result on both sides. The engine does not trigger a level change on its own.

## Hand off a moving body

Use a recorded transition with a carried body and `rebase:true`. For example, a gameplay script can return an intent like this.

```js
return {
  actors:{hero:{actions:[{type:"moveAndSlide",value:{displacement:[.05,0,0]}}]}},
  level:{to:"east",carry:{entities:["hero"],state:["progress"],camera:true,rebase:true}}
}
```

Issue the level intent once. Continue producing movement on ordinary ticks. The assigned frame changes at the agreed activation tick. The player can touch the wall or walk along the neighboring deck while its owner's assets are still loading. The engine recreates the same source body under its original ID. It checks that the owner, body, rotation and rebased center still agree, with 1 mm positional tolerance. The carried actor retains ground support and ongoing contact phases with a matching selected solid. Contact points move into the new coordinate frame. A movement report carries forward if every hit still refers to an unchanged solid. A resting dynamic body can stay asleep when gravity and all supporting contacts agree, with no joint or changing contact island involved. A fresh placement, restart or distant jump discards this continuity. Active route tickets still belong to their original walk mesh. Check them and request a new route in the destination frame.

## Inspect before shipping

- `level.inspect` reports `collisionWindow.local` and `borrowed` separately. `local` counts tagged owner bodies. The sample lists up to 64 borrowed IDs, owners, shapes, transformed bounds, layers and masks. `meshBytes` counts 12 bytes per position and 6 per triangle, excluding allocation and acceleration structures. `revision` fingerprints the owner bindings and borrowed projections. The scene's `dependencies.collision` also includes local bodies and terrain. Changing a borrowed body's friction invalidates both scenes' collision and navigation digests.
- `geometry.query` casts, `physics.query`, `f.scene` and `c.scene` use the collidable shape. `navigation.route` and `navigation.prove` use the same floor and barriers within authored navigation bounds. A cast or contact can return a borrowed ID with no live handle.
- `level.members`, `play.actors`, geometry origin selection and actor bindings stay local. A declared `f.level.refs.wall` can have `status:"unloaded"`, `handle:null` and `collision:{owner:"east",borrowed:true}`. A body outside the selected window has no `collision` field. A local selected body is marked `borrowed:false`. Physical changes to a selected solid are rejected even in its owner's scene. For a scripted moving object choose an ordinary local body.

## Replay a two-way crossing

The [Psychoscript fixture](../tests/fixtures/levels_collision.psy) builds a blank project through public tools. It joins an elevated box to a triangle mesh near grid address `[2000000000,0,-1900000000]`. A capsule drives at 3 m/s into a rotated wall. An independent dynamic sphere settles on the mesh. Both bodies travel through two changes of level.

```sh
cargo test -p world --features compiler --lib levels
cargo build -p world --features compiler --example trace
CELLS_COLLISION_REPORT=target/cells-collision-proof python3 -B tests/levels_collision.py --engine target/release/engine --client target/client --browser
```

Use matching host and player builds. Omit `--browser` for the native and Node checks. Omit both `--client target/client` and `--browser` for native checks only. The test compares every ledger state from tick 0 through 240, restores snapshots around both activations and seeks the exported player. In Chromium, it holds the incoming scenery response at tick 120. Frames continue presenting while the actor stands against the wall on the neighboring deck. The test releases the response and checks both handoffs against the native run. A separate control disables collision with the same visual scenery and confirms that the ray no longer hits the wall and that the destination on the deck is off the walk mesh. `CELLS_COLLISION_REPORT` selects where to write `report.json` and the two browser captures, `waiting.png` and `home.png`.
