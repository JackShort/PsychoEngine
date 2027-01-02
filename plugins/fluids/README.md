# Fluids

Small local fluids: a fountain, a flooded room, fire and smoke, lava, a whirl of magic. The game can read and steer them. A coarse solver on the CPU answers every query. Regions with [`detail`](DETAIL.md) also get a much finer simulation on the GPU for the picture. Use the core water or the Ocean plugin for lakes and seas.

## Use it

- The word `fluid` in the [code of the scene](../../docs/scene-recipes.md) puts a box of fluid into the scene and turns the plugin on. `fluids.create` starts a recipe from a preset, `fluids.edit` changes it and `fluids.compile` turns it into a plan: the calls that the game script sends in its first ticks. `fluids.budget` estimates its cost.
- Every command is listed by `./pe api`. `sdk.types` lists the methods of the game script with their arguments.
- In the game script, `f.plugin("fluids")` has the queries and commands. `query` answers at once with the state of the tick before. `call` takes a unique key first, and the answer is in `f.result(key)` on the next tick.

```venom
fluid("campfire", "gas3d", "fire", [0.0, 1.6, 0.0], [2.2, 3.2, 2.2], [5.0, 6.0, 5.0], every_ticks: 2.0, top_speed: 6.0,
    open: ["-x", "+x", "+y", "-z", "+z"], look: liquid(fades: 0.5, cooling: 0.15, lift: 13.0, curl: 0.7),
    inflows: [inflow("embers", [0.0, 0.27, 0.0], 0.32, [0.0, 0.9, 0.0], half: [0.3, 0.2, 0.3], heat: 1.0, smoke: 0.2, ramp: 2.0)],
    detail: fine_fluid(fuel: 1.5, burn_rate: 2.4, soot: 0.35, turbulence: 5.0), light: fire_light(9.0))
fluid("basin", "flip3d", "water", [6.0, 1.2, 0.0], [2.0, 2.4, 2.0], [5.0, 6.0, 5.0], particles: 72.0, volume: 0.8, returns: 1.0,
    inflows: [inflow("jet", [5.47, 0.255, 0.0], 0.02, [1.1, 4.33, 0.23], again: true)])
fluid("cellar", "shallow", "brine", [14.0, 1.0, 0.0], [4.0, 2.0, 5.0], [6.0, 1.0, 8.0], volume: 4.0,
    outflows: [outflow("drain", [14.0, 0.2, 0.0], 0.0, shape: "floor", half: [2.0, 0.5, 2.5])],
    blocks: [flow_block("crate", [14.5, 0.3, 0.0], [0.3, 0.3, 0.3])],
    gauges: [flow_gauge("feet", [14.8, 0.25, 0.8], [0.12, 0.045, 0.12], 0.6, 0.4)])
fluid_material("brine", liquid(density: 1030.0))
fluids(forces: [flow_force("draft", "wind", [0.0, 1.6, 0.0], [1.0, 1.0, 1.0], 0.5, vector: [0.4, 0.0, 0.0])])
```

`nozzle` is the opening of an inflow in the finer picture. `more:` of a `fluid` takes any other field of a region. `setting("pluginConfigs.fluids", "false")` turns the plugin off.

## Examples

- [use.venom](examples/use.venom) pours water into a room and measures it.
- [study.venom](examples/study.venom) builds a scene for each of the nine presets below. Name one in `study.data.json` beside it, such as `{"name":"flood"}`.

Run `use.venom` with `script.run` in a blank project. The other is a whole scene. This builds it, plays its routes and opens a preview.

```sh
./scripts/with-env python3 scripts/author.py plugins/fluids/examples/study.venom --out target/scene --preview
```

[METHODS.md](METHODS.md) describes the solvers, their units and limits.

## Presets

`fluids.create` with `preset` answers with the whole recipe of one of these. Write its parts with the words above, or put it into the code as it is: `setting("pluginConfigs.fluids", r#"{…}"#)`.

| Name | Scripted experiment |
| --- | --- |
| fountain | Run a 20 L/s jet for 600 ticks, then wait for a delayed return. |
| flood | Fill 20 m² at 1 m³/s, acknowledge shutoff, then drain past one observer. |
| fire | Move a physical panel, reverse the draft and measure extinction as the source cools. |
| volcano | Compare fronts on a 27% slope and relight the vent plume independently. |
| vortex | Reverse one angular acceleration field across a planar gas and planar FLIP layer. |
| campfire | Light a detailed fire that brightens its clearing at night. |
| blaze | Burn a building with detailed flames and smoke that shades the street. |
| burst | Break a water pipe and fill a trench around a crate. |
| mud | Let thick mud slide past two rocks and pile up. |
