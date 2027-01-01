// Lasting paint on the world, as stain_tiles.blood lays it out behind the other tables of the light
// clusters. Six axes, three sizes of texel. STAIN_HEAD and STAIN_WORDS are put in when it is linked.
const STAIN_ROW=130u;
struct StainFilm{mass:f32,height:f32,slope:vec2f,color:vec3f,rough:f32,texel:f32}
// The tile that holds a cell, or -1.
fn stain_tile(cell:vec3i,axis:u32,level:u32)->i32{
    let a=(u32(cell.x)&0xffffu)|(u32(cell.y)<<16u);
    let b=(u32(cell.z)&0xffffu)|(axis<<16u)|(level<<19u)|0x80000000u;
    var h=(a*0x9e3779b1u)^(b*0x85ebca77u);
    h^=h>>15u;
    for(var i=0u;i<8u;i++){
        let at=STAIN_WORDS[STAIN_HEAD+1u]+((h+i)&STAIN_WORDS[STAIN_HEAD])*4u;
        let k=STAIN_WORDS[at+1u];
        if k==0u{return -1;}
        if k==b&&STAIN_WORDS[at]==a{return i32(STAIN_WORDS[at+2u]);}
    }
    return -1;
}
// The paint of one axis at a point: `q` holds the two ways along the tile, then the way out of it.
// Nine texels under a quadratic B-spline give an even film and how it slopes.
fn stain_film(q:vec3f,axis:u32,near:u32)->StainFilm{
    var film=StainFilm(0.,0.,vec2f(0.),vec3f(0.),0.,0.);
    for(var level=near;level<3u;level++){
        let size=vec3f(vec2f(.512*f32(1u<<(2u*level))),.512*f32(1u<<level));
        let cell=floor(q/size);
        let tile=stain_tile(vec3i(cell),axis,level);
        if tile<0{continue;}
        let at=(q/size-cell)*vec3f(128.,128.,1.);
        let c=floor(at.xy);
        let t=at.xy-c-.5;
        let wx=vec3f(.5*(.5-t.x)*(.5-t.x),.75-t.x*t.x,.5*(.5+t.x)*(.5+t.x));
        let wy=vec3f(.5*(.5-t.y)*(.5-t.y),.75-t.y*t.y,.5*(.5+t.y)*(.5+t.y));
        let dx=vec3f(t.x-.5,-2.*t.x,t.x+.5);
        let dy=vec3f(t.y-.5,-2.*t.y,t.y+.5);
        let first=STAIN_WORDS[STAIN_HEAD+2u]+u32(tile)*STAIN_ROW*STAIN_ROW+u32(c.y)*STAIN_ROW+u32(c.x);
        let give=max(.04,size.z*.047);
        for(var j=0u;j<3u;j++){
            for(var i=0u;i<3u;i++){
                let word=STAIN_WORDS[first+j*STAIN_ROW+i];
                if word==0u{continue;}
                let root=f32(word&255u)/255.;
                let gap=abs((f32(extractBits(word,11u,5u))+.5)/32.-at.z)*size.z;
                let m=8.*root*root*(1.-smoothstep(give,1.8*give,gap));
                let w=wx[i]*wy[j]*m;
                let ink=vec3f(f32(extractBits(word,16u,5u))/31.,f32(extractBits(word,21u,6u))/63.,f32(word>>27u)/31.);
                film.mass+=w;
                film.slope+=m*vec2f(dx[i]*wy[j],wx[i]*dy[j]);
                film.color+=w*ink*ink;
                film.rough+=w*f32(extractBits(word,8u,3u))/7.;
            }
        }
        // Mass per metre
        film.texel=size.x/128.;
        film.slope/=film.texel;
        return film;
    }
    return film;
}
// Puts the paint at a world point over a surface, and tells how much of it is covered. A film
// that has gathered lies flat, hides the grain below it, and bends the light at its rim.
fn stain_over(p:vec3f,n:vec3f,base:ptr<function,vec3f>,rough:ptr<function,f32>,metal:ptr<function,f32>,mapped:ptr<function,vec3f>)->f32{
    if STAIN_WORDS[STAIN_HEAD+3u]==0u{return 0.;}
    let q=p-vec3f(bitcast<f32>(STAIN_WORDS[STAIN_HEAD+4u]),bitcast<f32>(STAIN_WORDS[STAIN_HEAD+5u]),bitcast<f32>(STAIN_WORDS[STAIN_HEAD+6u]));
    // Neighbouring pixels change over at different distances, so no edge shows where texels grow.
    let far=distance(p,f.eye.xyz)*(.92+.16*fract(52.9829189*fract(dot(floor(q*250.),vec3f(.06711056,.00583715,.0311)))));
    let level=select(select(2u,1u,far<56.),0u,far<14.);
    var mass=0.;
    var color=vec3f(0.);
    var film_rough=0.;
    var slope=vec3f(0.);
    var texel=0.;
    for(var d=0u;d<3u;d++){
        let share=smoothstep(.15,.45,abs(n[d]));
        if share<=0.{continue;}
        let u=(d+1u)%3u;
        let v=(d+2u)%3u;
        let film=stain_film(vec3f(q[u],q[v],q[d]),2u*d+select(0u,1u,n[d]<0.),level);
        mass+=share*film.mass;
        color+=share*film.color;
        film_rough+=share*film.rough;
        let way=vec3u(0u,1u,2u);
        slope+=share*(film.slope.x*vec3f(way==vec3u(u))+film.slope.y*vec3f(way==vec3u(v)));
        texel=max(texel,film.texel);
    }
    if mass<.02{return 0.;}
    let inv=1./mass;
    let depth=mass/(mass+1.);
    // A thin film fades out. Where the paint stops short, its rim is drawn as the line where the mass
    // falls below .13, one pixel wide, so that a mark stays sharp when its texels are larger than that.
    let steep=length(slope);
    let wide=max(distance(p,f.eye.xyz)/max(f.lens.x,1.),.2*texel);
    let rim=sat(.5+.5*(mass-.13)/max(steep*wide,1e-5));
    let cover=mix(smoothstep(.05,.24,mass),rim,smoothstep(.07,.26,steep*texel));
    let fill=smoothstep(.15,1.3,mass);
    let grain=clamp(dot(*base,vec3f(.2126,.7152,.0722))*3.7,.42,1.26);
    // The more there is, the less of the light comes back out.
    let ink=color*inv*mix(grain,1.,.23+.58*depth)*(1.-.62*depth*sqrt(depth));
    *base=mix(*base,ink,cover);
    *rough=mix(*rough,film_rough*inv,cover*(.71+.29*fill));
    *metal*=1.-cover;
    let even=normalize(mix(*mapped,n,.85*fill)+clamp(slope*-.0011,vec3f(-.6),vec3f(.6)));
    *mapped=normalize(mix(*mapped,even,cover)+vec3f(1e-12,0.,0.));
    return cover;
}
