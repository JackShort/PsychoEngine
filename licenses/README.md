# PsychoEngine software licenses

The [MIT license](../LICENSE) covers the original engine, SDK, tools, templates and first-party plugins. Copyright (c) 2026 John Osman-Short. Preserve the copyright and permission notice in copies or substantial portions of that software.

Your own game code, independent plugins and imported assets keep their own terms. A license for the engine grants no rights to marketplace content. Check each asset's grant and retain its required credits separately.

## What to distribute

| Item | Files to keep |
| --- | --- |
| Engine installation | Root `LICENSE` and the complete `licenses/` directory. Start with `licenses/NOTICE.md`. |
| Game exported for the web | The full export, including the linked `THIRD-PARTY-NOTICES.txt`, font notices and asset credits. The template links to this file without putting it on the startup path. |
| Game exported for the desktop | The full export, including the `THIRD-PARTY-NOTICES.txt` beside the executable and the font notices and asset credits in `content/`. A Windows export with `dxcompiler.dll` also keeps the `LICENSE` files beside it. |
| First-party plugin | Its `LICENSE` and `THIRD-PARTY-NOTICES.txt` inside the package. Use the [current catalog](../CATALOG.md). |
| Developer SDK | Root `LICENSE` and `licenses/`, including the platform inventory in `licenses/software/`. |

## Source and provenance

The [browser notice](../web/THIRD-PARTY-NOTICES.txt) contains the MIT grant, the player dependency list, the font credits and Rust library notices. The native inventory also covers authoring and compilation dependencies. Node.js, Playwright Core and Chromium are provisioned separately.

The desktop player's notice is generated with the player by `scripts/native.sh` for the platform it runs on, from the same locked inventory. It is not tracked, because its dependency list differs by platform.

A Windows desktop player also comes with Microsoft's Direct3D shader compiler, which is not in this repository. [`shader-compiler.json`](shader-compiler.json) lists the copies that were looked up, by SHA-256, with their source, terms and whether a game may include them. `scripts/shader_compiler.py` adds the copy it uses to the player's notice. See [the desktop player](../docs/native-player.md#direct3d-12-and-its-shader-compiler).

The release assembler reads license files from the exact crate archives in the Cargo lockfile. The [additional package records](third-party.json) connect packages to original texts in `upstream/` and the [additional attribution guide](attributions/README.md). For `self_cell` 1.3.0 PsychoEngine uses the Apache-2.0 option offered by its authors.

The native distribution includes the unmodified source archives for the ten Symphonia 0.5.5 packages, the [MPL 2.0 text](sources/symphonia/LICENSE) and [source notice](sources/symphonia/NOTICE.txt). Source links and SHA-256 checksums in that notice can also be used from this checkout. Paths to `.crate` files refer to the assembled distribution.

Maintainers can [rebuild and verify the platform inventories](../docs/release-licenses.md) from their local source cache. Keep build evidence, review materials and signing keys outside published files.
