# In-engine VFX clips, flipbooks and timed particle caches

The VFX package compiles shots into public `film.plan` arguments. The engine replays the sealed game, samples the effect at each shutter time and renders the actual scene. A second package operation can pack committed PNG artifacts into a flipbook or run the fixed-step evaluator to produce a camera-independent particle cache.

[24 fps](evidence/falls-24.webm) · [60 fps](evidence/falls-60.webm) · [Matched timing and image checks](evidence/qualification.json)

![Six camera-matched frames with extruded gutters](evidence/falls-atlas.png)

## Use the installed package

Inspect `plugin.package.inspect` and `plugin.tools` for the exact installed release. Grant only its reviewed permissions. Call `plugin.cook` with `id:"vfx"`, the installed `sha256`, the project `revision`, `method`, `args`, the required `files` and a fresh `requestKey`. The same request works from Psychoscript, CLI and MCP. The RPC tool names appear in the active tool list. Tool results include private file handles, fuel and memory costs.

Use exactly one source, supplied by `args.effect`, `args.preset`, or a file such as `{id:"source",document:"falls"}`. Supply the current effect digest in `args.expected` to reject stale edits. For the playback environment include `args.dependencies`, a map of up to 32 SHA-256 digests. For example, pin the build manifest, player, package, camera script and command log. `args.expectedBake` checks a previous output digest against the newly computed product. Changed inputs, cameras or pixels invalidate a bake. The artifact store's own digest and the file's SHA-256 are different identifiers.

### Direct a clip

Set `method:"clip"`. This example returns a 24 fps replay of a single source interval from two angles.

```js
const i=ctx.input
const r=await call("plugin.cook",{
  id:"vfx",sha256:i.release,revision:ctx.revision,method:"clip",
  files:[{id:"source",document:"falls"}],requestKey:ctx.task+"/clip",
  args:{expected:i.documentSha256,dependencies:{release:i.release},
    clip:{width:512,height:288,fps:24,temporal:3,spatial:1,warmup:2,
      shots:[
        {id:"front",firstCenter:121,frames:24,eye:[0,1.62,3.4],target:[0,1.48,0],fov:56},
        {id:"angle",firstCenter:121,frames:24,eye:[-2.7,1.7,3.5],target:[0,1.48,0],fov:56}
      ]}}
})
const clip=r.report.clip
if(i.recording.ticks<clip.minimumTakeTicks)throw Error("Take too short")
const plan=await call("film.plan",{...clip.filmPlan,
  build:i.build,revision:ctx.revision,recording:i.recording,requestKey:ctx.task+"/plan"})
return {plan:plan.id,clip:r.files.metadata.id}
```

`firstCenter` is a source tick, including the fractional part. The first exposure must have room for its leading half frame. Each shot samples the same sealed take at 60 logical ticks per second. The default physical shutter is 1/120 second. Set `clip.exposureMs` within the frame period to override it. The example uses a 36 mm sensor width. `fov` is vertical in degrees. `focusMeters` defaults to the target distance. `aperture` defaults to 4. The public film plan can subsequently use full keyframed tracks.

The clip request returns a plan. Use `film.render`, `job.wait`, `film.verify`, `film.replay` and optionally `film.encode` for delivery. The [agent harness](cinema.py) exercises that flow.

### Bake PNG frames

[atlas.psy](atlas.psy) is a complete agent example. It requests a preview sweep, checks the sampled tick, GPU frame, required passes and supported particles, then submits the retained image artifact IDs and hashes to `plugin.cook` with `method:"bake"`. An optional `plugin.bake` call creates a new private PNG asset. The source document and original assets remain editable at their own revisions. Missing required passes stop the script before the asset operation. [agent.py](agent.py) provides the input values, exercises that failure and captures a matched closed-flow control.

Use `args.atlas` with these fields.

| Field | Meaning |
|---|---|
| `camera`, `firstCenter`, `fps` | Lens and source times matching the supplied images. Camera must be supplied for final assembly. In the sweep script choose an integer tick interval. |
| `width`, `height`, `frameCount`, `columns` | Tile dimensions, number of frames and grid width. |
| `padding`, `anchor`, `bounds` | Extruded gutter width in pixels and normalized placement within each tile. Origin at the top left. Bounds are left, top, right, bottom. |
| `alpha` | Display sRGB with `opaque` or straight RGBA. All supplied alpha values must equal 255 when opaque. |
| `loop` | Half-open frame interval. Seamless movement depends on source frames. |
| `images` | PNG input IDs in order. Omit to request a layout plan. |

A native assembly accepts up to eight input files total including any source document. It rejects output above 524,288 pixels, oversized PNGs, animation or mismatched tile sizes. A layout plan allows up to 256 frames and 4096 pixels per edge. Page longer clips with multiple calls. The current study has a baked backdrop. The [visibility mask](evidence/falls-mask.png) records pixels whose largest RGB8 difference from the closed control reaches 8. Occlusion, scene lighting and postprocessing affect this measurement. Projected sprite area estimates are recorded separately. Fragment overdraw remains unmeasured.

### Sample particles from another camera

Supply `method:"bake"` without an atlas. For this fixture, pass `args:{params:{flow:2},seconds:4,cache:{tickOffset:1}}` and a file named `source` referencing the editable `falls` document. Tick 1 in the scene reserves the handle. Tick 2 corresponds to the first simulation step. Page with the returned `report.bake.next` as the next `cache` object until null. Each page replays deterministically from the start, with a default page length of 60 steps and limits of 360 rows and 4 MiB of packed data. A dense scene may exhaust fuel first. Use shorter requests or capture the live committed channels.

The fixed-step reference uses an empty environment and a single instance. Missing scene providers, failed custom modules and invalid particles reject the cache. Use [capture.mjs](capture.mjs) as the live-take reference for authored scenes, dynamic controls or external providers. The cache preserves visible particle state, independent of camera culling. It does not include per-view shading, lights, the simulation's hidden state or procedural renderer resources.

Each active record is 80 bytes little endian. Words 0–13 are float32 center XYZ, age, velocity XYZ, life, linear tint RGBA, width and stretch. Words 14–15 hold uint32 render flags and particle ID. Words 16–19 hold float32 previous center XYZ and rotation. Frames use the exact count and byte offset from the manifest, including empty frames. At fractional time, use the ceiling tick and interpolate from previous to current center. Paused rows stay fixed.

[playback.mjs](playback.mjs) runs in the browser or Node. Read the exact artifact bytes using `artifact.read` slices, and provide `metadataSha256` from `files.metadata.metadata.sha256`. The readers reject changed source pins and corrupt media.

```js
import {openCache,openAtlas,projector} from './playback.mjs'
const cache=await openCache(cacheHeader,cacheBytes,cachePins)
const points=cache.sample(121.25).particles
const toPixel=projector({eye:[-3,1.7,3],target:[0,1.5,0],fov:56},512,288)
const projected=points.map(toPixel).filter(p=>p?.inFrame)
const atlas=await openAtlas(textureHeader,pngBytes,texturePins)
const sprite=await atlas.bitmap()
atlas.draw(context2D,sprite,0.25,256,144)
sprite.close()
```

## Reproduce a qualification

Run from the engine root with the public CLI, Wasm player and Chromium harness available. Use a fresh private output directory, a local package and a matching sealed export. The imported helper in `tests/falls.py` uses the repository's public CLI test harness. `NODE_LIB` must resolve `pngjs` and Playwright. All rendering and mixing stay on the machine.

```sh
out=target/vfx-bake-study
python3 -B plugins/vfx/build.py --out "$out/package"
python3 -B plugins/vfx/tests/falls.py "$out/package" "$out/source"
python3 -B plugins/vfx/bake/cinema.py . "$out/source" "$out/film" \
  --engine target/release/engine --from-plugin --package "$out/package"
node plugins/vfx/bake/capture.mjs . "$out/film" standard
node plugins/vfx/bake/capture.mjs . "$out/film" compact
python3 -B plugins/vfx/bake/agent.py . "$out/film" --engine target/release/engine
node plugins/vfx/bake/qualify.mjs "$out/film"
```

The saved study used package `b95b79f4…`, build `14bd42da341f5c67bc48` with the 179 player and a local 180 CLI. The preview sweep used host 180b. The [qualification record](evidence/qualification.json) pins those product inputs. It reports the actual source times, captures and errors, including the final single-frame return to the first camera.

Both film ledgers matched all 243 states. A separate replay sampled the plugin buffers at all 510 shutter times in each of Standard and Compact on the same Apple Metal adapter. It compared rows after a backward seek, another angle, and replay from a saved checkpoint. Across the two rates, 25 common centers and 75 subframe times agreed on exact logical states and published rows. Independent frame jitter and grain produced a worst mean image difference of 2.124 RGB8 levels against the declared 8-level threshold. The CPU authoring pages matched all 6,110,800 committed bytes from ticks 2–242 in both profiles. The six source PNGs matched every pixel of the baked tiles and gutters.

The browser-side shutter probes are a parallel measurement on the same sealed scene. The film receipts certify their own replay digests and pixels. The harness does not infer draw counters from beauty images or claim that the renderer sampled a hardware fragment counter.
