# Ocean

Open water with wind waves, swell, breaking surf on a beach, foam, spray and vessel wakes. Hulls and cargo float by the water they displace, and the game script can sample the surface.

## Use it

- The word `open_sea` in the [code of the scene](../../docs/scene-recipes.md) makes a sea with waves from the wind. [Lakes, rivers and waterfalls](../../docs/water.md) are bodies of `water`. `ripple` throws something in. `ocean.create`, `ocean.edit` and `ocean.compile` work on a document with hulls, rocks and a sea state. The compiled plan has the lines for the code of the scene (`plan.code`).
- `ocean.trim` finds the draught at which a hull floats, and `ocean.spectrum` describes the waves.
- Every command is listed by `./pe api`. `sdk.types` lists the methods of the game script with their arguments.
- In the game script, `f.plugin("ocean")` has the queries and commands. `query` answers at once with the state of the tick before. `call` takes a unique key first, and the answer is in `f.result(key)` on the next tick.

```venom
open_sea(level: 0.0, wind: [-8.0, 2.0], swell: [-1.0, 0.2, 0.75, 38.0], weather: 0.25, without: ["rock_spray"])
ripple(2.0, [3.0, 1.0], 0.35, 0.6)
place("boat", model("boat"), [0.0, 0.5, 0.0], with: [loose(box([2.0, 1.0, 6.0]), 2400.0).with(r#"{"buoyancy":0}"#), hull(bow_minus_z: true)])
place("crate", model("crate"), [5.0, 1.0, 0.0], with: [loose(box([1.0, 1.0, 1.0]), 300.0).with(r#"{"buoyancy":0}"#), floats()])
place("crag", model("crag"), [20.0, 0.0, 5.0], with: [surf_rock(2.5, 0.8)])
```

## Examples

- [use.venom](examples/use.venom) reads the surface of an open sea.
- [shore.venom](examples/shore.venom) lets waves run up a beach with a sandbar and rocks, with keys for the wind, the tide and ripples.
- [boat.venom](../vehicles/examples/boat.venom) of the Vehicles plugin puts a boat with a hull of this plugin on the water.

Run them with `script.run` in a blank project.

## Control reference

Commands take a unique result key and a parameter object. Queries take the parameter object only.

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

Set `Body.buoyancy` to 0 so only the distributed model supplies flotation. Keep the external mass and shape accurate. Local +X points at the bow by default. Write `hull(bow_minus_z: true)` for the conventional vehicle frame. A kinematic vessel publishes contact for wake and spray. A dynamic vessel receives forces and moments.

The default twelve-column hull tapers at both ends. `columns:` of `hull` has up to twelve `[x, keelY, z, areaM2]` records. The parallel `heights:` has sealed heights in metres, with zero selecting the full box height. Coordinates use solver axes with +X toward the bow, even when the visible model faces −Z. Do not overlap displacement columns. Ballast is a vertical offset below the actor origin. Set it to zero for a model authored relative to its centre of mass. The `-1` default selects an automatic value for the default hull.

`drag` is longitudinal, vertical and lateral form drag. `lift` supplies vertical planing and lateral lift coefficients. `damping` is a fraction of critical heave damping. `friction` and `spin` use inverse seconds. `wake` multiplies the interaction strength. Inspection returns displaced cubic metres, submerged fraction, centre of buoyancy, per-column load and world-space forces in N and moment in N·m. Pressure softening, bounded angular damping and a twelve-times-weight buoyancy cap limit extreme impacts. This is an approximation for sealed hulls. Flooding and structural changes require separate game logic.

Align the submerged mesh skirt to the parabolic cap. The bottom comes from static terrain, with rock poses and sea level refreshed on each tick.

## Convex vessels and detached cargo

Leave the displacement columns empty for automatic clipping. The solver reads the validated, body-local vertices and outward triangles through the body shape. It builds one water tangent plane at the shape bounds, integrates submerged volume, first moments and waterplane stiffness, then evaluates flow near up to eight section centroids. Splitting the exact moments into those groups preserves total displaced volume and the centre of buoyancy. The tangent plane approximates curved water over long vessels.

A nonzero authored column area selects the explicit vessel profile, including for convex bodies. The default effective ballast for a convex shape is zero. Author `Body.centerOfMass` at the physical mass pivot. Shape bounds, fluid contact and moments depend on geometry and this pivot independently. Assign a zero built-in buoyancy factor to each body. World-space loads act through one resultant force and torque. Extreme force and stability limits still apply. The rotational stability limiter uses a diagonal approximation for off-axis inertia.

A Piece accepts incident waves and pressure from vessels. It never emits its own wake and doesn't count as a vessel. Do not bind a Piece and a Hull to the same entity. An enabled piece must be dynamic.

| Authoring choice | Method | Limit |
| --- | --- | --- |
| `floats()` | Read and clip the closed convex solid. Sample flow at its submerged sections. | Exact geometry relative to the sampled plane. Up to 64 vertices and 124 triangles per body. |
| `floats(fields().count("model", 1.0).numbers("column", [cx, cy, cz, V]).numbers("halfExtents", [a, b, c]))` | Clip one equivalent rectangular column in body space. Sample flow once at its center and include angular motion at the wetted sections. | Preserves centroid, total volume, height and horizontal aspect ratio. Partial immersion, drag and righting torque can differ from an asymmetric solid. |

For the lower-cost model, `[cx,cy,cz]` is the body-local **geometric** centroid in metres, `V` is the full volume in m³, and `[a,b,c]` gives the positive local bounding half-extents. The equivalent prism has half-extents `[a*k,b,c*k]` with `k = sqrt(V/(8*a*b*c))`. It rotates with the body. Its geometry stays separate from ballast. Regenerate the column after editing the collider.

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

Choose a closed, validated convex shape. The number of Hulls and Pieces has no practical limit, but each one costs time in every tick. An entity that is both a Hull and a Piece stops the run with an error. Choosing the equivalent model is a project decision. Never assume a full fleet and a full debris field fit the same allowance.

## One floating body with separate solids

Use `Piece` on a free-floating dynamic `Body` whose shape is a validated compound. Each convex part uses body-local vertices. Bake each part's offset and rotation into those vertices. Adjacent and disconnected parts can share one assembly. A gap between two floats contributes no enclosing volume. The top-level actor holds gravity, mass, center of mass and principal inertia. Set core buoyancy to zero when Ocean is the sole load owner. Keep `Hull` for the four wake-producing vessels and attach no `Hull` to a `Piece` owner.

* **Model 1** uses `Piece:{model:1}` alongside `PieceParts`. Unused slots are padded. Omitting orientations selects identity. It keeps an oriented prism around each geometric centroid with the original volume, vertical extent and horizontal aspect in that chosen frame. It reuses one water sample per part. Sloped rectangular floats retain their orientation. The approximation can change partial volume, section area and drag for tapered or irregular shapes. A prepared box may overlap a neighbor's bounding box. Use model 0 where the moving boundary matters. Recompute the arrays after any geometry or order change.

For a prepared prism that the plane cuts across two complete axes, the wet depth is affine over a rectangle. Corner cuts use the same face integration as exact geometry. This choice is geometric and does not respond to resource pressure. For both models, the aggregate moment is about the mass pivot, angular response uses the principal inertia frame, and the body receives at most one force and one torque. A missing or invalid part descriptor clears the whole assembly's loads.

## Resolution, timing and limitations

* The 256 × 256 near field has 0.5 m cells from −64 m to 63.5 m in X and Z. In a streamed world it lies around the actor in `cells.focus` and follows in steps of 2 m. The interaction field tapers to open water over its outer band. Refraction uses an integrated incoming wave delay. A discharge solver with one to four bounded substeps drives beach run-up and hydraulic fronts. A separate signed field carries crossing disturbances and pressure wakes. The camera can leave this region. Persistent wakes, shoreline history and rock interactions remain local to the patch and to the [further squares](#detailed-water-in-more-than-one-place).
* The hull channel supplies position, orientation, dimensions and contact. The near-field solver carries pressure head below an immersed hull. Only the exposed fraction contributes to local free-surface displacement and velocity. At the ends this fraction recovers with flow speed. The shader estimates a tapered waterplane and a soft sun shadow from the oriented bounds, including on vessels with custom displacement columns. It cannot recover an exact mesh or mast shadow. A passing hull also covers an existing ripple, which can reappear as the hull clears. Foam and propwash advect independently.
* The draw shader reads actual directional shadows at displaced water positions. Up to eight local candidates contribute diffuse light and surface glints. Contact foam, wet sand and spray also use scene lighting. Proxy visibility can be an upper bound after 128 hierarchy visits. Late plugin draws do not cast into those maps.
* The approximate contact shadow follows a tapered bow and a broad stern. At an immersed hull the visible shell limits reflected sky and direct glare. A thin layer of aerated wash can climb steep surfaces in the estimated footprint. The same current carries bubble detail across the waterline. This optical approximation uses the visible scene depth. Other steep geometry overlapping the wet footprint can also pick up the sheen. It adds no force or water volume.
* The CPU predicts the depth-limited wave and rock contacts. For open-water queries it also tracks the pressure wake described below. Fine breakers, advected foam, ripple history, wet sand and a maximum of 12,288 spray tracers are presentation data. The four tracer pools track crest, rock, bow and stern births separately. The renderer projects local reflections through the opaque scene, falling back to sky away from visible geometry. Transmission uses scene colour, depth and wavelength-dependent attenuation. Neither technique can recover geometry hidden outside the frame.
* Saves and replays preserve the simulation and its published inputs. GPU histories advance on newly observed ticks. Presenting the same tick again does not add a second interaction. Seeking or recreating a device starts presentation history again. A frame jump can change visible foam or spray. Reproduce a moving shot with the same presentation schedule and pre-roll. A [film](../../docs/cinema.md#fire-splashes-and-foam) and a [still or clip](../../docs/cinema.md#stills-and-clips) do this by themselves.

### Pressure between vessels

A 225-tick horizon bounds the age of each source group. The final 0.52 seconds fade against both the group centroid age and its oldest contributing sample. Fields predicted from this finite history can diverge downstream from the persistent visible wake.

A moving hull leaves two transverse pressure dipoles. Every vessel is one active source. All of them share three history slots each, and at least twelve. Neighbouring intervals from the same vessel may merge, preserving integrated strength, first moment and along-track spread. Crowding can reduce temporal resolution. Pressure fades after 2.6 seconds of mean age, expires by 3.12 seconds and has a hard cap of 219 ticks for every constituent.

At each pre-physics step, every active displacement column on a dynamic hull receives the preceding committed pressure, slope and water velocity from other vessels. A conservative bounds check skips pairs that cannot reach any column. The hull's own history is excluded by its simulation body key, including during turns. Kinematic bodies can emit a wake while following their prescribed motion. For a driven kinematic source, supply linear and angular velocity. A target that arrives with zero committed velocity emits no new wake. Set Hull.wake to zero to stop that vessel emitting. Clearing source bit 4 stops new hull impulses globally. Previously emitted pressure will decay. Reusing a body key before its history expires can temporarily suppress that predecessor's wake on the replacement hull.

The water provider and sensor expose the free surface. Corrections fade beneath covered areas, near the patch boundary and below five metres of still-water depth. The receiving hull samples the incident field before its own visual mask. This avoids treating an occupied area as calm water.

The horizontal correction integrates the pressure slope in a frame moving with the current. It uses gravity 9.81 m/s², linear damping 0.31/s and the same age and spatial basis as the height field. Its magnitude is bounded by the effective sheet speed, about 2.66 m/s. This is an open-water approximation. It omits reflected ripples, propeller jets, return flow and feedback of the receiver's motion into a conserved three-dimensional fluid volume. An untethered craft can retain lateral motion after the pressure has faded. Use a physical mooring if the game calls for one.

### Visible wake and pressure readback

In deep water the WebGPU solver carries horizontal pressure velocity in the Y and Z lanes of `coastSurfA`, in m/s. Negative W marks this representation. In shallows, nonnegative W identifies the hydraulic front and the same lanes hold face discharge in m²/s. Reject mixed samples. The pressure field and velocity follow the background current with cubic reconstruction. The momentum equation samples the pressure slope at the middle of the step and limits speed to the sheet wave speed. Four passes can integrate one to four time intervals, targeting 60 Hz and capping each at 70 ms. A longer gap drops elapsed time and can skip impulse history.

`coastWaveA.z` holds normalized signed hull clearance. Interpolate first, then apply `smoothstep(0, 1, clearance)` to obtain the exposed fraction. Multiply by the pressure velocity for open-water points inside the untapered region. The shader uses two overlapping, short current traces for foam detail, a separate below-surface scattering term and a pressure-driven foam motion vector. This optical model does not trace individual bubbles.

## Detailed water in more than one place

Up to three more squares of 128 m open where detailed water is needed too far from the first one:

* In a streamed world the actors in `stream.focus` come first, in the order of that list.
* Moving hulls that leave a wake come next, those nearest to the middle of the first square first. A hull that already has a square counts as 30% nearer and keeps it while it lies still, until another one needs it.
* What another square covers needs none: a place within 52 m of its middle, along the farther axis.

A square follows its actor in steps of 2 m. It fades in over one second. When it is no longer needed it stays where it is and fades out over four, so that its foam can go. Hulls that get none float on the open waves without a wake, as they do past the first square.

The squares are part of the simulation: `surface()`, buoyancy, shoaling and wakes see the same water as the picture, and saves and digests hold them while one is open. They don't depend on the camera. A game that never opens one keeps its digests, and its textures have room for one square. The first further square makes room for all four, 22,020,096 bytes. An update then costs 458,752 invocations for each square up to the last open one.

## How the shoreline is computed

The 256 × 256 grid samples a 128 m patch at 0.5 m spacing. Ten RGBA16F textures and one terrain buffer use 5,505,024 bytes. Seven dispatches cost 458,752 invocations per observed update. Further squares lie below the first in the same textures. The final 6.25 m taper to the offshore spectrum. Terrain is fixed while the level is loaded. Tides and registered rock caps can vary during play.

A short upwave integration of depth-dependent slowness bends incident crests, and conservation of approximate energy flux increases their amplitude. The solver limits crest height by depth. A local-inertial finite-volume model then moves the wet and dry front, limiting flux by available water and accounting for drag and drainage. The approximation uses one dominant incident bearing and a finite shoaling band. It does not resolve overturning air-water interfaces.

The short-wave solver has its own signed perturbation and speed field. It advects history by the current and applies hull pressure and timestamped impact sources. Foam and propwash follow surface drift, with exponential losses. Wetness stays on the bed when water retreats. Four substeps bound the Courant number. Motion integrates at most 0.28 s per observed update after long presentation stalls. Foam decay uses elapsed committed time. Channel impulses that expire before any render update cannot be recovered from GPU history.

All shoreline history is presentation state. Restoring gameplay, recreating a device or reversing time reinitializes it. This solver never feeds GPU data back into the deterministic CPU force model.
