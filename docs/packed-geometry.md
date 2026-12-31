# Packed geometry

The graphics card reads the vertices and triangles of models in a packed form. Nothing has to be turned on. In a city of dense buildings a triangle takes about 38 bytes with its vertices, where it took about 92.

## What stays exact

* Normals, colours, joints and weights keep every byte. A tangent keeps its handedness and its direction to 0.35 degrees.
* A position lies on a grid of 2⁻¹⁸ of the model's largest coordinate, rounded up to a power of two. That is 0.12 mm for a building of 30 m and less than 0.01 mm for a person. The cooker moves the vertices onto the grid before it makes the levels, so two levels that meet share the very same points and no gap can open.
* A texture coordinate lies on a grid of 1/65,536, a sixteenth of a texel on a 4K map. Coordinates above 64 get a coarser one.

## The format

`packages/art/src/visual_pack_groups.blood` writes it and `model_vertex` in `packages/render/shaders/global.wgsl` reads it.

* **Vertices** come in groups of up to 1,024 and in blocks of 256 bytes. A group starts at a block with a header of 16 words: the least value and the width in bits of each channel. Every vertex then holds how far each of its channels is above the least. A channel that is the same in the whole group, such as the joints of a wall, takes no room. All records of a group have the same length, so a shader goes straight to the one it needs.
* **Triangles of a clustered page** take one word each: three numbers of 10 bits. Every 256 triangles share one vertex group, and the word in front of the page's triangles that names the group is all that changes when a page moves in memory.
* **Indices of everything else** stay 32 bits: the block of the group and the vertex in it. The pass that makes the frame's cut writes the same kind of index for the clusters it draws. The [models of streamed cells](streaming.md) keep such indices too. When one of them moves in memory, a small compute pass adds the step to each.

Vertex shaders read the vertices from [storage binding 60](binding-budget.md) by `vertex_index`. They no longer have vertex attributes. The software rasterizer reads the same two buffers.

A page on disk holds the packed bytes as they go to the card, so loading one is a copy.

## Limits

The vertices of all models are one binding, and so are the triangles. Each may take what the card allows for one storage buffer: 128 MiB on every WebGPU device, more where the browser offers it, and up to 1 GiB for the vertices. The pool of clustered pages and of the models that streamed cells place shrinks to fit. A scene whose other models don't fit fails to load and says how large they are.

## Measured

A city of 13,450 entities with 630 lamps, 21,463 clustered pages and 21 million triangles in them, on an Apple M-series desktop at High and 1920×1080. Its walls have hard edges, so there are 1.9 vertices to a triangle, and every vertex has a colour of its own.

| | Before | After |
| --- | --- | --- |
| Bytes of a vertex | 44 | 18.2 |
| Bytes of a triangle in a page, with its vertices | about 92 | 38 |
| Resident pages in the player's view | 796 MB for 8,410 | 355 MB for 8,986 |
| All pages of the city | more than the pool of 1,074 MB | 800 MB |
| Models that stay loaded, with the tables of the cut | 1,101 MB | 622 MB |
| All model geometry on the card | 2,176 MB | 1,422 MB |
| Median frame | 30.4 ms | 29.6 ms |

Of the 142 bits of an average vertex there, 44 are the position, 36 the texture coordinate, 28 the colour, 24 the normal and 10 the tangent. A smooth mesh shares its vertices among more triangles and takes less. About 14 bytes a triangle, the figure often given for packed meshes, is an average over meshes that are mostly of that kind.
