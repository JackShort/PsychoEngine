# Scene recipes

Everything that somebody authors for a game is written in code: what stands in a scene, its weather, ground, water and levels, sounds, effects, materials, animations, cutscenes, the behavior of NPCs and the settings of every plugin. The code is a Venom program in the project's folder `recipes`. The engine runs it and makes the files of the game from it. The player loads those and knows nothing of recipes.

This is the only way to write these. Commands that would change one are refused, and people can still move things in Studio. A new project starts with a small program.

The examples are [Witchlight](../examples/witchlight/recipes/main.scene.venom) with two levels, [Low Signal](../examples/low-signal/recipes/main.scene.venom), [After Hours](../examples/after-hours/recipes/main.scene.venom) and [Periastron](../examples/periastron/recipes/main.scene.venom).

```bash
./pe guide '{"topic":"scene recipe"}' --text
```

prints how to write and build one, with the names of all words. Each group of words has a page of its own with an example, such as `pe guide "scene sounds"`: `things`, `shapes`, `game`, `scripts`, `sounds`, `effects`, `materials`, `ground`, `nature`, `plants`, `fluids`, `people`, `behaviors`, `ways`, `vehicles`, `breakables`, `animation`, `characters` and `cutscenes`. This page is about what lies behind them.

Recordings, pictures, models that come from other programs, game scripts, the pages of the interface and recorded routes stay files of the project, and the code speaks of them by their ID. A model can have code as well, see [modeler.md](modeler.md).

## The files

| File | Written by | What for |
| :--- | :--- | :--- |
| `recipes/<scene>.scene.venom` | you or an agent | The source of the scene, with `scene()`. Keep it. |
| `recipes/*.venom`, also in folders | you or an agent | More functions for it, such as `recipes/sounds.venom`. All files see each other. Keep them. |
| `recipes/<scene>.edits.json` | the engine, or you | What was changed by hand on top of the recipe. Keep it. It is only there when something was changed. |
| `scenes/<scene>.scene.json` and the settings in `game.json` | the engine | The finished scene, as the player loads it. |
| `materials/`, `material-functions/`, `material-instances/`, `routes/film.*.json`, `documents/terrain.plan.*.json` | the engine | The materials, cutscenes and plans of ground that the code describes. |
| `recipes/<scene>.built.json` | the engine | What the recipe alone made the last time. |

The others follow from the code and the list. If you delete them, the engine makes the same files again the next time it opens the project. They can still go into Git, so that a fresh copy opens without a build. None of the files in `recipes` goes into an exported game.

The list is always up to date. Every change by hand writes it, and so do undo and a merge of two branches. A merge joins the edits of both sides, and two edits of the same value are a conflict like any other.

## When the engine builds by itself

The engine builds the scene if a file of the code or the list is not the one that the scene was made from, or if a file that it makes is missing. It looks

- when it opens the project, for any command, `pe play`, `pe pack` and the exports too
- four times a second while a game of the project runs, and once a second while a service only has it open. Save the recipe in your editor, and the running game shows it about a second later
- before it answers a request about the scene.

A mistake in a changed recipe stops nothing. The scene from before stays, and so does the running game. The mistake is told with its line in the terminal and in Studio, and `workspace.status` has it under `notices` as `scene_not_built` until a build works. What you change by hand meanwhile is kept, and written once the recipe is right (`files_not_written` until then).

Whoever saves a file doesn't see the answer of the build. So what came out otherwise than somebody wanted stays in the project until somebody has read it. Studio shows it at the top until you press `Close`, also if it happened before you opened it. `workspace.status` has it under `notices`, each with its number `event`, and `workspace.status {"read": [7]}` takes number 7 away. Until then the answer of every other command says `"unread": "1 unread notice, see workspace.status"`. The answer of `scene.build` has its own ones too.

| Notice | What happened |
| :--- | :--- |
| `changed_by_hand` | The recipe has a new value, and one from somebody by hand counts instead. Or the recipe no longer has what somebody had changed. Or it begins to place what somebody had added. |
| `scene_built_anew` | The engine could not know whether the recipe or somebody had changed some things, so they are as the recipe says. The revision with everything as it was is named. |

If the files of a folder don't agree, as after a merge in Git, the recipe and the list count and not the scene. So write an edit of the scene's file itself only while the engine doesn't run: it then goes into the list the next time that the project is opened. If the list was changed too, the list wins.

## How a build works

1. The program runs in the engine's script runner and returns things, settings and mistakes, each with its line.
2. The engine tries them on a copy of the project, with every check that an edit in Studio gets.
3. The list has the changes that were made by hand.
4. The new scene is what the recipe makes now with those changes on top. It is stored as one revision, so `revision.revert` takes a build back.

A build makes, checks and writes only what is another than the last time. `recipes/<scene>.built.json` has a print of what the code said about each thing and of what the engine made of it. If nothing is new, the answer says `"unchanged": true` and no revision is made. Things whose model, ground or plugin settings changed are made again too. `"all": true` makes everything again, and then must find nothing different.

Changes count value by value. A moved lamp keeps its place and still gets a new colour from the recipe. A list, such as a position, is one value.

| Since the last build | After the next build |
| :--- | :--- |
| A value was changed by hand | It stays. If the recipe has a new value too, the answer names it under `both`. |
| A thing of the recipe was removed by hand | It stays away. |
| A thing was added by hand | It stays. The answer counts it under `own`. |
| The recipe begins to place a thing that was added by hand | It stays as it is, and what differs from the recipe counts as changed by hand. The answer names it under `taken`. |
| The recipe no longer places a thing | It goes, and changes to it are named under `dropped`. |
| The recipe no longer names a setting, a sound or a material | It goes, and a setting is as in an empty game again. |
| Another program wrote the scene file, and nobody changed a value | Nothing counts as changed: not the order of the members, spaces, line ends, `5` for `5.0`, `-0.0`, `1e-5` for `0.00001`, or a number that only went through single precision. |
| The scene file was changed outside, and the history of the project is not there, as after a clone | The build compares it with what the recipe makes. Only the values that differ count as changed by hand. |
| The same, and the recipe was changed too | Nobody can tell the two apart. The thing is as the recipe says, the answer names it under `unsure`, and a [notice](#when-the-engine-builds-by-itself) names the revision with everything as it was. |

`reset` forgets changes by hand, for single things and settings or for all. You can also take them out of the list in an editor:

```json
{
  "things": { "lamp": { "set": { "components/Light/lumens": 450 }, "unset": ["components/Driver"] } },
  "settings": { "set": { "environment/fog": 0.9 } },
  "removed": ["stone3"],
  "own": [{ "id": "mine", "components": {} }]
}
```

`removed` are things of the recipe that somebody took away, and `own` are things that only the list has.

Correct a mistake in the list before you go on. While the engine cannot read it, no build works.

## What commands may do

`scene.build` writes the recipe, and `scene.recipe` and `scene.query` read. Any other command that would change a thing, a setting or a file that the code makes gets `scene_in_code`:

```json
{
  "code": "scene_in_code",
  "detail": {
    "recipe": "recipes/main.scene.venom",
    "changes": ["environment/fog"],
    "code": ["setting(\"environment.fog\", r#\"0.1\"#)"]
  }
}
```

A word or an option that does not exist is told with its line, the nearest one that does, and all options of the word:

```text
script_refused: Line 12: `shape` has no option `colour`. Did you mean `color`?
```

`code` has a line for the recipe for each change. Commands that make something else as well, such as the sheet of a baked fire, save that. Their answer has the lines for the scene under `forRecipe`. `kit.generate` has the lines for what it proposes under `code`. `scene.patch` is there for game scripts, routes and the files of the interface.

Studio sends `byHand: true` with an edit, and so does `scripts/author.py` for tests. Such an edit goes into the list. Undo, `revision.revert` and a merge of branches work as they do for everything else, and a kit may bring its prefabs along.

## Projects from before

The engine does not open a project whose folder has no recipe (`scene_without_code`). It converts nothing. Write `recipes/<scene>.scene.venom` and open the project again: the program then replaces the old scene. Give things the IDs that scripts, routes and levels use. Until then the old scene is there to read in `scenes/<scene>.scene.json`.

## Where this is in the engine

The library is `packages/scene-recipe`, the list of hand edits is `packages/scene-edits`, and the command is in `plugins/modeler/src/scene_build.blood`. The engine keeps the files in step in `packages/engine/src/recipe_scenes.blood`, refuses other edits in `scene_in_code.blood` beside it, and `targets/pe/src/scene_builds.blood` decides when to build. The pages of the guide are made from the comments of the library. Run `python3 scripts/recipe_texts.py` after a change to it or to `plugins/modeler/src/guide_scene.md`.
