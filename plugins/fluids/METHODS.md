# Fluids public contract

## Project units and lifetime

Use metres, seconds, one-based committed ticks at 60 Hz, world XYZ with +Y up and yaw quaternions in XYZW order. Velocities are m/s. Regions carry their contents when moved and keep world gravity. `move` also reports the translational frame velocity over that tick. Terrain regions are fixed. `center` on a target-bound input is a local offset. Without a target it is a world point.

`fluids.compile` maps the names in a recipe to nonzero 24-bit IDs, rejects collisions and orders the commands. Keep the numeric IDs with saves. `f.plugin("fluids")` has queries on the input snapshot and queued commands. Send commands through `call` with a unique key per tick. The result arrives in `f.result(key)` on the next tick. See [use.venom](examples/use.venom) for a request and its answer. Script time `t` normally reads committed tick `t-1`. Query `tick` and `age` identify the actual solver sample when updating less frequently.

```venom
@derive(std.Json)
pub struct State { pub requested: u32 = 0u32, pub closed: bool = false, pub error: u32 = 0u32 }

@derive(std.Json)
struct Probe { r#region: u32, point: [f32; 3] }
@derive(std.Json)
struct Sample { available: u32, depthM: f32 }
@derive(std.Json)
struct Flow { r#region: u32, source: u32, flowM3s: f32 }
@derive(std.Json)
struct Pick { r#region: u32, source: u32 }
@derive(std.Json)
struct Source { flowM3s: f32 }
@derive(std.Json)
struct Receipt { accepted: bool, code: u32 }

pub fn step(mut s: State, mut f: pe.Frame) {
    let water = f.plugin("fluids")
    if water.query<Probe, Sample>(mut f, "sample", Probe { r#region: 1u32, point: [0.0f32, 0.2f32, 0.0f32] }) is .Some(p) {
        if p.available & 4u32 != 0u32 && p.depthM >= 0.5f32 && s.requested == 0u32 {
            water.call(mut f, "close", "setFlow", Flow { r#region: 1u32, source: 1u32, flowM3s: 0.0f32 })
            s.requested = f.tick
        }
    }
    if f.result<Receipt>("close") is .Some(ack) {
        if !ack.accepted { s.error = ack.code }
        if water.query<Pick, Source>(mut f, "inspect", Pick { r#region: 1u32, source: 1u32 }) is .Some(now) {
            s.closed = ack.accepted && now.flowM3s == 0.0f32
        }
    }
}
```

This example assumes an existing region and source. Define them before using the sensor. Register up to two regions with `create` after a `validate` dry run. Bounds, solver, interval, resolution, seed, required channels, material ID, returned-liquid policy and particle capacity are allocation choices. Recreate the project run to change allocation. `material` updates the physical and optical response in place. Named source, field, observer and collider commands replace a complete input by stable ID. Use `remove:true` to delete. Preserve the original ID when replacing an emitter with a drain. Use `setFlow` for a rate-only edit.

| Solver | Projection | Representation |
| --- | --- | --- |
| 1 gas2d | XY with one Z cell | Advected density, heat and XY velocity. Bounded depth in metres gives a view-dependent optical path. |
| 2 gas3d | XYZ | Buoyant gas, pressure projection, vorticity confinement, paired scalar flux, cooling and dissipation. |
| 3 shallow | XZ with one Y cell | Conservative edge transfers, depth, flow and one surface above a planar, sloped or sampled terrain bed. |
| 4 flip2d | XY with one Z cell | Particle and grid transfer, projected velocities and motion constrained to mid-depth. |
| 5 flip3d | XYZ | Trilinear particle deposition, grid projection, velocity deltas, bounded splitting and collisions. |

Gas velocity uses semi-Lagrangian backtracing. Tracer exchanges use upwind flux and limited diffusion. Gas uses the face projection below. FLIP uses damped Jacobi sweeps. Sparse free-surface FLIP pressure support tapers with the occupied fraction. Particle updates blend 1–6% grid velocity for damping. A split creates at most one extra particle per region update and conserves volume and momentum. A delayed reservoir keeps one slot per source tick. Its scalar pool height supports immersion but has no local current. The return delay assumes complete capture in a closed basin. Use explicit drains and free particles for spill-sensitive projects.

Mode 1 is visual. It can run the coarse simulation or receive validated visual cache frames. Mode 2 supplies gameplay only. Mode 3 supplies both. An unavailable query returns explicit flags. The solver never reads a GPU result. State includes all grids, particles, input schedules, stable field ordering, seed, counters, contacts and receipts. Source jitter hashes seed and committed tick. The presentation is reconstructed directly from the latest committed packet, including after gaps, saves and camera changes.

### Gas pressure and diagnostics

Interior normal flux uses the mean of the two adjacent velocity components. Closed walls impose zero normal velocity, moving solids prescribe their face velocity and open boundaries extrapolate the adjacent gas velocity. For a cell, the signed sum of these face speeds divided by the matching spacings is its divergence in s⁻¹. The six-neighbour operator D and its transpose share one sparse row representation. Pressure increments update velocity by Dᵀ Δp. All rows read the previous velocity before any correction, avoiding a sweep bias. The diagonal is the squared free-velocity weight sum. Every iteration uses gain 0.84 and momentum 0.30, reset at each substep. Tracer exchange uses the same interior face speeds.

For gas, `profile.divergence` reports the greatest absolute cell divergence before projection. `profile.residual` measures that quantity again **after** the last iteration and speed clipping, in s⁻¹. A trapped moving boundary, an under-resolved grid, too few iterations or clipped speed can leave a nonzero defect. A cell with only prescribed faces has no free coefficient and its imbalance remains visible. For FLIP, residual retains its original weighted pressure-equation meaning. The potential in the gas cell pressure channel is kinematic and integrated over the substep. It is distinct from shallow hydrostatic pressure in Pa.

## Inputs and ownership

* `material` uses liquid mass density in kg/m³, kinematic viscosity in m²/s, damping rates per second, dimensionless concentration and heat in [0, 1], inverse-metre optical coefficients, linear RGB tint and material response. Heat drives buoyancy and emission. It has no atmospheric temperature calibration. Viscosity is a grid-scale damping approximation. The library provides water, mud, oil, slime, lava, ink, molten metal, smoke, fire, steam, dust, mist and magical vapour. Edit coefficients freely within the generated bounds.
* `emitter` and `drain` use nonnegative m³/s. Shape codes 1–4 mean point, box, horizontal footprint and point on a moving socket. The velocity vector gives direction and speed. `start` and `end` are inclusive absolute ticks, with zero end unbounded. `rampTicks`, `pulseTicks`, `duty` and `seed` control activation. A delayed supply uses `supply:1`, one emitter and a reservoir funded at creation. A drain removes at most the locally available quantity. Gas flow sets the injected volume and concentration sets its normalized tracer content.
* `collider` accepts a box, a sphere whose radius is `half[0]`, or a bound stage body with a box or sphere shape. Use prepared primitive proxies for complex meshes. Author the frame of an opening with several proxies. Each simulated axis needs at least one occupied cell of thickness. Centers are sampled per cell, so subcell leaks need a coarser proxy or finer grid. A shallow obstacle blocks the intersected column. Water moves to open cells and lapping faces acquire the boundary velocity. Removing or moving a body never adds a second reaction force.
* `field` uses an ellipsoid, normalized axis, world center, half extents, priority, operation, strength and falloff. IDs break ascending priority ties. Operation 1 adds, 2 replaces. Kinds 1–9 give velocity relaxation, radial acceleration, finite swirl, seeded turbulence, vector acceleration, drag, heat, density and custom angular acceleration. Scalars use units per second. An active ellipsoid with normalized squared radius `r2<1` contributes weight `(1-r2)/(1+falloff*r2)`. The single custom operation uses `cross(axis,point-center)*strength*weight` in m/s². Both the Rust solver and [field.wgsl](shaders/field.wgsl) implement it. Extend this source pair with matching tests for another specialized operation.
* `boundary` takes the sampled height and velocity or wind plus `stamp` from the original provider. Codes 0–4 indicate disabled, project wind, Atmosphere wind, core water and Ocean. Face indices 0–5 follow −X, +X, −Y, +Y, −Z, +Z. The corresponding bits in `openFaces` enable outflow. A connected shallow edge pins height and blends sampled current over one cell. The 2D gameplay patch leaves the surface and flotation with Ocean. The host script samples an explicit point per edge. Water rendering remains local only where the game allocates a distinct visible surface. Convert rainfall to an emitter only by project policy.
* `release` atomically removes a named box or sphere and debits and credits matching full-rate shallow regions. A nonzero event ID and source tick are mandatory. Volume zero requests all available material. A constrained destination leaves excess at the source unless `spill` is enabled. `transfer` returns a receipt. Reapplying the same event acknowledges the original receipt and increments only its duplicate count. The source, destination, stamp, gate, requested volume at f32 precision and spill setting must all match. Reusing an ID with a changed field returns code 8 with the event ID in `limit` and leaves the receipt and both ledgers unchanged. The receipt includes `gate`, `requested` in cubic metres and `spillAllowed`. These record the original request before clipping to available water and capacity.

The committed gas model has no chemistry, and there is no committed molecular, multiphase, non-Newtonian or surface-tension solver. A game that needs these must bring its own rules. The [detailed layer](DETAIL.md) approximates burning, yield stress and cohesion for the picture only. Visibility integrates only the density of this plugin. Other fog and cloud effects remain independently owned.

* `detail` turns on the presentation-only GPU simulation of one `gas3d`, `shallow` or `flip3d` region, and `nozzle` gives one emitter a finer opening there. `detailInfo` returns its grid, cell size, particles and liquid capacity in both profiles. See [DETAIL.md](DETAIL.md) for settings, limits, cost and sources. No query, contact, light or force reads the detailed state, and `sample` gives the same answer with or without it.

## Samples, diagnostics and cost

`sample` and the four-point `sampleBatch` return world readings. Check `found`, `inside`, `available`, `solid`, `wet`, `clipped`, `tick` and `age` before using a value. Read `inspect` for center, rotation, dimensions, source rates, provider and stamp. The default availability mask reserves bit values 1, 2, 4, 8, 16, 32 and 64 for point presence, flow, surface and depth, concentration, heat, occupancy and immersion. A delayed pool adds depth and removes flow at submerged points. Solids supply only the presence bit. Queries outside a bounded volume have no sample. A dry supported point remains distinguishable from an unavailable observation.

* `volume` returns initial, external admissions and removals, requested and overflow volumes, boundary transfers, escaped volume, numerical loss and contained quantity. Delayed circulation also exposes reservoir, emitted, returned and in-transit volumes. Use `inspect` on an ID for individual counters. `flux` integrates normal flow using 16 section samples and reports area and rate. `watch` and `contact` sample a 3 × 3 × 3 box lattice with separate enter and exit thresholds. Displacement and wetted area are estimates from the immersed fraction. Each crossing gets an event ID and committed tick.
* `visibility` integrates extinction with 1–32 midpoint samples. `fieldAt` gives acceleration at zero input velocity, heating and density source. Set an optional `id` to isolate an operation. `slice` reads up to sixteen local cells or parcels starting at an absolute offset. Follow `more` and `next`. Cell rows give velocity and scalar, then heat, pressure, bed and solid index. Particle rows give position and m³, then velocity and age in ticks. Pressure is hydrostatic Pa for shallow water and a kinematic projection potential in grid solves.
* `profile` exposes pressure residual, divergence estimate, active and solid cells, occupied parcels, rejections, reseeds, clipped speeds, saturation, missing targets, work and memory. `inspect` reports a cached source tick separately. The contact sensor and normal grid sampling resolve at cell scale, with positional uncertainty on the order of a cell diagonal. They cannot locate the boundary of a subcell droplet accurately. Planar solvers use fixed project planes and a declared thickness.
* A result with `accepted:false` includes a numeric `code`, the FNV-1a key of the field and an applicable `limit`. Codes 2–8 identify invalid input, a missing ID or resource, capacity, incompatible support, too few substeps, excessive combined work and ID conflict. The engine refuses a malformed call before it reaches the plugin.

The fixed persistent state is 40,960 bytes. The channels reserve 38,016 bytes in total: 27,136 for the field, 128 for thermal lights, 2,560 for `detail` and 8,192 for `ground`. The last two stay empty until a region uses `detail`. There are at most 320 cells, 96 parcels, four sources and drains together, four fields, four obstacles and four sensors per layer, subject to the work estimate. The maximum simulated speed and smallest active-axis spacing set the number of substeps at a Courant ratio of 0.8 or lower. Each layer reserves 88,000 work units plus the substep count times its per-cell estimate and 8,300 per particle slot. Solver bases in code order are 15,600, 18,600, 12,600, 12,200 and 14,100. Each pressure iteration adds 900 per cell outside shallow water. The combined admission threshold is 3,520,000 work units.

## Thermal light from gas

Lighting is optional per region and off by default. The plugin publishes at most two lights, one per combined gas layer. Use the same setup argument names in a project recipe under `regions[i].radiator`, with an explicit boolean `enabled`. `fluids.compile` supplies the region ID. A game script can also issue `radiator` after `create` and inspect the last completed tick through `radiation`.

```venom
@derive(std.Json)
pub struct State { pub flux: f32 = 0.0f32 }

@derive(std.Json)
struct Radiator {
    r#region: u32, enabled: bool, ambientK: f32, fullHeatK: f32
    areaPerM3: f32, emissivity: f32, cutoffLux: f32
    maxRadius: f32, scattering: f32, priority: i32
}
@derive(std.Json)
struct Region { r#region: u32 }
@derive(std.Json)
struct Light { lumens: f32 }

pub fn step(mut s: State, mut f: pe.Frame) {
    let gas = f.plugin("fluids")
    if f.tick == 2u32 {
        gas.call(mut f, "heat", "radiator", Radiator {
            r#region: 1u32, enabled: true, ambientK: 300.0f32, fullHeatK: 2110.0f32
            areaPerM3: 0.0032f32, emissivity: 0.75f32, cutoffLux: 1.2f32
            maxRadius: 5.5f32, scattering: 0.3f32, priority: 11i32
        })
    }
    if f.tick > 2u32 {
        if gas.query<Region, Light>(mut f, "radiation", Region { r#region: 1u32 }) is .Some(light) { s.flux = light.lumens }
    }
}
```

An acknowledged command replaces the full configuration. Use `enabled: false` to extinguish the light. For combined gas, a source may continue glowing as the simulated field cools after inflow closes. Disable any authored light that represents the same source. The fireplace example drops both static lamps when thermal emission is enabled.

| Control | Default | Bounds and meaning |
| --- | ---: | --- |
| `ambientK` | 293.15 | 150–500 K at zero normalized heat |
| `fullHeatK` | 2,100 | 600–3,200 K at unit heat |
| `areaPerM3` | 0.01 | 0–100 m² of exposed emitting surface per m³ of gas at unit concentration |
| `emissivity` | 0.75 | Fraction from 0 to 1 applied to exposed area |
| `cutoffLux` | 1 | 0.01–500 lx at the nominal falloff radius |
| `maxRadius` | 12 | Maximum range in metres, from 0.1 to 100 |
| `scattering` | 0.35 | 0–4 for host fog and volumes |
| `priority` | 5 | Integer 0–65,535 for shared scene admission |

For each non-solid cell, the solver linearly maps normalized heat to temperature T. Effective radiating area A equals cell volume × saturated concentration × areaPerM3 × emissivity. A planar region uses its declared extrusion thickness. Net radiant power sums σA(T⁴ − ambientK⁴). Above the 600 K visible cutoff, it integrates a grey body's spectral exitance against an analytic observer. It combines cell tristimulus values before converting to linear RGB, clipping the gamut and normalizing peak tint. The Y component sets unattenuated luminous flux. Position is the luminous-flux centroid in world space. The radius uses the greater of current and previous lumens and the isotropic inverse-square estimate, clamped between 0.1 m and maxRadius.

The [table generator](incandescence.py) uses [SI defining constants](https://www.nist.gov/si-redefinition/definitions-si-base-units), [Planck radiation](https://nvlpubs.nist.gov/nistpubs/Legacy/TN/nbstechnicalnote910-8.pdf#page=16), the [Wyman, Sloan and Shirley observer fit](https://jcgt.org/published/0002/02/01/) and the [linear sRGB conversion](https://www.w3.org/TR/css-color-4/#color-conversion-code). Interpolation uses a 5 K grid and 2 nm midpoint quadrature from 360 to 830 nm. The fit is approximate.

`radiation` returns whether the light is published, raw and bounded lumens, watts, effective area, peak temperature, contributing cells, ID, tint, current and previous positions and lumen values, range, priority, scattering and tick. The active ID equals the numeric region ID. It omits rows below 0.01 lm and flags `limited` above 200,000 lm. A centroid outside ±10,000 m sets `outOfBounds` and suppresses publication. A newly lit identity starts from zero lumens at its current location. Unlit entries are removed by replacement, including a zero-byte clear when the last source goes dark. A moving region updates the world centroid every tick even if cell transport waits for its next interval. A command on liquid, visual-only or gameplay-only layers returns rejection code 5.

Publication and admission are distinct. The live renderer's `pluginLights` reports global and tile admission, overrides and drops. The host interpolates only the current publication tick. Direct light can be blocked by scene geometry. This approximation places one source per volume, so a centroid can fall inside an occluder or between disjoint flames. Unresolved gas self-absorption, combustion chemistry and spectral scattering are outside the model. Heating and cooling remain controlled by the game and gas solver. Light estimation never subtracts energy from the field. The existing artistic material emission controls visible gas. A cached visual-only replay cannot create new light rows.

## WebGPU, inspection and caches

The full graph reserves 63,842,624 bytes including its uniform, 28,443,658 compute invocations and 793,377 vertices. Without the detailed layer's part, these are 17,592,896 bytes, 20,545,544 invocations and 6,927 vertices. Screen copies are extra. The worst case includes both layers. The rest of this section describes the reconstruction of the committed fields. Both layers use a 64³ presentation atlas per region. Compact integrates 32 segments at 256 × 144. Standard and offline integrate 64 segments at 512 × 288. Parallel integration evaluates all scheduled segments, with zero opacity-based early exits. A skipped or fully occluded ray has zero segments. A voxelized solar transmittance field provides self-shadow. The opaque HDR input already includes atmospheric composition. A surface uses Fresnel reflection, sky and sun lighting, depth, absorption and screen-space refraction. Reconstructed droplets are visible only and never enter a ledger. History is rebuilt from the current packet on every observed tick, so loss, seeks and extra cameras require no GPU catch-up.

The graph reads the current directional shadows, local emitter list and available scene occlusion. The liquid interface receives the directional term during resolution. A separate additive pass evaluates up to eight local lights on each exposed liquid hit and at the opacity-weighted center of visible gas. Droplets use the same lighting sources. Very thin jet silhouettes can be only partially covered. The existing per-layer depth ordering approximates intersecting media.

For gas, each ray retains total scattering weight, light attenuation and the first two depth moments. Two samples along the ray approximate scene shadowing. Local scattering uses the midpoint density along the incoming in-volume segment. The phase term replaces a surface cosine. Fire and lava retain their own emission in shadow. These are single-scattering approximations. Proxy visibility can be an upper bound when traversal reaches its limit of 128 nodes. The camera-specific atlas and flipbooks retain the primary-light preview without the final local additive pass.

The liquid resolve reconstructs perspective-correct hit distance and optical path at the display pixel. Near and far taps are grouped by depth so a jet can cross a pool. Reflected rays test up to ten points against the opaque HDR image with two bounded intersection refinements. Screen edges and unsupported depths fade to the environment. The extra per-pixel work depends on visible coverage. It is outside the declared compute-invocation total. A finite spatial atlas can still soften a narrow jet or silhouette. Emissive liquids use two overlapping phases of advection from the committed velocity field. Cold and hot gas draw on the same density and normalized heat. The luminous reaction sheet is a visual approximation. No simulation sample is inferred from a rendered pixel.

The read-only `flow` buffer aliases the `field` publication. Each layer occupies 848 little-endian vec4f rows. Rows 0–15 are the header. Row zero stores ID, solver, mode and publication tick. Rows 1–4 give center and material, size and seed, resolution and capacity, then XYZW quaternion. Rows 5–7 hold optical controls. Row 8 gives pool depth, occupied parcels, return delay and solver tick. Row 9 gives wind and stamp. Rows 10–12 describe the custom field. Row 13 gives frame velocity and solid count. Row 14 records the strongest bed impact. Starting at row 16, each local cell uses two rows in `x + nx*(y + ny*z)` order. Parcels start at row 656. Local coordinates begin at the minimum corner.

`diagnostics` gives four probes per layer with four rows each. They contain world position and solver tick, custom acceleration and region ID, reconstructed field sample, then coarse scalar, heat, elapsed ticks and renderer flags. Gas samples return concentration, heat, sun visibility and solid coverage. Liquid samples return signed surface distance, foam, speed or splat density and depth. `ranges` gives front distance, scene distance, segment count and integrated gas optical depth or liquid path. `radiance` stores scene-linear premultiplied RGB and opacity. Each 2D layer starts at Y = 288 times its slot.

`cacheFrame` switches a visual layer to playback of a held frame. Frames can be selected in any order, and the normal renderer draws them from any camera and light. Gameplay and combined regions reject the command. A cache is a project asset. Make it again when its source, seed, scene or solver changes.
