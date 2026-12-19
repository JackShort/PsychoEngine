# Point lights from simulation extensions

A simulation guest can light the world without creating an actor for each source. It owns one list. The engine resolves that list alongside authored lights before shading, indirect lighting, fog, offline sampling and [GPU scene queries](extension-gpu.md#read-scene-lighting). No GPU pass is required. A renderer that only needs to **read** lights can request `gpu.scene` and omit this interface.

## Declare and publish

Discover the wire contract with `plugin.inspect` under `host.simulation.lights`. Request the `rust` or `c` SDK for the shared `PointLight` or `PsyPointLight` layout. Allocate exactly 64 bytes per potential source. Explicitly grant `lights.write` in addition to channel access. Here's the manifest for the example below.

```json
{
  "version": "1.0.0", "abi": 2, "profile": "simulation-v2",
  "targets": ["headless", "web"],
  "imports": ["psy_v2.frame", "psy_v2.publish"],
  "capabilities": ["time.tick", "channel.write", "lights.write"],
  "limits": {"memoryPages": 4, "fuel": 80000, "hostCalls": 8, "outputs": 4},
  "simulation": {
    "systems": ["postPhysics"],
    "channels": {"lamps": {"maxBytes": 1024}},
    "lights": {"version": 1, "channel": "lamps", "capacity": 16}
  }
}
```

This guest moves one source at tick 1, holds the result at tick 2 and removes it at tick 3. It deliberately overfills a tile at tick 4. Tick 5 replaces the entire list with a blue light. Compile a second copy with `--cfg secondary` to test competition between packages.

```rust
#![no_std]
#[path = "sdk/mod.rs"]
mod psy;
use psy::{PointLight, key, publish};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

#[unsafe(no_mangle)]
pub extern "C" fn step(_: u32) -> i32 {
    const LAMPS: u32 = key("lamps");
    let light = PointLight {
        id: 104, priority: 10, scattering: 0.3, reserved: 0,
        position: [0., 1.5, 1.], radius: 6.,
        previous: [0., 1.5, 1.], previous_lumens: 1200.,
        color: [1., 0.17, 0.05], lumens: 1200.,
    };
    match psy::frame().tick {
        1 if !cfg!(secondary) => publish(LAMPS, &[PointLight {
            previous: [-0.75, 1.5, 1.], position: [0.75, 1.5, 1.],
            previous_lumens: 600., lumens: 1800., ..light
        }]),
        3 => publish::<PointLight>(LAMPS, &[]),
        4 if cfg!(secondary) => publish(LAMPS, &[
            PointLight { id: 9, priority: 80, ..light },
            PointLight { id: 1, priority: 0, ..light },
        ]),
        4 => {
            let mut rows = [light; 16];
            for (i, row) in rows.iter_mut().enumerate() {
                row.id = 16 - i as u32;
                row.priority = 0;
            }
            publish(LAMPS, &rows);
        }
        5 if !cfg!(secondary) => publish(LAMPS, &[PointLight {
            color: [0.04, 0.25, 1.], ..light
        }]),
        5 => publish::<PointLight>(LAMPS, &[]),
        _ => {}
    }
    0
}
```

## Publication and budgets

Publish complete 64-byte little-endian rows with `psy_v2.publish`. The order in `PointLight` is the binary layout. All values must be finite. Check the [simulation API](simulation-extensions.md) for hook, fuel and state limits.

| Words | Meaning | Allowed values |
|---|---|---|
| 0–1 | Local ID, priority | Two unsigned 32-bit integers. The ID must be nonzero and unique within that owner's current list. Higher priority goes first. |
| 2–3 | Scattering, reserved | Float 0–4, followed by unsigned integer zero |
| 4–7 | Current XYZ and radius | Each coordinate in −10,000…10,000 m, radius 0.1…100 m |
| 8–11 | Previous XYZ and lumens | Same position bounds, 0…200,000 lm |
| 12–15 | Current linear RGB and lumens | Color channels 0…1, 0…200,000 lm |

- The declaration sets `capacity` from 1 to 16. The named channel must have exactly `capacity × 64` bytes of space. Use a different channel for an atmosphere field. The runtime rejects a truncated, duplicated or invalid row before the tick can commit.
- Each successful publication replaces all rows for its owner. Send zero bytes to clear. Without a new publication, the last list holds its current values. The committed bytes and tick are part of saves and replays. The host interpolates position and lumens for the publication tick only. Initialize previous values deliberately for new identities.
- Scene light indices remain fixed, followed by additional film lights. Up to 16 guest sources share the remaining space within 256 global entries. Priority ties use ascending plugin ID and local light ID. Black or zero-power rows consume no slot. Diagnostic camera `lights` overrides, including an empty list, suppress these additions.
- A [light cluster](lighting-depth.md#light-clusters) cell takes at most 32 sources, or 16 in the compact profile. Point emitters use the same intensity conversion, proxy visibility and GI update path as built-in point lights. They have no private shadow-map allocation. Changes on one tile can displace another light there. The current implementation supports the spatial WebGPU renderer. Planar games have no 3D light field.

## Inspect and repeat

Inspect `lights` or `renderer` on a [live attachment](live.md). `pluginLights.sources` identifies each publisher and its last committed tick. `published` includes every row, `admitted` counts global entries and `tiled` counts sources in at least one cluster cell. A row can report `override`, `unlit`, `capacity`, `tileLimit`, `partial` or `admitted`. The cell counts describe light assignment. Visibility at a particular surface also depends on occlusion and distance. Use the pair `plugin` and `lightId` for stable identity. The index describes just this presentation.

[The producer test](../tests/lamp_publish.py) compiles the exact Rust example, hands two independently granted modules to Psychoscript and exports the resulting game. [The browser check](../tests/lamp_publish.mjs) compares actual HDR pixels, probe sums, admission, tick interpolation, play and offline replay.

```sh
python3 -B tests/lamp_publish.py target/point-proof --engine target/release/engine
node tests/lamp_publish.mjs target/point-proof
```
