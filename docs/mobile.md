# Mobile reach

This page covers what the player does for phones and tablets: material block compression, which is chosen per device.

Everything here was verified in desktop Chromium on an Apple silicon Mac, using device emulation and DevTools CPU throttling. No phone or tablet was attached. [What has not been run on a real device](#not-yet-run-on-a-real-device) lists the gaps.

## Material block compression

A build ships one portable material stream per layer, `MAT1`, with JPEG colour and deflated response maps. Builds contain no GPU block format. The player decodes each tile and encodes 4×4 blocks as it uploads them, in the format the WebGPU device supports. Without a compression feature it uploads RGBA8.

| WebGPU feature | Format | Typical devices |
|---|---|---|
| `texture-compression-bc` | `bc7-rgba-unorm` | Desktop and laptop GPUs, Apple silicon Macs |
| `texture-compression-astc` | `astc-4x4-unorm` | Most Android phones, iPhone and iPad |
| `texture-compression-etc2` | `etc2-rgba8unorm` | Phones with ETC2 and no ASTC |
| none | `rgba8-unorm` | Fallback |

The first available row wins. BC stays first, so a desktop requests exactly the device features it requested before. ASTC ranks above ETC2 because its endpoints move each channel independently, and that matters for the packed normal, roughness and metallic map. All three block formats store 16 bytes per 4×4 block, a quarter of RGBA8. Material memory accounting, the extra-detail budget and texture copies between levels are therefore identical for all three.

The renderer requests at most one compression feature. Its device report shows what the adapter offers and what the renderer chose:

```json
{"bcAvailable":true,"bc7Enabled":true,"astcAvailable":true,"etc2Available":true,"textureCompression":"bc7-rgba-unorm"}
```

For testing, `Renderer.connect` takes an optional trailing JSON argument. `{"textures":"astc"}` forces one format, and so do `"bc7"`, `"etc2"` and `"rgba8"`. If the adapter lacks the forced format, the renderer uses RGBA8 rather than failing. The runtime worker passes the `renderer` field of its `init` message through unchanged. No shipped page sets it.

### Encoders

The encoders are pure Rust in `crates/art/src/material/`, next to the existing BC7 encoder. They add no dependencies, and they are deterministic: the native build and the Wasm build produce identical blocks.

- **ASTC 4×4 LDR** (`astc.rs`) uses one partition and a full 4×4 weight grid. Flat blocks become a void-extent block holding the exact colour. Opaque blocks use RGB direct endpoints with 4-bit weights. Correlated RGBA uses RGBA direct endpoints with 3-bit weights. Cutouts and masks, whose alpha moves independently of colour, use a second weight plane for alpha.
- **ETC2 RGBA8** (`etc2.rs`) stores an EAC alpha word followed by an ETC2 colour word. For colour it tries the ETC1 individual and differential modes in both sub-block orientations, plus the ETC2 planar mode for smooth gradients. It never emits the T and H modes. For alpha it searches all 16 EAC modifier tables, and skips the search when alpha is flat.
- `block.rs` holds the format choice, the byte accounting and the 4×4 block walk that all three encoders share.

### Quality on a GPU

`tests/texture-compression.mjs` encodes images in the shipping Wasm, uploads the blocks, and reads back the GPU's own decode. The GPU decoder is independent of this repository, so a wrong bit layout shows up as a collapsed PSNR. With `--dump=1` the script also saves the source, the blocks and the GPU's decode. The ignored Rust test `hardware_dump_matches_reference_decoders` then checks that the dumped blocks are the ones the native encoder produces, and that the reference decoders kept in the tests agree with the GPU texel for texel. BC7 and ETC2 matched exactly. ASTC matched within 1, because ASTC hardware may round its 16-bit intermediate either way.

PSNR against the source, decoded by the Apple GPU (Metal 3) in Chromium 147:

| Image, 256×256 | BC7 | ASTC 4×4 | ETC2 RGBA8 |
|---|---:|---:|---:|
| Albedo | 51.7 dB | 51.7 dB | 46.6 dB |
| Normal, roughness, metallic | 29.0 dB | 29.0 dB | 29.6 dB |
| Alpha cutout | 51.3 dB | 50.0 dB | 47.4 dB |
| Demo colour tiles, mean of 58 | 45.4 dB | 45.7 dB | 40.3 dB |
| Demo response tiles, mean of 58 | 36.4 dB | 36.3 dB | 33.6 dB |

`tests/texture-formats.mjs` renders the same demo frame five times: once with the automatic choice and once with each format forced. It compares every image with the RGBA8 image, using `Y/(0.18+Y)` tone mapping:

| Profile | Format | Material bytes | Mean difference | Texels over 0.1 |
|---|---|---:|---:|---:|
| Standard | BC7 | 20,276,064 | 0.00378 | 0.335% |
| Standard | ASTC 4×4 | 20,276,064 | 0.00380 | 0.282% |
| Standard | ETC2 RGBA8 | 20,276,064 | 0.00448 | 0.135% |
| Standard | RGBA8 | 81,091,848 | 0 | 0 |
| Compact | BC7 | 5,071,712 | 0.00355 | 0.326% |
| Compact | ASTC 4×4 | 5,071,712 | 0.00357 | 0.294% |
| Compact | ETC2 RGBA8 | 5,071,712 | 0.00414 | 0.131% |
| Compact | RGBA8 | 20,274,440 | 0 | 0 |

Forcing BC7 on this adapter gave a frame identical to the automatic choice.

### Cost: Wasm size

| Player Wasm | Bytes | Brotli 11 | Gzip 9 |
|---|---:|---:|---:|
| Before, `a8d651e` | 11,122,755 | 2,430,175 | 3,494,769 |
| With ASTC and ETC2 | 11,152,502 | 2,437,068 | 3,507,054 |
| Difference | +29,747 (+0.27%) | +6,893 (+0.28%) | +12,285 (+0.35%) |

These figures include the small `encode_blocks` export that the measurements use.

### Cost: encode time per texture

Encoding happens on the render worker when a tile is uploaded. One texture here is one material tile: its colour map and its response map, each with a full mip chain. The demo has 29 layers. Standard uploads them at 512 and Compact at 256. Times are from one run of `tests/texture-compression.mjs` on a 12-core Apple silicon Mac in Chromium 147. CPU throttling used `Emulation.setCPUThrottlingRate`. Rates of ×4 to ×6 are the usual stand-in for a mid-range phone, and ×20 for a low-end one.

Demo tiles: median and slowest single tile, and the total for all 29 layers.

| CPU | Edge | BC7 median / max / total | ASTC median / max / total | ETC2 median / max / total |
|---|---:|---:|---:|---:|
| ×1 | 256 | 10.5 / 13.8 / 304 ms | 11.4 / 19.1 / 349 ms | 15.2 / 26.3 / 488 ms |
| ×1 | 512 | 42.6 / 54.2 / 1,216 ms | 45.6 / 72.9 / 1,395 ms | 65.6 / 101.3 / 2,039 ms |
| ×4 | 256 | 44.9 / 55.2 / 1,241 ms | 48.4 / 80.8 / 1,474 ms | 64.7 / 115.4 / 2,044 ms |
| ×4 | 512 | 178.8 / 219.6 / 5,041 ms | 191.3 / 305.0 / 5,812 ms | 277.3 / 440.4 / 8,592 ms |
| ×6 | 256 | 67.9 / 91.6 / 1,954 ms | 74.2 / 125.4 / 2,224 ms | 97.4 / 165.3 / 3,105 ms |
| ×6 | 512 | 268.9 / 324.2 / 7,607 ms | 287.5 / 469.3 / 8,806 ms | 426.3 / 594.8 / 12,808 ms |
| ×20 | 256 | 229.1 / 314.5 / 6,501 ms | 254.0 / 421.2 / 7,475 ms | 332.5 / 536.2 / 10,693 ms |
| ×20 | 512 | 914.3 / 1,186.3 / 26,080 ms | 986.5 / 1,573.0 / 29,824 ms | 1,400.4 / 2,113.6 / 44,028 ms |

Synthetic tile with albedo and response maps, at the edges the optional Standard detail layers use:

| CPU | Edge | BC7 | ASTC | ETC2 |
|---|---:|---:|---:|---:|
| ×1 | 1024 | 181 ms | 192 ms | 255 ms |
| ×1 | 2048 | 682 ms | 724 ms | 1,005 ms |
| ×6 | 1024 | 1,111 ms | 1,201 ms | 1,565 ms |
| ×6 | 2048 | 4,314 ms | 4,581 ms | 6,320 ms |
| ×20 | 2048 | 16,140 ms | 19,153 ms | 26,656 ms |

ASTC takes 6–19% longer than BC7, and ETC2 40–55% longer. At ×6, a phone on the 256 edge would spend about 2.2 s encoding ASTC for the demo's 29 layers, in steps of roughly 75 ms each. Each step occupies the render worker for four to five frames at 60 Hz while materials stream in. Cooking blocks at build time would remove this cost. It would also add one stream per format to every build. This track does not decide that trade.

## Not yet run on a real device

- No phone or tablet GPU has decoded these ASTC or ETC2 blocks. The decode check ran on an Apple silicon GPU, which exposes BC, ASTC and ETC2 together. Every phone GPU has its own ASTC decoder, which should agree within the same 1-unit rounding.
- No Android device has run the automatic choice. On a device without BC, `textureCompression` should read `astc-4x4-unorm`.
- The encode times use CPU throttling as a stand-in for phone CPUs. Throttling scales the time a single thread takes. It does not model the phone's SIMD width, memory bandwidth or thermal limits.

## Test commands

```sh
cargo test -p art --lib material::
scripts/with-env scripts/wasm.sh web
scripts/with-env node tests/texture-formats.mjs --root=target --content=demo
scripts/with-env node tests/texture-formats.mjs --root=target --content=demo --compact=1
scripts/with-env node tests/texture-compression.mjs --throttle=1,4,6,20 --materials=target/demo/materials --dump=1
TEXTURE_DUMP=$PWD/target/texture-compression cargo test -p art --lib hardware_dump -- --ignored --nocapture
```

The browser scripts need a built client in `target/client` and a built game in `target/demo`. `--materials` adds a folder of real `N-EDGE.mat` tiles to the synthetic set.
