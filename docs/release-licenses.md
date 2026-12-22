# Third-party inventory for local binary releases

The [MIT license](../LICENSE) covers PsychoEngine and its first-party plugins. Copyright (c) 2026 John Osman-Short. Keep this file at the installation root alongside the complete platform-specific `licenses/` directory. In the developer SDK, start with `licenses/software/NOTICE.md`. In a source checkout, `licenses/README.md` describes the fonts, upstream grants, additional credits and source notice for Symphonia.

## Assemble and verify

Run these commands in the engine workspace with Python 3.9 or newer, the matching Rust toolchain and an offline Cargo cache for the locked workspace. The output's parent must exist and the destination must be absent. No package is installed or downloaded.

```sh
python3 -B scripts/release_licenses.py --target aarch64-apple-darwin target/local-release/licenses
python3 -B scripts/release_licenses.py --verify --target aarch64-apple-darwin target/local-release/licenses
python3 -B scripts/release_licenses.py --verify --strict target/local-release/licenses
python3 -B tests/unit/release_licenses.py --matrix
```

The default assembly target is the native Rust host. Use the release triple for cross builds. Supported release targets are `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-musl` and `x86_64-pc-windows-gnu`. All include `wasm32-unknown-unknown`. Verification uses the recorded target by default. Pass an explicit target to check the intended archive.

The command writes a single JSON summary on success and sends errors to stderr.

| Exit | Meaning |
|---|---|
| 0 | Files assembled or verified. Inspect `status` and `blockers` before redistribution. |
| 1 | Invalid or missing inputs, changed lock, existing destination, unexpected files, symlinks or differing bytes. |
| 2 | `--strict` found outstanding review items. The inventory remains available for review. |

`verified` indicates that the inventory matches a reconstruction from the local sources. `review_required` indicates that blockers remain. `inventoried` indicates there are no automatically flagged items. Neither status grants redistribution rights. Keep the reported `manifestSha256` in the outer release receipt.

## Inventory contents

- `NOTICE.md` links to the actual packaged notices, exact original crate archives and clean upstream commits when recorded. The URLs are references. Assembly uses only local files.
- `manifest.json` lists the native and player targets, lock digest, Rust version and commit, package versions, declared license expressions, source archive hashes, usage roles, notice hashes, embedded source offsets, font identities and review items. It hashes every file except itself.
- `cargo/` holds original license, copyright, attribution and notice files from Cargo archives. The collector checks each selected archive against the SHA-256 in `Cargo.lock`, then checks selected members against the unpacked registry files. It also copies exact relevant notices from the SQLite and meshoptimizer sources, Symphonia and wasmparser headers and bundled libraries such as ring. Ancillary notices can cover optional functionality in a source archive.
- `fonts/` holds the Ubuntu Light and Hack Regular notices. Assembly compares the repository copies to the locked font crate byte for byte. The manifest records the font hashes and embedded copyright fields. The source package's code grant is reviewed separately.
- `rust/` holds the installed standard library's copyright record and associated license texts. Missing toolchain notices raise a review item.
- `third-party.json` ties `upstream/` texts to specific packages and revisions. `attributions/` preserves additional acknowledgements and the provenance of embedded code. The collector validates the supplied bytes and keeps the decisions about applicability separate.
- `sources/symphonia/` holds the MPL 2.0 text, source notice and the ten unmodified Cargo source archives for the locked Symphonia packages. The notice records the exact URLs and hashes. The collector checks the archive bytes and every unpacked file.

Cargo resolves the normal and build dependency trees separately for `engine` and `player` using the distribution defaults, offline and locked. The inventory lists a package once per locked version. A package reached only through build scripts or procedural macros for a target receives a build role. This conservatively includes dependencies before linker pruning. Dev-only dependencies, unrelated target packages and first-party workspace crates are outside this list. Unknown local or unpinned dependency sources stop collection. Run the collector again when the lock, features, target or toolchain changes. If release build flags change, update the corresponding Cargo tree arguments too.

The inventory covers the CLI and generated WebGPU bindings, including Psychoscript and wasm-bindgen. The agent skill, engine-authored templates and docs are first-party. Node.js, Playwright Core and Chromium are separately provisioned. Demo games, their assets and third-party plugins are outside this distribution. Revisit the inventory before changing this boundary or bundling additional tools.

## Web games and plugin packages

Web exports include `THIRD-PARTY-NOTICES.txt` with the engine grant, player dependencies, font credits and Rust notices. Keep it with the other export files. The game author's own code and imported assets have separate terms. Rebuild older exports to pick up new notices. After a dependency, toolchain or license change, review the changes from `python3 -B scripts/browser_notices.py --write`. Run the same command without `--write` to check the committed file.

## Desktop games

The collector resolves a third release root, the desktop player in `crates/desktop`, for the same native target as the CLI. Its packages carry the `desktop` or `desktop-build` role in `manifest.json`, beside `native` and `web`. `scripts/native.sh` runs `scripts/native_notices.py` after building the player and writes `NATIVE-THIRD-PARTY-NOTICES.txt` beside it. [`export.native`](native-player.md) copies that file into every desktop export as `THIRD-PARTY-NOTICES.txt` and refuses to export without it, or with one from another build.

A Windows player also needs Microsoft's `dxcompiler.dll`, which is not in the source or in this inventory. For a release, stage it from a DXC release with `scripts/shader_compiler.py --strict`, which accepts only files cleared in `licenses/shader-compiler.json` and adds their terms to the notice. See [the desktop player](native-player.md#direct3d-12-and-its-shader-compiler).

```sh
python3 -B scripts/native_notices.py --output target/native/NATIVE-THIRD-PARTY-NOTICES.txt
```

The notice for a Windows player built with Zig also has the texts for the C and C++ runtime Zig links in: Zig's own license, the LLVM libraries, MinGW-w64, and every copyright notice in the MinGW-w64 sources. They come from the local Zig installation and are kept whether or not the linker used the file.

The summary lists `reviewRequired`: desktop packages with open review items. On macOS these are window, sound and controller bindings whose source archives declare MIT, Apache-2.0 or Zlib terms but contain no license file. Each is a `missingText` blocker in the inventory and is marked in the notice's dependency index with its declared terms. Supply and review the texts in `licenses/upstream/` with `third-party.json` before redistributing a desktop game, as for any other `missingText` entry. The tracked web notice does not change.

Every current first-party plugin package carries `LICENSE` and `THIRD-PARTY-NOTICES.txt`. Generate the embedded third-party texts with `--from-source`. Check the actual ZIPs using the staged registry and the verified platform inventory. Use a new output path for each generation. This example creates and checks additional standalone copies with the first-party grant included.

```sh
python3 -B scripts/plugin_notices.py --from-source --licenses "$INVENTORY" --output "$TEXTS"
python3 -B scripts/plugin_notices.py --registry "$STAGED" --licenses "$INVENTORY" \
  --first-party LICENSE --output "$COMPANIONS"
python3 -B scripts/plugin_notices.py --registry "$STAGED" --licenses "$INVENTORY" \
  --first-party LICENSE --output "$COMPANIONS" --verify
```

The release driver checks each embedded notice and the exact archive digest. Publish changes to those files under a new package version so existing project locks continue to identify the same bytes.

## Review before redistribution

Use the manifest's `blockers` list to identify the affected packages. A `missingText` entry records a gap in the original dependency archive. It stays open until the reviewer checks the additional text and its provenance, even when the text is already in `upstream/`. Review unfamiliar, dual and compound grants. The selection for `self_cell` 1.3.0 is Apache-2.0. For Symphonia, verify the corresponding sources against the actual build and retain the original notices. A fork requires a fresh source review.

Review the actual release binary and shipping files for additional linked runtimes or manually supplied dependencies. The Linux musl and Windows GNU targets have explicit runtime review items. Resolving the Cargo graph does not inspect a final executable. Keep unresolved items visible in any local handoff and rerun verification against an extracted archive before any separate decision to redistribute.

## Private review worklist

Run `--worklist FILE` without a destination to write an unsigned JSON list of open items. Use a new path in an existing private directory. This mode ignores supplement environment settings, writes no distribution and reports `verified:false`. The file contains the baseline manifest digest, exact subjects to review, source URLs, original archive digests and hashes of existing notices. It contains no approval decisions.

```sh
python3 -B scripts/release_licenses.py --target x86_64-unknown-linux-musl \
  --worklist target/notices-review/linux-input.json \
  --binary "$NATIVE_BINARY" --runtime-inventory "$RUNTIME_INVENTORY"
```

Both optional inputs are useful for cross builds. A runtime inventory such as `target/cross-lab/runtime-inventory.json` identifies candidate linker inputs and source notices. Its cache entries alone cannot establish which objects a particular binary contains.

The worklist is authoritative for the current build. A reviewed source record can cover multiple targets. Linux and Windows each require a separate review of their actual linked runtimes. These decisions are specific to the build. A clean strict check verifies the reviewed records against the supplied trust pin. The owner retains responsibility for the release decision.

## Apply an external review

Keep a private directory with a `supplement.json` and its referenced files. Obtain the expected SHA-256 of the exact index bytes from the trusted review process, separately from the submitted directory. No approval or trusted digest is derived from the inventory under test. The digest authenticates a particular input only to the extent that its source is trusted. The collector does not authenticate a human identity, contact a registry or check availability online.

```sh
python3 -B scripts/release_licenses.py --target "$TRIPLE" --strict \
  --supplement "$REVIEW_DIR" --supplement-sha256 "$REVIEW_PIN" \
  --binary "$NATIVE_BINARY" "$NEW_DEST"
python3 -B scripts/release_licenses.py --target "$TRIPLE" --strict --verify \
  --supplement "$REVIEW_DIR" --supplement-sha256 "$REVIEW_PIN" \
  --binary "$NATIVE_BINARY" "$NEW_DEST"
```

The equivalent environment variables are `PSYCHOENGINE_NOTICE_SUPPLEMENT` and `PSYCHOENGINE_NOTICE_SUPPLEMENT_SHA256`. CLI options take precedence. Both inputs are required together. A caller applying a platform review must pass the actual executable as `--binary` to **both** collection and verification. This prevents an inspection of a different build from satisfying the gate. No runtime record requires running the candidate.

The review index is one JSON object. Use these exact fields.

| Field | Value |
|---|---|
| `schema` | Integer `1` |
| `lockSha256` | Exact digest from the worklist |
| `reviewedBy`, `reviewedOn` | Private reviewer identity and review date in YYYY-MM-DD form |
| `targets` | Map from each reviewed Rust triple to an object with `baseManifestSha256` and `records`. Use that target's baseline worklist. |
| Each item in `records` | Copy the complete `subject` object from the matching issue. Add `decision` and `evidence`. The only accepted decision is the reviewer's explicit `approved`. Leave undecided items out. |

All digests use lowercase hexadecimal SHA-256. A file reference is an object with `file`, a portable path relative to the private directory, and `sha256` of the original bytes. Symlinks and parent traversals are rejected. A public notice is copied unchanged to `supplement/<digest>.txt`. Identical texts share one copy. The public manifest records each applicable source, the review digest and date, and the original inventory digest. The reviewer identity, raw inspection, candidate list and private assessment stay outside the distribution.

### The `evidence` object by issue

- `missingText` takes `notices`, a nonempty array of file references each extended with `sourcePath`, the path in the exact clean upstream tree identified by the subject. Include the full applicable license and attribution. At least one license file must pass the full-text check. Repeated references to a single commit and path must agree. A reviewer must establish the upstream provenance of these supplied bytes.
- `sourceReview` takes `url` and `sha256` matching the locked upstream archive, `available` set to true by the reviewer, `modified` set to false, and `notice`, a file reference to public text containing the exact source URL. The collector compares the local sources against **all** files in the locked archive and rejects added files except Cargo's own marker. A locally modified fork needs a separate source-delivery review.
- `reviewTerms` takes `selectedLicense`, `notice` and `noticeSha256`. Select an applicable simple alternative from the declared expression and point to a matching existing packaged notice and its original hash. The current checks recognize the MIT and Apache-2.0 texts. The tool never selects an alternative on its own.
- `nativeRuntime` takes file references named `inspection`, `inventory` and `assessment`, plus a `notices` array described below.

Unsupported cases, including absent declarations or missing toolchain notices, remain blocked. A valid partial supplement leaves all other items open. `--strict` still returns 2. A stale pin, unsupported decision, duplicate issue, mismatched subject, changed referenced file or invalid platform binding returns 1. Verifying a supplemented tree without the original reviewed inputs fails. With no supplement, the ordinary inventory and its verification are unchanged.

### Native linkage

Supply the platform-specific JSON inspection of the final executable in the format emitted by `tests/unit/cross_build.py --inspect`. The collector checks the architecture, byte count, digest, platform label and format. The candidate inventory must match the Cargo lock, Rust toolchain and its standard-library notice hashes. Review the actual linker inputs separately.

For a fresh Linux or Windows link, set `PSYCHOENGINE_LINK_EVIDENCE_DIR` to an absolute private path with no existing target subdirectory. The cross-build driver repeats the final link with a linker map and extraction trace. It requires a byte-identical executable and records hashes in `match.json`. A cached binary skips the linker. Compare the recorded digest to the extracted executable before relying on any map. Keep maps, command logs, assessments, local paths and private review files outside the release.

The private assessment is a JSON object with exactly `target` (Rust triple), `binarySha256`, `inspectionSha256`, `inventorySha256`, `libraries` (the inspection's ordered list), `sourceNoticesReviewed` (true after review) and `archives`. Key `archives` by each candidate archive digest from the worklist, including excluded candidates. Each value has a boolean `linked`, a nonempty `basis` explaining the finding, and `notices`, an array of public notice digests. Linked entries require at least one included notice. Excluded entries use an empty array.

Each item in the runtime `notices` array is a file reference with `sourcePath` matching an entry of `zig.notices` in the candidate inventory. For a source-specific notice use `zig.sourceNoticeCandidates` or `zig.mingwSourceCheck.noticeCandidates` and an extra `excerpt` object containing `offset`, `bytes` and `sha256`. The file reference still pins the complete original source. Only the reviewed UTF-8 byte range is included in the distribution. A new kind of runtime input requires a corresponding inventory and verifier update.
