# Bounce light

Light that has bounced at least once comes from a field of probes centered on a point in the scene. Each probe keeps the light arriving from every direction as first-order harmonics with one more number for light from the horizon, and the mean distance to what surrounds it along six directions. A compute pass traces rays from the probes against the [scene's boxes and meshes](mesh-tracing.md#indirect-light). Surfaces, glossy reflections and air read the field.

## The grids

Three grids share one buffer. By default all three follow the point the camera looks at on all three axes. Set the camera's optional `probeTarget` to a world position `[x, y, z]` to center the bounce grids independently. For example, an aerial camera can keep its aim high while following a street where the light lands. Keep this point moving smoothly so grid cells can reuse their history. Direct lighting, reflection capture priority and camera aim still follow the original view. Omit `probeTarget` to restore the default.

| | Fine | Coarse | Wide |
| --- | --- | --- | --- |
| Standard: probes | 24 × 12 × 24 | 24 × 12 × 24 | 24 × 12 × 24 |
| Standard: spacing across, up | 1.22 m, 1.04 m | 4.91 m, 2.16 m | 20.2 m, 8 m |
| Standard: size | 28 × 11 m | 113 × 24 m | 465 × 88 m |
| Compact: probes | 16 × 8 × 16 | 18 × 10 × 18 | 18 × 8 × 18 |
| Compact: spacing across, up | 1.65 m, 1.36 m | 6.6 m, 2.63 m | 27 m, 11 m |

A probe keeps its record while a grid moves. A step of one cell replaces one plane of probes, and the others stay as they are. New probes get four times the rays on their first updates. The fine and the wide grid stand a little higher than the focus, since probes under the ground are wasted. The coarse one is centred on it, so that it reaches the floor of a room 8 m below. Where the wide probes are all hidden from a point, as above a cellar, the coarse ones that see it answer instead. A coarse or wide probe that holds no light yet, or is buried as on a steep slope, says nothing about a point, and the next grid answers in its place. Only one that holds light and does not see the point keeps it dark. The fine one still reaches 3 m below it, into a room under a hole in the ground.

A point reads the finest grid that covers it and blends into the next over the outer cells: 2.5 cells for the fine grid, 3 for the coarse one, 2 for the wide one. The blend follows the focus itself rather than the grid's steps, so a step moves no light. Past the wide grid a point reads the mean light along the side of the grid that it lies towards, and at a corner some of both. So far ground keeps the colour and brightness of the ground before it, and no edge crosses a meadow or a hill. Only where a side has no usable probe, as inside a mountain, do the others light the surface, and where none has one the sky's own estimate.

These four means lie behind the last probe. A small pass takes them after each update from the outermost four cells of each side. A probe counts for at most four times the geometric mean of its side, and a mean takes in 3 percent of the new one in a frame, more after a cut. A rail gun or a fire at the edge therefore lights the ground it reaches, up to the end of the grid, and leaves the country beyond as it was. Before, each point past the grid read the nearest probes at the edge, and one flash there coloured hundreds of metres of open ground.

A ray looks for boxes up to 80 m away. It looks up to 400 m for the ground, also where [boxes stand for mesh terrain](mesh-tracing.md#boxes-that-stand-in-for-a-model), and for everything whose triangles are traced. So a room on a high floor gets light from the street, and a far hill hides the sky behind it. The ground is kept as heights a metre apart near the focus and 5 m apart out to 320 m. In a [streamed world](streaming.md) they come from the ground of the cells, near and far, together with its mean colour at each point. So sunlit grass tints the wall above it there too, and sand another one.

A probe that would stand inside a solid object moves out through the nearest side. It counts as missing where that side leads into the ground. It does not stop right at the object, nor does a probe stay right beside something large: half of what it sees would be that surface, and a whole cell would get its shade, with a level line on the wall where the probe's light ends. So it keeps 0.3 of the grid's step from it, or half the way to what comes next.

A probe inside or right beside a small object, such as a person, a post or a shelf, would see little else and would tint a whole cell with it. So its rays start where they leave the box around that object, and the probe holds the light of the room. This holds for solid objects that stand free and are less than half the grid's step across, with everything that touches them sideways. It does not hold for lamps, for hollow or open meshes, or for parts of a wall, since the light behind a wall must stay out.

## Light from the horizon

First-order harmonics know from which side the light comes, but not whether it comes from the horizon or from above and below. They give light from near the horizon too much weight on level ground and too little on walls. The full second order would mend that with five more numbers for each colour. Outdoors one of them carries nearly all of it, because sky and ground change most with height. So each probe keeps that one, as a share of its light and the same for all colours. It takes 12 bits that the count of rays and the age had left over, and the record stays at 64 bytes.

The share for the horizon is one number, so it fits only light whose colours all come from the same sides. In a hall with fires and moonlight they do not: the red comes from a few places, the rest from everywhere. A wall that turned away from a fire then lost more red than had ever reached it and went green, in a hall without a green lamp. So the sum now looks at how far each colour leans to one side. A quarter of what a colour leans more than the whole goes back to it, and no colour of a surface keeps less than 45 percent of its part in the light from all sides. The brightness of the surface stays as it was. Against exact sums over 2,500 random fields made of fire, moonlight and stone:

| | before | now |
| --- | --- | --- |
| Error of the colour, sides that face the light | 1.0% | 0.9% |
| Error of the colour, sides that turn away | 7.2% | 5.9% |
| The worst twentieth | 18.7% | 15.6% |
| Green where no light is green | 0.7% | 0.2% |

A traced ray used to end after 80 m on [mesh terrain](terrain.md) too. A hill or a valley floor farther away then shone like the sky at the horizon. Both together, against the [path-traced reference](mesh-tracing.md#path-traced-reference). The first number is the difference of the mean, the second the error per pixel, of which 7 to 8 percent on Standard and 9 to 12 on Compact is the reference's own noise:

| View | Standard before | now | Compact before | now |
| --- | --- | --- | --- | --- |
| Level ground, one large box | +15%, 18% | +4%, 11% | +13%, 17% | +3%, 12% |
| Room sunk into it | −6%, 9% | 0%, 7% | 0%, 11% | +4%, 11% |
| Mesh terrain around a hole | +18%, 22% | +6%, 13% | +11%, 26% | +6%, 23% |
| The room in the hole | −2%, 8% | +2%, 8% | +5%, 12% | +9%, 13% |
| Valley of mesh terrain | +26%, 27% | +4%, 9% | −11%, 38% | −23%, 44% |
| Meadow of mesh terrain | +19%, 19% | +1%, 7% | +26%, 33% | +17%, 25% |

The valley on Compact is darker than before. Its boxes hide too much of the sky, and the surplus made up for a part of that. A resting picture stays as still from one frame to the next. Over some seconds the light of open ground drifts a little more, by 0.9 to 1.6 percent of its mean on Standard instead of 0.7 to 1.3.

At 1280 × 720 on a busy M2 Max, the median of six runs in turn: the light pass takes up to 0.08 ms more, of 3.7 to 4.8. The update of the probes costs the same in the room and on Compact. In a square kilometre of mesh terrain on Standard it goes from 0.32 to 0.45 ms, because rays along the ground go on for longer.

## Rest and wake

A probe averages its samples until it holds 40 of them, then rests. A resting field updates 162 of its 20,736 probes a frame, about 1,900 rays. Its light stands still: 0 of 10,000 pixels change by more than 2 levels in the median frame after the camera stops in a street, where it was 8 and at times 143. The grids it replaces traced 27,500 rays a frame for ever. The processor decides which probes to update from what changed. It reads nothing back from the graphics card, so the same run always gives the same picture.

A resting probe is still traced once in 128 frames, which slowly corrects what no rule foresaw, and goes on to hold 56 samples. The few rays of each turn move its light a little. So a probe that nothing has woken for about two minutes holds up to 166 samples. In the room of `tests/fixtures/lighting-depth.venom`, two and a half minutes after a cut, 24 pictures 64 frames apart differed from their mean by 0.34 percent on Standard and 0.36 on Compact. Now both differ by 0.13, with the same rays, the same brightness and the same distance from the path tracer. A change that no rule foresaw takes a minute and a half to show there instead of half a minute. All others wake the probes as before.

A probe whose light changed stays at 8 samples for 20 updates before it goes on to 40, in the fine and the coarse grid. Every new sample keeps the same share there, so the old light of a closed room goes through its many bounces and fades. A new probe has no old light and averages straight on. While both waited, at 12 samples and for up to 32 updates, the light of a still picture swung with the few samples for ten seconds after a cut. On a wall that a small lit box lights, in `tests/fixtures/lighting-depth.venom`, the root mean square distance from the light at rest was and is:

| Frames after the cut | Standard, before | now | Compact, before | now |
| --- | --- | --- | --- | --- |
| 60 to 120 | 12.4% | 8.2% | 11.2% | 11.1% |
| 120 to 300 | 8.0% | 2.6% | 10.3% | 6.5% |
| 300 to 600 | 1.6% | 0.5% | 8.9% | 2.4% |

The field rests one to two seconds sooner and traces a quarter fewer rays until then. Two seconds after a lamp goes out in a closed white hall, 6 percent of its bounce light is left on Standard and 5 on Compact, where it was 12 and 10.

| Change | What wakes |
| --- | --- |
| A box or model appears, jumps, stops or leaves | Probes around its old and new place, and those its sun shadow reaches |
| A box or model moves | The same probes, with more trust in the old light, so that it does not jitter around a passing car. Those next to it are traced in every frame, so that they still follow at once |
| A lamp changes, moves, or goes on or off | Probes within its reach, before and after. Those close to it get four times the rays |
| The sun, sky, fog or weather jumps | Every probe, with little trust in the old light |
| The sun, sky, fog or weather drifts | Every probe, kept awake with enough history that the light moves smoothly |
| Cloud shadows travel with the wind | None. Resting probes take their turns sooner: see [below](#moving-clouds) |

A clock changes the colour of the sky a little in every frame. That is a drift, and it wakes the probes only once the change adds up to something. It used to count as a jump in every frame, so no probe ever kept enough light to be calm. A wall in the shade of a street, under a computed sky with clouds, on Standard:

| The sun turns, in thousandths of a radian a second | Probes awake | Rays in a frame | Change between two frames | Error |
| --- | --- | --- | --- | --- |
| 0.07, the real sun | 100% → 0% | 27,492 → 1,944 | 2.0% → 0.5% | 3.4% → 0.7% |
| 0.5 | 100% → 59% | 27,492 → 15,945 | 2.5% → 0.6% | 3.7% → 1.0% |
| 5, a day in 21 minutes | 100% → 100% | 27,492 | 2.4% → 0.7% | 4.5% → 1.4% |
| 50 | 100% → 100% | 27,492 | 3.3% → 0.9% | 8.4% → 2.8% |

With a still sun it is 0.5 and 0.8 percent. On Compact at 5, the change between two frames falls from 2.2 to 1.2 percent and the error from 5.8 to 3.2.

Boxes that a page passes to `draw` count like any other box. They used to restart every probe whenever one of them moved.

Large objects wake a wide area. When more than eight such areas come up in one grid and frame, one region around them all wakes instead, so that a crowd of cars costs the processor little. With 100 cars moving within 15 metres the update of the light takes about 0.3 ms.

### The most rays in a frame

A sudden bright flash or cutoff moves the closest probes up the queue for six updates. This covers the eight corners of the cell containing the light and the four probes immediately beneath it in each of the two local grids. The priority fades with each update so the field follows the light back down. Small changes in brightness or position still wake nearby probes. They receive normal priority. Newly visible cells retain their head start and waiting probes continue to gain priority.

A frame traces at most 27,492 rays on Standard and 5,958 on Compact, whatever changes. That is what the earlier grids traced in every frame. When more probes are due, they queue. Those that have just entered a grid go first, since they hold no light at all. Then the nearest go first, counted in cells of their own grid, and every frame of waiting moves a probe one cell ahead. So a change arrives a few frames later in place of a longer frame, and no probe waits for ever. Rays beyond the usual number, for new probes and those near lamps, come out of what is left.

A new probe has few rays, and one of them can meet the wall right behind a lamp. While the probe holds few samples, its brightest ray counts for no more than the others together, with more allowed for each sample. Otherwise a whole house front would flash yellow until the mean has settled.

### Stills

`render.capture`, `view.capture` and `view.diagnose` hold the camera, so they need no more light than the last frame shows. With a `warmup` of 8 frames or more, and so by default, light comes first: up to 120 frames that draw shadows and bounce light but no picture, with up to eight times the usual rays, until every probe has come to rest. That takes about 55 of them. The frames of the warmup follow. The picture then shows the light that a player sees after standing still for a few seconds. A smaller `warmup` doesn't wait, and neither do `render.sweep` by default, the later frames of a clip and [path-traced stills](path-tracer.md).

Stills used to be taken after 16 frames, when many probes had hardly any light yet. Distance of a default still from one after 600 frames at 960 × 540, as the mean of all pixels in steps of 255, and the share of pixels that are off by more than 5:

| Scene | Standard, before | now | Compact, before | now |
| --- | --- | --- | --- | --- |
| `lighting-depth.venom`, a room with lamps | 0.6, 2% | 0.1, 0% | 1.0, 1% | 0.1, 0% |
| `highland.venom`, open country | 0.7, 1% | 0.1, 0% | 1.2, 0% | 0.2, 0% |
| `bench-courtyard.venom`, shaded walls | 3.5, 23% | 0.5, 0% | 12.3, 64% | 0.7, 0% |

On a busy M2 Max at 960 × 540 a still of the courtyard takes 1.6 to 2.1 s on Standard and 0.8 s on Compact, and one of the room 1.5 to 1.8 s and 0.7 to 1.1 s. When other work took more of the computer, the room took 2.6 to 3.4 s and 1.8 to 2.2 s, against 0.6 to 1.2 s and 0.5 to 1.0 s with a `warmup` of 7, which doesn't wait.

### Scenes with more boxes than rows

Rays test at most 98,304 boxes of models that can move, and fewer beside the boxes of static scenery. Up to 40,960 of them a piece of a model may stand as several boxes, and after that as one. `omittedProxies` under `geometry.visuals` in `inspect` counts the boxes without room. A scene that has some traces the ones that look largest from the focus, with more weight for those that glow. They are chosen again when the focus has gone 4 m. A film chooses them for every picture. A box that is taken in or left out for that wakes no probe: it is small or far, and nothing in the scene has changed.

After a cut every probe is new. One in eight of the coarse and the wide grid goes first, so that every place has some light almost at once: in the first frame on Standard, in the second on Compact. All probes have light after 17 frames. Until then a probe without light counts as missing, and its neighbours or the next grid answer.

A streamed world that moves its origin keeps the light of every probe. The grids count their cells from where the level opened, and the records on the graphics card move along with the origin. The next frame goes on as if nothing had moved.

A film has no limit. It traces every probe in every frame.

Small steps of the sun add up. Once their sum matters, the probes wake, so a slow day does not advance in jumps. A film updates every probe on every frame with fixed shares and never rests.

The reflection volumes rest too. After 120 frames without a change they trace one batch every 16 frames. A lamp that changes only wakes the volumes whose box it reaches, because a volume shows nothing outside its box.

A lamp in one place whose light changes by less than a quarter wakes the probes gently: they go on from what they have, as for a slow sun. Larger steps start them again. Changes below 3 percent add up for each lamp until they count.

### Moving clouds

The edge of a cloud's shadow is some hundred metres wide, so the light on the ground changes little while the shadow moves a few metres. The probes therefore stay at rest, and the distance that the shadows travel sets how often each takes its turn: once every 8 m in the fine and the coarse grid, and once every 16 m in the wide one. Each keeps the usual share of its old light. In still air nothing is added, and in a storm the limit holds. A jump of more than 80 m in one frame, as when the time is set, wakes every probe.

Clouds with `coverage: .85` and wind `[12, 5]`, 1,920 frames while a shadow leaves the ground, against a field that settles for 400 frames at each of 16 moments. "Flicker" is the mean change of a pixel from one frame to the next, relative to the light:

| | Rays a frame, before | now | Error before | now | Flicker before | now |
| --- | --- | --- | --- | --- | --- | --- |
| Standard | 27,492 | 7,516 | 7.2% | 6.7% | 0.65% | 0.06% |
| Standard, wind three times as fast | 27,492 | 18,661 | 6.9% | 5.8% | 0.53% | 0.07% |
| Compact | 5,958 | 2,146 | 9.3% | 9.2% | 0.08% | 0.12% |
| Compact, wind three times as fast | 5,958 | 5,331 | 7.4% | 6.2% | 0.21% | 0.06% |

The light is as close to the settled field as when every probe woke, or closer. On a wall above ground that a shadow leaves within 8 seconds the light trails the settled field by less than half a second in both.

## Cloth and plants

Rays do not meet the triangles of cloth and plants. A box stands in for each, for bounce light, for reflections, and for lamps without a shadow map. It lies where the model is now. The room that a model may move into widens only the box that decides whether to draw it.

* **Live cloth.** The graphics card moves it and nothing reads it back. So the processor follows a few of its outermost points: each hangs from the pinned points and feels the same wind, weight and colliders. The box lies around them and turns with the cloth, so a curtain is a thin plate that leans with it. A gown has no single direction, and its box counts as partly filled. The box moves only once the cloth has moved by 8 percent of its size, at least 3 cm, so a gust does not wake the probes in every frame. In a film the box lies around all points of the cloth.
* **Hair** keeps the box of its shape at rest.
* **Plants in wind** get a box around the shape at rest and the same shape where the wind leans it on average. The gusts swing about that place.
* **Displaced surfaces and materials with a vertex program** keep the box of the undisplaced shape. The processor does not know where the program puts a point, so a surface that a program moves far away lights its surroundings from its old place.

Against the solver, the box of a 2 m panel is 0.1 to 0.25 m off once it hangs in steady wind. In the first second of a gust it trails, by up to 0.7 m at 2 m/s and 1.9 m at 8 m/s.

A red cloth 2 m wide beside a 1 m box on open ground, against the [path tracer](mesh-tracing.md#path-traced-reference). Error is the summed difference over the reference's light and includes 3 to 5 percent of noise. "Before" had the box that decides what to draw:

| View | Standard before | now | Compact before | now |
| --- | --- | --- | --- | --- |
| Lit side | 40% | 9% | 15% | 9% |
| Shaded side | 42% | 10% | 16% | 11% |
| Past the box | 22% | 10% | 12% | 10% |
| Lit side, wind | 38% | 9% | 14% | 8% |
| Shaded side, wind | 43% | 19% | 20% | 9% |
| Past the box, wind | 21% | 10% | 12% | 10% |
| Plants in wind | 15% | 15% | 15% | 15% |

On the shaded side in wind on Standard, 9 of the 19 percent lie on the cloth itself and are a fault of the reference: there the leaning cloth lies inside its own plate and shades itself.

The shaded side of the cloth gets as much bounce light as in the path tracer, and gets it from its first frame. It had a sixth of that.

Two walls in the shade, with a flag of 2 m or a head of hair hanging in front of them, are 7 and 8 percent off on Standard and 10 and 13 on Compact. The same walls alone are 8 and 9 percent off.

### Leaves

The crown of a tree is a few boxes, too, and a ray that meets one goes on with some chance. That chance used to be the share of holes in the texture alone, whether the box was full of leaves or held a single twig. In a test forest the boxes of a sparse crown let 27 percent of all rays through, its leaves 44 percent.

Now the surfaces of every piece with an alpha test are measured when its mesh arrives. A small grid over each side of a box counts the layers there. So a wall with a hole in its texture still is one closed layer, while the leaves of a crown hide each other and leave gaps. With that the boxes let 46 percent through, and 25 instead of 27 percent in a dense crown.

A ray that ends on leaves used to see one side of the box, in the dark if the sun was behind it. Leaves lie every way and let light through, so it now sees the mean of leaves in the sun of that direction, and the light of the sky from both sides. This counts for textures of leaves and for the material family `foliage`.

Light of the ground in live cells against the path tracer, high sun on dense trees and low sun on sparse ones. Each picture had 120 frames for the probes to settle:

| View | Mean, before | Mean, now | Error, before | Error, now |
| --- | ---: | ---: | ---: | ---: |
| High sun, near | -9% | -5% | 10% | 7% |
| High sun, from above | -5% | -3% | 7% | 5% |
| High sun, against the light | -9% | -6% | 10% | 7% |
| Low sun, near | -11% | -4% | 20% | 16% |
| Low sun, from above | -5% | 0% | 14% | 11% |

## Light stays behind walls

Three rules keep light out of closed rooms:

* **A ray sees the far wall.** A ray that meets nothing within its reach gets the light of the sky. The fine probes used to look only 11 m far, so a probe at one end of a 16 m hall saw sky where the far wall was.
* **Each axis is tested alone.** A surface asks how far a probe can see in its direction. The distances along the axes used to be blended, so a probe just under a floor seemed to see up through it at a slant. Now each axis counts as a wall across it, at the distance the probe measured. For flat walls along the axes this is exact, corners included.
* **A probe remembers only near distances.** It keeps the mean and the spread of the distances around it, up to 1.5 cells along each axis, which is as far as the points that read it lie. The limit used to be 11 to 80 m. Over a roof that ends beside the probe a few rays then fell past the edge to the street, the spread grew, and the whole roof seemed open. The inner edges of a room lie just there, so they had a bright line by day and a dark one by night.

A probe inside a wall has no light to give, so it must not count. It is marked as buried when more than a quarter of its rays end on the inner side of a [solid surface](mesh-tracing.md#design). Walls without an underside used to be open sheets, and the probes in them stayed valid and black. The floor and the walls beside them had a dark line 10 cm wide: 3 cm from such a wall the floor had 0.024 instead of 0.15.

The same goes for probes below [mesh terrain](terrain.md). They used to count, which drew dark bands where a slope bends. Deep in a mountain the rays of a wide probe end before they meet its slopes. So one more ray goes straight up, and a probe is buried if it meets the ground from below. On Compact the ground is made of [boxes](mesh-tracing.md#boxes-that-stand-in-for-a-model), and rays that meet one of them from below count the same way.

An update has only 9 rays on Compact and 12 on Standard. They used to decide alone whether the probe is buried. Below a hill about 4 of 9 meet the ground from below, and now and then only 2 did. Then the probe counted for up to two seconds and lit the hill with the dark under it, so dark patches came and went on the cliffs of highland. Now each probe keeps the mean of that share, as it does for its light, in ten bits that nobody read. Under steep hills many rays end on the upright sides of the boxes, which tell nothing. So a ray that meets a box of the ground from below counts four times: probes in the open come to 0.18 at most, against the limit of 0.25. And a wide probe whose way out of one box ends in the next one counts as missing.

Ground steeper than 45 degrees used to get the boxes of a wall. Such a flank was a flight of steps with light between them, and none was marked as ground, so probes inside counted and stayed dark. From two views of a steep slope in highland, 0.35 and 0.45 percent of the picture had less than half its light on Compact, all the time. Now there are no such spots, with 3,239 boxes instead of 3,468.

This costs no rays. Highland on Compact, 480 to 2,400 frames after a cut, in 30 looks. "Dark" is the share of the picture that has less than 0.7 of its usual light, in the worst look. The error is the one against the true surface, over 8 looks, of which 5 percent is the reference's noise:

| View | Probes that change sides in 16 frames, before | now | Dark, before | now | Error before | now | Standard |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Valley, from high up | 8.7 | 0 | 4.4% | 0 | 6.7% | 6.5% | 6.8% |
| Meadow | 33 | 0 | 0.7% | 0 | 5.7% | 5.6% | 5.4% |
| Valley floor | 32 | 0 | 3.3% | 0 | 6.5% | 6.4% | 6.9% |
| Ground around a sunken room | 35 | 0.1 | 5.3% | 0 | 9.8% | 9.8% | 11.5% |
| In that room | 107 | 0.9 | 0 | 0 | 7.6% | 7.6% | 6.6% |
| Steep slope | 147 | 0.1 | 8.0% | 0.1% | 10.6% | 6.3% | 7.4% |
| Steep slope, from high above | 148 | 0.8 | 7.6% | 0.1% | 17.6% | 6.9% | 7.2% |

In a closed hall with a roof 0.3 m thick, the light by day and by night should be the same. It differed by 1.7 percent on average and by 40 in the worst thousandth of the pixels on Standard. Now that is 0.03 and 0.7 percent. On Compact, whose cells are a third larger, it goes from 1.9 and 64 percent to 1.2 and 24.

Mean light in a room 16 m wide with walls 0.3 m thick, against the [path-traced reference](mesh-tracing.md#path-traced-reference) at 512 paths a pixel. Error is the summed difference over the reference's light, and includes the reference's own noise of 4 to 12 percent.

| View | Reference | Before | Now | Error before | Error now |
| --- | --- | --- | --- | --- | --- |
| Closed room, ground floor | 0 | 0.0294 | 0.0005 | | |
| Closed room, 10th floor | 0 | 0.1403 | 0.0007 | | |
| Open room, ground floor | 0.053 | 0.088 | 0.060 | 58% | 16% |
| Open room, 10th floor | 0.061 | 0.140 | 0.070 | 145% | 19% |
| Back of the 10th floor | 0.035 | 0.144 | 0.044 | 311% | 31% |
| Street | 0.113 | 0.118 | 0.118 | 38% | 15% |
| City from the 10th floor | 0.113 | 0.117 | 0.113 | 22% | 11% |

Before, the 10th floor was above both grids and got plain sky light.

## Cost

Test city with a 12-storey tower, on a Windows 11 laptop with an RTX 4090. "Before" is the pair of grids that this field replaces. Other work shared the computer, and the card changed its clock with the load, so each time stands with its clock.

`giUpdate` on desktop at 1080p, still camera, in ms at the core clock in MHz:

| View | Vulkan before | Vulkan now | Direct3D 12 before | Direct3D 12 now |
| --- | --- | --- | --- | --- |
| Room, 10th floor | 0.184 at 945 | 0.039 at 1451 | 0.098 at 2166 | 0.089 at 1644 |
| City from the 10th floor | 0.143 at 665 | 0.039 at 1331 | 0.077 at 2308 | 0.042 at 2310 |
| From the air | 0.124 at 465 | 0.036 at 1815 | 0.094 at 2340 | 0.095 at 1768 |
| Street | 0.065 at 1222 | 0.037 at 1121 | 0.069 at 2305 | 0.065 at 1788 |

The fair pairs are those with about the same clock: the street on Vulkan and the city on Direct3D 12, each a little over half the earlier time. The rest shows how much the clock hides.

In Chrome at 1280 × 720, Standard. Chrome rounds pass times to 0.066 ms:

| | Rays a frame, before | now | `giUpdate` before | now |
| --- | --- | --- | --- | --- |
| Still, three views | 27,494 | 1,945 | 0.07 to 0.13 at 1950 to 2355 | 0.07 to 0.13 at 2175 to 2355 |
| Walking | 27,542 | 16,503 | 0.07 at 2355 | 0.07 at 2355 |

With exact timestamps, in the street of the test city, median of 900 frames at 2,340 to 2,355 MHz. "Without the limit" is this field before it had one and before moving boxes woke it more gently:

| `giUpdate` in ms (rays a frame) | Before | Without the limit | Now |
| --- | --- | --- | --- |
| Still | 0.078 (27,494) | 0.069 (1,942) | 0.066 (1,942) |
| One lorry at 14 m/s | 0.078 (27,595) | 0.116 (43,402) | 0.088 (24,384) |
| 100 cars at 14 m/s | 0.081 (29,391) | 0.117 (44,469) | 0.089 (27,492) |
| Sun moving without a pause | 0.079 (27,494) | 0.100 (35,395) | 0.091 (27,492) |

At 2560 × 1440 in Chrome, the median of two runs of 900 frames each, alone on the card at 1,605 to 1,770 MHz. "Forward" is the pass that lights the surfaces and reads the probes, "frame" is all passes together:

| In ms | `giUpdate` before | now | Forward before | now | Frame before | now |
| --- | --- | --- | --- | --- | --- | --- |
| Street, still | 0.102 | 0.087 | 1.53 | 1.87 | 3.47 | 3.77 |
| Street, walking | 0.116 | 0.098 | 1.76 | 2.08 | 4.04 | 4.27 |
| Street, one car passing | 0.103 | 0.092 | 1.52 | 1.84 | 3.44 | 3.73 |
| Open ground, still | 0.072 | 0.070 | 1.94 | 2.14 | 4.25 | 4.41 |
| Open ground, walking | 0.058 | 0.052 | 1.74 | 1.85 | 4.04 | 4.10 |
| Open ground, one car passing | 0.073 | 0.068 | 1.94 | 2.09 | 4.26 | 4.33 |

So the update is cheaper, and reading the probes costs more: 0.2 to 0.3 ms a frame in the street, up to 0.2 ms on open ground.

Most of that pays for light that was not there before. Past about 40 m, and outside the height the grids used to have, a surface took the colour of the sky and read no probe. Now it reads the wide grid. The parts of the forward pass, measured by leaving them out of the shader, at the same size and scaled to 1,800 MHz. The first two rows are single runs:

| In ms | Street | Room at 30 m | View over the city from 30 m |
| --- | --- | --- | --- |
| Everything but the probe light | 1.13 | 1.35 | 1.18 |
| Without the wide grid and its edge | 1.58 | 1.82 | 1.29 |
| All of it | 1.83 | 1.86 | 1.75 |
| The earlier grids | 1.44 | 1.25 | 1.34 |

The tests of what a probe sees cost up to 0.1 ms, blending past the edge of the wide grid nothing that shows. Neither memory nor the order of the loop is the limit: it is no faster when every pixel reads the same eight probes, and when all pixels take their first grid in the same turn. A lookup that computes the same with fewer steps saved at most 0.04 ms (medians of four runs each, in turn), so it was left out. Only fewer taps would save more: half of them take off 0.2 to 0.3 ms, with another picture.

On this card most of the time does not depend on the rays, so a still scene saves little. At the same number of rays the field costs about a tenth more than the earlier grids. A slower card should gain more from the rays that rest, which is not measured.

After a cold start or a cut the grids need about ten seconds until all of them rest, because the wide one takes its samples slowly. Compact goes from 5,958 to 553 rays at rest.

A jump of the sun indoors is about 85 percent done after 30 frames on Standard, where the old grids reached 63. The light of such a jump is weak against the noise of the rays, so this can be off by ten percent. A lamp switched on or off on the lower floor of the test tower is 94 percent done after 30 frames on Standard and 89 to 90 on Compact, where the old grids reached 92 to 95.

Memory for the whole field, with the ground heights and the reflection volumes:

| Quality level | Before | Now |
| --- | --- | --- |
| Mobile, Compact | 1.34 MB | 2.08 MB |
| Standard, High, Ultra | 2.01 MB | 3.94 MB |

It counts in `memoryEstimate`, outside the [memory pools](graphics-memory.md). In the browser the test city's total on Standard goes from 162.0 to 163.9 MB.

## Limits

* On open ground the mean light lies within 6 percent of the reference on Standard. On Compact, rays meet [boxes](mesh-tracing.md#boxes-that-stand-in-for-a-model) instead of mesh terrain. In highland the mean lies between 3 percent below and 4 percent above that of the true surface.
* The sunlit top of a wall around a hole lights the ground beside it. In the path tracer that light ends after about 20 cm. The fine probes stand 1.2 m apart and spread it over 2 m, so the rim is 10 to 15 percent too bright on average.
* Past the wide grid all ground on one side gets the mean light along that side. A dark valley far away looks as bright as the country before it until the player comes nearer.
* The grids surround the point the camera looks at, not the camera. A third-person camera far from that point stands in a coarser grid.
* Boxes past 80 m block no bounce light, except those of the ground. On Compact that is every object. A closed hall longer than that would let sky in.
* The wall test is exact only for walls along the axes. A slanted or very thin wall can still let some light through.
* A lamp or an object that never stops moving keeps the probes around it awake. A car that drives by costs about 11,000 rays a frame, and a box of a lorry's size at 14 m/s about 13,000, or 3,600 on Compact.
* When everything changes at once, as in a jump of the sun, the limit spreads the update. Of the old light at most 12 percent is left at the probes nearest to the focus after half a second, and 3 percent within eight cells and 12 percent at the edges after a second. On Compact half a second leaves up to 21 percent within eight cells.
* Under clouds with a bright sky the light still wobbles by some percent, because few rays meet the bright part of the clouds.
* A large cloth that flaps in a storm moves its box several times in ten seconds and keeps the probes around it awake. Beside a panel of 2 m that is so at 32 m/s, about 23,000 rays a frame on Standard. At 16 m/s they rest.
* A cloth, a plant or a skinned model bounces light as a box or a plate of one colour. No light passes through thin fabric to what lies behind it.
* Everything here assumes 60 frames a second. At 30, a change takes twice as long to arrive.
* A closed room with bright walls rests a little too dark after a cut. In a white hall with one lamp it is 5 percent below the light it reaches when the lamp goes on later. Holding new probes back as well would close that gap, and bring back the swing above.
* The harmonics blur light from small bright openings.
* Inside an object whose box proxy is solid, such as a closed pipe on Compact, no probe is valid. Such a point takes a little light from probes outside: 2.7 percent of the open ground's in the test pipe, 0.5 percent before.

## Inspect it

`renderer.report().lighting` gives `grids` (three entries, with their probe counts), `probes`, `probesUpdated`, `probesAwake` and `raysScheduled`. `grid`, `spacingY` and `gridShift` give each grid's corner, height step and wrap. The desktop player's `inspect` has `probes`, `probesAwake` and `raysScheduled` under `metrics.graphics.lighting`. `giUpdate` in the pass times covers probes and reflection volumes.

The moving planes, the sleeping probes and the blend at grid edges follow [Scaling probe-based real-time dynamic global illumination for production](https://jcgt.org/published/0010/02/01/) (Majercik and others, 2021). Two things from it are left out. It decides on the graphics card which probes sleep, from how much their light varies, and that needs a readback that arrives at a different time in every run. It also keeps distances in an octahedral map per probe, which takes several times the memory of the six directions here.

## Verification

```sh
./scripts/with-env venom test --release packages/render/src/probe_grid_tests.blood
./scripts/with-env venom test --release packages/render/src/probe_wakes_tests.blood
./scripts/with-env venom test --release ffi/wgpu/bounced_light_tests.blood
```

The first two check how far the grids reach, that one step replaces one plane, that a still scene stays under a tenth of the earlier rays, that less than 13 percent of the old light remains around the focus half a second after a change, that no frame traces more rays than the limit and no probe waits for ever, that a slow change never restarts the probes, that only probes with old light hold back, and that only probes near a change wake. The third draws on the graphics card: a red wall in the sun must colour the floor beside it, a flash at the edge of the grids must not light the country beyond, a lamp that comes on or goes out must change the shade beside it evenly, and a bright lamp close to a floor or a wall must give each the light that is due.
