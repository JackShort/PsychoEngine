# PsychoEngine development kit 227

[668 verified files](receipt.json) · [Native queries](native.json) · [GPU readback](render.json) · [Checks](checked.json)

## Weather and light at a world position

An [independent shader](../../../tests/fixtures/field-sampler.wgsl) samples a 3 × 2 × 2 atmospheric field published by a second extension. Its [draw pass](../../extension-gpu.md#read-local-weather) uses `lighting:{version:1,atmosphere:true}` and the existing `gpu.scene` grant. It allocates 8,272 bytes once for the shared field, in addition to the frame's 400 bytes and 1,200 bytes of lighting metadata. The [fixture](../../../tests/field_sampler.py) refused a missing scene grant and a budget one byte short.

The comparison covers 12 positions, including a boundary, the fade region and positions outside the field. Wind follows the scripted value because its field bit is off. A camera with zero direct and ambient gain can see a lit position. After the provider clears, the scripted environment returns. Seeking back to tick 2 restores the exact original samples.

[The browser test](../../../tests/field-sampler.mjs) checked 2,338 values on Standard and Compact using the same Chromium 147 installation and Apple Metal device. Both profiles matched the native gameplay digests at the tested ticks. The shader reads the field from the vertex and fragment stages. Absolute differences include the rounding of the half-float target.

| Maximum absolute difference | Standard | Compact |
| --- | ---: | ---: |
| Weather and field weight | 0.003126 | 0.003126 |
| Directional RGB | 0.003634 | 0.003634 |
| Ambient power | 0.000228 | 0.000340 |

The tolerance is the greater of 0.00008 and 0.11% of the reference for weather, or 0.24% for light. Incident light uses the primary source at camera altitude. Only the local weather factors vary with the sampled position. Geometry shadows and the sky texture remain separate. This test establishes field and radiance values. A complete photometric comparison over a changing atmosphere would require a different fixture.

With `ENGINE_HOME` set to this verified kit, run from the source root with a fresh output directory and the [browser prerequisites](../../plugin-sdk.md).

```sh
AIR_PROOF=target/air-check python3 -B tests/field_sampler.py --engine "$ENGINE_HOME/pe"
node tests/field-sampler.mjs target/air-check
```
