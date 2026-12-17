# Cold texture gradient regression

Exercise a **spatial web export** in a fixed camera shot that contains small triangles, textured silhouettes and specular detail. Capture a patch at internal scale 1. Use a fresh browser page for each round on the same device. Keep all assets resident, simulation time frozen and temporal jitter disabled. This test checks repeatability across equivalent draws. The first and eighth draws can have different colors as the lighting and temporal history settle.

```sh
node tests/gradient-repeat.mjs "$EXPORT" "$OUT/result.json" \
  '{"width":800,"height":450,"profile":"compact","camera":{"eye":[-7.4,2.6,28.9],"target":[-11.2,1.92,32.1],"fov":44},"tick":6,"roi":[192,48,192,192],"frames":8,"rounds":5}'
```

Use an export directory containing `manifest.json` and `app-<build>`. The example camera frames the Four Banners riders. Choose a different shot and region for other games. The output directory must already exist. Supply the usual test browser and Playwright environment. Optional `"client":"target/client"` loads the local Wasm and JS from that directory in place of the exported pair for a development comparison. It leaves the export intact.

The report records hashes of the pre-temporal opaque color and resolved linear HDR color, simulation digest, adapter and texture residency. A failure includes the affected round, draw and buffer. A clean run covers this shot, adapter and browser version. It does not establish portability of bit-exact results across GPUs. The test reads pixels back every frame. Use a separate timestamp run without readbacks for cost comparisons.
