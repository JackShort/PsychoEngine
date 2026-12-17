# Alder Bend

The woodland scene has two independent presentations. [Grove](grove.psy) creates the original camera study, with short contact sweeps and [calendar controls](grove.game.psy). It remains the benchmark for the control, active and uninstalled worlds. [Care](care.py) adds a field assignment, responsive game controls and articulated scenery to another revision. The [project script](transect.psy) handles the task and the two moving subjects. All changes use public scene operations, Psychoscript and `ui.set`.

## Play the field assignment

Use a built plugin checkout, the installed SDK and its documented WebGPU browser setup. Export `ENGINE_HOME`, `ENGINE`, `PIN`, `CHROMIUM` and `NODE_LIB` as for the [full studies](../README.md). From the Vegetation directory choose a fresh output folder.

```sh
OUT="$(mktemp -d)"
python3 -B tests/tending.py "$OUT/grove"
node tests/tending.mjs "$OUT/grove"
python3 -m http.server 8765 --bind 127.0.0.1 --directory "$OUT/grove/tending/dist/active"
```

Open `http://127.0.0.1:8765/` on the local machine and press Enter or tap **Enter grove**. The game runs independently of the authoring tools. The first highlighted control opens a clearing on the right bank. The next sows it and starts a faster growing season. New recruits must appear and at least 80% of the loss must be replaced. The clock pauses when this happens. A canopy returning to full size takes longer than recruiting a new plant.

| Key | Action |
| --- | --- |
| D | Disturb plots inside the 8 m clearing and start a new count. |
| G | Sow and toggle growth. In the task, wait for the count to recover before pressing it again. |
| Space | Pause aging and select the next calendar preview. |
| C | Cycle through five views. |
| F, V | Track the walker or cart across the grass. Start another pass at any time. |
| W | Toggle a gust shared by the pennant and the tree line. |
| T | Compare dry, wet and snowy foliage without advancing growth. |
| R | Retire the landmark and replace its standing collider. Restart to restore the tree. |

The two presentation rigs follow the existing kinematic actors and query terrain elevation. The crossing script sweeps 12 grass stations along the path. These examples only require the Vegetation package. Contact, wind and harvesting are intentionally selectable independently.

## Inspect the run

`station.json` identifies the control revision, upgraded revision and verified build. It also records button placements and actions from two repeated `ui.test` runs at each viewport. `route.json` contains input ticks, the recording and native states. The fixed route changes season three times, opens the clearing on tick 78 and sows on tick 98. Expect 128 occupied plots before disturbance, 110 after it and 126 on recovery, with a target of 125.

The browser test compares twelve digests and complete script states. Inspect `game/frame-274.png` and `game/frame-494.png` for the two subjects. Both bends should return to zero by ticks 414 and 597 respectively, with the distant station unaffected. The native proof seeks from tick 693 to 274 and back and checks both digests. The second browser run opens the distribution without instrumentation, starts from the menu and uses keyboard, pointer and emulated touch input at 1120 × 630 and 390 × 742. `game/report.json` links the observations to captures by hash. Real-time frames in that run are independent of the fixed schedule.
