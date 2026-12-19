# Inventory

The `inventory` kit tracks items in stacks, limits a holder by stack count and weight, fills equipment slots and moves items between holders. It is a Psychoscript [library](libraries.md) named `inventory.rules`. The catalog is data, the state belongs to the game, and nothing in the kit draws or lays out an interface.

## Install

Apply [saves](../kits/saves/1.0.0.json) and then [the inventory manifest](../kits/inventory/1.0.0.json) with `kit.apply`, or pass a `kit.bundle` that pins both. Run `python3 kits/inventory/bundle.py` after editing [rules.psy](../kits/inventory/rules.psy).

## Catalog

A game script holds the catalog as a constant. [example.json](../kits/inventory/example.json) declares six items and three holders.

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
| `items.<id>.stack` | Most of this item in one stack, 1 to 9,999. Defaults to 1. |
| `items.<id>.weight` | Whole weight units per item, 0 to 10,000. Defaults to 0. |
| `items.<id>.tags` | Up to eight labels. An equipment slot accepts by tag. |
| `holders.<id>.slots` | Most stacks the holder carries, 1 to 64. |
| `holders.<id>.weight` | Most total weight. Omit or use 0 for no limit. Worn items count. |
| `holders.<id>.equip` | Equipment slots. Each lists the tags it accepts. An empty list accepts any item. |
| `holders.<id>.start`, `worn` | Starting stacks and worn items. |

A catalog has up to 96 items and 32 holders with up to 8 equipment slots each. Every holder is declared here. The state has a fixed shape for a given catalog, which lets `schema(book)` return a closed typed-state schema.

`inspect(book)` returns `{ok,issues}` with a `code` and `path` per fault: `version`, `count`, `identifier`, `item`, `item_bounds`, `tag`, `holder`, `holder_bounds`, `equip`, `quantity`, `slot`, `unfit` and `start`. `start` means the starting contents do not fit. Call it while authoring through `sdk.invoke`. Runtime calls assume an inspected catalog.

## State and commands

`initial(book)` returns the state.

```json
{"version":1,"holders":{"hero":{"stacks":[{"item":"herb","count":3}],"equip":{"belt":"","hand":"sword"}}}}
```

Each function takes the catalog and the state, edits the state in place and replies `{ok:true,...,events}` or `{ok:false,reason,id}`. A rejected call changes nothing.

| Call | Behavior |
| --- | --- |
| `add(book,s,holder,item,count,{partial})` | Fills partial stacks, then opens new ones. All or nothing unless `partial`, which adds what fits and reports `added` and `left`. |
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

A request from a player goes through `request(book,s,cmd,reach)`. It accepts only `transfer`, `equip` and `unequip`, and only among the holder IDs in `reach`. A player can rearrange what the game says is within reach but cannot create or destroy an item. The [example game](../kits/inventory/example.psy) uses it for UI events.

```js
if(e.type==="inventory")reply=bag.request(book,s.inventory,e,reach)
if(e.type==="forage")reply=bag.add(book,s.inventory,"hero","herb",2,{partial:true})
```

## Events

`publish(f,reply)` forwards the events of a reply as game events and SDK messages.

| Event | Detail |
| --- | --- |
| `inventory.changed` | `holder`, `item`, `delta`, `count` |
| `inventory.equipped` | `holder`, `slot`, `item`, `previous`. `item` is empty after `unequip`. |
| `inventory.restored` | `holders` |

A transfer raises one `inventory.changed` per holder. Wearing an item raises `inventory.equipped` and one `inventory.changed` for each stack it altered.

## Save and restore

`save(s)` returns the section `{version,data}` for a [save slot](saves.md). `contract()` returns the version this release reads and its migrations. `restore(book,section)` converts the section, checks every holder, stack, count, slot and weight against the catalog and replies with a fresh `state`. A section the catalog could not have produced is rejected with the reason from the list above, or `state`, `section`, `newer` or `migration`.

```js
saves.write(s.saves,"camp",{inventory:bag.save(s.inventory)},{tick:f.tick})
const slot=saves.load(s.saves,"camp",{inventory:bag.contract()})
const back=bag.restore(book,slot.sections.inventory)
if(back.ok)s.inventory=back.state
```

## Cost

Measured with `sdk.invoke` on the example catalog: `add` and `transfer` about 1,000 steps, `view` 750 and `restore` 5,000. A world step has 250,000.

## Tests

```sh
./scripts/with-env cargo test --locked -p engine --lib kit::gameplay
./scripts/with-env python3 tests/inventory.py --browser
```

The Rust tests cover stacking, partial adds, both capacity limits, equipment swaps, a swap refused by a full pack, player reach, the typed-state schema, catalog faults, rejected sections, and a save slot restoring the inventory inside a run that then replays by recording and by seeking. The Python check runs 22 commands through `sdk.invoke`, then replays the same series in a sealed build on the native and browser runners and compares the final state, the restored slot and the event count. It needs `target/release/engine` and the WebAssembly player from `scripts/build.sh`.
