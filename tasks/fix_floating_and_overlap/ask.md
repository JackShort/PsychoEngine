# Task: Fix Floating Prop and Overlapping Walls

The starter scene contains spatial layout bugs:
- One prop is floating above the floor.
- Two static walls intersect each other.

Use `scene.audit` to diagnose every floating body and collider overlap, then fix the entity transforms with `scene.patch` while keeping all four solid entities (`floor`, `crate`, `wall_a`, `wall_b`) enabled and present so `scene.audit` reports `ok: true` with `0` floating bodies and `0` overlaps.
