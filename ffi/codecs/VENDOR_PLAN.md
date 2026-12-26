# Phase 2 Native Codec Vendor Plan (`ffi/codecs/`)

Author-only native C/C++ codecs isolated under `ffi/codecs/` (`allow_ffi: true`) so pure Blood packages (`packages/art`, `packages/engine`) stay 100% FFI-free and Web/WASM builds omit this package entirely.

## PsychoEngine Crate-to-Native Parity Map

| Current Rust Crate (`crates/`) | Native C/C++ Replacement | Used By | Target Scope |
|---|---|---|---|
| `meshopt = "0.6"` (`crates/art` `cook`) | `meshoptimizer` (`zeux/meshoptimizer`) | `packages/art` (`refinement/builder.blood`, `refinement/support.blood`) | Authoring / Native CLI only |
| `brotli = "8"` / `brotli-decompressor = "5"` | `google/brotli` (`libbrotlienc` + `libbrotlidec`) + macOS `<compression.h>` fallback | Bundle packer & desktop asset unpacker | Desktop + Authoring (Web uses browser `DecompressionStream` / HTTP `Content-Encoding: br`) |
| FBX import (Phase 2 authoring) | `ufbx` (`ufbx/ufbx`, single `.h`/`.c`) | `packages/art` FBX ingest | Authoring only |
| `symphonia = "0.5"` (`pcm/wav/ogg/vorbis/mp3/flac`) | `miniaudio` (`mackron/miniaudio`, single header `MA_NO_DEVICE_IO`) | Audio asset decode to `f32` PCM (`packages/engine` native) | Desktop + Authoring (Web uses `AudioContext.decodeAudioData`) |

> Note: PNG (`png 0.18`), JPEG (`zune-jpeg 0.5`), WebP, EXR, HDR remain candidates for either pure Blood decoders (`packages/art`) or optional `stb_image`/`libspng`/`libjpeg-turbo` additions in Phase 2 depending on decode throughput profiling.

## Pinned Vendor Fetch & SHA-256 Verification Plan (Phase 2)

When Phase 2 enables `packages/art` mesh refinement & FBX/audio cooking, vendor source tarballs into `ffi/codecs/vendor/` (gitignored or vendored via a deterministic `scripts/fetch-ffi-codecs.sh` script that verifies every SHA-256 before unpacking):

| Library | Pinned Tag / Release | Upstream Archive URL | License | C/C++ Build Footprint |
|---|---|---|---|---|
| **meshoptimizer** | `v0.22` (matches `meshopt 0.6` API: `meshopt_simplifyWithAttributes` with `vertex_lock`, `meshopt_optimizeVertexCacheFifo`) | `https://github.com/zeux/meshoptimizer/archive/refs/tags/v0.22.tar.gz` | MIT | 6 C++11 `.cpp` files (`allocator.cpp`, `simplifier.cpp`, `vcacheoptimizer.cpp`, `vcacheanalyzer.cpp`, `indexgenerator.cpp`, `clusterizer.cpp`), compiled with `-fno-exceptions -fno-rtti` into `libmeshoptimizer.a` (extern `"C"` API in `meshoptimizer.h`) |
| **google/brotli** | `v1.1.0` | `https://github.com/google/brotli/archive/refs/tags/v1.1.0.tar.gz` | MIT | Pure C99 (`c/common/`, `c/dec/`, `c/enc/`), ~25 `.c` files, zero external deps |
| **ufbx** | `v0.16.0` | `https://github.com/ufbx/ufbx/archive/refs/tags/v0.16.0.tar.gz` | MIT / Public Domain | Single C99 pair: `ufbx.h` + `ufbx.c` |
| **miniaudio** | `0.11.21` | `https://github.com/mackron/miniaudio/archive/refs/tags/0.11.21.tar.gz` | MIT-0 / Public Domain | Single C header `miniaudio.h` compiled once in `c/miniaudio_impl.c` with `#define MINIAUDIO_IMPLEMENTATION` + `#define MA_NO_DEVICE_IO` (decode-only; audio playback stays on `ffi/sdl3` `SDL_AudioStream`) |

### Deterministic Fetch & Lock Procedure (Phase 2 Entry Gate)

1. Run `scripts/fetch-ffi-codecs.sh --lock` once on a network-enabled machine to download the 4 pinned tag tarballs, compute their SHA-256 digests, and commit `ffi/codecs/vendor.sha256`.
2. In CI and developer builds, `scripts/fetch-ffi-codecs.sh --verify`:
   - Downloads tarballs to `.cache/ffi-codecs/`
   - Runs `shasum -a 256 -c ffi/codecs/vendor.sha256` (hard-fails on any mismatch)
   - Extracts headers + sources into `ffi/codecs/vendor/{meshoptimizer,brotli,ufbx,miniaudio}/`
3. `ffi/codecs/c/pe_codecs_shim.c` automatically detects vendored headers via `__has_include(...)`:
   - `PE_HAS_MESHOPT` flips `0 -> 1` and unlocks `meshopt_simplifyWithAttributes`, `meshopt_optimizeVertexCache`, `meshopt_optimizeVertexCacheFifo`, `meshopt_buildMeshletsBound`
   - `PE_BROTLI_MODE` upgrades from Apple `<compression.h>` (`2`) to full quality 0..11 `libbrotli` (`1`) across macOS, Linux, and Windows
   - `PE_HAS_UFBX` and `PE_HAS_MINIAUDIO` flip `0 -> 1` with zero Blood-side API changes!
