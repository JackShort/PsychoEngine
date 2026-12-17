// Serialized into the browser by the G10 test. Read the committed frame,
// its diagnostic IDs, previous and current history and pre-temporal input.
export function installRaster() {
  const q=window.qa, {require:check,width:w,height:h}=q, n=w*h
  const half=b=>{
    if(typeof Float16Array!=='undefined')return new Float16Array(b.buffer,b.byteOffset,b.byteLength/2)
    return Float32Array.from(new Uint16Array(b.buffer,b.byteOffset,b.byteLength/2),v=>{
      const sign=v>>>15?-1:1, e=(v>>>10)&31, m=v&1023
      return e===31?NaN:sign*(e===0?m*2**-24:(1+m/1024)*2**(e-15))
    })
  }
  const tone=x=>Math.max(0,x)/(1+Math.max(0,x))
  const delta=(a,b,j)=>Math.max(Math.abs(tone(a[j])-tone(b[j])),
    Math.abs(tone(a[j+1])-tone(b[j+1])),Math.abs(tone(a[j+2])-tone(b[j+2])))
  const meters=async(tag=0)=>{
    const request={passes:['ids','materialIds','depth']}
    if(tag)Object.assign(request,{low:tag,high:tag,isolate:true})
    const data=await r.diagnosticFrame(g,JSON.stringify(request))
    check(data.sight.length===16*n,'sight size')
    const u=new Uint32Array(data.sight.buffer,data.sight.byteOffset,n*4)
    const f=new Float32Array(data.sight.buffer,data.sight.byteOffset,n*4)
    const ids=new Uint32Array(n),depth=new Float32Array(n),z=new Float32Array(n)
    const cloth=new Uint8Array(n),counts={},banners={}
    let errors=0
    for(let i=0;i<n;i++){
      const j=4*i,tag=ids[i]=u[j]
      counts[tag]=(counts[tag]||0)+1
      depth[i]=f[j+2];z[i]=f[j+3]
      if(tag&&(!(depth[i]>0)||!(z[i]>=0&&z[i]<=1)))errors++
      if(tag>=40000&&tag<40024&&[10,26].includes(u[j+1])){
        cloth[i]=1
        banners[tag]=(banners[tag]||0)+1
      }
    }
    check(!errors,'invalid visible depth',{errors})
    return {ids,depth,z,cloth,counts,banners}
  }
  const occlusion=async(scene,tag)=>{
    const alone=await meters(tag), other={}
    let exposed=0,visible=0,disjoint=0
    for(let i=0;i<n;i++){
      const fg=scene.ids[i]
      if(alone.ids[i]!==tag){disjoint+=Number(fg===tag);continue}
      if(fg===tag){visible++;continue}
      if(!fg||scene.depth[i]>alone.depth[i]+.002)exposed++
      other[fg]=(other[fg]||0)+1
    }
    return {tag,whole:alone.counts[tag]||0,visible,disjoint,exposed,other}
  }
  // Compare IDs using exact square erosion. The two-pass distance transform
  // treats the exterior of both the viewport and this ID as background.
  const compare=(a,b,allowed,record)=>{
    const dist=new Uint16Array(n),byId={}
    const at=(i,tag)=>b.ids[i]===tag?dist[i]:0
    for(let i=0;i<n;i++){
      const tag=b.ids[i]
      if(!(allowed?.has(tag)??Boolean(tag)))continue
      const m=byId[tag]??={fine:0,changed:0,deep:[2,5,9].map(radius=>({radius,checked:0,missed:0,nearer:0})),examples:[]}
      m.fine++;m.changed+=Number(a.ids[i]!==tag)
      dist[i]=(i<w||i%w===0||i%w===w-1)?1:1+Math.min(at(i-1,tag),at(i-w-1,tag),at(i-w,tag),at(i-w+1,tag))
    }
    for(let i=n-1;i>=0;i--)if(dist[i]){
      const tag=b.ids[i],m=byId[tag]
      const near=a.depth&&a.ids[i]&&a.depth[i]<b.depth[i]-.002
      const diff=a.ids[i]!==tag
      dist[i]=(i>=n-w||i%w===0||i%w===w-1)?1:Math.min(dist[i],
        1+Math.min(at(i+1,tag),at(i+w-1,tag),at(i+w,tag),at(i+w+1,tag)))
      for(const s of m.deep)if(dist[i]>s.radius){
        s.checked++
        if(diff){s.missed++;if(near)s.nearer++}
      }
      if(record&&diff&&dist[i]>5)record(i,dist[i])
      if(diff&&dist[i]>5&&m.examples.length<4)
        m.examples.push({x:i%w,y:Math.floor(i/w),prior:a.ids[i],distance:dist[i],
          priorDepth:a.depth?.[i],fineDepth:b.depth?.[i]})
    }
    return byId
  }
  // Channel footprint in the shipped Four Banners river shader. Device
  // depth is the solid surface immediately behind the water.
  const water=(f,d,i)=>{
    if(!f.waterType||!d||f.eye[1]<=f.waterY)return false
    const m=f.inverse, x=(i%w+.5)*2/w-1,y=1-(Math.floor(i/w)+.5)*2/h
    const unproject=k=>m[k]*x+m[k+4]*y+m[k+8]*d+m[k+12]
    const div=unproject(3),py=unproject(1)/div
    if(py>=f.waterY)return false
    const ratio=(f.waterY-f.eye[1])/(py-f.eye[1])
    const px=f.eye[0]+ratio*(unproject(0)/div-f.eye[0])
    const pz=f.eye[2]+ratio*(unproject(2)/div-f.eye[2])
    const center=47.7+2.71*Math.sin(pz*.093)+1.18*Math.cos(pz*.15)
    return f.waterType===2||Math.abs(pz)<68&&Math.abs(px-center)<4.67
  }
  async function history(readFlow=false) {
    const raw=await r.diagnosticHistory(g),f=JSON.parse(raw.report)
    check(f.tick===g.tick()&&f.frame===r.frame_number()&&!f.reset&&f.fog>0,'temporal continuity',f)
    check(f.internal[0]===w&&f.internal[1]===h&&f.display[0]===w&&f.display[1]===h,'internal size')
    check(f.jitter.some(Boolean)===q.jitter,'jitter setting')
    const input=half(raw.input),display=half(raw.output),motion=half(raw.motion)
    const dx=f.jitter[0]*w*.5,dy=-f.jitter[1]*h*.5
    const src=new Float32Array(n*4),flow=readFlow?new Float32Array(n*2):null
    let invalid=0,moving=0,adjusted=0
    for(let i=0;i<n;i++){
      const x=Math.max(0,Math.min(w-1,(i%w)+dx))
      const y=Math.max(0,Math.min(h-1,Math.floor(i/w)+dy))
      const tx=Math.floor(x),ty=Math.floor(y),u=x-tx,v=y-ty
      const j=i*4,a=4*(ty*w+tx),b=a+(tx===w-1?0:4),s=ty===h-1?0:w*4
      for(let k=0;k<4;k++)src[j+k]=
        (input[a+k]*(1-u)+input[b+k]*u)*(1-v)+(input[a+s+k]*(1-u)+input[b+s+k]*u)*v
      if(flow)for(let k=0;k<2;k++)flow[2*i+k]=
        (motion[a+k]*(1-u)+motion[b+k]*u)*(1-v)+(motion[a+s+k]*(1-u)+motion[b+s+k]*u)*v
      if(!Number.isFinite(display[j]+display[j+1]+display[j+2]+src[j]+src[j+1]+src[j+2]+motion[j]+motion[j+1]))invalid++
      if((motion[j]*w)**2+(motion[j+1]*h)**2>1)moving++
      if(delta(display,src,j)>.002)adjusted++
    }
    check(!invalid,'non-finite temporal signal',{invalid})
    return {f,display,src,flow,previous:raw.previous,output:raw.output,moving,adjusted,invalid}
  }
  function largest(list) {
    const remaining=new Set(list)
    let size=0
    for(const id of remaining){
      remaining.delete(id)
      const queue=[id]
      for(let k=0;k<queue.length;k++){
        const p=queue[k],u=p%w,v=Math.floor(p/w)
        for(let y=Math.max(0,v-1);y<=Math.min(v+1,h-1);y++)
          for(let x=Math.max(0,u-1);x<=Math.min(u+1,w-1);x++)
            if(remaining.delete(y*w+x))queue.push(y*w+x)
      }
      size=Math.max(size,queue.length)
    }
    return size
  }
  async function follow(name,first,second,drawHeld){
    const raw=await history()
    let bytesChanged=0
    for(let i=0;i<raw.previous.length;i++)bytesChanged+=Number(first.raw.output[i]!==raw.previous[i])
    check(!bytesChanged&&raw.f.frame===first.raw.f.frame+1,'TAA history handoff',{bytesChanged})
    check(raw.moving>0&&raw.adjusted>0,'inactive motion or reconstruction')
    const groups={castExit:[],reveal:[],river:[],cloth:[],arcade:[],pageExit:[]}
    for(let i=0;i<n;i++){
      const a=first.sight.ids[i],b=second.ids[i]
      if(a!==b&&q.cast.has(a))groups.castExit.push(i)
      if(a!==b&&a&&(!b||second.depth[i]>first.sight.depth[i]+.35))groups.reveal.push(i)
      if(water(raw.f,second.z[i],i))groups.river.push(i)
      if(first.sight.cloth[i]||second.cloth[i])groups.cloth.push(i)
      if(q.arcade.has(a)||q.arcade.has(b)){
        groups.arcade.push(i)
        if(a!==b)groups.pageExit.push(i)
      }
    }
    const now=new Map([[0,raw]])
    let current=raw
    for(const k of [2,5,8,9,16,32,48]){
      await drawHeld(k)
      current=await history()
      check(current.f.frame===raw.f.frame+k&&current.f.tick===raw.f.tick,'hold changed simulation time')
      now.set(k,current)
    }
    for(const phase of [8,16,32,48])check(now.get(phase).f.jitter.every((v,k)=>v===raw.f.jitter[k]),'misaligned temporal phase')
    const measures={}
    for(const [key,pixels] of Object.entries(groups)){
      const m=measures[key]={pixels:pixels.length,inputResidual:[],settling:[]}
      const retained=new Set(pixels)
      for(const k of [0,2,5,9,16]){
        const h=now.get(k)
        let sum=0,worst=0,above=0
        for(const i of pixels){
          const d=delta(h.display,h.src,i*4)
          if(d>.05)above++
          else retained.delete(i)
          sum+=d;worst=Math.max(worst,d)
        }
        m.inputResidual.push({hold:k,above,worst,mean:sum/Math.max(1,pixels.length)})
      }
      m.retained=retained.size;m.retainedComponent=largest(retained)
      for(const phase of [0,8,16,32]){
        const h=now.get(phase),late=now.get(48)
        const problem=[],examples=[]
        let sum=0,worst=0,above=0,unstable=0,retainedExits=0
        for(const i of pixels){
          const d=delta(h.display,late.display,i*4)
          const input=delta(h.src,late.src,i*4)
          if(input>.01)unstable++
          if(d>.05){
            above++
            if(input<=.01){
              problem.push(i)
              if(retained.has(i))retainedExits++
              if(examples.length<4)examples.push({x:i%w,y:Math.floor(i/w),
                from:first.sight.ids[i],to:second.ids[i],outputDelta:d,inputDelta:input})
            }
          }
          sum+=d;worst=Math.max(worst,d)
        }
        m.settling.push({phase,to:48,above,unstable,stableAbove:problem.length,retainedExits,
          largestComponent:largest(problem),mean:sum/Math.max(1,pixels.length),worst,examples})
      }
    }
    return {name,tick:raw.f.tick,frame:raw.f.frame,jitter:raw.f.jitter,historyBytes:raw.previous.length,
      bytesChanged,moving:raw.moving,adjusted:raw.adjusted,fog:raw.f.fog,waterType:raw.f.waterType,measures}
  }
  Object.assign(q,{meters,occlusion,compare,history,follow})
}
