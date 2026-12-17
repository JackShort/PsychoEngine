# Measuring the moving waterline

Run from Ocean in a plugin source checkout. Use a fresh output folder with the reviewed SDK and the Chromium environment described in the package README.

    python3 -B tests/waterplane.py NEW_OUTPUT --browser
    python3 -B tests/waterplane_score.py NEW_OUTPUT

For an A/B comparison, run the same waterplane test against the earlier release first. Keep the SDK, browser and graphics adapter fixed. Pass that earlier output directory as a second argument to the scoring command. Only compare releases expected to preserve gameplay, actor state and the incident wave field.

## Protocol

The test uses the free-motion Passage vessel and four control histories. Heading, velocity, pitch, roll and heave come from physics. The four seas have distinct seeds, winds and currents. One vessel reverses thrust. The script issues committed water queries at 10 Hz on the native game. A separate 20 Hz presentation of the exported player records the same 10 Hz checkpoints, checking tick, frame, hull packet and simulation digest.

Each of the 200 checkpoints contains 42 observations. The first 28 use fixed hull stations or nearby water, including the pressure crests on both sides, the trailing disturbance and four distant probes. Another 14 use the example's plank profiles. Two iterations estimate the shell intersection against the committed sensor height, clamped to the available planks. A tip can lift clear or a crest overtop the planks. All projected points remain in the main report. The shellWithin3cm subset reports the points lying within 3 cm vertically of that estimated intersection. This profile is a property of the test mesh. The production shaders receive only the generic Hull channel.

The browser samples all three periodic FFT textures and the coastal displacement and velocity textures. A 28 cm central difference on either side of a point gives the local slope correction, matching the surface shader. The comparison uses the incident field before view-dependent filtering, shading and projection. It compares vertical velocity because the GPU displacement channel does not publish a horizontal velocity. The solver carries the signed pressure head below the moving waterplane and projects the exposed component of both height and speed. The speed represents water motion, excluding the apparent rate of change caused solely by a moving hull covering the water.

## Reading the results

`native.json` contains the per-tick gameplay queries and physical poses. `gpu.json` contains camera, particle counts, pressure correction and field readbacks. `score.json` reports RMS differences, 95th percentiles and peaks by region and seed. The loaded subset requires a nontrivial wetted response and a relative horizontal speed above 1 m/s. The report treats pressure crests and the wake separately from the hull. These transient features belong to presentation and can exceed the sensor tolerance.

At the vessel and at distant probes, each seed must satisfy the same RMS limits used in the provider test, 6.5 cm height, 10° normal angle and 0.25 m/s vertical speed. The comparison also checks unchanged actor motion, native water samples, incident modes, foam and propwash. Both the shoulder and trail must retain at least 90% and at most 110% of their earlier RMS wake displacement. The purpose is to detect visible lost waves even if an inactive wake would give smaller errors near the hull. These bounds apply to this controlled fixture.
