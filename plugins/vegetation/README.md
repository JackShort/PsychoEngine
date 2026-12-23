# Vegetation

Plants that live. Each plant is a plot with a species, an age and its share of light, water and soil. Plots grow, flower, shed leaves, spread seeds and die. The plugin also bends grass and draws ground cover.

## Use it

- `vegetation.configure` turns the plugin on for a project and `vegetation.clear` removes it. `vegetation.create` resolves the recipe of a species or a biome, and `vegetation.compile` turns it into a growth profile or a scatter of plants. `vegetation.site` tells how well a place suits each kind of plant.
- Every command is listed by `engine api`. `sdk.types` lists the methods of the game script with their arguments.
- In the game script, `f.plugin("vegetation").methods` has the queries and commands. A query answers at once with the state of the tick before. A command takes a unique key first and answers in `f.results[key]` on the next tick.

## Examples

- [use.psy](examples/use.psy) plants one oak and reads its plot.
- [grove.psy](examples/grove.psy) builds four species and lets a clearing pass through the seasons.

Run `use.psy` with `script.run` in a blank project. The others are whole scenes. This builds one, plays its routes and opens a preview.

```sh
./scripts/with-env python3 scripts/author.py plugins/vegetation/examples/grove.psy --out target/scene --preview
```

## Build the model of a plant

[plants.psy](examples/lib/plants.psy) is a library that turns a recipe into a model. Put its text before your program, or write `// @use plants` when you build with `scripts/author.py`.

```js
const {source}=await call("vegetation.create",{preset:"valley-oak",patch:{bark:{map:null},leaves:{map:null}}})
const plant=vegetation.generate(source,{age:.5,variant:2,detail:.5,slope:[.12,-.06],light:[.4,1,.2],
  obstacles:[{min:[3,0,-4],max:[7,9,4]}]})
const made=await vegetation.prepare(plant,{base:ctx.revision,id:"oak"})
```

`made.refs` has a `visual` for the wood, the crown and the flowers. The patch asks for plain colors. To use textures, keep the names in `map` and pass `surfaces` to `prepare`: a map from each name to a surface of the project. Large trees at full `detail` need more steps than `script.run` allows. Lower `detail` or use `script.submit`.

Positions use metres. An angle with the suffix `Deg` uses degrees. `slope` is the fall of the ground along X and Z. Each obstacle is a box that branches must avoid. `age` goes from 0 to 1. `vegetation.summary(plant)` returns the size, the wind joints, the trunk collider and the mesh cost. The same species, seed and variant always give the same plant.

### Conifer branch tips

Use the optional `needles` leaf shape on a conifer for hanging side sprays with a short upward turn at the end of each bough. The last card's centre vein crosses the branch tip. Its width scales down toward the upper crown. The same recipe with `shape:"frond"` retains the original fan arrangement. The spruce preset still uses that arrangement.

The option shares the existing frond material, wind rig, collision shapes and growth profile. An exclusion can prevent a spray from fitting. The generator skips that spray.

At two requested sprays per branch, the generator adds one more to retain both side sprays and a tip. Other counts retain the requested number. A two-spray spruce can therefore cost more triangles at low detail. Camera inspection is still needed to assess alpha coverage and simplified geometry.

### Close detail

Use `premium:true` at detail 0.75 or higher for shaped tree collars and curled broadleaf sprays. The default is `premium:false` and detail 1. For upright stems, the lowest rim is clamped to at least 9% of the local stem radius below the supplied ground plane at all detail levels. This adds no vertices or triangles. Pass a local slope for individual sloping sites. A model shared across different terrain samples has one ground plane.

A collar samples the stem surface and follows the bark coordinates into the branch. The root flare follows the original paths on eligible single stems. Tight attachments and short roots fall back to the simpler geometry. Supplied obstacles disable this extra shaping to respect swept clearances. A tilted base still extends down to the local ground when close detail is requested. If that extension or the trunk is obstructed, generation rejects the build. The generator retains the same seed streams, branches, wind rig, leaf anchors and collision proxies between the two detail choices.

## Live plots

Plots sample at most 12 neighbours within reach each time they update. Up to 128 plots are active at once, and another 128 can sleep: their age, seeds and soil stay as they are until they return. The plugin remembers 128 plants that were removed for good.

Assign a nonzero stable project integer and set `patch:true` for a colony. Up to 128 plots can be active. Four seed guilds cover deciduous trees, conifers, meadow plants and marsh plants. A project can define 16 species profiles with arbitrary IDs from 5 upward. Define them on the initial tick. Set the corresponding `profile` slot on each plot. Reusing an occupied ID, changing the guild of an occupied slot or providing non-monotonic growth knots fails.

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
