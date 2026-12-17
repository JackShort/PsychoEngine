// Timestamp readings may arrive several frames after submission. Join by
// sample frame number, discard warm-up, and disclose incomplete coverage.
export async function measure(page,end,budget=48){
 const data=await page.evaluate(async({end,budget})=>{
    const warm=15,tail=10,start=Math.max(1,end-budget-warm)
    g.seek(start)
    const times={},passes={},rows=[]
    const sample=()=>{
       const times0=r.timings()
       if(times0.length%12)throw Error('Unknown timestamp schema')
       for(let i=0;i<times0.length;i+=12)times[times0[i]]=times0[i+1]
       const package0=JSON.parse(r.report()).extensions.packages.find(p=>p.id==='fluids')
       for(const p of package0.passes){
         const t=p.timing
         if(t?.unit==='ms'&&t.gpu>=0)(passes[t.frame]??={})[p.name]=t.gpu
       }
    }
    r.timings()
    const cam=JSON.parse(g.game_camera(1))
    for(let i=-warm;i<budget+tail;i++){
      await new Promise(requestAnimationFrame)
      const start=performance.now()
      g.advance(1)
      const mid=performance.now(),tick=g.tick()
      if(!r.draw(g,JSON.stringify({...cam,alpha:1,seconds:tick/60,cut:i===-warm,
             clearGi:i===-warm,scale:1,jitter:false})))throw Error('No frame at tick '+tick)
      const finish=performance.now()
      sample()
      if(i>=0&&i<budget)rows.push({tick,frame:r.frame_number(),simulation:mid-start,
            submit:finish-mid,wall:finish-start,memory:JSON.parse(r.report()).memoryEstimate})
    }
    for(const row of rows){
       row.gpu=times[row.frame]??null
       row.passes=passes[row.frame]??{}
    }
    return {rows,start,warm,tail,wasmBytes:wasm.memory.buffer.byteLength}
 },{end,budget})
 const stats=xs=>{
    const a=xs.filter(Number.isFinite).sort((x,y)=>x-y)
    const q=f=>a[Math.ceil(f*a.length)-1]
    return a.length?{count:a.length,p50:q(.5),p95:q(.95),p99:q(.99),max:q(1)}:
      {count:0,unavailable:'No matching timestamp'}
 }
 const fields=['gpu','simulation','submit','wall']
 data.summaryMs=Object.fromEntries(fields.map(k=>[k,stats(data.rows.map(row=>row[k]))]))
 const ids=new Set(data.rows.flatMap(x=>Object.keys(x.passes)))
 data.passMs=Object.fromEntries([...ids].map(k=>[k,stats(data.rows.map(row=>row.passes[k]))]))
 data.maxBytes=Math.max(...data.rows.map(row=>row.memory))
 return data
}
