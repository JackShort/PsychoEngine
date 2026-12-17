// Read back the rendered water and particles of one committed frame.
export async function sampleContact(){
  const read=(name,x,width,y=0,height=1)=>r.extensionData('ocean',name,x,y,width,height)
  const frame=r.frame_number(),tick=g.tick()
  const sea=new Float32Array((await read('sea',0,160)).buffer)
  const stats=new Uint32Array((await read('sprayStats',0,256)).buffer)
  const contact={frame,tick,meanY:sea[0],seconds:sea[1],current:[sea[6],sea[7]],
    seed:sea[16],enabled:sea[17],hulls:sea[20],hull:[...sea.slice(24,40)],spray:{}}
  // Reconstruct the hardware-filtered half-float node values independently.
  // Hull pools are always inside the unfaded coastal patch.
  async function sampleGrid(name,x,z,n){
    const ix=Math.floor(x),iz=Math.floor(z),tx=x-ix,tz=z-iz
    const px=((ix%n)+n)%n,pz=((iz%n)+n)%n
    const texel=async (i,j,w,h)=>new Float16Array((await read(name,i,w,j,h)).buffer)
    let a,b,c,d
    if(px<n-1&&pz<n-1){
      const four=await texel(px,pz,2,2)
      a=four[0];b=four[4];c=four[8];d=four[12]
    }else{
      const one=async (i,j)=>(await texel(i%n,j%n,1,1))[0]
      a=await one(px,pz)
      b=await one(px+1,pz)
      c=await one(px,pz+1)
      d=await one(px+1,pz+1)
    }
    return (a+(b-a)*tx)*(1-tz)+(c+(d-c)*tx)*tz
  }
  for(const [index,name] of ['crest','rock','bow','stern'].entries()){
    const i=index*16,slot=stats[i+8]-1
    const group=contact.spray[name]={births:stats[i],living:stats[i+1],oldestMs:stats[i+5],
      totalBorn:stats[i+13],expired:stats[i+14],returned:stats[i+15]}
    if(index<2||slot<0)continue
    const drop=new Float32Array((await read('sprayDrops',64*slot,64)).buffer)
    const [x,y,z,at]=drop.slice(8,12)
    if(at!==tick||drop[12]!==index||Math.max(Math.abs(x),Math.abs(z))>=57)
      throw Error('Unexpected hull spray sample '+[x,y,z,at,index,drop[12]])
    let surface=sea[0]
    for(const [texture,period] of [['fftLong',192],['fftMid',48],['fftShort',8]]){
      surface+=await sampleGrid(texture,x*128/period,z*128/period,128)
    }
    surface+=await sampleGrid('coast',128+2*x,128+2*z,256)
    group.birth={slot,x,y,z,tick:at,surface,errorM:Math.abs(y-surface)}
  }
  // Peak foam and propwash in 12 m transverse sections behind the transom.
  const wake=new Float16Array((await read('wake',48,65,116,25)).buffer)
  const foam=new Float16Array((await read('coast',48,65,116,25)).buffer)
  contact.astern=[]
  for(const aftM of [0,.5,1,2,4,8,16,24,32]){
    const section=field=>Math.max(...Array.from({length:25},(_,j)=>field[4*(j*65+64-2*aftM)+2]))
    contact.astern.push({aftM,propwash:section(wake),foam:section(foam)})
  }
  if(r.frame_number()!==frame||g.tick()!==tick)throw Error('Contact samples crossed a frame boundary')
  return contact
}
