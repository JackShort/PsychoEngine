# Capacitor bank

A freestanding C11 guest uses the public simulation-v2 header returned by `plugin.inspect`. Each post-physics tick charges up to 64 cells in stable entity order. Exceeding this limit rejects the tick. The guest owns eight bytes of persistent state. It publishes the same two little-endian unsigned words to the `meter` channel.

Attach `{"Extensions":{"capacitor":{"Cell":{"charge":1,"gain":3,"capacity":7}}}}` to an entity's components. A cell gains three units each tick and stops at seven in this example. The default capacity is 100, the default gain is one, and a new cell starts empty.

In gameplay read `f.extension("capacitor").methods.summary({})` for the last completed tick count and the total charge. The [authoring probe](examples/use.psy) runs this query before the fourth update. A fresh cell with gain two reports six units after three updates.

The individual package includes the compiled module and [C source](src/capacitor.c). Developers can rebuild against a pinned engine with `python3 tools/compile_guest.py --engine /path/to/engine` at the monorepo root. The installer never runs the compiler.
