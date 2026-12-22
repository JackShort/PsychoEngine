# Fluids 0.4.0

New in 0.4: an optional [detailed GPU layer](DETAIL.md) for fire, smoke, liquids and mud. Add `detail` to a region, or start from the `campfire`, `blaze`, `burst` or `mud` preset. The detailed layer is only for the picture. The committed solver still answers every query. Projects that do not use it keep their digests, saves, recordings and picture, and the package needs no new permission. Its GPU memory grows from 17.6 MB to 63.8 MB for every project that installs it, and its idle passes take up to about 1 ms per frame. See the [measured cost](DETAIL.md#cost).

Author a bounded fountain, flooded room, smoke plume, lava channel or magical vortex through Psychoscript. One portable Wasm guest owns the committed fields. Nine WebGPU passes reconstruct the visible liquid and gas, and 43 more run only for detailed regions. Camera placement, quality changes and offline shutter samples leave the solver alone.

This is a game-scale approximation for small local effects. Water remains available in core. Ocean, Atmosphere, Destruction and Vehicles are optional. This package claims no global provider and submits no body forces.

## Installed authoring

The [seven installed authoring methods](cook/README.md) require authoring ABI 1. After installation, inspect `plugin.tools` and the exact package hash. Use `plugin.cook` to propose a source and plan. A reviewed `plugin.apply` can save an editable document. Each setup plan runs through the existing runtime API from project Psychoscript.

Version 0.3.3 added the MIT license and third-party notices. Version 0.3.2 targeted the core-209 SDK. It corrected the packaged fireplace film test by recording each tick through the last requested sample before seeking. The 0.3 family added `lights.write` compared with 0.2. Review it before installing. A combined gas region can explicitly opt into a [thermal light](METHODS.md#thermal-light-from-gas) driven by its heat, concentration and geometry. With no thermal setup, no light rows are published. Existing directional and local-light sampling uses `gpu.scene`. Keep legacy saves and recordings pinned to their old release. Start a new run after upgrading. The persistent layout changed between 0.3.0 and 0.3.1. Release retries now compare all original command fields, including the gate, requested volume and spill policy.

The installed budget method now reads the linked graph and channel allocations generated at build time. The field occupies 27,136 bytes, the two-light channel 128 and the two detail channels 10,752. The planners report the reserved total of 38,016 as `channelBytes`, with `fieldBytes` and `lightBytes` for the first two. The guest's `profile` and `validate` count only what is published, so they add the detail channels once a region uses them.

At a vent or a moving wall, [the pressure check](tests/projection.py) independently reconstructs flux from published 2D and 3D cells. The shader preserves separate surface depths for a falling jet and the water behind it, traces nearby reflections and carries hot cracks with the simulated flow. The [method notes](METHODS.md) give thresholds, limits and diagnostic units.

## Build a scene

Start in the source package inside the official plugin registry with a reviewed OuterEngine SDK. Set `ENGINE_HOME` to the SDK folder, `ENGINE` to its launcher and `PIN` to the reviewed SHA-256 of `sdk.json`. The verification scripts use isolated project sessions and original procedural geometry. They need the SDK's existing Rust, Python, Node and browser tools. No external assets or downloads are involved.

```sh
python3 -B incandescence.py --check
python3 -B build.py --types
python3 -B ../../tools/cookguest.py . --sdk "$ENGINE_HOME" --test --attach
python3 -B tests/check.py /tmp/fluids-checks.json
python3 -B tests/thermal.py /tmp/thermal.json
python3 -B tests/planner.py /tmp/planner.json
python3 -B tests/hearth.py /tmp/hearth --browser
python3 -B tests/showcase.py /tmp/jet fountain --browser
python3 -B tests/cache.py /tmp/jet --tick 108
python3 -B tests/inspect_fields.py /tmp/jet
```

Choose a new output folder. Open the exported player in `blank/dist/web` through an HTTP server. The **C** key switches camera, **F** changes the flow or wind, and **Escape** opens the platform menu. The project keeps its own controls, interface, assets, trigger policy and camera in [examples](examples). The same guest supports all nine templates.

| Name | Scripted experiment |
| --- | --- |
| fountain | Run a 20 L/s jet for 600 ticks, then wait for a delayed return. |
| flood | Fill 20 m² at 1 m³/s, acknowledge shutoff, then drain past one observer. |
| fire | Move a physical panel, reverse the draft and measure extinction as the source cools. |
| volcano | Compare fronts on a 27% slope and relight the vent plume independently. |
| vortex | Reverse one angular acceleration field across a planar gas and planar FLIP layer. |
| campfire | Light a detailed fire that brightens its clearing at night. |
| blaze | Burn a building with detailed flames and smoke that shades the street. |
| burst | Break a water pipe and fill a trench around a crate. |
| mud | Let thick mud slide past two rocks and pile up. |

[Light probe](examples/light.psy) reports the current and previous positions of a 1,600 K source and checks its removal. The [fireplace run](tests/hearth.py) enables a gas-driven source, removes both fixed lamps and compares the same committed frame with the light list suppressed. The test exercises cooling, interpolation, replay and film samples.

## Public interfaces

Run [examples/use.psy](examples/use.psy) with `script.run` after installing through the normal package manager. The script makes a direct `plugin.run` probe. [METHODS.md](METHODS.md) explains units, field codes, limitations, charge estimates, replay and the presentation layout. [fluids.d.ts](fluids.d.ts) contains generated method declarations for the installed version.

Start a project by editing [templates](templates) and running [prepare.psy](templates/prepare.psy) with `recipe`, `materials`, optional `entities`, `providers`, `graphics` and `active` as input. The return value gives `ok`, `issues`, `ids`, `calls`, `allocation` and a plan identifier. Inspect `issues` before publishing. This preliminary check estimates costs. The SDK validates combined installation, grants, schemas and linked passes. The guest revalidates commands before mutating a region. Keep the same installation pinned when replaying a recording.

## Reproduce the checks

```sh
python3 -B tests/verify.py /tmp/fluids-release --stage native
python3 -B tests/verify.py /tmp/fluids-release --stage browser
```

The optional Atmosphere compatibility check uses the reviewed package beside Fluids. Run `python3 -B tests/weather.py /tmp/fluids-weather.json`. The [catchment project](examples/catchment.game.psy) passes committed gusts to a local gas solver and diverts one second of rainfall from a 900 m² catchment into a tank. The project defines full scale as 80 mm per hour. With rain at 75%, the measured admission must be 15 litres. Without diversion, wind and rain must leave the tank dry.

The native stage includes an exported Wasm trace for each scene. The separate compatibility fixture expects the reviewed Ocean package beside Fluids. The browser stage serves only local games, creates both quality profiles and renders two film previews on the same sealed game. `MEASURE` controls measured frames per scene and profile after warm-up. Missing timestamps are reported with sample counts. Use [tests/handoff.py](tests/handoff.py) for an Ocean motion comparison and [examples/gate.psy](examples/gate.psy) to connect an installed Destruction event. The standalone numerical gate test supplies an explicit recorded event.

The four detailed scenes get further checks. [tests/detail.mjs](tests/detail.mjs) steps both profiles and compares GPU storage after a pause, a camera cut, a replay, a restore and skipped ticks. It also compares the detailed shape with the committed one. [tests/film.py](tests/film.py) renders the same film frames twice and in another order. [tests/recover.mjs](tests/recover.mjs) loses the device. [tests/planner.py](tests/planner.py) checks both planners against the guest.

```sh
python3 -B tests/showcase.py /tmp/campfire campfire --browser
node tests/detail.mjs /tmp/campfire
node tests/detail.mjs /tmp/campfire compact
python3 -B tests/film.py /tmp/campfire
TICK=180 DETAIL=1 node tests/recover.mjs /tmp/campfire
```

Each run keeps project receipts, volume and source readings, public field packets, interactive slices, matched captures and diagnostics. The vortex adds a spatial cache, one-shot RGBA atlas, layout and timed contact sheets. The fountain adds explicit graphics recreation from a save after real device loss. The final report joins these observations by build, guest and tick. A package build on its own supplies no browser qualification.
