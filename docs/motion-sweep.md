# Geometry and motion sweep

The G10 fixture tests the real-time renderer against a sealed Four Banners build. It measures residency, submitted palettes, visible pixels, contact motion and temporal reconstruction separately. A model can be present in the renderer and fully hidden by another surface.

## Reproduce

With a release host, current web client, local WebGPU dependencies and an authorized Four Banners project available, run the following from the engine directory. Choose an unused output folder.

```sh
python3 tests/motion_roster.py --both --out target/motion-ledger
```

The script copies source records and prepared data into a private project, opens a session, runs `build.create`, then runs `tests/motion-sweep.mjs` on that sealed client and content. Standard and Compact use the same binary. It checks the source hashes and uses `view.diagnose` and `view.records` on the same build to inspect a mounted pair. The test does not need the original project's sessions, marketplace downloads or changes to the battle script.

Each profile writes `result.json`, the opening ledger, delayed and refined region masks as counts, occlusion evidence, camera choices and browser captures. The four `standard-0.png` through `standard-3.png` images in each folder are the four armies' cloth standards. `public.json` holds the agent-facing records. `pair.png` compares the presented frame, projected pivots, isolated rider, scene IDs, motion vectors and raster work. The private output also contains local build data. Apply the source asset licences before any redistribution.

### Read a single presentation

Use a `view.diagnose` evidence ID to page the tables below. A return value of zero visible pixels can be investigated with a matched isolated capture and `table:"occluders"`. The top-level `rosterSummary` reports expected and submitted IDs, duplicates, missing and unexpected entries.

```js
const shot = await call("view.diagnose", {
  build:ctx.input.build, run:ctx.input.run, tick:188, entity:"87",
  camera:ctx.input.camera, width:512, height:320, requestKey:"check-rider",
  passes:["color","ids","velocity","cost"], overlays:["skeleton","joints"]
})
const evidence = shot.evidence
const ledger = await call("view.records", {evidence,table:"roster",tag:87})
const rider = ledger.rows[0]
const hooves = await call("view.records", {evidence,table:"contacts",tag:rider.mount})
return {summary:shot.rosterSummary, visibility:shot.visibility, rider, hooves:hooves.rows}
```

| Table | Interpretation |
|---|---|
| `roster` | Stable render tag and entity, owner, role, formation, normal visibility reason, allocated palette, tier, rider or mount partner and crew. People include heading in radians and a unit support normal. Mounted rows include pelvis, seat socket, stirrup errors and the largest endpoint errors along each rein and at the gripping hand. The banner's `cloth` record gives the undeformed centre, normal, linear tint and emblem slot in the committed pose. |
| `contacts` | Calibrated rig pivots in the current and previous submitted palettes. Horizontal travel and clearance are in metres. On a reset the previous palette equals the current one. |
| `batches` | Draw group by cast kind and tier. Instances, palettes, indexed triangles, vertex count multiplied by instances and palette bytes. These counts describe one geometry submission per nonempty group. Shadow cascades and fragment invocations are separate work. |
| `regions` | Parent and detail ranges, bounds, threshold and residency. Permanent geometry is already complete on the foundation page. Instanced prototypes report count and one representative placement. |
| `visuals` | Directly authored model poses, layers, morphs and [support-local locomotion measurements](locomotion.md). |

The underlying player calls are `diagnosticRoster(game)` on an audited presentation and `diagnosticHistory(game)` on a colour frame. The latter reads RGBA16F composited input, motion, previous history and temporal output. The four surfaces share a 128 MiB readback limit. The report records projection, jitter, display and internal sizes and reset state. All observations leave the simulation clock alone.

## Recorded run

The tables below use Chromium 147 on Apple Metal, build `2014ad3cfd95b0eacb7c` at 512 × 320. The test uses 268 single-tick presentations plus independent fixed-tick inspections. It withholds all detail for the first 58 moving frames, loads all except the arcade on the return from the river, then loads that final page before approaching the riders. It audits 44 sets of GPU indirect counters per profile.

### Roster, occlusion and pairing

Each owner supplied 36 infantry, 10 riders, 10 mounts, four crew, two vehicles and six banners. All **272 identities** were allocated in the overview. At least one pixel belonged to each of 196 people, 40 mounts, eight vehicles and 24 banners. Isolated passes found the four other people. Tags 79 and 84 were behind tag 2129 on all 9 and 10 projected pixels. Tags 198 and 200 were behind their vehicles on all 11 and 7 projected pixels. At the final moving overview 190 people remained frontmost. The ledger retained the identities and pairings throughout.

The approach deliberately includes a heavily obstructed saddle view. In Standard, 1,296 of rider 37's 8,237 projected pixels and 1,700 of mount 10037's 19,177 were visible. A second inspection scores ten azimuths for one pair per owner using the product of visible rider and mount pixels. It selected 87 and 10087 at tick 188. In the fresh public probe 5,957 of 6,762 rider pixels were visible, with 805 occluded and zero depth conflicts. The fixed inspection starts with a short pose warmup, so silhouette counts can differ from the continuous moving view.

| Measurement | Standard | Compact |
|---|---:|---:|
| Moving mounts observed | 40 | 40 |
| Paired observations | 10,720 | 10,720 |
| Near / middle / far pair samples | 153 / 612 / 9,955 | 14 / 565 / 10,141 |
| Paired tier switches | 60 | 26 |
| Maximum pelvis to seat error | 0.00394 mm | 0.00394 mm |
| Maximum stirrup error | 0.00382 mm | 0.00382 mm |
| Maximum rein joint or grip error while moving | 0.00024 mm | 0.00024 mm |
| 95th percentile seat height change at a switch | 25.13 mm | 20.59 mm |
| Fixed-tick pelvis and socket displacement across tiers 0 → 1 → 2 → 1 → 0 | 0 mm | 0 mm |

All 200 people crossed the moving threshold of 0.55 m/s. In each profile 9,953 rider presentations exceeded that threshold. Of these, 2,676 turned at least 0.02 radians in one tick, 6,386 were on slopes of at least 0.05 radians and 1,612 did both. The largest slope was 16.13 degrees. The same sweep observed 96 starts and 61 stops across the speed threshold. See `timeline.motion.buckets` for separate seat, stirrup, rein, slope and yaw records. These counts include reset presentations for speed and slope. The adjacent-pivot tests below exclude resets.

The moving height metric includes gait bob. The fixed-tick check isolates camera distance. These are socket measurements. They do not establish skin or garment clearance. A separate hold check compares 640 boot and 160 hoof pivots at each of the five camera distances. A previous build moved a heel by 27.80 mm during a paused zoom because the solver re-applied a correction. The renderer now reuses a consecutive live palette when the simulation tick, sub-tick phase and animation clock are all unchanged. All five observations recorded zero travel in both profiles.

The opening cast used five nonempty groups, 206,880 instanced vertices, 202,960 indexed triangles and 1,679,872 bytes of current and previous palettes. The renderer still stores one palette pair per submitted instance. Sharing a pose across phase bins and reducing the number of evaluated joints at distance remain possible optimizations.

### Four fixed banner views

At tick 184 the test selects each owner's first formation in stable order. It puts a 43-degree camera 4.9 m along the standard's normal and 0.35 m higher, aimed at the rest cloth centre. The test counts only fabric in the isolated projection and its matching frontmost IDs in context. The pole and fittings are excluded. It compares the 95th and fifth percentiles of linear HDR luminance over visible fabric using `(Y95 + 0.05) / (Y05 + 0.05)`.

| Standard | Visible / projected, both profiles | Visible | Standard contrast | Compact contrast |
|---|---:|---:|---:|---:|
| Oak | 9,400 / 9,539 | 98.54% | 2.90 | 2.95 |
| Sun | 10,002 / 10,002 | 100% | 2.61 | 2.52 |
| River | 9,739 / 9,739 | 100% | 2.44 | 2.51 |
| Thorn | 9,184 / 10,414 | 88.19% | 3.25 | 3.27 |

All four slots carried their assigned emblem. Each shot met the fixture's 80% visible area, 500 visible pixels and 1.5 contrast thresholds. Pairwise distances between mean linear RGB values normalized by their channel sums exceeded 0.05. Occluder 2036 covered 139 Oak pixels and 2037 covered 1,230 Thorn pixels. These measurements catch occlusion, collapsed colour or missing insignia bindings. Human recognition, UI, audio and visual approval still need their own G5 evidence.

### Contact motion

The compact cast solver holds a grounded pivot across adjacent presentations, limits abrupt changes in facing and releases the pivot into a recovery step. Hooves rotate about the support patch at the sole. The human solver preserves authored leg twist, lowers a shared pelvis by up to 66 mm and aligns both ends of each boot with their terrain samples. During a tight turn the boot rolls onto its loaded end before the ankle reaches its twist limit. Pitch returns to the clip during toe-off. Cuts, backward time, gaps above six ticks and skipped slots discard contact history. These corrections are confined to real-time presentation. Offline film timing is unchanged.

Measure horizontal travel only for a moving actor at or above 0.55 m/s when the same pivot is within 12 mm of the terrain on both frames. The reference and corrected counts differ because the corrections change clearance and release timing.

| Pivot | Prior qualifying samples | Prior p95 | Current samples | Current p95 | Current maximum |
|---|---:|---:|---:|---:|---:|
| Hoof | 13,791 | 0.393 mm | 13,739 | 0 mm | 0.00382 mm |
| Boot heel or toe | 32,465 | 2.748 mm | 40,483 | 0.509 mm | 13.29 mm |

The prior build was `004198d17774656dad08`. No qualifying pivot in the current sweep exceeded 20 mm. Three boot samples exceeded 10 mm. They occurred at tick 141 on tag 156, tick 256 on tag 161 and tick 264 on tag 109. Peak penetration fell from 4.44 mm to 0.00179 mm. All pivots were above 12 mm in 862 of 9,914 moving mount frames and 12,463 of 39,430 moving foot-soldier frames. These measurements use calibrated joint offsets. Use the [posed bounds and skeleton diagnostics](visual-diagnostics.md) for mesh-level investigation.

The fixture also measures the largest distance from the initial planted position over an entire consecutive contact interval. Its `timeline.motion.supports` report separates excursion from total path length and records the worst intervals and single steps. It found 5,528 boot intervals with a median duration of seven ticks and a 95th-percentile excursion of 4.66 mm. The maximum was 13.27 mm. The 1,903 hoof intervals had a median duration of six ticks, a 95th-percentile excursion of 0.00191 mm and a maximum of 0.0153 mm.

### Streaming coverage

The [clustered geometry run](clustered-geometry.md#measured-examples) separately audits indirect commands, asynchronous requests, projected error and the published worker.

Every delayed region had a valid nonempty fallback and a valid refined range. The cooker keeps tiny generated replacements whole when the detailed geometry takes at most 16 KiB and fits a shared 256 KiB allowance. This preserves the alpha cards in small thickets. The eleven permanent regions had identical projected IDs before and after loading.

The stricter test isolates each delayed region at tick zero twice, using the same camera, light, wind and pose. It counts refined pixels farther than five pixels from the silhouette edge in the Chebyshev metric and asks how many lack the same parent ID. A repeated prototype contributes one camera sample. Scattered placements can share a tag, especially forest and highland groups.

| Page | Regions | Standard uncovered / checked | Compact uncovered / checked |
|---|---:|---:|---:|
| Arcade | 3 | 2 / 37,278 | 2 / 37,260 |
| Village | 10 | 939 / 130,332 | 939 / 130,332 |
| Imports | 4 | 753 / 333,016 | 728 / 237,988 |
| Canopy | 2 | 566 / 5,994 | 15 / 2,035 |
| Outcrops | 1 | 0 / 19,905 | 0 / 19,905 |
| Total | 20 | **2,260 / 526,525** | **1,684 / 427,520** |

All 20 regions drew. This baseline differed on 0.429% of Standard and 0.394% of Compact interior samples.

#### Follow-up after recovering missing source faces

The [paired WebGPU comparison](clustered-geometry.md#opaque-coverage-follow-up) also reran the full G10 route on privately recooked scenery with the same authoritative world and orders. The following table uses the original simultaneous page transition and cameras. It retains all 20 regions and every shared render ID.

| Page | Standard uncovered / checked | Compact uncovered / checked |
|---|---:|---:|
| Arcade | 0 / 37,278 | 0 / 37,260 |
| Village | 0 / 130,332 | 0 / 130,332 |
| Imports | 25 / 333,016 | 0 / 237,988 |
| Canopy | 566 / 5,994 | 15 / 2,035 |
| Outcrops | 0 / 19,905 | 0 / 19,905 |
| Total | **591 / 526,525** | **15 / 427,520** |

The 25 residual import pixels belonged to the `coping` view of shared ID 1003. This ID also labels vegetation. Changing only the imports page resolved all 25. Across five bearings the same joint transition left 111 misses in that shared ID and the isolated imports-page transition left zero. Foliage coverage remains incomplete. The independent wall stress set also found residual misses at low angles.

All 268 presentations, 272 identities, 40 moving mounts, 10,720 pairs and 44 indirect-command audits per profile passed again with no ledger issues. Replay hashes matched. The 95th-percentile boot and hoof displacement stayed at 0.509 mm and 0 mm. The temporal and contact caveats below still apply.

### Temporal response and replay

The route visits the river, saddle and cloth under fog. At each stop the camera pans without a cut, then holds at one simulation instant. The test compares the temporal output against the matching bilinear HDR input sample using the actual jitter. A separate numerical reconstruction checks 653 temporal blends per view, including depth rejection, neighbourhood clipping and motion. Mean error stayed below 0.000051 in the compressed colour metric.

The residual is the largest absolute channel difference after mapping nonnegative intensity `x` to `x/(1+x)`. A departed pixel previously belonged to a cast object whose frontmost ID then changed. Retained pixels exceeded 0.05 at every sampled hold of 0, 2, 5, 9 and 16 frames. The same-phase comparison checks output after 16 and 48 holds to distinguish lasting scene edges from temporal changes.

| Test | Standard | Compact |
|---|---:|---:|
| River samples inside the projected water footprint | 10,973 | 11,103 |
| Cloth pixels in banner inspection | 11,995 | 11,995 |
| Departed saddle / banner pixels | 29,763 / 20,533 | 29,369 / 20,532 |
| Retained input residuals, saddle / banner | 1 / 1 | 1 / 1 |
| Departed pixels changing by more than 0.05 from hold 16 to 48 | 0 | 0 |
| Worst same-phase change, saddle / banner | 0.0193 / 0.0122 | 0.0151 / 0.0144 |

The river count uses unprojected geometry depth and the reference river footprint. That pan contained no departed cast pixels. This finite sample leaves two high-contrast input residuals per profile. It cannot establish an absence of ghosting under every path or dynamic resolution setting.

Each draw preserved the authoritative digest. Seeking to zero, advancing without rendering and restoring the recording agreed on roster identity and the tick-268 digest `c9de4771c0e83770302835f58aa94668ce3ac2e6311c353e9a511d7b130b665b` for both profiles.
### Reconstruction follow-up across five games

[Development player 200](evidence/temporal-200.json) keeps more history on supported subpixel edges with a stationary camera. It reduces history as motion and reactivity rise, bounds the correction by the local HDR range and resets on a camera cut. It uses the existing five current-frame texture samples. Optical flow and gameplay scripts are unchanged.

[Reconstruction test](../tests/reconstruction.mjs) compares the settled image and four points of a 4.2-pixel camera pan with a separate integration of eight full-resolution, unfiltered jitter samples at each camera. Luminance uses `Y/(0.18+Y)`. Contrast is the mean absolute horizontal and vertical luminance difference relative to that reference. Stationary variation uses all eight adjacent phase pairs, including wraparound. Every scene ran at 640 × 360 and tick 12. The nine rows cover five full-size views, Compact court, hall and orbit at 80%, and Standard coast at 82%. The hall and orbit were held out during tuning.

| Mean of nine cases | Original | Detail pass | Filtered |
|---|---:|---:|---:|
| Stationary variation, RMS | 0.01236 | 0.01469 | 0.00917 |
| Pixels changing by more than 0.05 | 1.072% | 1.409% | 0.614% |
| Still reference error, RMS | 0.02605 | 0.02568 | 0.02217 |
| Pan reference error, RMS | 0.03063 | 0.02945 | 0.02914 |
| Still contrast retained | 81.40% | 91.25% | 90.05% |
| Moving contrast retained | 70.80% | 77.90% | 78.34% |

Stationary variation fell 37.6% against the detail pass. The Compact hall regressed by 0.000205 in that metric. The largest still contrast loss was 5.25 percentage points on the Compact court. Reference error improved on all nine views, both still and moving. This is a comparison of three complete development clients. [The report builder](../tests/reconstruction_report.py) checks source hashes, camera, dimensions, tick, simulation digest, cut reset and case sets before comparing.

On the 268-frame battle route the twelve temporal holds covered three cameras, two profiles and both jitter settings. Each retained group had at most two pixels. With jitter enabled, Standard retained five saddle and six banner pixels and Compact retained two and six. With jitter disabled both counts were zero. No departed pixel changed by more than 0.05 between holds 16 and 48. The largest mean blend reconstruction error was 0.000059. All four runs retained the tick-268 digest above. These checks measure a finite set of paths. They do not cover every animation, display rate or resolution.
