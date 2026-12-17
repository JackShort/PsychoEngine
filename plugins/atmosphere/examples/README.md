# Weather studies

**Breakwater** follows a squall moving west to east through a small port. **Pine Pass** follows accumulating snow and reversing wind on a mountain road. Both games use [one world script](weather.game.psy), one set of [camera controls](locations.py) and the [weather preset library](../presets/README.md). All geometry comes from the example. No assets, network services or connected agent are required during play.

Press Enter to start. C cycles among the lookout, open gauge, shelter, surface and cloud views. F starts or cancels a flight through the cloud bank. L reduces the lightning flash to 8%. The first strike is scheduled about ten seconds after starting. For a low-flash launch, set the preset's `configure.flashGain` to 0.08 before building.

## Run

Use an installed SDK and a clean official plugin checkout with `ENGINE_HOME`, `ENGINE`, `NODE_LIB` and `CHROMIUM` set as described by the SDK. The package should already be built. Run from the Atmosphere plugin folder. Choose fresh writable directories. The fixture uses a private state directory per game.

```sh
python3 -B tests/browser.py /tmp/breakwater --place harbour
python3 -B tests/browser.py /tmp/pine-pass --place mountain
python3 -B tests/browser.py /tmp/two-decks --place harbour --layers 2 --active-only
python3 -B tests/observe.py /tmp/breakwater live cinema flight
python3 -B tests/observe.py /tmp/pine-pass live cinema flight
node tests/recover.mjs /tmp/breakwater
node tests/recover.mjs /tmp/pine-pass
python3 -B tests/evidence.py /tmp/breakwater /tmp/pine-pass /tmp/two-decks --out /tmp/weather.json
```

The first command exports three standalone games. Open the verified distribution in `blank/dist/active` via a local HTTP host. The other two folders contain the control game and its restored equivalent after removal. The two-layer study adds an upper deck to the port. Standard permits two layers. Compact draws one. When two layers and a local weather region overlap, the field can reduce its grid from 7 × 5 × 7 to 6 × 5 × 7. Read `status.resolution`, `status.requested` and `budget.limited`.

Use `--native-only` to stop before opening Chromium and `--reuse` to verify existing exports. `--quick` covers setup, two early ticks and three views. `QUICK=1` omits Compact. Short runs cannot substitute for the full comparisons.

## Evidence

Each tag has a JSON receipt with source hashes, feedback state, the measured sound mix and deterministic inputs. Reads see the last committed tick. In Breakwater the open gauge reads rain 0, 0.9, 0, 0 at game ticks 2, 602, 1202 and 1203. Wetness persists after removal of the passing region. The covered site stays dry. At the same position and time, trilinear grid interpolation can differ from the analytic local sample. The test compares the grid to the actual core weather separately.

The `active/{standard,compact}/frames.json` files associate each image with its camera, native-matched state, submitted GPU frame, HDR probes, device report, private plugin resource descriptions, counts of participating precipitation and texture statistics. Surface samples use 12 stratified strips, four scanlines each. Counts are diagnostics of the cosmetic effect. They do not measure real rainfall. A dry deck after removal should restore the original HDR probes. The comparison file also records exact image equality.

The fixed-workload sample advances one simulation tick per rendered frame after 18 warm-up frames. It measures 48 frames starting just after tick 480. Standard uses 1280 × 720, Compact 768 × 432. CPU timing combines the game step and draw submission. Browser GPU timings follow submitted frame IDs. Below 95% timestamp coverage the harness attempts a queue-drained repeat, keeps the original and marks the selected run. Pass intervals can include driver and copy costs. Memory is the renderer estimate. Use `profile.measure` on target devices for release qualification.

Live observations capture the real player with elapsed simulation ticks, interpolation, matched GPU counters, input and camera changes, and a detach and reconnect. Offline sheets use the same recordings at exact tick centres. The device-loss trial destroys the fixture's own GPU device and explicitly reopens the exported renderer with the saved game. It verifies the restored snapshot, gust packet, surface records and counters. Automatic browser recovery is outside this trial.

## Play the field assignment

The station variant keeps the original camera study as a separate project revision. The [project upgrade](watch.py) adds a measurement gauge, receiving console and responsive controls through `ui.set`. The [walk script](walk.psy) chooses a fixed, unobstructed route, changes speed with local snow, wetness and headwind, and records the committed field tick at both ends. The distributed game uses the compiled portable UI. It needs no local tools during play.

From the plugin directory, use fresh output folders. Both exports are ordinary browser games.

```sh
OUT="$(mktemp -d)"
python3 -B tests/station.py "$OUT/port" --place harbour
python3 -B tests/station.py "$OUT/alpine" --place mountain
node tests/station.mjs "$OUT/port" "$OUT/alpine"
python3 -m http.server 8765 --bind 127.0.0.1 --directory "$OUT/port/blank/dist/station"
```

Open `http://127.0.0.1:8765/` on the local machine. Switch `port` to `alpine` in the server command for Pine Pass. Press Enter or tap **Start watch**. The bright button suggests the next action. The storm advances in simulation time. An early read in the harbour arms the gauge until rain reaches 50% or the squall midpoint passes. A late trip can collect a clear-weather sample.

| Key | Action |
| --- | --- |
| A | Leave the shelter and walk to the exposed instrument. A new trip clears the last filed reading. |
| Space | At the gauge, log one sample. The dial follows the preset's open site. The HUD reports the observer's location. |
| D | Bring the sample back. A green line appears when the protected console accepts it. |
| C or F | Leave the assignment for another viewpoint or fly through the cloud bank. A restarts the route. |
| L | Toggle reduced flash intensity without changing strike timing. |

The displayed percentage measures the strongest precipitation channel in normalized game units. The recorded control departs at tick 320 and samples on 538, observing committed tick 537. It should file rain 0.90 at the harbour or snow 0.88 on the pass, and 0 under shelter. A second read at tick 540 must keep the original sample. The harbour also tests a read on tick 206 while the gauge is still dry. The three additional observations are in `early.json`. The fixed route seeks backward and forward and compares seven full browser states and digests against native observations. The second half of the browser test launches the distribution unmodified. It uses actual keys, clicks and emulated touch input at SDK-inspected hit points on 1120 × 630 and 390 × 742 layouts and checks for script errors or external requests. Read `station.json`, `route.json` and `game/report.json` beside the captures. The real-time run and the recorded route have separate clocks.

### Play without the plugin

Use the same [controls](watch.py) and [route](walk.psy) in a blank project. From the plugin directory run the following commands.

```sh
OUT="$(mktemp -d)"
python3 -B tests/core.py "$OUT/clear"
python3 -B tests/core.py "$OUT/rain" --rate 0.63
python3 -B tests/core.py "$OUT/snow" --place mountain --rate 0.46 --cycle
node tests/station.mjs "$OUT/clear" "$OUT/rain" "$OUT/snow"
python3 -m http.server 8765 --bind 127.0.0.1 --directory "$OUT/clear/blank/dist/station"
```

The optional `--rate` sets a rain fraction in the harbour or a snow fraction on the pass. The project writes a weather transition at tick 1 lasting 60 ticks. The default dry game makes no weather change. A gauge can report dry weather immediately. It waits for a moving squall only when the provider is active.

Without the provider, the station samples the core atmosphere at the observer. The project uses the preset's axis-aligned shed bounds to exclude precipitation under the roof. This is a gameplay shelter test. It does not mask the renderer's built-in precipitation. The core field exposes a signed scalar. The station records `scalarWind`, labels vector velocity **N/A** and applies no directional headwind. The absent vector, hail and per-surface masks have explicit availability flags and null values. The core path leaves walking speed independent of localized deposits.

The optional `--cycle` runs the clean game, installs and samples the provider in a disposable project, replaces the script with its core branch, removes the package and repeats the same actions. Both runs must agree at every checkpoint, including a seek back to the reading and a return to flight. Inspect `cycle.json`, `route.json` and `game/report.json`. Browser tests check the active extension list, renderer packages, providers, controls and observed values. The exported game contains no weather plugin.

## Reproduce the extended weather report

Run the complete controls and studies with the same SDK, player and package. The report compares manifest hashes. Use a full Chromium WebGPU build with timestamp support for GPU timing. The film and live tests need local loopback access. Keep the generated project folders in place through all stages.

```sh
OUT="$(mktemp -d)"
python3 -B tests/weather.py --report "$OUT/field.json"
python3 -B presets/check.py --export --report "$OUT/direction.json"
python3 -B tests/browser.py "$OUT/breakwater" --place harbour
python3 -B tests/browser.py "$OUT/pass" --place mountain
python3 -B tests/browser.py "$OUT/decks" --place harbour --layers 2 --active-only
for place in breakwater pass
do
  python3 -B tests/observe.py "$OUT/$place" live cinema flight
  node tests/recover.mjs "$OUT/$place"
done
python3 -B tests/evidence.py "$OUT/breakwater" "$OUT/pass" "$OUT/decks" --out "$OUT/weather.json"
python3 -B tests/bank.py "$OUT/light"
node tests/bank.mjs "$OUT/light"
python3 -B tests/rates.py "$OUT/breakwater" "$OUT/pass"
python3 -B tests/echoes.py "$OUT/breakwater" "$OUT/pass"
python3 -B tests/studies.py "$OUT"
```

Open the generated `index.html`. The sliders compare the original games with weather at matching poses. Each raw readback stays beside its source image. The report records six open versus sheltered checks covering rain, snow and hail on Compact and Standard. It expects nonzero visible impacts, blocked attempts and no impact on the covered receiver. These are shader diagnostics. Use the field samples for gameplay.

The cloud study freezes the cloud clock and compares daytime and moonlight along the same flight. It measures density variation and distant occlusion, returns to the starting pose after a hard cut and checks a repeat PNG. Moving the bank, changing erosion and resuming deformation exercise the shape and lighting caches. The second layer is an explicit benchmark override. Ship with one layer unless the full project meets a declared two-layer performance budget on target hardware.

The 24 and 60 fps shot lists align their exposure centres with the existing 30 fps studies. Replay audits compare every authoritative tick and event, including those outside the selected frames. Each thunder master spans five game ticks at 48 kHz, with the cue starting at sample 1600. The verification compares WAV hashes, checks clipping and queries repeated frames in a different order. The separate 343 m delay test belongs to the preset suite. Cloud character, readable movement and the appearance of wet and snowy materials still need human review.

## Meridian and cloud controls

Meridian is a small interactive wind study. From the source registry with the attached package, a reviewed SDK and the SDK's Playwright environment, run the following in the plugin root. Keep outputs outside the package.

```sh
OUT="$(mktemp -d)"
python3 -B examples/meridian.py "$OUT"
python3 -B tests/tower.py "$OUT"
for scene in meridian tower
do
  node "tests/$scene.mjs" "$OUT/$scene"
  COMPACT=1 node "tests/$scene.mjs" "$OUT/$scene"
done
node tests/meridian-play.mjs "$OUT/meridian"
```

Serve the build folder named by `meridian/route.json` over localhost. Start with Enter or **Read the wind**. R reverses circulation, X stops or resumes it, D hides or reveals dust and C cycles the bridge, arcade and crown. Tap the corresponding buttons on a phone. The inner reading is tangential speed in metres per second. The [project script](meridian.game.psy) turns four sampled velocities into angular motion at four radii. Each sample steers a whole ribbon of luminous dust. The motes share that ribbon's motion and do not solve individual trajectories.

Inspect `recipe.json` and `route.json` under each scene. Meridian checks the one-tick handoff from command to sampled wind, rest and retracing in fourteen observations. The second study compares four cloud shapes at fixed extent and three taller recipes at matched camera poses. It changes the anvil and erosion settings separately, revisits prior states and compares image bytes after a cut. Inspect the transitions between silhouettes and the textured interior as well as the readbacks. These comparisons use still camera samples and a fixed atmosphere clock.

### Flight-height morphology

Volume detail scales in metres when the authored height rises from 0.41 to 0.90 times the geometric mean of the lateral diameters. The orientation turns continuously and extreme aspect ratios clamp to the 64 × 40 × 64 grid. A tall tower uses a central updraft, eight overlapping seeded cells, a spreading crown and small dry channels. The camera, sunlight and translation can change without rebuilding density. Extent edits require a density refresh. Optical density alone changes lighting. The CPU field still reports the broad authored envelope.

For interior checks and an optional encoded traverse, use the tower export from the preceding section. Run these commands in the package root.

```sh
export SCAN_ROOT="$OUT/review"
PROFILE=1 node tests/strata.mjs "$OUT/tower"
PROFILE=1 COMPACT=1 node tests/strata.mjs "$OUT/tower"
node tests/traverse.mjs "$OUT/tower"
MOON=1 node tests/traverse.mjs "$OUT/tower"
```

Each output directory uses the player build ID. The Standard and Compact scans inspect optical depth at three heights and five bearings. Each ratio compares horizontal and vertical root mean square differences, taking equal angular steps on rays that travel at least 160 metres before meeting geometry. The script tests three spacings. A value above one indicates greater variation in the horizontal direction. The 0.68 to 1.38 range is a regression check for these three seeded tall fixtures. Thin decks have a different orientation by design. Compare the flight visually at normal speed.

The optional profile uses 18 warm frames, 48 measured frames and eight drain frames. The first camera travels through stationary weather at tick 20. The second advances simulation after tick 34, rebuilding deforming clouds. A readback after submission limits queue depth and stays outside CPU submission timing. Missing GPU timestamps remain null. These are isolated workload measurements. Check the extended report for the full weather-on and weather-off comparison.

The traverse samples a six-second camera ascent at 24 fps while weather stays at tick 14. Each view comes from the WebGPU player. Browser WebCodecs encodes the resulting images into a VP8 WebM. This optional playback copy checks visual continuity without changing the simulation clock.
