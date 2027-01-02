# Hand-over from the Mac, 2027-01-02

For reading only, not for main. Beside this file: `plan-trace-parts.md` (with the decisions), `plan-test-runner.md`, `two_compilers.py`.

## State in one table

| Piece | Repository | Branch, commit | State |
| --- | --- | --- | --- |
| Engine step to venom-v23 | engine | `venom-v23-step` 98be78d3d | Works. Held until "everything as code" is on main |
| Script tests with Python 3.9 | engine | `mac/python-39` 4f7ce6cad | Done, already in the engine step |
| Repairs of the modeler | engine | `mac/modeler-fixes` 4aa4532aa | 13 of 15 in, 1 already on main, 1 open. Not on main |
| Plan: traced pictures, part by part | engine | `handover/plan-trace-parts` bcf576277 | Approved. Newer copy here. No code |
| Cache trimming | compiler | `mac/cache-trim` 1bb1c4597 | Done, tested on macOS and Windows. For v24 |
| Progress of test runs | compiler | `mac/test-progress` 03623cd1f, on top of `mac/cache-trim` | First of three parts nearly done, the others begun |
| References in a `T` under a written `from` | compiler | `mac/box-from` 9dc44d5bc | Unfinished idea for v24 |
| What an element holds makes no cell of a lent slice read-only | compiler | `mac/own-proven` 9ae473b24 | Unfinished, for v24. Compare programs before and after first |

## 1. Engine step to venom-v23: `venom-v23-step` 98be78d3d

Holds main 08dd77692, `mac/python-39`, the new pin in `scripts/venom.pin` and `VENOM_TOOLCHAIN` in `packages/pe-script/src/compile.blood`. Nothing else differs from main.

Checked, all on macOS arm64:
- Whole `scripts/check.sh` on main 9552726e2 with the pin: 6,147 tests picked, 6,145 passed, 1 failed, 1 skipped. The failure was a wrong count in the test itself (194 commands, there are 195), the same with v22. It is repaired on main.
- What came in up to e6b040358, `check.sh --changed`: 1,058 of 1,058. Two script tests failed because of Python 3.10; repaired by `mac/python-39`.
- What came in up to 08dd77692, `check.sh --changed`: 1,818 of 1,818, types, lint, guards and the seven script tests too. That is the commit above.
- Two recorded rounds of `witchlight`, `ascent` and `spark`: the same state at the end with v22, with v23, and in the game exported with v23 (386593c3f8cddff4 at tick 539, f0d39c412db333d5 at tick 164).
- Pictures of `witchlight` at 960 x 540, ticks 0 and 300: traced with 256 samples, v22 and v23 give the same pixels. Drawn pictures are the same too, except that one of two v23 runs differed at tick 300 by 1 in 29 of 2,073,600 values. The second run was the same as v22. So a drawn picture isn't always the same to the bit, whatever the compiler. Nobody has looked into why.

**A correction.** My first report of the round `ascent` "with v23" was wrong: `target/release/engine` was still the one built with v22. The numbers above come from a program that names venom-v23. After a change of the pin, run `scripts/build.sh`; `check.sh` doesn't rebuild that program, and `./pe` doesn't say that it is old. That would be worth a small repair.

Not run: `soak` and `gpu-bench` (the script leaves them out), Windows, Linux.

Next: take in main once "everything as code" has landed, run `check.sh --changed 98be78d3d`, then land. Everyone runs `scripts/get-venom.sh` once. The examples' asset data isn't in the repository, so an export needs `examples/<game>/assets/data` from a checkout that has it.

## 2. Repairs of the modeler: `mac/modeler-fixes` 4aa4532aa

On main 08dd77692; a trial merge with 61edbf86d has no conflict. Made from `handover/modeler-fixes`.

| Old commit | New | How |
| --- | --- | --- |
| f5a294fc5 | none | Left out, main has it as 0d7426ba1 |
| d68f96b8f finest picture | 004ec8b9f | As it was, one test more |
| 2808b80b2 first touch | 84e67a3f0 | Early stop is `nearest_to` in `blend.blood` |
| fb424b1ac every thread | 0fa0cc51d | Decision is `heavy(weights)`, two tests more |
| b4d4f51f2 every refused part | 2588e2733 | As it was |
| f88fe83b1 fine line | e10782a6d | As it was |
| 951c416cb cage on every core | abdf6363f | As it was: 13.8 s before, 8.5 s after, same result |
| 321ac3daf blend closes | 0f2e76b55 | As it was; its test also uses `Contour.gaps` |
| 10dece68b file from outside | 17d787257 | As it was, main lacked it |
| 098cf0e13 surface to its end | 0e363792b | As it was |
| 868b8a6f4 `finer` parts | cb8403e27 | Also works with the newer `sharedVertices` |
| 0a8003ed0 too many masks | f58762487 | Counts as the modeler does; before, it could refuse models that are fine |
| 9d3a4fb84 thin blend | 6a66b4b08 | Decision is `missing()`, with the test it lacked |
| 2d9b99541 sides at a fold | 4aa4532aa | As it was |
| df786256d line over a thin place | none | **Not begun.** A trial merge has no conflict |

The swallowed error in `lint_assets.blood` is repaired in 9bd0ae349: a texture that can't be read is named with its reason. The cap went from 11 to 10.

Checked with v22: kernel 272 of 272, recipes 28 of 28, the modeler's tests for the changed places, guards 13 of 13. Every taken-over test was shown to fail without its repair, except the two new ones of 0fa0cc51d and the added one of f58762487.

Not run: the modeler's whole package, `check.sh --changed`, a type check of `packages/engine` since cb8403e27 and of `targets/pe` since f58762487.

Next: 1. merge main; 2. `df786256d`, read `trace.blood` against e10782a6d and check that `trace_eased` reaches the answer; 3. the three tests that haven't been shown to fail; 4. type check of engine, modeler and `targets/pe`, then the modeler's package; 5. `check.sh --changed`.

## 3. Path tracer: the order I recommend

`plan-trace-parts.md` has the design and, at its end, the decisions.
1. The scene `slit` alone. If the old rule doesn't fail there in the engine, the smallest share isn't worth its price.
2. Remove `PainterPath`, in its own commit.
3. `handover/tracer-fits`, together with the repair of `path.start`, which leaves out a project's own materials, plugins and volumes.
4. `handover/tracer-hidden-skin`.
5. Cut persons and fitted masks.
6. Parts that stop one by one. Take the pictures to compare with after step 5, since 3 to 5 change pictures.
7. Characters in `scene.lint`, then the five `spatial` commands, then the 21 decals in a small room.

Faults found by reading, each to be confirmed by a test first:
- A noise goal can end a picture after 4 samples, and `path.step` changes where it stops.
- An unknown `op` with `pathTrace` gives a simple picture from the processor as if it were the traced one.
- `GpuPathTraceSession.create` doesn't check the card's limit for the sums buffer, though the docs promise it.
- `setupMs` is never written, so the model commands always tell 0.
- The merged film report takes `done` from the first moment alone.
- `render.capture` doesn't keep the camera.
- `scene.lint` measures figures in their modelled pose, calls equal paint in one plane flicker, and refuses a single name in `allow`.
- `docs/port-status.md` lists capture and path tracer as missing.

`surface_flow` would plug in here: lines at `packages/kernel/src/organic/trace.blood` (`laid()`, `Track`) and `patch.blood`; curvature at `kernel.check.Body`, which has neighbours, normals and sides, and marks folds with `doubtful`; a new operation beside `.Trace` in `packages/recipe/src/document.blood`.

## 4. Cache trimming: `mac/cache-trim` 1bb1c4597, for v24

Two commits on `venom` 1aff807c9. A command trims its own store once it has answered, finished test blocks go during a long run, a store in use stays, and whatever stays is named with its reason.

Checked: 66 of 66 tests of `compiler/drive/cache`; `compiler/drive` 2,285 run, 2 of them skipped, nine over the 30-second limit while three suites ran at once, all nine pass alone; `emit` 1,262, `query` 1,230, `syntax` 576. Windows confirmed the six points by hand and the five new tests.

Open:
- The build memory inside a store (`k2-cache`, 1.3 to 2.6 GB here) only goes with the whole store.
- Builds of the standard library and the editor service don't trim at their end.
- Nine older tests in `cache_tests.blood` are off on Windows: two pass there, six fail, one doesn't build.

## 5. Progress of test runs: `mac/test-progress` 03623cd1f

`plan-test-runner.md` has the design. Three commits:
1. 207cf609f: one reporter, each child told as it ends, lines on stderr. 206 of 206 tests passed, but a few lines changed after that run. Next: `progress_tests` and the lint comparison, then it is finished.
2. 71978b76c, WIP: says at once why a block of tests can't be built. Compiles, its tests are missing and nothing has run.
3. 03623cd1f, WIP: limit by processor time, one file, `std/sys/work_limit.blood`. Compiles, nothing uses it.

Not begun: `std.test.waiting`. Measured before the change: `compiler/runner` from the cache, ten runs, mostly 7.3 to 8.3 s, up to 21 s under load. After: not measured.

Open decision: the limit as a field of `std.sys.Command` (every run call has to honour it) or as an argument of `run_capture_batch_each` alone. I lean towards the field.

Worth knowing:
- A missing library is already named before anything is compiled, since 8d7527f91.
- `proc_pid_rusage` on macOS gives a child's own time and that of the children it has waited for, in mach units, until the child is reaped.
- A name that isn't bound refuses the whole request, not single tests.
- `docs/guide/testing.md` has 40 bytes left under its cap, `docs/compiler-workflow.md` has 10.

Whole suites needed at the end: `compiler/drive`, `compiler/emit`, `compiler/query`, `std`.

## 6. The refusals with two compilers in one cache

Not begun. Measured with `two_compilers.py` (it expects a folder `rel/n23` with the second compiler beside it; change the paths at its top):

| At the same moment | Refused | Wrong answers |
| --- | --- | --- |
| v22 and v23, one cache, one project | 75 of 480 | 0 |
| One compiler, one cache, one project | 12 of 480 | 0 |
| v22 and v23, one cache, separate projects | 8 of 480 | 0 |
| v22 and v23, a cache each | 2 of 240 | 0 |

What they say: "this store is pinned to another or unavailable std-store", "source was superseded by a newer owner", "the compiler store could not be read", "the compiler query engine is unavailable". The two controls in the middle only had the second one. My idea: a store that belongs to one compiler, so that two never write to one, and a command that waits for its turn or begins again instead of refusing when a newer one has taken the source over.

## 7. Smaller things for the compiler
- Two old findings of `kaizen --strict`: the version probe with `python3 -c` in `tools/bootstrap-venom.sh` (lines 125 and 127), and `std.Cow`. Agreed for `Cow`: `edit` keeps its name and gets a mark "copies when shared" that the gate accepts. For `get`, first count its uses and propose a name.
- The `bwc` test of `-m` fails with `LC_ALL=C`; it should set the language itself.
- `pty.kill_and_close` fails now and then under load, with v22 too (1 of 25, v23 3 of 25).
- `http.tls`, "cancels stalled handshake read and write", wants a write to return within 500 ms on the clock. It failed once under heavy load, then passed 24 of 24 times with each compiler.
- v24: the second check should compare references that are handed over together, or a test build should check it at run time. A small build spends 0.17 of 0.94 s on cleaning up at its end.
- `mac/view-field-writes` is unsound. Never merge it.

Compiler branches that can go once you agree, because venom-v23 has their work in another form or they were given up: `mac/v23`, `mac/v23-final`, `mac/v23-next`, `mac/v23-wip`, `mac/v23-packages-run`, `mac/points-a-b`, `mac/missing-libs`, `mac/view-trait-ops`, `mac/element-move`, `mac/own-fixes`, `mac/slot-release`, `mac/view-field-writes`, `own-fixes`, `own-fixes-handover`, `windows/cache-prune-finding`. Look at `mac/gate-dates` first. I compared none of them line by line with `venom`. Keep `mac/cache-trim`, `mac/test-progress`, `mac/own-proven`, `mac/box-from`.

## 8. Found, and written down nowhere else
- Small tiles of a picture are probably read as if they were the whole picture in more places than the repaired one: `plugins/importers/src/` (`measure_levels.blood:52`, `own_pictures.blood:114`, `prepare_surface.blood:34`, `model_maps_material.blood:368`), `plugins/terrain/src/author_scene.blood:410`, `plugins/fluid-studio/src/author_report.blood:23`, `plugins/path-tracer/src/baked_eval.blood:269` and `451`, `packages/engine/src/materials.blood:172`, `material_tiles.blood:438`. `art.decode_finest_tile` would repair them. Read, not run.
- `finer` isn't stored with a model, so a later `model.levels` or `model.morphs` forgets it.
- The count of masks includes materials that a recipe makes and doesn't use.

## 9. Not begun, as ordered
Sky pictures up to 8,192 wide, `handover/body-reach` with the balance, `contact`, `surface_flow`, `handover/carry-all`, progress of a model build over MCP.
