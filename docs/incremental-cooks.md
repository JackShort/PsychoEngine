# Preparing a large scene again

`render.capture`, a live session and `build.create` prepare ("cook") a project before they show or pack it. After a change the engine makes only what the change touched and takes the rest from the last time. Nothing has to be turned on, and the files come out byte for byte the same as without it.

## What is kept

Everything is in the project's `.engine` folder and can be deleted at any time.

| Folder | What it holds | Limit |
| --- | --- | --- |
| `preview-cache` | Whole cooks. An edit to a script, a light or the camera doesn't need another one, and undoing a change finds the cook from before. | 16 entries and 8 GiB |
| `preview-stages` | The files that a preview opened. They share their blocks with the cooks where the disk can. | 16 entries and 8 GiB |
| `cook-parts` | The parts of a cook that take long and depend on one model alone | 1 GiB |

What was used longest ago goes first.

A part is found by a name made from everything that went into it: the model's vertices and triangles, its settings, and the engine's own code for that step. So a part never goes stale, and an engine that prepares models differently makes its own. A file with an error in it is made again. These parts are kept:

* the levels of a [clustered model](clustered-geometry.md), by far the slowest step, from `crates/art/src/refinement/drafts.rs`
* the coarser triangles that [reflections and indirect light](mesh-tracing.md) see, from `crates/art/src/trace/cook/coarse.rs`

A plugin or a new step can keep its own through `art::work::Shelf`. The names have to cover the code too, as `RECIPE` in `drafts.rs` does.

## Full builds

`build.create` takes the files that didn't change from the last build of the project, with their compressed copies. On macOS it clones the whole folder and removes what differs, because linking one file there takes longer than cloning thousands. Other systems link the files one by one.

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

What is left scales with the whole scene: pages are assembled and packed again (about 8 s here), because the pages of one model can move those of the next.
