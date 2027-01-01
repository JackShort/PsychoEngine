# Liquid that gushes, tears and falls

An emitter can draw all its particles as one wet surface instead of sprites: blood from a wound, water from a burst pipe, oil from a barrel. The liquid leaves as a bundle of strands that twist around each other, run together where they touch, open into sheets, and tear into strings and drops on their way.

```js
"Emitter": {
  "kind": "embers", "rate": 0, "color": "#5c080b",
  "simulation": {
    "space": "world", "capacity": 1536, "lifetime": 1.3,
    "velocity": [0, 5.2, 0], "spread": [0.7, 0.45, 0.7], "volume": [0.025, 0.004, 0.025],
    "acceleration": [0, -9.8, 0], "drag": 0.12, "wind": 0, "radius": [0.02, 0.017], "sizeSpread": 0.2,
    "collision": {"floor": 0.0, "restitution": 0},
    "liquid": {}
  }
}
```

`liquid` needs `space: "world"` and turns on the stateful simulation by itself. Everything else about [stateful particles](cloth.md#opt-in-stateful-gpu-particles-worldparticlesconfig) holds: forces, collisions, `turbulence`, `subEmitter`. It does not go with `sheet` or `ribbon`.

| Field of the emitter | What it means for a liquid |
| --- | --- |
| `color` | The colour of a deep layer. A thin one lets the light of what is behind it through and looks lighter and redder. |
| `radius` | Of an average strand, in metres, at birth and at the end. The thickest is 1.5 times as wide, the thinnest 0.4 times. |
| `volume` | Half the width of the opening. About 1.25 times the radius makes one rope of the strands. |
| `spread` | How far the strands wander. They sway smoothly, and this is how wildly. |
| `rate` | Nodes of the strands. 800 to 1,500 a second suit a jet of 3 to 6 m/s. Below about 400 it falls apart into drops. |
| `kind` | Has no effect on its look. |

| Field of `liquid` | Default | Meaning |
| --- | --- | --- |
| `roughness` | 0.14 | Of the surface. |
| `join` | 0.6 | How far apart strands still run together, in their own radii. |
| `thickness` | 1 | How much light a layer holds back. 1 is as dense as blood, 0.2 as thin as wine. |
| `tear` | 1 | How soon strands tear: 0 never, 1 as blood does, 2 twice as soon. Thin strands tear sooner by themselves. |
| `inherit` | 0.5 | Share of the emitter's own velocity that the liquid leaves with. At 1 it flies along with a wound that moves, at 0 it stays behind as an arc. |

`pe describe component.Emitter` lists them with their ranges.

## An arterial spurt

Place the emitter on an actor of its own, without a `parent` and with a Driver. Every tick, put it on the wound, turn it, and set how much leaves and how fast. Between two ticks the engine carries the place, the direction, the size and the speed on evenly, so a wound that swings or runs leaves one unbroken arc and no clump for every tick.

```venom
@derive(std.Json)
struct Gush { snap: bool, translation: [f32; 3], rotation: [f32; 4], emitter: Flow }
@derive(std.Json)
struct Flow { rate: f32, speed: f32, size: f32 }

// `wound` is the place of the opening, `aim` turns +Y to where the blood leaves, `since` counts ticks.
fn gush(mut f: pe.Frame, wound: [f32; 3], aim: [f32; 4], since: u32) {
    let t = since.to_f32() / 60.0f32
    // The heart beats about once a second and weakens over six seconds.
    let beat = std.num.max(std.f32.sin(t * 6.6f32), 0.0f32)
    let life = std.num.max(1.0f32 - t / 6.0f32, 0.0f32)
    let push = (0.45f32 + 0.55f32 * beat) * std.f32.sqrt(life)
    f.change("blood", Gush {
        snap: true, translation: wound, rotation: aim
        emitter: Flow { rate: if life > 0.0f32 { 1150.0f32 } else { 0.0f32 }, speed: push, size: 0.7f32 + 0.3f32 * push }
    })
}
```

- Pulse `speed` and leave `rate` alone while the wound is open. Strands stay joined as long as births keep coming.
- Keep `rate × lifetime` at or below `capacity`. The capacity is rounded down to a multiple of 64.
- A jet rises `speed² / 19.6` metres: 5.2 m/s is 1.4 m.
- Move an emitter to another wound only while its rate is 0. A hop of more than 25 m/s starts a new strand.

## How it is drawn

A compute step turns the particles into pieces of strands and into drops, once for each picture, and asks the probes for the light around them. One pass keeps the nearest surface, a second adds up what touches there, so that neighbours melt together, and a third lights the sum once per pixel: sun and lamps with their shadows, the light of the probes, reflections, and what shines through a thin layer. The result has its own depth and movement, so fog, focus, motion blur and the filters over time treat it like any other body.

The cost follows from the pixels that the liquid covers, not from the number of particles. A level without a liquid emitter links none of these programs, and a picture without liquid in the air records none of the passes and keeps no images for them.

Sixty jets of 1,500 particles each (90,000), all in view at 2560×1440 under a moon and one lamp, with nothing else running on an M3 Max:

| Pass | ms |
| --- | --- |
| `liquid front` | 0.50 |
| `liquid body` | 0.55 |
| `liquid surface` | 1.02 |
| The whole picture with the jets, less the same picture with all of them dry | 2.37 |

The last row also holds the steps of the particles, `liquid shape` and what the filters after it take longer. Every further lamp that reaches all of this liquid adds 0.4 to 0.5 ms, because each pixel looks up its shadow.
