# Task: Rain Wetness Material Contrast

Configure a rainy outdoor diorama demonstrating per-material rain wetness response:

1. Set `environment.rain` to at least `0.8` (stormy rain) on flat or void terrain with a ground surface.
2. Create two non-overlapping static solid props resting cleanly on the ground:
   - `dry_bark`: a visible box or cylinder with `Visual.wetness = 0.0` (stays dry/matte even in heavy rain).
   - `wet_stone`: a visible box or cylinder with `Visual.wetness = 1.0` (darkens and gets glossy in rain).
3. Ensure both `project.validate` (`verdict: "pass"`) and `scene.audit` (`ok: true`, zero floating bodies and zero overlaps) pass cleanly.
