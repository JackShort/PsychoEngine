# Quests

The `quest` kit runs quests with ordered stages, counted objectives, prerequisites, completion, failure and time limits, and answers progress queries. It is a Psychoscript [library](libraries.md) named `quest.rules`. The catalog is data and the state belongs to the game. Time is the tick the game passes in, so a quest advances identically in a replay.

## Install

Apply [saves](../kits/saves/1.0.0.json) and then [the quest manifest](../kits/quest/1.0.0.json) with `kit.apply`. Run `python3 kits/quest/bundle.py` after editing [rules.psy](../kits/quest/rules.psy).

## Catalog

[example.json](../kits/quest/example.json) declares three quests. Two of them follow.

```json
{
  "version": 1,
  "quests": {
    "lamp": {
      "reward": { "coin": 20 },
      "stages": [
        { "id": "gather", "objectives": [
          { "id": "herbs", "on": "herb.picked", "target": 3 },
          { "id": "oil", "on": "oil.found", "optional": true }
        ] },
        { "id": "deliver", "objectives": [{ "id": "keeper", "on": "keeper.met" }] }
      ]
    },
    "gate": {
      "requires": ["lamp"],
      "stages": [{ "id": "cross", "objectives": [
        { "id": "light", "on": "gate.lit" },
        { "id": "alarm", "on": "guard.alerted", "target": 2, "fail": true }
      ] }]
    }
  }
}
```

| Field | Meaning |
| --- | --- |
| `requires` | Quests that must be completed before this one can start. |
| `stages` | 1 to 16 stages in order. A stage has an `id` and 1 to 8 objectives. |
| `objectives[].target` | Count that finishes the objective, 1 to 100,000. Defaults to 1. |
| `objectives[].on` | Signal that advances the objective through `notify`. Without it only `progress` does. |
| `objectives[].optional` | The stage can finish without it. |
| `objectives[].fail` | Reaching the target fails the quest. The failure reason is the objective ID. |
| `limit` | Ticks from the start after which `expire` fails the quest with reason `timeout`. |
| `repeatable` | The quest may start again after it completes or fails. |
| `reward` | Any data. The kit returns it on completion and never interprets it. |

A catalog has up to 64 quests. Objective IDs are unique within a quest. Each stage needs at least one objective that is neither optional nor a failure condition.

`inspect(book)` returns `{ok,issues}` with a `code` and `path` per fault: `version`, `count`, `identifier`, `quest`, `limit`, `requires`, `cycle`, `stage`, `objective`, `target`, `signal` and `unwinnable`. `cycle` reports prerequisites that lead back to the quest itself.

## State and commands

`initial(book)` returns one record per quest: `status`, `stage`, `counts` per objective, `started`, `ended`, `runs` and `reason`. The stored status is `idle`, `active`, `completed` or `failed`. `schema(book)` returns the closed typed-state schema.

Each function edits the state in place and replies `{ok:true,...,events}` or `{ok:false,reason,id}`. A rejected call changes nothing.

| Call | Behavior |
| --- | --- |
| `start(book,s,quest,tick)` | Starts an available quest from its first stage with zeroed counts. |
| `notify(book,s,signal,amount,tick)` | Reports that something happened. Every active quest whose current stage listens for the signal advances. `matched` counts the objectives it reached. No match is still a success. |
| `progress(book,s,quest,objective,amount,tick)` | Advances one objective of the current stage directly. |
| `fail(book,s,quest,reason,tick)` | Fails an active quest. |
| `abandon(book,s,quest)` | Returns an active quest to idle and clears its counts. |
| `expire(book,s,tick)` | Fails every active quest past its `limit`. Call it once a tick if any quest has one. |

A count stops at its target. When every required objective of a stage is done the quest moves to the next stage, and after the last stage it completes. Replies from `notify` and `progress` list `completed`, `failed` and `rewards`, where each reward is `{quest,reward}` from the catalog.

Rejection reasons are `quest`, `active`, `locked`, `completed`, `failed`, `inactive`, `stage`, `objective`, `done`, `quantity`, `signal`, `reason`, `tick` and `command`. `locked` names the first unfinished prerequisite in `id`. `stage` means the objective belongs to a different stage.

`command(book,s,cmd,tick)` dispatches on `cmd.kind`, one of `start`, `progress`, `notify`, `fail`, `abandon` or `expire`, with `quest`, `objective`, `signal`, `amount` and `reason` fields. The tick always comes from the caller. A player request should reach only `start` and `abandon`, as in the [example game](../kits/quest/example.psy). What happened in the world is for game rules to report.

## Progress queries

| Call | Result |
| --- | --- |
| `status(book,s,quest)` | `locked`, `available`, `active`, `completed` or `failed`. An idle quest reads as `locked` until its prerequisites are complete. |
| `stage(book,s,quest)` | ID of the current stage of an active quest, otherwise empty. |
| `objective(book,s,quest,id)` | `count`, `target`, `done`, `optional` and `fail`. |
| `available(book,s)` | IDs that `start` would accept now. |
| `describe(book,s,quest,tick)` | One journal row. |
| `journal(book,s,{status,tick})` | A row per quest in ID order, optionally only one status. |

A journal row holds `quest`, `status`, `stage`, `index`, `stages`, `done`, `required`, `started`, `ended`, `runs`, `reason`, `remaining` and the `objectives` of the current stage. `done` and `required` count the required objectives across all stages. `remaining` is the ticks left before the limit, or -1 when the quest has no limit, is not active or no tick was given. The rows are plain data for a UI.

## Events

`publish(f,reply)` forwards the events of a reply as game events and SDK messages.

| Event | Detail |
| --- | --- |
| `quest.started`, `quest.abandoned` | `quest` |
| `quest.progress` | `quest`, `objective`, `count`, `target` |
| `quest.stage` | `quest`, `stage` just finished, `next` stage or empty |
| `quest.completed` | `quest`, `runs` |
| `quest.failed` | `quest`, `reason` |
| `quest.restored` | `quests` |

## Save and restore

`save(s)` returns the section for a [save slot](saves.md), `contract()` the version this release reads, and `restore(book,section)` a checked `state`. A status outside the four stored values, a stage index past the last stage, a count above its target or a missing quest or objective rejects the section.

```js
saves.write(s.saves,"camp",{quest:quests.save(s.quests)},{tick:f.tick})
const slot=saves.load(s.saves,"camp",{quest:quests.contract()})
const back=quests.restore(book,slot.sections.quest)
if(back.ok)s.quests=back.state
```

Loading an earlier slot can return a completed quest to an earlier stage. Quests that depend on it read as `locked` again.

## Cost

Measured with `sdk.invoke` on the example catalog: `notify` about 730 steps, `expire` 260, `journal` 1,900 and `restore` 4,400. A world step has 250,000.

## Tests

```sh
./scripts/with-env cargo test --locked -p engine --lib kit::gameplay
./scripts/with-env python3 tests/quests.py --browser
```

The Rust tests cover prerequisites, stage hand-over, capped counts, optional and failure objectives, repeat runs, abandonment, the time limit, journal rows, the typed-state schema, catalog faults, rejected sections, and a save slot restoring quests inside a run that then replays by recording and by seeking. The Python check runs 24 commands through `sdk.invoke`, then replays the same series in a sealed build on the native and browser runners and compares the final state, the restored slot and every event count. It needs `target/release/engine` and the WebAssembly player from `scripts/build.sh`.
