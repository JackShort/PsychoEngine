# Building a complete game with the base engine

G17 uses the Witchlight reference game. It exercises a third-person character, authored foliage, an animated environment, indirect lighting, audio, portable UI, a streamed level transition, an objective, an ending and a restart. No plugin, kit or custom engine build is needed.

Run the [public authoring and browser check](../tests/base-game.py) from the engine directory, with the approved local Witchlight project assets present. Choose a new folder.

```sh
python3 tests/base-game.py target/zero-plugin
```

The script creates a blank project and a new service root. It reads only the existing game's licensed asset records and their content-addressed data. It imports the files through `workspace.import`, runs the [scene author](../examples/programs/witchlight.psy), gameplay and JSX/CSS sources through the public CLI and builds a standalone export. No downloads occur. A clean state avoids borrowing a plugin or registry from a global cache.

## Recorded trial

The [evidence](evidence/base-game/report.json) identifies build `d0b41014337735e591fa` and the hashes of the unmodified executable, player Wasm, game source and authoring program. Both the initial and final project locks, global install lists, guest inventories and registry lists were empty.

- Native and browser routes passed the ascent. The [ordinary control sequence](../tests/witchlight.mjs) started at the [forest shrine](evidence/base-game/wood.png), cast the first spell, crossed the [arch](evidence/base-game/approach.png), entered the [summit](evidence/base-game/summit.png) and lit the beacon. The [result](evidence/base-game/returned.png) appeared at tick 638 and restart returned to the first level.
- The player decoded four sounds. The final rolling 180-frame window had a median of 8.34 ms and a 95th percentile of 9.97 ms. This short window is specific to the test device. G7 covers full performance qualification.
- A separate read of the same build through an authorized development instance observed tick 46 on GPU frame 54. It reported 13 core passes including indirect light, particles and atmosphere. The extension report was null, with no plugin passes or allocations. The static launch also passed the independent check for privileged attachment hooks.

**Visual assessment.** The forest uses overlapping branches, light through mist, contrasting warm stone and blue light from the spell. The summit opens the view toward a brighter horizon and gives the beacon a clear silhouette inside the arch. The character loses fine detail in shade and the distant ocean meets the sky along a conspicuous bright line. The captures preserve those limitations. These observations are separate from the functional assertions.

## Sky and live attachment regression

A [fresh project](evidence/base-game/sky.json) built with the revised sky and the parallel loader produced build `25e5ca5ed9eaf147bf3b`. In the [new summit view](evidence/base-game/sky.png), the largest change in row-average luma at the ocean horizon dropped from 19.62 to 1.93 on a 0–255 scale. This measurement uses the same region in both 1280 × 750 captures, columns 20–143 and rows 240–255, with weights 0.2126, 0.7152 and 0.0722 on the RGB values. The character still loses fine detail in shade.

The standalone game reached the end and restarted. A subsequent development launch initially failed because its observer expected the game class in the worker’s outer scope. Binding to the same player module fixed observation on the unchanged export. The live read paired tick 45 with GPU frame 51, 13 passes and no guest allocations. The independent [standalone test](../tests/standalone.mjs) and the [four import cases](../tests/live-worker.test.mjs) passed.
 
## Preserving materials across levels

Build `bc2022132e6e375c54f6` took the same blank-project route with 20 existing Fab records, 272 verified files and empty global and project plugin inventories. The development frame at tick 46, frame 55 recorded 13 core passes and no extension allocation. The browser finished and restarted on both profiles. The [collected measurements](evidence/base-game/residency.json) include the binaries, individual texture transfers, network requests and terminal ticks.

A tower's fine stonework was disappearing when the next level reused the material at a different texture-array index. [The player](../crates/player/src/materials/retain.rs) checks the full cooked digest and interpretation flags, then copies matching mip chains into their destination slots. Standard inherited 30 complete 512-pixel layers and Compact inherited 28 complete 256-pixel layers. On each profile, 26 were reindexed. [The control test](../tests/witchlight.mjs) found no repeat high-resolution request for those slots.

Compare the stonework on the right in the [earlier transition](evidence/base-game/residency-before.png) and the [revised transition](evidence/base-game/residency-after.png). At the same camera pose, the average absolute difference between adjacent luma samples increased from 0.453 to 0.763 in columns 937–1009 and rows 32–248. This is a local measure of contrast. The two playthroughs used different tick numbers, so the comparison excludes the moving player and effects. Dark areas of the arch still lose surface detail.
## Measured movement

The [Witchlight program](../examples/programs/witchlight.game.psy) now uses the built-in motion graph for travel, with explicit actions for casting and celebration. The [paired route](evidence/sdk215/motion.json) verifies identical root positions and transition timing across 539 ticks in each profile. Both builds retained 20 approved asset records and byte-identical credits. See the [reproduction procedure and remaining mesh error](locomotion.md#checking-two-movement-policies). These checks require no extension package.
