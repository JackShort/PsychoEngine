# Plugins

[PLUGINS.md](../PLUGINS.md) explains how a compiled plugin (`plugins/*`) is laid out, its simulation and render traits, and portable kits (`kits/*`). This page lists what such a plugin can add to the authoring tool.

## Hooks for authoring

A plugin is self-contained. The core (`packages/`) imports none, so whatever a plugin needs from the core goes through `pe_plugin.AuthorPlugin` in [author.blood](../packages/pe-plugin/src/author.blood). The two methods in the middle have a default that adds nothing.

| Method | What it is for |
| --- | --- |
| `id` | The ID of the plugin. |
| `register_commands` | Its commands. |
| `register_schemas` | Its component schemas. |
| `enrich_input_schema` | More detail in what `describe` says about the arguments of its commands. |
| `execute_command` | Runs one of its commands. |

The host is [plugins.blood](../targets/pe/src/plugins.blood) in `targets/pe`. It registers each plugin and fills in the fields of `EnginePluginHost` ([plugin.blood](../packages/engine/src/plugin.blood)) that a plugin supplies:

| Field | What it is for |
| --- | --- |
| `guides` | Topics of `guide`, their text, and the words that lead a search to them. |
| `merge_hook` | Joins what a plugin owns in `branch.merge` and `revision.revert`. |
| `kit_library_hook` | Checks and packs a kit that is a library of model parts. |
| `model_reader` | Turns an imported file into a model. |
| `terrain_reader` | The heights of a mesh terrain, for placing things on it. |
| `dsp_library` | Sound effects for the audio plugin. |
| `validate_project_hook` | Checks its part of a project. |

### Commands

```venom
fn register_commands(_p: SailsAuthor, mut reg: pe_plugin.CommandRegistry) fails { pe_plugin.PluginError } {
    reg.register(pe_plugin.CommandDef {
        name: "sails.trim", domain: "sails", grant: .Some(.Stage), effect: .Edit
        signature: "session base id angle:number requestKey", result: "id revision"
        summary: "Turn a sail."
    })?
}
```

A command that changes something names the `Grant` that it needs, or it is refused. Two commands may not have the same name, also not after the dots became underscores for MCP.

`execute_command` gets the name, the arguments as JSON text and an `AuthorCtx`. It does not touch files. It asks the context, and the host answers ([ask.blood](../packages/pe-plugin/src/ask.blood)):

- `ctx.record(path)` reads a record of the project, such as `game.json`. `ctx.file(path)` and `ctx.file_bytes(path)` read a file in the project's folder, and `ctx.stored(digest, format)` a stored one.
- `ctx.script(library, source, input)` runs a script in the words of a library.
- `ctx.write(path, text)` and `ctx.remove(path)` change records. The host checks them and saves all changes of a command as one revision.
- `ctx.keep(format, bytes)` stores a file and returns its digest.

Until the host has an answer, the question fails with `PluginError.Waiting`. Pass that on with `?`. The host then runs the command again from the start, so a command must do the same each time. Ask for everything first and do the slow work after that. A command that goes through many assets calls `ctx.finish(key, text)` after each and starts with `ctx.finished_as(key)`: finished parts are not done again, their changes and files stay, and what the command was told for them is let go. `model.levels` with `all` works this way.

Studio and tests change a scene with `scene.patch`. It offers the edits listed in [plugin_patch_ops.blood](../packages/engine/src/plugin_patch_ops.blood), and `packages/engine/src/edit_ops.blood` runs them. Tests in `packages/engine/src/edit_tests.blood` put them in a patch. Leave out an edit that builds, imports or cooks something, because it can only run on its own.

Hosts show the pictures in `thumbnails` and `previews` of an answer next to its text, for the commands named in [author_media.blood](../packages/engine/src/author_media.blood).

### Background jobs

The operations that can run in the background are the `JobKind`s in [jobs.blood](../packages/engine/src/jobs.blood). A new one needs a kind there, with its operation, its module and what to do after a failure. The worker in [job_worker.blood](../targets/pe/src/job_worker.blood) runs it in a process of its own.

- `job.status` shows the progress as the work goes on.
- If the job fails, its error has `module`, `recovery` and the last progress.
- A request with the same `requestKey` gets the job that it made before.

### Guides and searches

Topics that start with the same word are a family, such as `sails`, `sails knots` and `sails canvas`. A search puts no more than three of a family before the other results, so that they do not hide the commands. Give a topic a name that the core does not have, because the text of the plugin is shown in place of the core's.

### Merges

`join` of the `merge_hook` gets the base and both sides, and returns the project that came out and a JSON object that describes the result. It can ask the `AuthorCtx` like a command. Without a hook, the core merges field by field.

### Files beside an asset

An asset often needs files that the game does not, such as the pictures a model was made from. Store them with `ctx.keep` and list them in the asset as `settings.files`, each as `<digest>.<format>`. The project then keeps them in every checkout and copy, and `library.add` takes them along. A build leaves them out.

This is data and not a hook on purpose. A `pe` built without the plugin still knows which files belong to the project. It keeps settings that it does not understand, and reports a conflict if both sides of a merge changed them.
