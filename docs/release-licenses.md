# Third-party inventory for local binary releases

The [MIT license](../LICENSE) covers PsychoEngine and its first-party plugins. Copyright (c) 2026 John Osman-Short. Keep this file at the installation root alongside the complete platform-specific `licenses/` directory. In the developer SDK, start with `licenses/NOTICE.md`. In a source checkout, `licenses/README.md` describes the fonts, upstream grants and additional credits.

## Assemble and verify

Run these commands in the engine workspace with Python 3.9 or newer. They need no compiler. The output's parent must exist and the destination must be absent. No package is installed or downloaded.

```sh
python3 -B scripts/release_licenses.py --target aarch64-apple-darwin target/local-release/licenses
python3 -B scripts/release_licenses.py --verify --target aarch64-apple-darwin target/local-release/licenses
python3 -B scripts/release_licenses.py --verify --strict target/local-release/licenses
python3 -B tests/unit/release_licenses.py --matrix
```

The default assembly target is the host. Use the release target for cross builds: `macos-arm64`, `linux-x64`, `linux-arm64` or `windows-x64`, or its triple, such as `aarch64-apple-darwin`. All include `wasm32-unknown-unknown`. Verification uses the recorded target by default. Pass an explicit target to check the intended archive.

The command writes a single JSON summary on success and sends errors to stderr.

| Exit | Meaning |
|---|---|
| 0 | Files assembled or verified. Inspect `status` and `blockers` before redistribution. |
| 1 | Invalid or missing inputs, changed workspace, existing destination, unexpected files, symlinks or differing bytes. |
| 2 | `--strict` found outstanding review items. The inventory remains available for review. |

`verified` indicates that the inventory matches a reconstruction from the local sources. `review_required` indicates that blockers remain. `inventoried` indicates there are no automatically flagged items. Neither status grants redistribution rights. Keep the reported `manifestSha256` in the outer release receipt.

## Inventory contents

- `NOTICE.md` links to the packaged notices. Its URLs are references. Assembly uses only local files.
- `manifest.json` lists the native and player targets, the workspace digest, the packages that each program links, declared license expressions, usage roles, notice hashes, font identities and review items. It hashes every file except itself.
- `venom/` holds the license of the Venom compiler's runtime and standard library, with the notices of what they include.
- `ffi/` holds the notices of the native libraries under `ffi/*`, such as SDL 3, Dawn and OpenSSL.
- `ported/` holds the notices of packages that follow the code of another project. For a whole package, such as `packages/boolean`, the collector compares them with the package's own `NOTICE` and `LICENSE`.
- `hack-font.txt` and `ubuntu-font.txt` hold the Hack Regular and Ubuntu Light notices. The manifest records their hashes.
- `third-party.json` ties each text to a package or library and pins it by SHA-256 and length. The collector stops when a text differs from its pin.
- `web/` and `native/` hold the notices that go into exported games.

The collector reads `workspace.blood` and the `package.blood` of every package. It works out which packages the CLI, the desktop player and the browser player link, plugins included. It stops when a package under `pkg/` or a native library under `ffi/` has no entry in `third-party.json`. Run it again when a package, a native library or the target changes.

The agent skill, engine-authored templates and docs are first-party. Node.js, Playwright Core and Chromium are separately provisioned. Demo games, their assets and third-party plugins are outside this distribution. Revisit the inventory before changing this boundary or bundling additional tools.

## Web games and plugin packages

Web exports include `THIRD-PARTY-NOTICES.txt` with the engine grant, player dependencies, font credits and the notices of the Venom runtime. Keep it with the other export files. The game author's own code and imported assets have separate terms. Rebuild older exports to pick up new notices. After a dependency, toolchain or license change, review the changes from `python3 -B scripts/browser_notices.py --write`. Run the same command without `--write` to check the committed file.

## Desktop games

The collector also covers the desktop player in `targets/player-desktop`. `scripts/native.sh` runs `scripts/native_notices.py` after building the player and writes `NATIVE-THIRD-PARTY-NOTICES.txt` beside it. [`export.native`](native-player.md) copies that file into every desktop export as `THIRD-PARTY-NOTICES.txt` and refuses to export without it, or with one from another build.

A Windows player also needs Microsoft's `dxcompiler.dll`, which is not in the source or in this inventory. For a release, stage it from a DXC release with `scripts/shader_compiler.py --strict`, which accepts only files cleared in `licenses/shader-compiler.json` and adds their terms to the notice. See [the desktop player](native-player.md#direct3d-12-and-its-shader-compiler).

```sh
python3 -B scripts/native_notices.py --output target/native/NATIVE-THIRD-PARTY-NOTICES.txt
```

The summary lists `reviewRequired`: native libraries with open review items. Each is also a blocker in the inventory. Supply and review their texts in `licenses/ffi/` with `third-party.json` before redistributing a desktop game.

First-party plugins (`plugins/*`) are packages of the workspace under the same root MIT `LICENSE`, and the inventories above cover them.

## Review before redistribution

Use the manifest's `blockers` list to identify the affected components. `missingText` means that no notice of the component has a full license text, `missingTerms` that no license expression is declared, and `reviewTerms` that the expression has a license the collector does not know. Review unfamiliar, dual and compound grants.

Review the actual release binary and shipping files for additional linked runtimes or manually supplied dependencies. Reading the workspace does not inspect a final executable. `--binary FILE` refuses one that was built for another system or processor than `--target`, and reports its size and SHA-256. Keep unresolved items visible in any local handoff and rerun verification against an extracted archive before any separate decision to redistribute.

## Private review worklist

Run `--worklist FILE` without a destination to write an unsigned JSON list of open items. Use a new path in an existing private directory. This mode ignores supplement environment settings, writes no distribution and reports `verified:false`. The file contains the baseline manifest digest and the exact subjects to review. It contains no approval decisions.

```sh
python3 -B scripts/release_licenses.py --target linux-x64 \
  --worklist target/notices-review/linux-input.json
```

The worklist is authoritative for the current workspace and target. A clean strict check verifies the reviewed records against the supplied trust pin. The owner retains responsibility for the release decision.

## Apply an external review

Keep a private directory with a `supplement.json`. Obtain the expected SHA-256 of the exact index bytes from the trusted review process, separately from the submitted directory. No approval or trusted digest is derived from the inventory under test. The digest authenticates a particular input only to the extent that its source is trusted. The collector does not authenticate a human identity, contact a registry or check availability online.

```sh
python3 -B scripts/release_licenses.py --target "$TRIPLE" --strict \
  --supplement "$REVIEW_DIR" --supplement-sha256 "$REVIEW_PIN" "$NEW_DEST"
python3 -B scripts/release_licenses.py --target "$TRIPLE" --strict --verify \
  --supplement "$REVIEW_DIR" --supplement-sha256 "$REVIEW_PIN" "$NEW_DEST"
```

The equivalent environment variables are `PSYCHOENGINE_NOTICE_SUPPLEMENT` and `PSYCHOENGINE_NOTICE_SUPPLEMENT_SHA256`. CLI options take precedence. Both inputs are required together.

The review index is one JSON object. Use these exact fields.

| Field | Value |
|---|---|
| `schema` | Integer `1` |
| `lockSha256` | Exact digest from the worklist |
| `reviewedBy`, `reviewedOn` | Private reviewer identity and review date in YYYY-MM-DD form |
| `targets` | Map from each reviewed target triple, as the worklist gives it, to an object with `baseManifestSha256` and `records`. Use that target's baseline worklist. |
| Each item in `records` | Copy the complete `subject` object from the matching issue. Add `decision` and `evidence`. The only accepted decision is the reviewer's explicit `approved`. Leave undecided items out. |

All digests use lowercase hexadecimal SHA-256. The public manifest records each resolved subject with its `evidence`, the review digest and date, and the original inventory digest. The reviewer identity stays outside the distribution.

### The `evidence` object by issue

The collector copies `evidence` into the public manifest without judging it, so leave private notes and local paths out. A path to a person's files stops the collection.

A valid partial supplement leaves all other items open. `--strict` still returns 2. A stale pin, unsupported decision, duplicate issue, mismatched subject or another inventory returns 1. Verifying a supplemented tree without the original reviewed inputs fails. With no supplement, the ordinary inventory and its verification are unchanged.
