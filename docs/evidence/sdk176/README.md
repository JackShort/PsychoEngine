# Core 176 extension checks

The [SDK receipt](receipt.json) pins 466 files totaling 74,510,614 bytes. The [source comparison](comparison.json) used 64 frames per trial in an ABBA order. Its results qualified [this selection](selection.json), build `091f5a10cbbbe0f69225`, on the local Chromium and Apple Silicon host. This check concerns replay and packaging. Use the full performance protocol for game frame budgets.



| Capability | Evidence |
|---|---|
| Package workflow | [Creation and export](package.json), [89 requests with 26 expected denials](manager.json), [C11 compilation](guest.json) and [Rust execution](portable.json). Native and Wasm agreed across 181 guest states. The registry used a local mirror. |
| Native authoring | **Open on this pin.** Four attempts did not complete on macOS. [Three bake errors and one missing MCP reply](native-failure.json) are recorded separately. The development host now reads the final reply without resetting socket timeouts after peer exit. The fix requires a newer binary. [Core 174](../sdk174/README.md) retains its earlier result. |
| GPU graph | [Standard](standard.json), [Compact](compact.json) and [live observation](live.json) at ticks 22 and 90 |
| Providers | [Headless](providers.json), [Wasm](providers-wasm.json) and [WebGPU](providers-browser.json) |
| Physical state | [Mass, inertia, center of mass and budgets](mass.json) across 77 states |
| Mesh and pose | [Read-only mesh pages](mesh.json), [native bindings](bones.json), [Standard](bones-standard.json) and [Compact](bones-compact.json) |
| Render graph | [Signals](signals.json), [ordering](order.json) and [package-level dependencies](pkgorder.json) |
| Joint control | [Native](joints.json), [Standard](joints-standard.json) and [Compact](joints-compact.json) include release, seek and restore |
| Deformation | [Depth, motion, shadow, normals and IDs](deformation.json), [two mesh levels](lod.json) and [24 and 60 fps film passes](film.json) |
| Named audio | [Source cursor](sound-native.json) and [WebGPU playback](sound.json) |
| Numeric fidelity | [Lossless Psychoscript round trip and two refused changes](numbers.json) |
| Guest composition | [Nine synthetic modules](budgets.json) and [seven independent development packages](mixed.json) with project caps. [Staged ZIPs](registry.json) added seek and restore. This is a blank project compatibility run. |
| Controller hosts | [Two games](subjects.json) check controller input, guest state, late failure and removal. |
| Navigation | [Native controllers](controllers.json) and [WebAssembly](controllers-browser.json) use 256 simultaneous kinematic motion requests and verify result packets. |
| Actor placement | [Full roster](ensemble.json) with 200 riders and infantry plus 40 mounts. [Standard](ensemble-standard.json) and [Compact](ensemble-compact.json) include joint edits, tier changes and restore. |
| Combined workload | The independent developer supplied the Harbour fixture. The core team [compared its recorded digests](harbour.json) at 21 checkpoints across 120 ticks with all nine packages installed. Standard and Compact matched. Five checkpoints matched after a tick 18 restore. This is a compatibility fixture. Each package still has its own quality and performance targets. |

A concurrent test created a temporary package-number project under the SDK and triggered an inventory refusal. The final complete inventory matched all 466 files once that fixture closed. Core 176 is unchanged. Run future authoring fixtures outside the SDK.

[Evidence hashes](sources.json) distinguish local raw outputs from public records. Local identifiers and file locations are omitted where applicable. Each first-party plugin requires its own qualification. No release was uploaded.
