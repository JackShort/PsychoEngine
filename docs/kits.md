# Reusable gameplay and model kits

The engine installs local, versioned SDK packages through `kit.apply`. Start a blank project with `project.create` and open its main branch. Load [rhythm.json](../kits/cadence/rhythm.json) followed by [cadence 1.0.0](../kits/cadence/1.0.0.json). For each call supply `base`, a fresh `requestKey` and either the inline `manifest` or a project-local `path`. The receipt records the digest. Use `dryRun` to preview a change. Installations run through revision checks and validation.

## Place content through public tools

The following is a `script.run` program for a project with Cadence installed.

```venom
@deterministic
pub fn run(_state: str, _input: str) -> Result<str, str> {
    .Ok(r##"{
        "calls": [
            {"op":"kit.generate","args":{"id":"cadence","generator":"line","params":{"count":3,"space":1.5}}},
            {"op":"scene.patch","args":{"ops":"$calls.0.ops","base":"$calls.0.base"}}
        ],
        "return":"$calls.1"
    }"##)
}
```

A generator receives only its checked `params`, `seed` and the entities explicitly selected by the caller. `scene.read` must be declared to request entity data. The generator has no authoring host calls. `scene.stage` allows it to propose up to 512 creation, component, placement, instancing, tagging and geometry operations. A temporary project validates the result. The reply includes a digest and operations for review. Only a caller with edit permission can apply them.

Use `kit.describe` to find the parameter schemas and examples. `kit.bundle` returns the manifest, digest and pinned transitive dependencies for a kit. Pass that object along with the target revision and a fresh key to `kit.apply` in a second project. The resolver accepts an exact version or a major range in `requires`. It rejects cycles, conflicts, unrelated entries and changed digests. `game.lock` pins installed content when a main branch syncs. Bundles include package JSON and embedded script sources. Acquire licensed assets separately in the receiving project. A bundle carries no account grant or publishing permission.

## Model parts

A kit can hold a parts library for [modeler recipes](modeler.md#parts-libraries) in its `models` field. `kit.apply` also takes the library file itself, `path: "parts/fence.venom"`, and makes the manifest from its `// library` metadata line. It builds every entry once and refuses the kit if one fails. `kit.list` shows such a kit with the `model.parts` call that draws it. Exported games carry neither the library nor its source.

## Gameplay, migration and rollback

Use `sdk.components`, `sdk.events`, `sdk.queries`, `sdk.behaviors`, [shared gameplay libraries](libraries.md), `sdk.scripts`, `sdk.routes` and `sdk.prefabs`. Prefix these names with the kit ID and a dot. Behaviors use the standard [Psychoscript gameplay contracts](sdk.md). The installer checks its ownership of project declarations on later edits. A component override on a prefab instance belongs to that instance. A change to inherited fields propagates to existing instances when their prefab updates.

[Cadence 2.0.0](../kits/cadence/2.0.0.json) renames the clock field and changes the marker default. Each migration names `from`, `to`, `component` and a `target` of `component`, `state` or `params`. State and parameter conversions match the binding module ID. A `rename` map moves existing fields, and `defaults` fills absent values. These migrations affect authored source. For an already running behavior, use the SDK reload and replay epoch APIs. Commit a successful change or use `revision.revert` with the upgrade revision to roll it back.

## Gameplay kits

These kits ship as [libraries](libraries.md) in the same package format. Each page ends with its test commands.

| Kit | Library | Use |
| --- | --- | --- |
| [saves](saves.md) | `saves.slots` | Named save slots with versioned sections, migrations and portable documents. Also reads [progress](progress.md). |
| [inventory](inventory.md) | `inventory.rules` | Items in stacks, slot and weight capacity, equipment slots and transfers between holders. |
| [quest](quests.md) | `quest.rules` | Staged objectives, prerequisites, completion, failure, time limits and progress queries. |
| [dialogue](dialogue.md) | `dialogue.rules` | Branching lines and choices with conditions and effects over flags, inventories and quests. |

`scripts/with-env venom test packages/engine --release -k kit` covers validation, conflicts and rollback. `scripts/with-env python3 tests/e2e/model_parts.py` checks model libraries, pinning, upgrades and bundles through the CLI.
