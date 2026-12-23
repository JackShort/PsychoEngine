# Destruction

Walls, arches and vehicles that break into prepared pieces. A piece carries its mass and speed when it comes loose, and the support of the rest is computed again. Chips and dust are drawn on the GPU.

## Use it

- `destruction.configure` turns the plugin on for a project and `destruction.clear` removes it. `destruction.create` starts a recipe, `destruction.fracture` splits a solid into pieces, and `destruction.compile` returns the binding: a body for each owner and its component records.
- Every command is listed by `engine api`. `sdk.types` lists the methods of the game script with their arguments.
- In the game script, `f.plugin("destruction").methods` has the queries and commands. A query answers at once with the state of the tick before. A command takes a unique key first and answers in `f.results[key]` on the next tick.

## Examples

- [use.psy](examples/use.psy) binds a small wall and strikes it.
- [lintel.psy](examples/lintel.psy) drops a stone lintel when its support breaks. It shows how the game script hands bodies over with [handoff.psy](examples/lib/handoff.psy) and [control.psy](examples/lib/control.psy).

Run `use.psy` with `script.run` in a blank project. The others are whole scenes. This builds one, plays its routes and opens a preview.

```sh
./scripts/with-env python3 scripts/author.py plugins/destruction/examples/lintel.psy --out target/scene --preview
```

[RUNTIME.md](RUNTIME.md) describes loads, events, refusals and the handoff in the game script.
