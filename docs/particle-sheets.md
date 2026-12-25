# Particles that play a film

An emitter can draw every particle as a moving picture instead of the look of its kind: fire, smoke, dust, a splash, an explosion. The frames lie on one surface, in rows from the top left. This is also known as a flipbook.

Each particle plays the film from its own birth. Its size, turn, start frame and mirroring can differ from the next one's, so a few dozen particles of one film make a cloud that does not repeat.

```js
"Emitter": {
  "kind": "smoke", "rate": 0, "color": "#8a8078",
  "simulation": {
    "space": "world", "capacity": 48, "burst": 24, "lifetime": 3.4,
    "velocity": [0, 2, 0], "spread": [9, 1, 9], "acceleration": [0, 0, 0], "drag": 1.4,
    "radius": [3, 8], "sizeSpread": 0.4, "opacity": 0.9,
    "sheet": {"surface": "dust", "columns": 8, "rows": 8, "gas": true, "turn": 0.5, "foot": 0.2}
  }
}
```

`radius` is half the width of the picture and `aspect` its height over its width. `pe describe component.Emitter` lists every field of `sheet` with its unit, range and default.

- **Time.** The film takes the particle's `lifetime`, or `seconds` if you set it. `loop` starts it over, otherwise the last frame stays. With `ease` above 1 the film starts fast and slows to rest, as a blast does whose smoke hangs in the air. `blend` mixes each frame into the next, so 64 frames last several seconds without a visible step.
- **Place.** `foot` says where on the frame the particle sits. At 0 the picture stands on the particle, which suits a blast on the ground.
- **Order.** These particles are sorted from back to front over all emitters of the scene and drawn before other particles, so sparks show on top of smoke. They count toward the scene's particle budget like any others, with no limit of their own. Translucent models, such as the card of a filmed explosion, are drawn before all particles. A particle behind them is hidden by as much as they hide, judged by the mean distance of what hangs at that pixel.
- **Rings.** Dust that a blast drives over the ground leaves in every direction at one speed. Set `outward` on the simulation, with `drag` to slow it down, and let a `burst` start it.
- **Contact.** The picture fades where it meets geometry. `soft` sets the depth of the fade in metres.

## Gas that the scene lights

A film with its light painted in fits one time of day. With `gas: true` the frames hold how light passes through the gas, and the scene supplies the light.

| Channel | Meaning |
| --- | --- |
| Red | Sunlight that reaches the gas, 1 where nothing shades it |
| Blue | Light from the sky that reaches it |
| Alpha | How much it hides |
| Metallic | Its heat, 0 to 1 |
| Roughness | With `fireMap`, how bright its fire is |

The emitter's `color` is the colour of the smoke itself. `sceneLight: true` adds the lamps nearby. Heat glows by `fire` in `fireColor`: cool gas deep and dark, the hottest nearly white. Film the gas with the sun to its left, or set `sunRight`. The picture is mirrored when the scene's sun stands on the other side. `oneSided: true` prevents that for a film that fits one side of a thing beside it, such as smoke from a window.

Heat alone makes thin fire dark red, as each brightness has one colour. With `fireMap: true` heat is only the colour, and the roughness map says how much of the brightness is left: a value of 128 is a quarter, as the square of (value - 4) / 251. Thin yellow fire then stays yellow, and embers in the film of a flash keep their shades. It takes no more memory or reads. Without the field nothing reads that map.

`fluid.bake` makes such a film from a [simulated fire or smoke](fluid-studio.md), with an emitter that fits it. To film gas from elsewhere, render the red and blue passes with one lamp each and a white smoke. The channels are read as colour, so store them with the usual sRGB curve.

## A lens that pulls back

An explosion starts small and ends large, so a fixed view wastes most of the early frames. Film it with a lens that widens as the gas grows, about the point given by `foot`, and tell the emitter how: with `zoom: [start, power]`, frame `f` of `n` shows `start + (1 - start) * (f / (n - 1)) ^ power` of the full width. The particle then grows by the same amount, and two frames blend at the same scale.

## Motion between the frames

Gas that crosses much of its width from one frame to the next shows twice while they blend. A map of its motion prevents that: the particle moves both frames toward each other as it fades. The surface's normal map holds it. Red is motion to the right and green motion down, on the way from each frame to the next, by where a thing is half way there, with 128 for none. `motion` says what share of the frame's width and height a full value stands for. The motion of the last frame leads to the first one of a loop.

The map takes no more memory on the graphics card, as every surface has one, and the draw reads the surface once more a pixel. `fluid.bake` finds the motion by itself and adds it where it helps.

## Cost

Compute passes sort the particles, and only while there are any: two for up to 2,048 of them, four for up to 4,096 and 22 for 65,536. On an Apple M2 Max that takes under 0.1 ms of GPU time for 1,000 particles and about 0.5 ms for 100,000. The draw reads the surface up to four times a pixel. Large pictures on top of one another cost the most: prefer ten particles of a rich film to a hundred of a poor one. A scene without a sheet binds no surfaces and compiles none of this.

Transparent surfaces are at most 2,048 texels wide, 256 for each frame of an 8 by 8 sheet.
