# Plugins

[PLUGINS.md](../PLUGINS.md) explains how a compiled plugin crate (`plugins/*`) is laid out, its simulation and render traits, and portable kits (`kits/*`). This page lists what such a plugin can add to the authoring tool.

## Hooks for authoring

A plugin is self-contained. The core (`crates/`) names none, so whatever a plugin needs from the core goes through `engine::plugin::AuthorPlugin`. Every method but `id` has a default that does nothing. Implement the ones you need.

| Method | What it is for |
| --- | --- |
| `requires` | Plugins that this one cannot work without. The host registers those first. If one is missing, registration stops and names both. |
| `register_commands` | Its commands. Also tells which of them work in `scene.patch` (`in_patch`) and which can answer with pictures (`with_pictures`). |
| `register_schemas` | Its component schemas. |
| `enrich_input_schema`, `enrich_output_schema`, `enrich_example` | More detail in what `describe` says about its commands. |
| `complete_args` | Fills in what follows from the arguments of its own command, before they are checked. |
| `patch_op`, `patch_op_value` | Runs its edits inside `scene.patch`. |
| `validate_project` | Checks its part of a project. |
| `before_terrain_edit`, `after_terrain_edit`, `stale_collision_fits` | Moves what stands on the terrain when it changes, and tells which collision shapes no longer fit their models. |
| `topics`, `guide` | Topics of `guide` and their text. The first topic is the way in, which every guide lists. |
| `search_words` | Words that lead a search to its commands and topics. |
| `job` | Runs the background jobs of its own command. |
| `merge` | Joins what it owns in `branch.merge` and `revision.revert`. |
| `read_kit`, `verify_kit`, `try_kit`, `describe_kit` | Makes a kit of a file that is no manifest, checks its part of a kit, tries the kit once on `kit.apply` and adds fields to `kit.list`. |
| `cook` | Writes files for a build. |

### Commands

```rust
fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
    reg.register(sew())?;
    reg.register(trim())?;
    reg.in_patch(&["sails.trim"])?;
    reg.with_pictures(&["sails.sew"])
}
```

`scene.patch` offers exactly the edits named by `in_patch`, and `patch_op` or `patch_op_value` has to handle each of them. A test in `crates/pe/tests/every_plugin.rs` compares the two for every plugin. Leave out an edit that builds, imports or cooks something, because it can only run on its own.

Hosts show the pictures in `thumbnails` and `previews` of an answer next to its text, for the commands named by `with_pictures`.

### Background jobs

The command queues the job with `engine::jobs::submit`, and `job` says how to run it.

```rust
let job = NewJob {
    operation: "sails.sew",
    revision: &session.head,
    args: json!({"seams": 8}),
    answer: json!({}),
    check: &|_| Ok(()),
};
jobs::submit(db, session, args, job)
```

```rust
fn job(&self, operation: &str) -> Option<JobKind> {
    (operation == "sails.sew").then_some(JobKind {
        run: |db, session, args, report| sew_all(db, session, args, report),
        module: "sails",
        recovery: "Thread the needle and sew again",
    })
}
```

- `answer` adds fields to what the command returns. `check` looks at the other jobs in the same transaction, for example to refuse a second one for the same thing.
- Call `report` with an object as the work goes on. `job.status` shows it. If `report` returns an error, the job was cancelled or replaced, so return that error.
- If the job fails, its error has `module`, `recovery` and the last report.
- If arguments are slow to work out, call `jobs::queued` first. It returns the answer of the same request made before.

### Guides and searches

Topics that start with the same word are a family, such as `sails`, `sails knots` and `sails canvas`. A search puts no more than three of a family before the other results, so that they do not hide the commands. A topic that the core or another plugin has already is refused.

### Merges

`merge` gets the base and both sides. Return copies of the two sides in which everything the plugin owns is equal. The core then lets the other plugins do the same, and merges the rest field by field. Last it calls `finish` with the project that came out. The fields that `finish` returns go into `details` of the answer.

### Files beside an asset

An asset often needs files that the game does not, such as the pictures a model was made from. Store them with `engine::assets::persist` and list them in the asset as `settings.files`, each as `<digest>.<format>`. The project then keeps them in every checkout and copy, and `library.add` takes them along. A build leaves them out.

This is data and not a hook on purpose. A `pe` built without the plugin still knows which files belong to the project. It keeps settings that it does not understand, and reports a conflict if both sides of a merge changed them.
