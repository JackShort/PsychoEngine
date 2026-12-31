# Inventory

The `inventory` kit tracks items in stacks, limits a holder by stack count and weight, fills equipment slots and moves items between holders. It is a [library](libraries.md) named `inventory.rules`. The catalog is data, the state belongs to the game, and nothing in the kit draws or lays out an interface.

## Install

Apply [saves](../kits/saves/1.1.0.json) and then [the inventory manifest](../kits/inventory/1.0.0.json) with `kit.apply`, or pass a `kit.bundle` that pins both. Run `python3 kits/inventory/bundle.py` after editing [rules.venom](../kits/inventory/rules.venom).

## Catalog

A game script makes the catalog in a function, or reads it with `std.json.decode<inventory_rules.Book>(TEXT)` from a constant with JSON text. [example.json](../kits/inventory/example.json) declares six items and three holders.

```json
{
  "version": 1,
  "items": {
    "herb": { "stack": 10, "weight": 1, "tags": ["reagent"] },
    "sword": { "weight": 8, "tags": ["weapon"] }
  },
  "holders": {
    "hero": {
      "slots": 5, "weight": 30,
      "equip": { "hand": ["weapon", "tool"], "belt": ["light"] },
      "start": { "herb": 3 }, "worn": { "hand": "sword" }
    }
  }
}
```

| Field | Meaning |
| --- | --- |
| `items.<id>.stack` | Most of this item in one stack, 1 to 100,000,000. Defaults to 1. |
| `items.<id>.weight` | Whole weight units per item, 0 to 100,000,000. Defaults to 0. |
| `items.<id>.tags` | Up to 64 labels. An equipment slot accepts by tag. |
| `holders.<id>.slots` | Most stacks the holder carries, 1 to 4,096. |
| `holders.<id>.weight` | Most total weight. Omit or use 0 for no limit. Worn items count. |
| `holders.<id>.equip` | Equipment slots. Each lists the tags it accepts. An empty list accepts any item. |
| `holders.<id>.start`, `worn` | Starting stacks and worn items. |

A catalog has up to 4,096 items and 1,024 holders with up to 64 equipment slots each. Every holder is declared here. The state has a fixed shape for a given catalog, which lets `schema(book)` return a closed typed-state schema.

`inspect(book)` returns `{ok,issues}` with a `code` and `path` per fault: `version`, `count`, `identifier`, `item`, `item_bounds`, `tag`, `holder`, `holder_bounds`, `equip`, `quantity`, `slot`, `unfit` and `start`. `start` means the starting contents do not fit. Call it while authoring through `sdk.invoke`. Runtime calls assume an inspected catalog.

## State and commands

`initial(book)` returns the state, or an error when the starting contents do not fit.

```json
{"version":1,"holders":{"hero":{"stacks":[{"item":"herb","count":3}],"equip":{"belt":"","hand":"sword"}}}}
```

Each function takes the catalog and the state, edits the state in place and returns a `Reply`: `ok` is true and `events` lists what changed, or `ok` is false and `reason` and `id` say why. A rejected call changes nothing.

| Call | Behavior |
| --- | --- |
| `add(book,s,holder,item,count,partial)` | Fills partial stacks, then opens new ones. All or nothing unless `partial`, which adds what fits and reports `added` and `left`. |
| `remove(book,s,holder,item,count)` | Takes from the newest stack first. |
| `transfer(book,s,from,to,item,count)` | Moves between two holders. Both change or neither does. |
| `equip(book,s,holder,slot,item)` | Moves one item from the stacks to the slot. An item already worn there returns to the stacks. |
| `unequip(book,s,holder,slot)` | Returns the worn item to the stacks. |
| `count(book,s,holder,item)` | Items in stacks. Worn items are not counted. |
| `room(book,s,holder,item)` | How many more fit, by free stacks and by weight. |
| `weight(book,s,holder)` | Carried and worn weight. |
| `view(book,s,holder)` | `slots`, `weight`, `stacks` and `equip` rows as plain data for a UI. |

Rejection reasons are `holder`, `item`, `quantity`, `capacity`, `weight`, `insufficient`, `same`, `slot`, `unfit`, `equipped`, `empty`, `reach` and `command`. `capacity` means no stack is free and `weight` means the weight limit stops the item.

`command(book,s,cmd)` dispatches on `cmd.kind`, which is one of `add`, `remove`, `transfer`, `equip` or `unequip`, with the same field names as the arguments. Use it for trusted game rules.

A request from a player goes through `request(book,s,cmd,reach)`. It accepts only `transfer`, `equip` and `unequip`, and only among the holder IDs in `reach`. A player can rearrange what the game says is within reach but cannot create or destroy an item. The [example game](../kits/inventory/example.venom) uses it for UI events.

```venom
let reply = inventory_rules.request(book, mut s.inventory, request, ["hero", "chest"])
let found = inventory_rules.add(book, mut s.inventory, "hero", "herb", 2u64, true)
inventory_rules.publish(mut f, reply.events)
inventory_rules.publish(mut f, found.events)
```

## Events

`publish(mut f, reply.events)` forwards the events of a reply as game events and SDK messages.

| Event | Detail |
| --- | --- |
| `inventory.changed` | `holder`, `item`, `delta`, `count` |
| `inventory.equipped` | `holder`, `slot`, `item`, `previous`. `item` is empty after `unequip`. |
| `inventory.restored` | `holders` |

A transfer raises one `inventory.changed` per holder. Wearing an item raises `inventory.equipped` and one `inventory.changed` for each stack it altered.

## Save and restore

`save(s)` returns the section, a `version` and `data`, for a [save slot](saves.md). `contract()` returns the version this release reads and its migrations. `restore(book,section)` converts the section, checks every holder, stack, count, slot and weight against the catalog and replies with a fresh `state`. A section the catalog could not have produced is rejected with the reason from the list above, or `state`, `section`, `newer` or `migration`.

```venom
let sections = std.Map.new<str, saves_slots.Section>()
let _ = sections.insert("inventory", inventory_rules.save(s.inventory))
let _ = saves_slots.write(mut s.saves, "camp", sections, f.tick.to_u64(), .None)

let contract = std.Map.new<str, saves_slots.SectionContract>()
let _ = contract.insert("inventory", inventory_rules.contract())
let slot = saves_slots.load(s.saves, "camp", .Some(contract))
if (try slot.sections.get("inventory")).ok() is .Some(part) {
    let back = inventory_rules.restore(book, part)
    if back.ok && back.state is .Some(restored) { s.inventory = restored.clone() }
}
```

## Cost

Measured with `sdk.invoke` on the example catalog: `add` and `transfer` about 1,000 steps, `view` 750 and `restore` 5,000. A world step has at least 250,000.

## Tests

```sh
./scripts/with-env venom test --release packages/pe-kits/src/kits_tests.blood -k inventory
./scripts/with-env venom test --release packages/engine/src/kits_tests.blood
```

The first command tests the same rules as part of the engine, in [`inventory.blood`](../packages/pe-kits/src/inventory.blood): stacking, partial adds, both capacity limits, equipment swaps, player reach, catalog faults, and save and restore. The second installs, describes, upgrades and removes the kits. The Python check of the [dialogue kit](dialogue.md#tests) plays this kit in a running game, with a save slot that restores the inventory.
