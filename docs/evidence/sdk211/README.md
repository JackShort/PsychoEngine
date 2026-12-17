# Core 211 verification

[Build receipt](receipt.json) · [Guest reads](../../simulation-extensions.md) · [Model level of detail](../../model-lod-advice.md)

The Apple Silicon build, fresh export and route checks completed. The local SDK verified 577 files against its external manifest pin. The simulation guest ABI stays at 2. The optional `get_batch` import accepts up to 32 separate field or array reads with a presence bit per record. The host checks every destination before copying any values. Existing `get` and `get_range` imports work unchanged.

## Nine independently packaged plugins

The [Harbour checks](harbour.json) used all nine package versions in the [registry](../../../index.json). Each archive hash, version and grant matched the registered package. Build `f4c1cde13681ce7b62de` completed 120 ticks. Across 68 package cases, nine examples and 16 weather combinations, the suite exercised 62 authoring operations. The two browser profiles each matched all 21 native checkpoints and recorded seven images. Five snapshot restores passed.

In the attached WebGPU game the first input response appeared on frame 65 between ticks 61 and 62 at interpolation 0.4945. A subsequent attachment observed tick 133 on the same instance. A separate standalone export passed the control-endpoint isolation check. The measured scene reserved 15.12 million of 16 million system fuel units per tick. This fixture tests interoperability. Individual games need their own budgets.

## Field transfer and timing

The [paired measurements](paired.json) compare the preceding player to Core 211 using the same Destruction guest within each row. [The harness](../../../tests/player-pair.mjs) alternated the order for eight rounds on an M2 Max. Each player completed 4,080 timed ticks per row. All 510 ledger entries and 28 native checkpoints matched. The two guest variants produced the same ledger digest.

| Guest reads | Older median tick | 211 median tick | Older p95 | 211 p95 |
|---|---:|---:|---:|---:|
| Whole fields | 0.836 ms | 0.810 ms | 1.622 ms | 1.586 ms |
| Array windows | 0.711 ms | 0.660 ms | 1.433 ms | 1.178 ms |

These Node measurements cover simulation only, under shared machine load. Neither guest used `get_batch`. The results describe changes to the existing host paths. Benchmark an actual batched guest separately before estimating any benefit from that import.
