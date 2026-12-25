# Save slots

The `saves` kit keeps named save slots inside a game's own state. A slot holds one or more versioned sections, and each section belongs to whichever kit or game script wrote it. The [inventory](inventory.md), [quest](quests.md) and [dialogue](dialogue.md) kits store their state this way, so one slot restores all three.

The kit is a Psychoscript [library](libraries.md) named `saves.slots`. It reads no host, clock or outside storage. Every call is an ordinary state change, so a recording, `run.seek`, `run.fork` and `run.snapshot` reproduce slots exactly as they reproduce the rest of the state.

## Install

Apply [the manifest](../kits/saves/1.1.0.json) with `kit.apply` as described in [kits](kits.md). The other three gameplay kits declare `saves@1` in `requires`. Run `python3 kits/saves/bundle.py` after editing [slots.psy](../kits/saves/slots.psy) to rebuild the manifest.

Put a store in the starting state and, if the game uses a typed state, add its shape to `play.sdk.stateSchema`.

```js
const saves=useLibrary("saves.slots")
const store=saves.initial({slots:4,bytes:8192})
const shape=saves.schema({purse:{type:"object",properties:{coins:{type:"integer"}}}},{slots:4})
```

`initial` accepts 1 to 4,096 slots of 256 bytes to 64 MiB each, and defaults to 32 slots of 1 MiB. The store is part of the world state. With the budgets of a web page that state may take 64 KiB, times the scale of its script budget, so a game for browsers names smaller numbers, as above. `schema` takes one data schema per section ID and returns the closed schema for the whole store.

## Write, list, load and remove

Every function takes the store first and edits it in place. A reply is `{ok:true,...}` or `{ok:false,reason,id}`. A rejected call leaves the store unchanged.

| Call | Result |
| --- | --- |
| `write(store,name,sections,{tick,label})` | Creates or replaces a slot. `sections` maps a section ID to `{version,data}`. Replies with `serial`, `bytes` and `created`. An omitted label keeps the label of the slot it replaces. |
| `list(store)` | Rows of `name`, `label`, `tick`, `serial`, `bytes` and section versions, ordered by name. |
| `view(store)` | The same rows with `count`, `limit`, `free` and the name of the `latest` slot. Use it as UI data. |
| `load(store,name,contract)` | A detached copy of the sections, converted to the versions in `contract`. The stored slot is not changed. |
| `remove(store,name)` | Deletes the slot. |

Names and section IDs use letters, digits, `.`, `_` and `-`, start with a letter or digit and are at most 64 characters. A slot may hold 256 sections. `serial` rises by one on every write to the store, so the highest serial is the most recent save.

Rejection reasons are `name`, `sections`, `section`, `meta`, `full`, `size`, `missing`, `absent`, `newer`, `migration`, `format`, `document`, `damaged`, `exists` and `command`.

## Requests from a player

`command(store,cmd,ctx)` runs a request that arrives as data, such as a UI event. `cmd.kind` is `write`, `load`, `remove`, `exportSlot` or `importSlot`, and `cmd.slot` names the slot. The request never carries the saved data. The game supplies `ctx.tick`, `ctx.sections` and `ctx.contract`.

The [example game](../kits/saves/example.psy) fills a purse every tick and handles each request in three lines.

```js
const reply=saves.publish(f,saves.command(s.saves,e,{tick:f.tick,contract,
  sections:{purse:{version:1,data:{coins:s.coins}}}}))
if(reply.ok&&e.kind==="load")s.coins=reply.sections.purse.data.coins
```

A UI sends `{type:"saves",kind:"write",slot:"camp",label:"Camp"}` in `uiEvents`. Input is part of the recording, so a replay makes the same save at the same tick.

## Versions and migration

A section records the version of the data it holds. A reader states the version it understands and how to reach it.

```js
const contract={purse:{version:3,migrations:[
  {from:1,to:2,rename:{gold:"coins"},remove:["scratch"]},
  {from:2,to:3,defaults:{gems:0}}
]},map:{version:1,optional:true}}
const reply=saves.load(store,"camp",contract)
```

A step applies `rename`, then `remove`, then `defaults` to the top-level fields of the section data, the same vocabulary as [kit migrations](kits.md). A step may instead carry `apply(data)` for deeper changes when the contract is built in game script. Steps run in order from the stored version. A missing step or a rename onto an existing field answers `migration`. Data newer than the reader answers `newer`. A section the slot lacks answers `absent` unless the contract marks it `optional`. `reply.migrated` lists each converted section with its old and new version.

`progress(document,contract)` does this for the sections of [`f.progress`](progress.md), each on its own. `upgrade(section,want)` performs the same conversion on one section. The gameplay kits call it from their own `restore`, and a game can call it for its own sections.

The store and every document carry `format`, now 1. `adopt(store)` returns a store converted to the current format for use in a reload `migrate` hook, and answers `newer` for a store written by a later release. A later format adds one conversion step to the table at the top of the library.

## Carry a slot between runs

For what a player keeps across runs and updates, such as unlocks, use [progress](progress.md). The player stores it for you. The documents here are for a host of your own.

A recording is tied to one simulation, so it may not open in a patched game. A document does. `exportSlot(store,name)` returns `{format,name,label,tick,bytes,sections}`. The example puts it in `ui.document`, where a host reads it with `play.inspect` and stores it wherever it keeps player data.

To bring it back, the host sends `{type:"saves",kind:"importSlot",document}` as a UI event. `importSlot(store,document,{as,overwrite})` checks the format and field set, compares `bytes` with the size of the sections and stores the slot. It answers `exists` unless `overwrite` is true. The document is part of the recorded input, so the second run replays without the first.

`bytes` catches a cut or merged copy. It is not a checksum. A scripted checksum costs about 50 VM steps per character, which would spend most of a tick on one slot, so integrity of stored bytes is left to the host. Each gameplay kit validates its own section against its catalog before using it.

## Events

A successful `write`, `load`, `remove` or `importSlot` reply carries `events`. `publish(f,reply)` forwards each as a game event and as an SDK message, then returns the reply.

| Event | Detail |
| --- | --- |
| `saves.written`, `saves.imported` | `slot`, `serial`, `tick`, `bytes` |
| `saves.loaded` | `slot`, `serial`, `tick` |
| `saves.deleted` | `slot` |

The run ledger lists them as `game.saves.written` and so on. A behavior that declares the event in `subscribe` receives it in `onMessage` on the next tick.

## Cost

Measured with `sdk.invoke` on a 2.3 KiB section: `write` about 2,000 steps, `load` 900, `exportSlot` 600 and `importSlot` 2,400. A world step has at least 250,000.

## Tests

```sh
./scripts/with-env cargo test --locked -p engine --lib kit::gameplay
```

The Rust tests install the kit on a blank project and cover rejected requests, the typed store schema, section migration, document checks, a save and load inside one run, a document carried into a second run, and replay by recording and by seeking. The Python check repeats the detached calls through `sdk.invoke`, plays the example route on the native and browser runners, and moves a document between two CLI runs. It needs `target/release/engine` and the WebAssembly player from `scripts/build.sh`. Omit `--browser` to skip the browser runner.
