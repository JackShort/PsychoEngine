# Pin a model's rig for the simulation

The fixed-step simulation can read the bones and sockets of an animated model before anything is drawn. [Hit regions](hit-regions.md) on bones, ragdolls that start from the animated pose and [bone queries](hit-regions.md#direct-bone-and-hit-region-queries) need it. They use the rig and clips that you pin to the model asset here. The headless run and the player share the same clip, skin, layer and constraint evaluator, so both see the same pose at each 60 Hz tick. Camera jitter, frame rate and mesh detail never enter this calculation.

## Bind the model

This example uses the `guide` model on `pilot`. Change those two names to the model asset and scene entity in the project. It is a Psychoscript `script.run` body. Each operation is also available through CLI and MCP.

```js
const mesh = await call("models.mesh", {
  revision:ctx.revision, id:"guide", table:"nodes", limit:256
})
const matches = mesh.rows.filter(x => x.name === "socket.grip")
if (matches.length !== 1) throw new Error("Choose one socket by its cooked node index")
const pin = await call("plugin.animation.bind", {
  base:ctx.revision, asset:mesh.asset, meshId:mesh.meshId, requestKey:ctx.task+"/pin"
})
const parts = await call("plugin.animation.inspect", {
  revision:pin.revision, entity:"pilot", asset:mesh.asset
})
return {revision:pin.revision,socket:matches[0].name,parts}
```

A pin belongs to one exact model file. To change a clip on a model that is already pinned, import it again with `rebind:true`:

```js
return await call("asset.import", {
  base:ctx.revision, id:"guide", path:"assets/source/guide.glb", rebind:true,
  settings:{visual:true}, author:ctx.input.author, license:ctx.input.license,
  distribute:ctx.input.distribute, requestKey:ctx.task+"/clip"
})
```

This stores the new model and its pin in one revision, so hit regions, ragdolls and bone queries never see an unpinned rig. If a hit region names a bone that the new rig does not have, the import fails and names the bone, and the project stays as it was. With `dryRun:true` the same checks run and nothing is stored. `details.binding` has the new `meshId`, `rigId` and node counts. Its `lostNodes` lists the bones and sockets of the old rig that are gone. Scripts look those up by name while the game runs, so check the list for names your scripts use.

Without `rebind`, an import removes the pin. It fails if a hit region needs the pin. Otherwise it succeeds and `details.binding.dropped` is `true`.

`fab.import` and `models.replace` put another model under a pinned ID too. They take the same `rebind:true` and report the same `details.binding`. A complete donor (`mode:"all"`) that is pinned itself brings its own pin along. `models.compatibility` accepts `rebind` and previews the result, including a bone that a hit region would miss. `models.prepare` and `models.assemble` only create new IDs, so they never remove a pin. To put their result under a pinned ID, pass it to `models.replace` as the donor with `rebind:true`.

Use `cursor` to retrieve further rows before choosing among duplicate names. Identify sockets by the `socket.` prefix on a fixed child. Use `models.character` for attachment definitions.

The `plugin.animation.inspect` result includes rows for every matching placement. The `binding` summary is present when querying by asset. Filters include `level`, `entity`, `part` and `asset`.

The asset digest secures source bytes. The separate mesh identity covers the resolved rig, animation data and both geometry levels. A material-only change can preserve that identity. Recheck the cooker result before reusing a binding. `plugin.animation.bind` accepts `dryRun:true` and rejects a mismatched optional `meshId` before committing. Use `clear:true` to unbind. This leaves the authored animation and core renderer available.

A new pin holds the clips as an export [packs them](models.md#packed-clips), within 0.1 mm at the skin, and the player draws the clips of the pin. So the simulation and the picture always read the same bits. `details.animation` gives the size before and after and the largest error in metres. With `dryRun:true` it only measures. A pin from before clips were packed keeps its exact keys, in the simulation and in the picture, when the project is opened or exported again. Saves and recordings of such a game still play. Binding the model again changes to packed clips, and `clipPrecision:"exact"` in the model's settings keeps exact ones.

One binding holds the rig, model correction and clips for all placements of that model. The simulation reads it once, however many ragdolls and hit regions use it. A rig is limited to 128 MiB of compact JSON and the keys to one million packed records. The simulation allows 1 GiB total encoded rig and key text per scene. Binding several models increases project storage. Export keeps the pins of referenced models.
