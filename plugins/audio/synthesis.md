# Generate and sustain sound

## Make an editable sound

Send [chord.json](examples/chord.json) to `audio.edit` as `args` with no input files. This renders a seeded three-note gesture, room tail and markers. The recipe's `glass` output is dry, so the reference and final WAVs let you inspect the tail. Change any synthesis or effect setting under a new recipe revision and keep the earlier file. Any step can read a generated signal by its ID.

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

The nodes below are small sound graphs made of the nodes of the engine. A graph in `play.audio` uses one as the node `{"id":"body","type":"plugin","plugin":"audio","node":"glass"}`, with `inputs` and `controls` by name. This needs no settings of the plugin. [glass.json](examples/glass.json) is a whole `play.audio` with three of them. A score or an emitter of [an arrangement](arrangements.md) plays them with `{"type":"patch","node":"glass"}`. Changes of a control keep the phase and the effect history of the voice.

`audio.describe` returns the whole [library](dsp.json) under `dsp`. Each node has named controls. In a graph a control is a number or a parameter, in an arrangement it is a constant.

| Node | Inputs | Controls |
|---|---|---|
| `glass` | oscillator source | `hz`, `overtone`, `depth`, `level` |
| `reed` | filtered oscillator with vibrato | `hz`, `vibrato`, `depth`, `cutoff`, `level` |
| `air` | resonant pink noise | `center`, `level` |
| `echo` | `dry` | `tone`, `send` for repeating stereo taps |
| `bloom` | `dry` | `drive`, `cutoff`, `wet` for saturation and reverb |
| `tremolo` | `dry` | `speed`, `depth` for amplitude modulation |

Use `audio.inspect` to check the linked graph, sample references and workload. Use `audio.render` for an offline run and `runtime.audioCapture` for a measured interval in the attached game. Record the parameter sample offsets along with the capture. A continuous input has to be stopped explicitly to release its voice.
