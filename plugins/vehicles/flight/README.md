# Flight and hover trials

These three editable projects start from the public blank template. Python installs Vehicles, calls the public Psychoscript recipe and scene authors, sets the UI and tests the export. The controllers only apply vehicle commands. No route edits the simulated vehicle pose or velocity.

Set ENGINE_HOME to the reviewed SDK directory and ENGINE to its launcher. PIN optionally verifies the SDK manifest SHA-256. Run from the Vehicles directory using new output paths.

```sh
python3 -B flight/verify.py /tmp/amber --preset aircraft --browser
python3 -B flight/verify.py /tmp/gantry --preset hovercraft --browser
python3 -B flight/verify.py /tmp/nadir --preset spacecraft --browser
```

Omit `--browser` for headless and exported-module tests. Use `--browser-only` on existing output to repeat WebGPU. Use `--export-only` to build without testing.

| Project | Guided exercise | F switches to assisted manual input |
|---|---|---|
| Amber Ridge | Take off, turn across the wind, land and brake | W and S climb or descend, A and D bank, E and Q adjust thrust, Space brakes |
| Gantry Run | Track a rising freight lift, lose support, recover and stop | W and S drive the fan, A and D steer, Space cuts lift and thrust |
| Nadir Exchange | Two half turns cancel lateral impulse above a service cradle | W fires both jets, A and D select differential thrust, Space cuts thrust |

C cycles cameras. Guidance time continues after takeover. Reload for a fresh run. The procedural airfield has flat terrain. Its river, mountains and buildings are scenery. Hover decks are collision shapes. Station keeping is a free-flight range and speed check at the predicted stopping point, without a capture joint.

## Evidence

- `author.json` identifies the SDK, package lock, guest and export. `resolved.json` holds compiled bindings. Guided input comes from the project script. Browser interaction has a separate action history.
- `parity.json` records native replay, seek, restore and sealed-player comparison. `flight.csv` and `contacts.json` compare presentation poses to the committed part and body observations consumed by each script tick. The source tick is one earlier than that script tick.
- `sweep.json` checks the aircraft left wing at 32 m/s airspeed including induced drag. Each coefficient must match within 0.0001. The skimmer must hold 1.30 m within 0.005 m on the settled lift, respect each 8,500 N cap and lose support for at least 25 ticks. The tug must finish within 0.03 m at less than 0.001 m/s.
- `full/` contains captures and public inspection records. `matching.json` joins the exact post-capture HUD and presented tick to the guided route. The screenshot itself is bracketed by two observations. Manual input is a separate browser exercise.
- `timings.json` measures single-step wall time in the Node sealed player excluding ledger reads. `full/performance.json` contains observed browser intervals, worker samples, allocation estimates and host details. Intervals include observer and screenshot overhead. These clocks do not measure GPU execution.
