# Plan: parts of a traced picture stop one by one

Base: main at e6b040358. Three pieces land first: models split as finely as a picture needs (`tracer-fits`), hidden sheets of skin (`tracer-hidden-skin`), cut persons and fitted masks. Everything below was read, not run: no build and no engine test. The only thing run is a small simulation of stopping rules (point 3).

## 1. How a picture is made today

1. `pwe_handle_capture` and `pwe_trace_picture` (`targets/author-worker/src/preview_worker_capture.blood`) read `pathTrace` and call `gpu_path_trace_view` (`gpu_path_tracer_host.blood`). That captures the triangles, builds the hierarchy and makes a `GpuPathTraceSession` (`plugins/path-tracer/src/gpu_path_session.blood`).
2. `GpuTraceRun.trace` (`gpu_trace_run.blood`) is the one loop for stills, film moments and `path.step`. It packs bands of rows into jobs of about 50 ms (`PathPace`), with one job waiting behind. Each band is a dispatch of `path_trace` (`path_trace.wgsl`): one sample for every pixel in it, added to `pt_sums`.
3. **Noise** is measured on the card by `path_noise` (`path_show.wgsl`): one row for each 16 x 16 part. `compute_path_noise` (`path_tracer_pace.blood`) makes **one mean** of all parts. The loop looks after 4 samples, then every 8, and at the end of each step. It stops the **whole picture** when the mean is below the goal (`done: "noise"`). Otherwise it ends with `"time"` or `"samples"`.
4. After that: `clean` (`path_clean.wgsl`) with `denoise`, the display, the passes, `sample_path_points`, and `format_path_status_json`. All of them divide by **one** sample count.
5. **Film:** `cinema_moment_options` (`targets/pe/src/cinema_shutter.blood`) makes each moment of the shutter a capture of its own: its share of the samples, its own sample offset, goal times the root of the number of moments. `cinema_trace_beauty` merges the reports.
6. **Interactive:** `GpuInteractivePathSession` keeps the same loop and session on a device of its own. `temporalDenoise` smooths after each step, with one count for all pixels.
7. **Processor path:** `path_tracer_cpu*.blood` is a reference for tests. It takes a fixed number of samples and has no stop. Two more processor tracers have a stop of their own for the whole picture: `render_traced` (`baked_picture.blood`, used by tests) and `PwPathTracer` (`preview_worker_path.blood`, see faults). None of them needs this feature.

## 2. What the old commits did

- **425bad01f** The feature. Each part is split like a chessboard into two halves with counts of their own. The noise of one half decides about the other, the 3 x 3 parts around count too, nothing stops before 64 samples, looks come after each further quarter. A list and a table at the end of the sums tell the shader what goes on. *Fits:* the rule, the halves, the room at the end of the sums, the filter and points with counts of their own. *Doesn't fit:* its switch has the number that `PT_SWITCH_TEMPORAL` has now, its loop knew no job waiting behind, and it let `timeLimit` alone change pictures.
- **388ff2f01** A small picture took several samples a job and ran past the first look. *Fits as a rule:* a job never goes past a look. **1cd93efaa** The last parts take many samples in one job, so that a large card stays busy. *Fits,* with today's limits `PT_JOB_MS` and `PT_LONG_MS`.
- **a92f6998d** A second place in the same entry point that traces a sample made every picture up to a tenth slower. *Fits as a rule:* one call in each entry point. It also has the measurements used below.
- **951612e91** Tests a goal on a view that can reach it. Its lesson stays: a dark part with the edge of something bright can take all samples and still miss the goal.
- **f5f202e6a** The film test reads the frame's own report. *Fits.*
- **d077eb062** A switch for tests of the real-time renderer. It has nothing to do with parts, and I found no such switch in today's engine. Leave it out.

## 3. The design

**Nothing changes without `noise`.** Such a picture takes today's loop, entry point, buffers and report.

**Measure.** As today: the root of a pixel's squared error over the light of its part, plus 5 % of the picture's mean light. It is taken for each half of a part and not averaged over the picture.

**Candidates for the stopping rule:**

| Candidate | Judgement |
| --- | --- |
| A part's own variance, looked at often | This is the trap. Stopping on what was measured gives a wrong mean (Kirk and Arvo 1991; Tamstorf and Jensen 1997). |
| Two halves **in time**, compared (Dammertz, Hanika, Keller, Lensch 2010) | Better, but both halves of a part miss a rare light together. The authors say themselves that it holds only if at least one such path has come. They start with large blocks for that reason. |
| Two halves **in space**, each judged by the other | No direct say in its own stop. An indirect one is left: a hit keeps the other half going, which later keeps this one going. |
| Neighbours count | Strong where the rare light covers several parts, as behind glass. No help where it lies in one part alone. |
| A minimum, and looks at fixed counts | Cheap. 64 samples in 3 x 3 parts are 147,456 paths. |
| Clean at two looks in a row; a floor from the brightest path seen anywhere | The first hardly helps and takes about 20 % more samples. The second is right, but one bright dot makes the whole picture wait. |
| **A smallest share** (new) | No part has less than an eighth of the samples of the part with the most. Costs at most an eighth of an even picture. |

No rule can be safe for every scene without knowing more about it (Bahadur and Savage, quoted in Bayer, Hoel, von Schwerin, Tempone 2014). So the aim is a chance to miss that falls as the picture goes on.

**Simulation** (336 parts, made-up light, goal 0.1, 150 runs, at most 4,096 samples). It shows the error in the light of the parts with rare light, and the mean samples:

| Rule | Rare light over many parts | Rare light in single parts |
| --- | --- | --- |
| Own variance, looks from 4 on | -2.02 % (+-0.03), 915 | -2.9 % (+-0.3), 75 |
| Old rule: halves, neighbours, 64 | +0.005 % (+-0.009), 1,709 | **-2.3 % (+-0.2)**, 218 |
| The same with a sixteenth as smallest share | -0.003 % (+-0.009), 1,768 | -1.0 % (+-0.2), 396 |
| **The same with an eighth** | -0.004 % (+-0.009), 1,881 | **-0.1 % (+-0.2)**, 668 |

The old rule solves the case it was tested on and not the single part. That is why I add the smallest share. The simulation is a model (sums of parts, not pixels, and the old rule only nearly as it was). It proves nothing about the engine. Point 5 does that.

**Chosen rule.** A half goes on while one of these holds, until it has `samples`:
1. it has fewer than 64 samples (in film the larger of 16 and 64 divided by the moments);
2. its noise is above the goal. Noise = root(max(variance of the other half, mean variance of the other halves in the 3 x 3 parts) / own count) / (light of the other half + 5 %);
3. it has less than an eighth of the samples of the half with the most.

Looks come only when a round is over. In a round each open half takes a quarter more samples, at least 4. A half that had stopped goes on again when a later look says so. The decision reads only samples, never the clock, so the same settings give the same picture. How `path.step` cuts the work does not matter: a step may end inside a round, but it adds no look.

**Buffers.** Two regions at the end of the sums buffer, so no new binding (all 8 storage buffers are used): a table with both counts of each part (16 bytes a part) and the list of one job (8 bytes a half: which half, how many samples, its first sample). The noise buffer doubles. At 3840 x 2160 these are 32,400 parts: 0.5 MB + 0.5 MB + 1 MB, beside 133 MB for the sums.

**Work.** A second entry point, `path_trace_parts`, is started with two groups of 8 x 8 for each half in the list, so every thread has a pixel and stopped parts cost nothing. A picture with a goal uses it from the first sample on, so each picture still compiles one large pipeline. Each half learns what it costs. A job is filled to 50 ms and never goes past 200 ms. When few halves are left, each takes many samples in one job. One job waits behind, as today.

**Report.** `samples`: the most that a pixel got (its meaning today). New with a goal: `meanSamples` and `parts: {of, clean, fewest, most}`. `noise` stays the mean over the parts. `done`: `"noise"` when every part is clean, `"samples"` when the last open ones have all samples, `"time"`. The setting `samples` is the most a pixel may get.

**Together with:**
- `denoise`: the filter takes each pixel's own count. Its two halves in time stay as they are.
- Light layers: each already counts its own samples in its fourth number, so they divide by that. `color` and `points` take the counts from the table. The layers still add up to `color`.
- Film: each moment decides alone. The merged report adds up `meanSamples`, `fewest` and `most`, and takes `clean` from the worst moment.
- Depth of field: a lamp out of focus is rare light over many parts, which rule 2 handles. Motion blur: each moment is sharp, so nothing is special.
- `temporalDenoise`: even samples as today, by today's loop, but it ends only when every part is clean by the same rule. That filter knows one count.
- `timeLimit`: alone as today. With a goal it ends the picture where it stands.

## 4. Files

**`plugins/path-tracer/shaders/path_trace.wgsl`: MUST CHANGE, small.** (1) `pt_random` reads `pt.sample.x+pt_ahead`; `pt_ahead` is a new private variable that is 0 today, so baked light is untouched. (2) The body of `path_trace` moves into `pt_sample(at)`, with the same addition in four places. (3) New entry point `path_trace_parts`, about 25 lines: reads its list entry, resets the private state for each sample, calls `pt_sample`. No function for light, glass, skin or air changes.
**`plugins/path-tracer/shaders/path_surface.wgsl`: NO CHANGE.** The list's place fits into fields of `PathRun.size` that this entry point doesn't use.

*Leaving both untouched* is possible: today's entry point can trace any rectangle of 8 x 8 groups. But then each part needs its own dispatch and 2 KB of settings for each sample, the card waits between them, and chessboard halves are impossible, so the guard against the trap falls. I advise against it.

New:
- `plugins/path-tracer/src/path_parts.blood`: counts, the rule, rounds, costs and jobs. No card, no clock. `path_parts_tests.blood` beside it: its tests.
- `targets/author-worker/src/gpu_trace_parts.blood`: the loop over rounds, called by `GpuTraceRun.trace`. `gpu_trace_parts_tests.blood` beside it: tests on the card.

Changed, in `plugins/path-tracer/`:
- `shaders/path_show.wgsl`: new entry `path_noise_halves`; `path_picture` takes the pixel's count when there is a table. `path_noise` stays.
- `shaders/path_clean.wgsl`: one function `pc_count(i)` in place of `pc.count` in `clean_ready`, `clean_picture` and `pc_air`.
- `src/wgsl_path_trace_part_0.blood`, `_part_1.blood`, `wgsl_path_show.blood`, `wgsl_path_clean.blood`: written by the script.
- `src/path_tracer.blood`: option `firstLook`, which only film sets.
- `src/gpu_path_tracer.blood`: the new pipelines, made only for a goal; the uniforms say where the table is.
- `src/gpu_path_session.blood`: room for table and list, `encode_parts`, `encode_noise_halves`.
- `src/path_tracer_pace.blood`: `sample_path_points` takes counts for each half or one for all. `src/path_tracer_passes.blood`: the new dispatch, the new fields of the report.
- `src/painter_path.blood`: only its calls, or it goes (question 5).

Changed elsewhere:
- `targets/author-worker/src/gpu_trace_run.blood`: hands over to the parts with a goal; `light_pass` and `status_json` use the counts.
- `targets/author-worker/src/gpu_path_tracer_host.blood`, `preview_worker_capture.blood`, `preview_worker_passes.blood`, `preview_worker_path.blood`: pass the counts on in place of one number.
- `targets/pe/src/cinema_shutter.blood`: `firstLook` and the merged report. `targets/pe/src/model_preview.blood`: `meanSamples`.
- `packages/engine/src/command_details.blood`, `guides.blood`: what `noise` and `samples` mean.
- `docs/path-tracer.md`; `tests/e2e/path_tracer.py`, `path_tracer_film.py`; `tests/fixtures/path-tracer.venom`; tests that call the changed functions.

**Overlap with the pieces before it.** `tracer-fits` changes `gpu_trace_run`, `gpu_path_tracer_host`, `path_tracer_pace` and `preview_worker_capture`, but not the sampling loop or a shader. In film it fits again for each moment, which changes nothing here. `tracer-hidden-skin` changes the skin functions of `path_trace.wgsl`, not `pt_random` or the entry point; the generated texts must be written again, not merged. Cuts and masks change the capture of triangles. All three change pictures, so the pictures to compare with are taken after them.

## 5. Tests

**Without a goal, to the bit:** sums, layers and picture of six scenes (room, glass, mist, skin, film moment with lens, `denoise`), their digests taken right before and after.

**Fail without the change, no card:** a part stops when clean and not before; a hit keeps the other half and the neighbours going, never its own half directly; a part that had stopped goes on again; the smallest share holds; jobs, costs and steps change no count; no job over 200 ms; a few halves take many samples at once.

**Fail without the change, on the card:** a wall beside a hard corner gets fewer samples (today both get the same); each part equals the even picture of its own count, to the bit; layers add up to `color`; the same picture twice; `path.step` in pieces equals one capture.

**The trap** (`tests/e2e/path_tracer.py`), two scenes:
- `bulb`: a small glowing bulb in a ball of glass beside even light, from the old fixture. Today's fixture doesn't have it.
- `slit`, new: a bulb in a closed box with a small hole, so that only one or two parts get rare light. The old rule should fail here, and this test shows whether the smallest share is needed.

Each: 16 seeds with a goal against a long even picture (65,536 samples, another seed, 160 x 90 pixels). The light of the whole picture and of the trap's parts must lie within 3 standard errors, and that error must be below 0.2 % for the whole picture. Beside it the run with the rule switched off in the test, which must fail. Comparing tile by tile (Jung, Hanika, Dachsbacher 2020) is a good picture of where an error lies, but its authors found that parts with a glass ball are not spread normally, so it is no pass mark here.

**Gain in time.** The old numbers, 480 x 270, 8 bounces, at most 1,816 samples, M2 Max. The last column is even samples until the worst twentieth of the parts is as good:

| Scene, goal | Mean samples | Time | Even |
| --- | --- | --- | --- |
| Bulb 0.1 | 393 | 5.2 s | 8.2 s |
| Room 0.02 | 718 | 11 s | 28 s |
| Station 0.07 | 677 | 20 s | 30 s |
| Bricks 0.2 | 853 | 3.4 s | 5.6 s |
| Glass ball 0.02 | 284 | 3.3 s | 4.1 s |

The smallest share raises the mean by at most 163 samples here (bulb: 556 at most). I expect a smaller gain than before, and measure with and without it. Also measured: one even sample before and after, which must not get slower.

## 6. Costs, risks, questions

- **Moving the body of the entry point** may change the last bit on some card, because compilers join operations differently. The digests tell. If so, the new entry point gets its own copy of the text, made by the code that joins the shader, and `path_trace` stays as it is.
- **Against the average alone it is no gain.** Old: bulb 5.2 s against 2.8 s for the same average noise. It pays where the worst parts matter. The docs must say so.
- **Chessboard groups** may cost a little where neighbouring rays are alike. To be measured on the first 64 samples. If it is more than 3 %, those go through `path_trace` and both pipelines are compiled.
- **Different grain side by side:** parts may differ in noise below the goal. To be looked at in pictures.
- **Left over:** very rare light in a single part can still be missed. With at most 1,816 samples, a path of one in 50,000 is missed in about every third picture. Docs say so, and `fewest` in the report shows how much was looked at.

Questions, with my recommendation:
1. `noise` then holds for each part and no longer for the average, so the same number gives a cleaner and often slower picture. **Yes, and say it in the docs.**
2. Smallest share an eighth or a sixteenth? **An eighth, unless `slit` shows that a sixteenth is enough.**
3. Should `timeLimit` alone also send samples to the worst parts, as the old engine did? **No:** a picture without a goal must stay as it is.
4. Counts for each pixel in `temporalDenoise`? **Not now.** A quick look has no goal by default.
5. `PainterPath` (758 lines and more) is used by nothing but tests and is wrong in several places. **Remove it in a commit of its own, before this piece.**
6. `path.start` leaves out a project's own materials, plugins and volumes. **Repair it with `tracer-fits`, which changes the same function.**

## Later piece: characters in `scene.lint`

`lint_model` (`plugins/modeler/src/lint_assets.blood`) takes the mesh as it was modelled. With a `run`, `lint_moments` asks `run_presentations` (`packages/engine/src/run_presentations.blood`) for eleven numbers for each actor and tick: place, turn, size, visible. No bone is among them, so a walking person is measured as a stiff figure in its modelled pose. ba7fe6db2 posed each model by the evaluator that draws it and could play a cutscene by name: both are missing. 6840dc360 kept quiet about flicker between shapes of one paint and about movement that is only rounding far from the middle of the world: both are missing (`lint_flush` knows no paint, `lint_steady` has the fixed limit 1e-5). b4eadbf0d let a single name in `allow` mean "hangs there on purpose": missing, `allow` takes pairs only. All three are worth writing anew. The bones are the large part, because the engine must hand out poses and not only places.

## Next piece: ask a picture what it shows

`view.diagnose` draws a tick anew in a private player, keeps buffers, and tells how much of a chosen thing is seen and what hides it. `view.buffer` reads such a buffer at pixels and gives a number for the object, a number for the material, depth and world position. It gives no name, triangle, texture coordinate, part or surface of a recipe, and it can't measure. `render.capture` keeps revision, tick and state of a picture but **not its camera**, so the ID of a picture is not enough to ask it anything. 0dc82211f had `spatial.pick`, `project`, `distance`, `section` and `clearance` for all that, by rays against the drawn surfaces. None of it exists today. I recommend the same five commands, in the modeler, on the geometry that `scene.lint` already gathers. Poses of characters come from the piece above, so that piece should come first, or this one starts without them and says so in `left`.

New: `plugins/modeler/src/spatial.blood` (the five commands), `spatial_eye.blood` (camera and pixels), `spatial_face.blood` (triangle, material, part), `spatial_look.blood` (rays), `spatial_stage.blood` (the scene at a moment), `spatial_tests.blood`; `packages/kernel/src/lint/free.blood` (shortest way, cut, room around).
Changed: `plugins/modeler/src/author.blood`, `guide.blood`, `guide.md` and the generated `guide_texts*.blood`; `lint_gather.blood` and `lint_assets.blood` (pieces kept apart), `lint_pictures.blood` (plans); `packages/kernel/src/lint/rays.blood`, `stand.blood`; `packages/engine/src/preview_capture_native.blood`, `preview_capture.blood` (keep camera and run); `plugin.blood`, `plugin_contracts_play.blood`, `command_details.blood`, `author_media.blood`; `targets/pe/src/cli.blood`, `cli_args.blood`, `custom_player_pe_text.blood`, `errands.blood`, `model_lint.blood`; `docs/modeler.md`, `docs/INDEX.md`, `docs/visual-diagnostics.md`.

## Decisions (coordinator of the whole project, 2027-01-02): plan approved, all six recommendations as written
- "Nothing changes without a goal" is the first condition. If moving the entry point's body changes the last bit anywhere, use the second copy.
- `slit` FIRST, before the rest is built. If the old rule doesn't fail in the engine, say so before we pay for the share.
- Different grain side by side: one near picture of skin and one of a dark wall with `denoise` on, for the coordinator.
- The docs say in the first sentence when a goal pays (the worst parts matter) and when it doesn't (average).
- `PainterPath` goes, in its own commit before this.
- "Ask a picture": yes to the five `spatial` commands. Keep the camera with every picture from now on.
- Faults found by reading: confirm each with a test that fails first, then repair.
