const clamp = (x,a,b) => Math.max(a,Math.min(x,b))
const mix = (a,b,t) => a+(b-a)*t
const length = a => Math.hypot(...a)
const norm = a => { const k=length(a)||1;return a.map(x=>x/k) }
const cross = ([x,y,z],[u,v,w]) => [y*w-z*v,z*u-x*w,x*v-y*u]
const easing = (a,b,t) => mix(a,b,1-Math.exp(-t))
const turn = (a,b,t) => easing(a,a+Math.atan2(Math.sin(b-a),Math.cos(b-a)),t)
const lerp = (a,b,t) => a.map((x,i)=>mix(x,b[i],t))
function rotate([x,y,z],n) {
  for(let i=0;i<(n&3);i++) [x,z]=[-z,x]
  return [x,y,z]
}
const shot = (eye,target,fov,focus=0) => ({eye,target,fov,focus})

export class CameraRig {
  constructor() {
    this.eye=[0,54,54]
    this.aim=[0,0,0]
    this.goal={x:0,z:5,r:77,pitch:.8,yaw:0,lift:0}
    this.current={...this.goal}
    this.cut=true
    this.follow=-1
    this.rider=-1
    this.shot=null
    this.width=1280
    this.height=720
    this.fov=49
    this.limit=140
    this.landmarks=[]
    this.reduced=false
    this.sensitivity=1
  }
  setup({terrain,game,landmarks,initial}){
    this.custom=game.armies.length!==4||!landmarks.find(e=>e.id==='welcome')
    this.banners=initial?.groups??[]
    this.sides=game.armies.length
    this.terrain=terrain
    this.seed=game.seed
    this.landmarks=landmarks
    this.menuCam=landmarks.find(e=>e.id==='welcome')?.components
    this.overhead=landmarks.find(e=>e.id==='witness')?.components
    this.blockers=landmarks.filter(e=>e.components.Prop).map(e=>{
      const c=e.components
      const [x,y,z]=c.Transform.translation
      const bounds={house:[3,6],tree:[2.2,7],tower:[3.6,16],pine:[1.5,7],windmill:[3,10],tent:[2,4],wall:[2,3.4],ruin:[1.6,4],box:[1,1],rock:[1.3,1.8]}
      const size=bounds[c.Prop.kind]
      if(!size)return null
      return [x,this.ground(x,z)+y,z,...size]
    }).filter(Boolean)
  }
  ground(x,z){
    if(!this.terrain)return 0
    const a=clamp(x*2+128,0,255.999), b=clamp(z*2+128,0,255.999)
    const xx=Math.floor(a), zz=Math.floor(b)
    const o=zz*257+xx, u=a-xx,v=b-zz,h=this.terrain
    return mix(mix(h[o],h[o+1],u),mix(h[o+257],h[o+258],u),v)
  }
  resize(w,h){this.width=w;this.height=h;this.aspect=w/h}
  overview(seat=0,seed=this.seed,hard=false) {
    const vertical=this.aspect<1.14
    const lane=((seat===255?0:seat)+(seed-this.seed))&3
    const long=this.aspect<1?clamp(1/this.aspect,1.03,1.89):1
    const yaw=-lane*Math.PI/2
    const center=rotate([0,0,vertical?5:9.6],lane)
    this.goal={x:center[0],z:center[2],yaw,r:(vertical?108:94)*long,pitch:vertical?1.04:.941,lift:0}
    if(this.custom&&this.banners.length){
       const origin=this.banners.filter(g=>g.t===(seat===255?0:seat))
       const mean=groups=>groups.reduce(([x,z],g)=>[x+g.p[0]/groups.length,z+g.p[1]/groups.length],[0,0])
       const [x,z]=mean(this.banners),[tx,tz]=mean(origin)
       const radius=Math.max(10,...this.banners.map(g=>Math.hypot(g.p[0]-x,g.p[1]-z)))
       const seedRotation=this.sides===4?(seed-this.seed)&3:0
       const center=rotate([x,0,z],seedRotation)
       this.goal={x:center[0],z:center[2],yaw:Math.atan2(tx-x,tz-z)-seedRotation*Math.PI/2,r:Math.min(205,(radius+8)*2.48*long),pitch:vertical?1.05:.93,lift:0}
    }
    this.limit=Math.max(136,this.goal.r*1.21)
    this.follow=-1;this.rider=-1
    if(hard){this.current={...this.goal};this.cut=true}
  }
  menu(seat,time){
    const n=this.reduced?0:Math.sin(time*.192)
    const m=this.menuCam
    const a=m?.Transform?.translation||[-14.93,2.19,27.06]
    const b=m?.Camera?.target||[-8.58,2.24,31.86]
    const vertical=this.aspect<1
    if(this.custom&&this.banners.length){
       const group=this.banners.find(g=>g.t===seat&&g.k==='cavalry')||this.banners.find(g=>g.t===seat)||this.banners[0]
       const [x,z]=group.p,angle=Math.atan2(group.dir[0],group.dir[1])+.69+n*.054
       const dx=Math.sin(angle),dz=Math.cos(angle),dist=vertical?7.4:6.55
       const h=this.ground(x,z),offset=vertical?0:Math.min(2.4,1.52*this.aspect)
       const eye=[x+dx*dist,h+(vertical?2.9:1.9),z+dz*dist]
       const target=[x-dz*offset,h+(group.k==='cavalry'?1.85:1.16),z+dx*offset]
       return shot(eye,target,vertical?55:39,.42)
    }
    const dx=clamp((this.aspect-1.5)*1.7,-.86,1.37)
    const eye=[a[0]+n*.247,a[1]-.319+n*.045,a[2]-.25+n*.183]
    const point=[b[0]+dx,b[1]+.135,b[2]-.217]
    if(vertical){point[0]=-11.4;point[1]=1.41;point[2]=32.1;eye[1]=1.24;eye[2]=26.1}
    const cam=shot(rotate(eye,seat),rotate(point,seat),vertical?49:m?.Camera?.fov||36,.666)
    // Low, warm rim on the moving heraldry, rotated into the chosen army's frame.
    cam.sun=rotate([-.64,.62,-.368],seat)
    cam.strength=4.14
    cam.fog=1.1
    cam.exposure=1.08
    return cam
  }
  pan(dx,dy){
    this.follow=this.rider=-1
    const g=this.goal,k=Math.max(.0041,g.r/this.height)*this.sensitivity
    const a= Math.cos(g.yaw),b=Math.sin(g.yaw)
    g.x=clamp(g.x+k*(a*dx+b*dy),-50,50)
    g.z=clamp(g.z+k*(-b*dx+a*dy),-50,50)
  }
  orbit(dx,dy){
    this.goal.yaw+=dx*.0051*this.sensitivity
    this.goal.pitch=clamp(this.goal.pitch+dy*.004*this.sensitivity,.024,1.489)
  }
  zoom(step){
    const g=this.goal,old=g.r
    g.r=clamp(g.r*Math.exp(step*.00114*this.sensitivity),2.3,this.limit)
    const rate=(g.r-old)/Math.max(10,old)
    g.pitch=clamp(g.pitch+rate*.257,.043,1.35)
  }
  focus(id,hud,ground=false){
    const group=hud.groups[id]
    if(!group?.n)return
    this.follow=id
    this.rider=-1
    const [x,z]=group.p
    const g=this.goal
    g.x=x;g.z=z
    if(ground) {
      g.r=group.k==='cavalry'?10.42:8.2;g.pitch=.288
      g.lift=group.k==='cavalry'?1.92:1.41
      g.yaw=Math.atan2(group.dir[0],group.dir[1])+.93
    }else{
      g.r=19.2;g.pitch=.665;g.lift=.96
    }
  }
  moveTo(x,z){
    this.follow=this.rider=-1
    this.goal.x=clamp(x,-51,51);this.goal.z=clamp(z,-51,51)
  }
  update(dt,world,seat,time,isMenu){
    let cam
    if(isMenu)cam=this.menu(seat,time)
    else{
      const g=this.goal
      const tracking=this.follow>=0&&world.hud?.groups[this.follow]
      if(tracking?.n){
         let [x,z]=tracking.p
         const units=world.positions
         if(units && tracking.k==='cavalry' && g.r<11){
            const valid=k=>k>=0&&units[k+2]===this.follow&&units[k+3]>0
            if(!valid(this.rider)){
              let smallest=1e5
              for(let k=0;k<units.length;k+=4){
                 if(!valid(k))continue
                 const dist=Math.hypot(units[k]-x,units[k+1]-z)
                 if(dist<smallest){this.rider=k;smallest=dist}
              }
            }
            if(valid(this.rider)){x=units[this.rider];z=units[this.rider+1]}
         }
         g.x=x;g.z=z
      }else if(tracking)this.follow=this.rider=-1
      const c=this.current
      const ease=this.reduced?1000:Math.min(.14,dt)*(this.follow>=0?11:13)
      for(const k in g)c[k]=k==='yaw'?turn(c[k],g[k],ease):easing(c[k],g[k],ease)
      const range=c.r*Math.cos(c.pitch)
      const target=[c.x,this.ground(c.x,c.z)+Math.max(c.lift,.12),c.z]
      let eye=[c.x+range*Math.sin(c.yaw),target[1]+c.r*Math.sin(c.pitch),c.z+range*Math.cos(c.yaw)]
      if(c.r<28 && this.follow>=0){
         let stop=1
         for(const [x,y,z,r,h] of this.blockers){
             const a=target[0]-x,b=target[2]-z
             const t=clamp(-(a*Math.sin(c.yaw)+b*Math.cos(c.yaw))/Math.max(.001,range),0,1)
             const q=lerp(target,eye,t)
             if(t<.15 || q[1]<y || q[1]>y+h) continue
             const d=Math.hypot(q[0]-x,q[2]-z)
             if(d<r+.27)stop=Math.min(stop,Math.max(.18,t-(r+.31-d)/Math.max(.1,range)))
         }
         this.clearance=easing(this.clearance??1,stop,dt*(stop<1?17:6))
         eye=lerp(target,eye,this.clearance)
      }else{this.clearance=1}
      eye[1]=Math.max(eye[1],this.ground(eye[0],eye[2])+.67)
      cam=shot(eye,target,this.fov)
    }
    this.eye=cam.eye;this.aim=cam.target;this.lens=cam.fov
    return cam
  }
  project(x,y,z){
    const m=this.matrix
    if(!m)return null
    const w=m[3]*x+m[7]*y+m[11]*z+m[15]
    if(w<=.085)return null
    return [(.5+.5*(m[0]*x+m[4]*y+m[8]*z+m[12])/w)*this.width,
      (.5-.5*(m[1]*x+m[5]*y+m[9]*z+m[13])/w)*this.height,w]
  }
  ray(x,y){
    const forward=norm(this.aim.map((v,i)=>v-this.eye[i]))
    const right=norm(cross(forward,[0,1,0]))
    const up=cross(right,forward)
    const focal=Math.tan(this.lens*Math.PI/360)
    const u=(x/this.width*2-1)*focal*this.aspect
    const v=(1-y/this.height*2)*focal
    const dir=norm(forward.map((v0,i)=>v0+right[i]*u+up[i]*v))
    if(dir[1]>0)return null
    const a=this.eye
    let t=-a[1]/dir[1]
    for(let i=0;i<7;i++){
       const dx=a[0]+t*dir[0],dz=a[2]+t*dir[2]
       const h=this.ground(dx,dz)
       t=(h-a[1])/dir[1]
    }
    const p=[a[0]+t*dir[0],a[2]+t*dir[2]]
    return t>.07&&t<400?p:null
  }
}
