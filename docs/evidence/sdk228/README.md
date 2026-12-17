# PsychoEngine development kit 228

[670 verified files](receipt.json) · [Pagination](cursor.json) · [Build selection](build.json) · [Array writes](prefix.json) · [Plugin changes](plain.json) · [Plugin changes with assets](art.json)

## Agent workflows

All 24 permutations of four request keys resumed the same actor page. The [cursor test](../../../tests/cursor-order.py) exercised CLI, direct MCP and Psychoscript. Changing the run, field order, limit, dormancy, ID or tick correctly rejected the old cursor. Object property order has no effect on the query identity. Array order still matters.

The [studio test](../../../tests/studio-pins.py) created two different builds. Five operations selected the first, including requests made after the project changed. An explicit build with a conflicting revision failed. The session retained the edited revision.

## Package state and replay

The [update test](../../../tests/package_recook.py) applied a VFX 0.11.0 to 0.12.0 update and rollback. An additional case bound a mesh, sheet and cutout mask from the existing asset dependencies. Both transitions produced the expected atlas and geometry, matched previews and accepted repeated requests. Eighteen invalid requests per direction were refused in the asset case. The two JSON-only variants each refused ten per direction. These are checks of the update interface on the listed versions.

The [typed prefix test](../../../tests/component-prefix.py) compared a full column write with a bounded write and zeroed suffix. Across eight sampled ticks the full write always transferred 4,076 bytes. The bounded path transferred 44 to 4,076 bytes. Each route restored from tick 5, reproduced tick 64 and matched its own player. Transfer counts do not measure elapsed time.

## Reproduce

Use the source tests and the verified development kit. Set `VFX_PREVIOUS` and `VFX_CURRENT` to the reviewed source directories for VFX 0.11.0 and 0.12.0. Use the matching test fixtures from 0.12.0.

```sh
pe="$ENGINE_HOME/pe"
python3 -B tests/cursor-order.py --engine "$pe"
python3 -B tests/studio-pins.py --engine "$pe"
python3 -B tests/component-prefix.py --engine "$pe" --trace "$ENGINE_HOME/target/debug/examples/trace"
python3 -B tests/package_recook.py "$VFX_PREVIOUS" "$VFX_CURRENT" --engine "$pe"
python3 -B tests/package_recook.py "$VFX_PREVIOUS" "$VFX_CURRENT" --engine "$pe" --art
```
