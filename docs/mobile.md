# Mobile reach

This page covers what the player does for phones and tablets: [material block compression](#material-block-compression), which is chosen per device, a [Mobile quality tier](#quality-tiers), and [touch, rotation and unsupported browsers](#touch-rotation-and-unsupported-browsers) in the four page hosts.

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

## Quality tiers

The player has three quality tiers. Standard and Compact are the two profiles that existed before this page, and their values are unchanged. Mobile starts from Compact and reduces what costs a phone GPU the most.

| | Standard | Compact | Mobile |
|---|---|---|---|
| Material arrays | 512 px | 256 px | 256 px |
| Optional 1K and 2K detail, photographed sky | Yes | No | No |
| [Virtual material tiles](virtual-texturing.md), 4K sources | 64 MiB cache | No | No |
| Sun cascades, two maps and the distant ones | 2048² | 1024² | 768² |
| Volumetric fog grid | 120 × 68 × 48 | 72 × 40 × 32 | 48 × 28 × 24 |
| Internal resolution | Host scale | Host scale | Host scale, at most 0.8 and 960 × 540 pixels |
| Bokeh depth of field, motion blur | Yes | Yes | No. Targets shrink to one texel |
| Bloom, auto exposure, grade | Yes | Yes | Yes |
| [HDR output](hdr-output.md) where the display has it | Yes | Yes | Yes |
| SSR, cloud, fog and GI step counts | Standard | Compact | Compact |
| [Lighting depth](lighting-depth.md) profile | Standard | Compact | Compact |
| Host frame rate target | 60 Hz | 30 Hz | 30 Hz |

Mobile sets the same shader flag as Compact, so it adds no shader variant and compiles nothing extra. When a tier has no lens effects, the frame renders as it would for a game without a camera lens: the depth of field and motion blur passes never run, and the shader's inexpensive focus blur remains.

### Choosing a tier

Each page picks the tier when it starts, and players can change it.

- **Automatically.** A phone gets Mobile: either Android reports `navigator.userAgentData.mobile`, or the primary pointer is coarse and cannot hover and the shorter screen side is under 600 CSS pixels, which covers iPhone. Tablets, touch laptops and desktops fall through to the earlier rule, so they get Standard or Compact exactly as before.
- **By hand.** The army battle page's (`index.html`) Settings → Graphics list and the arcade page's Quality list both offer Mobile. The journey and portable pages read `localStorage['game.renderer.profile']`, which can be `standard`, `compact` or `mobile`. The embed API accepts `quality: 'mobile'` and `setQuality('mobile')`.
- **In the renderer.** The worker passes `{"tier":"mobile"}` in the optional trailing JSON argument of `Renderer.connect`. Without that field, the `compact` argument picks Standard or Compact exactly as before. The device report has a `tier` object listing every value above, and `profile` reads `mobile`.

### Desktop unchanged

`tests/quality-tier.mjs` renders one deterministic shot in two players and compares them. The shot is the demo at 1366 × 632 with a moving camera, temporal jitter, the scene's grade, and a lens that turns on bokeh depth of field and motion blur. The reference player was built from `a8d651e`, before this track. The candidate has the texture formats and the Mobile tier. In both Standard and Compact the two players produced byte-identical results:

- the pre-temporal linear image
- the resolved HDR image
- a screenshot of the presented canvas, after bloom, grade and lens effects
- internal and display sizes, the memory estimate, the material bytes, and every allocation's name, size and format

The same run then checks the candidate's Mobile tier. The sun maps are 768², the fog grid holds 48 × 28 × 24 cells, the six lens targets are 1 × 1, and the internal target is 1058 × 490. Its mean luminance is within 0.2% of Compact's.

| Tier at 1366 × 632 | Internal target | GPU memory estimate | GPU frame, median of three runs | p90 |
|---|---|---:|---:|---:|
| Standard, scale 0.9 | 1230 × 568 | 160.1 MB | 7.67 ms | 8.52 ms |
| Compact, scale 0.85 | 1162 × 538 | 98.2 MB | 5.51 ms | 6.75 ms |
| Mobile, scale 0.8 | 1058 × 490 | 77.8 MB | 4.92 ms | 6.09 ms |

GPU times come from WebGPU timestamp queries on the Apple GPU. The three tiers alternated over three rounds of 150 frames. The Mac was also compiling for other sessions, and an earlier run measured 10.2, 7.8 and 7.4 ms, so treat differences under about 10% as noise. On this desktop GPU, Mobile saves 21% of Compact's GPU memory and 5–11% of its frame time across the two runs. The tier adds 3,282 bytes to the Wasm. A tile-based phone GPU spends more of its frame on pixel and memory bandwidth than this one does, so it should benefit more, but no phone has measured it.

The arcade host test asserts the automatic choice: a 1366 × 768 desktop window never gets Mobile, and a 390 × 844 touch viewport does.

## Touch, rotation and unsupported browsers

Every export uses one of four page hosts, depending on the game. The table shows each host on a phone. Entries marked *new* come from this track.

| | Army battle (`index.html`) | Journey | Arcade | Portable |
|---|---|---|---|---|
| Fingers at once | Pan, pinch zoom and long press | *new:* pinch zoom with two fingers. One finger orbits and a tap walks | Stick, action buttons and look | *new:* each finger tracked on its own |
| On-screen controls | Page buttons | Page buttons | Stick and buttons built from the bindings | Drawn by the game when `ui.game.touch` is true |
| Notch and home indicator | Kept clear | *new:* kept clear | Kept clear | Passed to the interface as `viewport.safeArea` |
| Rotation | *new:* size checked again after rotating | *new:* same | *new:* same | *new:* same |
| No WebGPU | *new:* shared message | *new:* shared message | *new:* shared message | *new:* shared message |

### Unsupported browsers

All four hosts use `web/support.mjs`. Before the worker starts, `webgpuIssue(canvas)` names the first missing requirement, and the page shows a heading and advice for it:

| Reason | Heading | Cause |
|---|---|---|
| `insecure` | Secure address needed | The page is not on `https://` or localhost |
| `webgpu` | WebGPU required | No `navigator.gpu` |
| `offscreen` | Browser update needed | The canvas cannot be transferred to the worker |
| `adapter` | Graphics unavailable | wgpu reported "No suitable graphics adapter found" |
| `lost` | Graphics stopped | The device was lost and could not be recreated |

The advice names the browsers to use: a current Chrome or Edge, or Safari 26 or later, with hardware acceleration turned on. Other failures keep their own text. The body's `data-reason` attribute holds the reason, or `other`.

Before this track each host had its own wording. The army battle, journey and arcade pages called any error that mentioned the GPU or an adapter "WebGPU required", including a validation error in a supported browser. The portable page showed the raw error text.

### Rotation

`watchViewport` calls the page's resize handler on every `resize`, as before. It also listens for `screen.orientation` changes, `orientationchange` and visual viewport resizes, and calls the handler when the size has changed. Some phones report the old size just after a rotation, so it checks again after 150 ms and 500 ms.

### Portable games

Portable games draw their own touch buttons. The interface model's `touch` field is true on a touch screen, and Periastron, Low Signal and Witchlight then show Hold buttons. The host turns a drag on the game surface into `lookX` and `lookY`.

Before this track, the host added the `movementX` of every touch pointer to the look. A thumb resting on the game's Fire button turned the camera whenever it moved slightly. Now each finger is measured from its own last position, so touch look no longer depends on `movementX`. A finger that comes down on an interactive node in the semantic tree holds that control and never looks. The inspect report lists these fingers as `input.fingers`.

In the browser test, two fingers held Fire and Fly while each moved 5–6 pixels six times. The previous host moved `lookX` by up to 0.71, and this one moves it by 0. A third finger dragging across the open view still looks while both buttons are held.

The host doesn't add its own stick or buttons. They would sit over the buttons these games already draw in the same corner.

### Journey

Two fingers zoom by the ratio of their spread, within the 3 to 24 range the mouse wheel uses. A pinch never orbits or walks. Input resumes once every finger has lifted. The panels use `env(safe-area-inset-*)` to keep clear of a notch and the home indicator. On a desktop these insets are 0, so nothing moves. The journey host now exports `inspect()` with its phase, quality, render size and camera.

### How it was checked

`tests/touch-portable.mjs` and `tests/touch-journey.mjs` send three-finger and two-finger gestures through Chromium's touch emulation (`Input.dispatchTouchEvent`). Both rotate the page and remove `navigator.gpu`. The journey test also emulates a 47-pixel notch with `Emulation.setSafeAreaInsetsOverride`. `tests/arcade.mjs` now checks that rotation resizes the game and that the WebGPU and OffscreenCanvas messages appear.

No journey or portable game has been exported from this tree, because exporting needs a release engine build. The two touch tests therefore ran on copies of earlier exports, Periastron and Lantern Road, with this tree's page host copied over the exported one. For Periastron that is `platform.html`, `platform.mjs`, `input.mjs` and `support.mjs`. For Lantern Road it is `journey.html`, `journey.mjs`, `journey.css` and `support.mjs`. Their Wasm players and workers are older. Before the copy, the exported host script differed from this track's starting point by 39 changed lines for Periastron and 3 for Lantern Road. An army battle export whose host was identical to the starting point got the same treatment by hand: with this tree's `main.mjs` and `support.mjs` it loaded on a desktop and a phone, rotated, and showed the WebGPU message, with no console errors.

## Not yet run on a real device

- No phone or tablet GPU has decoded these ASTC or ETC2 blocks. The decode check ran on an Apple silicon GPU, which exposes BC, ASTC and ETC2 together. Every phone GPU has its own ASTC decoder, which should agree within the same 1-unit rounding.
- No Android device has run the automatic choice. On a device without BC, `textureCompression` should read `astc-4x4-unorm`.
- The encode times use CPU throttling as a stand-in for phone CPUs. Throttling scales the time a single thread takes. It does not model the phone's SIMD width, memory bandwidth or thermal limits.
- The Mobile tier's frame times come from a desktop GPU. Its GPU and memory savings on a phone, and whether 30 Hz holds there, are unmeasured.
- The automatic choice was checked in Chromium's touch emulation only. On a real iPhone it relies on the pointer and screen-size rule, because Safari has no `userAgentData`.
- Touch, rotation and notch handling were checked in Chromium's emulation only. iOS Safari, the browser this matters most for, never ran them. The per-finger look avoids relying on Safari's `movementX` for touch, and the rotation recheck covers a late size report, but neither has been seen working on an iPhone.
- The screen with no WebGPU was produced by removing `navigator.gpu` in Chromium, not by an old browser. The `adapter` and `lost` messages were checked against wgpu's error text in unit tests only.

## Test commands

```sh
cargo test -p art --lib material::
scripts/with-env scripts/wasm.sh web
scripts/with-env node tests/texture-formats.mjs --root=target --content=demo
scripts/with-env node tests/texture-formats.mjs --root=target --content=demo --compact=1
scripts/with-env node tests/texture-compression.mjs --throttle=1,4,6,20 --materials=target/demo/materials --dump=1
TEXTURE_DUMP=$PWD/target/texture-compression cargo test -p art --lib hardware_dump -- --ignored --nocapture
cargo test -p player --lib tier::
scripts/with-env node --test tests/resolution.mjs tests/embed.test.mjs tests/support.test.mjs
scripts/with-env node tests/quality-tier.mjs --reference=reference --timing=150 --rounds=3
scripts/with-env node tests/arcade.mjs
scripts/with-env node tests/touch-portable.mjs --site=<Periastron export folder holding index.html>
scripts/with-env node tests/touch-journey.mjs --site=<journey export folder holding index.html>
```

The browser scripts need a built client in `target/client` and a built game in `target/demo`. `--materials` adds a folder of real `N-EDGE.mat` tiles to the synthetic set. For `quality-tier.mjs`, build the reference player from an earlier commit and copy its `player.js` and `player_bg.wasm` into `target/reference`. The two touch tests take an exported game: Periastron for the portable test, because it has Hold buttons for `fire` and `moveY`, and any journey game, such as Lantern Road, for the journey test.
