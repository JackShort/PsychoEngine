# Package catalog

Generated from the source manifests. Release hashes are SHA-256 checksums of individual ZIPs.

| Package | Version | Engine | Permissions | Release tag |
| --- | --- | --- | --- | --- |
| [atmosphere](plugins/atmosphere/README.md) | 0.5.4 | ^0.1.0 | atmosphere.write, channel.write, gpu.channels, gpu.compute, gpu.frame, gpu.render, gpu.scene, gpu.storage, lights.write, method.read, method.write, time.tick, transform.read, weather.sample | atmosphere-v0.5.4 |
| [audio](plugins/audio/README.md) | 0.3.1 | ^0.1.0 | audio.dsp | audio-v0.3.1 |
| [capacitor](plugins/capacitor/README.md) | 1.0.1 | ^0.1.0 | channel.write, components.read, components.write, method.write | capacitor-v1.0.1 |
| [character-animation](plugins/character-animation/README.md) | 0.4.1 | ^0.1.0 | animation.read, animation.write, audio.read, body.actuate, body.read, components.read, components.write, method.read, method.write, scene.query, time.tick, transform.read, world.seed | character-animation-v0.4.1 |
| [cloth](plugins/cloth/README.md) | 0.6.11 | ^0.1.0 | animation.read, body.actuate, body.read, channel.write, components.read, components.write, gpu.channels, gpu.compute, gpu.deform, gpu.frame, gpu.render, gpu.scene, gpu.storage, method.read, method.write, scene.query, terrain.sample, time.tick, transform.read, weather.sample | cloth-v0.6.11 |
| [crowds](plugins/crowds/README.md) | 0.5.2 | ^0.1.0 | body.actuate, body.read, channel.write, components.read, components.write, controller.read, controller.write, gpu.channels, gpu.compute, gpu.frame, gpu.render, gpu.scene, gpu.storage, method.read, method.write, navigation.read, time.tick, transform.read | crowds-v0.5.2 |
| [destruction](plugins/destruction/README.md) | 0.11.2 | ^0.1.0 | body.actuate, body.read, channel.write, components.read, components.write, contacts.read, gpu.channels, gpu.compute, gpu.frame, gpu.render, gpu.scene, gpu.storage, method.read, method.write, scene.query, time.tick | destruction-v0.11.2 |
| [fluids](plugins/fluids/README.md) | 0.3.3 | ^0.1.0 | body.read, channel.write, gpu.channels, gpu.compute, gpu.frame, gpu.render, gpu.scene, gpu.storage, lights.write, method.read, method.write, terrain.sample, time.tick, transform.read | fluids-v0.3.3 |
| [ocean](plugins/ocean/README.md) | 0.5.2 | ^0.1.0 | body.actuate, body.mesh, body.read, channel.write, components.read, components.write, gpu.channels, gpu.compute, gpu.frame, gpu.particles, gpu.render, gpu.scene, gpu.storage, gpu.terrain, method.read, method.write, terrain.sample, time.tick, transform.read, water.render, water.surface, weather.sample, world.seed | ocean-v0.5.2 |
| [phase](plugins/phase/README.md) | 1.2.1 | ^0.1.0 | request.read, time.tick | phase-v1.2.1 |
| [rhythm](plugins/rhythm/README.md) | 1.0.1 | ^0.1.0 | request.read, result.write | rhythm-v1.0.1 |
| [vegetation](plugins/vegetation/README.md) | 0.6.2 | ^0.1.0 | components.read, components.write, method.read, method.write, terrain.sample, time.tick, transform.read, weather.sample, world.seed | vegetation-v0.6.2 |
| [vehicles](plugins/vehicles/README.md) | 0.5.1 | ^0.1.0 | body.actuate, body.mass, body.read, components.read, components.write, method.read, method.write, scene.query, time.tick, weather.sample | vehicles-v0.5.1 |
| [vfx](plugins/vfx/README.md) | 0.12.1 | ^0.1.0 | animation.read, channel.write, config.read, gpu.channels, gpu.compute, gpu.frame, gpu.particles, gpu.render, gpu.scene, gpu.storage, lights.write, method.read, method.write, scene.query, terrain.sample, time.tick, transform.read, weather.sample | vfx-v0.12.1 |

## Atmosphere

Seeded clouds, weather regions, local wind, timed lightning and surface inputs.

SHA-256 93b5ac137fafc632244e78076cde952d64e62f146e7e9ca9e9a96467a95ece3a

[examples/use.psy](plugins/atmosphere/examples/use.psy) · [tests/cases.json](plugins/atmosphere/tests/cases.json)

## Audio

Edit WAVs, repair loops, analyze mixes, design instruments and compile adaptive scores and room acoustics.

SHA-256 3755f079da35b89fc722050f61729ff01b277cf1566514237d4e68f07d8480eb

[examples/probe.psy](plugins/audio/examples/probe.psy) · [tests/cases.json](plugins/audio/tests/cases.json)

## Capacitor bank

Charge bounded cells at a fixed tick rate. Read the aggregate through a typed method and a persistent two-word channel.

SHA-256 1a01d537db2c5502cad665acd821d683bb5851f71daad64d15e124b0119615bd

[examples/use.psy](plugins/capacitor/examples/use.psy) · [tests/cases.json](plugins/capacitor/tests/cases.json)

## Advanced Character Animation

Rig-aware contact solving, shared pose search, physical and paired motion, spoken expression and portable baking tools for fitted characters.

SHA-256 65aa4871817b91e7c707509802feb43c6c314c70248f2ac97870b02a5604851a

[examples/use.psy](plugins/character-animation/examples/use.psy) · [tests/cases.json](plugins/character-animation/tests/cases.json)

## Cloth

Live directional fabric, tearable seams, fitted garments and pressure-driven sails.

SHA-256 a7f6eefbcdb406fa464c73e637c73b1a1f3030b13f0f21fde0cda6b896cab4bb

[examples/use.psy](plugins/cloth/examples/use.psy) · [tests/cases.json](plugins/cloth/tests/cases.json)

## Crowds

Direct groups, fields, queues and flocks with inspectable collision-aware steering.

SHA-256 ebf665a2d44623ab88fa211bc5957e4e3afa9322b04f711308dce2aab8ab2db2

[examples/use.psy](plugins/crowds/examples/use.psy) · [tests/cases.json](plugins/crowds/tests/cases.json)

## Destruction

Material response, structural bonds, body handoff and debris for prepared geometry.

SHA-256 eb05d72d0c657a9a7e09aabfd5afebd4371525ef4514c0a171b017c9a72326c6

[examples/use.psy](plugins/destruction/examples/use.psy) · [tests/cases.json](plugins/destruction/tests/cases.json)

## Fluids

Local grid gas, shallow water and FLIP liquid with deterministic point, volume and visibility queries.

SHA-256 5a0dc34230f1f96c5f169d8456baa60d2cdca199a5cfcd92beef976566cd482f

[examples/use.psy](plugins/fluids/examples/use.psy) · [tests/cases.json](plugins/fluids/tests/cases.json)

## Ocean

Directional wind seas and independent swells with distributed flotation, shallow-water interaction, persistent foam, spray and WebGPU rendering.

SHA-256 074acb805eb3fa02e5bcd35909cf9442fd3e07398ee705710f681a0ee784b47b

[examples/use.psy](plugins/ocean/examples/use.psy) · [tests/cases.json](plugins/ocean/tests/cases.json)

## Tick phase

Return the zero-based tick within a repeating period. A nonpositive period disables the clock.

SHA-256 1b83a03b92de39dc39896238dc832a73e0676784fbd22c547b2529a43c84f26f

[examples/use.psy](plugins/phase/examples/use.psy) · [tests/cases.json](plugins/phase/tests/cases.json)

## Rhythm window

Test the current phase against an active window and emit the accepted tick offset.

SHA-256 1c62e9f6e41e40b7cc5540bd017b1a1ae2670c929333772585067d49a502301d

[examples/use.psy](plugins/rhythm/examples/use.psy) · [tests/cases.json](plugins/rhythm/tests/cases.json)

## Vegetation

Grow and prepare layered plants, place communities by habitat and optionally simulate canopy competition, seasonal change and regrowth.

SHA-256 3dd8a66e0fb2baef588dbcd1354023dede2d26f49e6def451633dc97eaa0a8b7

[examples/use.psy](plugins/vegetation/examples/use.psy) · [tests/cases.json](plugins/vegetation/tests/cases.json)

## Vehicles

Compose wheeled, airborne, amphibious, hover and vacuum rigs with modular force, control and telemetry components.

SHA-256 22ddd5cf4f6183fa001230f38cf92239a07a597a3faf96ca035d78ce68793a19

[examples/use.psy](plugins/vehicles/examples/use.psy) · [tests/cases.json](plugins/vehicles/tests/cases.json)

## Programmable visual effects

Editable multi-emitter systems with deterministic simulation, in-game controls and WebGPU presentation.

SHA-256 8c36441d2ec4000f5f682a96460738b22d075c2dee9f9e489b66168b4a1aafd2

[examples/probe.psy](plugins/vfx/examples/probe.psy) · [tests/cases.json](plugins/vfx/tests/cases.json)
