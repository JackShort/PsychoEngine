# Generate and sustain sound

## Make an editable sound

Send [chord.json](examples/chord.json) to `plugin.cook` as `args` for method `edit` with no input files. This renders a seeded three-note gesture, room tail and markers. The recipe's `glass` output is dry, so the reference and final WAVs let you inspect the tail. Change any synthesis or effect setting under a new recipe revision and keep the earlier file. Any step can read a generated signal by its ID.

A `synth` step needs `frames` and one to 32 `voices`. An optional integer `seed` names the deterministic noise sequence. Every voice has a `wave`. `at` defaults to zero and `frames` defaults to the remaining duration. Set `fadeIn` and `fadeOut` in frames for smooth entry and exit.

| Voice setting | Range and behavior |
|---|---|
| `wave` | `sine`, `triangle`, `square`, `sawtooth`, `white`, `pink` or `brown` |
| `hz` | Oscillators require 0.01–21,600 Hz. Noise has no pitch. |
| `phase` | Initial oscillator phase in turns from zero up to but excluding one |
| `fm` | Optional sinusoidal frequency modulation with `hz` and `depth` in Hz. The entire excursion must stay above zero and at most 21,600 Hz. |
| `gain` | Linear amplitude, 0–8, default 0.25 |
| `pan` | Stereo placement, −1 left through 1 right, default 0 |
| `seed` | Optional per-noise-voice unsigned 32-bit seed |

Frequency, gain, pan and FM controls take a number or a linear curve such as `{"keys":[[0,220],[9600,330],[23999,275]]}`. Use up to 64 strictly increasing points starting at frame zero. Frames are relative to the start of the voice. The last value holds until its end. Frequency changes preserve oscillator phase. Saw and square waves smooth step discontinuities and triangles smooth slope discontinuities.


## Hold a note in a game

Install the package's `audio.dsp` grant. Set `play.sdk.version` to 1, set `play.audio` to [glass.json](examples/glass.json) and set the game script to [play.psy](examples/play.psy). The script starts a continuous voice, changes brightness, retunes it, then stops it. The two changes preserve phase and effect history. Tick 36 with offset 134 targets sample 28,934 on the 48 kHz clock.

The complete version 1 [DSP library](dsp.json) links through the public graph compiler. These nodes are ordinary checked processing graphs. No authoring guest runs on the device thread. Each accepts named controls. Bind constants or use `{"parameter":"motion","scale":420,"bias":110}` with a suitably bounded entry under `play.audio.parameters`. Smoothing belongs to the caller's parameter.

| Node | Inputs | Controls |
|---|---|---|
| `glass` | oscillator source | `hz`, `overtone`, `depth`, `level` |
| `reed` | filtered oscillator with vibrato | `hz`, `vibrato`, `depth`, `cutoff`, `level` |
| `air` | resonant pink noise | `center`, `level` |
| `echo` | `dry` | `tone`, `send` for repeating stereo taps |
| `bloom` | `dry` | `drive`, `cutoff`, `wet` for saturation and reverb |
| `tremolo` | `dry` | `speed`, `depth` for amplitude modulation |

A recorded or generated sample can feed these processors. Bake a licensed WAV with the asset ID `pad`. Use the following nodes in a continuous graph.

```json
[
  {"id":"loop","type":"sample","file":"pad","loop":true},
  {"id":"room","type":"plugin","plugin":"audio","node":"bloom",
   "inputs":{"dry":"loop"},"controls":{"drive":0.7,"wet":0.22}}
]
```

Use `audio.inspect` to check the linked graph, sample references and workload. Use `audio.render` for an offline run and `runtime.audioCapture` for a measured interval in the attached game. Record the parameter sample offsets along with the capture. A continuous input has to be stopped explicitly to release its voice.

