# Layers on imported models

An import can lay moss, damp, soot, rust, snow, dried blood, mud, paint, veins or anything else over the material of a model. The layers follow the shape: they gather in hollows, hang from ledges, run down the relief and keep off what stands out. Two forms share the same settings.

| Form | What it does | Use it for |
| --- | --- | --- |
| `layers` | A list of up to 6, from the bottom up, painted into the pictures of the material. Drawing it costs nothing more than the bare material. | Nearly everything |
| `layer` | One second layer that the game still knows by itself. A script can take it away and bring it back with [`layerBlend`](materials.md). It costs one more texture slot. | What changes during play, such as snow that melts |

Set them for one material in `materials.<name>`, or for every material in `maps`:

```json
{"materials":{"Wall":{"layers":[
  {"name":"damp","tint":[0.45,0.43,0.4],"roughness":0.36,"on":{"below":{"at":0.34,"width":0.3}},"patches":0.3,"sharpness":0.15,"height":0.3},
  {"name":"moss","color":["#0e100a","#1e2213","#333719","#4d4b2a"],"roughness":0.95,"on":{"slope":66,"cavities":{"width":0.03,"strength":0.5}},"patches":0.45,"thickMm":16,"runs":0.05}]}}}
```

Lengths are metres of the finished model, and those whose name ends in `Mm` are millimetres. An unknown word is an error. `null` takes away a layer that the file brings.

A glTF file can carry both forms in `extras.psychoengine` of a material, with each picture as `{"index":N}`, a texture of the file. It can't name a `surface`, since that belongs to a project.

## What a layer is made of

| Setting | Value |
| --- | --- |
| `surface` | A surface of the project, for instance one from `fab.import`. Gives color, normal, roughness and metal. |
| `color` | A picture, one color such as `"#4a5d23"`, or two to six from its hollows to its tips. Without a color the layer changes only how the surface below looks. |
| `normal`, `mask` | Pictures. Red of the mask is read: 0 bare, 1 covered. |
| `roughness` | A number, a picture, or two numbers for where it is smoothest and roughest. |
| `metallic` | A number or a picture. |
| `tint` | Three numbers from 0 to 1 that multiply the color, or that of the surface below. |
| `size` | How many metres one repeat of its pictures covers. Without it they lie as those of the material do. |
| `thickMm` | How far it stands off the surface, up to 100. It changes light and relief, not the outline of the model. Deep snow needs geometry. |
| `grainMm`, `mottle` | How wide its tufts or crumbs are, and how much its color changes from place to place. |
| `opacity`, `shade` | How much of it hides the surface, and how dark the surface is at its foot. 0.35 for `shade`, and 0 for a film. |
| `glow`, `glowStrength` | Light that it gives off: a picture, colors, or kelvin from its rim to its middle, such as `[900,1150,1400]`. |

A layer with a color hides what glows below it, and one without lets it through.

## Where it lies

`on` names the places that it wants and `except` those that it keeps off. Each takes a number or an object, and `strength` from 0 to 1.

| Place | Takes |
| --- | --- |
| `edges`, `cavities` | `width`, 0.02 if nothing is said: what stands out of its surroundings, and what lies deeper |
| `above`, `below` | `at`, metres above the lowest point of the model, and `width` of the change |
| `slope` | `angle` in degrees around `way`, which is up if nothing is said |
| `near` | `at`, a point or a line through up to 8, and `radius` |
| `veins` | Threads that fork over the surface. `apart` and `width`, `from` for where they start, `clumps` from 0 to 1 for dense and bare spots, and `where` with any of the other places for where they grow thick |

| Setting | Value |
| --- | --- |
| `amount` | How much of those places it covers, 0 to 1 |
| `uneven`, `patches` | How ragged it is, and how long its largest patches are |
| `height` | How far the relief of the material draws it into hollows before it covers what stands above them |
| `sharpness` | How quickly its edge goes from bare to covered |
| `seed` | Another number gives another pattern |

The places `above`, `below`, `slope` and `near`, and everything that runs, need a model whose texture coordinates use each texel once. On pictures that repeat the import refuses them and says what works instead.

## What flows, dries and breaks

| Setting | Value |
| --- | --- |
| `runs`, `runWidthMm` | How far it runs down from where it begins, and how wide a run is. Runs follow the relief, join and end in a drop. |
| `splash`, `drops` | How far drops fly from `on.near`, and how many |
| `soak` | How much of it has soaked in, 0 to 1. Where little lies it only stains the surface. |
| `ring`, `ringMm` | How much of it has dried at its rim, as blood, coffee and hard water do |
| `sink` | How far it lies in the surface instead of on it |
| `cracksMm`, `crackWidthMm`, `crackDepth` | The plates that it breaks into, and the cracks between them |

Starting points:

- Snow: `{"color":["#aebac8","#d5dde6","#eef1f4"],"roughness":0.8,"on":{"slope":56},"patches":0.4,"uneven":0.5,"thickMm":22}`
- Soot: `{"color":["#050505","#100e0d","#1c1917"],"roughness":1,"on":{"above":{"at":2.1,"width":0.9}},"patches":0.5,"sharpness":0.05,"uneven":0.6,"opacity":0.92,"height":0.35}`
- Dried mud: `{"color":["#1d150d","#4a3a27","#6d5a40"],"roughness":0.95,"on":{"below":{"at":0.4,"width":0.3}},"patches":0.3,"thickMm":5,"grainMm":0,"cracksMm":45,"crackWidthMm":3,"height":0.3,"sharpness":0.8}`
- Dried blood: `{"color":["#4f1b10","#330f09","#190604","#0d0303"],"roughness":0.6,"on":{"near":{"at":[0,1.2,0.1],"radius":0.14}},"uneven":0.8,"patches":0.07,"splash":0.42,"drops":460,"runs":0.9,"thickMm":0.3,"soak":1,"ring":0.8,"ringMm":3,"cracksMm":6,"crackWidthMm":0.3,"crackDepth":0.35,"sharpness":0.97,"height":0.1}`. Its colors go from thin to thick.
- Veins: `{"color":["#120406","#2e080c","#4c161c","#74434b"],"roughness":[0.28,0.75],"on":{"veins":{"apart":0.17,"width":0.018,"clumps":0.6}},"uneven":0,"patches":0.1,"thickMm":6,"sink":0.35,"height":0,"sharpness":0.9,"shade":0.5}`

Look at the result in the light of the game. A layer that reads as a stencil usually needs a lower `amount`, smaller `patches` or a second layer of the same stuff with other colors and another `seed`.

## In the report and in play

`layers.<material>` of the import report lists each painted layer with the share of the surface that it covers. One that shows nowhere gives a warning. `relief.materials.<name>.layer` describes the second layer that stays one.

The second layer covers a point once `mask + height × (mask − material height)` passes one half, softened by `sharpness`, so mortar joints fill before brick tops. It is drawn in every profile, and `shading.layerBlend` in the report of a picture says whether it was. `shading: {layerBlend: false}` draws the material bare. Skin, hair, materials whose pictures lie in a lightmap and those with `relief: false` have no room for it, and the import says so. Put it in `layers` there. Nor does it take `opacity`, `soak`, `ring`, `sink`, `cracksMm` or `glow`. It keeps the usual texture sizes and does not stream as virtual tiles.

Layers of `layers` on skin hide its scattering, its pores and its wrinkles where matter of their own lies. One with only a `tint` does not.
