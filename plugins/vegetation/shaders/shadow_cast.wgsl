// Sun-aligned depth caster pass (`RenderStage::PreShadow`) rendering compacted
// vegetation tufts into the plugin's canopy/groundcover self-shadow depth texture.
// Linked with core `@group(0)` (`f: Frame`) via `render::link_shader(..., false)`.

@group(1) @binding(0) var<uniform> veg: VegUniform;
@group(1) @binding(1) var<storage, read> visible: array<VegVisibleInstance>;

@vertex
fn vs_main(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) iid: u32,
) -> @builtin(position) vec4f {
    let inst = visible[iid];
    let pt = veg_blade_vertex(
        vid,
        inst,
        inst.bend_curr.xy,
        veg.wind_curr.w,
        veg.tuning.y,
        veg.tuning.z,
        veg.lag.z,
    );
    return f.sun_near * vec4f(pt.pos, 1.0);
}
