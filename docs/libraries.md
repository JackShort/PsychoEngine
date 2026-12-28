# Shared gameplay logic

Register a script once in `game.play.sdk.libraries`. Each key is a library ID and its value is a project script ID. A script body returns a record of functions. Both `step(f)` and a behavior hook can call `useLibrary(id)`. Each call creates fresh local variables. Keep durable data under the calling behavior or game’s typed state. A function uses its caller's VM step and memory allowances. No extra world permissions are granted. The player ships the compiled bytecode, with no source text.

A kit may supply `sdk.libraries` and matching `sdk.scripts`. Both names must begin with the kit namespace. Installation, version checking, migration and rollback follow [the kit protocol](kits.md). Use `dependencies.walk` to trace `library:ID` back to its script and forward to `orders.venom`. A library can call another registered library. The dependency graph knows which libraries the program includes. It does not infer runtime function dispatch.

## Size limits

Script source, fixed data and saved state have separate limits:

| What | Limit |
| --- | --- |
| Script source | No size limit for game, library and behavior scripts, alone or together. One API request holds at most 2 MiB, so a single `script.set` must fit in that. |
| Fixed data in a library | No limit in bytes. It counts as script source, and does not count as state. |
| Opening state | 32 KiB of JSON. This covers `play.state`, a level's opening state (`play.state` with the level's `state` laid over it) and the `state` of a preview series. |
| State returned by a step | 64 KiB of JSON |
| State of one behavior binding | 16 KiB of JSON |
| Nesting of any value a script gets or returns | 100 levels, counted from the outside of what the engine passes |

State limits are small because every save and checkpoint copies the state. An error over the 32 KiB or 64 KiB limit gives the actual size and the largest top-level keys.

Write large tables out as literals, which cost almost no VM steps. Where a library is loaded only once, its loading counts for no call. A call that finds it missing stops, the library loads, and the call starts again, so it takes the same steps in every replay, after a seek and on any number of threads. Each library may take 300,000 steps more than the largest budget of the game's scripts. With the web budgets that is enough for a table of about 250,000 numbers. A library that calls `useLibrary` while its own body runs, or that makes an object with its own `toString` or `valueOf` there, is not kept. Its body runs in every call and counts there. A loop that generates a table in any other place uses the steps of its call. One step of the world script has 16 million by default. With the web budgets (`game.budgets.target` is `"web"`) it has 250,000, and a loop that pushes 20,000 values already goes over that. `qa.check` does not report this, so run the game for a few ticks. A library can make two million arrays, objects and functions while it loads, and so can every call. Strings have a limit of their own, four million. What was cleared away during the call counts as well. One long array counts once, a table with an array for each row counts once per row. The libraries that one call uses can hold 256 MB together, where an object takes 64 bytes, each of its fields 32 and each entry of an array 16. These limits are the same on any number of threads and after a seek.

## Keep fixed data out of saved state

Put animation samples, lookup tables, paths and other data that never changes in a library. Keep only what changes in state. Here the route is fixed and the walker's progress is saved:

```js
// scripts/route.psy, registered as game.play.sdk.libraries.route
const points = [[0, 0], [4, 0], [4, 6], [0, 6]]
return {
  count: points.length,
  at: (i) => points[i % points.length]
}
```

```js
// The game script, with "play": {"state": {"next": 0}}
return {step(f) {
  const route = useLibrary("route")
  const next = f.tick % 60 === 0 ? (f.state.next + 1) % route.count : f.state.next
  const [x, z] = route.at(next)
  return {state: {next}, actors: {walker: {translation: [x, 0, z]}}}
}}
```

A save of this game holds only `{"next": 2}`, however long the route is. Do not copy the points into the returned state.

With only `const` data and pure functions at the top level, the engine builds the library once and shares it between ticks. A library that is one JSON value, `return {"points": [[0, 0], [4, 0]]}`, is the fastest form for large tables.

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

The example exercises an expired hold, moving out of range, a changed counter, blocked sight, cancelled spending, a cooldown, a stale choice and repeated rewards.
