# Orthographic games and UI-only screens

Add `plane` to the portable interface configuration. The presence of this object selects a single WebGPU atlas pass in the browser. With `"plane": {}`, the game can run a full-screen interface without a 3D scene. A blank project still has a Camera entity for its simulation contract. The planar renderer does not initialize geometry, shadows, postprocessing or GI. The distribution retains shared Wasm code and scene metadata for compatibility. GPU allocations include the shared atlas and an unused four-byte depth binding. The measurement excludes browser-managed surfaces.

The authoring example in [tests/fixtures/plane.ui](../tests/fixtures/plane.ui/config.json) maps an imported SVG sheet to a staggered tile strip, a moving animated marker and fixed reference points. Its complete scripts are in [plane.psy](../tests/fixtures/plane.psy) and [plane.game.psy](../tests/fixtures/plane.game.psy). The fixture is diagnostic geometry.

```json
{
  "images": {"sheet":"atlas"},
  "plane": {
    "axis":"xy", "center":[0,0], "height":12, "follow":"marker",
    "nearest":true, "snap":true, "sortY":true, "clear":"#101827",
    "sprites": {
      "marker": {"image":"sheet", "layer":3, "size":[2,2],
                 "region":[128,0,64,64], "frames":2, "fps":4}
    },
    "tiles": [{
      "image":"sheet", "origin":[-2,-2], "size":[1,1],
      "cell":[64,64], "columns":4, "cells":[1,2,0,1]
    }]
  }
}
```

- Use `xy` for side-on views with Y up and `xz` for overhead views with Z down. `height` is the world-space vertical span. The horizontal span follows viewport aspect. `center` is a world coordinate or an offset from a tracked root. Pointer hits return the intersection with Z = 0 or Y = 0 respectively.
- Sprite keys are entity IDs. A root transform supplies position, orientation and scale. Drivers also supply interpolated poses, visibility, tint and opacity. `size` is a world extent. `anchor` is a normalized point measured from the top left and defaults to the center. `flip` is a two-boolean array. `tint` accepts RGBA factors. Optional image `region` uses integer x, y, width and height in cooked pixels. Frames extend horizontally at the given rate and sample the simulation tick. Pause and seek do not advance a separate clock.
- `origin` is the upper left corner of a grid. `cell` is the tile size in cooked texture pixels. `size` is the tile size in world units. Row-major sheet and grid indices start at one. A zero cell is empty. The grid must have whole rows. `snap` rounds shared edges on the physical pixel grid. `nearest` chooses unfiltered sampling. Linear sampling clamps to the chosen subregion.
- Layers sort in ascending order with tiles before sprites at each layer. `sortY` orders sprites by screen Y within a layer. Stable ID resolves ties. The interface draws last and supports nine-slice panels through `slice`.
- Limit a scene to 32 tile grids, 2,048 sprites and 12,288 quads including all cells and clear color. The combined world and interface budget is 16,384. Use a single scripted scene. Streamed 3D levels and custom spatial postprocess graphs require the spatial renderer.

Use `ui.test` with `run` and `alpha` to query the camera center, ordered sprites, screen positions, projected hit points and culled counts. The first 256 visible sprites have individual rows. A live attachment supplies actual draw and GPU records. For a reproducible test, choose a new target folder and use the same path throughout.

```sh
python3 scripts/author.py tests/fixtures/plane.psy --out target/plane-example --browser
python3 tests/plane.py target/plane-example --browser
W=960 H=576 REPORT=target/plane-example node tests/plane.mjs
```
