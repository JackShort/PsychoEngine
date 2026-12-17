# Core 204 on Apple Silicon

The [receipt](receipt.json) pins 551 files with `sdk.json` SHA-256 `5d12cc28449d9b2fdd73f36c32be4d3a2ea35e9d8b15f47702151208b1493fa4`. The film verifier reads the frame graph's `textures` list. The receipt records this one test correction separately. Chromium 147 used Apple Metal for both browser profiles. The test machine is one physical device.

| Contract | Observed result |
|---|---|
| Guest lighting | [WebGPU readbacks](photometry.json) from a guest WGSL draw followed the moving spotlight, color changes and blocked source in Standard and Compact. [Earlier comparison images](../lighting203/README.md) show the real-time fixture on Core 203. |
| Offline rendering | [Film samples](film.json) used 2,048 and 4,096 pixel shadow maps. Visibility followed the blocked, visible, blocked and rewound sequence in both cases. The earlier 4,096 target retained a stale binding. |
| Overdraw | [Two resolutions](coverage.json) compared depth-passing and positive-weight fragments, including empty and saturated regions. The profiler preserved gameplay and color. Two invalid measurements were rejected. |
| Provider slots | [Native](slots.json), [WebAssembly](slots-wasm.json) and [browser](slots-web.json) checked independent and combined owners, restoration, rollback, fallback and 24 negative cases. |
| Attachment | The [same live game](live.json) returned 121 at tick 21, frame 30 and 153 at tick 53, frame 62. Three requests were rejected. |
| Guest simulation | [181 matching states](simulation.json) for native and Wasm, with Chromium reaching tick 180. |
| Compound collisions | A [guest and player](compound.json) exercised multiple convex pieces on one body, with 11 browser checkpoints and 10 restored continuations. |
| Release without overlap | [Interlocking shapes](compound-release.json) at scales 0.01, 1 and 10 showed zero initial drift after 12 ticks. The two enclosing boxes each moved 0.394 m on the control. Nine browser checkpoints and eight save continuations passed. |

Nine specialist packages remain independently staged. The author [compared the 197 versions on 204](../../../../work/plugin-guy/proof/204/identity-control.json). All 21 combined gameplay checkpoints matched. This evidence covers an integration route. Each package has its own acceptance test.

A separate authoring case exposed an upper-face rounding error during proxy generation on Core 204. The failing source is a flat timber end cap. Keep the pin unchanged for reproduction. The fix and [regression](../../../tests/mesh_proxy.py) apply to subsequent engine builds.

## Reproduce on the pinned SDK

Use the [activation steps](../../../../OuterEngineSDK/README.md) with `SDK` pointing to `core-204`, a writable fresh `JOB` and WebGPU enabled. Run the following commands from the engine checkout.

```sh
export ENGINE_HOME="$SDK" ENGINE_STATE="$JOB/state"
python3 -B "$SDK/tests/illumination.py" "$JOB/lamp" --engine "$SDK/bin/outer-engine"
node tests/illumination.mjs "$JOB/lamp"
node tests/illumination-film.mjs "$JOB/lamp"
python3 -B "$SDK/tests/coverage.py" "$JOB/coverage" --engine "$SDK/bin/outer-engine"
python3 -B "$SDK/tests/provider-slots.py" "$JOB/slots" --engine "$SDK/bin/outer-engine" --browser
python3 -B "$SDK/tests/extension-grid.py" "$JOB/grid" --engine "$SDK/bin/outer-engine"
for suite in "$SDK/tests/extensions.py" tests/compound.py tests/compound-release.py
do
  EXTENSIONS_PROOF="$JOB/abi" python3 -B "$suite" --engine "$SDK/bin/outer-engine" \
    --trace "$SDK/target/debug/examples/trace" --client "$SDK/target/client" --browser
done
```
