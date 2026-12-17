// Installed into the private preview page and development worker only.
// Keep the collector self-contained so neither game code nor the exported
// player needs to know anything about the observation transport.
export function installCoverageProbe(){
  const histogram=()=>({pixels:0,fragments:0,overlap:0,peak:0,saturated:0,
                         bins:[0,0,0,0,0,0,0,0],bounds:[Infinity,Infinity,0,0]})
  function add(stats,n,x,y){
    const bin=n<4?n:n<8?4:n<16?5:n<32?6:7
    stats.bins[bin]++
    if(n===0)return
    stats.pixels++
    stats.fragments+=n
    if(n>1)stats.overlap++
    stats.peak=Math.max(stats.peak,n)
    if(n===2048)stats.saturated++
    const box=stats.bounds
    box[0]=Math.min(box[0],x);box[1]=Math.min(box[1],y)
    box[2]=Math.max(box[2],x+1);box[3]=Math.max(box[3],y+1)
  }
  // Additive unit counts remain exact through 2048 in a binary16 plane.
  function read(v,offset){
    const bits=v.getUint16(offset,true)
    if(!bits)return 0
    if(bits>0x6800)throw Error('Coverage count outside binary16 range')
    const n=(1024+(bits&1023))*2**((bits>>>10)-25)
    if(!Number.isInteger(n))throw Error('Non-integer coverage')
    return n
  }
  globalThis.__drawCoverage=async(r,report,frame,tick,{plugin,pass},image)=>{
    const ext=report.extensions,meter=ext?.coverage
    const owner=ext?.packages?.find(p=>p.id===plugin)
    if(!meter||meter.plugin!==plugin||meter.pass!==pass||meter.frame!==frame||
       ext.frame!==frame||ext.tick!==tick||meter.format!=='rg16float'||meter.saturation!==2048||
       !owner?.passes.some(s=>s.name==='plugin.'+plugin+'.'+pass&&s.order===meter.order&&s.executed))
      throw Error('The selected draw has no measurement on this frame')
    const [width,height]=meter.size
    if(width!==report.internal[0]||height!==report.internal[1]||width*height>8388608||width<1||height<1)
      throw Error('Mismatched draw measurement size')
    // Submit every copy before the first await. An active player can
    // present another frame and release the measurement during readback.
    const stride=Math.ceil(width*4/256)*256
    const band=Math.max(1,Math.floor(2097152/stride))
    const tasks=[]
    for(let top=0;top<height;top+=band){
      const rows=Math.min(band,height-top)
      tasks.push((async()=>{
        const raw=await r.extensionData(plugin,'@coverage',0,top,width,rows)
        if(raw.byteLength!==rows*width*4)throw Error('Coverage readback length')
        return {top,rows,raw}
      })())
    }
    const strips=await Promise.all(tasks)
    const all=histogram(),contributing=histogram()
    const canvas=image?new OffscreenCanvas(width,height):null
    const ctx=canvas?.getContext('2d',{alpha:false}),img=ctx?.createImageData(width,height),rgba=img?.data
    for(const {top,rows,raw} of strips){
      const v=new DataView(raw.buffer,raw.byteOffset,raw.byteLength)
      for(let j=0;j<width*rows;j++){
        const a=read(v,4*j),b=read(v,4*j+2)
        if(b>a)throw Error('Coverage mismatch')
        const x=j%width,y=top+Math.floor(j/width)
        add(all,a,x,y);add(contributing,b,x,y)
        if(rgba){
          const offset=(top*width+j)*4
          // Empty, single, overlapping and zero-weight fragments.
          rgba[offset]=b>1?Math.min(255,125+b*26):b?19:a?110:0
          rgba[offset+1]=b>1?Math.max(15,224-b*13):b?156:a?32:0
          rgba[offset+2]=b>1?32:b?211:a?169:0
          rgba[offset+3]=255
        }
      }
    }
    for(const stats of [all,contributing]){
      stats.mean=stats.pixels?stats.fragments/stats.pixels:null
      stats.fraction=stats.pixels/(width*height)
      stats.lowerBound=stats.saturated>0
      if(!stats.pixels)stats.bounds=null
    }
    const result={...meter,tick,kind:'post-depth-discard',depthPassed:all,
      positiveWeight:contributing,histogramStarts:[0,1,2,3,4,8,16,32]}
    if(image){
      ctx.putImageData(img,0,0)
      const blob=await canvas.convertToBlob({type:'image/png'})
      if(blob.size>image)result.imageUnavailable='Coverage image exceeds the diagnostic budget'
      else{
        const bytes=new Uint8Array(await blob.arrayBuffer())
        let binary=''
        for(let i=0;i<bytes.length;i+=8192)binary+=String.fromCharCode(...bytes.subarray(i,i+8192))
        result.png=btoa(binary)
      }
    }
    return result
  }
}
