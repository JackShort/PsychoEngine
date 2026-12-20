// Isolated project controls and paired primary lights, using the public
// distribution's real WebGPU readbacks. Do not edit cloud buffers here.
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
const root=resolve(process.argv[2]), sha=bytes=>createHash('sha256').update(bytes).digest('hex')
const record=JSON.parse(await readFile(resolve(root,'bank.json')))
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const client='app-'+record.build
const pose=(eye,target,fov=60)=>({eye,target,fov})
const path={
  below:pose([5,18,142],[-.5,56,45]),
  climb:pose([1,44,90],[-2,58,-30]),
  inside:pose([-5,60,4.72],[-1,58,-45]),
  high:pose([-7,93,-36],[-1,35,-49]),
  above:pose([-19,146,-78],[2,38,0],64),
  exit:pose([12,95,-101],[0,91,-160]),
  shadow:pose([123,68,42],[123,0,-14],72),
  edit:pose([39,53,114],[6,47,-27],60)
}
const day=[-.87,.43,.05],night=[.33,-.74,-.52]
async function setup(compact){
  await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
  g.reset(world.game.seed,0)
  const read=(name,x,y,w,h=1)=>r.extensionData('atmosphere',name,x,y,w,h)
  const buffer=async (name,x,n)=>Array.from(new Float32Array((await read(name,x,0,n)).buffer))
  async function scan(name){
    const w=compact?192:384,h=compact?108:216
    const totals=Array.from({length:4},()=>({min:Infinity,max:-Infinity,sum:0,squares:0}))
    let n=0,far=0,veiled=0,clear=0,full=0
    for(let j=0;j<8;j++){
       const block=await read(name,0,Math.floor((j+.5)*h/8)-1,w,2)
       const a=new Float16Array(block.buffer,block.byteOffset,block.byteLength/2)
       for(let i=0;i<a.length;i+=4){
          for(let c=0;c<4;c++){
             const x=a[i+c],t=totals[c]
             if(!Number.isFinite(x))throw Error(name+' non-finite')
             t.sum+=x;t.squares+=x*x;t.min=Math.min(t.min,x);t.max=Math.max(t.max,x)
          }
          if(name==='stormMetrics'){
            if(a[i+3]>43&&a[i+3]<59000){
              far++
              if(a[i+1]<.45)veiled++
            }
            if(a[i+1]>.98)clear++
            if(a[i+1]<.1)full++
          }
          n++
       }
    }
    const vals=totals.map(t=>({min:t.min,max:t.max,mean:t.sum/n,
      sd:Math.sqrt(Math.max(0,t.squares/n-(t.sum/n)**2))}))
    if(name==='stormRadiance')return {r:vals[0],g:vals[1],b:vals[2]}
    return {n,far,veiled,clear,full,depth:vals[0],through:vals[1],shadow:vals[2],distance:vals[3]}
  }
  window.study=async({tick,camera,sun})=>{
     if(g.tick()<tick)g.advance(tick-g.tick())
     const digest=g.digest(), cam={...camera,sun,strength:3.76,jitter:false,alpha:1,seconds:tick/60}
     await draw({...cam,cut:true,clearGi:true})
     const first=await buffer('stormCache',0,80)
     await draw(cam,2)
     const stable=await buffer('stormCache',0,80)
     const report=JSON.parse(r.report())
     const metrics=await scan('stormMetrics'),color=await scan('stormRadiance')
     const bank=await buffer('storm',132*16,6*16)
     const graph=JSON.parse(r.frame_graph())
     if(g.digest()!==digest||graph.tick!==tick||report.frame!==graph.frame)throw Error('stale state or frame')
     return {tick,frame:graph.frame,digest,camera,sun,optics:report.atmosphere.optics,
       bank,color,metrics,cache:first,stable:stable.slice(16,20)}
  }
  return {device:JSON.parse(r.report()).device,browser:navigator.userAgent}
}
function verify(s){
 const near=(a,b)=>assert.ok(Math.abs(a-b)<=.0001,JSON.stringify({a,b}))
 for(const view of Object.keys(path)){
   const a=s['day-'+view],b=s['moon-'+view]
   assert.equal(a.optics.primary,'sun')
   assert.equal(b.optics.primary,'moon')
   for(const metric of ['depth','through']){
      for(const stat of ['min','max','mean','sd'])near(a.metrics[metric][stat],b.metrics[metric][stat])
   }
   for(const sample of [a,b]){
     const m=sample.metrics
     assert(m.through.min>=0&&m.through.max<=1)
     assert(m.depth.min>=0&&m.shadow.min>=0&&m.shadow.max<=1)
     assert.equal(sample.cache[18],Number(sample===s['day-below']))
     if(view==='exit')assert.equal(m.clear,m.n)
     if(view==='shadow')assert(m.shadow.max>.3)
     if(view==='inside'){
       assert(m.depth.sd>.25&&m.veiled>m.far*.4&&m.far>100)
       assert(m.through.mean<.55)
     }
     if(view==='below'||view==='above')assert(m.depth.max>.3)
   }
 }
 const a=s['day-inside'],b=s['moon-inside']
 assert(a.color.r.mean>b.color.r.mean*2)
 assert(b.color.b.mean>b.color.r.mean*1.2)
 assert.deepEqual(s['return-cut'].metrics,a.metrics)
 assert.deepEqual(s['return-cut'].color,a.color)
 assert.equal(s['return-cut'].png,a.png)
 for(const view of Object.values(s))assert.deepEqual(view.stable.slice(-2),[0,0])
 for(const key of ['move','home'])assert.deepEqual(s[key].cache.slice(-2),[0,0])
 for(const key of ['erode','restore','deform','drift','freeze'])assert.deepEqual(s[key].cache.slice(-2),[1,1])
 near(s.before.bank[4],0); near(s.move.bank[4],89)
 near(s.move.bank[13],.42);near(s.erode.bank[13],.83)
 assert(s.erode.metrics.depth.mean<s.move.metrics.depth.mean*.7)
 assert(Math.abs(s.before.metrics.depth.mean-s.move.metrics.depth.mean)>.01)
 for(const [x,y] of [['restore','move'],['freeze','move'],['home','before']]){
    near(s[x].metrics.depth.mean,s[y].metrics.depth.mean)
    near(s[x].metrics.shadow.mean,s[y].metrics.shadow.mean)
 }
}
for(const compact of process.env.QUICK?[false]:[false,true]){
 const quality=compact?'compact':'standard'
 const dest=resolve(root,quality),samples={}
 if(process.env.REUSE_STANDARD&&!compact){
    const previous=JSON.parse(await readFile(resolve(dest,'study.json')))
    assert.equal(previous.build,record.build)
    verify(previous.samples)
    continue
 }
 await mkdir(dest,{recursive:true})
 await fixture(async page=>{
   const machine=await page.evaluate(setup,compact)
   async function shot(tick,key,camera,sun=day){
      const row=await page.evaluate(args=>study(args),{tick,camera,sun})
      assert.equal(row.digest,record.observations.find(x=>x.tick===tick).digest)
      row.png=sha(await page.screenshot({path:resolve(dest,key+'.png')}))
      samples[key]=row
      const f=x=>x.toFixed(4)
      console.log(quality,key,row.optics.primary,row.cache.slice(-2).join('/'),
        f(row.metrics.depth.mean),f(row.metrics.through.mean),f(row.metrics.shadow.max),
        row.metrics.far,row.metrics.veiled,f(row.color.r.mean),f(row.color.b.mean))
   }
   for(const [label,sun] of [['day',day],['moon',night]])
     for(const [key,camera] of Object.entries(path))await shot(2,label+'-'+key,camera,sun)
   await shot(2,'return-cut',path.inside)
   for(const [tick,key] of [[2,'before'],[4,'move'],[6,'erode'],[8,'restore'],[10,'deform'],
                            [11,'drift'],[12,'freeze'],[14,'home']])
      await shot(tick,key,path.edit)
   await writeFile(resolve(dest,'study.json'),JSON.stringify({machine,quality,build:record.build,samples},null,2))
   verify(samples)
 },{root:record.root,client,content:client,width:compact?768:1280,height:compact?432:720,compact})
}
