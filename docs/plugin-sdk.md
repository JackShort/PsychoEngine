# Developing a plugin against a pinned engine

Use a versioned engine installation to build a game with existing packages. To develop a new package independently, use the read-only development kit for the exact core revision under test. The kit includes the CLI, the player used by exports, language-independent interfaces, documentation and runnable fixtures. Keep all project files, proofs, guest modules and compiler output outside it. No game requires a plugin by default.

## Verify a development kit

Obtain the kit directory and expected SHA-256 of `sdk.json` from the person supplying the build. Set `ENGINE_HOME` to its absolute path and `SDK_SHA256` to that independently recorded digest. Do not derive the expected digest from the copy under test. Use the trusted checkout's verifier before running code supplied in a new kit. Once verified, the kit also carries its own verifier.

```sh
python3 -B scripts/plugin-sdk.py "$ENGINE_HOME" --verify --expect "$SDK_SHA256"
export ENGINE="$ENGINE_HOME/pe"
"$ENGINE" version
"$ENGINE" guide packages
"$ENGINE" describe plugin.inspect
"$ENGINE" describe plugin.cook
"$ENGINE" describe plugin.package.install
```

The SDK verifier checks the root, every declared file, hashes and the exact inventory. A digest pins content. It cannot establish who supplied it. The installed product uses signed release checksums and `pe doctor`. Its distribution manifest and the development kit's `sdk.json` are different formats.

[Core 213 qualification](evidence/sdk213/README.md) includes the exact native and player hashes, live per-pass coverage, and rigid lighting tests on both local WebGPU profiles. The [Core 214 kit](evidence/sdk214/receipt.json) adds an opt-in `missingElevationMm` value for GPU terrain, `canopySupportKiB` and generated texture hashes via `asset.inspect`. Versioned kits retain their original player and behavior.

[Core 215](evidence/sdk215/receipt.json) adds optional [material IDs](gpu-signals.md) for scene-aware effects. Each requested material attachment costs four bytes per internal pixel. Existing declarations and permission grants remain valid.

[Core 216](evidence/sdk216/receipt.json) uses the same WebAssembly player as Core 215. The browser adapter adjusts [cadence and spatial resolution](profiling.md). Opting into canopy support can reuse more source vertices when cooking a new model. Package permissions, existing assets and the guest ABI are unchanged.

[Core 228](evidence/sdk228/README.md) checks cursor order, explicit build selection, bounded array writes and rollback with verified project assets.

[Core 227](evidence/sdk227/README.md) exposes world-position weather and incident light to extension vertex and fragment shaders.

[Core 226](evidence/sdk226/README.md) streams a 4K background separately from sky lighting. It also groups compatible material texture reads.

[Core 225](evidence/sdk225/README.md) fixes background work submitted by short-lived CLI invocations and allows direct weight copies on generated rigs.

[Core 224](evidence/sdk224/README.md) adds a verified precomputed player transfer and per-target frame pacing measurements.

[Core 223](evidence/sdk223/README.md) adds [selected actor IDs](sdk.md#choose-the-world-actor-view) for the world script and [prefix writes](simulation-extensions.md#write-active-rows-and-clear-the-tail) for typed guest arrays. The web player uses [v7 transfer encoding](startup.md).

[Core 222](evidence/sdk222/README.md) lets a terrain grid follow a committed guest channel. [Terrain windows](extension-gpu.md) sample the exposed cells on each move and rebuild at a seek.

[Core 221](evidence/sdk221/README.md) can rebuild pinned active inputs from existing documents during a [package update or rollback](plugin-packages.md). A preview identifies missing grants, selected documents and resulting content hashes. It also adds optional [camera lookahead](camera-collision.md).

[Core 220](evidence/sdk220/README.md) adds a corrected draw probe for optional [GPU product variants](extension-gpu.md). Fixed inputs may drop unused material images. Mutable inputs and all other readers retain their declared resources. Kits 218 and 219 had a shader mismatch in the reduced draw's measurement path. [Core 219](evidence/sdk219/README.md) introduced [camera collision](camera-collision.md) and startup manifest version 6.

[Core 217](evidence/sdk217/README.md) verifies deformed-mesh readback, full-run peak fuel on `plugin.run` and static follow-camera planning. The limits of each measurement are recorded with the results.

## Build and exercise a package

Start with [packages](plugin-packages.md) and create a package in a fresh working directory. For a guided test from a source checkout, run the command below. The tutorial uses the selected host and exported player.

```sh
python3 -B tools/quickstart.py --engine "$ENGINE"
```

1. Use `plugin.inspect` to discover the SDK and the target's limits. Define the manifest, examples, tests, permissions, dependencies and public calls. An offline [authoring tool](authoring-tools.md) can transform inputs before export. A [simulation guest](simulation-extensions.md) runs on fixed ticks. A package may supply either or both.
2. Use the shipped `sdk/authoring` and `sdk/simulation` interfaces. Rust guest compilation requires a Rust toolchain and a supported Wasm target. Store compiler and SDK pins alongside release inputs. The kit also carries C declarations for the simulation ABI. Review the [native extension](native-extensions.md) constraints for other targets.
3. Use the [GPU graph](extension-gpu.md) and [provider slots](providers.md) for renderer work. Keep permission requests minimal. Preview installation and inspect [resource limits](plugin-budgets.md) before accepting specific grants. Run package tests independently, then compose the package with the other approved versions.
4. Pin release bytes, grants, project revision, build ID, player digest and the exact input trace. Replay the same trace on the native host and in the exported WebGPU player. Verify snapshots and camera captures. Remove the package and test fallback and rollback.
5. Check the kit again with the same external pin. If a core capability is missing, record the smallest reproducible public call, host error, expected behavior, kit hash and relevant fixture. Retain the original test result when testing a later SDK.

For a developer build, `scripts/plugin-sdk.py --help` documents how to package an independently reviewed engine build with its provenance trace. Game installation and usage are covered separately in [agent setup](install.md).
