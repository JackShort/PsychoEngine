# Vendored Native Codecs (`ffi/codecs/vendor/`)

All 4 native codecs in `pe.ffi.codecs` are live with zero unvendored stubs:

| Library | Pinned Tag | Upstream URL | License | Tarball SHA-256 |
|---|---|---|---|---|
| **meshoptimizer** | `v0.22` | `https://github.com/zeux/meshoptimizer/archive/refs/tags/v0.22.tar.gz` | MIT | `e296cf0685b6421f84bd8a44d0a3cca82a219500f11c793dfbb6087ec86bb1a3` |
| **ufbx** | `v0.16.0` | `https://github.com/ufbx/ufbx/archive/refs/tags/v0.16.0.tar.gz` | MIT / Public Domain | `229ed5dcdfe89602d6c402fd951ffdd72409305738c2c604d6427e6035328045` |
| **miniaudio** | `0.11.21` | `https://github.com/mackron/miniaudio/archive/refs/tags/0.11.21.tar.gz` | MIT-0 / Public Domain | `6afb5c231613d2fab4f1c668b7243ff9a7d6d78a7f5a2692c133f026fe508506` |
| **Brotli (RFC 7932)** | Apple `<compression.h>` / `libbrotli` | macOS system `libcompression` (optional `libbrotli` auto-detected) | System / MIT | System framework |

## Extracted File SHA-256 Digests

- `vendor/meshoptimizer/src/meshoptimizer.h`: `47b02a8a87f5156a1fec891557e6e263e85087f774d80c0fd197c79d41d3b651`
- `vendor/macos-arm64/lib/libmeshoptimizer.a`: `ac0aa4ba896838fcc487c92ce448deb9b660afe9eafb3589d99c58559cc7a61f` (compiled from all `vendor/meshoptimizer/src/*.cpp` with `clang++ -std=c++11 -O2 -fno-exceptions -fno-rtti -arch arm64 -mmacosx-version-min=13.0`)
- `vendor/ufbx/ufbx.h`: `a8f1be40a76b3340a9ba3af4d9a8f28526cc48f7f7d93138cc3422499f8c2f04`
- `vendor/ufbx/ufbx.c`: `27e1d257c801ec420732f575c86b276f41bef2530adf233d0148af4509731114`
- `vendor/miniaudio/miniaudio.h`: `6b2029714f8634c4d7c70cc042f45074e0565766113fc064f20cd27c986be9c9`

`scripts/native_libraries.py` builds the meshoptimizer library (`libmeshoptimizer.a` / `meshoptimizer.lib`) and prebuilt vendored C codec archives (`libufbx.a` + `libminiaudio.a` on POSIX, `ufbx.lib` + `miniaudio.lib` on Windows) from these sources into `vendor/<platform>/lib`, for macOS, Linux and Windows. A library for one platform is built on a computer of that kind.
