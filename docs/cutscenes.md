# Cutscenes in a running game

A game can keep camera sequences in `game.play.sequences` and start, skip and stop them from its scripts. The world itself plays them, tick by tick. They are part of its state, so they go through saves, replays, forks, level changes and network games, and a run without a picture gives the same events. The browser player and the desktop player show them without any code of their own.

For films from recorded takes see [cinema.md](cinema.md). A web page that hosts the player can also show a sequence of its own, see [embed.md](embed.md#sequence-playback).

## A first cutscene

[cutscene.venom](../examples/programs/cutscene.venom) is a small game with one cutscene. You walk to a gate, see it open and walk through. Make a blank project, open its `main` branch, run the program and play:

```sh
pe project.create --path "$PWD/gate" --template blank --key create-gate
pe session.open --project "$PWD/gate" --branch main --key open-gate
# Set SID from the returned session field.
pe --session "$SID" script.run examples/programs/cutscene.venom --key gate
pe play "$PWD/gate"
```

Walk with D. Space skips the cutscene. The program also plays the game twice by itself, once watching and once skipping. Its answer has the events of both runs and what they left behind, which must be the same. `--input '{"skipAt":200}'` skips at another tick.

A cutscene has three parts: a sequence that says what is seen, a command that starts it, and a hook that hears when it is over.

### What is seen

A **sequence** is a list of **shots**, and a shot is one view without a cut. Time is counted in **frames**. `fps: [24, 1]` means 24 frames a second, so frames 0 to 48 are the first two seconds. Sequences have names and are part of `play`:

```json
{"sequences": {"gate": {
  "version": 1, "fps": [24, 1],
  "shots": [
    {"id": "approach", "range": [0, 48], "tracks": {
      "fov": 38, "target": [3, 1.4, 0],
      "eye": {"interpolation": "cubic", "keys": [
        {"frame": 0, "value": [-2, 1, 3]}, {"frame": 48, "value": [0, 1.8, 1.8]}]}}},
    {"id": "opening", "range": [48, 120],
      "tracks": {"eye": [6.5, 0.6, 1.4], "target": [3, 1.4, 0], "fov": 45},
      "actors": {"gate": {"tracks": {"translation": {"interpolation": "cubic", "keys": [
        {"frame": 54, "value": [3, 1, 0]}, {"frame": 108, "value": [3, 3.1, 0]}]}}}}}
  ],
  "markers": [{"frame": 54, "label": "moving"}, {"frame": 108, "label": "open"}],
  "cues": [{"frame": 54, "cue": "rumble"}]
}}}
```

A **track** is one thing that a shot sets. It is a fixed value, or `keys` with values at certain frames. Between two keys the value changes evenly. With `interpolation: "cubic"` it starts and stops gently, and with `"hold"` it jumps at the next key. In the first shot the camera (`eye`) moves and looks at the gate (`target`). The second shot starts at frame 48 from another place, which is the cut. There the camera stands still and the gate rises.

`actors` moves things of the scene by their id. They need a `Driver` component, which can be empty. A **marker** is a name for a frame that scripts hear about. A **cue** plays a sound of `play.audio`.

### What starts it, and what comes after

A behavior or the world script starts the sequence. If you haven't written one yet, read [sdk.md](sdk.md) first. In the example it sits on an invisible box in front of the gate, whose `Body` has `sensor: true`, so it feels the player come in:

```venom
@derive(std.Json)
pub struct State { pub seen: bool = false }
@derive(std.Json)
pub struct Params {}

@derive(std.Json)
struct Options { blendIn: u32, holdInput: bool, skip: str }
@derive(std.Json)
struct Showing { shot: str }
@derive(std.Json)
struct Event { r#type: str }

pub fn on_trigger(mut me: pe.Own<State, Params>, mut f: pe.Frame, move touch: pe.Contact) {
    if touch.phase != pe.PHASE_BEGIN || me.state.seen || f.sequence<Showing>() is .Some(_) { return }
    f.play_sequence("gate", Options { blendIn: 20u32, holdInput: true, skip: "skip" })
}

pub fn on_sequence(mut me: pe.Own<State, Params>, mut f: pe.Frame, move note: pe.Note) {
    let .Some(event) = f.data<Event>(note.data) else { return }
    if event.r#type == "end" { me.state.seen = true }
}
```

`f.sequence` is there so that a cutscene that plays isn't started again. The picture takes 20 ticks to go from the game's camera to the first shot, a third of a second, as the world always has 60 ticks a second. `blendOut` would do the same on the way back. The camera goes in a straight line, and here a pillar of the gate is in between, so the example cuts back instead. `holdInput` keeps the player from walking on unseen. `skip: "skip"` lets the control with the id `skip` end it:

```json
{"controls": {"move": true, "actions": [{"id": "skip", "label": "Skip", "key": "Space"}]}}
```

`on_sequence` hears `end` after watching and after a skip. Put what the story needs there, such as an open door or the next task. In the example the world script has the hook too, and leaves the gate open.

### See it without playing

To set up a shot you don't have to walk there each time. This command walks to the gate and takes pictures at four ticks: on the way in, on both sides of the cut and back in the game. `previews` in the answer has the files.

```sh
pe --session "$SID" render.sweep --resolution '[640,360]' --columns 2 --key look-1 --series '[{
  "commands": [{"tick": 1, "action": "input", "input": {"moveX": 1}}],
  "samples": [
    {"tick": 30, "label": "way in"}, {"tick": 138, "label": "before the cut"},
    {"tick": 140, "label": "after the cut"}, {"tick": 330, "label": "game again"}
  ]
}]'
```

### If it doesn't show

| What you see | Why |
| --- | --- |
| Nothing happens | The actor's `Driver` doesn't name the behavior in `bindings`, or the behavior has a list of `hooks` without the one that starts it. If `run.events` has a `sequence.start`, it did play. |
| `end` is never heard | The behavior has a list of `hooks` without `onSequence`, or the sequence was stopped, which gives `stop`. |
| It starts over and over | The command is given in every tick, for example in `step`. Ask `f.sequence` or keep a note in `me.state`. |
| An actor doesn't move | The shot on screen has no track for it. Each shot has its own `actors`. |
| The picture jumps from the game to the cutscene | `blendIn` is 0, which is a cut. |
| The camera flies through a wall | It goes in a straight line for `blendIn` and `blendOut`. Leave the option out for a cut. |
| The key doesn't skip | `skip` is `true`, which allows only the command. Give the control's id. |

## Follow, look at and focus on things

A camera can go along with an actor instead of along a path of its own. This shot walks beside the hero, looks at their face and keeps it sharp:

```json
{
  "bindings": {"face": {"entity": "hero", "rig": {"node": "head"}, "offset": [0, 0.05, 0.1]}},
  "shots": [{
    "id": "beside", "range": [0, 96],
    "follow": "hero", "lookAt": "face", "focusOn": "face", "dampingFrames": 6,
    "tracks": {"eye": [1.8, 1.5, 0.6], "fov": 35, "aperture": 2}
  }]
}
```

| Field of a shot | Meaning |
| --- | --- |
| `follow` | `eye` counts from this thing instead of from the world. |
| `lookAt` | The camera looks at this thing. With a track for `target`, at a place that far from it. |
| `local` | If `true`, both offsets turn with the thing. A chase from behind needs it. If you leave it out, they stay along the axes of the world. |
| `focusOn` | The focus stays on this thing. It takes the place of `focusMeters` and needs an `aperture` as well. The track `focusOffset` moves the point by metres along the axes of the world. |
| `focusFrom` | Where a change of focus starts. The track `focusMix` goes from 0, which is there, to 1, which is `focusOn`. |
| `dampingFrames` | 0 to 24. Smooths the way of a camera that follows, for example over the up and down of steps. |

Each takes the id of an entity or a name from `bindings`. A **binding** is a point on an entity, and `offset` goes on from there in metres along its own axes:

| Field of a binding | Where the point is |
| --- | --- |
| only `entity` | At the origin of the entity, for most actors between their feet. |
| `socket` | `"center"` or `"top"` of the box around what the entity shows, `"root"` for the origin. The box is that of the model at rest, so a character who ducks doesn't lower it. |
| `size`, `center` | The box in metres, if it should be another one. An entity that shows nothing has none of its own. |
| `rig: {node: "head"}` | At a bone of its model, by the name that the [`bone` query](hit-regions.md) takes. |
| `rig: {role: "hand.L"}` | At the bone that has this role in a [prepared character](characters.md), whatever its name is. |
| `rig: {socket: "grip"}` | At a socket that `models.assemble` made. |

For all three kinds of `rig` the model needs a pose binding, and `project.validate` says so if it has none or doesn't know the bone. An entity can be an actor, something that rides on one, or a thing that never moves. An actor that isn't drawn works too, so an empty one with a script can carry the camera.

The camera stands where its things are in the same tick, so a followed actor keeps its place in the picture. With `dampingFrames` the camera falls behind by 0.4 × (`dampingFrames` + 1) frames. At 24 frames a second and 6, that is 0.12 s, or 16 cm behind somebody who walks. A film smooths over the frames before and after instead and doesn't fall behind, but a game can't know what comes next. When the thing jumps more than 8 m in a tick, the camera jumps along and the picture has a cut there.

If the thing isn't there, because the level doesn't have it, its cell isn't loaded or its slot of a pool is free, the game's own camera shows. Without the thing in `focusOn` the focus is at `target`. What is in focus never counts as nearer than the lens can show, also behind the camera.

`clearance` is a track in metres that keeps the camera at least so far above the ground of a [terrain](terrain.md). It doesn't see walls or mesh terrain.

## Keep two things in the picture

Two actors who move seldom stay in a picture that was set up once. `framing` moves the camera of a shot just far enough that both do:

```json
{
  "id": "talk", "range": [0, 96],
  "tracks": {"eye": [2, 1.6, 5], "target": [0, 1.2, 0], "focalMm": 50},
  "framing": {"subjects": ["hero", "guard"], "safe": [0.1, 0.1, 0.9, 0.85], "dampingFrames": 8}
}
```

| Field of `framing` | Default | Meaning |
| --- | --- | --- |
| `subjects` | | Two things, by id or by a name from `bindings`. The boxes around them are what stays in the picture. |
| `safe` | `[0.05, 0.05, 0.95, 0.95]` | The part of the picture for them: left, top, right and bottom from 0 to 1. |
| `offsets` | `[4, 3, 12]` | How many metres the camera may go to the side, up or down, and back. |
| `lensMm` | | The shortest and the longest focal length it may take, as in `[24, 50]`. Without it the lens stays. |
| `locks` | `[]` | What stays as written: `lens`, `eye` for the whole place, or `truck` (side), `pedestal` (up and down) and `dolly` (back) one by one. |
| `dampingFrames` | 0 | 0 to 24. The camera comes back more slowly when it has room again. It never lets anything leave the picture for that. |

The camera never turns for this, so the shot keeps its angle. If both can't fit within these limits, it goes as far as the shot lets it. If one of the two isn't there or is hidden by its level, the shot shows as it was written. Lights, focus and sound go by the place where the camera ends up.

The world doesn't know the shape of a player's screen. It reckons with 16:9, or with the `aspect` of the sequence. On a wider screen there is more room at the sides, and on a narrower one the sides are cut off. For a game that people play upright on a phone, set `aspect` to what they see.

## Look straight down

A camera that flies over something and looks at it all the while turns the picture over in the moment in which it looks straight down, because up in the picture is up in the world. `stabilization` says what is up instead:

```json
"stabilization": {"version": 1, "mode": "transport"}
```

With `transport` the horizon goes along with the view, so the picture stays calm on any path. With `worldUp` one axis of the world is up all the time, which suits a map: `{"version": 1, "mode": "worldUp", "up": [0, 0, -1]}` has north at the top. `up` is optional. For `worldUp` it is `[0, 1, 0]` if you leave it out, and for `transport` it says how the shot starts. The camera must not look along the axis of `worldUp`. Where the check can see that it does, it says so, and if it happens in play, the picture takes the usual up for as long. `roll` tilts the picture on top of that. A shot with a track for `rotation` says itself what is up and takes no `stabilization`.

With `transport` the horizon depends on the way so far. It is part of the state, so a saved game goes on with the same picture. A new shot starts with a horizon of its own.

## Turn the music down

The tracks `gain.master`, `gain.music`, `gain.ambient`, `gain.effects`, `gain.dialogue` and `gain.ui` say how loud each part of the sound is while a shot is on screen. This one takes the music down for a line and lets it come back:

```json
"tracks": {"gain.music": {"keys": [
  {"frame": 0, "value": 1}, {"frame": 12, "value": 0.25},
  {"frame": 84, "value": 0.25}, {"frame": 96, "value": 1}]}}
```

1 is as loud as the game has it, 0 is silent and 3 is the most. `master` is for everything at once. The value multiplies what is there: `graphMix.gains` of the game, the volumes that players chose in the settings, and the `gain` of each sound. So nobody hears music that they have turned off, and a script that plays a quieter sound still does.

- **A shot without such a track** has the sound of the game. If the music should stay down over a cut, the next shot needs the track too.
- **A blend** takes the sound along: `blendIn` brings the values in, and `blendOut` leads back to the game.
- **At the end, after a skip or a stop, and in a new run** everything is as loud as before. Nothing stays behind. The players take about a tenth of a second for it, so it doesn't click.
- **A pause** holds the values, and a saved game comes back with them.

## Pose an actor

A clip rarely fits a scene to the last finger. With `pose` a shot turns a head, bends an arm or moves a face on top of the clip that the actor plays. Here the guard looks over to the door, lifts the left arm within half a second and smiles:

```json
{
  "id": "greet", "range": [0, 96],
  "tracks": {"eye": [1.2, 1.6, 2.4], "target": [0, 1.5, 0]},
  "actors": {"guard": {"clip": "idle", "pose": {
    "look": [{"node": "role:head", "target": [2, 1.7, 1], "limit": 1.2,
      "weight": {"interpolation": "cubic", "keys": [{"frame": 0, "value": 0}, {"frame": 12, "value": 1}, {"frame": 84, "value": 1}, {"frame": 96, "value": 0}]}}],
    "joints": [{"node": "LeftArm", "rotation": [0, 0, 0.383, 0.924],
      "weight": {"keys": [{"frame": 0, "value": 0}, {"frame": 12, "value": 1}]}}],
    "morphs": [{"node": "Face", "target": "smile", "weight": 0.7}]
  }}}
}
```

| Part of a pose | What it does |
| --- | --- |
| `look` | Turns a bone so that it points at `target`, a place in the world in metres. `axis` is the direction of the bone that points there, `[0, 0, 1]` if you leave it out, and `limit` is the most that it turns, in radians. For someone who moves, set the `look` of the actor's `animation` from a script while the sequence plays. |
| `ik` | Bends two bones, `root` and `joint`, so that `end` reaches `target`, for example a hand to a door handle. `pole` is a place that the elbow or knee points to. |
| `joints` | Sets `translation`, `rotation` or `scale` of a bone in the space of the one above it. With `additive: true` it goes on from what the clip says. |
| `morphs` | Sets a shape of a face or body. `weight` is how much of the shape shows, and `mix` is how much of this counts against the clip. |
| `layers` | Plays another `clip` on top, on the bones below `mask` if you name one. Without `seconds` it runs from the start of the shot. |
| `inherit` | `false` takes away what the script set as the `animation` of the actor. The clip stays. |

Every number, place and rotation can have keys. Each part but the morphs has a `weight` from 0 to 1, which is 1 if you leave it out. A bone goes by its name, by `#4` or by `role:hand.L`. The limits and all details are those of a [film](cinema-actors.md#direct-a-pose).

The pose belongs to the shot. It lies over the `animation` that the script gave the actor, and the script neither sees nor changes it. When the shot ends, also by a skip, it is gone at once, so let `weight` go to 0 for a soft end. While it lasts it counts everywhere: `bone` queries, hit regions, ragdolls, and cameras and lights that are bound to a bone all find the actor as it is seen.

The model needs a pose binding, as for a `rig`. `project.validate` looks every bone, clip and shape up in it.

## Light a shot

`lights` belong to one shot. They come and go with its picture, so nothing has to stand in the scene for them. This shot lights a face from the side, adds some blue from the camera and turns a lamp of the scene down:

```json
{
  "id": "reveal", "range": [0, 96], "lookAt": "face",
  "tracks": {"eye": [2, 1.6, 3], "fov": 35},
  "lights": {
    "key": {"follow": "face", "lookAt": "face", "color": "#ffe3cc", "tracks": {
      "position": [1.2, 0.6, 1.5], "radius": 4, "inner": 17, "outer": 32,
      "lumens": {"keys": [{"frame": 0, "value": 30}, {"frame": 96, "value": 90}]}}},
    "fill": {"cameraRelative": true, "color": "#93baff",
      "tracks": {"position": [-1.4, 1, 1.8], "lumens": 40, "radius": 4}},
    "dusk": {"source": "lantern",
      "tracks": {"dimmer": {"keys": [{"frame": 0, "value": 1}, {"frame": 96, "value": 0.25}]}}}
  }
}
```

| Field of a light | Meaning |
| --- | --- |
| `follow` | `position` counts from this thing instead of from the world. With `local: true` the offset turns with it. |
| `cameraRelative` | `position` counts from the camera: metres to the right, up and forward. |
| `lookAt` | Makes it a spot that points at this thing, or as far from it as the track `target` says. A track for `target` alone makes a spot that points at a place. |
| `color` | `#rrggbb`. White if you leave it out. |
| `source` | Turns a lamp of the scene down instead: the id of an entity with a `Light`. The only track is `dimmer`, from 0 to 1 times what the lamp gives. |

The tracks are `position`, `target`, `lumens`, `radius` (8 m), `scattering` (0), `linearRgb` in place of `color`, and `inner` and `outer` for a spot, the angles in degrees between its middle and where it gets weaker and ends (15 and 30). Only `lumens` is needed, and `position` unless the light follows something.

A blend in or out takes the lights along: they come up and go down with it. Between two shots they change with the cut. They cast the same shadows as a `Light` without `shadow: "map"`, so for a sharp shadow dim or move a lamp of the scene. The game itself doesn't notice them. Characters see no better in their light, and scripts don't find them. If what a light follows or looks at isn't there, neither is the light.

## Subtitles

`subtitles` are lines with the frames that show them. `range` has the first frame with the line and the first without it.

```json
"subtitles": [
  {"range": [12, 60], "text": "Who's there?"},
  {"range": [66, 96], "text": {"en": "Only me.", "de": "Nur ich.", "pt-BR": "Sou eu."}}
]
```

`text` is one text for everybody, or one for each language. The player shows the one for the [`locale` of the interface](portable-ui.md#captions), such as `de-AT`. If there is none, it takes the one without the region (`de`), then `en`, then any other.

A line needs no sound, and it follows the sequence: it waits during a pause, comes back with a saved game and is gone after a skip. Lines are in order and one shows at a time, so put two speakers into one text. A text has up to 640 bytes.

The interface gets the line as [`ui.game.caption`](portable-ui.md#captions) and decides how it looks. The display of a browser game without an interface of its own shows it in the language of the browser, unless captions are off in its settings.

For a voice of a few lines you can also give its cue a [`caption`](presentation.md#sound) in `play.audio`. That one shows for `captionMs`, also outside of sequences. While a subtitle shows, it stays hidden.

## Commands

| Call | What it does |
| --- | --- |
| `f.play_sequence(name, options)` | Plays a sequence from its first frame. One that already plays stops. An unknown name or a wrong option fails the tick. |
| `f.skip_sequence()` | Ends the sequence as if it had been watched. Does nothing if it may not be skipped. |
| `f.stop_sequence()` | Stops it where it is. Always works. |
| `f.sequence<T>()` | What plays at this tick, or `.None`. `T` is a type of your script with the fields that it needs: `name`, `shot`, `frame`, `frames`, `seconds`, `duration`, `speed`, `canSkip` and `holdsInput`. With a [vote](#skipping-by-vote) also `skipVotes`. |

| Option | Default | Meaning |
| --- | --- | --- |
| `speed` | 1 | 0.05 to 8. Sounds play faster or slower only by their own `pitch`. |
| `blendIn`, `blendOut` | 0 | Ticks, up to 600, in which the picture goes from the game's camera to the sequence and back. 0 is a cut. |
| `holdInput` | false | Scripts and plugins see no controls of any player. Interface events still arrive. A key still held at the end counts as pressed only when it is pressed again. So does the control that skips: its press is for the cutscene alone, and the player who skips with the jump button doesn't jump. |
| `skip` | false | `true` allows the command. The name of a control allows the command and lets that control skip, also while the input is held. It is a control like any other in `play.controls`, so its key, controller button and touch button all work. |
| `skipBy` | `"one"` | How many players must press the control named in `skip`: `"one"`, `"majority"` for more than half, or `"all"`. See [skipping by vote](#skipping-by-vote). |
| `prepare` | 0 | Starts so many ticks later, up to 600. Until then the player sees and plays the game as before, with its own camera and input, while a [streamed world](streaming.md) loads around the first shot. To cover the wait, fade out in the interface. `stop_sequence` calls it off. |

A command takes effect at the start of the next tick, before the scripts run. Only one counts per tick, the last one given, also if one behavior asks for `play_sequence` and another for `stop_sequence`. The world script comes first. Behaviors follow by `priority`, then by the name of the behavior and the id of the actor. An order that can't be carried out fails the tick, also if a later one would have replaced it.

The world script has the same calls on its `f`. In `step` it can also read the events of the tick with `f.sequence_events()`.

## Events

`on_sequence` hears of everything the sequence does, also in ticks in which the behavior would rest. If the behavior lists its `hooks`, add `onSequence` there. The world script can have the hook as well. `f.data<T>(note.data)` turns the event into a type of your script.

| `type` | When |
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

## Skipping by vote

With several players, one who has seen the cutscene can take it away from the rest. `skipBy` prevents that:

```venom
@derive(std.Json)
struct Options { holdInput: bool, skip: str, skipBy: str }

fn play_intro(mut f: pe.Frame) {
    f.play_sequence("intro", Options { holdInput: true, skip: "skip", skipBy: "all" })
}
```

A press of the control is a vote. It stays until the cutscene is over, so nobody has to hold the button, and it can't be taken back. As soon as there are enough, the cutscene is skipped as always, with one `skip` event. There is no time limit, because the cutscene itself ends the vote.

`skipVotes` of the running sequence has what the players should see. It is only there with `"majority"` or `"all"`.

| Field | Meaning |
| --- | --- |
| `seats` | The numbers of the seats that want to skip, from 0. |
| `of` | How many seats count. |
| `needed` | How many votes it takes. |

```venom
@derive(std.Json)
struct Votes { seats: Vec<u32>, of: u32, needed: u32 }
@derive(std.Json)
struct Showing { skipVotes: Option<Votes> = .None }
@derive(std.Json)
struct Screen { message: str }

fn show_votes(mut f: pe.Frame) {
    let message = ""
    if f.sequence<Showing>() is .Some(shown) && shown.skipVotes is .Some(votes) && votes.seats.len() > 0u64 {
        message = "${votes.seats.len()} of ${votes.of} want to skip"
    }
    f.ui(Screen { message })
}
```

- **Who counts in a room.** Every seat whose player is connected and that owns the control. A seat without a player, such as one that a script plays, never counts. When a player leaves, their vote goes with them and the rest is counted again in the same tick, so nobody waits for somebody who is gone. A player who joins or comes back counts from then on, and has to press.
- **Who counts on a split screen.** The player at the keyboard, and each other seat with a controller that has joined and is connected.
- **Alone** one press is enough with every value of `skipBy`.
- **A new vote.** The votes go when the sequence ends, stops or starts again, and when the level changes.
- **Scripts** can still call `f.skip_sequence()`, which asks nobody. Votes need the name of a control in `skip`. `skipBy` with `skip: true` is an error.
- **Recordings.** Who is there is part of the input: a record `{"voters": [0, 1]}` in the tick in which the vote starts, and in each in which somebody comes or goes. The room or the player writes it. A test or a tool that plays without them can give it the same way, from the tick that shows the first frame. Otherwise only seat 0 counts.
- **A [mesh](network-mesh.md)** of servers doesn't say who is there yet, so only seat 0 counts. Use `skipBy: "one"`, or count interface events in the script.

## Who has the say

- **Camera.** The sequence's picture replaces the game's. The script goes on setting its own camera underneath, and the picture returns to that. Split screen shows one picture while a sequence plays, without a blend.
- **Sound.** The `gain` tracks of a shot multiply the mix of the game. They never replace it, and scripts go on starting and stopping sounds as they like.
- **Parameters.** While a shot with a track for a parameter is on screen, what scripts write to that parameter is ignored.
- **Actors and weather.** Tracks are laid over what the scripts set in the same tick. Fields without a track stay with the script. A moved body behaves as if a script had moved it. The values stay after the sequence, but a [pose](#pose-an-actor) goes with its shot.
- **Pause.** The sequence counts in ticks of the world. It stands still while the game is paused, and while `scripts` is frozen.
- **Cuts.** A cut between two shots is marked as such. No picture lies between the two, and both players start their smoothing over time and motion blur anew. Actors that the new shot sets jump there as well.
- **Levels.** A sequence goes on in the next level. An actor that the level doesn't have is passed over. Without the camera of a shot, or the thing that it follows, the game's camera shows. Places count from where the level opened, like those of scene cameras.
- **Streamed worlds.** While a sequence plays, the world is also loaded where the picture is, and around the next shot from 180 ticks before its cut. The distant ground and [distant models](streaming.md#distant-models) of that shot are fetched and made ready in the same time, after those of the picture. For a first shot that is far away use `prepare`. The place of the player stays loaded in the same way, for the end of the sequence or a skip, so raise `stream.budget.maxLive` if both don't fit.
- **Several players.** One sequence plays for all. On a split screen every player can skip. In a [room](network.md) every seat that owns the control named in `skip` can, so give it to one seat if only the host should, or let the players [vote](#skipping-by-vote). Because the sequence is part of the state, a corrected prediction corrects it too. Events and sounds reach a player once, when the host has confirmed them.
- **A sequence of the page.** If the page that hosts the player loads a sequence, that one has the picture. The game's sequence stays in the state, moves only when the game's ticks do, and shows again after `clear`.
- **Films.** A shot with `camera: "game"` in an offline film shows the cutscene as the player saw it.

## What a sequence can hold

The format is version 1 of the [film sequences](cinema.md#time-and-tracks), without what needs a recorded take or an offline renderer.

| Part | Fields |
| --- | --- |
| Shot | `id`, `range`, `camera` (a scene camera or `"game"`), `follow`, `lookAt`, `local`, `dampingFrames`, `focusOn`, `focusFrom`, `framing`, `stabilization`, `grade`, `dissolve`, `tracks`, `actors`, `params`, `lights` |
| Binding | `entity`, `offset`, `socket`, `center`, `size`, `rig` with one of `node`, `role` and `socket` |
| Camera tracks | `eye`, `target`, `rotation`, `focalMm`, `fov`, `roll`, `aperture` (f-number), `focusMeters`, `focusMix`, `focusOffset`, `shutter` (degrees), `nearMeters`, `farMeters`, `clearance` |
| Colour tracks | `grade.stops`, `grade.whiteBalance`, `grade.contrast`, `grade.saturation`, `grade.lift`, `grade.gain`, `grade.gamma`, `grade.vignette`, `grade.bloom`, `grade.bloomThreshold`, `grade.sharpen`, `grade.grain` |
| Sound tracks | `gain.master`, `gain.music`, `gain.ambient`, `gain.effects`, `gain.dialogue`, `gain.ui` |
| Weather tracks | `sun`, `strength`, `fog`, `rain`, `wind`, `exposure` |
| Light | `follow`, `lookAt`, `local`, `cameraRelative`, `color`, `source` and the tracks `position`, `target`, `lumens`, `radius`, `scattering`, `linearRgb`, `inner`, `outer`, `dimmer`. Up to 16 in a shot. |
| Actor | `clip`, `pose` and the tracks `translation`, `rotation`, `scale`, `seconds`, `tint`, `emission`, `opacity`. The entity needs a `Driver`, which can be empty. |
| Cue | `frame`, `cue`, `gain`, `pitch`, `bus`, `at` |
| Subtitle | `range`, `text` |

`sensorMm`, `crop` and `aspect` only turn `focalMm` into an angle, so they add no black bars. `aspect` is also the picture that `framing` reckons with. With `aperture` the picture has depth of field. The focus is at `target` unless `focusMeters` or `focusOn` says otherwise. `grade` holds the [colours](grading.md) of the shot. The tracks change single values of it, or of the game's own if the shot has none. A blend in or out takes the colours along. `shutter` adds motion blur. Both show on the quality levels that have them. A `dissolve` becomes a cut at its middle, because a live game draws one view. Per project there are up to 64 sequences. Each has up to 256 shots, 32 triggers, 64 markers and 1,024 cues with 8 on a frame, 1,024 subtitles, and lasts up to an hour.

`project.validate` refuses anything else and gives the reason, for example `intro: shot "wide": startTick is for a recorded take`. One thing of a film is among them: `rig.part` finds bones, and `pose.part` bends them, only in the entity's own model. If the model is a part of a bigger visual, make it an entity of its own. `qa.check` also reports cues and clips that the project doesn't have. An export takes the sequences along. `play.inspect` shows what plays as `sequence`, with the `subtitle` of the tick.

## Cost

A sequence that doesn't play costs nothing in a tick. Measured with 200 actors on Windows, on December 24, 2026, one tick of the world took 426 µs without sequences, 420 µs with some that wait and 441 µs with one that plays and moves ten actors and the camera. The differences between the first two are noise. On an M2 Max, a camera that follows one actor and looks at and focuses on another, with `dampingFrames`, added about 12 µs to that. `framing`, `stabilization` and a `gain` track together added about 3 µs more, comparing the fastest ticks on a busy machine.
