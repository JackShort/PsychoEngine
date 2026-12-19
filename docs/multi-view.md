# Controllers, split screen and multi-view rendering

This page covers several controllers on one machine, controller rumble from gameplay, rendering one committed frame from several cameras, local split-screen play and stereo output.

## Several controllers

The player polls every connected controller on each display frame. Nothing needs to be selected in a menu.

| Shell | Behavior with more than one controller |
|---|---|
| Portable interface (`platform.mjs`) and network seat (`network/controls.mjs`) | Every controller drives the game. Buttons combine through the same action queue as the keyboard. Each stick axis takes the larger deflection. |
| DOM shell (`arcade.mjs`) | One controller is in use at a time. Press a button on another one while the first rests to switch. |

A controller that connects while a button is held, or with a stick off centre, stays silent until that control returns to neutral. Unplugging a controller releases only what it held. In the DOM shell, unplugging the controller in use pauses the game, as before. A different device appearing on the same browser index is treated as a new controller.

`inspect().input.pads` in the portable shell lists the connected controllers with their browser index, device name, seat, whether they have been used and whether they expose a rumble motor. `changes` keeps the last 32 connect, join, rejoin and disconnect records.

## Rumble

A world `step` can return `rumble` beside `sounds` and `events`.

```js
return {
  step(f) {
    const out = { state: f.state }
    if (f.pressed.fire) out.rumble = [{ strong: 0.8, weak: 0.3, ticks: 12 }]
    return out
  }
}
```

| Field | Meaning |
|---|---|
| `strong` | Low-frequency motor, 0 to 1. Defaults to 0. |
| `weak` | High-frequency motor, 0 to 1. Defaults to 0. |
| `ticks` | Duration in 60 Hz ticks, 1 to 300. Required. |
| `seat` | Zero-based local seat, 0 to 3. Omit it to reach every controller in use. |

A tick accepts up to eight requests. An unknown field, a value out of range or a ninth request rejects the tick like any other invalid step result, and nothing from that tick is committed.

Each request becomes one `haptic` event with the same fields in its detail. The request is never stored in the game state, so the state digest and a recording are identical with and without it. The event stream stays deterministic: a replay, a seek and a restore reproduce the same `haptic` events at the same ticks.

The page plays an event on the controllers of the named seat. It plays only cues from live play that are at most 12 ticks old. Replays, seeks, restores, a paused or unfocused page and repeated state messages stay silent, and leaving play stops any running effect. The `haptics` platform command with `{"enabled": false}` turns rumble off for the player and stores the choice in `localStorage`.

In a network game the seat is the peer's seat number. A cue with a seat shakes the controllers of that peer only. A cue without one reaches every peer.

Rumble uses the browser's `vibrationActuator.playEffect("dual-rumble")`, or the older `hapticActuators[0].pulse` when that is all a browser has. A controller with neither is counted under `unsupported` and skipped.

Limits of this version:

- Rumble is available from the world `step` result, in plain and SDK games. Behavior callbacks have no `c.rumble` call. That would change `crates/world/src/sdk/api.psy`, which is compiled into every SDK game and is part of its simulation id.
- Trigger motors are not addressed.
- No physical controller was attached while this was built. The tests drive the real browser polling path with synthetic `Gamepad` objects and a recording actuator.
