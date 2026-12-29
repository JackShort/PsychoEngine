// Traced geometry through the adapter's hardware ray queries, for probe
// updates, glossy reflections, and proxy lamp shadow rays on the desktop
// player where the adapter offers them (ray_query.rs). It stands in for the
// walk of trace_walk.wgsl, which the linker renames mesh_trace_walk: same
// arguments, same hit, same rules, with `limit` unused. One instance per
// active placement, whose row in traced_rows holds its tint and emission;
// one triangle geometry per model, whose triangles keep their walk rows in
// traced_rows from the model's first, which is the instance's custom data.
@group(0) @binding(58) var traced_scene:acceleration_structure;
@group(0) @binding(59) var<storage,read> traced_rows:array<OESceneNode>;
fn mesh_trace(o:vec3f,d:vec3f,tmin:f32,tmax:f32,limit:u32,shadow:bool)->MeshHit{
    var h=MeshHit(tmax,vec3f(0.,1.,0.),vec3f(0.),0.,true,vec3f(0.));
    if f.mesh.y==0u{return h;}
    var q:ray_query;
    // A shadow ray weighs each candidate, as the walk does, to pass through
    // the back of a closed surface; any other ray takes the nearest.
    rayQueryInitialize(&q,traced_scene,RayDesc(select(RAY_FLAG_FORCE_OPAQUE,RAY_FLAG_FORCE_NO_OPAQUE,shadow),0xffu,tmin,tmax,o,d));
    while rayQueryProceed(&q){
        let c=rayQueryGetCandidateIntersection(&q);
        let t=traced_rows[c.instance_custom_data+c.primitive_index];
        let ld=c.world_to_object*vec4f(d,0.);
        if dot(ld,cross(t.hi.xyz,t.reflectance.xyz))<0.||t.hi.w>=1.{
            rayQueryConfirmIntersection(&q);
            rayQueryTerminate(&q);
        }
    }
    let hit=rayQueryGetCommittedIntersection(&q);
    if hit.kind==RAY_QUERY_INTERSECTION_NONE{return h;}
    h.t=hit.t;
    if shadow{return h;}
    let t=traced_rows[hit.instance_custom_data+hit.primitive_index];
    let local=cross(t.hi.xyz,t.reflectance.xyz);
    let m=hit.world_to_object;
    // The inverse transpose of the placement, as the walk applies it.
    let world=vec3f(dot(m[0],local),dot(m[1],local),dot(m[2],local));
    let unit=world*inverseSqrt(max(dot(world,world),1e-30));
    let facing=dot(m*vec4f(d,0.),local)<0.;
    h.n=select(-unit,unit,facing);
    h.front=facing||t.hi.w>=1.;
    let inst_row=traced_rows[hit.instance_index];
    let tint=inst_row.lo;
    h.albedo=vec3f(fract(t.lo.w),fract(t.hi.w),t.reflectance.w)*tint.xyz;
    h.emission=floor(t.lo.w)/16.+tint.w;
    let rich_base=bitcast<u32>(inst_row.hi.x);
    if rich_base!=0u{
        let m0=vec3f(m[0].x,m[1].x,m[2].x);
        let m1=vec3f(m[0].y,m[1].y,m[2].y);
        let m2=vec3f(m[0].z,m[1].z,m[2].z);
        h=apply_rich_hit(h,traced_rows[rich_base+hit.primitive_index],hit.barycentrics.x,hit.barycentrics.y,facing,m0,m1,m2,tint.xyz);
    }
    return h;
}
