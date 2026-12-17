# Third-party inventory for local binary releases

The release assembler creates one `licenses/` directory beside the native PsychoEngine executable and its WebGPU player. Include this directory intact in the archive. Keep the source `licenses/` directory in the repository separate. It contains the two original font notices.

## Assemble and verify

Run these commands in the engine workspace with Python 3.9 or newer, the matching Rust toolchain and an offline Cargo cache for the locked workspace. The output's parent must exist and the destination must be absent. No package is installed or downloaded.

```sh
python3 -B scripts/release_licenses.py --target aarch64-apple-darwin target/local-release/licenses
python3 -B scripts/release_licenses.py --verify --target aarch64-apple-darwin target/local-release/licenses
python3 -B scripts/release_licenses.py --verify --strict target/local-release/licenses
python3 -B tests/release_licenses.py --matrix
```

The default assembly target is the native Rust host. Use the release triple for cross builds. Supported release targets are `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-musl` and `x86_64-pc-windows-gnu`. All include `wasm32-unknown-unknown`. Verification uses the recorded target by default. Pass an explicit target to check the intended archive.

The command writes a single JSON summary on success and sends errors to stderr.

| Exit | Meaning |
|---|---|
| 0 | Files assembled or verified. Inspect `status` and `blockers` before redistribution. |
| 1 | Invalid or missing inputs, changed lock, existing destination, unexpected files, symlinks or differing bytes. |
| 2 | `--strict` found outstanding review items. The inventory remains available for review. |

`verified` indicates that the inventory matches a reconstruction from the local sources. `review_required` indicates that blockers remain. `inventoried` indicates there are no automatically flagged items. Neither status grants redistribution rights. Keep the reported `manifestSha256` in the outer release receipt.

## Evidence

- `NOTICE.md` links to the actual packaged notices, exact original crate archives and clean upstream commits when recorded. The URLs are references. Assembly uses only local files.
- `manifest.json` lists the native and player targets, lock digest, Rust version and commit, package versions, declared license expressions, source archive hashes, usage roles, notice hashes, embedded source offsets, font identities and review items. It hashes every file except itself.
- `cargo/` holds original license, copyright, attribution and notice files from Cargo archives. The collector checks each selected archive against the SHA-256 in `Cargo.lock`, then checks selected members against the unpacked registry files. It also copies exact relevant notices from the SQLite and meshoptimizer sources, Symphonia and wasmparser headers and bundled libraries such as ring. Ancillary notices can cover optional functionality in a source archive.
- `fonts/` holds the Ubuntu Light and Hack Regular notices. Assembly compares the repository copies to the locked font crate byte for byte. The manifest records the font hashes and embedded copyright fields. The source package's code grant is reviewed separately.
- `rust/` holds the installed standard library's copyright record and associated license texts. Missing toolchain notices raise a review item.

Cargo resolves the normal and build dependency trees separately for `engine` and `player` using the distribution defaults, offline and locked. The inventory lists a package once per locked version. A package reached only through build scripts or procedural macros for a target receives a build role. This conservatively includes dependencies before linker pruning. Dev-only dependencies, unrelated target packages and first-party workspace crates are outside this list. Unknown local or unpinned dependency sources stop collection. Run the collector again when the lock, features, target or toolchain changes. If release build flags change, update the corresponding Cargo tree arguments too.

The inventory covers the CLI and generated WebGPU bindings, including Psychoscript and wasm-bindgen. The agent skill, engine-authored templates and docs are first-party. No license for first-party code is implied here. Node.js, Playwright Core and Chromium are separately provisioned. Demo games, their assets and third-party plugins are outside this distribution. Revisit the inventory before changing this boundary or bundling additional tools.

## Review before redistribution

Use the manifest's `blockers` list to identify the affected packages. A missing full license text stays visible even if a short header, SPDX declaration or vendored library notice was found. Obtain the correct upstream text and attribution for that exact version. Review unfamiliar, dual and compound grants. For Symphonia, confirm availability of the corresponding source and the required notices, including any changes to the upstream files. The inventory records original archive links and checksums. It does not bundle those source archives.

Review the actual release binary and shipping files for additional linked runtimes or manually supplied dependencies. The Linux musl and Windows GNU targets have explicit runtime review items. Resolving the Cargo graph does not inspect a final executable. Keep unresolved items visible in any local handoff and rerun verification against an extracted archive before any separate decision to redistribute.
