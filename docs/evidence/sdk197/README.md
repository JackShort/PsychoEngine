# Core 197 public extension checks

The [receipt](receipt.json) pins 530 files on Apple Silicon. The SHA-256 of `sdk.json` is `e8f6df566b45fbea44a202ae1227e6de59a0031fc2abe313d01a5e87e783a052`. Use the [pinned launcher](../../../../OuterEngineSDK/README.md) in a separate project. Check the receipt again after the run.

| Contract | Independent checks on this build |
|---|---|
| Convex collision | [CLI, MCP and player](convex.json) agreed at ten checkpoints and nine save continuations. The separating triangular prisms moved 0 m at release. Enclosing boxes displaced by 0.999975 m. The angular sensor entered on tick 6 and exited on tick 7. |
| Model attribution | The [derived geometry test](derived.json) retained five contributors and the dependency chain. A single restricted source blocked distribution. See [pinning input bytes](../../models.md#keep-source-credits-through-a-custom-cooker). |
| Script precision | [Three checkpoints](precision.json) include decimal, expression and text conversion paths. With `game.play.sdk.preserveF32` enabled, all three preserved binary32 pattern `3158169332` for the reported small offset. |
| Queued authoring | The [independent reproducer](background.json) observed the same 12 Destruction methods, release hash and describe response before, during and after the job. [Two namespace checks](worker.json) resolved 23 VFX methods and a library asset while restricting each worker to its own project files. |
| Guest execution | A [Rust guest](simulation.json) matched 181 states between native and Wasm. Chromium reached tick 180. |
| Render graph | [Standard](standard.json), [Compact](compact.json) and [live attachment](live.json). The live readback changed from 117 at tick 17 to 147 at tick 47 on the same instance. |
| Provider selection | [Native](providers.json), [Wasm](providers-wasm.json) and [WebGPU](providers-browser.json) cover separate owners, conflicts, dry fallback, replacement, rollback and restoration. The negative fixtures check 24 expected refusals. |

The independent author’s combined nine-package suite has its own versions, workloads and [review](../../../../work/plugin-guy/review/index.html). It used an earlier pin. No package publication or remote upload is part of this check.

## Reproduce

Run [the convex suite](../../../tests/convex.py), [input-chain test](../../../tests/derived_inputs.py) and [precision check](../../../tests/precision.py) against the same SDK. For the [worker fixture](../../../tests/worker_namespace.py), pass a built VFX package and the reviewed [grant file](../../../plugins/vfx/tests/permissions.json). Keep all result directories outside the SDK.

```sh
python3 -B "$SDK/tests/precision.py" --engine "$SDK/bin/outer-engine" \
  --client "$SDK/target/client" --trace "$SDK/target/debug/examples/trace"
python3 -B "$SDK/tests/derived_inputs.py" --engine "$SDK/bin/outer-engine" \
  --client "$SDK/target/client"
python3 -B "$SDK/tests/worker_namespace.py" --engine "$SDK/bin/outer-engine" \
  --permissions plugins/vfx/tests/permissions.json "$PACKAGE"
```
