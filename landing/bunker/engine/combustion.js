import { rows, anchor, sx, sy, top } from './reveal-logo.js'

// Pick four spaced ignition sites along each hand-drawn letter. Project with
// the final Baku lens and shift, including the offset of the broken lintel.
function ignitionField(width,height){
  const paths=[
    [[0,1],[2],[3,4],[5,6],[7,8],[9,10]],
    [[0,1,2],[3],[4,5],[6,7,8],[9,10],[11,12,13]]
  ]
  const k=width*35.15/(top*36)
  const map=new Uint8Array(width*height).fill(255)
  const sites=[]
  for(const [line,letters] of paths.entries())for(const [letter,indices] of letters.entries()){
    const parts=[]
    let length=0
    for(const i of indices){
      const points=rows[line][i].map(([x,y])=>[
        width*(.5-.338)+k*((x-anchor[0]-715*line)*sx+.24),
        height*.5-width*.1883+k*((y-anchor[1]+265*line)*sy+47.91667)
      ])
      for(let j=1;j<points.length;j++){
        const [x,y]=points[j-1],dx=points[j][0]-x,dy=points[j][1]-y
        const dist=Math.hypot(dx,dy)
        parts.push({x,y,dx,dy,dist,at:length})
        length+=dist
      }
    }
    for(let j=0;j<4;j++){
      const along=(j+.44)*length/4
      const p=parts.find(p=>along<=p.at+p.dist)
      const u=(along-p.at)/p.dist,cx=p.x+u*p.dx,cy=p.y+u*p.dy
      const delay=.22+1.38*line+.217*letter+.095*j+.033*Math.sin(letter*7+j)
      sites.push(cx/width,cy/height,delay)
      const reach=width*.128
      for(let y=Math.max(0,Math.floor(cy-reach));y<Math.min(height,cy+reach);y++)
        for(let x=Math.max(0,Math.floor(cx-reach));x<Math.min(width,cx+reach);x++){
          const ix=y*width+x,d=Math.hypot(x-cx,y-cy)
          const arrival=delay+d/(width*.123)
          map[ix]=Math.min(map[ix],Math.round(arrival*51))
        }
    }
  }
  return {map,sites:new Float32Array(sites)}
}

const vertex=`#version 300 es
out vec2 uv;
void main(){
  vec2 p=vec2(gl_VertexID==1?3.:-1.,gl_VertexID==2?3.:-1.);
  gl_Position=vec4(p,0.,1.);
  uv=vec2(.5+.5*p.x,.5-.5*p.y);
}`

const flameTools=`float noise(vec2 p){return textureLod(turbulence,p/256.,0.).r;}
float billow(vec2 p){
  float f=0.;
  for(int i=0;i<5;i++){
    f+=abs(noise(p)-.5)*exp2(-float(i)*.87);
    p=mat2(1.67,1.29,-1.29,1.67)*p+11.16;
  }
  return f;
}
vec3 spectrum(float x){
  return vec3(1.31*pow(x,.84),.49*x*x,.106*x*x*x);
}
`

const fragment=`#version 300 es
precision highp float;
in vec2 uv;
out vec4 pixel;
uniform sampler2D stone;
uniform sampler2D sparks;
uniform sampler2D turbulence;
uniform float clock;
uniform float flicker;
float hash(vec2 p){
  vec3 p3=fract(p.xyx*vec3(.1031,.1030,.0973));
  p3+=dot(p3,p3.yzx+33.33);
  return fract((p3.x+p3.y)*p3.z);
}
${flameTools}
float coverage(vec2 at,float level){
  vec3 c=textureLod(stone,at,level).rgb;
  return smoothstep(.043,.26,max(c.g,c.r*.74));
}
float lit(vec2 at){
  float arrival=textureLod(sparks,at,0.).r;
  return smoothstep(-.04,.14,clock-arrival*5.)*(1.-step(.999,arrival));
}
// Backtrack through the plume to the burning strokes. Higher curls sample
// earlier ignition states so they trail the flame front.
float soot(vec2 world){
  vec2 p=world*vec2(15.,11.)+vec2(0.,clock*1.65);
  float curl=noise(p*.67)-.5;
  p+=vec2(curl*1.38,noise(p*.9+17.));
  float folds=billow(p*1.64);
  float wind=.39*curl+.11*(.5-noise(p*2.));
  float mass=0.;
  for(int i=0;i<5;i++){
    float u=float(i)*.25;
    float h=(.036+.112*u)*(.74+.5*noise(p*.53+23.));
    vec2 src=uv+vec2(wind*h,h);
    float arrival=textureLod(sparks,src,0.).r;
    float age=clock-arrival*5.;
    float spread=coverage(src,3.35+2.*u);
    mass+=spread*smoothstep(0.,.29,age-h*5.)*(1.-.81*u)*(1.-step(.999,arrival));
  }
  float density=smoothstep(.15,.78,.38+noise(p)*.72-folds*.68);
  return min(1.,mass*.65)*density*smoothstep(0.,.044,uv.y);
}
float flecks(vec2 at,float rate,float count){
  vec2 field=at*vec2(count,count*.34);
  vec2 id=floor(field);
  float seed=hash(id);
  float a=fract(clock*rate*(.4+.6*seed)+seed*14.);
  vec2 p=fract(field)-vec2(.25+.5*hash(id+3.)+.095*sin(a*6.+seed*25.),1.-a);
  p.y*=1.22;
  vec2 root=vec2(at.x,(id.y+1.)/(count*.34));
  return (1.-smoothstep(.026,.157,length(p)))*sin(3.14159*a)*coverage(root,3.)*lit(root)*step(.42,seed);
}
void main(){
  vec3 base=texture(stone,uv).rgb;
  vec2 world=uv*vec2(1.77778,1.);
  vec2 flow=world*vec2(36.,13.)+vec2(0.,clock*2.8);
  float bend=noise(flow*.46+clock*.17)-.5;
  flow.x+=.86*bend;
  float n=billow(flow);
  float rough=billow(flow*2.64-vec2(0.,clock*1.7));
  float rise=max(0.,.82-n)*(.069+.071*noise(flow*.36));
  vec2 drift=vec2(bend*.012+(.55-rough)*.005,rise);
  float hot=lit(uv);
  float mask=coverage(uv,0.);
  float wick=coverage(uv+drift*.16,1.)*.32+coverage(uv+drift*.42,1.5)*.29
            +coverage(uv+drift*.68,2.)*.24+coverage(uv+drift,2.6)*.15;
  float activeHeat=lit(uv+drift*.45);
  float flame=wick*activeHeat*clamp(1.45-n*.85-rough*.38,0.,1.3);
  float shimmer=smoothstep(0.,.23,flicker)*(.064*sin(flicker*7.+world.x*31.+n*3.)+.044*sin(flicker*13.+rough*8.));
  float fire=flame*(1.03+shimmer)+hot*mask*(.11+base.r*.57+.32*rough);
  float bloom=coverage(uv,4.8)*hot*.29+coverage(uv+drift,5.9)*activeHeat*.18;
  // Only add the light scattered by the smoke. Leave the stone underneath
  // untouched as the handoff and the entire burn play in either direction.
  vec3 col=spectrum(fire)+vec3(.93,.125,.009)*bloom;
  col+=mix(vec3(.29,.275,.265),vec3(.46,.21,.093),smoothstep(0.,.2,bloom))*soot(world)*(1.-mask);
  col+=vec3(1.55,.64,.15)*(flecks(uv,1.12,97.)+flecks(uv+vec2(.001),.81,56.));
  pixel=vec4(col,1.);
}`

// Each burst has its own origin, hot plume and fan of ballistic sparks.
// Add them independently so overlapping shock fronts never clip one another.
const burstVertex=`#version 300 es
layout(location=0) in vec3 site;
uniform vec2 burstScale;
uniform float clock;
out vec2 pos;
flat out float age;
flat out float id;
flat out float seed;
void main(){
  int i=gl_VertexID%6;
  pos=vec2(i==1||i==2||i==4?1.:-1.,i==0||i==1||i==3?-1.:1.);
  age=clock-site.z;
  id=float(gl_VertexID/6);
  seed=float(gl_InstanceID)*17.37+id*5.948;
  float a=seed*2.399963;
  vec2 dir=vec2(cos(a),sin(a));
  vec2 off=pos*.134;
  if(id>=20.){
    // Small, buoyant cinders continue rising after the ballistic burst.
    // Their paths start on the same strokes, with no particle simulation.
    float phase=fract(seed*.38197);
    float life=1.15+.97*fract(seed*.721);
    float t=(age-.24-phase*.72)/life;
    age=fract(t);
    float wind=.031*sin(seed+age*3.5)+.029*(phase-.5);
    off=vec2(wind,-.088-.092*phase)*age+pos*vec2(.0037,.0057);
    if(t<0.)age=-1.;
  }else if(id>0.){
    float speed=.105+.118*fract(seed);
    vec2 velocity=dir*speed-vec2(0.,.039);
    off=velocity*age+vec2(0.,.109*age*age)
      +mat2(dir,vec2(-dir.y,dir.x))*(pos*vec2(.007,.0017));
  }
  gl_Position=vec4((site.xy-.5+off*burstScale)*vec2(2.,-2.),0.,1.);
  if(age<0.||(id<20.&&age>.8))gl_Position=vec4(2.,2.,0.,1.);
}`
const burstFragment=`#version 300 es
precision highp float;
in vec2 pos;
flat in float age;
flat in float id;
flat in float seed;
uniform sampler2D turbulence;
out vec4 pixel;
void main(){
  if(id>=20.){
    float ember=(1.-smoothstep(.04,1.,length(pos)))*sin(age*3.14159);
    pixel=vec4(vec3(1.67,.55,.11)*ember,0.);
    return;
  }
  float t=min(1.,age/.74);
  if(id>0.){
    float spark=(1.-smoothstep(.08,.99,length(pos)))*(1.-t)*(1.-t);
    pixel=vec4(vec3(2.,.73,.22)*spark,min(1.,2.*spark));
    return;
  }
  vec2 p=pos+vec2(0.,t*.33);
  float r=length(p);
  vec2 q=(p*13.+vec2(seed,seed+t*8.))/256.;
  float n=texture(turbulence,q).r*.52+texture(turbulence,q*2.53).r*.31+texture(turbulence,q*6.2).r*.17;
  float d=r*(.54+n);
  float size=.018+.47*(1.-exp(-t*7.));
  float v=(1.-smoothstep(.06*size,size,d))*(1.-smoothstep(.09,.82,t));
  vec3 flash=vec3(1.,.45,.09)*exp(-r*5.)*exp(-t*8.);
  vec3 color=(flash+vec3(2.1*v,1.17*v*v,.46*v*v*v))*smoothstep(0.,.052,t);
  pixel=vec4(color,min(1.,color.r));
}`

function shaderFactory(gl){
  function compile(type,source){
    const shader=gl.createShader(type)
    gl.shaderSource(shader,source)
    gl.compileShader(shader)
    if(!gl.getShaderParameter(shader,gl.COMPILE_STATUS))throw Error(gl.getShaderInfoLog(shader))
    return shader
  }
  function link(v,f){
    const program=gl.createProgram()
    gl.attachShader(program,compile(gl.VERTEX_SHADER,v))
    gl.attachShader(program,compile(gl.FRAGMENT_SHADER,f))
    gl.linkProgram(program)
    if(!gl.getProgramParameter(program,gl.LINK_STATUS))throw Error(gl.getProgramInfoLog(program))
    return program
  }
  return link
}

function turbulence(){
  const grit=new Uint8Array(256*256)
  let seed=39137
  for(let i=0;i<grit.length;i++){
    seed=seed*16807%2147483647
    grit[i]=seed%256
  }
  return grit
}

function burstPass(gl,link,sites,unit,scale,count){
  const bursts=link(burstVertex,burstFragment)
  const burstClock=gl.getUniformLocation(bursts,'clock')
  const vao=gl.createVertexArray()
  gl.bindVertexArray(vao)
  gl.bindBuffer(gl.ARRAY_BUFFER,gl.createBuffer())
  gl.bufferData(gl.ARRAY_BUFFER,sites,gl.STATIC_DRAW)
  gl.enableVertexAttribArray(0)
  gl.vertexAttribPointer(0,3,gl.FLOAT,false,0,0)
  gl.vertexAttribDivisor(0,1)
  gl.bindVertexArray(null)
  gl.useProgram(bursts)
  gl.uniform1i(gl.getUniformLocation(bursts,'turbulence'),unit)
  gl.uniform2fv(gl.getUniformLocation(bursts,'burstScale'),scale)
  gl.blendFunc(gl.ONE,gl.ONE)
  return time=>{
    gl.enable(gl.BLEND)
    gl.useProgram(bursts)
    gl.uniform1f(burstClock,time)
    gl.bindVertexArray(vao)
    gl.drawArraysInstanced(gl.TRIANGLES,0,6*count,sites.length/3)
    gl.bindVertexArray(null)
    gl.disable(gl.BLEND)
  }
}

// Coordinates in the 900×208 scratch artwork. Scatter the first strikes
// across the frame and the words so the burn never looks like a wipe.
const strikes=[
  [121,104,.04],[34,24,.13],[254,183,.22],[316,98,.32],
  [654,22,.41],[868,186,.48],[462,116,.58],[571,182,.69],
  [810,96,.78],[866,24,.86],[631,117,.96],[33,185,1.04]
]
const scratchFragment=`#version 300 es
precision highp float;
in vec2 uv;
out vec4 pixel;
uniform sampler2D strokes;
uniform sampler2D turbulence;
uniform vec3 strikes[${strikes.length}];
uniform float clock;
uniform float burnAge;
uniform float focus;
${flameTools}
float scratch(vec2 at,float lod){
  vec2 p=at/vec2(900.,208.);
  if(any(lessThan(p,vec2(0.)))||any(greaterThan(p,vec2(1.))))return 0.;
  return textureLod(strokes,p,lod).a;
}
void main(){
  vec2 at=uv*vec2(1020.,312.)-vec2(60.,78.);
  vec2 p=at/vec2(900.,208.);
  vec2 eddy=p*vec2(10.,3.4)+vec2(.24,.39)*clock;
  float grain=.62*noise(eddy)+.38*noise(eddy*2.65);
  float letters=step(.26,p.y)*step(p.y,.74)*step(.069,p.x)*step(p.x,.94);
  float strength=mix(.018,.33,letters)+mix(.63,.34,letters)*smoothstep(.34,.65,grain);
  float mask=scratch(at,0.);
  float ink=mask*mix(strength,.94,focus);
  vec4 resting=vec4(vec3(.95,.92,.87)*ink,ink);
  if(burnAge>=2.5&&focus==0.){pixel=resting;return;}

  float arrival=1.55;
  for(int i=0;i<${strikes.length};i++){
    arrival=min(arrival,strikes[i].z+distance(at,strikes[i].xy)/376.);
  }
  // Reignite over the visible scratches without replaying the initial reveal.
  arrival+=.12*(noise(at*.048)-.5);
  float lit=smoothstep(-.03,.045,clock-arrival);
  float age=burnAge-arrival;
  // The first burst cools on its own. Hover and focus keep each lit stroke
  // burning until the existing focus fade releases it, without looping sparks.
  float heatFloor=.88*focus;
  float hot=smoothstep(-.03,.045,age)*max(heatFloor,1.-smoothstep(.23,.98,age));
  vec2 flow=at*vec2(.074,.031)+vec2(0.,clock*4.);
  float curl=noise(flow*.45+clock*.17)-.5;
  flow.x+=.86*curl;
  float n=billow(flow);
  float rise=max(0.,.85-n)*(48.+55.*noise(flow*.36));
  vec2 drift=vec2(14.*curl,rise);
  float wick=.36*scratch(at+drift*.16,1.2)+.3*scratch(at+drift*.41,2.)
            +.22*scratch(at+drift*.68,2.8)+.12*scratch(at+drift,3.2);
  float heat=hot*(.85*mask+wick*max(0.,1.59-n));
  vec3 fire=spectrum(heat)+vec3(.99,.17,.014)*hot*scratch(at,4.)*.69;
  pixel=resting*lit*(1.-min(1.,fire.r))+vec4(fire,min(1.,fire.r));
}`

export function scratchLink(canvas,label){
  const gl=canvas.getContext('webgl2',{antialias:false,depth:false})
  if(!gl)return null
  const link=shaderFactory(gl)
  const program=link(vertex,scratchFragment)
  gl.useProgram(program)
  gl.bindTexture(gl.TEXTURE_2D,gl.createTexture())
  for(const axis of [gl.TEXTURE_WRAP_S,gl.TEXTURE_WRAP_T]){
    gl.texParameteri(gl.TEXTURE_2D,axis,gl.CLAMP_TO_EDGE)
  }
  gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,gl.RGBA,gl.UNSIGNED_BYTE,label)
  gl.generateMipmap(gl.TEXTURE_2D)
  gl.activeTexture(gl.TEXTURE1)
  gl.bindTexture(gl.TEXTURE_2D,gl.createTexture())
  gl.texImage2D(gl.TEXTURE_2D,0,gl.R8,256,256,0,gl.RED,gl.UNSIGNED_BYTE,turbulence())
  gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MIN_FILTER,gl.LINEAR)
  gl.uniform1i(gl.getUniformLocation(program,'turbulence'),1)
  const clock=gl.getUniformLocation(program,'clock')
  gl.uniform3fv(gl.getUniformLocation(program,'strikes[0]'),strikes.flat())
  const sites=new Float32Array(strikes.flatMap(([x,y,t])=>[(x+60)/1020,(y+78)/312,t]))
  // Emit one fan per strike. Only the title keeps spawning drifting embers.
  const bursts=burstPass(gl,link,sites,1,[.68,2.22],20)
  const ignition=gl.getUniformLocation(program,'burnAge')
  const focus=gl.getUniformLocation(program,'focus')
  let lastAge=0,level=0
  return (age,burnAge,active)=>{
    // Ease in both directions and preserve the current brightness if the
    // pointer leaves halfway through. A fresh drawing restarts at rest.
    if(age<lastAge)level=0
    const delta=Math.max(0,age-lastAge)
    lastAge=age
    level=Math.min(1,Math.max(0,level+delta*(active?1/.34:-1/.42)))
    gl.useProgram(program)
    gl.uniform1f(clock,age)
    gl.uniform1f(ignition,burnAge)
    gl.uniform1f(focus,level*level*(3-2*level))
    gl.drawArrays(gl.TRIANGLES,0,3)
    if(burnAge<1.85)bursts(burnAge)
  }
}

export function combustion(canvas,plate){
  const gl=canvas.getContext('webgl2',{alpha:false,antialias:false,depth:false})
  if(!gl)return null
  const link=shaderFactory(gl)
  const program=link(vertex,fragment)
  gl.useProgram(program)
  function texture(name,unit,data,w,h,wrap=gl.CLAMP_TO_EDGE){
    gl.activeTexture(gl.TEXTURE0+unit)
    gl.bindTexture(gl.TEXTURE_2D,gl.createTexture())
    gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_WRAP_S,wrap)
    gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_WRAP_T,wrap)
    gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MIN_FILTER,gl.LINEAR_MIPMAP_LINEAR)
    if(w)gl.texImage2D(gl.TEXTURE_2D,0,gl.R8,w,h,0,gl.RED,gl.UNSIGNED_BYTE,data)
    else gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,gl.RGBA,gl.UNSIGNED_BYTE,data)
    gl.generateMipmap(gl.TEXTURE_2D)
    gl.uniform1i(gl.getUniformLocation(program,name),unit)
  }
  texture('stone',0,plate)
  const {map,sites}=ignitionField(800,450)
  texture('sparks',1,map,800,450)
  texture('turbulence',2,turbulence(),256,256,gl.REPEAT)
  const clock=gl.getUniformLocation(program,'clock')
  const flicker=gl.getUniformLocation(program,'flicker')
  const bursts=burstPass(gl,link,sites,2,[.5625,1],25)
  return (time,shimmer=0)=>{
    const width=Math.min(1600,Math.round(canvas.clientWidth*devicePixelRatio))
    if(canvas.width!==width){
      canvas.width=width
      canvas.height=Math.round(width*9/16)
      gl.viewport(0,0,width,canvas.height)
    }
    gl.useProgram(program)
    gl.uniform1f(clock,time)
    gl.uniform1f(flicker,shimmer)
    gl.drawArrays(gl.TRIANGLES,0,3)
    bursts(time)
  }
}
