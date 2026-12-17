# The Slipway

An editable launch tests water-relative propulsion, contact across media and sail loads. All eight configurations use the public Vehicles plugin. Ocean and Cloth are optional and installed only when selected. Authoring uses the repository tools, the exported game runs independently.

From the plugin repository set `ENGINE_HOME` and `ENGINE` to a reviewed SDK and its launcher. Use a new output folder.

```sh
out="$(mktemp -d)"
python3 -B plugins/vehicles/marine/verify.py "$out" --browser both
for name in bay ocean canvas ramp
do
  REPORT="$out/$name" FRAMES="$out/$name/controls" W=1280 H=750 \
    "$ENGINE_HOME/scripts/with-env" node plugins/vehicles/marine/device.mjs
done
```

For one build, add `--case ocean`, `--case bay`, `--case ramp` or `--case canvas`. Each exports `<case>/web`. Serve the folder from localhost. Use W and S for ahead and astern, A and D for the helm, Space for the camera. Press and hold the corresponding on-screen controls with a pointer. Release outside the button to return the axis to neutral. The camera button cycles through quarter, bow, waterline and overhead views. Escape pauses the game and opens its controls panel for rebinding.

The portable JSX interface in [boat.ui](boat.ui) shows horizontal world speed in m/s and steering input. A powered launch displays signed shaft thrust in N. The amphibious HUD also shows the number of wheels with ground contact. The canvas version removes the throttle bindings and displays the magnitude of Cloth's measured sail reaction, even in the disconnected diagnostic case. Read `route.json` for the force actually transferred.

The device script runs on the retained sealed export. It checks menu layout, available commands, force readouts, steering, release outside the button, all four angles and a camera key change. `controls/proof.json` records input events and presentation receipts. `route.json` records the package lock, revision, build, commands and native states. The full comparison writes `loads.json`. Each profile adds matched frames and recorded presentation IDs.

* `bay` uses built-in water and Body flotation. `ocean` disables Body flotation and attaches one Ocean Hull. Both use the same two independently sampled submerged mounts. The `-up` variants lift the propeller clear of the surface. The helm maneuver occurs after the throttle closes, isolating flow at the rudder.
* `ramp` adds four road contacts. Each visual follows the committed wheel steer angle, suspension length and spin. The second half of the route records traction, buoyancy and thrust during the same transfer from water to land.
* `canvas` applies Cloth attachment reactions directly. `canvas-loose` retains the visible cloth and disables its impulse transfer. `canvas-relay` submits the reaction once on the following tick. The test holds all other loads constant until the first changed step and infers force from `mass × Δvelocity / dt` against the disconnected case. This checks sign, units, gain and timing for both paths.

The water sensor is sampled in world metres at each rotated mount. It reads the previous committed surface. Vehicles receives an explicit source tick and velocity. The next script step reads the prior physics response. For a ledger row at tick `t` the committed Vehicles observation is `t−1` and its source sample is `t−2`. A dry contact has no water provider. A built-in value may become active at the boundary of the advanced patch. The camera and visual wheel drivers do not move the hull.

These fixtures use simple original geometry for inspection. They do not distribute licensed source models.
