# Preparing a large scene again

`render.capture`, a live session and `build.create` prepare ("cook") a project before they show or pack it. After a change the engine makes only what the change touched and takes the rest from the last time. Nothing has to be turned on, and the files come out byte for byte the same as without it.

## What is kept

Everything is in the project's `.engine` folder and can be deleted at any time.

| Folder | What it holds | Limit |
| --- | --- | --- |
| `preview-cache` | Whole cooks. An edit to a script, a light or the camera doesn't need another one, and undoing a change finds the cook from before. | 16 entries and 8 GiB |
| `preview-pages` | The pages of geometry of all these cooks, each once. A page has its contents for a name. | Counts toward the 8 GiB |
| `preview-stages` | The files that a preview opened. They share their blocks with the cooks where the disk can. On Windows their folders lead to those of the cook. | 16 entries and 8 GiB |
| `cook-parts` | The parts of a cook that take long and depend on one model alone | 1 GiB |

The clusters of large models are stored after every million triangles or so. If a first cook is stopped, the next one goes on from there.

What was used longest ago goes first. A cook stays while a preview leads to it. A page goes when no cook and no preview lists it and it is over a day old, so that no other engine's cook that is still running loses one.

The manifest of a preview says which of its files are in `preview-pages`. No link leads there, so whoever deletes a preview or a cook leaves the pages alone. Before a preview is shown, all its pages have to be there with the right size. The contents are checked when the time of a file says that something other than the engine wrote it, and a cook compares every page that it finds with its own. If a page is missing or damaged, the scene is cooked again.

A part is found by a name made from everything that went into it: the model's vertices and triangles, its settings, and the engine's own code for that step. So a part never goes stale, and an engine that prepares models differently makes its own. A file with an error in it is made again. These parts are kept:

* the levels of a [clustered model](clustered-geometry.md), by far the slowest step, from `packages/art-cook/src/cluster_drafts.blood`
* the finished scenery of a level, if it takes no more than 128 MiB
* what came of an import, from `packages/engine/src/kept_imports.blood`. [See below](#imports)

`packages/engine/src/shelf.blood` keeps them. The names have to cover the code too, as `venom-forest-1` in `cluster_drafts.blood` does.

## Imports

`asset.import` notes which model came out of a file. When the same file comes in again with the same settings, the model is taken from the project instead of being cooked. So a script that sets up a whole scene can name all its imports each time, and only what changed is done again. A lamp, the camera or another model make no difference.

The note's name covers the file, its settings, every picture and surface that they name, and the build of the engine. An engine that was built anew therefore cooks each import once more. The model itself isn't kept twice: it is among the files of the project, and the note only leads to it. A `.glb` or `.gltf` that the project keeps as it came is the exception, its model lies with the other parts. `dryRun` leaves a note but no model, so the import after it cooks.

A model that is missing, lost its end or changed on the disk isn't used. It is cooked again, and the import puts the file right. Several engines can import into one project at the same moment: each writes files of its own first and then gives them their names.

A stone wall with pictures of 2048 x 2048 and two painted layers, on a busy Apple M-series desktop:

| | Time |
| --- | --- |
| First import | 7.2 s |
| The same again | 15 ms |
| The same after a lamp was changed | 9 to 10 ms |

## Full builds

`build.create` takes the files that didn't change from the last build of the project, with their compressed copies. On macOS it clones the whole folder and removes what differs, because linking one file there takes longer than cloning thousands. Other systems give each file a second name in the new folder. A file that can't have one is copied.

The pages of a build stay in memory until they are packed, up to 1 GiB. Beyond that they go through a folder.

A page of a model is named after what is in it, `scenery/<32 digits of its checksum>.mesh`, and the list in `scenery.json` says which numbers stand for it. When a model gets more or fewer pages, the numbers of all models after it move, but their files stay, with their compressed copies. In a city of eight offices with 3,946 pages, where the fifth office came to need one page more, a build takes 3,446 pages from the last one. When the names held the numbers, it was 1,972.

## Many files on Windows

Windows takes 0.5 to 1.5 ms for each file that is made or gets a second name, whatever its size and on however many threads. A city has about 20,000 pages, so what counts is how often they get a name:

* A preview makes none for the files of its cook. Its folders are junctions, which lead to the folders of the cook. They need no special rights. Where a disk can't do that, such as a network drive, the files are linked or copied. After a project was moved or copied, the next preview makes the links anew. Removing a preview leaves the files of the cook alone.
* A cook writes only the pages that no cook before it had. Their name comes from their contents and they don't hold their own number, so a model with more or fewer pages leaves those of all others as they are. Only `scenery.json` has the numbers.
* A page is written under its own name at once. To write it under another name, wait for the drive and then rename it takes five times as long, 5.7 ms instead of 1.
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

The same city on 25 December 2026, with pages that are named by their contents and one folder for those of all previews. "Before" has neither. Both alternated while other programs compiled, which explains the ranges.

| | Before | After |
| --- | --- | --- |
| Picture after office 0, 20 or 39 changed, from a cold start | 34 to 63 s, 50 s in the middle | 17 to 32 s, 25 s in the middle |
| Files that a preview writes for it | 19,700 | 490 |
| Picture when nothing changed, from a cold start | 7.5 to 12 s | 7 to 12 s |
| Preparing a picture, nothing kept | 90 to 134 s | 84 to 131 s |
| Full build after one office changed | 35 to 60 s | 17 to 34 s |
| Pages that are new in such a build | 490 to 19,700, depending on the office | 490 |

Since then each large model has [a file of its own](clustered-geometry.md#what-stays-in-memory) for what stays loaded of it. After office 20 changed, a build of this city has new:

| | One foundation | A file for each office |
| --- | --- | --- |
| What stays loaded of all models | 94.7 MiB | 2.4 MiB |
| Pages | 13.3 MiB | 13.9 MiB |
| `scenery.json`, the list of all pages and models | 21.7 MiB | 21.8 MiB |
| Everything | 139.7 MiB | 48.1 MiB |

A first visit asks for 40 files more, for 0.3 MiB more. A scene without a model of that size asks for none.

A build for browsers, with compressed copies of the pages, takes 69 to 82 s from nothing and 27 to 54 s when only the camera moved.

What is left of preparing a changed scene is about 11 s here: 3.5 s for the levels of the changed model and reading those of the others, 2 s for putting the models together one after the other, 1 s for the triangles that rays see and 1 s for writing. Loading the pages and drawing takes another 7 to 11 s.
