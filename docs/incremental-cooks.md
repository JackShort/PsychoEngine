# Preparing a large scene again

`render.capture`, a live session and `build.create` prepare ("cook") a project before they show or pack it. After a change the engine makes only what the change touched and takes the rest from the last time. Nothing has to be turned on, and the files come out byte for byte the same as without it.

## What is kept

Everything is in the project's `.engine` folder and can be deleted at any time.

| Folder | What it holds | Limit |
| --- | --- | --- |
| `preview-cache` | Whole cooks. An edit to a script, a light or the camera doesn't need another one, and undoing a change finds the cook from before. | 16 entries and 8 GiB |
| `preview-stages` | The files that a preview opened. They share their blocks with the cooks where the disk can. On Windows their folders lead to those of the cook. | 16 entries and 8 GiB |
| `cook-parts` | The parts of a cook that take long and depend on one model alone | 1 GiB |

What was used longest ago goes first. A cook stays while a preview leads to it.

A part is found by a name made from everything that went into it: the model's vertices and triangles, its settings, and the engine's own code for that step. So a part never goes stale, and an engine that prepares models differently makes its own. A file with an error in it is made again. These parts are kept:

* the levels of a [clustered model](clustered-geometry.md), by far the slowest step, from `crates/art/src/refinement/drafts.rs`
* the coarser triangles that [reflections and indirect light](mesh-tracing.md) see, from `crates/art/src/trace/cook/coarse.rs`

A plugin or a new step can keep its own through `art::work::Shelf`. The names have to cover the code too, as `RECIPE` in `drafts.rs` does.

## Full builds

`build.create` takes the files that didn't change from the last build of the project, with their compressed copies. On macOS it clones the whole folder and removes what differs, because linking one file there takes longer than cloning thousands. Other systems give each file a second name in the new folder. A file that can't have one is copied.

The pages of a build stay in memory until they are packed, up to 1 GiB. Beyond that they go through a folder.

## Many files on Windows

Windows takes 0.5 to 1.5 ms for each file that is made or gets a second name, whatever its size and on however many threads. A city has about 20,000 pages, so what counts is how often they get a name:

* A preview makes none for the files of its cook. Its folders are junctions, which lead to the folders of the cook. They need no special rights. Where a disk can't do that, such as a network drive, the files are linked or copied. After a project was moved or copied, the next preview makes the links anew. Removing a preview leaves the files of the cook alone.
* A cook writes every page once. The pages of a changed scene are mostly new, because the numbers of the pages of one model move those of the next.
* A build for browsers has every page twice, as it is and compressed, and a build for the desktop once. It has a folder of its own with ordinary files, because `verify`, exports and web servers read it by name. This is where most of the time goes when nothing changed.

## Loading

The players read, check and decode pages of geometry on several threads and only upload them on the one that draws. The checksums use the processor's own instructions on ARM and x86.

## Measured

The city from [packed-geometry.md](packed-geometry.md), with 21,547 pages, on an Apple M-series desktop with four threads for the cook. The change is one office of 273,000 triangles.

| | Before | After |
| --- | --- | --- |
| Picture after one building changed, from a cold start | 97 to 138 s | 24 s |
| The same in an open session | not measured | 23.5 s |
| Making the levels of all models | 30 to 50 s | 3.4 s |
| Picture when nothing changed, from a cold start | 14 to 24 s | 7 to 11 s |
| Loading 8,986 pages | 13 s | 1.4 s |
| Full build with no earlier one to take from | 161 s | 112 s |
| Full build when nothing changed | 57 s with kept parts and files linked one by one | 24 to 36 s |

A city made by the same recipe (`tests/e2e/large_scene.py --out target/city`: 40 offices, 19,750 pages, 639 MB) on a Windows laptop with 24 threads, as a [desktop project](graphics-memory.md). Other programs were compiling meanwhile, so the times vary. "Before" is the engine from the same day without the steps for Windows, in two rounds that alternated with three rounds after.

| | Before | After |
| --- | --- | --- |
| Preparing a picture, nothing kept | 142 to 145 s | 97 to 106 s |
| Preparing it after one office changed | 64 to 86 s | 32 to 38 s |
| Preparing it after the camera moved | 10 to 25 s | 0.5 s |
| Picture after the camera moved, from a cold start | 18 to 22 s | 8 s |
| Picture after one office changed, from a cold start | 158 s, once | 41 and 62 s |
| Full build with no earlier one to take from | 61 to 81 s | 40 to 51 s |
| Full build when only the camera moved | 189 to 192 s | 25 to 40 s |
| Full build after one office changed | 141 to 180 s | 33 to 59 s |

A build for browsers, with compressed copies of the pages, takes 69 to 82 s from nothing and 27 to 54 s when only the camera moved.

What is left scales with the whole scene: pages are assembled and packed again (about 8 s here), because the pages of one model can move those of the next. On Windows writing them takes another 15 to 20 s of the picture after a change. Pages in a few large files would save that, and the players would have to read them there.
