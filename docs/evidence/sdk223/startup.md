# Four Banners cold startup on core 223

[Measurements and release fingerprints](startup.json) · [Kit receipt](receipt.json) · [Delivery settings](../../startup.md)

All six fresh starts passed their transfer and accepted-input limits. The narrowest margin against 6,000,000 bytes was **122,383 bytes** on the identity host. That host serves seven designated Brotli files as plain binary and uses no HTTP content encoding. A server that offers only canonical gzip responses and hides those files would need an estimated **7,845,879 bytes**. It would exceed the Compact budget.

Each row comes from one fresh headless Chromium 147.0.7727.15 process with WebGPU on Apple Metal, a simulated loopback link and three seconds of active play. Compact used 1280 × 720, 10 Mbps and 80 ms round-trip time. Its limits were 6,000,000 bytes and 7 seconds. Standard used 1920 × 1080, 20 Mbps and 50 ms with limits of 8,000,000 bytes and 5 seconds. Both used automatic render scale. Every run retained 200 soldiers, 40 horses, eight siege groups and 24 formations.

| Transport | Charged bytes | Observed bytes | Margin to 6 MB | Compact input | Standard input |
|---|---:|---:|---:|---:|---:|
| Preferred HTTP Brotli and gzip | 5,581,077 | 5,572,457 | 418,923 | 6.175 s | 3.596 s |
| Direct copies and gzip | 5,584,792 | 5,579,591 | 415,208 | 6.141 s | 3.824 s |
| Direct copies and identity | 5,877,617 | 5,862,672 | 122,383 | 6.431 s | 3.709 s |

Bytes are identical across the two profiles. [The profiler](../../../tests/profile.mjs) measures observed response bodies at the first interactive frame. The charge includes all 23 declared startup objects, including helpers left unused, and covers at least the observed bytes. Input time includes the first accepted gameplay action. A server-side count found one response per requested startup object, 20 in preferred mode and 21 in the other modes. Browser workers also looked up cached resources. There were no duplicate network loads or player errors.

**Frame pacing remains a separate concern.** In the Standard direct run p95 and p99 were 18.175 and 26.400 ms. In Standard identity they were 25.120 and 26.500 ms. Both missed the 18 and 25 ms limits. These short shared-machine runs cannot establish sustained frame rates or attribute those misses to transport.

## Compatibility and integrity

The 223 host verified both the fresh v7 export `bd1eb56b7b4c6670e8f9` and the older v6 export `525b1d827b657e66b80e` from [core 219](../sdk219/receipt.json). V6 Compact preferred and direct passed. **V6 Compact identity failed by 19,171 bytes**, at 6,019,171 charged and 6,004,226 observed. Its input time was 6.448 s. The comparison covers two actual releases. Of 98 canonical responses, 94 shared the same decoded digest. The HTML entry, interface, JavaScript bindings and player module changed.

For each export the checks compared all 98 gzip and 11 Brotli copies with the original bytes and verified both manifest documents. The [direct decoder check](../../../tests/startup-fallback-integrity.mjs) also decoded all seven marked files without WebAssembly or DecompressionStream. The v7 pass checked 20,595,045 decoded bytes in 297 ms of summed decoder work. Gameplay still needs WebAssembly and WebGPU.

Both exports passed five direct and six [native delivery fault cases](../../../tests/startup-integrity.mjs). Persistent digest mismatches stopped loading. Transient failures recovered. Separate host checks exercised 16 synthetic manifests across v5–v7, plus 15 HTTP responses per export covering cache headers, encodings, content types and inaccessible variants.

## Reproduce the public checks

Use the [delivery test](../../../tests/startup-fallback.mjs) from the sealed 223 kit, Node 24 with Playwright, and a WebGPU-capable Chromium. Set `SDK223` to the kit, `GAME` to the exported v7 game directory, and `OUT` to a fresh private output folder. The hashed kit scripts in the record identify the exact versions used.

```sh
mkdir -p "$OUT"
"$SDK223/pe" verify "$GAME"
node --test "$SDK223/tests/startup-accounting.test.mjs" "$SDK223/tests/startup-transfer.test.mjs"
for profile in compact standard
do
  for mode in preferred direct identity
  do
    CHECK_STARTUP=1 node "$SDK223/tests/startup-fallback.mjs" \
      "$GAME" "$OUT/$profile-$mode.json" "$mode" "$profile"
  done
done
node "$SDK223/tests/startup-fallback-integrity.mjs" "$GAME" "$OUT/direct-faults.json"
node "$SDK223/tests/startup-integrity.mjs" "$GAME" "$OUT/native-faults.json"
```

For the compatibility run, keep the 223 tooling and repeat with the v6 export, a separate output folder and only the Compact profile. The identity test writes its report and exits with an error for the original budget miss.
