---
name: psychoengine
description: Build, inspect and render PsychoEngine WebGPU games using the pe CLI or MCP and Psychoscript. Use for scene edits, gameplay, assets, procedural generation, live simulation, camera previews, capture comparisons, video and background jobs.
---

# PsychoEngine

Run `pe doctor` to locate the player and verify the installation. In a built source checkout use `./pe`. Run `pe guide`, `pe search "water"`, `pe describe scene.patch` or `pe schema.describe Camera` to discover the installed version. Prefer the public operations. The engine handles packaging, the browser and GPU readback.

## Start or reconnect

For a new project use an absolute path in an empty directory and unique request keys. Reuse a key only for the identical retry. Use the returned session ID for every project call. Session branches are private by default.

```sh
pe project.create --path "$PWD/tide" --template blank --key tide-new
pe session.open --project "$PWD/tide" --key tide-open
# Set SID to the returned session ID.
pe --session "$SID" session.attach
pe --session "$SID" scene.query --limit 8
```

For existing work use `pe session.list` and attach. Connect the `psychoengine` MCP server with `pe mcp --session ID` and the generic `call` tool with name, session and args. Load only required domains with `toolset.list` and `toolset.load`. Direct tool names replace dots with underscores.

## Decide what to load

Use `pe guide gameplay` to add mechanics, `pe guide ui` for JSX and portable styles, or `pe guide packages` to inspect available plugin capabilities and permissions. Before acquiring Fab assets, inspect the listing, present its terms and obtain the user’s agreement for the project. Preserve license records through export.

## Iterate visually

Write a Psychoscript function body in a .psy file. Run `pe --session "$SID" script.run light.psy --key light-1`. Use one studio per program. This example leaves the project restored.

```js
const {scene, render} = studio()
const shot = {camera:"camera", tick:160, resolution:[960,540]}
const before = await render.capture(shot)
await scene.update([{op:"game.set",field:"environment.sunStrength",value:4.7}])
const after = await render.capture(shot)
const diff = await render.compare(before, after)
await scene.undo()
return {diff, revision:scene.snapshot()}
```

Inspect the returned preview images. Check the tick, lens and changes before keeping an edit. CLI results list PNG paths in `previews`. MCP includes JPEGs. Use [preview and job details](references/preview.md) for named cameras, contact sheets, clips, large generators, checkpoints and retries. The same reference is available through `pe guide preview`.

## Direct a film

Use `const {film}=studio()` for offline stills, previews and verified movies. Start with `await film.still({camera:"camera",tick:160})`. Use [cinematic direction](references/directing.md) or `pe guide directing` for cuts, cost estimates, promotion and job recovery.

## Extend and verify

- Use `await call("scene.query",{limit:8})` for reads. Stage uncertain changes with scene.plan. Each committed edit advances the revision. On a conflict reattach, inspect the head and reapply intentionally with a new key.
- Read `guide gameplay` and `sdk.types`. Gameplay is a separate fixed-step module installed with script.set. Return a step function and use the simulation tick and seeded input. The authoring host is unavailable inside gameplay.
- Use `guide geometry`, `guide water`, `guide lighting` and `guide models` when building a scene. For local models inspect asset.import. Check provenance and permissions before acquiring assets. Use `guide fab` for Fab. Search and inspect plugin packages before installing.
- Check a run with play.inspect, physics.query or view.diagnose. Use runtime.attach with read access to inspect an existing instance. Use a recording to reproduce time-dependent problems. Use `guide cinema` for timelines and final delivery.
- Keep the chosen revision and evidence IDs. Review branch.merge and workspace.sync before updating shared files. Use render.close to release a warm preview. Close only your own session after jobs finish.

For an independent usability assessment, follow the [Tidewatch exercise](references/acceptance.md).
