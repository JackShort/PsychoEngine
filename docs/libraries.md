# Shared gameplay logic

Register a script once in `game.play.sdk.libraries`. Each key is a library ID and its value is a project script ID. A script body returns a record of functions. Both `step(f)` and a behavior hook can call `useLibrary(id)`. Each call creates fresh local variables. Keep durable data under the calling behavior or game’s typed state. A function uses its caller's VM step and memory allowances. No extra world permissions are granted. Library, behavior, and game script source share the 256 KiB user gameplay script limit (excluding the engine SDK prelude). Ship the compiled bytecode, with no source text in the player.

A kit may supply `sdk.libraries` and matching `sdk.scripts`. Both names must begin with the kit namespace. Installation, version checking, migration and rollback follow [the kit protocol](kits.md). Use `dependencies.walk` to trace `library:ID` back to its script and forward to `orders.psbc`. A library can call another registered library. The dependency graph knows which libraries the program includes. It does not infer runtime function dispatch.

## Keep fixed data out of saved state

Saved state is copied into every save and checkpoint, so its size is limited. Opening state can hold 32 KiB of JSON. That covers `play.state`, a level's opening state (`play.state` with the level's `state` laid over it) and the `state` of a preview series. The state a step returns can hold 64 KiB. An error over either limit gives the actual size and the largest top-level keys.

Animation samples, lookup tables and other data that never changes belong in a library, whose compiled source is not part of the state:

```js
// scripts/clips.psy, registered as game.play.sdk.libraries.clips
const walk = [[0, 1.2, 0], [0.01, 1.21, 0.02] /* ... */]
return {at: (i) => walk[i % walk.length]}
```

With only `const` data and pure functions at the top level, the engine builds the table once and shares it between ticks. In gameplay, call `useLibrary("clips").at(f.tick)` and keep only the changing values, such as the clip name and time, in `state`.

## Test without a game instance

`sdk.libraries` returns each installed name, script and source digest. `sdk.invoke` runs a library method on a detached copy of up to 32 JSON arguments in the deterministic gameplay VM. This operation requires execution access and has no world handle. It commits nothing. The caller can choose 64 through 250,000 steps. By default it allows 100,000 steps and up to 128 KiB of arguments. Return the new state explicitly when a test needs to see edits.

For a blank project, send the following to `script.run` and provide the [kit manifest](../kits/actions/1.0.0.json) and [example catalog](../kits/actions/example.json) as `input.manifest` and `input.book`. The manifest includes library source for distribution.

```js
const kit=await call("kit.apply",{
  base:ctx.revision,manifest:ctx.input.manifest,requestKey:ctx.task+"/install"
})
const invoke=async method=>(await call("sdk.invoke",{
  revision:kit.revision,id:"actions.rules",method,args:[ctx.input.book]
})).result
const review=await invoke("inspect")
if(!review.ok)return review
return {revision:kit.revision,stock:await invoke("initial"),schema:await invoke("schema")}
```

## Items, abilities and conversations

The [actions library](../kits/actions/rules.psy) is an example of rules built entirely in Psychoscript. Its `inspect` method checks quantities, flag predicates, item limits, references, translated text, unreachable dialogue and loops without structural exits. It assumes version 1 data with the declared arrays and maps. It cannot prove that a game's predicates become true. Test live choices with gameplay routes. `schema` returns a bounded SDK state contract. `initial` returns the corresponding inventory, holds, usage counts, cooldown deadlines, flags, quest steps, dialogue cursor and history.

A typical tick uses the following pattern. `ctx` should come from committed state. A player command may identify a choice or request an action. It cannot supply its own cost, grant, permission or visibility.

```js
const actions = useLibrary("actions.rules")
const preview = actions.rank(book, f.state.ledger, ctx, candidates)
const reply = actions.command(book, f.state.ledger, request, ctx)
if (reply.ok) f.event("accepted", reply)
```

## Command rules

* `rank` reports each candidate and the first reason it fails. Eligible candidates sort by priority, distance and stable ID. Use `available` for a single prompt. A spatial action requires an origin, target ID, position and matching directional or sight information. When sight is required, provide the tick of the last visibility check and recompute it after movement before committing. Stale, absent and blocked checks fail separately.
* `reserve` takes an action ID and returns an expiring token. The ledger accounts for pending withdrawals and space needed by pending grants. `commit` rechecks the current context, target, permissions, predicates, quantities and cooldowns. Only then does it apply the receipt and remove the hold. `cancel` releases a hold without changing inventory. Repeating a spent token is rejected. Expired holds no longer count and are pruned at the next reservation.
* `advance` accepts one quest step whose predicate is true. The last step applies the reward once. `open` selects a dialogue. `dialogue` resolves the current line in a requested locale and reports enabled choices with rejection reasons. `choose` takes a choice ID and the previous turn number. A stale turn cannot perform another transition. The ledger keeps the last 64 accepted transitions and separate persistent counts for one-time effects.
* `exercise(book, state, request, ctx)` returns both reply and updated state for detached checks. Use `command` directly inside gameplay to avoid copying an entire ledger into an event.

Run `python3 tests/libraries.py --browser` to install the kit in a new project, reject a broken translation, an unreachable line and a dead-end loop, then compare all ledger fields across detached calls, native execution and the browser module. The example exercises an expired hold, moving out of range, a changed counter, blocked sight, cancelled spending, a cooldown, a stale choice and repeated rewards.
