// Principal dimensions of a block chip, a brittle shard, a wood splinter,
// dense grit, a metal flake and a crystal. In local coordinates all
// silhouettes share a three-point foot at y = -0.56 before scaling.
fn shard_dimensions(index:f32)->vec3f {
    let profile=array(vec3f(.95,.62,.8),vec3f(1.4,.13,.68),
                       vec3f(1.83,.26,.27),vec3f(.69,.61,.61),
                       vec3f(1.3,.12,1.1),vec3f(1.,1.3,.66));
    return profile[min(5u,u32(index))];
}
fn shard_rotate(q:vec4f,v:vec3f)->vec3f {
    let t=2.*cross(q.xyz,v);
    return v+q.w*t+cross(q.xyz,t);
}
fn shard_scale(style:f32,variation:f32)->vec3f {
    let r=fract(vec2f(variation*33.2,variation*71.8));
    return shard_dimensions(style)*vec3f(.71+.41*r.x,1.,.61+.55*r.y);
}
