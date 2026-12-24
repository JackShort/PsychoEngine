# Break a finished model

Give the engine a finished building and it breaks: hits knock pieces out of it, what loses its support comes down, floors crush what they land on, and heaps of rubble stay. The model may have any number of triangles and uses [clustered detail](../../docs/clustered-geometry.md) before and after it breaks.

This is the counterpart of a Geometry Collection in Unreal Engine. The pieces are made ahead of time, but the finished model stays on screen until the first piece comes off. An untouched building therefore costs what it did before.

## Cut a model

```sh
engine destruction.breakable '{"session":"SESSION","base":"REVISION","asset":"office","recipe":{"pieces":140},"health":4000}'
```

It makes the asset `office.broken` beside `office` and attaches it to every entity that shows `office`. Run it again after the model or the recipe changed. The report tells how many pieces, joins and triangles came out.

| Recipe | Default | Meaning |
| --- | --- | --- |
| `pieces` | `120` | About how many pieces to make. More pieces look finer and fall more freely. |
| `size` | | Metres of a usual piece, `[x, y, z]`, instead of `pieces`. |
| `jitter` | `0.3` | How uneven the pieces are, `0` to `0.5`. |
| `rough` | `0.45` | Metres by which the edge of a break wanders. |
| `grain` | `1.1` | Solids up to this many metres long, like bricks, stay whole. |
| `material` | `concrete` | Weight, friction and brittleness, as in `destruction.create`. |
| `paint`, `uv` | | Vertex color and texture place of the faces inside a break. |
| `rubble` | `0.5` | Share of the crushed material that stays as heaps. `0` leaves none. |
| `seed` | `1` | Another number makes other pieces. |

The model needs no preparation. The cutter finds its separate solids, closes every cut, and keeps small solids whole, so a break runs around the bricks. It measures where pieces touch to know what carries what. Things that lie on the ground and rise little stay in place: a floor slab, steps, the lowest course of a wall, an old heap with the bits on it. A model with a skeleton or blend shapes cannot be cut.

`{"attach":false}` only makes the asset. By hand, an entity needs both forms in its Visual and one component:

```json
{
  "Visual": {
    "kind": "model", "asset": "office", "form": "whole",
    "parts": [{"kind": "model", "asset": "office.broken", "form": "broken"}]
  },
  "PluginData": {"destruction.Breakable": {"model": "office.broken", "health": 4000}}
}
```

A part without a `form` has that of its parent. Parts with the form `whole`, such as signs and lamps, vanish when the building breaks.

| `destruction.Breakable` | Default | Meaning |
| --- | --- | --- |
| `model` | | The asset with the pieces. |
| `health` | `1000` | Damage that wears the whole building out. |
| `reserve` | `2.5` | How many times its usual load a join bears. Lower values fall sooner. |
| `collapse` | `0.3` | Share of the health at which the rest comes down. `0` keeps what still has support. |
| `collision` | `true` | Whether what is left replaces the entity's own body. |

## Use it in a game

```js
const stone = f.plugin("destruction").methods
stone.strike("shell-" + f.tick, {point: hit, radius: 5, damage: 300, cause: shooter})
const {health, falling} = stone.condition({target: "office"})
```

- `strike` damages everything breakable within `radius` of `point`. Add `target` to hit only one building, which then takes all of the damage however little of it is near. With `to`, the blow runs along a line, for a rail or a beam. `impulse` in newton seconds throws the pieces. Without it they fly just clear of the wall.
- `condition` returns `health`, `most`, `standing`, `pieces`, `moving`, `top` in metres above the entity, `broken` and `falling`.
- `collapse` brings a building down at once. `repair` makes it whole again.
- `breaks` returns up to 64 rows after a sequence number, oldest first, for dust, sound and damage to units. Each has a `kind`, `point`, `size` in metres, `volume` in cubic metres, `speed`, `cause` and `material`. The last 512 rows are kept.

| Kind | When |
| --- | --- |
| `hit` | A blow that broke nothing yet. |
| `loose` | A lump came off. |
| `crumble` | A piece turned into rubble. |
| `land` | A lump hit something at 3 m/s or more. |
| `collapse` | The rest began to come down. |

[breakable.game.psy](examples/breakable.game.psy) reads them for dust.

The damage of a blow comes off the building's health in full. It is spread over the pieces in reach and spills over to the next ones when these are worn out. A building also loses the health of what falls off it.

## What it costs

- A building that was never struck takes no time and nothing in a save.
- A loose lump is one convex body of the project's physics. `looseBodies` in `game.pluginConfigs.destruction` is how many there may be at a time, `160` by default. More lumps than that fall by themselves and hit only the ground.
- What came to rest becomes part of the building's static body and costs no more than a wall. When its support goes, it falls again.
- On the graphics card, the pieces of a building take room for clusters only while it is broken. Copies of a model share its geometry.
- Entities with a breakable model may be scaled. All copies of one size share the same tables.

## Limits

- One model has at most 4,096 pieces.
- Navigation keeps the outline of the whole building. Change it with a [navigation blocker](../../docs/navigation.md) when a way through opens.
- Pieces are left out of [mesh tracing](../../docs/mesh-tracing.md), like all models with a skin. Their shadows, bounce light and occlusion follow them.
- The [assemblies](RUNTIME.md) of `destruction.compile` are another tool, for a few hand-made parts that a game script controls one by one.
