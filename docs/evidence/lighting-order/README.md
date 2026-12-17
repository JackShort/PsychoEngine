# Probe gather order in the forward shader

The surface shader now gathers indirect light before evaluating the sun, shadow and local lights. This lets the compiler release more temporary values during the eight probe taps. The experiment moved two independent code blocks without changing any math, sample counts or branches. It measured timings and image values. It did not measure register use.

The [development comparison](runs.json) used three fresh Chromium 147.0.7727.15 pages on Apple Metal 3. The player compiled the original shader on the first and last pages. On the second page a local fixture moved the block starting at `var bounce` to just above `let ndl=dot(n,f.sun.xyz)` in `shade_surface`. Only this ordering differed. The fixture used the same player Wasm and game content in all three cases. The [GI cost harness](../../../tests/gi-cost.mjs) timed 64 balanced full and direct pairs per page. All 192 pairs had timestamps. Each combined sample includes the full probe update plus the signed forward cost difference.

| Standard overview | Forward median | Forward p95 | Integration block median | Combined GI p95 |
|---|---:|---:|---:|---:|
| [Original A1](0-base.json.gz) | 5.827 ms | 7.116 ms | 1.195 ms | 2.953 ms |
| [Earlier gather B](1-early.json.gz) | 5.311 ms | 6.506 ms | 1.095 ms | 2.692 ms |
| [Original A2](2-base.json.gz) | 5.828 ms | 7.388 ms | 1.301 ms | 3.133 ms |

The Four Banners overview used tick 0, 200 soldiers, 40 mounts and 8 vehicles. The viewport was 1920×1080 at scale 0.88, with a 1690×950 internal frame, 6,656 probes and the original refresh schedule. The simulation digest, probe field and all 4,816,500 linear HDR channels matched exactly across the three final readbacks. The results include both control tails, including A2 above the 3 ms budget.

An earlier attempt stopped at the first HDR hash mismatch. That [initial control](initial-control.json) had an HDR digest beginning `bb2e70b0`, while its candidate and all three subsequent readbacks began `20b6d8e7`. The probe field was identical throughout. The cause of the between-run variation is unresolved. The repeat retained per-channel comparisons. These measurements cover one camera and one development configuration. Use the [sealed benchmark](../../forward-lighting.md) to qualify a release.

The game content came from build `2367a63609cb8729760c`, manifest SHA-256 `691d576c849de790aceef0867431ad7ab254e202d63e406b799efd4ca96c703d`. The fixture paired it with a separate development player. The comparison records the player and shader fragment hashes. Each raw report includes the harness hash, unfiltered pairs, scene counts, lighting state and timestamp coverage.

## Loading adjacent probes at each tap

The next comparison kept the earlier gather on both paths. A held the two adjacent 128-byte records in local variables before evaluating the first tap. B supplied `field[id]` and `field[id+1u]` directly to the two calls to `irradiance_tap`. The X pair still shares its row and plane weights. The field contents, coordinates, eight samples, weight arithmetic, visibility and accumulation order stayed the same. The player now uses B.

The [first sequence](paired-aba/runs.json) ran while other builds were possible. The [reverse sequence](paired-bab/runs.json) ran in a separate reserved timing slot. Both used the development player and content described above. Every row has 64 of 64 matched pairs. The table includes every trial from these two sequences.

| Standard overview | Forward median | Forward p95 | Direct median | Integration block median | Combined GI p95 |
|---|---:|---:|---:|---:|---:|
| [A](paired-aba/0-early.json.gz) | 5.251 ms | 6.384 ms | 4.093 ms | 1.207 ms | 2.510 ms |
| [B](paired-aba/1-fused.json.gz) | 4.816 ms | 5.709 ms | 3.690 ms | 1.037 ms | 2.197 ms |
| [A](paired-aba/2-early.json.gz) | 5.100 ms | 6.244 ms | 3.945 ms | 1.095 ms | 2.469 ms |
| [B](paired-bab/0-fused.json.gz) | 4.320 ms | 5.492 ms | 3.363 ms | 0.956 ms | 2.285 ms |
| [A](paired-bab/1-early.json.gz) | 5.025 ms | 5.815 ms | 3.818 ms | 1.065 ms | 2.383 ms |
| [B](paired-bab/2-fused.json.gz) | 4.367 ms | 5.335 ms | 3.476 ms | 0.867 ms | 2.287 ms |

B reduced both forward median and combined GI p95 within each sequence. In the reverse sequence the two B medians were 0.66–0.70 ms below A. Combined GI p95 fell by about 0.10 ms. A separate [single-tap loop comparison](single-loop/runs.json) reduced median forward time but failed to improve the combined GI tail. These short development runs cannot establish release performance across other scenes or devices.

### Interpreting the image hashes

All six simulation digests and probe fields matched. Five HDR results shared the full digest beginning `20b6d8e7`. Only the first B in the reverse sequence differed, with digest beginning `fd836343`. In that sequence, the harness compared each subsequent image to the first B. Both A and the second B differed from the first B in the same 190 of 4,816,500 channels (0.00395%). A and the second B were byte-identical to each other. The maximum absolute difference from the first B was 0.01636 and the mean was 4.47 × 10⁻⁸. This pattern is consistent with variation between draws using the same shader. The [two A controls](single-loop/runs.json) in the separate single-loop study differed in 337 channels, with maximum 0.01709 and mean 8.39 × 10⁻⁸.

The [initial readback check](initial-readback.json) and [follow-up](repeat-readback.json) used the unmodified development player on the same content. Each check drew three frames on two fresh devices. Reading each opaque image twice without another draw produced identical data. Independently decoding the raw RGBA16Float attachment also matched every public linear RGB channel. A subsequent draw with frozen probe lighting changed 7,056 channels on one device in the initial check. The probe coefficients and moments were unchanged. The follow-up captured the second draw's textures and visibility counts as well, and both devices reproduced the frozen image exactly. The source of the intermittent difference across draws remains unresolved.
