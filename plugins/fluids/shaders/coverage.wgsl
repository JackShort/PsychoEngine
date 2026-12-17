// Common depth-aware reconstruction for the base and additive passes.
// Keep both a near jet and far reservoir at a partially covered edge.
struct Gather {
    front:f32, total:f32, rgba:vec4f, scatter:vec4f, nearSum:vec3f, farSum:vec3f
}
fn gatherFlow(layer:u32,uv:vec2f,stop:f32) -> Gather {
    var cell:Gather;
    cell.front=60000.;
    let b=layer*848u;
    if (!enabled(b)){return cell;}
    let size=vec2f(windowSize());
    let tex=clamp(uv*size-.5,vec2f(0.),size-1.);
    let base=vec2i(floor(tex))+vec2i(0,i32(layer*288u));
    let q=fract(tex);
    let gas=flow[b].y<3.;
    // Permit sub-pixel motion across the same slope, but do not bleed
    // a distant surface over an unrelated foreground occluder.
    let tolerance=clamp(1.45*stop/size.y,.005,.055);
    var rgba=vec4f(0.);
    var scatter=vec4f(0.);
    var front=60000.;
    var total=0.;
    var valid=0.;
    var taps=array<vec4f,4>();
    var weights=vec4f(0.);
    // oe:repeat 4 i
    let off=vec2i(i32(i&1u),i32(i>>1u));
    let xy=base+off;
    let m=textureLoad(ranges,xy,0);
    let w=select(1.-q,q,off>vec2i(0));
    let delta=(m.y-stop)/max(.04,.067*stop);
    let weight=w.x*w.y/(1.+min(1e8,delta*delta));
    if (m.x<stop+tolerance || m.x>=59990.){
        total+=weight;
        if (gas){
            let col=textureLoad(radiance,xy,0);
            rgba+=weight*col;
            scatter+=weight*textureLoad(scattering,xy,0);
            if (col.a>.001){front=min(front,m.x);}
        }else if(m.w>0. && m.x<59990. && weight>0.){
            valid+=weight;
            taps[i]=m;
            weights[i]=weight;
            if (weight>.003){front=min(front,m.x);}
        }
    }
    // oe:end
    if (gas){
        cell.total=max(total,.001);
        cell.scatter=scatter;
        cell.rgba=rgba/cell.total;
        cell.front=front;
        return cell;
    }
    if (valid<.00001){return cell;}
    // A jet in front of a reservoir can straddle one coarse pixel.
    // Reconstruct each surface separately and feather only its silhouette.
    var nearSum=vec3f(0.);
    var farSum=vec3f(0.);
    // oe:repeat 4 j
    let m=taps[j];
    let k=weights[j];
    let distance=max(m.x,.0001);
    let w=vec3f(k,k/distance,k*m.w);
    if (m.x<front+max(.037,9.*front/size.y)){nearSum+=w;}
    else {farSum+=w;}
    // oe:end
    cell.total=max(total,.001);
    cell.nearSum=nearSum;
    cell.farSum=farSum;
    cell.rgba.a=valid/cell.total;
    if (nearSum.x>0.) {front=nearSum.x/nearSum.y;}
    if (farSum.x>0.) {front=min(front,farSum.x/farSum.y);}
    cell.front=front;
    return cell;
}
