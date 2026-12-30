
// How much of a point a material of the project's own covers, or -1 where it
// cuts the point away. Linked last, only where a project has such materials.
fn pt_own_open(tri:PathTriangle,bary:vec2f,d:vec3f,width:f32,coverage:f32)->f32{
    let q=pt_point(tri,0.,bary,d,width,1.);
    if pt_masked(q.v,coverage){return -1.;}
    if q.v.data.y<=.5{return 1.;}
    pt_eye=vec4f(-d,1.);
    let m=eval_surface_material(q.v,true,false,false,q.dx,q.dy,q.ds,q.dt,q.bx,q.by,q.ldx,q.ldy);
    return select(sat(q.v.albedo.a*coverage),sat(m.custom_alpha),m.custom_alpha>=0.);
}
