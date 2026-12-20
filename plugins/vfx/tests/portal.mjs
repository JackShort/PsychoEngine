// Exercise a sealed game with one continuing guest. Each comparison starts
// from the same committed checkpoint, sends only input and waits 60 ticks.
import {fixture} from '../../../tests/runtime/harness.mjs'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {resolve,join} from 'node:path'
import {createHash} from 'node:crypto'
import {createRequire} from 'node:module'
import assert from 'node:assert/strict'
const [file,mode='standard']=process.argv.slice(2)
const folder=resolve(file),out=join(folder,'views-'+mode)
await mkdir(out,{recursive:true})
const json=async name=>JSON.parse(await readFile(join(folder,name+'.json')))
const [auth,commits,ledger,source]=await Promise.all(['author','commits','recording','source'].map(json))
const compact=mode==='compact',width=compact?640:960,height=compact?360:540
const client='app-'+auth.build
const proof={version:1,build:auth.build,revision:auth.revision,package:auth.release,effect:source.digest,
  quality:mode,width,height,stepHz:60,seed:ledger.seed,shots:[],checkpoints:[]}
const layers=['sprite','mesh','ribbon','decal','light','distortion']
const shots=[
  ['narrow','Radius 0.64 m',{narrow:1}],['open','Radius 1.00 m',{}],['wide','Radius 1.27 m',{wide:1}],
  ['amber','Amber tint',{warm:1}],['combined','Amber at 1.27 m',{wide:1,warm:1}],
  ['off','All layers hidden',{empty:1}],
  ...layers.map(name=>[name,name.charAt(0).toUpperCase()+name.slice(1)+' only',{['only'+name]:1}])
]
const pictures=[]
await fixture(async page=>{
  proof.browser=page.context().browser().version()
  proof.device=await page.evaluate(async seed=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    g.reset(seed,0)
    globalThis.advance=t=>{
      while(g.tick()<t){
        const before=g.tick()
        g.advance(Math.min(8,t-before))
        if(g.tick()===before)throw Error('Simulation stopped before '+t+' at '+before)
      }
      return {tick:g.tick(),digest:g.digest()}
    }
    globalThis.enter=(t,input)=>{
      g.command(JSON.stringify({action:'input',id:'vfx-input-'+t,tick:t,seat:0,input}))
    }
    globalThis.sample=async()=>{
      const camera={eye:[0,.28,3.88],target:[0,-.06,0],fov:48,alpha:1,jitter:false,
                    seconds:g.tick()/60,exposure:1,cut:true,clearGi:true}
      await draw(camera)
      const b=await r.extensionData('vfx','counters',0,0,96*4,1)
      const counters=[...new Uint32Array(b.buffer,b.byteOffset,96)]
      const report=JSON.parse(r.report())
      let mask=0
      const numbers=[]
      const stats=[]
      const live=counters[2]
      for(let i=0;i<live;i+=128){
        const n=Math.min(128,live-i)
        const data=await r.extensionData('vfx','particles',i*64,0,n*64,1)
        const words=new Uint32Array(data.buffer,data.byteOffset,n*16)
        const v=new Float32Array(data.buffer,data.byteOffset,n*16)
        for(let p=0;p<n*16;p+=16){
          const flags=words[p+14],emitter=(flags>>>16)&255
          const radius=Math.hypot(v[p],v[p+1])
          const row=stats[emitter]??={count:0,visible:0,radii:[],red:0,green:0,blue:0}
          row.count++
          numbers.push(words[p+15])
          if(v[p+11]<=0||v[p+12]<=0||v[p+13]<=0)continue
          mask|=flags&63
          row.visible++
          row.radii.push(radius)
          row.red+=v[p+8]
          row.green+=v[p+9]
          row.blue+=v[p+10]
        }
      }
      for(const row of stats){
        const n=row.visible||1
        row.radius=row.radii.reduce((sum,v)=>sum+v,0)/n
        row.color=[row.red/n,row.green/n,row.blue/n]
        delete row.radii
      }
      return {camera,cameraTick:g.tick(),digest:g.digest(),frame:r.frame_number(),
              counters,extensions:report.extensions,mask,numbers,stats}
    }
    return JSON.parse(r.report()).device
  },ledger.seed)
  for(const rec of commits){
    if(rec.tick>121)break
    const checkpoint=await page.evaluate(t=>advance(t),rec.tick)
    assert.equal(checkpoint.digest,rec.digest,'Wasm and native at tick '+rec.tick)
    proof.checkpoints.push(checkpoint)
  }
  await page.evaluate(()=>{globalThis.snapshot=g.save()})
  const native=commits.find(row=>row.tick===181)
  for(const [id,label,input] of shots){
    const sample=await page.evaluate(input=>{
      g.restore(snapshot)
      if(Object.keys(input).length)enter(122,input)
      advance(181)
      return sample()
    },input)
    const expected=id==='off'?0:layers.includes(id)?1<<layers.indexOf(id):63
    const png=await page.screenshot({path:join(out,id+'.png')})
    const result={...sample,id,label,input,sha256:createHash('sha256').update(png).digest('hex')}
    proof.shots.push(result)
    pictures.push(png)
    console.log(mode,id,sample.mask,sample.counters.slice(0,8),sample.stats[0])
    assert.equal(sample.mask,expected,'renderer mask '+id)
    assert.equal(sample.frame,sample.counters[1])
    assert.equal(sample.cameraTick,sample.counters[0])
    assert.equal(sample.cameraTick,181)
    assert.equal(new Set(sample.numbers).size,sample.counters[2])
    assert.deepEqual(sample.numbers,proof.shots[0].numbers,'birth identity changed in '+id)
    assert.equal(sample.counters[15],0)
    if(id==='open'){
      assert.equal(sample.digest,native.digest,'native and browser after 181 ticks')
      assert.equal(64*sample.counters[2],native.extension.channels.particles.used)
    }
    if(id==='off')assert.equal(sample.counters[3],0)
    else assert.ok(sample.counters[3]>0)
    await writeFile(join(out,'progress.json'),JSON.stringify(proof))
  }
  const find=id=>proof.shots.find(x=>x.id===id)
  const ring=id=>find(id).stats[0]
  assert.ok(Math.abs(ring('open').radius-1.04)<.015)
  assert.ok(Math.abs(ring('narrow').radius/ring('open').radius-.64)<.01)
  assert.ok(Math.abs(ring('wide').radius/ring('open').radius-1.27)<.01)
  assert.ok(ring('amber').color[0]>1.8 && ring('amber').color[2]<.06)
  assert.ok(ring('open').color[2]>1.53 && ring('open').color[0]<.15)
  // Re-enable all layers after masking them without replacing the world.
  const after=await page.evaluate(async()=>{
    enter(182,{empty:1})
    advance(184)
    const off=await sample()
    enter(185,{})
    advance(187)
    return {off,on:await sample()}
  })
  assert.equal(after.off.mask,0)
  assert.equal(after.on.mask,63)
  proof.recovery=after
  // Pixel evidence from an empty render with the same birth schedule.
  // This reports changed display pixels, including grading, never overdraw.
  const require=createRequire(import.meta.url)
  const {PNG}=require(process.env.NODE_LIB?join(process.env.NODE_LIB,'pngjs'):'pngjs')
  const control=PNG.sync.read(pictures[shots.findIndex(([id])=>id==='off')]).data
  for(let i=0;i<pictures.length;i++){
    const row=proof.shots[i]
    const pixels=PNG.sync.read(pictures[i]).data
    const runs=[]
    let changed=0,maxDelta=0,signal=0
    for(let y=0;y<height;y++){
      const spans=[]
      let open=-1
      for(let x=0;x<width;x++){
        const j=(y*width+x)*4
        const delta=Math.max(...[0,1,2].map(k=>Math.abs(control[j+k]-pixels[j+k])))
        maxDelta=Math.max(maxDelta,delta)
        if(delta>=8){
          changed++
          signal+=delta
          if(open<0)open=x
        }else if(open>=0){spans.push(open,x-open);open=-1}
      }
      if(open>=0)spans.push(open,width-open)
      if(spans.length)runs.push([y,...spans])
    }
    row.display={changed,maxDelta,signal,threshold:8,against:'off'}
    if(row.id==='off')assert.equal(changed,0)
    else assert.ok(changed>0,'no visible change for '+row.id)
    await writeFile(join(out,row.id+'-mask.json'),
      JSON.stringify({width,height,encoding:'each row [y,x0,length0,x1,length1,...]',runs}))
  }
  assert.ok(find('wide').display.changed>find('narrow').display.changed*1.5)
  const sourceFrames=proof.shots.map((row,i)=>({
    src:pictures[i].toString('base64'),label:row.label,changed:row.display.changed}))
  const sheet=await page.evaluate(async({frames,width,height,build,quality})=>{
    const canvas=document.createElement('canvas')
    const ctx=canvas.getContext('2d'),w=512,h=288,pad=36,top=122,gap=16,row=h+58
    canvas.width=pad*2+w*3+gap*2
    canvas.height=top+row*4+44
    ctx.fillStyle='#10111b'
    ctx.fillRect(0,0,canvas.width,canvas.height)
    function label(text,x,y,style='500 17px monospace',color='#b8c0de'){
      ctx.font=style
      ctx.fillStyle=color
      ctx.fillText(text,x,y)
    }
    label('Through the Iris',pad,62,'600 41px sans-serif','#edebfa')
    label('OUTERENGINE VFX     /     '+quality.toUpperCase()+'    '+width+' × '+height+
          '     /     '+build,568,56)
    label('PORTAL    •    TICK 181    •    ONE CHECKPOINT    •    LIVE PARAMETER AND LAYER CHANGES',pad,99,
          '500 17px monospace','#83d6ef')
    for(const [i,frame] of frames.entries()){
      const image=new Image()
      image.src='data:image/png;base64,'+frame.src
      await image.decode()
      const x=pad+i%3*(w+gap),y=top+Math.floor(i/3)*row
      ctx.drawImage(image,x,y,w,h)
      label(frame.label,x,y+h+29,'600 19px sans-serif','#f7f3ff')
      label(frame.changed.toLocaleString('en-US')+' px changed',x+312,y+h+29)
    }
    label('Compared with all layers hidden at the same camera. A pixel counts when an RGB channel changes by at least 8 of 255.',
          pad,canvas.height-22,'500 16px monospace')
    return canvas.toDataURL().split(',')[1]
  },{frames:sourceFrames,width,height,build:auth.build,quality:mode})
  await writeFile(join(out,'sheet.png'),Buffer.from(sheet,'base64'))
  console.log('Verified 12 portal views and live recovery in',out)
  await writeFile(join(out,'proof.json'),JSON.stringify(proof,null,2))
},{root:auth.export,client,content:client,width,height,compact})
