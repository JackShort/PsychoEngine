# PsychoEngine Third-Party Notices

Native target `aarch64-apple-darwin` (`macos-arm64`) and pure-Venom WebGPU player `wasm32-unknown-unknown`.
PsychoEngine, its core packages (`packages/*`, except the ported ones listed below), its 22 compiled plugins (`plugins/*`), its first-party C23 FFI shims (`ffi/*/c/*`), and its browser host scripts (`web/*.mjs`) use the [MIT License](LICENSE).
Each third-party component retains its own license terms and copyright notices.
The [manifest](manifest.json) pins the Venom workspace digest, curated C-FFI manifest, and SHA-256 of every notice file.
Node.js, Playwright Core, and Chromium are provisioned separately. Demo games, external plugins, and imported marketplace assets are outside this inventory.

## Architecture Summary

- **Venom Workspace (`workspace.blood`):** 68 packages (zero `wasm-bindgen`). Apple Silicon uses Dawn with Metal. Linux and Windows use wgpu.
- **Browser WebGPU Player (`player-web`, `wasm32-unknown-unknown`):** 36 packages (16 core, 16 runtime plugins, vendored `pkg/{abi,brotli,gpu}`), `0` C-FFI packages, `0` Rust crates, `0` host imports. See [web/THIRD-PARTY-NOTICES.txt](web/THIRD-PARTY-NOTICES.txt).
- **Desktop Player (`player-desktop`):** 46 packages (19 core, 17 runtime plugins, vendored `pkg/*`, 5 isolated `ffi/*` shims). See [native/NATIVE-THIRD-PARTY-NOTICES.txt](native/NATIVE-THIRD-PARTY-NOTICES.txt).
- **Native CLI & MCP Daemon (`pe`):** 53 packages (21 core, 22 plugins, vendored `pkg/{abi,brotli,gpu}`, 5 isolated `ffi/*` shims + `pe-script` dynamic loader).
- **Complete Combined Notice:** [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).

## Review Status

All Venom standard library, vendored `pkg/*`, curated native C-FFI libraries, and bundled font notices are inventoried with full verbatim license texts (`0` open blockers).
For Windows releases shipping `dxcompiler.dll`, also verify Microsoft's shader compiler with `scripts/shader_compiler.py --strict` against [shader-compiler.json](shader-compiler.json).

## Venom Toolchain & Standard Library (`anomalyco/blood`)

- **Venom (fork of anomalyco/blood)** (`MIT`) — Copyright (c) 2026 Anomaly · [LICENSE](venom/LICENSE) · [THIRD-PARTY-NOTICES.md](venom/THIRD-PARTY-NOTICES.md) · [UNICODE-LICENSE.txt](venom/UNICODE-LICENSE.txt)

| Vendored Package (`pkg/*`) | Uses | Declared License | Notices |
|---|---|---|---|
| [`abi`](https://github.com/anomalyco/blood/tree/main/pkg/abi) | native, desktop, web | MIT | [LICENSE](venom/LICENSE) |
| [`brotli`](https://github.com/anomalyco/blood/tree/main/pkg/brotli) | native, desktop, web | MIT | [LICENSE](venom/LICENSE) |
| [`gpu`](https://github.com/anomalyco/blood/tree/main/pkg/gpu) | native, desktop, web | MIT | [LICENSE](venom/LICENSE) |
| [`objc`](https://github.com/anomalyco/blood/tree/main/pkg/objc) | desktop | MIT | [LICENSE](venom/LICENSE) |
| [`regex`](https://github.com/anomalyco/blood/tree/main/pkg/regex) | workspace-test | MIT AND Unicode-3.0 | [LICENSE](venom/LICENSE) · [UNICODE-LICENSE.txt](venom/UNICODE-LICENSE.txt) |
| [`verify`](https://github.com/anomalyco/blood/tree/main/pkg/verify) | workspace-test | MIT | [LICENSE](venom/LICENSE) |

## Ported Packages (`packages/*` With Their Own License)

| Package | Changed port of | Uses | License | Notices |
|---|---|---|---|---|
| `packages/boolean` | [manifold-rust 0.19.10, a port of Manifold](https://github.com/larsbrubaker/manifold-rust) | native | Apache-2.0 | [boolean-apache-2.0.txt](ported/boolean-apache-2.0.txt) |
| `packages/overlay` | [i_overlay 4.5.2 with parts of i_float, i_shape and i_tree](https://github.com/iShape-Rust/iOverlay) | native | MIT | [overlay-mit.txt](ported/overlay-mit.txt) |

### Venom Standard Library Upstream Attributions

| Component | Scope | License | Notice |
|---|---|---|---|
| [meshoptimizer 0.25 (simplification and vertex cache ordering)](https://github.com/zeux/meshoptimizer/tree/v0.25) | packages/art/src/mesh_optimizer.blood and mesh_cache.blood | MIT | [meshoptimizer-0.25-mit.txt](ported/meshoptimizer-0.25-mit.txt) |
| [Unicode Character Database](https://www.unicode.org/license.txt) | Venom std/unicode.blood, std/url/idna/data.blood, pkg/regex | Unicode-3.0 | [UNICODE-LICENSE.txt](venom/UNICODE-LICENSE.txt) |
| [musl (wasm32 binary32/64 fma & fmod)](https://musl.libc.org/) | Venom compiler/llvm/runtime/wasm_math.blood & std/math/exp.blood | MIT | [THIRD-PARTY-NOTICES.md](venom/THIRD-PARTY-NOTICES.md) |
| [FDLIBM](https://www.netlib.org/fdlibm/) | Venom std/math/special.blood & std/math/exp.blood | LicenseRef-FDLIBM | [THIRD-PARTY-NOTICES.md](venom/THIRD-PARTY-NOTICES.md) |
| [Zstandard (deflate match planner)](https://github.com/facebook/zstd) | Venom std/compress/deflate/encode/{dp,dispatch}.blood | BSD-3-Clause | [THIRD-PARTY-NOTICES.md](venom/THIRD-PARTY-NOTICES.md) |
| [libdeflate (deflate lazy probe)](https://github.com/ebiggers/libdeflate) | Venom std/compress/deflate/encode/mid.blood | MIT | [THIRD-PARTY-NOTICES.md](venom/THIRD-PARTY-NOTICES.md) |
| [Zmij (IEEE-754 decimal formatting)](https://github.com/vitaut/zmij) | Venom std/text/f32.blood & std/text/f64.blood | MIT | [THIRD-PARTY-NOTICES.md](venom/THIRD-PARTY-NOTICES.md) |
| [Dragonbox (IEEE-754 decimal formatting)](https://github.com/jk-jeon/dragonbox) | Venom std/text/f32.blood & std/text/f64.blood | Apache-2.0 WITH LLVM-exception | [THIRD-PARTY-NOTICES.md](venom/THIRD-PARTY-NOTICES.md) |
| [Independent JPEG Group (forward transform)](http://www.ijg.org/files/jpegsr9a.zip) | packages/art/src/jpeg.blood | IJG | [ijg.txt](ported/ijg.txt) |
| [image 0.25.10 (JPEG encoder)](https://github.com/image-rs/image) | packages/art/src/jpeg.blood | MIT | [image-mit.txt](ported/image-mit.txt) |
| [zune-jpeg 0.5.15 (JPEG decoder)](https://github.com/etemesi254/zune-image) | packages/art/src/jpeg.blood | MIT | [zune-jpeg-mit.txt](ported/zune-jpeg-mit.txt) |
| [miniz_oxide 0.8.9 (asset DEFLATE encoder)](https://github.com/Frommi/miniz_oxide) | packages/pe-codec/src/asset_deflate.blood | MIT | [miniz-oxide-mit.txt](ported/miniz-oxide-mit.txt) |
| [libm 0.2.16 (mathematics with the same bits everywhere)](https://github.com/rust-lang/compiler-builtins) | packages/pe-math/src/libm.blood, libm_more.blood, libm_f32.blood | MIT AND BSD-2-Clause AND LicenseRef-FDLIBM | [libm.txt](ported/libm.txt) |

## Curated Native C-FFI Libraries (`ffi/*` — Native Only, Zero in Browser Wasm)

| Library | FFI Shim | Requirement | Uses | License | Notices |
|---|---|---|---|---|---|
| [SDL3 3.4](https://github.com/libsdl-org/SDL) | `pe.ffi.sdl3` | Required | desktop | Zlib | [sdl3-zlib.txt](ffi/sdl3-zlib.txt) |
| [Dawn and Tint v20261225.195847](https://github.com/google/dawn/releases/tag/v20261225.195847) | `pe.ffi.wgpu` | Required | native, desktop | BSD-3-Clause AND Apache-2.0 | [dawn.txt](ffi/dawn.txt) · [dawn-dependencies.txt](ffi/dawn-dependencies.txt) |
| [wgpu 31.0.1](https://github.com/gfx-rs/wgpu) | `pe.ffi.wgpu` | Required | desktop | MIT OR Apache-2.0 | [wgpu-mit.txt](ffi/wgpu-mit.txt) · [wgpu-apache-2.0.txt](ffi/wgpu-apache-2.0.txt) · [wgpu-crates.txt](ffi/wgpu-crates.txt) |
| [OpenSSL 3.x](https://github.com/openssl/openssl) | `pe.ffi.net-tls` | Required | native, desktop | Apache-2.0 | [openssl-apache-2.0.txt](ffi/openssl-apache-2.0.txt) |
| [BoringSSL optional-tls-alternative](https://boringssl.googlesource.com/boringssl) | `pe.ffi.net-tls` | Optional | native, desktop | ISC AND OpenSSL AND MIT | [boringssl-license.txt](ffi/boringssl-license.txt) |
| [MsQuic optional](https://github.com/microsoft/msquic) | `pe.ffi.net-tls` | Optional | native, desktop | MIT | [msquic-mit.txt](ffi/msquic-mit.txt) |
| [quiche optional](https://github.com/cloudflare/quiche) | `pe.ffi.net-tls` | Optional | native, desktop | BSD-2-Clause | [quiche-bsd-2-clause.txt](ffi/quiche-bsd-2-clause.txt) |
| [libbrotli 1.1.0](https://github.com/google/brotli) | `pe.ffi.codecs` | Optional | native, desktop | MIT | [brotli-mit.txt](ffi/brotli-mit.txt) |
| [meshoptimizer 0.22](https://github.com/zeux/meshoptimizer) | `pe.ffi.codecs` | Optional | native, desktop | MIT | [meshoptimizer-mit.txt](ffi/meshoptimizer-mit.txt) |
| [ufbx 0.16.0](https://github.com/ufbx/ufbx) | `pe.ffi.codecs` | Optional | native, desktop | MIT OR Unlicense | [ufbx-license.txt](ffi/ufbx-license.txt) |
| [miniaudio 0.11.21](https://github.com/mackron/miniaudio) | `pe.ffi.codecs` | Optional | native, desktop | MIT-0 OR Unlicense | [miniaudio-license.txt](ffi/miniaudio-license.txt) |

## Bundled Interface Fonts

- [Hack-Regular.ttf](hack-font.txt) (`MIT AND Bitstream-Vera`) — Copyright (c) 2018 Source Foundry Authors; Bitstream Vera Sans Mono Copyright 2003 Bitstream Inc.
- [Ubuntu-Light.ttf](ubuntu-font.txt) (`Ubuntu-font-1.0`) — Copyright 2010-2011 Canonical Ltd.

## First-Party Browser Runtime (`web/`)

First-party JavaScript ES modules (`web/*.mjs`, `web/network/*.mjs`) are licensed under PsychoEngine's root [MIT License](LICENSE) (`0` bundled third-party JS dependencies).

