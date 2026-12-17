// Short light-space cone quadrature, evaluated only at occupied voxels.
// The direct and sky paths remain separate until the view integral.
@compute @workgroup_size(8,8,1)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    if (!cloudEnabled(gid.z) || sameLight(gid.z)) {return;}
    let k=132u+6u*gid.z;
    let uvw=voxel(gid);
    let mat=textureLoad(stormShape3D,texel(gid),0);
    var incident=1.;
    var skylight=1.;
    if (mat.x>0.) {
        let size=cloudSize(k);
        let dir=oe.sun.xyz/size;
        let step=.052/max(.000001,length(dir));
        let delta=step*dir;
        let rho=mat.x*.4+
            volume(stormShape3D,gid.z,uvw+delta).x*1.2+
            volume(stormShape3D,gid.z,uvw+delta*2.55).x*1.86+
            volume(stormShape3D,gid.z,uvw+delta*5.08).x*3.1+
            volume(stormShape3D,gid.z,uvw+delta*9.15).x*4.6;
        // At high optical thickness a cone sees gaps between dense parcels.
        // Average unresolved path extinction for lighting only. The camera
        // integral and receiver shadows still use the full authored density.
        let sigma=storm[k+2u].w;
        let path=sigma*inverseSqrt(1.+sigma*sigma*9.);
        let tau=rho*step*path;
        // Broad lobe models light returning after multiple scattering events.
        incident=.74*exp(-tau)+.26*exp(-tau*.21);
        let overhead=mat.x*.38+volume(stormShape3D,gid.z,uvw+vec3f(0,.15,0)).x;
        let visibility=exp(-overhead*size.y*.44*path);
        skylight=.085+.36*uvw.y+.48*visibility+.075*mat.y;
        let rise=riseFactor(k);
        if (rise>0.) {
            // Limit the broad return from the deep core. The underside sees
            // less sky and the sun-facing turrets retain their bright rims.
            let forward=.89*exp(-tau*1.32)+.11*exp(-tau*.29);
            incident=mix(incident,forward,rise);
            skylight*=1.-rise*.43*(1.-uvw.y*visibility);
        }
    }
    textureStore(stormLight3D,texel(gid),vec4f(mat.x,incident,skylight,mat.w));
}
