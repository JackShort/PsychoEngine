# Progress that outlives a run

A save is the list of what the player did, so it belongs to one version of a game. Progress is what a player keeps whatever they play next: unlocked levels, coins, records. The player stores it apart from the saves, one small document per game, and an update can carry it on.

## Read and store it

The document arrives as `f.progress` on one tick. Join it with the state, and store what to keep with `f.set_progress`. The example uses the [saves kit](saves.md) to read the sections.

```venom
@derive(std.Json)
pub struct State { pub coins: u32 = 0u32 }

@derive(std.Json)
struct Purse { coins: u32 = 0u32 }
@derive(std.Json)
struct Kept { sections: std.Map<str, saves_slots.Section> }

pub fn step(mut s: State, mut f: pe.Frame) {
    let keep = f.pressed("coin")
    if keep { s.coins += 1u32 }
    if f.progress<std.json.Value>() is .Some(stored) {
        let contract = std.Map.new<str, saves_slots.SectionContract>()
        let _ = contract.insert("purse", saves_slots.SectionContract { version: .Some(1u64) })
        let known = saves_slots.progress(stored, contract)
        if (try known.sections.get("purse")).ok() is .Some(part) {
            if (try std.json.decode<Purse>(std.json.encode(part.data))).ok() is .Some(purse) { s.coins = std.num.max(s.coins, purse.coins) }
        }
        keep = true
    }
    if keep {
        let data = std.json.object()
        data.push("coins", std.json.Value.from_u64(s.coins.to_u64()))
        let sections = std.Map.new<str, saves_slots.Section>()
        let _ = sections.insert("purse", saves_slots.Section { version: 1u64, data: data.finish() })
        f.set_progress(Kept { sections })
    }
}
```

`f.progress` is there on the first tick of a run if something was stored, and absent if nothing was. It also comes later, with `resumed:true`:

- **After a save was opened.** The save may be older than what the player has earned since. Without the join, the old numbers would be stored over the new ones.
- **When another window of the same game stored something newer.** Nothing that this run gives to `f.set_progress` is stored until its game has seen that document.

So handle `f.progress` on any tick, join both sides, and store the result. How to join is up to the game: the larger number, both lists of unlocked levels, the better time.

Call `f.set_progress` when something changed. Calling it on every tick works too: an equal document is not passed on, and the store writes at most once a second, and when the player leaves the run or the page.

## Sections and updates

Each section has a `version` of its own and an object as `data`. When the form of the data changes, raise the version and say in the contract how to get there. `saves_slots.progress(document, contract)` from the [saves kit](saves.md) applies the same [migrations](saves.md#versions-and-migration) as a save slot and answers `{ok,sections,migrated,refused}`. A section that can't be read is named in `refused` with its reason, and the others still come through.

| Case | What the store does |
| --- | --- |
| A section that this version does not know | Keeps it with every write. |
| A section that a later version of the game wrote | Keeps it, and names it in `u.game.progress.newer`. The rest is stored. |
| The first write of another version | Keeps the document from before it once more, under `before`. |
| A write that was cut off | Uses the one before it. |
| Neither can be read | Starts again, and keeps both under `damaged`. `u.game.progress.reason` is `damaged`. |
| A later engine wrote it in another form | Neither reads nor changes it. The reason is `newer`. |

A game with the budgets of a web page may keep 64 KiB, times the scale of its script budget. Others may keep 1 MiB. There are at most 256 sections, with names of up to 64 letters, digits, `.`, `_` and `-`.

## What a replay does with it

The document is an input like any other. A recording holds what the run was given and replays without a store, also on another machine. So a recording that a player shares shows their progress at that time.

Nothing is stored while a recording plays or a run is sought, and nothing in the state says whether a write worked. A recording from somebody else neither gets the player's progress nor changes it, also when the player goes on from it.

An engine from before this feature refuses a recording with a document in it. It then counts as a save of another version.

[Rooms](network.md) take no progress. A client could write anything into its own store, so keep ranked progress in [accounts](network-services.md).

## Show it

`u.game.progress` has a `mode`: `none` if nothing was stored, `persistent`, or `memory` if there was no room and it lasts only as long as the window. `reason` is there in the cases above, and is `size` if the document got too large, which leaves the last one in place.

```jsx
{u.game.progress?.mode === "memory" && <text role="status">Your progress can't be stored here and ends with this window.</text>}
```

`qa.check` warns with `progress_never_read` if a game stores progress and never reads `f.progress`.

## In tests

Hand a document in with any run: `{"progress":{"format":1,"serial":1,"sections":{...}}}` as the `input` of a command. In the engine, `Run.offer_progress` does this on the next live tick and `Run.take_progress` gives what the game stored. `tests/fixtures/progress.json` lists what the store does, and both players run it.
