# Shared gameplay logic

A script of a project can call the public functions of every other script of the project. The name in front of the function is the script's ID, with `_` for each character that is not a letter, a digit or `_`: `route.at(3u64)` calls the script `route`, and `actions_rules.rank(…)` the script `actions.rules`. Both the world script and a behavior can call it. Keep durable data under the calling behavior or game’s typed state. A function uses its caller's step allowance. No extra world permissions are granted. The player ships the scripts compiled.

Register a script in `game.play.sdk.libraries` to use it as a library outside a running game, with `sdk.invoke` and `sdk.libraries`, and to supply it with a kit. Each key is a library ID and its value is a project script ID.

A kit may supply `sdk.libraries` and matching `sdk.scripts`. Both names must begin with the kit namespace. Installation, version checking, migration and rollback follow [the kit protocol](kits.md). Use `dependencies.walk` to trace `library:ID` back to its script and forward to `orders.venom`. A library can call another library. The dependency graph knows which libraries the program includes. It does not infer runtime function dispatch.

## Size limits

Script source, fixed data and saved state have separate limits:

| What | Limit |
| --- | --- |
| Script source | No size limit for game, library and behavior scripts, alone or together. One API request holds at most 64 MiB, so a single `script.set` must fit in that. |
| Fixed data in a library | No limit in bytes. It counts as script source, and does not count as state. |
| Opening state | 32 KiB of JSON with the web budgets, else no limit. This covers `play.state`, a level's opening state (`play.state` with the level's `state` laid over it) and the `state` of a preview series. |
| State after a step | 64 KiB of JSON with the web budgets, else no limit |
| Nesting of any JSON value | 128 levels |

The web budgets are those of a game with `game.budgets.target` `"web"`. Keep the state small in every game, because every save and checkpoint copies it. An error over the 32 KiB or 64 KiB limit gives the actual size and the largest top-level keys.

Write large tables out as constants. A constant is ready when the game starts and takes no steps. A loop that makes a table uses the steps of its call. One round of a loop and one call of a function are a step each. One step of the world script has 16 million by default. With the web budgets it has 250,000. `qa.check` does not report a call that takes too many, so run the game for a few ticks.

## Keep fixed data out of saved state

Put animation samples, lookup tables, paths and other data that never changes in a library. Keep only what changes in state. Here the route is fixed and the walker's progress is saved:

```venom
// scripts/route.venom
priv const POINTS: [[f32; 2]; 4] = [[0.0f32, 0.0f32], [4.0f32, 0.0f32], [4.0f32, 6.0f32], [0.0f32, 6.0f32]]

pub fn count() -> u64 { 4u64 }
pub fn at(i: u64) -> [f32; 2] { POINTS[i % 4u64] }
```

```venom
// The game script
@derive(std.Json)
pub struct State { pub next: u64 = 0u64 }

pub fn step(mut s: State, mut f: pe.Frame) {
    if f.tick % 60u32 == 0u32 { s.next = (s.next + 1u64) % route.count() }
    let p = route.at(s.next)
    f.set_translation("walker", [p[0], 0.0f32, p[1]])
}
```

A save of this game holds only `{"next": 2}`, however long the route is. Do not copy the points into the state.

## Test without a game instance

`sdk.libraries` returns each installed name, script and source digest. `sdk.invoke` runs a library method on a detached copy of up to 256 JSON arguments. This operation requires execution access and has no world handle. It commits nothing. The caller can choose 64 through 10,000,000 steps as `budget`. By default it allows 100,000 steps. The arguments can take up to 4 MiB. Return the new state explicitly when a test needs to see edits.

For a blank project, copy the [kit manifest](../kits/actions/1.0.0.json) into the project folder and install it. `$SID` and `$REV` are `session` and `revision` in the answer of `session.open`. The manifest includes library source for distribution. `$BOOK` is the text of the [example catalog](../kits/actions/example.json).

```sh
pe --session "$SID" kit.apply --base "$REV" --path 1.0.0.json --key install-actions
BOOK=$(cat kits/actions/example.json)
pe --session "$SID" sdk.invoke "{\"id\":\"actions.rules\",\"method\":\"inspect\",\"args\":[$BOOK]}"
pe --session "$SID" sdk.invoke "{\"id\":\"actions.rules\",\"method\":\"initial\",\"args\":[$BOOK]}"
pe --session "$SID" sdk.invoke "{\"id\":\"actions.rules\",\"method\":\"schema\",\"args\":[$BOOK]}"
```

`inspect` answers `{"ok":true,"issues":[]}` for a sound catalog.

## Items, abilities and conversations

The [actions library](../kits/actions/rules.venom) is an example of rules built entirely in Venom. Its `inspect` method checks quantities, flag predicates, item limits, references, translated text, unreachable dialogue and loops without structural exits. It assumes version 1 data with the declared arrays and maps. It cannot prove that a game's predicates become true. Test live choices with gameplay routes. `schema` returns a bounded SDK state contract. `initial` returns the corresponding inventory, holds, usage counts, cooldown deadlines, flags, quest steps, dialogue cursor and history.

A typical tick uses the following pattern. `near`, the context, should come from committed state. A player command may identify a choice or request an action. It cannot supply its own cost, grant, permission or visibility.

```venom
@derive(std.Json)
pub struct State { pub ledger: actions_rules.ActionState = actions_rules.ActionState {}, pub prompt: Option<str> = .None }

pub fn start() -> State { State { ledger: actions_rules.initial(book.catalog()) } }

pub fn step(mut s: State, mut f: pe.Frame) {
    let catalog = book.catalog()
    let near = actions_rules.Context { tick: f.tick.to_u64(), permissions: ["print"], origin: .Some([0.0, 0.0, 0.0]), forward: .Some([0.0, 0.0, -1.0]) }
    let printer = actions_rules.Target { id: "printer", action: "order", position: .Some([0.0, 0.0, -2.0]), observed: .Some(near.tick), visible: true }
    s.prompt = actions_rules.rank(catalog, s.ledger, near, [printer.clone()]).selected
    near.target = .Some(printer)
    for request in f.ui_events<actions_rules.Command>() {
        let reply = actions_rules.command(catalog, mut s.ledger, request, near)
        if reply.ok { f.event("accepted", request.kind) }
    }
}
```

The script `book` holds the catalog. Its `catalog()` returns an `actions_rules.Book`, for example with `std.json.decode<actions_rules.Book>(TEXT)` from a constant with the JSON text.

## Command rules

* `rank` reports each candidate and the first reason it fails. Eligible candidates sort by priority, distance and stable ID. Use `available` for a single prompt. A spatial action requires an origin, target ID, position and matching directional or sight information. When sight is required, provide the tick of the last visibility check and recompute it after movement before committing. Stale, absent and blocked checks fail separately.
* `reserve` takes an action ID and returns an expiring token. The ledger accounts for pending withdrawals and space needed by pending grants. `commit` rechecks the current context, target, permissions, predicates, quantities and cooldowns. Only then does it apply the receipt and remove the hold. `cancel` releases a hold without changing inventory. Repeating a spent token is rejected. Expired holds no longer count and are pruned at the next reservation.
* `advance` accepts one quest step whose predicate is true. The last step applies the reward once. `open` selects a dialogue. `dialogue` resolves the current line in a requested locale and reports enabled choices with rejection reasons. `choose` takes a choice ID and the previous turn number. A stale turn cannot perform another transition. The ledger keeps the last 1,024 accepted transitions and separate persistent counts for one-time effects.
* `exercise(book, state, request, ctx)` returns both reply and updated state for detached checks. Use `command` directly inside gameplay to avoid copying an entire ledger into an event.

The example exercises an expired hold, moving out of range, a changed counter, blocked sight, cancelled spending, a cooldown, a stale choice and repeated rewards.
