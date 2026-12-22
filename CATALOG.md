# Package catalog

Generated from the source manifests. Release hashes are SHA-256 checksums of individual ZIPs.

| Package | Version | Engine | Permissions | Release tag |
| --- | --- | --- | --- | --- |
| [atmosphere](plugins/atmosphere/README.md) | 0.5.5 | &gt;=0.1.0, &lt;0.3.0 | atmosphere.write, channel.write, gpu.channels, gpu.compute, gpu.frame, gpu.render, gpu.scene, gpu.storage, lights.write, method.read, method.write, time.tick, transform.read, weather.sample | atmosphere-v0.5.5 |
| [audio](plugins/audio/README.md) | 0.3.2 | &gt;=0.1.0, &lt;0.3.0 | audio.dsp | audio-v0.3.2 |
| [capacitor](plugins/capacitor/README.md) | 1.0.2 | &gt;=0.1.0, &lt;0.3.0 | channel.write, components.read, components.write, method.write | capacitor-v1.0.2 |
| [character-animation](plugins/character-animation/README.md) | 0.4.2 | &gt;=0.1.0, &lt;0.3.0 | animation.read, animation.write, audio.read, body.actuate, body.read, components.read, components.write, method.read, method.write, scene.query, time.tick, transform.read, world.seed | character-animation-v0.4.2 |
| [cloth](plugins/cloth/README.md) | 0.6.12 | &gt;=0.1.0, &lt;0.3.0 | animation.read, body.actuate, body.read, channel.write, components.read, components.write, gpu.channels, gpu.compute, gpu.deform, gpu.frame, gpu.render, gpu.scene, gpu.storage, method.read, method.write, scene.query, terrain.sample, time.tick, transform.read, weather.sample | cloth-v0.6.12 |
| [crowds](plugins/crowds/README.md) | 0.5.3 | &gt;=0.1.0, &lt;0.3.0 | body.actuate, body.read, channel.write, components.read, components.write, controller.read, controller.write, gpu.channels, gpu.compute, gpu.frame, gpu.render, gpu.scene, gpu.storage, method.read, method.write, navigation.read, time.tick, transform.read | crowds-v0.5.3 |
| [destruction](plugins/destruction/README.md) | 0.11.3 | &gt;=0.1.0, &lt;0.3.0 | body.actuate, body.read, channel.write, components.read, components.write, contacts.read, gpu.channels, gpu.compute, gpu.frame, gpu.render, gpu.scene, gpu.storage, method.read, method.write, scene.query, time.tick | destruction-v0.11.3 |
| [fluids](plugins/fluids/README.md) | 0.4.0 | &gt;=0.1.0, &lt;1.0.0 | body.read, channel.write, gpu.channels, gpu.compute, gpu.frame, gpu.render, gpu.scene, gpu.storage, lights.write, method.read, method.write, terrain.sample, time.tick, transform.read | fluids-v0.4.0 |
| [ocean](plugins/ocean/README.md) | 0.5.3 | &gt;=0.1.0, &lt;0.3.0 | body.actuate, body.mesh, body.read, channel.write, components.read, components.write, gpu.channels, gpu.compute, gpu.frame, gpu.particles, gpu.render, gpu.scene, gpu.storage, gpu.terrain, method.read, method.write, terrain.sample, time.tick, transform.read, water.render, water.surface, weather.sample, world.seed | ocean-v0.5.3 |
| [phase](plugins/phase/README.md) | 1.2.2 | &gt;=0.1.0, &lt;0.3.0 | request.read, time.tick | phase-v1.2.2 |
| [rhythm](plugins/rhythm/README.md) | 1.0.2 | &gt;=0.1.0, &lt;0.3.0 | request.read, result.write | rhythm-v1.0.2 |
| [vegetation](plugins/vegetation/README.md) | 0.6.3 | &gt;=0.1.0, &lt;0.3.0 | components.read, components.write, method.read, method.write, terrain.sample, time.tick, transform.read, weather.sample, world.seed | vegetation-v0.6.3 |
| [vehicles](plugins/vehicles/README.md) | 0.5.2 | &gt;=0.1.0, &lt;0.3.0 | body.actuate, body.mass, body.read, components.read, components.write, method.read, method.write, scene.query, time.tick, weather.sample | vehicles-v0.5.2 |
| [vfx](plugins/vfx/README.md) | 0.12.3 | &gt;=0.1.0, &lt;0.3.0 | animation.read, channel.write, config.read, gpu.channels, gpu.compute, gpu.frame, gpu.particles, gpu.render, gpu.scene, gpu.storage, lights.write, method.read, method.write, scene.query, terrain.sample, time.tick, transform.read, weather.sample | vfx-v0.12.3 |

## Atmosphere

Seeded clouds, weather regions, local wind, timed lightning and surface inputs.

SHA-256 9b90d8be50c29853c1514129740d3923f9303f8724ed38935a591a25169d5f6c

[examples/use.psy](plugins/atmosphere/examples/use.psy) · [tests/cases.json](plugins/atmosphere/tests/cases.json)

## Audio

Edit WAVs, repair loops, analyze mixes, design instruments and compile adaptive scores and room acoustics.

SHA-256 abe1588a262a663cbc92a78072210d2174e5b6d71e66a7fdb1ab48d89adebdcd

[examples/probe.psy](plugins/audio/examples/probe.psy) · [tests/cases.json](plugins/audio/tests/cases.json)

## Capacitor bank

Charge bounded cells at a fixed tick rate. Read the aggregate through a typed method and a persistent two-word channel.

SHA-256 99b3273495cf14fe9a90b1b05a79c05aa143e617c3c7ab606b6efbec3840f3d7

[examples/use.psy](plugins/capacitor/examples/use.psy) · [tests/cases.json](plugins/capacitor/tests/cases.json)

## Advanced Character Animation

Rig-aware contact solving, shared pose search, physical and paired motion, spoken expression and portable baking tools for fitted characters.

SHA-256 0fc2015fa0d76809d5cee7ac94f4bf8c1aa2925b39248b40977b5e3478ee93b9

[examples/use.psy](plugins/character-animation/examples/use.psy) · [tests/cases.json](plugins/character-animation/tests/cases.json)

## Cloth

Live directional fabric, tearable seams, fitted garments and pressure-driven sails.

SHA-256 164b609e27d2ad99f30162e0a85eec2c9e25af4748f6577ca94df00734521e27

[examples/use.psy](plugins/cloth/examples/use.psy) · [tests/cases.json](plugins/cloth/tests/cases.json)

## Crowds

Direct groups, fields, queues and flocks with inspectable collision-aware steering.

SHA-256 88b528bf44d9ada6f28a12f8481c75893c986c72f9e4934f0dd4f4ea939b298f

[examples/use.psy](plugins/crowds/examples/use.psy) · [tests/cases.json](plugins/crowds/tests/cases.json)

## Destruction

Material response, structural bonds, body handoff and debris for prepared geometry.

SHA-256 79d857ef40c75da78740db4f40449a2aefe9439068576a8d19c1e60ff74ac7d7

[examples/use.psy](plugins/destruction/examples/use.psy) · [tests/cases.json](plugins/destruction/tests/cases.json)

## Fluids

Local grid gas, shallow water and FLIP liquid with deterministic queries, plus optional detailed GPU fire, smoke, water and mud.

SHA-256 13206d29c767293f40ae12294c99d32457d5ad85c607c6535f8eb8e20fff20f9

[examples/use.psy](plugins/fluids/examples/use.psy) · [tests/cases.json](plugins/fluids/tests/cases.json)

## Ocean

Directional wind seas and independent swells with distributed flotation, shallow-water interaction, persistent foam, spray and WebGPU rendering.

SHA-256 76fce4b5746635fb67418c21847b570cc1402bf39b56d3fe572d5b1cb9772d49

[examples/use.psy](plugins/ocean/examples/use.psy) · [tests/cases.json](plugins/ocean/tests/cases.json)

## Tick phase

Return the zero-based tick within a repeating period. A nonpositive period disables the clock.

SHA-256 6c5e1753fabc8c0fa3057843d93851f149fc3af450a1b17242dec6a69b1d9264

[examples/use.psy](plugins/phase/examples/use.psy) · [tests/cases.json](plugins/phase/tests/cases.json)

## Rhythm window

Test the current phase against an active window and emit the accepted tick offset.

SHA-256 f04f0bd1d46832527e142fe7c2dbd83d4e85dee2ae8e995ababdfd05ab14ef14

[examples/use.psy](plugins/rhythm/examples/use.psy) · [tests/cases.json](plugins/rhythm/tests/cases.json)

## Vegetation

Grow and prepare layered plants, place communities by habitat and optionally simulate canopy competition, seasonal change and regrowth.

SHA-256 c5b0877d56a8286def1ff7295dceb8d9ade708df36f14479c57c3deaab7660ee

[examples/use.psy](plugins/vegetation/examples/use.psy) · [tests/cases.json](plugins/vegetation/tests/cases.json)

## Vehicles

Compose wheeled, airborne, amphibious, hover and vacuum rigs with modular force, control and telemetry components.

SHA-256 3a4ce9f32f98b1c9738c83b1eb0bdc3c5b591b0d1a51b6ad429b4476b925286c

[examples/use.psy](plugins/vehicles/examples/use.psy) · [tests/cases.json](plugins/vehicles/tests/cases.json)

## Programmable visual effects

Editable multi-emitter systems with deterministic simulation, in-game controls and WebGPU presentation.

SHA-256 e34dd4a790dcf2b064380556ed014dda1d0e2646b87f745c100a8adb13723a7d

[examples/probe.psy](plugins/vfx/examples/probe.psy) · [tests/cases.json](plugins/vfx/tests/cases.json)
