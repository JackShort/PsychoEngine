# Core 209 local SDK

[Receipt](receipt.json) · [Reproduce on this Mac](../../../../OuterEngineSDK/README.md) · [Plugin input changes](../../plugin-reload.md) · [Bounded reads](../../simulation-extensions.md)

Verification matched all 571 entries against `sdk.json` SHA-256 `8d3c79e7bcbd4fee35cbfc56949f6ac1459bf653f178980736ca8bc88b0e8c24`. The source build produced a fresh native CLI and WebGPU player. The isolated fork completed export and route verification. The earlier SDKs remain sealed. A kit verification checks identity and completeness, separately from gameplay or frame-time tests.

## API changes

- A sandboxed simulation guest with `components.read` can read a bounded window of a declared array using `psy_v2.get_range`. Offsets and counts are elements. Vector elements remain whole. Bounds, representation, staged visibility and the copy charge are checked in the [simulation tests](../../../crates/world/src/plugins/simulation/tests.rs).
- A development game can review the change between two builds that differ in one compiled plugin input. It can apply that change to the same running simulation and WebGPU renderer while retaining the launch identity. The input handler can inspect the previous configuration. The host rejects unrelated edits or a stale review.
- The development host accepts an explicit Standard or Compact profile for controlled observations. Standalone play continues to select a profile independently.

## Source checks

The workspace run passed 725 Rust tests with three ignored. Two separately selected checks passed, including 50,000 convex pairs and a foot-contact replay. The live worker suite passed five checks. The release qualification uses separate recorded outcomes for compiled plugin packages, real GPU readbacks and the game exports. No package or build has been uploaded.
