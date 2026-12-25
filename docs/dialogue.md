# Dialogue

The `dialogue` kit runs branching conversations. A node holds a line and its choices. A choice can carry a condition and effects, and both can reach an [inventory](inventory.md) and a [quest](quests.md) journal as well as the conversation's own flags and counters. It is a Psychoscript [library](libraries.md) named `dialogue.rules`. It draws nothing. `view` returns the current line as data, and a UI sends back the ID of a choice.

## Install

Apply [saves](../kits/saves/1.1.0.json), [inventory](../kits/inventory/1.0.0.json), [quest](../kits/quest/1.0.0.json) and then [the dialogue manifest](../kits/dialogue/1.0.0.json) with `kit.apply`. Run `python3 kits/dialogue/bundle.py` after editing [rules.psy](../kits/dialogue/rules.psy).

## Catalog

[example.json](../kits/dialogue/example.json) is a lamp keeper who gives a quest, sells herbs and takes the delivery. One of its nodes follows.

```json
{
  "version": 1,
  "flags": { "met": false, "gifted": false },
  "counters": { "bought": 0 },
  "locales": { "en": { "keeper": "Lamp keeper", "keeper.shop": "Two coins a herb.", "buy": "Buy a herb.", "back": "That is all." } },
  "dialogues": {
    "keeper": {
      "entry": [
        { "node": "thanks", "when": { "quest": { "id": "lamp", "is": "completed" } } },
        { "node": "greet" }
      ],
      "nodes": {
        "shop": { "speaker": "keeper", "text": "keeper.shop", "choices": [
          { "id": "buy", "label": "buy", "next": "shop", "effects": [
            { "move": { "from": "hero", "to": "merchant", "item": "coin", "count": 2 } },
            { "move": { "from": "merchant", "to": "hero", "item": "herb" } },
            { "notify": { "signal": "herb.picked" } },
            { "add": { "counter": "bought", "amount": 1 } }
          ] },
          { "id": "back", "label": "back" }
        ] }
      }
    }
  }
}
```

| Field | Meaning |
| --- | --- |
| `flags`, `counters` | Every flag and counter with its starting value. Conditions and effects may name only these. |
| `locales` | Text per locale. Every key a node or choice uses must exist in every locale. |
| `entry` | A node ID, or up to 64 `{node,when}` options. The first option whose condition holds opens the conversation. |
| `nodes[].text`, `speaker` | Locale key of the line, and an optional speaker ID. A locale entry under the speaker ID is its display name. |
| `nodes[].effects` | Effects applied each time the conversation arrives at the node. |
| `nodes[].choices` | 1 to 64 choices. Each has an `id`, a `label` key and optional `when`, `effects`, `next` and `hide`. A choice without `next` ends the conversation. |
| `nodes[].next`, `label` | A node without `choices` offers one choice with the ID `continue`. It leads to `next`, or ends the conversation. `label` is its locale key. |
| `hide` | Leave the choice out of `view` while its condition fails. Without it the choice is listed as disabled. |

A catalog has up to 4,096 dialogues of up to 4,096 nodes and up to 128 locales.

### Conditions

A condition is an object with one field.

| Condition | True when |
| --- | --- |
| `{all:[...]}`, `{any:[...]}`, `{not:c}` | Up to 64 members, nested up to 16 deep. |
| `{flag:{id,is}}` | The flag equals `is`, which defaults to true. |
| `{counter:{id,min,max}}` | The counter is within the bounds given. |
| `{visited:{node,dialogue,min}}` | The node has been reached at least `min` times, by default once, in this dialogue or the one named. |
| `{item:{holder,item,count}}` | The holder has at least `count` of the item, by default 1. |
| `{room:{holder,item,count}}` | The holder can accept that many more. |
| `{worn:{holder,slot,item}}` | The slot holds the item, or anything if no item is given. |
| `{quest:{id,is}}` | The quest status is `locked`, `available`, `active`, `completed` or `failed`. |
| `{stage:{quest,id}}` | The quest is active at that stage. |
| `{objective:{quest,id,min}}` | The objective is done, or its count is at least `min`. |

### Effects

| Effect | Change |
| --- | --- |
| `{set:{flag,value}}` | Sets a flag. |
| `{add:{counter,amount}}` | Adds a positive or negative whole amount. A counter cannot go below zero. |
| `{give:{holder,item,count}}`, `{take:{holder,item,count}}` | Adds or removes items. |
| `{move:{from,to,item,count}}` | Transfers items between holders. |
| `{equip:{holder,slot,item}}`, `{unequip:{holder,slot}}` | Changes equipment. |
| `{start:{quest}}`, `{fail:{quest,reason}}` | Starts or fails a quest. |
| `{progress:{quest,objective,amount}}` | Advances one objective. |
| `{notify:{signal,amount}}` | Reports a signal to every active quest. |

A node or choice takes up to 64 effects. They run in order against copies of the flags, counters, inventory and quests. If any effect is refused, nothing changes and the reply carries that effect's reason, such as `insufficient`, `capacity` or `locked`. A choice also applies the arrival effects of the node it leads to, so a choice is refused when its destination cannot be entered.

### Checking a catalog

`inspect(book,{inventory,quests})` returns `{ok,issues}` with a `code` and `path` per fault. With the two other catalogs it also checks every holder, item, equipment slot, quest, stage and objective a condition or effect names. Codes are `version`, `count`, `identifier`, `dialogue`, `entry`, `node`, `choice`, `target`, `locale`, `flag`, `counter`, `condition`, `effect`, `holder`, `item`, `slot`, `quantity`, `quest`, `status`, `stage`, `objective`, `signal`, `unreachable` and `no_exit`. `unreachable` marks a node no entry leads to. `no_exit` marks a node from which no path ends the conversation. Both are reported only once every link resolves. `inspect` follows links, not conditions, so it cannot prove a choice ever becomes available. Check live paths with routes.

The other calls assume a catalog that passed `inspect`, so run it when the catalog changes, not every tick.

## State and the world

`initial(book)` returns `dialogue`, `node`, `turn`, `flags`, `counters`, a visit count per node and a `history` of the last 32 choices. `schema(book)` returns the closed typed-state schema. One state serves every dialogue in the catalog, and one conversation is open at a time.

Calls that test conditions or apply effects take a `world`.

```js
const world={tick:f.tick,inventory:{book:items,state:s.inventory},quests:{book:tasks,state:s.quests}}
```

Either part may be left out. A condition or effect that needs a missing part answers `world`. The inventory and quest states are edited in place, like every other kit call.

## Commands

| Call | Behavior |
| --- | --- |
| `open(book,s,dialogue,world)` | Picks the entry node, applies its effects and makes it the current line. Answers `busy` while another conversation is open and `entry` when no entry condition holds. |
| `view(book,s,locale,world)` | The current line: `dialogue`, `node`, `turn`, `speaker`, `name`, `key`, `text` and `choices`. |
| `choose(book,s,choice,turn,world)` | Takes a choice by ID. `turn` must be the turn from the view the player saw. |
| `close(book,s)` | Ends the conversation without choosing. |
| `command(book,s,cmd,world)` | Dispatches `{kind:"open",dialogue}`, `{kind:"choose",choice,turn}` and `{kind:"close"}`. |

A row in `choices` holds `id`, `key`, `label`, `enabled`, `reason` and `detail`. A disabled choice names what is missing, for example `{reason:"stage",detail:"lamp"}` or `{reason:"insufficient",detail:"coin"}`. `key` is the locale key, for a UI that keeps its own strings. `view` tests each choice against copies, so what it reports as enabled is what `choose` accepts in the same tick.

`turn` rises on every open, choice and close. A choice sent for an earlier turn answers `stale`, so a double click cannot take two steps. A player request carries only IDs. The catalog decides every cost and grant.

Replies are `{ok:true,...,events}` or `{ok:false,reason,id}`, and a rejected call changes nothing. Rejection reasons of the kit itself are `dialogue`, `busy`, `entry`, `stale`, `choice`, `closed`, `locale`, `world`, `command` and the condition names. Refused effects pass through the inventory and quest reasons.

A reply from `open` or `choose` lists `rewards` from any quest the effects completed, as `{quest,reward}`. The kit does not interpret them. The [example game](../kits/dialogue/example.psy) pays them into the pack.

## Events

`publish(f,reply)` forwards the events of a reply as game events and SDK messages. A reply also carries the `inventory.*` and `quest.*` events of its effects, in the order they happened.

| Event | Detail |
| --- | --- |
| `dialogue.opened` | `dialogue`, `node` |
| `dialogue.line` | `dialogue`, `node`, `turn` |
| `dialogue.chosen` | `dialogue`, `node`, `choice`, `next` |
| `dialogue.closed` | `dialogue` |
| `dialogue.restored` | `dialogue`, `node` |

## Save and restore

`save(s)` returns the section for a [save slot](saves.md), `contract()` the version this release reads, and `restore(book,section)` a checked `state`. A node the catalog lacks, a flag or counter set that differs from the catalog, or a malformed history rejects the section. A conversation saved in the middle resumes on the same line. Arrival effects are not applied again.

The example writes all three kits to one slot and takes all three back or none.

```js
saves.command(s.saves,e,{tick:f.tick,
  sections:{inventory:bag.save(s.inventory),quest:quests.save(s.quests),dialogue:talks.save(s.talk)},
  contract:{inventory:bag.contract(),quest:quests.contract(),dialogue:talks.contract()}})
const parts=[bag.restore(items,reply.sections.inventory),quests.restore(tasks,reply.sections.quest),
  talks.restore(book,reply.sections.dialogue)]
if(parts.every(part=>part.ok)){
  s.inventory=parts[0].state
  s.quests=parts[1].state
  s.talk=parts[2].state
}
```

## Relation to the actions kit

The older [actions library](libraries.md) keeps a small inventory, quest steps and a dialogue cursor in one ledger with reservations and spatial checks. These four kits keep each system in its own state with its own save section. Use one or the other for a given game.

## Cost

Measured with `sdk.invoke` on the example catalogs: `view` about 4,100 steps for a node with two choices, `choose` 4,300 for a purchase with four effects, `restore` 5,400 and `inspect` 31,000. A world step has at least 250,000. `view` costs about as much as trying every listed choice, so build it once a tick.

## Tests

```sh
./scripts/with-env cargo test --locked -p engine --lib kit::gameplay
./scripts/with-env python3 tests/plugins/dialogue.py --browser
```

The Rust tests cover entry conditions, stale and unknown choices, hidden and disabled choices, every condition kind, a choice whose second effect fails leaving all three states untouched, quest rewards, walking away, the typed-state schema, catalog faults, rejected sections, and one save slot restoring inventory, quests and dialogue in a run that replays by recording and by seeking and in a second run that receives the slot as a document. The Python check sends 21 requests through `sdk.invoke`, plays the same requests through the example game on the native and browser runners with a save and a load in the middle, and carries the slot between two CLI runs. It needs `target/release/engine` and the WebAssembly player from `scripts/build.sh`.
