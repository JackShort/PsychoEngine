# Phase 2 Native Codec Vendor Plan (`ffi/codecs/`)

Author-only native C/C++ codecs isolated under `ffi/codecs/` (`allow_ffi: true`) so pure Blood packages (`packages/art`, `packages/engine`) stay 100% FFI-free and Web/WASM builds omit this package entirely.

## PsychoEngine Crate-to-Native Parity Map

| Need | Native C/C++ Library | Used By | Target Scope |
|---|---|---|---|
| Mesh simplification and vertex order | `meshoptimizer` (`zeux/meshoptimizer`) | The tests of this package. `packages/art` cooks with its own `PureQemMeshopt` and takes another one through `MeshoptSeam` | Authoring / Native CLI only |
| Brotli | `google/brotli` (`libbrotlienc` + `libbrotlidec`) + macOS `<compression.h>` fallback | `packages/engine/src/pack_wire.blood` | Desktop + Authoring (Web uses browser `DecompressionStream` / HTTP `Content-Encoding: br`) |
| FBX | `ufbx` (`ufbx/ufbx`, single `.h`/`.c`) | `pe`, which reads each FBX file in a process of its own (`c/pe_fbx.c`, `fbx.blood`) and gives `plugins/importers` the scene | Authoring only |
| Audio decode to `f32` PCM | `miniaudio` (`mackron/miniaudio`, single header `MA_NO_DEVICE_IO`) | `packages/engine/src/asset_files_recording.blood` | Desktop + Authoring (Web uses `AudioContext.decodeAudioData`) |

> Note: PNG, JPEG and WebP have pure Venom decoders in `packages/art` and need no library here.

## Pinned Vendor Fetch & SHA-256 Verification Plan (Phase 2)

The sources of meshoptimizer, ufbx and miniaudio lie in `ffi/codecs/vendor/`. `ffi/codecs/vendor.sha256` has the SHA-256 of each upstream archive, and [VENDOR.md](VENDOR.md) that of the extracted files:

| Library | Pinned Tag / Release | Upstream Archive URL | License | C/C++ Build Footprint |
|---|---|---|---|---|
| **meshoptimizer** | `v0.22` (API: `meshopt_simplifyWithAttributes` with `vertex_lock`, `meshopt_optimizeVertexCacheFifo`) | `https://github.com/zeux/meshoptimizer/archive/refs/tags/v0.22.tar.gz` | MIT | 6 C++11 `.cpp` files (`allocator.cpp`, `simplifier.cpp`, `vcacheoptimizer.cpp`, `vcacheanalyzer.cpp`, `indexgenerator.cpp`, `clusterizer.cpp`), compiled with `-fno-exceptions -fno-rtti` into `libmeshoptimizer.a` (extern `"C"` API in `meshoptimizer.h`) |
| **google/brotli** | `v1.1.0` | `https://github.com/google/brotli/archive/refs/tags/v1.1.0.tar.gz` | MIT | Pure C99 (`c/common/`, `c/dec/`, `c/enc/`), ~25 `.c` files, zero external deps |
| **ufbx** | `v0.25.0` | `https://static.crates.io/crates/ufbx/ufbx-0.11.8.crate` | MIT / Public Domain | Single C99 pair: `ufbx.h` + `ufbx.c` |
| **miniaudio** | `0.11.21` | `https://github.com/mackron/miniaudio/archive/refs/tags/0.11.21.tar.gz` | MIT-0 / Public Domain | Single C header `miniaudio.h` compiled once in `c/miniaudio_impl.c` with `#define MINIAUDIO_IMPLEMENTATION` + `#define MA_NO_DEVICE_IO` (decode-only; audio playback stays on `ffi/sdl3` `SDL_AudioStream`) |

### Deterministic Fetch & Lock Procedure (Phase 2 Entry Gate)

1. `python3 scripts/native_libraries.py` builds the static libraries of meshoptimizer, ufbx and miniaudio into `ffi/codecs/vendor/<platform>/lib/`. It keeps a library that was built from the same sources. `scripts/native.sh` runs it too.
2. `python3 scripts/native_libraries.py --check` changes nothing and says what is missing or different. A library for one platform is built on a computer of that kind.
3. `ffi/codecs/c/pe_codecs_shim.c` detects the headers via `__has_include(...)`:
   - `PE_HAS_MESHOPT` is `1` with `meshopt_simplifyWithAttributes`, `meshopt_optimizeVertexCache`, `meshopt_optimizeVertexCacheFifo`, `meshopt_buildMeshletsBound`
   - `PE_BROTLI_MODE` is full quality 0..11 `libbrotli` (`1`) where its headers are found, and else Apple `<compression.h>` (`2`) on macOS
   - `PE_HAS_UFBX` and `PE_HAS_MINIAUDIO` are `1`
