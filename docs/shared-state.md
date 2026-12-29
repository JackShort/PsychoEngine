# Shared game state

A tick must be able to fail without a trace, run ahead of the picture, be sought back to and be stored in a snapshot. Each of these needs the state from before. The state of a running game is therefore **shared until someone writes to it**: a copy costs a handful of reference counts, whatever the size of the world, and only the parts that a tick changes are ever copied.

This replaces every hand-written way to avoid copies. Nothing is lent to the next tick, left out of a copy, swapped back afterwards or kept in an undo log.

## Containers

| Container | Use it for | Cost of a write after a copy |
| --- | --- | --- |
| `std.Cow<T>` | one table or structure that changes as a whole | copies `T` once |
| `pe_codec.Pages<T>` | many small rows of which a few change per tick | copies one page of 64 rows |
| `Vec<std.Cow<T>>` | large rows, such as bodies and actors | copies one row |
| a plain field | numbers and small values | copied with the structure around it |

```
let row: view Row = state.rows.at(i)      // reading never copies
if row.rests() { continue }               // decide before you write
let own = state.rows.edit(i)              // copies the page if someone else still holds it
own[0u64].advance(dt)
```

`Cow.edit()` returns a slice with one element, so changes read `own[0u64].field = value`.

## Rules for a plug-in

- `SimState` holds everything that a tick can change, and its copy is the ordinary `.clone()`. Do not write functions that copy a state by hand.
- Read through `.view()` or `.at(i)`. Call `.edit()` only when something changes: an unneeded `edit` in a step copies a table every tick.
- Split a table by how often its parts change. Settings that are fixed for a level and values that move every tick do not belong in the same `Cow`.
- Work space is not state. Replace it with an empty one before a write if it is shared, so that nobody copies old scratch rows:

```
if !state.work.is_unique() { state.work = std.Cow.new(Work.empty()) }
let work = state.work.edit()
```

- A query gets the state as it is and must not change it. Caches that a query fills belong to the caller.
- Everything that a command can change belongs in the snapshot as well, or it is gone after loading a saved game.

## Proof

Give each plug-in a test that copies a small and a large state and expects the same number of heap requests from both, and that a step of the copy leaves the original as it was. `plugins/crowds/src/world_plugin_tests.blood` has one. `scripts/check-perf-guards.py` refuses functions that take tables out of a state before it is copied.
