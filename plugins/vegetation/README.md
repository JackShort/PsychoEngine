# Vegetation

Plants that live. Each plant is a plot with a species, an age and its share of light, water and soil. Plots grow, flower, shed leaves, spread seeds and die. The plugin also bends grass and draws ground cover.

The players and pictures draw a tuft of leaves for each plot, which grows and sheds with it, and the blades of ground cover, stands and canopies. They sway in the wind and bend under feet. `groundcover` sets the density, height and colours of the blades, and `"groundcover":{"enabled":false}` leaves them out. For a whole tree, place a model at the plot and let it follow the size that the game script reads, as [grove.venom](examples/grove.venom) does. `"budgets":{"maxGpuInstances":0}` turns everything off that the plugin draws itself.

## Use it

- The word `vegetation` in the [code of the scene](../../docs/scene-recipes.md) turns the plugin on and sets the climate and the season. The others are below. Without these words its settings go away. Things with a plot, a stand or a trampler keep it on, so take those out too if no plants should be left. `vegetation.create` resolves the recipe of a species or a biome, and `vegetation.compile` turns it into a growth profile or a scatter of plants. `vegetation.site` tells how well a place suits each kind of plant.
- Every command is listed by `./pe api`. `sdk.types` lists the methods of the game script with their arguments.
- In the game script, `f.plugin("vegetation")` has the queries and commands. `query` answers at once with the state of the tick before. `call` takes a unique key first, and the answer is in `f.result(key)` on the next tick.

```venom
vegetation(day: 110.0, every_ticks: 60.0, days: 1.0, warmth: 9.0, rain: 3.0)
plant_wind(wind: [2.0, 0.0, 1.0], air: 0.5)
trampling(recover_ticks: 90.0)
species(1.0, 101.0, guild: "broadleaf", mature_days: 9000.0, height: 16.0, radius: 8.0, leaf_on: [80.0, 120.0], leaf_off: [255.0, 315.0])
grove("wood", "woodland", [-30.0, -30.0, 30.0, -10.0], density: 1.4)
grass(density: 1.5, height: [0.1, 0.4])
place("oak", plant("broadleaf", species: 1.0, grown: 0.6, number: 1.0), [4.0, 0.0, 2.0])
place("clearing", stand("meadow", 6.0), [0.0, 0.0, -6.0])
place("hero", steered(capsule(0.35, 1.0)), [0.0, 1.0, 0.0], with: [tramples(0.5)])
```

`treetop` is the crown of a tree that stands there already. A `species:` of a plant needs the `species` with that slot, or the game stops at its first tick. A field without a word is a setting of its own, such as `setting("pluginConfigs.vegetation.wind.enabled", "false")`, and `setting("pluginConfigs.vegetation", "false")` turns the plugin off.

## Examples

- [use.venom](examples/use.venom) plants one oak and reads its plot.
- [grove.venom](examples/grove.venom) grows a clearing of four species. Simple models follow the size of their plots and lose their leaves in winter.

Run them with `script.run` in a blank project.

## Build the model of a plant

A recipe describes a species. It is not a model yet. This program reads one and samples the size of the plant by age.

```venom
@deterministic
pub fn run(_state: str, _input: str) -> Result<str, str> {
    .Ok(r#"{"calls":[
      {"op":"vegetation.create","args":{"preset":"valley-oak","patch":{"bark":{"map":null},"leaves":{"map":null}}}},
      {"op":"vegetation.sample","args":{"source":"$last.source"}}
    ],"return":"$last"}"#)
}
```

The patch asks for plain colors. `samples.growth` has the length of the stem and the radius of the trunk and the crown in metres for each age, where `age` goes from 0 to 1. `season` has the leaves and flowers for each day. The same species, seed and variant always give the same plant.

Any model of a tree works for the picture. Make one with `model.build` or import one with `asset.import`, and scale it by the sampled size. `vegetation.compile` turns the recipe into the growth profile of living plots.

## Live plots

Plots sample at most 12 neighbours within reach each time they update. Up to 128 plots are active at once, and another 128 can sleep: their age, seeds and soil stay as they are until they return. The plugin remembers 128 plants that were removed for good.

Give a plant a `number:` of its own if the script or a save has to know it again, and `patch: true` for a colony. Up to 128 plots can be active. Four seed guilds cover deciduous trees, conifers, meadow plants and marsh plants. A project can define 16 species profiles with arbitrary IDs from 5 upward. Define them on the initial tick. Set the corresponding `profile` slot on each plot. Reusing an occupied ID, changing the guild of an occupied slot or providing non-monotonic growth knots fails.

| Method | Meaning |
| --- | --- |
| `site({point})`, `survey({points})` | Terrain at XZ in metres, normalized suitability and guild scores. Site slope is 1 minus the upward normal. Survey takes exactly 16 points. |
| `status({})`, `progress({})` | Committed tick, season, day, totals, limits, elapsed days, next update, neighbour work, saved removals, dormant count and dormant limit. |
| `plant({plot})`, `phenotype({plot})` | Health, stature, competition, soil state, actual age, seasonal transitions, flowering, stable identity, seed bank and removal event. |
| `page({offset})` | Up to 32 records, padded to 32. Iterate to count. Continue until offset reaches the total. |
| `climate`, `calendar` | Temperature in Celsius, rain in mm/day, water table in metres and weather coupling. Days run from 0 to 364. Advance 0–7 game days per 1–3,600 ticks. Zero days refreshes seasons without aging. |
| `disturb`, `sow` | XZ centre, radius in metres, normalized dose and a guild for sowing. Results include effective tick, affected count, first 16 IDs and truncation. |
| `remove` | Permanently retire an active stable ID with a unique nonzero event ID. Retrying the same pair returns the original tick. The separate retirement table holds 128 IDs. |
| `airflow`, `flow` | Optional supplied wind, gust and source timing. No dependency on another plugin. |

Commands take a project receipt key. Queries observe the last committed state. Wind is XYZ in m/s and tracks mean plus gust with gain `1 / (1 + responseTicks)`. The response supplies ready, active, tick, receivedTick, sourceTick, mean, gust, requested, wind, clipped and responseTicks. Disable the source to restore the declared project wind. The project can feed one wind sample to a pennant or another consumer. Coating and swept contacts work independently of aging.

### Compatibility

Version 0.2 expands the private simulation state to include dormant plots. For new games rebuild the assets, preview the population and begin a fresh recording. The wind command and query are unchanged. The canopy now uses angled lateral sprays and a correlated crown envelope. Close trunks interpolate the shaft and retain every branch attachment. Periodic cellular bark adds fissures, lichen and grain, with edge padding for leaf cutouts.
