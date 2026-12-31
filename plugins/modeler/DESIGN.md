# Modeler design

PsychoEngine's own modelling tool for agents. A recipe program describes a model. `pe` builds it, measures it and draws it. There is no visual editor.

This file covers the kernel, `packages/kernel`: everything between a recipe and a glb. It must not know of the engine. The words of a recipe are the package `packages/recipe`. The commands around them are in `src`, and the kernel is built and tested without them.

## Rules

1. **Original work only.** The engine is MIT. Never open, copy or translate source, skill or guide text from any GPL or proprietary project. Work from papers, textbooks, public documentation of behaviour and MIT, Apache, BSD, ISC or Zlib code. Name the paper or permissive project in a comment when an algorithm comes from one.
2. **When unsure, research it.** Start with papers on the technique, and give the reason for a choice in its own terms.
3. **Same recipe, same bytes.** No clocks, random state, thread order or hash map iteration in results. Seeds are explicit.
4. **Closed in, closed out.** Every solid operation returns a closed, outward facing, welded mesh or a `Fault`. Never return a damaged mesh quietly.
5. **Faults teach.** Say what was received, what is allowed and one change that would work. Name the surfaces or parts involved.
6. **Quality is judged by eye as well as by number.** Render what you make and look at it.

## Conventions

Metres. Y up, right-handed. A model's front faces -Z and its own right is +X. Recipes and `doc` use degrees. `model` and everything after it use radians. Triangles wind counter-clockwise from outside. Geometry is `f64` until export.

## Flow

| Step | Module | Input | Output |
| --- | --- | --- | --- |
| Run the program | `recipe` | source, parameters | `recipe.Doc` |
| Build | `eval`, `shapes`, `profile`, `csg`, `edges`, `bevel`, `place` | `Doc`, cache | `Model` |
| Measure | `check` | `Model`, `Doc` | `Report` |
| Finish | `unwrap`, `finish` | `Model`, settings, pictures | Textures in `Model.finish` |
| Draw | `preview` | `Model`, shots, findings | PNG |
| Export | `glb` | `Model` | GLB for the engine's ordinary importer |

`Solid` is the only mesh type between steps: welded triangles, each owned by a named surface. Surface names survive cuts, so a recipe can ask for "the edge between the bore and the top". Normals, UVs and skin weights are made at the end.

A part's vertices are relative to its own origin, which is its joint's pivot. Parts rest unrotated.

## Code style

Small modules with one job, plain names, short comments that say why. Files under about 600 lines. No `unsafe`. No new dependency without a permissive licence and a real need. Tests sit beside the code and check behaviour: volume, closure, distances, names. A test that would pass on a broken result is worse than none.

Use the pinned toolchain through `./scripts/with-env`, for example `./scripts/with-env venom test --release packages/kernel/src/shapes/shapes_tests.blood packages/kernel/src/csg/csg_tests.blood`. The tests of the commands are in `src/modeler_tests.blood`.
