# Core 167 extension checks

The [SDK handoff](../../../../OuterEngineSDK/README.md) identifies a development package built from one unchanged engine source snapshot. The [receipt](receipt.json) records the source, dependency lock, native host, browser module and schema. Both the initial and final checksum pass counted 415 files totaling 72,083,773 bytes. The packaged source interface was extracted again through the compiled CLI and compared with the checked-in guest SDK. The native trace helper links the same compiled world library.

| Check | Local result |
|---|---|
| Source and browser | [The source selection](selection.json) passed [two pairs of replay comparisons](comparison.json). Its build `b9da94e4eb61cfa86e5b` exactly matches the SDK export from a new project. |
| Package creation | The [independent walkthrough](package.json) built and installed a small package and produced 42 in the exported game. No upload occurred. |
| Registry and versions | [89 requests](manager.json) exercised grants, dependencies, project and global installation, offline resolution, examples, version updates and restoration. There were 26 expected refusals. GitHub transport used a local mirror. |
| C11 | A [second guest language](guest.json) compiled byte-identically. The package survived a failed update, ran in Wasm and returned to 1.0.0 after a successful upgrade. |
| Rust | A [portable guest](portable.json) used pre-physics and post-physics hooks and typed data. Native and Wasm matched at 181 states including restoration. |
| Host processes | [147 trusted-process requests](native.json) included 39 expected denials. The [standalone browser](substitute.json) reproduced the portable result without the native guest. |
| GPU | A six-stage graph ran on [Standard](standard.json) and [Compact](compact.json). [Live inspection](live.json) observed the same instance at ticks 19 and 52 through failed edits. |
| Provider slots | [Native](providers.json), [exported Wasm](providers-wasm.json) and [Chromium](providers-browser.json) covered separate and combined replacement slots, exceptions and removal. |

[The isolated renderer fork](../../engine-forks.md) is a separate regression study. Its engine revision is identified in that receipt. None of these tests implement or qualify the independent first-party plugins.
