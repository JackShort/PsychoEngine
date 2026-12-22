# Debug draw

A world script can return a `debug` value from `step` to draw lines, boxes, spheres, points and labels over the scene. It is for looking at what a script is doing: a path, a trigger volume, a target, a number above an actor.

Debug draw is presentation only. It is never part of the simulation, a save, a recording or a digest, and a player draws it only where the host turned it on. An export leaves it off unless you ask for it.

## Return it from `step`

```js
export function step(state, f) {
  return {
    state,
    debug: {
      lines:   [{from: [0, 1, 0], to: [4, 1, 0], color: "#ff5533", width: 2}],
      boxes:   [{center: [4, 1, 0], size: [2, 2, 2], rotation: [0, 0.3827, 0, 0.9239], color: [0.2, 0.8, 1]}],
      spheres: [{center: [0, 1, 0], radius: 1.5, xray: true}],
      points:  [{at: [4, 2.2, 0], size: 8}],
      labels:  [{at: [4, 2.4, 0], text: "goal 4.0 m", size: 2}]
    }
  }
}
```

The value is replaced on every step. Leave `debug` out, or return `null`, and nothing is drawn for that step. The types are `DebugDraw`, `DebugStyle` and `DebugColor` in the script type declarations.

Positions are world metres. Line widths, point sizes and label sizes are screen pixels, so a mark keeps its size at any distance.

| Primitive | Fields | Notes |
| --- | --- | --- |
| `lines` | `from`, `to`, `width?` | Width 1 to 8 pixels, default 1.5. |
| `boxes` | `center`, `size`, `rotation?`, `width?` | `size` is the full extent on each local axis. `rotation` is a quaternion XYZW. Drawn as 12 edges. |
| `spheres` | `center`, `radius`, `width?` | Drawn as three rings of 24 segments. |
| `points` | `at`, `size?` | A round dot, 1 to 32 pixels across, default 6. |
| `labels` | `at`, `text`, `size?` | Up to 64 characters, centred above `at`. `size` is pixels per font cell, 1 to 6, default 2. |

Every primitive also takes:

- `color`: `"#rrggbb"`, `"#rrggbbaa"`, or `[r, g, b]` / `[r, g, b, a]` with channels from 0 to 1. The default is amber.
- `xray`: `true` draws through scene geometry. By default a mark is hidden where the scene is in front of it.

Labels use a built-in 5 by 7 font that covers printable ASCII. Any other character draws as a hollow box. Labels sit on a dark plate so they stay readable over bright scenes.

### Limits and bad input

One frame holds at most 16,384 marks. A line or point is one mark, a box is 12, a sphere is 72, and a label is one per character. A primitive that does not fit is left out whole.

Bad input never fails the step and never fails the frame. An entry with a missing field, a non-finite number, a coordinate beyond one million metres or a malformed colour is skipped. `renderer.debug_draw_report()` returns how many primitives of each kind were drawn and how many were skipped:

```json
{"enabled":true,"marks":98,"capacity":16384,"skipped":0,"lines":1,"boxes":1,"spheres":1,"points":1,"labels":1}
```

## Turn it on

The pass is off until the host calls `renderer.set_debug_draw(true)`. While it is off, the `debug` value is ignored and no GPU resources are created for it.

**Exports.** Off by default. Ask for it explicitly:

```sh
pe export . --output dist/web --debug-draw
```

or, for a session, `export.web` with `"debugDraw": true`. This writes `"debugDraw": true` into the export's manifest, and the web runtime reads that flag when it creates the renderer. Only the two manifest copies differ from an export without the flag. The game files and the build ID are the same. Exporting again to the same directory without the flag removes it.

**Previews.** `render.capture` accepts `"debugDraw": true` for a single still. It is off by default, so existing captures and records are unchanged.

## What it cannot affect

- The simulation never reads it. The `debug` value goes into a holder that the step does not see again.
- It is not serialized. Saves, recordings, rewinds and the state digest are identical with and without it. A world restored from a save has no debug value until its next step returns one.
- It draws after the scene has been presented to the display, so it does not feed exposure, bloom, temporal history or any other pass.

## What is not supported

- Only the world `step` return carries `debug`. Behaviour module hooks in the SDK cannot emit it, because the dispatcher rejects any output from a behaviour.
- The orthographic `PlanarRenderer` does not draw it.
- Film renders and other offline frames do not draw it. They have no display target.
- Capture sweeps (`series`) ignore `debugDraw`.
- The pass is not listed in the frame graph journal.
- Depth testing reads the scene depth at internal resolution, so the hidden edge of a mark can be up to one internal pixel off when the display is upscaled.

## Where it lives

| Part | File |
| --- | --- |
| Holder kept out of state and digests | `crates/world/src/debug_draw.rs` |
| Parser, font, pass and renderer switch | `crates/render/src/debug_draw.rs` |
| Shader | `crates/render/src/shaders/debug_draw.wgsl` |
| Shader validation | `crates/render/tests/debug_draw.rs` |
| Export opt-in | `debug_draw_requested` and `mark_debug_draw` in `crates/engine/src/pack.rs` |

The hook into the shared render path is three edits in `crates/render/src/render.rs`: one field on `Renderer`, its default in the constructor, and one call in `draw` after the scene has been recorded. `crates/render/src/lib.rs` gains the `mod debug_draw;` line.

## Tests

```sh
./scripts/with-env cargo test --locked -p world --lib debug_draw
./scripts/with-env cargo test --locked -p render debug_draw
./scripts/with-env cargo test --locked -p engine --lib pack::tests
./scripts/with-env cargo check --locked -p player --target wasm32-unknown-unknown
./scripts/with-env scripts/wasm.sh web
./scripts/with-env cargo build --locked -p engine
./scripts/with-env python3 -B tests/e2e/debug_draw.py --engine target/release/engine
```

The first checks that a script's `debug` value reaches the holder, is replaced each step, and leaves the state digest, the serialized state and a rewind unchanged. The second covers the parser, limits, the font and shader validation. The third covers the export flag. The pass itself only compiles for the browser target, which the fourth command type-checks.

The last three build the web player and the engine, then run the pass in a real WebGPU browser through `render.capture`. That check captures the same tick without the option, with it, and without it again. It requires that the two plain images contain none of the debug colours, that every primitive kind appears in the marked one, that a point behind a wall is hidden unless it is x-ray, and that the state digest is the same in all three. It then exports the build with and without `debugDraw` and requires that the manifests differ only by that flag.
