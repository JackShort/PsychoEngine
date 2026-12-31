# Save slots

The `saves` kit keeps named save slots inside a game's own state. A slot holds one or more versioned sections, and each section belongs to whichever kit or game script wrote it. The [inventory](inventory.md), [quest](quests.md) and [dialogue](dialogue.md) kits store their state this way, so one slot restores all three.

The kit is a [library](libraries.md) named `saves.slots`. It reads no host, clock or outside storage. Every call is an ordinary state change, so a recording, `run.seek`, `run.fork` and `run.snapshot` reproduce slots exactly as they reproduce the rest of the state.

## Install

Apply [the manifest](../kits/saves/1.1.0.json) with `kit.apply` as described in [kits](kits.md). The other three gameplay kits declare `saves@1` in `requires`. Run `python3 kits/saves/bundle.py` after editing [slots.venom](../kits/saves/slots.venom) to rebuild the manifest.

Put a store in the state of the game.

```venom
@derive(std.Json)
pub struct State { pub coins: u64 = 0u64, pub saves: saves_slots.Store = saves_slots.Store {} }

pub fn start() -> State {
    State { saves: saves_slots.initial(4u64, 8192u64).ok() ?? saves_slots.initial_default() }
}
```

`initial(slots, bytes)` accepts 1 to 4,096 slots of 256 bytes to 64 MiB each. `initial_default()` makes 32 slots of 1 MiB. The store is part of the world state. With the budgets of a web page that state may take 64 KiB, times the scale of its script budget, so a game for browsers names smaller numbers, as above. `schema(sections, slots)` takes one data schema per section ID and returns the closed schema for the whole store.

## Write, list, load and remove

Every function takes the store first and edits it in place. A `Reply` has `ok`, and a `reason` and an `id` when `ok` is false. A rejected call leaves the store unchanged.

| Call | Result |
| --- | --- |
| `write(store,name,sections,tick,label)` | Creates or replaces a slot. `sections` maps a section ID to a `Section` with `version` and `data`. Replies with `serial`, `bytes` and `created`. The label `.None` keeps the label of the slot it replaces. |
| `list(store)` | Rows of `name`, `label`, `tick`, `serial`, `bytes` and section versions, ordered by name. |
| `view(store)` | The same rows with `count`, `limit`, `free` and the name of the `latest` slot. Use it as UI data. |
| `load(store,name,contract)` | A detached copy of the sections, converted to the versions in `contract`. The stored slot is not changed. |
| `remove(store,name)` | Deletes the slot. |

Names and section IDs use letters, digits, `.`, `_` and `-`, start with a letter or digit and are at most 64 characters. A slot may hold 256 sections. `serial` rises by one on every write to the store, so the highest serial is the most recent save.

Rejection reasons are `name`, `sections`, `section`, `meta`, `full`, `size`, `missing`, `absent`, `newer`, `migration`, `format`, `document`, `damaged`, `exists` and `command`.

## Requests from a player

`command(store,cmd,ctx)` runs a request that arrives as data, such as a UI event. `cmd.kind` is `write`, `load`, `remove`, `exportSlot` or `importSlot`, and `cmd.slot` names the slot. The request never carries the saved data. The game supplies `ctx.tick`, `ctx.sections` and `ctx.contract`.

The [example game](../kits/saves/example.venom) fills a purse every tick and handles each request like this. `Purse` is a struct with the field `coins`, and `request` a `saves_slots.Command`.

```venom
let data = std.json.Value.parse(std.json.encode(Purse { coins: s.coins })) catch { _ => std.json.Value.Null }
let sections = std.Map.new<str, saves_slots.Section>()
let _ = sections.insert("purse", saves_slots.Section { version: 1u64, data })
let contract = std.Map.new<str, saves_slots.SectionContract>()
let _ = contract.insert("purse", saves_slots.SectionContract { version: .Some(1u64) })
let reply = saves_slots.command(mut s.saves, request, saves_slots.CommandContext { tick: f.tick.to_u64(), sections, contract: .Some(contract) })
saves_slots.publish(mut f, reply.events)
if reply.ok && request.kind == "load" {
    if (try reply.sections.get("purse")).ok() is .Some(part) {
        if (try std.json.decode<Purse>(std.json.encode(part.data))).ok() is .Some(purse) { s.coins = purse.coins }
    }
}
```

A UI sends `{type:"saves",kind:"write",slot:"camp",label:"Camp"}` in `uiEvents`. Input is part of the recording, so a replay makes the same save at the same tick.

## Versions and migration

A section records the version of the data it holds. A reader states the version it understands and how to reach it.

```venom
priv const CONTRACT: str = r#"{
  "purse": {"version": 3, "migrations": [
    {"from": 1, "to": 2, "rename": {"gold": "coins"}, "remove": ["scratch"]},
    {"from": 2, "to": 3, "defaults": {"gems": 0}}
  ]},
  "map": {"version": 1, "optional": true}
}"#

fn read(store: saves_slots.Store) -> saves_slots.Reply {
    let contract = (try std.json.decode<std.Map<str, saves_slots.SectionContract>>(CONTRACT)).ok()
    saves_slots.load(store, "camp", contract)
}
```

A step applies `rename`, then `remove`, then `defaults` to the top-level fields of the section data, the same vocabulary as [kit migrations](kits.md). Steps run in order from the stored version. A missing step or a rename onto an existing field answers `migration`. Data newer than the reader answers `newer`. A section the slot lacks answers `absent` unless the contract marks it `optional`. `reply.migrated` lists each converted section with its old and new version.

`progress(document,contract)` does this for the sections of [`f.progress`](progress.md), each on its own. `upgrade(section,want)` performs the same conversion on one section. The gameplay kits call it from their own `restore`, and a game can call it for its own sections.

The store and every document carry `format`, now 1. `adopt(store)` returns a store converted to the current format for use in a reload `migrate` hook, and answers `newer` for a store written by a later release. A later format adds one conversion step to the table at the top of the library.

## Carry a slot between runs

For what a player keeps across runs and updates, such as unlocks, use [progress](progress.md). The player stores it for you. The documents here are for a host of your own.

A recording is tied to one simulation, so it may not open in a patched game. A document does. `export_slot(store,name)` replies with a `document` of `format`, `name`, `label`, `tick`, `bytes` and `sections`. The example puts it in `ui.document`, where a host reads it with `play.inspect` and stores it wherever it keeps player data.

To bring it back, the host sends `{type:"saves",kind:"importSlot",document}` as a UI event. `import_slot(store,document,as_name,overwrite)` checks the format and field set, compares `bytes` with the size of the sections and stores the slot. It answers `exists` unless `overwrite` is true. The document is part of the recorded input, so the second run replays without the first.

`bytes` catches a cut or merged copy. It is not a checksum. Integrity of stored bytes is left to the host. Each gameplay kit validates its own section against its catalog before using it.

## Events

A successful `write`, `load`, `remove` or `importSlot` reply carries `events`. `publish(mut f, reply.events)` forwards each as a game event and as an SDK message.

| Event | Detail |
| --- | --- |
| `saves.written`, `saves.imported` | `slot`, `serial`, `tick`, `bytes` |
| `saves.loaded` | `slot`, `serial`, `tick` |
| `saves.deleted` | `slot` |

The run ledger lists them as `game.saves.written` and so on. A behavior that declares the event in `subscribe` receives it in `on_message` on the next tick.

## Cost

Measured with `sdk.invoke` on a 2.3 KiB section: `write` about 2,000 steps, `load` 900, `exportSlot` 600 and `importSlot` 2,400. A world step has at least 250,000.

## Tests

```sh
./scripts/with-env venom test --release packages/pe-kits/src/kits_tests.blood -k saves
./scripts/with-env venom test --release packages/engine/src/kits_tests.blood
```

The first command tests the same rules as part of the engine, in [`saves.blood`](../packages/pe-kits/src/saves.blood): rejected requests, limits, section migration, document checks, a save and load inside one run, and a document carried into a second run. The second installs, describes, upgrades and removes the kits. The Python check of the [dialogue kit](dialogue.md#tests) moves a document between two CLI runs.
