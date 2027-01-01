# First-Person Viewmodel Rendering Layer

PsychoEngine provides a dedicated **first-person viewmodel pass** for held weapons, hands, flashlights, scopes, and wrist equipment. Viewmodels render with an independent field of view, a tight near clip plane, isolated Reverse-Z depth (so equipment never clips into walls), full world-space PBR lighting and shadows, and clean separation from world depth-of-field, fog, and motion blur.

## Authoring a First-Person Viewmodel

Set `"viewmodel": true` on any `Visual` node — either on individual geometry or on a parent `"group"`, where it is inherited automatically by every nested part in `parts`.

```json
{
  "id": "fp_rifle",
  "name": "First-Person Rifle",
  "components": {
    "Transform": { "translation": [0, 1.6, 0] },
    "Driver": {},
    "Visual": {
      "kind": "group",
      "viewmodel": true,
      "parts": [
        { "kind": "model", "asset": "rifle_body" },
        {
          "kind": "box",
          "translation": [0, 0.08, -0.18],
          "size": [0.03, 0.03, 0.005],
          "color": "#88d8ff",
          "opacity": 0.25,
          "shading": { "family": "glass", "weight": 0.6, "roughness": 0.04 }
        },
        {
          "kind": "box",
          "translation": [0, 0.08, -0.175],
          "size": [0.004, 0.004, 0.002],
          "color": "#ff3322",
          "emission": 6.0
        }
      ]
    }
  }
}
```

### Visual Fields

| Field | Type | Default | Description |
| --- | --- | --- | --- |
| `viewmodel` | `bool` | `false` | Routes this node (and any nested `parts`) into the dedicated first-person viewmodel pass. |
| `viewmodelShadow` | `bool` | `false` | Allows a `viewmodel` piece to cast world shadows (requires `viewmodel: true` on this node or an ancestor group). Disabled by default to prevent floating severed-arm shadows. |

- **Shadows:** Viewmodel pieces do **not** cast world shadows by default. Opt in explicitly with `"viewmodelShadow": true` (and `castsShadow` remains respected so individual child parts inside a shadow-casting rig can still disable shadows with `"castsShadow": false`).
- **Global Illumination & Reflections:** Viewmodel pieces are excluded from world DDGI probe occlusion proxies and static traced-mesh BVHs so camera-attached arms never flicker indoor probes or leak into world reflections.
- **Zero cost when unused:** Scenes with no `viewmodel: true` parts allocate zero extra GPU depth memory, bind zero viewmodel uniform buffers, and encode zero extra render passes.

## Camera & Multi-View Controls

Configure viewmodel projection and visibility on the scene `Camera` component, per-tick `changes.camera`, or per-view `changes.views` (`SeatView`).

```venom
// A wide view of 95° for the world, 60° for the weapon without distortion, and a near plane of 1 cm.
@derive(std.Json)
struct Eye { eye: [f32; 3], target: [f32; 3], fov: f32, viewmodelFov: f32, viewmodelNearMeters: f32, viewmodel: bool }

fn show(s: State, mut f: pe.Frame) {
    let aiming = f.input("aim") > 0.0f32
    f.camera(Eye {
        eye: s.eye
        target: s.target
        fov: if aiming { 45.0f32 } else { 95.0f32 }
        viewmodelFov: if aiming { 50.0f32 } else { 60.0f32 }
        viewmodelNearMeters: 0.01f32
        viewmodel: !s.third_person
    })
    f.set_translation("fp_rifle", s.weapon_at)
    f.set_rotation("fp_rifle", s.weapon_turn)
    f.set_visible("fp_rifle", !s.third_person)
}
```

### Camera / View Fields

| Field | Range / Type | Default | Description |
| --- | --- | --- | --- |
| `viewmodelFov` | `10..=120` degrees | Camera's world `fov` (or VR eye `tangents`) | Vertical FOV used exclusively to project viewmodels, decoupled from world camera FOV (e.g. wide 100° world view with crisp 60° weapon proportions, or ADS zoom). Smoothly interpolated between ticks. |
| `viewmodelNearMeters` | `0.002..=1.0` metres | `0.01` m (1 cm) | Near clip plane along the view axis for the viewmodel pass, independent of world `nearMeters` (default `0.07` m). Viewmodel far clip is `100` m in Reverse-Z. |
| `viewmodel` | `bool` | `true` for primary view & stereo eyes; `false` for secondary views | Controls whether this view executes the viewmodel pass. Set `viewmodel: false` on a third-person camera or `viewmodel: true` on a split-screen player's second view if that seat has its own first-person rig. |

### Per-Camera Visibility in Multi-View & VR

- **Primary view (`views[0]` or single camera):** Defaults to `viewmodel: true`. Set `viewmodel: false` to suppress viewmodels (for example when toggling to third-person or a spectator/cutscene camera).
- **Secondary views (`views[1..]`):** Default to `viewmodel: false` so rear-view mirrors, security monitors, scope picture-in-picture cameras, and other split-screen seats do not show another player's floating first-person arms. Pass `viewmodel: true` on a secondary view to explicitly enable it.
- **Stereo headsets (`stereo`):** Both left and right eyes inherit the camera's `viewmodel` setting (`true` by default) and, when `viewmodelFov` is omitted, retain each eye's off-axis stereo `tangents` with the tight `viewmodelNearMeters` clip plane.

## How the Rendering Pipeline Works

1. **Dedicated Viewmodel Frustum Culling & LOD:** Viewmodel parts are culled and LOD-sized against the active viewmodel frustums (`viewmodelFov`, `viewmodelNearMeters`) rather than the world frustum, so weapon parts closer than `0.07` m or outside a zoomed world FOV are never prematurely culled.
2. **Post-Compose Pass with Isolated Reverse-Z Depth:** After world opaque geometry, world transparency, and `compose` (SSAO, SSR, water, volumetric clouds, sun shafts, and atmospheric fog) write the linear HDR scene buffer, the viewmodel pass renders directly into that linear HDR target and the velocity buffer using a lazily allocated, view-local `viewmodel_depth` (`Depth32Float`) cleared to `0.0` (Reverse-Z far):
   - **Zero wall clipping:** Because `viewmodel_depth` is independent of world scene depth, weapons and hands always draw cleanly in front of world walls even when pressed right against geometry.
   - **Accurate self-occlusion:** Opaque viewmodels run a Reverse-Z depth prepass (`GreaterEqual`) followed by `Equal` PBR shading (`Plain`, `Deep`, `Living`, and `Hair` surface programs), then back-to-front transparent viewmodels (`GreaterEqual` read-only), so hands occlude grips and scopes occlude barrels.
   - **World depth preserved:** The world depth buffer is untouched.
3. **Full World-Space PBR Lighting:** Viewmodel vertices are placed and shaded at their real world-space position (`o.p`) while only clip-space projection (`o.pos`, `o.old`) uses the viewmodel projection matrix. Weapons naturally receive world sun light, sun shadow cascades, volumetric cloud shadows, local lamps and flashlights, local shadow maps, DDGI indirect probes, sky/reflection-probe IBL, and rain wetness. World projected decals are suppressed on held viewmodels while material relief, occlusion, parallax, anisotropy, and skin maps remain active. Glossy surfaces such as gunmetal take their traced reflections from [the half-resolution pass](mesh-tracing.md#a-pass-for-glossy-surfaces) that the world uses, which runs once more between the opaque and the transparent viewmodels.
4. **Post-Processing Isolation & Accurate Motion Vectors:**
   - **TAA & Motion Blur:** Viewmodels compute exact screen-space motion vectors from the current and previous frame's viewmodel clip matrices (including matching Halton subpixel jitter). During rapid camera turns, camera-locked weapons produce near-zero screen velocity and stay sharp, while weapon sway, recoil, and reload animations track smoothly without ghosting. Outlines against the world are smoothed like any other edge: a pixel that holds both follows the motion of the viewmodel and limits its history to the colours of both, whichever of the two the jitter hits. Where a viewmodel has moved away, the history is dropped.
   - **Depth of Field & Fog:** Viewmodels draw after world fog/clouds/water and tag the linear HDR alpha channel with negative camera distance (`-dist`). `dof_prefilter` outputs zero circle-of-confusion for viewmodel pixels and `present` skips world DoF blur on them, so shallow cinematic focus on distant targets never blurs the held weapon or bleeds weapon bokeh onto the world.
   - **HDR Bloom & Grading:** Bloom, auto-exposure, filmic tone mapping, color grading, and grain run after the viewmodel pass, so emissive sights, laser indicators, and muzzle flashes bloom and grade seamlessly with the world.
