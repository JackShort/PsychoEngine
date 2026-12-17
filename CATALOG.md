# Package catalog

Generated from the source manifests. Release hashes are SHA-256 checksums of individual ZIPs.

| Package | Version | Engine | Permissions | Release tag |
| --- | --- | --- | --- | --- |
| [capacitor](plugins/capacitor/README.md) | 1.0.0 | ^0.1.0 | channel.write, components.read, components.write, method.write | capacitor-v1.0.0 |
| [phase](plugins/phase/README.md) | 1.2.0 | ^0.1.0 | request.read, time.tick | phase-v1.2.0 |
| [rhythm](plugins/rhythm/README.md) | 1.0.0 | ^0.1.0 | request.read, result.write | rhythm-v1.0.0 |

## Capacitor bank

Charge bounded cells at a fixed tick rate. Read the aggregate through a typed method and a persistent two-word channel.

SHA-256 7f43d0d8cfed136f3ae5aa356723c0e63d3364a7df1e3e871ea7a0a423044869

[examples/use.psy](plugins/capacitor/examples/use.psy) · [tests/cases.json](plugins/capacitor/tests/cases.json)

## Tick phase

Return the zero-based tick within a repeating period. A nonpositive period disables the clock.

SHA-256 aaaf9ff1cff54f58d7e4d4a2c7c62199fcf03bccc75593a06e7e682dda7fd0a6

[examples/use.psy](plugins/phase/examples/use.psy) · [tests/cases.json](plugins/phase/tests/cases.json)

## Rhythm window

Test the current phase against an active window and emit the accepted tick offset.

SHA-256 44f51a42fa4924f9603e2015f3947624571c38c1fa6e379f7f1b57c0638ffd48

[examples/use.psy](plugins/rhythm/examples/use.psy) · [tests/cases.json](plugins/rhythm/tests/cases.json)
