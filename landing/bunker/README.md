# Psycho Engine landing page

Try the live demo at [psychoengine.ai](https://psychoengine.ai/).

From the repository root, build the site with Node.js 22 or newer and serve it locally.

```sh
node landing/bunker/engine/build.mjs site
python3 -m http.server 4184 --bind 127.0.0.1 --directory target/bunker/site
```

Open [the bunker](http://127.0.0.1:4184/). Scroll to burn the fuse. Return visits start on the flaming logo, and scrolling up takes you back into the room.

The static site in `target/bunker/site/` uses the cooked PsychoEngine export in `player/`, the finished Baku movie and stills in `media/`, and the repository favicons. The build requires no package install, Blender session or texture downloads. Rerun the first command after editing the page in `engine/`.

For a new player export, copy the contents of its build directory into a fresh `player/` folder. Omit gzip sidecars and keep only the Brotli version wherever both exist. The site build restores plain files unless the manifest marks them as Brotli-only, as it does for the bunker geometry. Keep the credits and license notices with the export.

The [Cloudflare configuration](../../wrangler.jsonc) serves `target/bunker/site/` at `psychoengine.ai` using Workers Static Assets. The build checks that each file fits Cloudflare’s 25 MiB limit.

## Hosted layout and caching

Publish the complete `site/` output together, including `_headers`. The entry page revalidates at both `/` and `/index.html`. The `host-*`, `player-*` and `media-*` directories each have a separate SHA-256 prefix calculated from their paths and final bytes. Only these versioned URLs are immutable for a year. Rebuild after edits, even when the engine build ID is unchanged. A CSS edit leaves the player and movie URLs intact. A worker edit changes the player URL and all its relative imports together.

With the CLI built from this checkout, verify the **hosted player** printed by the site build. This checks the reduced player distribution, including compressed-only assets. Use plain `./pe verify` for a complete export with gzip sidecars.

```sh
./pe verify --hosted target/bunker/site/player-* --profile static-25mib
node --test landing/bunker/engine/{site,controls}.test.mjs
```

The Node test builds isolated releases and checks cache invalidation, headers and asset references. To exercise the player and media in Chromium, run `./scripts/with-env node landing/bunker/engine/check.mjs` with the local server above running. The Python server serves files without applying the host's `_headers` rules.

## Scene authoring

A Blender 5.3 scene made with Baku 0.7.4. The working file is `private/Bunker-Rations.blend`. Open it once in a new named Baku session, then use that session for edits. The entrance camera is active. The eight Quixel maps and three dried blood masks are packed into the file. The earlier scene with the wooden crates remains in `private/Bunker.blend`.

## Live PsychoEngine render

Run these commands from the repository root with the local transfer files, the finished Baku reveal below and `cwebp` available. The generated project, render receipts, PNG and web player live under `target/bunker/`. To view an existing export, only the last command is needed.

```sh
node landing/bunker/engine/build.mjs import
node landing/bunker/engine/build.mjs reference 2048 1
./scripts/with-env node landing/bunker/engine/relight.mjs
node landing/bunker/engine/build.mjs effects
node landing/bunker/engine/build.mjs capture 1920 1
node landing/bunker/engine/build.mjs web
node landing/bunker/engine/build.mjs close
python3 -m http.server 4184 --bind 127.0.0.1 --directory target/bunker/live
```

Open [the bunker](http://127.0.0.1:4184/). To test the running export with Chromium, run `./scripts/with-env node landing/bunker/engine/check.mjs`. It checks the loader, artwork, WebGPU renderer, fuse movement, automatic playback, cancellation, title animation, repeat visits, narrow screens, reduced motion and fallback.

## Fuse and automatic reveal

Scroll down to burn the fuse or up to lengthen it. The full scroll distance is 1.2 viewport heights. The SDK previews `fuse.progress` while the simulation is paused. Reaching the end commits the final value and sends `bunker.ignite` once. The shader reads both from `@params` and uses ticks since ignition for the flash. At the bottom, the live PsychoEngine shader flashes for 240 ms and the silent Baku shot starts automatically. Scrolling back up past the last 2% cancels playback, resets the movie and restores the fuse at the current scroll position.

The first successful load sets `psychoengine.bunker.visited` in local storage. A return visit on the same origin starts with the fully lit title. A fresh browser profile or a browser that blocks storage starts in the bunker.

The camera stays at 63.48° while the fuse changes. Keep the camera and baked lighting reference in sync if you reframe the shot. The live view and the Baku reveal share one centered 16:9 frame on all screens. The room is hidden once the video is opaque. Extra space around the shot stays black.

The 24 fps Baku movie plays through the frozen blast and the turn out of the door. The final decoded frame stays underneath the title effect so the concrete keeps its brightness. WebGL 2 ignites the logo from 48 sites over four seconds, then keeps the fire, smoke and embers alive. The last frame also supplies a coverage mask and the still for return visits.

The repository link catches fire at 12 points on the icon, letters and frame. It shares the title’s flame colors, turbulence and spark bursts. The opening flames die down within 2.5 seconds. Hover or keyboard focus reignites the scratches and keeps them burning until the pointer and focus leave. The sparks fire once per ignition. The 75% artwork retains the full click area. The footer links to @jackodashs on X.

Reduced motion holds the beacon and spark clocks still, cuts directly from the fuse to the title and disables the fire. Browsers without WebGPU scrub a 31-frame interior instead. Without WebGL 2 the title remains still.

The 14 mesh groups use native material shading and four local lights. Baku bakes base colour, tangent normals from the original bump and displacement inputs, roughness and metalness. The floor and shell stream 1024 px detail tiles. Other meshes use standard tiles or plain materials. The 2048 px lighting atlas occupies the remaining detail budget. Both the cord shadow and the sparks are rendered after the room lighting pass.

The atlas is specific to the entrance viewpoint. Baku samples the room with and without the flash, excluding the animated cord. `reference` captures PsychoEngine's response before installing the effects. `relight.mjs` packs colour gains relative to that response and the additional light from the beacon. The shader projects those gains onto the room and varies the beacon contribution over time. Regenerate the lighting when moving props, the camera position or the lights.

The loading message shares hand-drawn paths with the carved floor in `glyphs.js`. The white underline on black tracks worker progress. Run `node landing/bunker/engine/build.mjs page` to build the host and package frames and site icons from `assets/favicons`. Serve the generated HTML, CSS, JavaScript, root icons, `bunker/rupture.mp4`, `bunker/*.webp` and the build directory from `export.json` together. The generated project lives in `target/bunker/spatial`.

### Regenerate the local transfer from Baku

Use a fresh disposable session. These operations join meshes and replace materials in memory. Keep the packed source intact.

```sh
session="bunker-export-$(uuidgen)"
transfer="$PWD/target/bunker/transport"
mkdir -p "$transfer"
ba --session "$session" session.open --path "$PWD/landing/bunker/private/Bunker-Rations.blend"
ba --session "$session" script landing/bunker/inspect.js
ba --session "$session" script landing/bunker/engine/transport.js --root "$transfer"
ba --session "$session" render.frame --frame 13 --samples 48 --width 2304 --height 1296 --path "$transfer/idle.png"
ba --session "$session" render.frame --frame 1 --samples 48 --width 2304 --height 1296 --path "$transfer/pulse.png"
ba --session "$session" script landing/bunker/engine/prepare.js --root "$transfer" --timeout_ms 240000
for maps in '{"floor":2048,"shell":2048,"aisle":1024}' '{"bundle":1024,"cases":1024,"hatch":1024,"bunks":1024,"panels":1024,"pipes":1024,"litter":512,"food":1024}'
do
  ba --session "$session" script landing/bunker/engine/bake.js --root "$transfer" --timeout_ms 240000 --params "{\"dir\":\"$transfer\",\"maps\":$maps}"
done
ba --session "$session" script landing/bunker/engine/export.js --root "$transfer" --timeout_ms 240000 --params "{\"dir\":\"$transfer\"}"
ba --session "$session" session.shutdown
```

## Shot

The floor lettering uses hand-drawn chisel paths based on the repository banner. The cut geometry is applied to `Marked slab`. The hidden original cutter is retained. The prop, beacon, cord and ember are in separate collections.

The Blender timeline is 24 fps. Scrub from frame 1 to 121 to shorten the cord. Seek backwards to restore it. `Fuse • length` and the three strands use bevel end factors. `Ember • scroll` follows the same arc-length samples. The preview keys the beacon every 24 frames. The live player pulses on elapsed time while the curve follows scroll progress.

The two open ration cases sit to the left of the entrance. The cases and spoiled meals are in collections 19 and 20. The aisle, hatch wall and return wall use individual masks on their concrete materials. Camera movement and changing light preserve the position of the stains.

## Local preview

From the repository root, use an unused session name. These commands assume the local working file exists.

```sh
session="bunker-$(uuidgen)"
ba --session "$session" session.open --path "$PWD/landing/bunker/private/Bunker-Rations.blend"
ba --session "$session" script landing/bunker/inspect.js
ba --session "$session" render.frame --frame 1 --samples 48 --width 2304 --height 1296 --path "$PWD/target/bunker/Rations.png"
ba --session "$session" render.sequence --frame_start 1 --frame_end 121 --frame_step 2 --chunk_size 61 --width 1024 --height 576 --samples 8 --fps 12 --out_dir "$PWD/target/bunker/ration-frames" --encode_mp4 "$PWD/target/bunker/Rations.mp4"
cp landing/bunker/preview.html target/bunker/scroll.html
ba --session "$session" session.shutdown
```

Open `target/bunker/scroll.html` locally. Scrolling or using the range input seeks through 61 stills. The light is baked into each frame for this staging test. No web player is required.

## Source and materials

The JS files are Baku Psychoscript rounds, using the shared helpers in `studio.js`. For reconstruction, start with an empty 1920 × 1080 session at 24 fps. Run each of the following once in order, stopping on any error.

1. `room.js`, `prop.js`, `lettering.js`, `look.js`
2. `concrete.js` with a `maps` parameter giving the absolute private texture directory
3. `scroll.js`, `hall.js`, `stores.js`, `decay.js`, `finish.js`, `air.js`
4. `pack.js`, `deserted.js`, `grade.js`, `inspect.js`, `save.js` with an absolute `path` parameter on the last call
5. From that saved milestone, run `rations.js`, `spoilage.js`, `traces.js`, `blocking.js`, `tin-labels.js` and `inspect.js`. Save the updated shot as `private/Bunker-Rations.blend` using `session.save`.

The two [Fab Standard License](https://www.fab.com/eula) Professional texture sets are by Quixel Megascans. The authoring files use the 4K BaseColor, Roughness, Bump and Displacement JPEGs from each archive.

| Material | Archive SHA-256 |
| --- | --- |
| [Old Concrete](https://www.fab.com/listings/c0038c61-372b-4d11-85ad-7bc088a60130) | `f4c2254ada326a3953af65306cb15c397999b33744e96ddff9f6934951b26302` |
| [Cast In Situ Concrete](https://www.fab.com/listings/ddfda3c1-ea43-456b-af9b-8a98c4158c79) | `4d878606eea9c5d328da2c5da6c126901cab56693b16125430c439693fd78ae3` |

Keep the packed Blender file and source maps private. Local acquisition receipts and renders live under `target/bunker/`.

## Final fire, smoke and fragments

Open `Frozen-Turn.blend` from the checkpoint below. Run `reveal-flare.js` and `reveal-smoke.js` once in order and save as `Flashover.blend`. The emission uses object-space turbulence. Two low-albedo volumes sampled from the same frozen instant form the smoke above the blast. The figure stays behind the wide flame.

Render frames 1–139 at 1600×900, 24 fps and four samples into `target/bunker/reveal/flashover/flame`. Copy the original wide frames 80–142 from `turn/wide` to `flashover/wide`. The first wide frame is frame 140 on the extended timeline.
Open `Flashover.blend` in a new Baku session, run `reveal-rupture.js` and save as `Rupture.blend`. Only the focal chamber changes. On frame 4 the bundle splits into 28 torn sections, fragments of paper and bindings, and pieces of the lamp. The fragments freeze from frame 13 through 86, then continue outward.

Render frames 4–108 to `target/bunker/reveal/rupture/flame` at the same resolution and sampling. Copy frames 1–3 and 109–139 from `flashover/flame` into `rupture/flame` and copy `flashover/wide` into `rupture/wide`. Preserve the source frame numbers. Build the silent movie before packaging the page.

```sh
ba edit conform --project target/bunker/reveal/rupture --size 1600x900 --rate 24/1 --args @landing/bunker/reveal-flashover-cut.json
ba edit verify --project target/bunker/reveal/rupture
ba edit sheet --project target/bunker/reveal/rupture
```

The movie includes a 12-frame hold. The page build reads the current Baku master from `rupture/masters/current.json`. The page renders the ignition, smoke and embers on the letters live.

## Frozen explosion and continuous turn

Open the `Bunker-Reveal.blend` checkpoint below. Run `reveal-turn.js`, `reveal-billow.js`, `reveal-heart.js` and `reveal-rim.js` in order, passing the absolute reveal directory in `params.dir`. Save as `Frozen-Turn.blend`. The three additional static volume samples use frames 10, 17 and 23 of the same local gas cache. The camera follows a continuous path through the jamb and around the suspended blast. The first 108 frames replace the 48-frame reverse-angle opening from the previous cut.

Render frames 1–108 at 1600×900 with eight samples into `target/bunker/reveal/turn/arc`. Copy unchanged frames 49–142 from `final/flight` to `turn/wide`, preserving the frame numbers. From the repository root run

```sh
ba edit conform --project target/bunker/reveal/turn --size 1600x900 --rate 24/1 --args @landing/bunker/reveal-turn-cut.json
ba edit verify --project target/bunker/reveal/turn
ba edit sheet --project target/bunker/reveal/turn
```

The intermediate SDR master is `target/bunker/reveal/Frozen-Turn.mp4`.

## Wide shot checkpoint

Open the `Last-Bunker.blend` checkpoint below, run `reveal-lintel.js` and save as `target/bunker/reveal/Bunker-Reveal.blend`. It moves the surviving rows down to the top of the opening in the P. Individual fragments fall from that edge. Render frames 1–142 into `target/bunker/reveal/final/flight` at 1600×900 with eight samples. Use the 24 fps cut for the site.

```sh
ba edit conform --project target/bunker/reveal/final --size 1600x900 --rate 24/1 --args @landing/bunker/reveal-web-cut.json
ba edit verify --project target/bunker/reveal/final
ba edit sheet --project target/bunker/reveal/final
```

Keep the last PNG for the title. The 31 interior stills are sourced from `target/bunker/reveal/inside`.

## Through the door checkpoint

The earlier draft is `target/bunker/reveal/Last-Bunker.mp4`. The scene is saved alongside it as `Last-Bunker.blend`. Keep the packed assets and the adjacent gas cache local.

Open the `Open-Cells.blend` checkpoint described below in a fresh Baku session. Run these scripts once, in order, and save under the new name.

1. `reveal-hatch.js` restores the ceiling and lights and opens a physical passage in the far wall. The camera crosses the threshold at eye level and cuts to the reverse view on frame 24. It continues on the same axis and uses lens shift to frame both words.
2. `reveal-tiers.js` stands the layout upright and sets up temporary room geometry. The last block sits in the opening of the P.
3. `reveal-gallery.js` reorients the blast through the opening and sets the final pullback speed.
4. `reveal-blackout.js` trips the lights in the damaged block and scatters fragments.
5. `reveal-bunkers.js` replaces the temporary rooms with pressure-door bunkers. Eight immediate neighbors instance the original chamber until the blast reaches them. Two of those doorways have a shadow figure. Distant rows use a simplified version of the entrance. The sky is black.
6. `reveal-desolation.js` adds service pipes and loose cables, adjusts the entrance lighting and balances exposure during the pullback.

Render frames 1–142 to a fresh `bunkercut/hatch` folder at 1024×576, 18 fps and four Cycles samples. Copy the opening interior sequence to `bunkercut/inside`. From the repository root run

```sh
ba edit conform --project target/bunker/reveal/bunkercut --size 1024x576 --rate 18/1 --args @landing/bunker/reveal-door-cut.json
ba edit verify --project target/bunker/reveal/bunkercut
ba edit sheet --project target/bunker/reveal/bunkercut
```

The silent cut has 31 opening frames, 142 moving frames and a 32-frame hold. Copy the verified SDR master to `Last-Bunker.mp4`.

## Original aerial checkpoint

The local shot is `target/bunker/reveal/Open-Cells.blend`. Its gas simulation uses `target/bunker/reveal/gas/frame_####.vdb`. Keep the packed source and simulation local. The opening uses the original chamber with the ceiling removed. The focus room is in the negative space of the P. The remaining concrete rooms are simplified instances with a shared interior plan. The camera sees a black world.

`reveal-logo.js` traces the banner strokes and tests the centre of each room against their contours. `reveal-cells.js` lays out the open blocks, rubble and initial camera track. `reveal-inside.js` links the original chamber and refines the rise. The motion is rendered in Baku only. The existing WebGPU scene ends at the bundle.

For a fresh build use a new 1024×576 scene at 18 fps. Generate the 66-frame OpenVDB sequence using Baku's fireball scenario with the explosion preset at preview resolution 80. Run `reveal-field.js`, then `reveal-move.js` with the absolute reveal directory as `params.dir`. Save the scene beside the gas folder and open that checkpoint in a fresh session to register the volume. Run the heat, grade, fire, spall and cells scripts in that order. Append the collections named at the top of `reveal-inside.js` from the packed interior via `asset.load`, then run that script.

Render exterior frames 1–100 into `ascend`. Copy the interior sequence from `ration-frames` into `inside`. The 18 fps Baku Edit plan in `reveal-cut.json` uses 31 interior frames and holds the last aerial for 32 additional frames.
