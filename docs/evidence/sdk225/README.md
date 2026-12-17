# PsychoEngine development kit 225

[663 verified files](receipt.json) · [Background jobs](jobs.json) · [Rig copy tests](rig.json)

## Detached processes

The entry point now selects a child process explicitly for CLI and MCP work. Previously it checked for a binary named `engine`. A command invoked as `pe` could exit before its thread finished. The next `job.wait` then had to recover the expired lease.

A test that only called `job.status` after submission reproduced the interruption at 9.84 s on 224. On 225 the script completed in 69 ms and the build in 1.529 s. Replaying each request key returned the same job. Local and scoped background sessions both resolved the same 26 VFX tools and one authorized asset. Cancellation, failure and resume checks also passed.

Two additional fresh builds spent 1.304 and 1.348 seconds waiting on the worker, compared with 11.342 and 11.077 seconds on 224. Including verification and export, the installed player took 2.097 seconds versus 22.156 seconds without the prepared transfer. All four combinations across both kits exported the same 49 files, with build ID `8e34f02f41d8f6bc137c`. The measurements were taken on a shared machine.

## Copying generated skin influences

The [model tool](../../models.md) accepts `settings.rig.weightCopies` for an indexed inline mesh with a newly generated rig. Each destination inherits a source vertex's final byte weights and joints after smoothing. Omission preserves the original cook. Topology or UV remaps are rejected to keep indices stable.

A synthetic nine-vertex panel drifted 122.55 mm from its attachment in the control. Identical influences removed measurable drift. Psychoscript copied 903 groups to 7,224 destinations. A single larger request reached both limits of 8,192 groups and 65,536 destinations. Every weight sum was 255. The test covers binding data and math. Visual assessment of a specific rig is separate.

```sh
python3 -B tests/cli_jobs.py "$ENGINE_HOME/pe"
python3 -B tests/installation-cache.py "$ENGINE_HOME"
python3 -B tests/model_weight_copies.py --engine "$ENGINE_HOME/pe" --limits
```
