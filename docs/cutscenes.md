# Cutscenes in a running game

A game can keep camera sequences in `game.play.sequences` and start, skip and stop them from its scripts. The world itself plays them, tick by tick. They are part of its state, so they go through saves, replays, forks, level changes and network games, and a run without a picture gives the same events. The browser player and the desktop player show them without any code of their own.

For films from recorded takes see [cinema.md](cinema.md). A web page that hosts the player can also show a sequence of its own, see [embed.md](embed.md#sequence-playback).

## A first cutscene

[cutscene.psy](../examples/programs/cutscene.psy) builds a small scene with a gate, plays its cutscene to the end in one run, skips it in another and compares the two. Run it on a blank project with `script.run`. The parts that matter:

```json
{"play": {
  "controls": {"move": true, "actions": [{"id": "skip", "label": "Skip", "key": "Space"}]},
  "sequences": {"gate": {
    "version": 1, "fps": [24, 1],
    "shots": [
      {"id": "approach", "range": [0, 48], "tracks": {
        "fov": 38, "target": [3, 1.2, 0],
        "eye": {"keys": [{"frame": 0, "value": [-1, 1, 5]}, {"frame": 48, "value": [1, 2, 4]}]}}},
      {"id": "opening", "range": [48, 120],
        "tracks": {"eye": [4.6, 0.5, 2.6], "target": [3, 1.6, 0], "fov": 45},
        "actors": {"gate": {"tracks": {"translation": {"keys": [{"frame": 54, "value": [3, 1, 0]}, {"frame": 108, "value": [3, 3.2, 0]}]}}}}}
    ],
    "markers": [{"frame": 108, "label": "open"}],
    "cues": [{"frame": 54, "cue": "thud"}]
  }}
}}
```

```js
return {
  onTrigger(c, touch) {
    if (touch.phase === "begin" && !c.sequence())
      c.playSequence("gate", {blendIn:20, blendOut:30, holdInput:true, skip:"skip"})
  },
  onSequence(c, event) {
    if (event.type === "end") c.state.opened = true
  }
}
```

## Commands

| Call | What it does |
| --- | --- |
| `c.playSequence(name, options)` | Plays a sequence from its first frame. One that already plays stops. An unknown name fails the tick. |
| `c.skipSequence()` | Ends the sequence as if it had been watched. Does nothing if it may not be skipped. |
| `c.stopSequence()` | Stops it where it is. Always works. |
| `c.sequence()` | What plays at this tick, or `null`: `name`, `shot`, `frame`, `frames`, `seconds`, `duration`, `speed`, `canSkip` and `holdsInput`. |

| Option | Default | Meaning |
| --- | --- | --- |
| `speed` | 1 | 0.05 to 8. Sounds play faster or slower only by their own `pitch`. |
| `blendIn`, `blendOut` | 0 | Ticks, up to 600, in which the picture goes from the game's camera to the sequence and back. 0 is a cut. |
| `holdInput` | false | Scripts and plugins see no controls of any player. Interface events still arrive. A key still held at the end counts as pressed only when it is pressed again. |
| `skip` | false | `true` allows the command. The name of a control allows the command and lets that control skip, also while the input is held. It is a control like any other in `play.controls`, so its key, controller button and touch button all work. |
| `prepare` | 0 | Starts so many ticks later, up to 600. Until then the player sees and plays the game as before, with its own camera and input, while a [streamed world](streaming.md) loads around the first shot. To cover the wait, fade out in the interface. `stopSequence` calls it off. |

A command takes effect at the start of the next tick, before the scripts run. Only one counts per tick, the last one given.

In a game without the SDK, `step(f)` returns `sequence:{play:"gate", blendIn:20}`, `{skip:true}` or `{stop:true}` and reads `f.sequenceState` and `f.sequenceEvents`.

## Events

`onSequence(c, event)` hears of everything the sequence does, also in ticks in which the behavior would rest. If the behavior lists its `hooks`, add `onSequence` there. The world script can have the hook as well.

| `event.type` | When |
| --- | --- |
| `start` | The first frame is shown. |
| `marker` | A marker was reached. `label` names it. After a skip, markers that weren't reached come with `skipped: true`. |
| `skip` | The player or a script skipped. The markers that are left and `end` follow in the same tick. |
| `end` | It is over, watched or skipped (`skipped` tells which). |
| `stop` | It was stopped, by a script, by another sequence, or by a live edit that removed it. No `end` follows. |

Every event has `name` and `frame`. The run's log has them as `sequence.start` and so on. Put what the story needs into `end`, which comes either way.

## What a skip leaves behind

**After a skip the world has what it would have after watching to the end, as far as the sequence itself goes.** In detail:

- When a shot is over, its tracks are written once more at its last frame. A skip does this for the shot on screen and for all shots after it, in order. So parameters, weather and actors get the same last values.
- All triggers and markers that are left fire in the tick of the skip, in the order of their frames and with `skipped: true`. A sequence has at most 32 triggers and 64 markers, so that this fits in one tick. Scripts that react to them still share the usual budgets of a tick. If they go over, the tick fails with the reason, as always.
- Sounds that haven't started are not played, and neither are their captions. Sounds of the sequence that still play are stopped, if they have a known length.
- A clip that a shot plays goes to its last frame there. After the end it is the game's again.

Two things differ. The ticks do, so whatever else runs in the game has had less time. And what scripts did between the events is theirs: a script that adds up something in every tick of the sequence adds less.

`stop` writes and fires nothing more. The actors stay where they are.

## Who has the say

- **Camera.** The sequence's picture replaces the game's. The script goes on setting its own camera underneath, and the picture returns to that. Split screen shows one picture while a sequence plays, without a blend.
- **Parameters.** While a shot with a track for a parameter is on screen, what scripts write to that parameter is ignored.
- **Actors and weather.** Tracks are laid over what the scripts set in the same tick. Fields without a track stay with the script. A moved body behaves as if a script had moved it. The values stay after the sequence.
- **Pause.** The sequence counts in ticks of the world. It stands still while the game is paused, and while `scripts` is frozen.
- **Cuts.** A cut between two shots is marked as such. No picture lies between the two, and both players start their smoothing over time and motion blur anew. Actors that the new shot sets jump there as well.
- **Levels.** A sequence goes on in the next level. A camera or actor that the level doesn't have is passed over, and the game's camera shows. Places count from where the level opened, like those of scene cameras.
- **Streamed worlds.** While a sequence plays, the world is also loaded where the picture is, and around the next shot from 180 ticks before its cut. For a first shot that is far away use `prepare`. The place of the player stays loaded, so raise `stream.budget.maxLive` if both don't fit.
- **Several players.** One sequence plays for all. On a split screen every player can skip. In a [room](network.md) every seat that owns the control named in `skip` can, so give it to one seat if only the host should. For a vote, set `skip: true`, count the votes in the script and call `skipSequence`. Votes from controls need `holdInput: false`. Because the sequence is part of the state, a corrected prediction corrects it too. Events and sounds reach a player once, when the host has confirmed them.
- **A sequence of the page.** If the page that hosts the player loads a sequence, that one has the picture. The game's sequence stays in the state, moves only when the game's ticks do, and shows again after `clear`.
- **Films.** A shot with `camera: "game"` in an offline film shows the cutscene as the player saw it.

## What a sequence can hold

The format is version 1 of the [film sequences](cinema.md#time-and-tracks), without what needs a recorded take or an offline renderer.

| Part | Fields |
| --- | --- |
| Shot | `id`, `range`, `camera` (a scene camera or `"game"`), `dissolve`, `tracks`, `actors`, `params` |
| Camera tracks | `eye`, `target`, `rotation`, `focalMm`, `fov`, `roll`, `aperture` (f-number), `focusMeters`, `shutter` (degrees), `nearMeters`, `farMeters` |
| Light tracks | `sun`, `strength`, `fog`, `rain`, `wind`, `exposure` |
| Actor | `clip` and the tracks `translation`, `rotation`, `scale`, `seconds`, `tint`, `emission`, `opacity`. The entity needs a `Driver`, which can be empty. |
| Cue | `frame`, `cue`, `gain`, `pitch`, `bus`, `at` |

`sensorMm`, `crop` and `aspect` only turn `focalMm` into an angle, so they add no black bars. With `aperture` the picture has depth of field. The focus is at `target` unless `focusMeters` says otherwise. `shutter` adds motion blur. Both show on the quality levels that have them. A `dissolve` becomes a cut at its middle, because a live game draws one view. Per project there are up to 64 sequences. Each has up to 256 shots, 32 triggers, 64 markers and 1,024 cues with 8 on a frame, and lasts up to an hour.

Subtitles are the [captions of the cues](presentation.md) in `play.audio` (`caption` and `captionMs`). Both players show them when the cue plays.

`project.validate` refuses anything else and gives the reason, for example `intro: shot "wide": startTick is for a recorded take`. `qa.check` also reports cues and clips that the project doesn't have. An export takes the sequences along. `play.inspect` shows what plays as `sequence`.

## Cost

A sequence that doesn't play costs nothing in a tick. Measured with 200 actors on Windows, on December 24, 2026, one tick of the world took 426 µs without sequences, 420 µs with some that wait and 441 µs with one that plays and moves ten actors and the camera. The differences between the first two are noise. Repeat it with

```sh
cargo test --release -p world --lib -- cost_of_a_tick --ignored --nocapture
```
