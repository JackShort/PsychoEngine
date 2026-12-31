# Fluids

Small local fluids: a fountain, a flooded room, fire and smoke, lava, a whirl of magic. The game can read and steer them. A coarse solver on the CPU answers every query. Regions with [`detail`](DETAIL.md) also get a much finer simulation on the GPU for the picture. Use the core water or the Ocean plugin for lakes and seas.

## Use it

- `fluids.configure` turns the plugin on for a project and `fluids.clear` removes it. `fluids.create` starts a recipe from a preset, `fluids.edit` changes it and `fluids.compile` turns it into a plan: the calls that the game script sends in its first ticks. `fluids.budget` estimates its cost.
- Every command is listed by `./pe api`. `sdk.types` lists the methods of the game script with their arguments.
- In the game script, `f.plugin("fluids")` has the queries and commands. `query` answers at once with the state of the tick before. `call` takes a unique key first, and the answer is in `f.result(key)` on the next tick.

## Examples

- [use.venom](examples/use.venom) pours water into a room and measures it.
- [study.venom](examples/study.venom) builds a scene for each of the nine presets below. Name one in `study.data.json` beside it, such as `{"name":"flood"}`.

Run `use.venom` with `script.run` in a blank project. The other is a whole scene. This builds it, plays its routes and opens a preview.

```sh
./scripts/with-env python3 scripts/author.py plugins/fluids/examples/study.venom --out target/scene --preview
```

[METHODS.md](METHODS.md) describes the solvers, their units and limits.

## Presets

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
