// What the paths ask about water, for a frame without any that they trace.
struct PathSea{t:f32,found:bool,under:bool,n:vec3f,g:vec3f,a:f32,white:f32}
fn pt_sea_sigma()->vec3f{return vec3f(0.);}
fn pt_sea_glow()->vec3f{return vec3f(0.);}
fn pt_sea_start()->bool{return false;}
fn pt_sea(o:vec3f,d:vec3f,least:f32,range:f32,cone:vec2f)->PathSea{return PathSea(range,false,false,vec3f(0.),vec3f(0.),0.,0.);}
fn pt_sea_surface(sea:PathSea,p:vec3f,d:vec3f)->PathSurface{var s:PathSurface;return s;}
fn pt_sea_open(o:vec3f,d:vec3f,range:f32,wet:bool)->vec3f{return vec3f(1.);}
