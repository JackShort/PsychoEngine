// Browser and Node readers for the VFX bake products. No renderer internals.
function requireValue(ok, why) {
  if (!ok) throw Error(why)
}
const bytes = input => new Uint8Array(input instanceof ArrayBuffer ? input.slice(0) : input)
const bounded = (v,lo,hi) => Number.isInteger(v) && v >= lo && v <= hi
const vector = (v,n) => Array.isArray(v) && v.length === n && v.every(Number.isFinite)
const pair = v => vector(v,2) && v.every(x => bounded(x,1,4096))
const finite = x => Number.isFinite(x)
const pin = v => typeof v === 'string' && /^[0-9a-f]{64}$/.test(v)

export async function sha256(data) {
  const raw = new Uint8Array(await globalThis.crypto.subtle.digest('SHA-256',data))
  return Array.from(raw,n => n.toString(16).padStart(2,'0')).join('')
}
function checkPins(expected, actual, key) {
  if (expected !== null && typeof expected === 'object') {
    requireValue(actual !== null && typeof actual === 'object', 'missing '+key)
    if (Array.isArray(expected)) requireValue(Array.isArray(actual) && expected.length === actual.length,'stale '+key)
    for (const name of Object.keys(expected)) {
      requireValue(Object.hasOwn(actual,name),'missing '+key+'.'+name)
      checkPins(expected[name],actual[name],key+'.'+name)
    }
  } else requireValue(expected === actual, 'stale '+key)
}
function freeze(v) {
  if (v !== null && typeof v === 'object') {
    for (const child of Object.values(v)) freeze(child)
    Object.freeze(v)
  }
  return v
}

async function verified(header,media,pins,format) {
  requireValue(pin(pins?.metadataSha256) && pin(pins?.source?.document),'pin the metadata and effect document')
  requireValue(bounded(header.byteLength,1,1048576),'metadata exceeds 1 MiB')
  requireValue(bounded(media.byteLength,1,128*1024*1024),'media exceeds 128 MiB')
  const raw=bytes(header)
  requireValue(await sha256(raw)===pins.metadataSha256,'stale metadata')
  const m=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(raw))
  requireValue(m.format===format,'unsupported bake format')
  checkPins(pins.source,m.source,'source')
  const data=bytes(media)
  requireValue(m.bytes===data.length && pin(m.sha256) && await sha256(data)===m.sha256,'stale media')
  return {m:freeze(m),data}
}

export async function openAtlas(header,media,pins) {
  const {m,data}=await verified(header,media,pins,'vfx.atlas/1')
  requireValue(m.status==='baked' && m.cameraDependent===true,'requires a rendered view-dependent atlas')
  requireValue(m.colorSpace==='sRGB' && ['opaque','straight'].includes(m.alpha),'unsupported color contract')
  requireValue(pair(m.tile) && pair(m.size) && pair(m.grid) && pair(m.fps),'invalid atlas dimensions')
  const [w,h]=m.tile, [width,height]=m.size, [cols,rows]=m.grid
  const count=m.frameCount, pad=m.padding
  requireValue(bounded(pad,0,32) && bounded(count,1,256) && rows===Math.ceil(count/cols)
    && width===(w+2*pad)*cols && height===(h+2*pad)*rows,'invalid atlas layout')
  requireValue(m.frames.length===count && vector(m.anchor,2) && vector(m.bounds,4),'missing frame data')
  for (const [i,frame] of m.frames.entries()) {
    const [x,y,fw,fh]=frame.rect
    requireValue(frame.index===i && x===(i%cols)*(w+2*pad)+pad
      && y===Math.floor(i/cols)*(h+2*pad)+pad && fw===w && fh===h
      && finite(frame.takeTick) && pin(frame.sha256),'invalid frame '+i)
  }
  const ihdr=new DataView(data.buffer)
  requireValue(data.length>=33 && ihdr.getUint32(0)===0x89504e47 && ihdr.getUint32(4)===0xd0a1a0a
    && ihdr.getUint32(12)===0x49484452 && ihdr.getUint32(16)===width
    && ihdr.getUint32(20)===height,'invalid PNG or dimensions')
  const [start,stop]=m.loop
  requireValue(bounded(start,0,count-1) && bounded(stop,start+1,count),'invalid loop')
  function at(seconds, repeat=true) {
    const frame=Math.floor(seconds*m.fps[0]/m.fps[1])
    requireValue(finite(seconds) && seconds>=0 && Number.isSafeInteger(frame),'invalid playback time')
    const i=repeat && frame>=stop ? start+(frame-start)%(stop-start) : Math.min(count-1,frame)
    return m.frames[i]
  }
  async function bitmap() {
    return createImageBitmap(new Blob([data],{type:'image/png'}))
  }
  function draw(ctx,image,seconds,x,y,scale=1,repeat=true) {
    requireValue(image.width===width && image.height===height,'wrong atlas image')
    const frame=at(seconds,repeat)
    ctx.drawImage(image,...frame.rect,x-w*scale*m.anchor[0],y-h*scale*m.anchor[1],w*scale,h*scale)
    return frame
  }
  return {metadata:m,at,bitmap,draw}
}

export async function openCache(header,media,pins) {
  const {m,data}=await verified(header,media,pins,'vfx.world/1')
  requireValue(m.stride===80 && m.tickRate===60 && m.cameraDependent===false,'unknown row layout')
  requireValue(Array.isArray(m.rows) && bounded(m.rows.length,1,3600),'invalid cache page')
  const first=m.rows[0].tick, last=m.rows.at(-1).tick
  let end=0
  for (const [i,r] of m.rows.entries()) {
    requireValue(bounded(r.count,0,2048) && Number.isSafeInteger(r.tick) && r.tick===first+i
      && r.offset===end && r.length===80*r.count,'invalid frame offset '+i)
    end+=r.length
  }
  requireValue(end===data.length,'unexpected cache tail')
  const view=new DataView(data.buffer)
  const v=(i,n)=>Array.from({length:n},(_,k)=>view.getFloat32(i+k*4,true))
  function sample(time) {
    requireValue(finite(time) && time>first-1 && time<=last,'source tick outside this page')
    const tick=Math.ceil(time)
    const alpha=1-(tick-time)
    const row=m.rows[tick-first]
    const particles=[]
    for(let j=row.offset;j<row.offset+row.length;j+=80){
      const flags=view.getUint32(j+56,true)
      const id=view.getUint32(j+60,true)
      const data=v(j,14),extra=v(j+64,4)
      requireValue(data.every(finite) && extra.every(finite) && data[7]>0,'invalid cache row')
      const a=flags&(1<<28)?1:alpha
      const center=extra.slice(0,3).map((p,i)=>p*(1-a)+data[i]*a)
      particles.push({id,flags,emitter:(flags>>>16)&255,instance:(flags>>>24)&15,
        center,age:data[3],velocity:data.slice(4,7),life:data[7],tint:data.slice(8,12),
        width:data[12],stretch:data[13],rotation:extra[3]})
    }
    return {tick,alpha,particles}
  }
  return {metadata:m,first,last,sample}
}

// Unoccluded center projection for tools. Camera looks along target - eye.
// Pixel coordinates have a top-left origin and a positive-down Y axis.
export function projector({eye,target,fov},width,height) {
  requireValue(vector(eye,3)&&vector(target,3)&&finite(fov)&&fov>0&&fov<180
    && bounded(width,1,16384)&&bounded(height,1,16384),'invalid projection')
  const sub=(a,b)=>a.map((n,i)=>n-b[i])
  const unit=v=>{
    const length=Math.hypot(...v)
    requireValue(length>1e-6,'degenerate camera basis')
    return v.map(n=>n/length)
  }
  const cross=([x,y,z],[i,j,k])=>[y*k-z*j,z*i-x*k,x*j-y*i]
  const f=unit(sub(target,eye)), r=unit(cross(f,[0,1,0])), u=cross(r,f)
  const focal=height*.5/Math.tan(fov*Math.PI/360)
  return ({center})=>{
    const delta=sub(center,eye)
    const along=dir=>dir.reduce((sum,v,i)=>sum+v*delta[i],0)
    const z=along(f)
    if(z<=0)return null
    const x=width/2+focal*along(r)/z, y=height/2-focal*along(u)/z
    return {x,y,z,inFrame:x>=0&&x<width&&y>=0&&y<height}
  }
}
