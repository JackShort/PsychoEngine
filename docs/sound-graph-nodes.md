# Clocks, triggers and envelopes in a sound graph

These nodes turn a [sound graph](audio.md) into an instrument that plays itself: a clock that fires on beats, counters that pick notes, envelopes that a trigger starts, and grains. They work in finite and in [continuous](continuous-audio.md) graphs, next to all other nodes, and sound the same in native runs, the browser, films and `audio.render`.

## An arpeggio

This is a part of the [code of the scene](scene-recipes.md). `node` writes any node of this page by its type and fields.

```venom
dial("cutoff", 200.0, 6000.0, 900.0, smooth_ms: 40.0)
let clock = node("clock", fields().number("bpm", 110.0).number("swing", 0.2).flag("triggerOnSubdivisions", true))
let step = node("counter", fields().number("start", 48.0).number("step", 3.0).count("count", 4.0)).feed("trigger", clock)
let note = node("math", fields().text("op", "midiToHz")).feed("a", step)
let amp = oscillator(440.0, wave: "sawtooth").feed("hz", note)
    .node("adsr", fields().number("attack", 0.005).number("decay", 0.06).number("sustain", 0.4).number("release", 0.08).number("hold", 0.05)).feed("trigger", clock)
let sweep = node("math", fields().text("op", "add")).follow("a", "cutoff").steer("b", amp, port: "value", scale: 1800.0)
sound("arp", FOREVER, 0.3, amp.node("multiFilter", fields().number("q", 2.0)).feed("hz", sweep)
    .node("stereoDelay", fields().number("left", 0.27).number("right", 0.41).number("feedback", 0.4).number("mix", 0.3).flag("pingPong", true)), bus: "music")
```

## Let one node steer another

A control takes a number, a curve (`keys`) or a parameter, as in every graph. It also takes the signal of a node:

- `"hz":"note"` follows the node `note`.
- `"hz":{"node":"lfo","scale":200,"bias":440}` multiplies the signal by `scale` and adds `bias`. The defaults are 1 and 0.

The result is kept inside the range of the control. This works for the controls of the older nodes too, such as `gain`, `pan`, the `hz` of a `filter` or the `depth` of an `oscillator`. Of a stereo signal it follows the mean of both sides.

Some nodes have further results. Write them as `node.port`, for example `clock.beat`, wherever the name of a node can stand.

A trigger is a signal that goes above zero. It counts once, when it rises. Every trigger input takes the output of a clock, any other node, or a [trigger parameter](continuous-audio.md#trigger-a-sound-from-the-game) that the game sets.

## Nodes

*Control* marks what can follow a curve, a parameter or a node. Times are in seconds.

| Node type | Required | Controls and options | Further results |
| --- | --- | --- | --- |
| `clock` | — | `bpm` control 10–600 (120). `beatsPerBar` and `subdivisionsPerBeat` 1–16 (4). `swing` 0–0.75 makes every second step late. Fires on beats, with `triggerOnSubdivisions` on every step. `triggers` adds single hits such as `{"beat":1.5,"gain":0.8}` and turns beats off unless `triggerOnBeats` is set. `fireOnStart` (true). It stands still while the control `enabled` is 0. `reset` is a trigger. | `beat` in the bar, `bar`, `step` in the bar, `phase` of the step 0–1 |
| `counter` | `trigger` | The first trigger gives `start` (0), each further one adds `step` (1). After `count` values it begins again. `reset` is a trigger. | `trigger`, `wrapped` when it begins again |
| `chance` | `trigger` | Lets a trigger through with `probability`, a control 0–1 (0.5). `seed` picks another sequence. | `missed` for those held back |
| `triggerDelay` | `trigger`, `seconds` | Passes each trigger on later, up to 60 s. `seconds` is a control. Up to 64 can wait. `reset` drops them. | — |
| `adsr` | `trigger` or `gate` | Shapes `input`, or gives the envelope itself without one. `attack` (0.01), `decay` (0.1), `sustain` 0–1 (0.7) and `release` (0.2) are controls. A `gate` holds it while it is above zero. After a `trigger` it is held until `releaseTrigger`, or for `hold` seconds. `curve` is `linear` or `exponential`. | `value`, `done` |
| `math` | `op`, `a` | `add`, `subtract`, `multiply`, `divide`, `min` and `max` also need `b`. `clamp` takes `min` and `max`. `mapRange` takes `inMin`, `inMax`, `outMin`, `outMax` and `clamp` (true). `midiToHz` turns a note number into a frequency, with `tuning` (440). `a` and `b` are controls. | — |
| `multiFilter` | `input` | `hz` control 20–21600 (1200), `q` control 0.5–25. `mode` is `lowpass`, `highpass`, `bandpass` or `notch`. Stays clean when `hz` moves fast. | `lowpass`, `highpass`, `bandpass`, `notch`, all at once |
| `stereoDelay` | `input`, `left` | `left` and `right` are controls up to 4 s. `feedback` control 0–0.98 (0.32), `mix` control (0.25). `damping` takes the treble off the echoes, 200–21600 Hz. `pingPong` swaps the sides. `maxSeconds` limits the memory when a time is a control. | — |
| `mixer` | `inputs` | 1–16 names or `{"input":"osc","gain":0.5,"pan":-0.3}`, where `gain` (−8 to 8) and `pan` are controls. `gain` of the sum is a control as well. | `mono` |
| `shaper` | `input` | `drive` control 0.1–50, `gain` control 0–8, `mix` control 0–1. `mode` is `tanh`, `soft` or `cubic`. Put it last with `tanh` as a soft limiter. | — |
| `oscillator` | `hz` | As in [audio.md](audio.md#build-a-source), and with `sync`, a trigger that starts the wave over, and `width` for a `square`, a control 0.05–0.95 (0.5). | — |
| `granular` | — | Plays short grains of the recording `file` (a WAV asset of up to 30 s), or of a tone at `hz`. Without `trigger` it starts `density` grains a second (33). Controls: `grainDuration` 0.002–2 (0.06), `density` 0–200, `pitchRatio`, `timeStretch` (0 holds the spot, negative runs backwards), `gain`. Fixed: `posJitter`, `pitchJitter` in semitones, `durationJitter`, `timingJitter`, `panSpread`, `loop` (true), `voices` 1–64 (32), `seed`. | — |
| `quartzGranular` | — | `granular` with a clock of its own. Takes `bpm`, `beatsPerBar`, `subdivisionsPerBeat`, `swing` and the trigger options of `clock` instead of `trigger`. | — |

## Grains on a beat

This finite clip scatters a recording over two bars. `leaves` is the ID of an imported WAV.

```venom
let clock = node("clock", fields().number("bpm", 120.0).flag("triggerOnSubdivisions", true))
let some = node("chance", fields().number("probability", 0.6).count("seed", 4.0)).feed("trigger", clock)
let late = node("triggerDelay", fields().number("seconds", 0.04)).feed("trigger", some, port: "missed")
let dust = node("granular", fields().text("file", "leaves").number("grainDuration", 0.09).number("posJitter", 0.4).number("pitchJitter", 3.0).number("panSpread", 0.8)).feed("trigger", some)
let tick = node("granular", fields().number("hz", 1400.0).number("grainDuration", 0.01)).feed("trigger", late)
sound("grains", 4.0, 0.6, mix([dust, tick.gain(0.2)]))
```

## What to know

- The same graph, seed and commands give the same samples, in blocks of any size. Rendering takes no memory from the heap.
- A wrong name, port, field or range is an error when the graph is set, and the message says which.
- Someone who joins late, or jumps to another time, hears a clock and the counters on it where they would be if the tempo had always been the current one. An envelope whose `gate` is up is at its `sustain`. A counter that the game triggers begins at `start`, and a one-off envelope waits for its next trigger. Keep what must survive a jump in the state of the game, and set it as a parameter.
- A graph with one of these nodes is computed even while nobody hears it. Graphs without them [rest](spatial-audio.md#voices-that-nobody-hears) then.

With a built engine and web client, this plays the arpeggio above in a game and compares native, Wasm and browser sound:

```sh
python3 -B tests/plugins/audio_graph_nodes.py --engine target/release/engine --client target/client --browser
```
