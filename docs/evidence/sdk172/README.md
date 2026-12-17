# Core 172 extension checks

The [SDK receipt](receipt.json) pins 441 files totaling 73,382,071 bytes. The [source comparison](comparison.json) used 80 frames per trial in an ABBA order. Its results qualified [this selection](selection.json), build `5c4647eeecab59b4584d`, on the local Chromium and Apple Silicon host. This check concerns replay and packaging. Use the full performance protocol for game frame budgets.

The package retains the release compiler and browser binaries. Its source pin includes the documented test-only corrections recorded in the receipt. The GPU graph and ordering checks use the verified repeat after the initial test runner timeout.

| Capability | Evidence |
|---|---|
| Package workflow | [Creation and export](package.json), [89 requests with 26 expected denials](manager.json), [C11 compilation](guest.json) and [Rust execution](portable.json). Native and Wasm agreed across 181 guest states. The registry used a local mirror. |
| Native substitution | [147 process requests](native.json) including 39 refusals and [portable browser substitution](substitute.json) |
| GPU graph | [Standard](standard.json), [Compact](compact.json) and [live observation](live.json) at ticks 16 and 52 |
| Providers | [Headless](providers.json), [Wasm](providers-wasm.json) and [WebGPU](providers-browser.json) |
| Physical state | [Mass, inertia, center of mass and budgets](mass.json) across 77 states |
| Mesh and pose | [Read-only mesh pages](mesh.json), [native bindings](bones.json), [Standard](bones-standard.json) and [Compact](bones-compact.json) |
| Render graph | [Signals](signals.json), [ordering](order.json) and [package-level dependencies](pkgorder.json) |


[Evidence hashes](sources.json) distinguish local raw outputs from public records. Local identifiers and file locations are omitted where applicable. Each first-party plugin requires its own qualification. No release was uploaded.
