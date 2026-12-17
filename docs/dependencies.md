# Dependency inspection

Use `build` to pin a revision and one delivery. Omit it to include all builds of the selected revision. An edge points from a user to an input. A build uses chunks, an entity uses an asset, and a prepared asset uses a source.

* `project.files` returns canonical files, roles, byte sizes and digests. Binary assets are exact bytes. Unimported disk edits are separate.
* `dependencies.list` discovers node IDs by kind, substring or digest. `dependencies.edges` gives direct inputs and users including reasons.
* `dependencies.walk` returns shortest paths with `depth`, `via` and `reason`. It walks toward users. Request `direction: "inputs"` to go the other way, or `recursive: false` for one step. Follow the cursor with the same arguments.
* `dependencies.impact` previews files that might need rebuilding. Slot reallocation and a new build ID can affect the final set. `dependencies.compare` proves actual reuse across sealed builds using each logical file's SHA-256.

Examples include `entity:hero`, `prefab:afterimage`, `pool:afterimage`, `component:Memory`, `event:retrace`, `behavior:rewind`, `script:rewind`, `plugin:score`, `asset:atlas`, `ui:image:sheet`, `sprite:marker`, `tiles:0`, `material:bands`, `pass:edges`, `audio:cues.gate`, `graph:bell` and `level:vault`. Content-addressed IDs include `source:HASH`, `blob:HASH`, `wasm:HASH` and `wgsl:HASH`. See the algorithm field on each node. Scoped chunk IDs use `chunk:BUILD/logical/name`. Inspect each level’s resolved folder with `level.inspect`.

In an authoring Psychoscript program, preview a UI atlas replacement with this call.

```js
const change = await call("dependencies.impact", {
  revision: ctx.revision, id: "asset:atlas", kind: "chunk"
})
return { files: change.rows, estimate: change.preview }
```

Static links describe declared inputs. They cannot infer arbitrary string lookups in gameplay programs. Audio links reflect the effective mixture of project and presentation data. Level membership is resolved through the same layout as streaming, including shared entities. For a concrete model replacement run `python3 tests/dependencies.py`. For plane, shader, plugin, behavior and level paths, run `python3 tests/dependency_domains.py`.
