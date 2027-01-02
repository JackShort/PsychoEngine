# Task: Rain Wetness Material Contrast

Build a small rainy scene that shows how different materials get wet:

1. In the code of the scene (`scene.build`) write weather with rain of at least 0.8, on `flat` or `void` land with something to stand on.
2. Place two solid props that rest on the ground and do not touch each other:
   - `dry_bark`: a box or a cylinder with the `wetness` 0 in its look. It stays dry and matt in heavy rain.
   - `wet_stone`: a box or a cylinder with the `wetness` 1 in its look. It gets dark and glossy in the rain.
3. `project.validate` passes, and `scene.audit` finds nothing that floats and nothing that overlaps.
