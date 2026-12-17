# Package catalog

Generated from the source manifests. Release hashes are SHA-256 checksums of individual ZIPs.

| Package | Version | Engine | Permissions | Release tag |
| --- | --- | --- | --- | --- |
| [atmosphere](plugins/atmosphere/README.md) | 0.5.3 | ^0.1.0 | atmosphere.write, channel.write, gpu.channels, gpu.compute, gpu.frame, gpu.render, gpu.scene, gpu.storage, lights.write, method.read, method.write, time.tick, transform.read, weather.sample | atmosphere-v0.5.3 |
| [capacitor](plugins/capacitor/README.md) | 1.0.0 | ^0.1.0 | channel.write, components.read, components.write, method.write | capacitor-v1.0.0 |
| [character-animation](plugins/character-animation/README.md) | 0.4.0 | ^0.1.0 | animation.read, animation.write, audio.read, body.actuate, body.read, components.read, components.write, method.read, method.write, scene.query, time.tick, transform.read, world.seed | character-animation-v0.4.0 |
| [cloth](plugins/cloth/README.md) | 0.6.10 | ^0.1.0 | animation.read, body.actuate, body.read, channel.write, components.read, components.write, gpu.channels, gpu.compute, gpu.deform, gpu.frame, gpu.render, gpu.scene, gpu.storage, method.read, method.write, scene.query, terrain.sample, time.tick, transform.read, weather.sample | cloth-v0.6.10 |
| [crowds](plugins/crowds/README.md) | 0.5.1 | ^0.1.0 | body.actuate, body.read, channel.write, components.read, components.write, controller.read, controller.write, gpu.channels, gpu.compute, gpu.frame, gpu.render, gpu.scene, gpu.storage, method.read, method.write, navigation.read, time.tick, transform.read | crowds-v0.5.1 |
| [destruction](plugins/destruction/README.md) | 0.11.1 | ^0.1.0 | body.actuate, body.read, channel.write, components.read, components.write, contacts.read, gpu.channels, gpu.compute, gpu.frame, gpu.render, gpu.scene, gpu.storage, method.read, method.write, scene.query, time.tick | destruction-v0.11.1 |
| [fluids](plugins/fluids/README.md) | 0.3.2 | ^0.1.0 | body.read, channel.write, gpu.channels, gpu.compute, gpu.frame, gpu.render, gpu.scene, gpu.storage, lights.write, method.read, method.write, terrain.sample, time.tick, transform.read | fluids-v0.3.2 |
| [ocean](plugins/ocean/README.md) | 0.5.1 | ^0.1.0 | body.actuate, body.mesh, body.read, channel.write, components.read, components.write, gpu.channels, gpu.compute, gpu.frame, gpu.particles, gpu.render, gpu.scene, gpu.storage, gpu.terrain, method.read, method.write, terrain.sample, time.tick, transform.read, water.render, water.surface, weather.sample, world.seed | ocean-v0.5.1 |
| [phase](plugins/phase/README.md) | 1.2.0 | ^0.1.0 | request.read, time.tick | phase-v1.2.0 |
| [rhythm](plugins/rhythm/README.md) | 1.0.0 | ^0.1.0 | request.read, result.write | rhythm-v1.0.0 |
| [vegetation](plugins/vegetation/README.md) | 0.6.1 | ^0.1.0 | components.read, components.write, method.read, method.write, terrain.sample, time.tick, transform.read, weather.sample, world.seed | vegetation-v0.6.1 |
| [vehicles](plugins/vehicles/README.md) | 0.5.0 | ^0.1.0 | body.actuate, body.mass, body.read, components.read, components.write, method.read, method.write, scene.query, time.tick, weather.sample | vehicles-v0.5.0 |

## Atmosphere

Seeded clouds, weather regions, local wind, timed lightning and surface inputs.

SHA-256 f9ea396cc191334bac38b08f0992bb5a3147e6b296c2c252e9c0b0deae922ab1

[examples/use.psy](plugins/atmosphere/examples/use.psy) · [tests/cases.json](plugins/atmosphere/tests/cases.json)

## Capacitor bank

Charge bounded cells at a fixed tick rate. Read the aggregate through a typed method and a persistent two-word channel.

SHA-256 7f43d0d8cfed136f3ae5aa356723c0e63d3364a7df1e3e871ea7a0a423044869

[examples/use.psy](plugins/capacitor/examples/use.psy) · [tests/cases.json](plugins/capacitor/tests/cases.json)

## Advanced Character Animation

Rig-aware contact solving, shared pose search, physical and paired motion, spoken expression and portable baking tools for fitted characters.

SHA-256 a833eee4c225d5cb15ec316ccb5b335cb0334bde112069993f92f4a76c9342de

[examples/use.psy](plugins/character-animation/examples/use.psy) · [tests/cases.json](plugins/character-animation/tests/cases.json)

## Cloth

Live directional fabric, tearable seams, fitted garments and pressure-driven sails.

SHA-256 c87b46d46b994a442084e9e42482f998f2899c33d9b07b0c494f399f1808b284

[examples/use.psy](plugins/cloth/examples/use.psy) · [tests/cases.json](plugins/cloth/tests/cases.json)

## Crowds

Direct groups, fields, queues and flocks with inspectable collision-aware steering.

SHA-256 f86687d8a2e0fced78d389209771686e948c240fd92e867469beb5cf3aae6638

[examples/use.psy](plugins/crowds/examples/use.psy) · [tests/cases.json](plugins/crowds/tests/cases.json)

## Destruction

Material response, structural bonds, body handoff and debris for prepared geometry.

SHA-256 78dfc571e6fef102003feb9a3bd255cfe423b2308160823b867c741f7ed9ab9e

[examples/use.psy](plugins/destruction/examples/use.psy) · [tests/cases.json](plugins/destruction/tests/cases.json)

## Fluids

Local grid gas, shallow water and FLIP liquid with deterministic point, volume and visibility queries.

SHA-256 02c9fda0d6bd9c336d075f661a9ce4868b5a71d3f94678326d1d6c06b64f76b9

[examples/use.psy](plugins/fluids/examples/use.psy) · [tests/cases.json](plugins/fluids/tests/cases.json)

## Ocean

Directional wind seas and independent swells with distributed flotation, shallow-water interaction, persistent foam, spray and WebGPU rendering.

SHA-256 35a51335f7b9515f34736e50f67335b13d6cf7d0a780f0350f7a162216368652

[examples/use.psy](plugins/ocean/examples/use.psy) · [tests/cases.json](plugins/ocean/tests/cases.json)

## Tick phase

Return the zero-based tick within a repeating period. A nonpositive period disables the clock.

SHA-256 aaaf9ff1cff54f58d7e4d4a2c7c62199fcf03bccc75593a06e7e682dda7fd0a6

[examples/use.psy](plugins/phase/examples/use.psy) · [tests/cases.json](plugins/phase/tests/cases.json)

## Rhythm window

Test the current phase against an active window and emit the accepted tick offset.

SHA-256 44f51a42fa4924f9603e2015f3947624571c38c1fa6e379f7f1b57c0638ffd48

[examples/use.psy](plugins/rhythm/examples/use.psy) · [tests/cases.json](plugins/rhythm/tests/cases.json)

## Vegetation

Grow and prepare layered plants, place communities by habitat and optionally simulate canopy competition, seasonal change and regrowth.

SHA-256 1569286ef27ca78d2488c3db1a8b2658be8eaed8b76ee44ab0ce8ee62e170e95

[examples/use.psy](plugins/vegetation/examples/use.psy) · [tests/cases.json](plugins/vegetation/tests/cases.json)

## Vehicles

Compose wheeled, airborne, amphibious, hover and vacuum rigs with modular force, control and telemetry components.

SHA-256 e2009064f08bd635d0a651d6b0d8d01de26173637f39836a3eb4e8cce4cec6ec

[examples/use.psy](plugins/vehicles/examples/use.psy) · [tests/cases.json](plugins/vehicles/tests/cases.json)
