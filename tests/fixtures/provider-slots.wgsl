// Diagnostic marker in the upper-left corner. The center is untouched.
@vertex fn vs_main(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    let p = array<vec2f,3>(vec2f(-.78,.63),vec2f(-.62,.63),vec2f(-.70,.83));
    return vec4f(p[i],0.,1.);
}
@fragment fn fs_main()->OESurface {
    return OESurface(vec4f(2.,.05,.75,1.),vec4f(0.,0.,1.,0.));
}
