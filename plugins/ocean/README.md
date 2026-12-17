# Ocean 0.5.2

This packaging update adds the MIT license and third-party notices. The executable modules are unchanged from 0.5.1.

Ocean is a portable OuterEngine plugin for directional seas, distributed hull loads and a shallow coast. It uses a Rust simulation-v2 guest and WebGPU compute, particle, surface and post passes. A game controls it through ordinary water queries, Psychoscript methods and typed components. No engine source or custom player is required.

The package uses metres, kilograms, seconds and a Y-up world. A horizontal pair means X and Z. Directions describe where the water travels. Control input and gameplay policy belong to the project.

## Installed authoring

Ocean offers [seven authoring methods](cook/README.md) on hosts supporting authoring ABI 1. After installation, inspect `plugin.tools` and the exact package hash. Use `plugin.cook` to propose a source and plan. A reviewed `plugin.apply` can save an editable document. Each setup plan runs through the existing runtime API from project Psychoscript.

## Compatibility

Version 0.5.1 adds the required `gpu.scene` grant to the isolated spray diagnostic. It reads the scene lighting used by the existing spray shader. The installed Ocean runtime, shaders, authoring tools, permissions and state layout are unchanged from 0.5.0.

This package targets core-204 and later compatible public SDKs. The grants match 0.4.0. The guest uses `body.mesh` for bound colliders, including optional compound ranges. Mapped and proxy shadows and local lighting use `gpu.scene`.

**Start a new run on upgrade.** Keep existing saves and recordings pinned to their original build, package lock and permissions. Version 0.5.0 added compound clipping and the optional PieceParts component. The committed state remains 4,096 bytes. Peak import and output limits are 1,280 calls and 512 outputs. Fuel remains bounded at 2,900,000 before physics and 20,000 afterward.

Use [ocean.d.ts](ocean.d.ts) with the base declarations from `sdk.types`. The package file comes from `plugin.inspect` with `id` set to `ocean` and `sdk` set to `typescript`. Run `python3 -B build.py --check-types` to compare or `python3 -B build.py --types` to regenerate. The SDK uses the Quat alias for four-lane vectors as well as rotations. Normalize only the orientation fields.

## First run

1. Review the package hash and capabilities returned by `plugin.package.inspect`. Install into a project with the reviewed permissions. Ocean requires both `water.surface` and `water.render`. The runtime rejects conflicting providers.
2. Use the [short probe](examples/use.psy) with `script.run`. It samples a committed surface without authoring a mesh. Run the integration checks from the plugin repository to export a coast, a vessel or a comparison with stock water.
3. Set `game.play.sdk.version` to 1. Configure one sea from the world script. Read the previous committed tick to make gameplay decisions. A successful command applies in the next simulation phase. Check its receipt in `f.results`.

```js
function step(f) {
  const sea = f.extension("ocean").methods
  if (f.tick === 1) {
    sea.configure("weather", {
      level:0, wind:[-9,2], weather:0.4, fetch:120000, current:[-.32,.23],
      swellA:[-1,.34,1.11,36], swellB:[-.66,-.82,.37,21],
      seed:11, sources:511, foamLife:1
    })
  }
  if (f.results.weather && !f.results.weather.accepted) {
    throw Error("Ocean rejected its initial conditions")
  }
  const point = [4,1,3]
  const sample = f.scene([{type:"water",point}])[0]
  return {state:{surfaceY:sample ? sample.height : null, tick:f.tick}}
}
return {step}
```
The provider answers the core buoyancy sensor and `water.query` on a run. Direct `surface` and `sample` queries expose the guest's own answer. A dry sample falls back to built-in query logic through the provider slot. A project using a separate lake under a dry region must deliberately author its lake visuals because `water.render` replaces the entire stock water draw. To restore the full built-in path, remove the authored extension components and scripts, then uninstall the package. See the controlled removal test below.

## Control reference

Use the `methods` object on `f.extension("ocean")`. Commands take a unique result key and a parameter object. Queries take the parameter object only. Discover exact bounds and grants with `plugin.inspect`.

| Method | Input and return |
| --- | --- |
| `configure` | Set `level` in m, `wind` and `current` in m/s, `weather` mix from 0 to 1, `fetch` in m, two independent swells, integer `seed`, `sources` bit mask and `foamLife` multiplier. A swell is `[x,z,amplitude,wavelength]`. Its direction is normalized. Use zero amplitude to turn one off. The wavelength range is 4 to 192 m, with spectral lattice rounding. |
| `status` | Read the committed tick, level, wind, current, fetch, swell trains, seed, source mask, counts of hulls, rocks and recent impulses, and rain. |
| `surface` | Pass `{point:[x,y,z]}`. Returns surface height, unit upward normal, water velocity in world space, a breaking proxy `foam` and `wet`. |
| `sample` | Same input and outputs, plus time in seconds, depth below the surface and water-column depth. |
| `ripple` | `{point:[x,z],radius:0.6,amplitude:0.35}` creates a signed, finite pressure perturbation. Eight recent impulses can coexist. A full queue returns `accepted:false`. Check delivery before retrying. |
| `sources` | `{enabled:511}` enables all emitters. Clearing an emitter preserves existing history until it decays. |
| `airflow` | Optional sampled forcing. Submit `{enabled:true,mean:[x,y,z],gust:[x,y,z],sourceTick:t,responseTicks:29,rain:0.4}`. Only horizontal mean changes spectral forcing. Vertical and gust lanes stay visible for inspection. Optional rain overrides engine rain. Omit it to use the engine value. A newer accepted sample supersedes an older one. Future and superseded active samples fail without changing state. Use `enabled:false` to restore project weather. |
| `flow` | Read the source and receipt tick, input mean and gust, requested and applied vector, clipping, response and rain ownership. The response is a fixed-tick first-order filter with gain `1/(1+responseTicks)`. |

With ordinary weather coupling, 0 uses the authored wind and 1 uses the local weather volume plus five metres per second per wind control unit along the authored bearing. Effective speed is limited to 50 m/s. The optional sampled lane is useful for Atmosphere and ships no dependency on it.

| Bit value | Source |
| --- | --- |
| 1 | Open-water whitecaps |
| 2 | Hydraulic breaking and swash foam |
| 4 | Vessel pressure and wash |
| 8 | Interactive ripples |
| 16 | Crest spray |
| 32 | Rock spray |
| 64 | Bow spray |
| 128 | Stern spray |
| 256 | Terrain bathymetry and near-field rock caps. Clearing this selects a deep-water interaction control. |

## Author a vessel

Attach `Extensions.ocean.Hull` to a root box Body. Set `Body.buoyancy` to 0 so only the distributed model supplies flotation. Keep the external mass and shape accurate. Local +X points at the bow by default. Set `bowMinusZ:true` for the conventional vehicle frame. A kinematic vessel publishes contact for wake and spray. A dynamic vessel receives forces and moments. The solver accepts up to four Hull bindings and eight Rock bindings, with rollback on excess.
```js
const components = {
  Body:{kind:"dynamic",shape:{type:"box",halfExtents:[1,.6,2.45]},
        mass:2750,buoyancy:0,canSleep:false},
  Extensions:{ocean:{Hull:{bowMinusZ:true,ballast:.31,drag:[.13,1.1,1.05]}}}
}
```

The default twelve-column hull tapers at both ends. A custom `columns` array holds twelve `[x,keelY,z,areaM2]` records. Fill unused slots with zero area. The parallel `heights` array stores sealed heights in metres, with zero selecting the full box height. Coordinates use solver axes with +X toward the bow, even when the visible model faces −Z. Do not overlap displacement columns. Ballast is a vertical offset below the actor origin. Set it to zero for a model authored relative to its centre of mass. The `-1` default selects an automatic value for the default hull.

`drag` is longitudinal, vertical and lateral form drag. `lift` supplies vertical planing and lateral lift coefficients. `damping` is a fraction of critical heave damping. `friction` and `spin` use inverse seconds. `wake` multiplies the interaction strength. Inspection returns displaced cubic metres, submerged fraction, centre of buoyancy, per-column load and world-space forces in N and moment in N·m. Pressure softening, bounded angular damping and a twelve-times-weight buoyancy cap limit extreme impacts. This is an approximation for sealed hulls. Flooding and structural changes require separate game logic.

For a rock, add `Extensions.ocean.Rock` with a positive waterline `radius` in metres and `top` in metres relative to the actor origin. Align the submerged mesh skirt to the parabolic cap. The bottom comes from static terrain, with rock poses and sea level refreshed on each tick.
## Convex vessels and detached cargo

Attach `Extensions.ocean.Hull` to a dynamic or kinematic `Body` with a closed convex collision shape. Leave the displacement columns empty for automatic clipping. The solver reads the validated, body-local vertices and outward triangles through `body.mesh`. It builds one water tangent plane at the shape bounds, integrates submerged volume, first moments and waterplane stiffness, then evaluates flow near up to eight section centroids. Splitting the exact moments into those groups preserves total displaced volume and the centre of buoyancy. The tangent plane approximates curved water over long vessels.

A nonzero authored column area selects the explicit vessel profile, including for convex bodies. The default effective ballast for a convex shape is zero. Author `Body.centerOfMass` at the physical mass pivot. The SDK uses the body origin unless you provide the pivot. Shape bounds, fluid contact and moments depend on geometry and this pivot independently. Assign a zero built-in buoyancy factor to each body. World-space loads act through one resultant force and torque. Extreme force and stability limits still apply. The rotational stability limiter uses a diagonal approximation for off-axis inertia.

For detached solids use `Extensions.ocean.Piece`. A Piece accepts incident waves and pressure from vessels. It never emits its own wake or occupies any of the four vessel slots. Keep the body disabled until release. Do not bind a Piece and a Hull to the same entity. An enabled piece must be dynamic.

| Authoring choice | Method | Limit |
| --- | --- | --- |
| `Piece:{}` or `model:0` | Read and clip the closed convex solid. Sample flow at its submerged sections. | Exact geometry relative to the sampled plane. Up to 64 vertices and 124 triangles per body. |
| `Piece:{model:1,column:[cx,cy,cz,V],halfExtents:[a,b,c]}` | Clip one equivalent rectangular column in body space. Sample flow once at its center and include angular motion at the wetted sections. | Preserves centroid, total volume, height and horizontal aspect ratio. Partial immersion, drag and righting torque can differ from an asymmetric solid. |

For the lower-cost model, `[cx,cy,cz]` is the body-local **geometric** centroid in metres, `V` is the full volume in m³, and `[a,b,c]` gives the positive local bounding half-extents. The equivalent prism has half-extents `[a*k,b,c*k]` with `k = sqrt(V/(8*a*b*c))`. It rotates with the body. Its geometry stays separate from ballast. Regenerate the column after editing the collider.

Use [pieces.psy](examples/pieces.psy) with `script.run` to validate up to 40 entries and prepare both component records through `geometry.convex` or `geometry.compound`. The script defaults the mass pivot to the geometric centroid and preserves an explicit offset. Place the returned Body and Extensions together on the fragment. The input below opts into the approximation.

```json
{
  "pieces": [{
    "id": "crate",
    "mass": 2200,
    "model": 1,
    "enabled": false,
    "centerOfMass": [0.4, 0.5, 0.8],
    "shape": {
      "type": "convex",
      "vertices": [[0,0,0],[2,0,0],[0,3,0],[0,0,4]],
      "triangles": [[0,2,1],[0,1,3],[0,3,2],[1,2,3]]
    }
  }]
}
```

Piece defaults are density 1,025 kg/m³, local drag coefficients [0.85, 1.02, 0.85], heave damping 0.45, spin 0.45/s and friction 0.08/s. Read `capacity` and `displacement` in m³, `center` in world metres, `buoyancy` and `dragForce` in N, and `moment` in N·m about the mass pivot. `sectionArea` in m² measures the cut through a clipped solid and is zero for authored displacement columns. These values describe the pre-physics pose. An inactive Piece clears its diagnostics.

| `geometry` | Meaning |
| --- | --- |
| 0 | Default primitive Hull or inactive Piece |
| 1 | Authored Hull columns |
| 2 | Clipped convex body |
| 3 | Open mesh cannot supply a sealed volume |
| 4 | Geometry outside supported counts |
| 5 | Failed geometry or mass read |
| 6 | Degenerate solid |
| 7 | Out-of-range vertex index |
| 8 | Explicit equivalent prism |
| 9 | Unsupported Piece body or shape |
| 10 | Incomplete prepared records or inconsistent part count |
| 11 | Clipped closed compound parts |
| 12 | Prepared equivalent prisms, one per compound part |
| 13 | Invalid compound ranges, counts or assembly volume |

Dynamic triangle meshes are rejected by the SDK before simulation. Choose a closed, validated convex shape. The plugin rejects a fifth Hull, a 41st Piece and duplicate Hull/Piece ownership with pre-physics status 4, 5 and 6 respectively. These are registration limits. Fuel also depends on submersion, facet count, terrain, wind and incident wakes. The 2.9 million pre-physics fuel allowance is shared. The test in [pieces.py](tests/pieces.py) exercises 32 moving objects. The full 124-face case can exhaust fuel. Choosing the equivalent model is a project decision. Never assume a full fleet and a full debris field fit the same allowance.


## One floating body with separate solids

Use `Piece` on a free-floating dynamic `Body` whose shape is a validated compound. Each convex part uses body-local vertices. Bake each part's offset and rotation into those vertices. Adjacent and disconnected parts can share one assembly. The public SDK accepts 1–16 parts, at most 256 vertices and 496 triangles total, and 4–64 vertices and 4–124 triangles per closed part. A gap between two floats contributes no enclosing volume. The top-level actor holds gravity, mass, center of mass and principal inertia. Set core buoyancy to zero when Ocean is the sole load owner. Keep `Hull` for the four wake-producing vessels and attach no `Hull` to a `Piece` owner.

Run [pieces.psy](examples/pieces.psy) through `script.run` with `pieces` containing a unique `id`, total `mass`, optional local `centerOfMass`, optional `model`, and `shape:{type:"compound",parts:[...validated convex solids...]}`. Use the returned `Body` and `Extensions` together on one root entity. The helper calls `geometry.compound` and preserves the requested mass pivot. Disable future release actors until handoff. Enabling an actor makes the current geometry eligible for its next pre-physics step.

* **Model 0** uses `Piece:{}`. The `body.mesh` grant reads the ordered part ranges and concatenated vertex and triangle streams. Each part gets a local tangent plane at its geometric centroid. An above-water shore at that point excludes the part from flotation. The solver integrates the clipped boundary and samples resistance at the centroid of displaced volume. These moments are exact for the planar cut within numerical tolerance. A single part straddling a sharp shoreline still has one wet/dry decision. Split the collision geometry at physically relevant boundaries when building the asset.
* **Model 1** uses `Piece:{model:1}` alongside `PieceParts`. The helper prepares a fixed array of 16 volume records in `columns`, 16 `halfExtents`, 16 local XYZW `orientations` and a matching `count`. Unused slots are padded. Omitting orientations selects identity. The helper compares the body-aligned bounds against frames from up to four triangles per part. It keeps an oriented prism around each geometric centroid with the original volume, vertical extent and horizontal aspect in that chosen frame. It reuses one water sample per part. Sloped rectangular floats retain their orientation. The approximation can change partial volume, section area and drag for tapered or irregular shapes. A prepared box may overlap a neighbor's bounding box. Use model 0 where the moving boundary matters. Recompute the arrays after any geometry or order change.

For a prepared prism that the plane cuts across two complete axes, the wet depth is affine over a rectangle. The guest integrates its volume, first moments and section stiffness directly. Corner cuts use the same face integration as exact geometry. This choice is geometric and does not respond to resource pressure. For both models, the aggregate moment is about the mass pivot, angular response uses the principal inertia frame, and the body receives at most one force and one torque. A missing or invalid part descriptor clears the whole assembly's loads.

[Compound checks](tests/compound.py) exercise real terrain basins under independently wet and dry floats, the dry gap, a shared face, an offset pivot, rotated members in waves, unsupported inputs, both geometry bounds, and declaration identity. Run the full gameplay trajectory before choosing a model. With the prepared geometry, the separate reference lane test reached 600 ticks with 32 twin-float owners and four passing vessels on core-204. Fuel is scene-dependent. An exact 24-owner route with a passing vessel exhausted its pre-physics budget before completion. A successful first step is insufficient to verify a long route.


## Resolution, timing and limitations

* The guest evaluates the directional JONSWAP wind sea at the simulation rate. It caches 62 quadrature modes and two swells, with seed-dependent phases and lattice-aligned directions. Three 128 × 128 inverse transforms cover periodic patches of 192, 48 and 8 m. The guest reconstructs the resolved modes with the same periodic bilinear kernel. Wavelengths of 4 m and shorter from the dense wind tail contribute primarily at presentation. They affect raster normals and short-wave motion. Physics does not wait for a GPU readback.
* The 256 × 256 near field has 0.5 m cells from −64 m to 63.5 m in X and Z. The interaction field tapers to open water over its outer band. Refraction uses an integrated incoming wave delay. A discharge solver with one to four bounded substeps drives beach run-up and hydraulic fronts. A separate signed field carries crossing disturbances and pressure wakes. The camera can leave this region. Persistent wakes, shoreline history and rock interactions remain local to the patch.
* The hull channel supplies position, orientation, dimensions and contact. The near-field solver carries pressure head below an immersed hull. Only the exposed fraction contributes to local free-surface displacement and velocity. At the ends this fraction recovers with flow speed. The shader estimates a tapered waterplane and a soft sun shadow from the oriented bounds, including on vessels with custom displacement columns. It cannot recover an exact mesh or mast shadow. A passing hull also covers an existing ripple, which can reappear as the hull clears. Foam and propwash advect independently.
* The draw shader reads actual directional shadows at displaced water positions. Up to eight local candidates contribute diffuse light and surface glints. Contact foam, wet sand and spray also use scene lighting. Proxy visibility can be an upper bound after 128 hierarchy visits. Late plugin draws do not cast into those maps.
* The approximate contact shadow follows a tapered bow and a broad stern. At an immersed hull the visible shell limits reflected sky and direct glare. A thin layer of aerated wash can climb steep surfaces in the estimated footprint. The same current carries bubble detail across the waterline. This optical approximation uses the visible scene depth. Other steep geometry overlapping the wet footprint can also pick up the sheen. It adds no force or water volume.
* The CPU predicts the depth-limited wave and rock contacts. For open-water queries it also tracks the pressure wake described below. Fine breakers, advected foam, ripple history, wet sand and a maximum of 12,288 spray tracers are presentation data. The four tracer pools track crest, rock, bow and stern births separately. The renderer projects local reflections through the opaque scene, falling back to sky away from visible geometry. Transmission uses scene colour, depth and wavelength-dependent attenuation. Neither technique can recover geometry hidden outside the frame.
* Saves and replays preserve the simulation and its published inputs. GPU histories advance on newly observed ticks. Presenting the same tick again does not add a second interaction. Seeking or recreating a device starts presentation history again. A frame jump can change visible foam or spray. Reproduce a moving shot with the same presentation schedule and pre-roll.
* The guest requests two Wasm pages and 4,096 bytes of persistent state. The current graph declares 7,755,664 resource bytes, 585,792 compute invocations and 368,643 draw vertices. These are bounded workload declarations. Record timings on each device.

### Pressure between vessels

A 225-tick horizon bounds the age of each source group. The final 0.52 seconds fade against both the group centroid age and its oldest contributing sample. Fields predicted from this finite history can diverge downstream from the persistent visible wake.

A moving hull leaves two transverse pressure dipoles. The guest groups each source over 15 fixed ticks, advects it with the current and evaluates the damped wave using the spherical mean of a Gaussian dipole. Four active sources share twelve history slots. Neighbouring intervals from the same vessel may merge, preserving integrated strength, first moment and along-track spread. Crowding can reduce temporal resolution. Pressure fades after 2.6 seconds of mean age, expires by 3.12 seconds and has a hard cap of 219 ticks for every constituent.

At each pre-physics step, every active displacement column on a dynamic hull receives the preceding committed pressure, slope and water velocity from other vessels. A conservative bounds check skips pairs that cannot reach any column. The hull's own history is excluded by its simulation body key, including during turns. Kinematic bodies can emit a wake while following their prescribed motion. For a driven kinematic source, supply linear and angular velocity. A target that arrives with zero committed velocity emits no new wake. Set Hull.wake to zero to stop that vessel emitting. Clearing source bit 4 stops new hull impulses globally. Previously emitted pressure will decay. Reusing a body key before its history expires can temporarily suppress that predecessor's wake on the replacement hull.

The water provider and sensor expose the free surface. Corrections fade beneath covered areas, near the patch boundary and below five metres of still-water depth. The receiving hull samples the incident field before its own visual mask. This avoids treating an occupied area as calm water. Force applications remain bounded by the same hydrodynamic and guest limits.

The horizontal correction integrates the pressure slope in a frame moving with the current. It uses gravity 9.81 m/s², linear damping 0.31/s and the same age and spatial basis as the height field. Its magnitude is bounded by the effective sheet speed, about 2.66 m/s. This is an open-water approximation. It omits reflected ripples, propeller jets, return flow and feedback of the receiver's motion into a conserved three-dimensional fluid volume. An untethered craft can retain lateral motion after the pressure has faded. Use a physical mooring if the game calls for one.

Regenerate both signed fixed-point tables in `src/propagator.rs` with `python3 -B wake_table.py`. They contain no trajectory or preset data. The CPU history survives a restore. The GPU starts an empty field on a seek. Allow fresh pre-roll before comparing. The solutions can diverge near obstacles, during abrupt manoeuvres and where the pressure field saturates.

### Visible wake and pressure readback

In deep water the WebGPU solver carries horizontal pressure velocity in the Y and Z lanes of `coastSurfA`, in m/s. Negative W marks this representation. In shallows, nonnegative W identifies the hydraulic front and the same lanes hold face discharge in m²/s. Reject mixed samples. The pressure field and velocity follow the background current with cubic reconstruction. The momentum equation samples the pressure slope at the middle of the step and limits speed to the sheet wave speed. Four passes can integrate one to four time intervals, targeting 60 Hz and capping each at 70 ms. A longer gap drops elapsed time and can skip impulse history.

`coastWaveA.z` holds normalized signed hull clearance. Interpolate first, then apply `smoothstep(0, 1, clearance)` to obtain the exposed fraction. Multiply by the pressure velocity for open-water points inside the untapered region. The shader uses two overlapping, short current traces for foam detail, a separate below-surface scattering term and a pressure-driven foam motion vector. This optical model does not trace individual bubbles.

The `momentum_surface` tests compare the wake contribution alone. Four independently steered transits run twice, once with the emitter disabled. The native test requires identical body poses and subtracts query results at identical world points. For each browser frame the test checks committed tick, simulation digest, hull packet and unchanged frame after reading the fields. The browser reconstructs height and vertical speed from `wake.xy`, their slope with the shader footprint, and XZ motion from the pressure velocity and clearance above. The slope comparison includes the derivative of the coverage mask on the GPU. The guest multiplies the incident pressure slope by coverage and omits this derivative. Expect the largest difference where coverage changes sharply. These velocities exclude wind waves, the uniform current and cosmetic jets. Readback can stall presentation and does not establish wall-clock performance.

## Reproduce the evidence

Run from the Ocean source folder in a checkout of the plugin repository. Set `ENGINE_HOME` to the reviewed SDK, `ENGINE` to its launcher and `PIN` to its published digest. Browser tests require the SDK's Node, Playwright and a WebGPU-capable Chromium. Rebuilding from source additionally requires Rust's `wasm32-unknown-unknown` standard library and the offline authoring dependencies locked by `tools/cookguest/Cargo.lock`. Installations use a prebuilt guest.

```sh
out="$(mktemp -d)"
python3 -B build.py --check-types
python3 -B tests/pieces.py > "$out/pieces.json"
python3 -B tests/compound.py > "$out/compound.json"
python3 -B "$ENGINE_HOME/scripts/plugin-sdk.py" "$ENGINE_HOME" --verify --expect "$PIN"
python3 -B build.py
python3 -B ../../tools/cookguest/verify.py ocean
python3 -B tests/hydro_proof.py > "$out/hydro.json"
python3 -B tests/wake_momentum.py > "$out/momentum.json"
python3 -B tests/pressure_transfer.py > "$out/transfer.json"
python3 -B tests/fleet.py > "$out/fleet.json"
python3 -B tests/spectral.py "$out/spectrum"
python3 -B tests/coast.py "$out/coast"
python3 -B tests/spray_proof.py "$out/spray" --browser
python3 -B tests/operation.py "$out/provider" --browser
python3 -B tests/scenes.py "$out/games" --browser
python3 -B tests/waterplane.py "$out/hull" --browser
python3 -B tests/waterplane_score.py "$out/hull"
python3 -B tests/momentum_surface.py "$out/current"
for ticks in 1 3 6; do
  "$ENGINE_HOME/scripts/with-env" node tests/momentum_surface.mjs "$out/current" "$ticks"
done
python3 -B tests/momentum_surface_score.py "$out/current" 1 3 6
python3 -B tests/tidewatch.py "$out/comparison" --browser --profile both --stride 1
python3 -B "$ENGINE_HOME/scripts/plugin-sdk.py" "$ENGINE_HOME" --verify --expect "$PIN"
```

The [moving-waterplane check](examples/tidewatch/waterplane.md) compares committed native sensor values with simultaneous browser displacement, slope and vertical speed under four wave seeds, cross-currents, steering and reverse thrust. It also samples the outgoing wake and the water away from the vessel.

The matched Tidewatch comparison deliberately preserves an externally prescribed vessel path. Its chosen phase seed is fitted to the control run across 2,048 candidates. The [screening disclosure](examples/tidewatch/phase.json) includes the original seed. This fixture evaluates the camera, waterline and wake presentation. Use the independent seed in [Passage](examples/passage.game.psy) and the distributed hull checks for physical motion. Human appraisal of the footage is a separate review.
