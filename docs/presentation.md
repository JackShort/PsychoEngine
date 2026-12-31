# Compatibility reference for older scripted worlds

New projects use [portable JSX interfaces](portable-ui.md) and can choose [orthographic rendering](planar.md). The fixed browser layouts and `game.play.ui` presets below describe the compatibility player for projects without a packaged interface. Current gameplay, audio, controls and committed input concepts also apply to portable projects.

A project with a `game.play` object uses the scripted WebGPU player. A scene needs an opening `Camera`. The engine sends the script’s camera to the renderer, resolves physical controls to normalized inputs, and keeps menus, audio and accessibility on the page. The same script runs headlessly. This player has no project editing connection.

## Author the presentation

Set these optional fields inside `game.play` through the project API. Each of `ui`, `audio` and `controls` can contain up to 32 KiB of JSON, and `audio` up to 128 KiB when it has `graphs`. The title and description default to the game’s name and description.

```json
{
  "ui": {
    "style": "precision",
    "title": "High\nCountry",
    "eyebrow": "Listening station 03",
    "start": "Start survey",
    "win": "Transmission clear",
    "lose": "Signal lost",
    "accent": "#97e4e8",
    "secondary": "#ffd48a",
    "crosshair": "ring",
    "stats": [
      {"id": "power", "label": "Energy", "max": 100, "segments": 10},
      {"id": "echoes", "label": "Echoes", "style": "score"},
      {"id": "time", "label": "Time", "style": "clock"}
    ]
  },
  "controls": {
    "look": true,
    "actions": [{"id": "pulse", "label": "Pulse", "key": "Space", "button": 0, "mouse": 0}]
  },
  "audio": {
    "ambient": "wind",
    "music": {"preset": "cinematic", "gain": 0.72},
    "cues": {"echo": {"preset": "ping", "range": 35, "caption": "A high tone"}}
  }
}
```

Set the changing display values with `f.ui` in the script’s `step`. The simulation retains the last `ui` object if omitted and replaces it as a whole when supplied. Set the camera with `f.camera` and play sounds with `f.sound`. The host adds the lens to `hud.play.camera` and emits committed audio events. The example counts pulses and the time that is left.

```venom
@derive(std.Json)
pub struct State { pub energy: f32 = 80.0f32, pub echoes: u32 = 0u32, pub secondsLeft: f32 = 90.0f32 }

@derive(std.Json)
struct Lens { eye: [f32; 3], target: [f32; 3], fov: f32 }

@derive(std.Json)
struct Stats { power: f32, echoes: u32, time: f32 }

@derive(std.Json)
struct Marker { id: str, position: [f32; 3], label: str, distance: bool }

@derive(std.Json)
struct Prompt { label: str, action: str }

@derive(std.Json)
struct Display { stats: Stats, markers: Vec<Marker>, prompt: Prompt, tension: f32 }

@derive(std.Json)
struct At { at: [f32; 3] }

pub fn step(mut s: State, mut f: pe.Frame) {
    let peak: [f32; 3] = [0.0f32, 3.0f32, -20.0f32]
    s.secondsLeft = s.secondsLeft - f.dt
    if f.pressed("pulse") {
        s.echoes += 1u32
        f.sound("echo", At { at: peak })
    }
    f.camera(Lens { eye: [0.0f32, 2.0f32, 5.0f32], target: [0.0f32, 1.0f32, 0.0f32], fov: 60.0f32 })
    f.ui(Display {
        stats: Stats { power: s.energy, echoes: s.echoes, time: s.secondsLeft }
        markers: [Marker { id: "peak", position: peak, label: "Relay", distance: true }]
        prompt: Prompt { label: "Send pulse", action: "pulse" }
        tension: 1.0f32 - s.energy / 100.0f32
    })
}
```

Choose `precision`, `bold`, `classic` or `noir` for `ui.style`. Override its HUD with `ui.hud` set to `glass`, `scoreboard`, `classic` or `minimal`. Use six-digit hex colors. Choose `left`, `center` or `right` for `align`. Newlines split title lines and accent the final line. `tips` supplies optional instructions. `lang`, `direction` and `strings` customize language, reading direction and primary menu labels such as `play`, `continue`, `paused`, `resume`, `save`, `restart`, `home`, `guide` and `saves`. Settings details use English. `menuCamera` can select another root Camera by ID. Optional `drift` moves its eye horizontally in metres. Reduced motion suppresses drift and camera roll.

## Display values

- Supply complete rows in `ui.stats` each step or pair static rows with scalar values by ID. Each row takes `label`, `value`, optional `color`, `prefix`, `suffix`, `decimals` and `slot` from `left`, `center`, `right`, `bottom`. Choose `text`, `bar`, `score` or `clock` for `style`. A positive `max` implies a bar. Clocks take seconds and round up. Scores and clocks default to the center. Up to 18 rows display.
- Markers use world-space `position` in metres. Add `label`, `distance`, `focus`, `color`, pixel `size` or `shape` from `diamond`, `bracket`, `dot`, `ring`, `cross`. Offscreen arrows are automatic. Set `arrow: false` to hide them or `edgeLabel: true` to include text. The first 96 valid markers use the submitted frame matrix. Labels avoid one another and have no depth occlusion test.
- A `prompt` can be plain text or a clickable `{label, action}` binding. `callout` takes text or `{id, title, body, duration, color}`, with duration in milliseconds. `result` supplies the end message, which otherwise uses the outcome reason.
- Set `crosshair` to false, a shape, or `{shape, size, color, x, y}` with normalized screen coordinates. A timing meter uses `{value: 0.74, zone: [0.65, 0.85], label: "Power"}` in `ui.meter`. Set a different `max` to express both the value and the target zone in other units. `flash` accepts an edge tint as `{color, strength}`.

## Input

WASD and the left stick generate `moveX` positive right and `moveY` positive forward. Set `move: false` to omit them. With `look: true`, arrows, drag and the right stick generate `lookX` positive right and `lookY` positive up. Otherwise arrows move. Multiply rates by `f.dt`. Input levels are in −1 through 1, with absent channels at zero. Read `f.pressed(name)` and `f.released(name)` for edges. The worker records resolved input changes.

For first-person aiming, set `controls: {cursor: "captured", look: true, lookDelta: true}`. While captured, the mouse sends displacement on `lookDX` (right) and `lookDY` (up) on the next committed tick. Apply the displacement once, independent of `f.dt`. Keep using the rates above for arrows, unlocked drag, touch and the right stick. For example:

```venom
@derive(std.Json)
pub struct State { pub yaw: f32 = 0.0f32, pub pitch: f32 = 0.0f32 }

pub fn step(mut s: State, mut f: pe.Frame) {
    s.yaw += f.input("lookDX") * 2.5f32 + f.input("lookX") * 2.25f32 * f.dt
    s.pitch += f.input("lookDY") * 2.5f32 + f.input("lookY") * 1.33f32 * f.dt
}
```

Each unit represents 1,000 pointer counts after `sensitivity` and `invertY`. Each axis saturates at ±1 per tick. Fractional counts carry into later motion. Releasing capture clears pending motion. These two names are reserved for seat one when enabled. The default leaves captured movement on the original rate channels.

`schema.describe play.controls` lists every field. A word in `controls` that nothing reads is refused when it is written with `scene.patch`. `keys` means the same as `key`.

Omitting `actions` gives one `fire` action on Space, left click and the first controller button. An empty array disables it. Action keys are physical browser codes, controller buttons follow standard numeric indices, and mouse buttons 0, 1 and 2 mean left, middle and right. The first 16 actions can have touch buttons. Set `touch: false` to exclude one. Add up to six signed control pairs through `axes`, for example `[{"id":"lift","label":"Lift","negative":"KeyQ","positive":"KeyE","buttons":[4,5]}]`.

Escape or controller Start pauses. Use Controls to rebind keys, set the dead zone, tune sensitivity or opt into mouse capture. You can bind a [modifier key or combination](portable-ui.md#modifier-keys-and-clicks) such as `Shift`, `ControlRight` or `Alt+Mouse0`. Drag remains available if capture fails. Buttons released between frames retain their press until a simulation tick acknowledges it. Pause and restore clear held controls before new input. Disconnecting the active controller pauses play.

## Sound

Audio starts on a player gesture. After the first one, `command('audio', {sound: true})` starts it at once while the page is visible. Music presets are `cinematic`, `pulse`, `groove` and `tension`. Music objects accept `bpm`, `transpose` in semitones and `gain`. Ambience accepts one or up to four layers from `rain`, `wind`, `crowd`, `hum`. A layer object accepts `preset`, `gain` and `rise` to vary its level with the script’s `ui.tension` from 0 to 1. The level swells with a time constant of 0.31 s, so it takes about a second to follow a sudden change. Films, clips and `audio.render` swell the same way.

Call `f.sound(cue, options)` in the script. The options are `at`, `gain` and `pitch`. Position is in world metres. Gain and pitch are multipliers. The mixer applies distance attenuation, stereo pan, rear filtering and optional room reverb. Define aliases with `audio.cues`. Each definition may set `preset`, `gain`, `pitch`, `range`, `priority`, `caption`, `captionMs`, `duck` and a `bus` from `music`, `ambient`, `effects`, `dialogue`, `ui`. Dialogue ducks music. Captions work when muted. A `caption` is a text or one for each language, such as `{"en":"A bell","de":"Eine Glocke"}`. It shows for `captionMs`, 2,000 if you leave that out, and goes at once if a script stops the [named sound](sound-cursors.md) that it came with.

Built-in cues include `zap`, `burst`, `impact`, `boom`, `boost`, `charge`, `shield`, `warning`, `beep`, `ping`, `pickup`, `chime`, `score`, `win`, `lose`, `bounce`, `swish`, `rim`, `step`, `squeak`, `breath`, `heartbeat`, `creak`, `door`, `knock`, `click`, `rumble`, `whoosh`, `rustle` and `bell`. A custom cue can provide up to 12 `layers` with `wave` from `sine`, `triangle`, `square`, `sawtooth`, `noise`, start and end frequencies `hz` and `end`, `start`, `attack` and `duration` in seconds, `gain`, `pan` and noise filter `q`.

For licensed local playback, use `asset.import` with a 16-bit PCM mono or stereo WAV at 8–96 kHz, the author, license, distribution permission and `settings.cue`. Reference the imported **asset ID** as `file` on a cue, ambience or music object. The player checks the local manifest, byte count and SHA-256 before decoding. A preset can supply the sound while a sample loads or when a file is unavailable. The player decodes every referenced file into memory, within the [audio limits](audio.md) a project sets in `game.budgets.assets`. Audible playback requires activation. See [sound playback cursors](sound-cursors.md) to synchronize timed tracks.

## Browser verification

Run `node tests/unit/arcade-unit.mjs` from the engine folder. Verify actual WebGPU output and simulation behavior separately against each exported game.

In a browser test, read `await page.evaluate(async () => (await import(document.querySelector('script[type=module]').src)).inspect())`. This returns a detached snapshot with UI labels and rectangles, projected markers, controls, traces, worker data, frame timings and audio events, voices, graph peak and drops. Physical speaker output remains unmeasured.

Settings include standard and compact profiles with 60 and 30 fps targets. The player keeps one worker frame in flight. It pauses on focus loss, hidden tabs and graphics recovery. Saves use the worker’s versioned recording, stored by simulation fingerprint in IndexedDB with local storage and in-tab fallbacks. Download a save before closing if persistence is unavailable. Replays omit live input and support pausing and seeking. A restored recording passes through the worker’s validation before play.
