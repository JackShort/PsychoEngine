# Scene recipes: a game in code

Everything that somebody authors for a game is written in code: what stands in a scene, weather, ground, water, levels, sounds, effects, materials, animations, cutscenes, NPCs and the settings of every plugin. The code is a Venom program in `recipes/<scene>.scene.venom`. That is the only way to write these. The engine runs the program and makes the files of the game from it. The player gets those and never sees the program.

```venom
fn lantern(id: str, x: f64) needs { Scene } {
    place(id, model("lantern"), [x, 0.0, 0.0], scale: 0.9)
    place("$id-glow", light("#ffd493", 340.0, 6.0), [x, 1.6, 0.0])
}

pub fn scene() needs { Scene } {
    camera([0.0, 2.0, 8.0], [0.0, 1.0, 0.0], fov: 40.0)
    environment(weather(sun: [0.4, 0.8, 0.3], sun_strength: 3.5, fog: 0.4))
    terrain(land("hills", seed: 7.0, relief: 1.2, paths: [path(2.5, [[0.0, 12.0], [0.0, -12.0]])]))
    sound("bell", 1.2, 0.5, oscillator(660.0).envelope(0.004, 0.9).reverb(0.25))
    for i in 0u64..5u64 { lantern("lantern$i", i.to_f64() * 3.0 - 6.0) }
}
```

Lengths are metres, `turn` is in degrees, and a place is `[x, y, z]` with Y up. Numbers need a decimal point. Pass options by name after the required arguments. A list that has a name of its own needs its type: `let here: Vec<str> = ["summit"]`, then `tags: here.clone()`.

Use loops and functions for what repeats, and a comment for what somebody else should know. A loop needs IDs that stay the same from build to build, such as `"tree$i"`. A game without a `terrain(…)` or sculpted ground stands on hills that the engine brings along, so say `terrain(land("flat", water: "dry"))` if you want none.

Models, pictures, recordings, game scripts, the pages of the interface and recorded routes are files of the project. The code speaks of them by their ID. Models can have code too, see guide model.

`model("lantern")` only shows a model. One that `model.build` made can also stand there with its body, its joints and the scripts that move them: `place("door_1", built("door"), [0.0, 0.0, 2.0])`. A part with a joint is a thing of its own, `door_1.leaf`, and others can hang on it with `on: "door_1.leaf"`. `built("crate", loose: true)` falls, and `built("truck", drive: true)` can be driven. Run `scene.build` after a change of such a model.

## files

More files go beside the scene, such as `recipes/sounds.venom` or `recipes/town/houses.venom`. They hold functions with `needs { Scene }`, and all files of the folder see each other. Only the file of the scene has `scene()`:

```text
recipes/main.scene.venom    pub fn scene() needs { Scene } { sounds(); town() }
recipes/sounds.venom        pub fn sounds() needs { Scene } { … }
```

## building

Change a file in the project's folder. The engine makes the scene again when it opens the project, and while a game runs about a second after the file was saved. Or call `scene.build {base, source}`, which stores the program of the scene as its file. `dryRun: true` tells what would change. The answer lists what was `added`, `changed` and `removed`, and which `settings` are new. It makes and checks only what is another than the last time, and `all: true` makes everything again. A mistake names its file and line, and nothing is saved. `scene.recipe` gives the stored program.

What the code no longer places or names goes away. Things that somebody added by hand stay. When the code begins to place one of those, it keeps how it is, and the answer names it under `taken`.

## commands

A command that would change something of this is refused with `scene_in_code`, and `code` in its answer has the lines to write. If a command made something else too, such as a baked fire, that is saved and `forRecipe` has the lines. `scene.patch` edits game scripts, routes and the files of the interface.

A project without a program does not open (`scene_without_code`). Write `recipes/<scene>.scene.venom`, with the IDs that its scripts use, and open it again. The old scene is still there to read in `scenes/<scene>.scene.json`, and the old settings are in `game.json`.

## changes by hand

People can move and change things in Studio. A build keeps that, value by value: a lamp that somebody moved stays there and still gets a new colour from the code. A thing that somebody removed stays away.

`recipes/<scene>.edits.json` lists these changes, and so does `scene.recipe`. When the code and somebody changed the same value, the change by hand counts and the answer names it under `both`. What came out otherwise than somebody wanted also stays under `notices` of `workspace.status`, until somebody closes it in Studio or passes its `event` in `read`. An answer with `unread` says that something waits there. To make a change permanent, write its value into the code and build with `reset: ["lamp", "environment"]`, which forgets what was done by hand there. `reset: true` forgets everything.

A scene file that was changed outside the engine is compared with what the code makes, and only what differs counts as changed by hand. If the code was changed meanwhile and the history of the project is not there, the code counts and the answer names the thing under `unsure`.

The code and this list are the source of the game. `game.json`, `scenes/<scene>.scene.json` and `recipes/<scene>.built.json` follow from them, and the engine makes them again if they are gone. Do not edit those.

## rarer fields

`.with(…)` adds fields that have no word of their own, `component("Name", …)` makes any component, and `setting("play.physics.substeps", "4")` sets any field of `game.json`. They take JSON, best as a raw text: `model("lamp").with(r#"{"clip":"swing"}"#)`, or `r##"…"##` when a colour such as `"#ffd493"` is in it. A `setting` inside something that the code already sets, such as `play.controls.axes` next to `controls(…)`, is added to it. `schema.get` describes the fields. `log("…")` puts a line into the answer.

`prefab("camp", { => place(…) })` keeps what its code places as a pattern instead of putting it into the scene. `cells.stream.stamps` of a streamed world puts such patterns into its cells. Everything else can be a function that places its things, called as often as you like.
