# What works on this branch

This branch replaces the Rust code of the engine with Venom. This page says for each system whether a game can use it today. **Whoever closes a row, or a part of it, changes the row in the same commit.**

*Read on 26 December 2026 at `025a081a` and compared with the Rust version at `585ebc80`, the last commit of `main` that the port covers. The code was read, not built or run. Lines are those of `025a081a`, in row 3 those of `b8d41192`.*

- **Trust this page, not a commit message.** "Parity" and "verified" in the messages of this branch speak of tests of single parts.
- **Open work with owners** is in [gaps.md](gaps.md#a-game-does-not-run-on-this-branch-yet), and so are the steps to see the largest gaps for yourself.
- **The other pages in `docs` still describe the Rust version.** They say what the engine should do, not what this branch does. 97 of their links lead to files that are gone, most of them `.psy` and `.rs`.

| State | Meaning |
| --- | --- |
| **Works** | A person or an agent gets the result with a program of this branch, from their own project or file. No row is there yet. |
| **Parts** | The code is there and tests use it, or one piece of the way works. The way from a project to the result is not joined. |
| **Missing** | There is no code for it, or the answer is fixed. |

## In short

1. **No program runs a project.** A project can be opened, edited and packed. Everything that plays uses one built-in level or one fixed scene.
2. **Plugins do not see the game.** They get a seed and a text, not the scene, the physics or each other.
3. **Scripts do not reach the world.** They turn one text into another.
4. **Commands of plugins do not use the project yet.** They can since 26 December 2026, but only `model.build` asks for something.
5. **Solid parts are waiting to be joined:** physics, most of the plugins' calculations, the texture encoders, the modeler's geometry, five readers of model files, and revisions with undo and merge.

**Use this branch only on a copy of a real project.** Its code for reading and changing projects is new and has not run on real ones yet (row 6). What it saves goes into a database of its own, `.engine/venom.sqlite`. It leaves the history of the Rust version, `.engine/journal.sqlite`, as it is.

Rows 1 to 4 come first, since most of the others need them.

## How a row is closed

**The proof is a result that changes with the project,** seen from outside. A test that calls the function is not enough, and neither is a number that the test itself wrote down.

The last column names a script or a Rust test that passes on `main`. Read the Rust tests with `git grep -n <name> 585ebc80`, and port them with what they check. The scripts in `tests/e2e` and `tests/plugins` drive the finished program from outside and need two changes here: they look for `target/release/engine` (most take `--engine`), and some still read `.psy` files or expect `.psbc`, which this branch calls `.venom`. Their operations and answers should stay as they are.

## Core

| # | System | State | What is there | What is not | Done when |
| --- | --- | --- | --- | --- | --- |
| 1 | From a project to a running game | Missing | `Run.from_project` makes bodies, actors and terrain from a project (`packages/world/src/run.blood:177`). `Run.start` adds the camera and the start state of a game (`:187`). `run.start` and the checks of a game use it (`packages/engine/src/played_project.blood:15`). | The players start fixed worlds (`targets/player-desktop/src/main.blood:64`, `targets/player-web/src/lib.blood:115`). `Project.from_texts` (`packages/world/src/from_texts.blood`) reads `game.json` and the starting scene into `world.Project`: ground, environment, places, looks, lamps, cameras. Everything that it cannot read yet is an issue with its path. Of `game.play` it reads the start state and the physics, and it reads the bodies of the scene. The first game (`tests/fixtures/first-game`) runs from its files and has the text and the digest of `main` at five ticks up to 300 (`packages/engine/src/first_game_tests.blood`). Not read yet: input, sound, the SDK and the rest of `play`, prefabs, materials, the settings of clouds, grading, reflection probes and atmosphere. Prefabs, behaviours of actors, pools, joints, sequences, sounds and levels are left out. | `node tests/e2e/parity.mjs` plays every route of `tests/fixtures/bell-yard` with `dev.route` and in the exported web player. Both end with the digest that `main` has. |
| 2 | Plugins in the game's world | Missing | 18 plugins simulate, each in a small world of its own. | Project, stage, physics, poses and other plugins in their calls (`packages/pe-plugin/src/sim.blood:23`, `:49`, compare `crates/world/src/plugin.rs:470` in Rust). The world never calls a plugin. Each tick works on a copy of the world with new, empty plugins and parameters (`packages/world/src/arcade.blood:174`). | `direct_water_field_buoyancy_lifts_dynamic_body_and_drifts_with_current` and `multi_plugin_coexecution_and_snapshot_restore_are_deterministic`. |
| 3 | Scripts | Parts | `pe run FILE.venom` compiles a script, calls it with a text and prints its text. Swapping a running script: one test. A script that crashes or never ends is stopped, and the error says why (`packages/pe-script/src/compile.blood:140`). | Entities, input, events: 12 of the 50 calls that game code has in Rust exist, for compiled modules only (`packages/world/src/rules.blood:151`). Scripts in an exported game. | `python3 tests/e2e/sdk.py`. |
| 4 | Commands of plugins | Parts | A command can read records, files and stored files, run a script and write records and files. The host saves its changes as one revision, or as a stage, and gives a repeated request the same answer (`packages/pe-plugin/src/ask.blood`, `packages/engine/src/service.blood`). `model.build` asks for its recipe that way. | All commands of other plugins, which still use only the data of the call. 22 of the [hooks for authoring](plugins.md#hooks-for-authoring). | `python3 tests/plugins/plugin_packages.py`. A `configure` command makes a new revision, and `scene.query` shows it. |
| 5 | Example games, kits, recipes | Missing | 229 `.venom` files in place of 241 scripts. They return prepared lists of calls (`examples/programs/witchlight.venom:24`). | Something that carries the lists out. The `saves` kit answers "write" and stores nothing (`kits/saves/slots.venom:40`). | An example game is built by its script, and `qa.check` passes on it. |
| 6 | Opening and saving a project | Parts | `pe serve --project DIR` opens it and keeps revisions, branches and undo in a database of its own, `.engine/venom.sqlite` (`targets/pe/src/daemon.blood:709`), with the SQLite of the system (`ffi/sqlite`). A request that cannot be saved gets an error. Files that changed outside are read again when the project is opened, or named if the database holds changes too (`packages/engine/src/sqlite_store.blood:819`). A project is the texts of its files (`packages/engine/src/project.blood`): commands, history, comparison and merge keep every value, also those that this version does not know. | The code is not compiled yet. Changes do not go back into the project's files by themselves: `save_revision_files` (`packages/engine/src/project_save.blood`) does it, also after a save that was interrupted, but no command calls it. A database of an earlier build held only parts of a project, so it is refused as `old_history` and has to be deleted. Refused by name, too: prefabs with children, `reparent` with `preserveWorld`, `scatter` with `clearRoads`. `session.open` ignores its path. History and unwritten edits of the Rust version are not taken over. | Reading and writing each project in `examples` and `tests/fixtures` keeps every value, also of fields that this version does not know, and the Rust version opens the result. `recover_partial_sync_and_import_external_changes`. A changed scene is in the project's files after the service has ended. |
| 7 | Operations of the tool | Parts | 66 are listed and 60 answer: scene, patches, branches, materials, levels, kits, documents, search. | About 157 of the 217 operations of Rust. No handler: `export.native`, `export.web`, `project.create`, `run.sweep`, `script.run`, `toolset.refresh`. `schema.describe` gives one empty answer for every name (`packages/engine/src/service.blood:143`). | `every_operation_is_described_and_its_example_runs`, `every_command_a_guide_names_exists`, `python3 tests/e2e/reference.py`. |
| 8 | Checks of a game | Parts | `run.start`, `run.step`, `qa.check` and `profile.triage` play any revision of the project (`packages/engine/src/played_project.blood`), also one that is not saved into its files. What cannot be read or played is an error with its place. Other scripts and the interface are a warning, since nothing checks them. | Of the scripts only one that gives its state back can be played. Of what `main` checks: controls, paths, sounds, the interface, scripts that do not compile. | `qa_check_passes_clean_project_and_catches_broken_references`. |
| 9 | Jobs | Missing | The queue with its states, limits and errors (`packages/engine/src/jobs.blood`), kept in the database of the project. The service runs jobs as processes between two requests (`targets/pe/src/service_jobs.blood`), so far only in tests. Of several services on one project, one works on the jobs and the others watch (`packages/engine/src/job_hold.blood`). `job.status` and `job.cancel` answer from the queue, and `job.wait` waits without holding up the service (`targets/pe/src/job_waits.blood`). | The program that builds: `job_worker` is empty for `pe serve`. So `build.create` fails with `needs_service`. | `a_job_whose_worker_crashes_twice_fails_with_the_reason`. `build.create` ends as "done" with a digest. |
| 10 | The service on Windows | Parts | `pe serve --http PORT`. | The private local channel. The port uses Unix sockets, which fail on Windows. The checks of a pipe's name and rights have no caller (`packages/engine/src/transport.blood:130`). | `daemon_pipe_is_claimed_once_and_answers_the_shared_protocol`, `python3 tests/e2e/agent.py`. |

## Playing and exporting

| # | System | State | What is there | What is not | Done when |
| --- | --- | --- | --- | --- | --- |
| 11 | Web export | Parts | `pe pack --project DIR` writes the scene, compressed copies, a manifest and a zip, and checks every digest. | Player, models, textures, sounds: their list is always empty (`targets/pe/src/cli.blood:551`). The interface is an empty package with its style sheet (`packages/engine/src/pack.blood:307`). | The exported folder plays in a browser from any file server. `node tests/plugins/playable.mjs` gives it real input. |
| 12 | Desktop export | Missing | A function that puts an archive together for three systems (`packages/engine/src/desktop.blood:228`). Only a test calls it. | `export.native`, and cooked files in the archive. | `python3 tests/e2e/desktop_player.py`. On Windows also `tests/e2e/windows_export.py`. |
| 13 | Web player | Missing | The page replays a stream of graphics commands. | Rules, physics, sound and interface of a project. `Game` counts ticks and keeps the project's text (`web/player.mjs:1346`). | As row 1, then `node tests/plugins/device.mjs`. |
| 14 | Desktop player | Parts | On macOS a window, four keys and one fixed sea. | A way to give it a game. Mouse, controllers, sound, saves, settings, clipboard, screen reader. A window on Windows and Linux (`targets/player-desktop/src/main.blood:46`). Its frame times are constants (`main.blood:121`). | `python3 tests/e2e/desktop_player.py --browser` and `desktop_lifecycle.py`. |
| 15 | Saves | Missing | Snapshot, going back and forking in memory, for the built-in level. | Writing a save, slots, versions, recovery. No file of the desktop player mentions saving. At sign-out Windows already waits until the player has ended (`tests/unit/end_session.py`), so it has time to write them. | `a_damaged_generation_falls_back_to_the_previous_one`. A save opens after the player was closed and started again. |
| 16 | Replays | Parts | A recording can be made (`packages/world/src/run.blood:76`). | Playing it back. | `a_replay_in_parts_ends_as_the_same_run`. |
| 17 | Sound | Missing | Editing and analysis of a WAV in the call. A mixer with rooms and portals, used by tests. The player's self-test writes samples to a silent device (`targets/player-desktop/src/preview_worker.blood:458`). | A real device: only a test opens one. Decoding of compressed sound (`plugins/importers/src/scene_ir.blood:1850`). Cues become sine tones. | `the_callback_uses_no_heap_and_goes_on_while_the_game_hangs`, `python3 tests/plugins/audio.py`. |
| 18 | Network | Missing | Rooms, prediction, rollback and relay rules in memory over a simulated line (`plugins/network/src/transport.blood:214`). | Every real connection, and the programs `relay`, `host`, `mesh` and `proxy`. Of 27 commands 4 give fixed answers and 23 end in "unknown method" (`plugins/network/src/plugin.blood:449`). | `ws_host_rpc_push_ping_and_binary_media_roundtrip`, `node tests/e2e/network-projected.mjs`. |
| 19 | Interface of a game | Parts | Layout, styles, input, text editing and the tree for screen readers, used by tests. | The players feed it eight made-up letters (`targets/player-desktop/src/stock_runtime.blood:92`). Joined scripts, ligatures and colour emoji: each character becomes one glyph (`packages/interface/src/text.blood:277`). Fonts and pictures of a project. | `node tests/e2e/ui-start-event.mjs`. A line of Arabic and one of Hindi look as on `main`. |
| 20 | Levels, animation, cameras, sequences, particles, sound logic in the world | Parts | Functions with tests (`packages/world/src/world_visual.blood`, `world_audio.blood`, `world_scene.blood`, `world_env.blood`). | A tick calls none of them. Decals, bends, haptics and headsets. | `python3 tests/e2e/levels_stream.py` and `cutscene_pictures.py`. |
| 21 | Live editing | Missing | Selecting, snapping and drafts, used by tests. | `runtime.open` answers "running" and starts nothing (`packages/engine/src/live.blood:97`). | `node --test tests/e2e/live-play-edit.test.mjs` and `hand-editing.test.mjs`. |

## Pictures and content

| # | System | State | What is there | What is not | Done when |
| --- | --- | --- | --- | --- | --- |
| 22 | Renderer | Parts | `NativeGpuBackend.view_scene` (`targets/player-desktop/src/scene_view.blood`) draws sky, light, air, the ground and simple shapes in a colour or a surface of the project on the card, with the real shader files and a frame block that is checked against them. The vertices of the ground and the records of objects are the same bytes as on `main`. The sun casts shadows through all five of its maps, and keeps in them what stands still (`packages/render/src/sun_shadow.blood`). Lamps light it in all their shapes, sorted into cells of three sizes, and those with `shadow: map` cast shadows from an atlas that grows, shrinks and keeps what stands still (`packages/render/src/lamp_light.blood`, `lamp_shadow.blood`). A drawn scene of hills and seven shapes with soft shadows differs from the one of `main` by 0.12 of 255 on average, and with five lamps in place of the sun by 0.07. Every buffer and image goes through one place with a memory limit (`packages/render/src/keeper.blood`). | Shadows of lamps without a map (`shadow: proxy`, which look through walls until the boxes of the scene are on the card), profiles of lamps from a project, flicker, bounce light, water, glass, skin and hair, models from files, materials beside surfaces, fog and clouds. Only the picture of a project before play uses it (`targets/player-desktop/src/project_view.blood`). All else still links short stand-in shaders (`packages/render/src/post_process.blood:400`, `path_tracer.blood:371`, `probes.blood:453`, `visbuffer.blood:281`), and the player counts the commands and sends an empty list (`targets/player-desktop/src/native_backend.blood:429`). | A capture of a scene in `tests/fixtures` matches the one of `main` and changes when the scene does. `every_shader_translates_to_hlsl_and_spirv`. |
| 23 | Capture and preview | Missing | A function that starts a preview worker, without a caller. | `render.capture` returns its request (`packages/engine/src/service.blood:628`). The worker never opens the request file. Without a player the answer is `ok: true` with 0 frames (`preview.blood:284`). | `python3 tests/e2e/debug_draw.py`, `python3 tests/plugins/visual_diagnostics.py`. |
| 24 | Path tracer | Missing | Shaders, and stand-ins for them. | A traced picture. | `python3 tests/e2e/path_tracer.py`, `surface_views.py`. |
| 25 | Textures and model files for the renderer | Parts | Encoders for BC7, ASTC and ETC2 (`packages/art/src/bc7.blood:167`), used by importers, modeler and the desktop player, which puts a project's surfaces on the card up to 512 texels (`packages/render/src/textures.blood`). Clusters: tests only. | Finer maps and their streaming. Cooking of a project's scenery. Materials are baked from fixed colours (`packages/engine/src/materials.blood:151`). | A build holds the same scenery files as on `main`. `python3 tests/e2e/texture_pool.py`, `clustered_geometry.py`. |
| 26 | Films | Missing | Timelines, cuts and cameras are calculated. An encoder through `ffmpeg` without a caller (`packages/engine/src/clip.blood:376`). | Pictures, sound and a file. `film.render` and 11 more answer `valid: true` and do nothing (`plugins/cinema/src/author.blood:512`). A finished film is a short text (`media_export.blood:120`). | `python3 tests/e2e/film_delivery.py`, `whole_film.py`. |
| 27 | Modeler | Parts | The language of recipes. The 17 recipes of the plugin give the documents of the Rust version, and `model.build` tells the mistakes of a recipe with their lines (`targets/pe/src/errands_tests.blood`). Booleans, hulls, sweeps, bevels, shells, baking and GLB, used by tests (`plugins/modeler/src/csg.blood`). | Building the shapes of a document as the Rust version does, so nothing is saved: `model.build` and every other command of the plugin answer `not_ready`. The library of ready parts, history, pictures, merging, coat, levels of detail. | `a_recipe_becomes_a_model_with_history_and_pictures`, `python3 tests/e2e/model_mesh.py`. |
| 28 | Importers | Parts | glTF, USD, OBJ, STL and PLY are read and reported. | FBX, Draco, Basis and sound fail with `CodecUnavailable`. Simplifying returns its input (`plugins/importers/src/scene_ir.blood:1811`). Models are not stored. `fab.*` and `models.*` give fixed answers. | `draco_primitives_decode_through_both_connectivity_coders`, `basis_universal_files_decode_close_to_the_source_picture`, `python3 tests/e2e/model_morphs.py`. |
| 29 | Baked light | Missing | One built-in floor of 8 × 8 texels is baked (`plugins/light-baker/src/bake.blood:487`). | The level, its lamps, and a stored result. | `python3 tests/e2e/baked_light.py`. |
| 30 | Fluid studio | Missing | One step writes the source's values into one cell per block (`plugins/fluid-studio/src/gpu_solver.blood:385`). | Flow, pressure, walls, baking and exported files. | `a_plume_rises_as_fast_as_measured_ones`, `smoke_flows_around_a_collider`, `python3 tests/e2e/fluid_studio.py`. |

## Plugins in a running game

All of them wait for row 2, and those that draw wait for row 22.

| # | System | State | What is there | What is not | Done when |
| --- | --- | --- | --- | --- | --- |
| 31 | Destruction | Parts | Cutting a model given in the call. Support, damage and wreck code. | `destruction.breakable` ignores the named model and cuts a fixed box (`plugins/destruction/src/author.blood:288`). | `end_to_end_fracture_handoff_physics_landing_clearance_restore_and_debris`. |
| 32 | Navigation, NPCs, crowds | Parts | Baking, search, avoidance, perception and planning, used by tests. | `navigation.check` and `prove` answer `true` without work (`plugins/navigation/src/author.blood:325`). A step of an NPC only sets counters (`plugins/npc/src/sim.blood:625`). The player never calls the crowds. | `world_run_executes_npc_after_navigation_deterministically`, `python3 tests/e2e/npc_ai.py`. |
| 33 | Vehicles, cloth, fluids, vegetation, effects, animation, atmosphere, ocean, terrain, generated layouts | Parts | Solvers and generators, used by tests or started with empty settings. | Contact with the game. Their stages link stand-in shaders (`plugins/vfx/src/render.blood:373`, `cloth/src/render.blood:321`, `fluids/src/render.blood:275`). Cloth lacks limbs, surroundings and binding to a surface. | `a_parked_car_with_a_load_on_a_joint_stands_still`, `cloth_rests_against_every_shape_of_body`, `drifting_buoy_recovers_after_water_entry_and_stays_afloat`, `python3 tests/plugins/plugin_packages.py`. |

## Building and releasing

| # | System | State | What is there | What is not | Done when |
| --- | --- | --- | --- | --- | --- |
| 34 | Player or tool with chosen plugins | Parts | Choosing the plugins and writing the source (`targets/pe/src/custom_build.blood:372`). | Compiling it. | The built player starts and `pe plugins list` of the built tool names only the chosen ones. |
| 35 | Releases, installing, updates | Missing | Versions, pins and going back for an installed copy. | A release. The scripts call `cargo` and read a `Cargo.toml` that this branch no longer has (`scripts/release/driver.py:154`, `scripts/tasks.py:80`). | `python3 tests/e2e/distribution.py` on an installed release. |

## Tests that prove less than their name

They pass, and that says little about the system. Replace them when the row is closed.

| Test | What it checks |
| --- | --- |
| `targets/player-desktop/src/desktop_tests.blood:19` | A player with 15 plugins, in the fixed world. Many of its checks are that a digest has 64 characters. |
| `packages/render/src/render_tests.blood:624` | The renderer runs twice and gives the same digest. No card draws anything. |
| `packages/render/src/readback.blood:90`, used by the test above | The picture that is read back comes from a formula of position and tick. |
| `packages/render/src/render_tests.blood:1224` | Certain words stand in 236 shader files. |
| `packages/engine/src/engine_tests.blood:626` | Runs and checks of the built-in level. The answer of the preview is written by the test itself. |
| `packages/engine/src/engine_tests.blood:947` | The only start of a preview worker. The test ends early and green unless a player lies in one fixed folder of one computer. |
| `packages/engine/src/engine_tests.blood:1637` | Texts of the guide against constants. |
| `plugins/importers/src/importers_tests.blood:190` | FBX and Draco through a stand-in that returns one triangle. |
| `plugins/network/src/network_tests.blood:34`, `:689` | Constants against constants. 27 commands are registered and 3 are called. |
| `plugins/audio/src/audio_tests.blood:1033` | "Same as Rust" against numbers in the test. |
| `plugins/destruction/src/destruction_tests.blood:396` | The digest of an empty state. |
| `ffi/wgpu/wgpu_tests.blood:131` | Real pixels, but on every system except macOS it ends early and green. |

**About digests.** The tests hold 205 of them. Those of the physics (`packages/world/src/world_tests.blood:163` to `:204`) were compared with runs of the Rust version and are equal. The others are not confirmed.

**About numbers.** 612 tests belong to the engine, 870 more to the supplied library in `pkg`. The Rust version had 4,844. One Venom test often holds several checks, so the numbers do not compare one to one.
