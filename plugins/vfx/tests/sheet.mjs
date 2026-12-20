// Inspect real WebGPU storage and match committed states, including
// repeated views, nonuniform presentation intervals, restore, and drain.
import {fixture} from '../../../tests/runtime/harness.mjs'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {resolve,join} from 'node:path'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
const [file,mode='standard',tag='views']=process.argv.slice(2)
const folder=resolve(file),out=join(folder,tag+'-'+mode)
await mkdir(out,{recursive:true})
const json=async name=>JSON.parse(await readFile(join(folder,name+'.json')))
const [auth,commits,ledger,source]=await Promise.all(['author','commits','recording','source'].map(json))
const cap=source.rows[0].value.emitters[1].capacity
const compact=mode==='compact', width=compact?640:960,height=compact?360:540
const client='app-'+auth.build
const proof={version:1,build:auth.build,revision:auth.revision,package:auth.release,effect:auth.source.effect,
  capacity:cap,quality:mode,width,height,stepHz:60,prerollTicks:1,seed:ledger.seed,shots:[],checkpoints:[]}
const pictures=[]
await fixture(async page=>{
 proof.device=await page.evaluate(async()=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    globalThis.moveToTick=t=>{
       while(g.tick()<t) {
           const before=g.tick()
           g.advance(Math.min(t-before,8))
           if(g.tick()===before)throw Error('Simulation stopped at '+before)
       }
       return {tick:g.tick(),digest:g.digest()}
    }
    globalThis.command=(tick,input)=>g.command(JSON.stringify({action:'input',id:'switch-'+tick,seat:0,tick,input}))
    globalThis.viewAt=async(d,seconds,reset=true)=>{
        const camera={eye:[0,1.55,d],target:[0,1.5,0],fov:56,alpha:1,jitter:false,
             seconds,exposure:1,cut:reset,clearGi:reset}
        const start=performance.now()
        await draw(camera)
        const b=await r.extensionData('vfx','counters',0,0,96,1)
        const counters=[...new Uint32Array(b.buffer,b.byteOffset,24)]
        const report=JSON.parse(r.report())
        return {camera,counters,tick:g.tick(),frame:r.frame_number(),digest:g.digest(),size:report.internal,
            wallMs:performance.now()-start,extensions:report.extensions}
    }
    return JSON.parse(r.report()).device
 })
 proof.browser=page.context().browser().version()
 for(const flow of [.5,2]){
    await page.evaluate(({flow,seed})=>{g.reset(seed,0);if(flow!==2)command(1,{low:1})},{flow,seed:ledger.seed})
    for(const tick of [1,2,16,61,181,241,242]){
        const state=await page.evaluate(t=>moveToTick(t),tick)
        if(flow===2){
            const expected=commits.find(x=>x.tick===tick)
            assert.equal(state.digest,expected.digest,'native vs Wasm at '+tick)
            proof.checkpoints.push(state)
        }
        if(![16,61,181,241].includes(tick))continue
        const t=(tick-1)/60
        if(tick===181)await page.evaluate(()=>{globalThis.snapshot=g.save()})
        for(const d of tick===241?[3]:[3,12,40]){
            const name='flow-'+flow+'-at-'+String(tick-1).padStart(3,'0')+'-d'+d
            const result=await page.evaluate(([d,t])=>viewAt(d,t),[d,t])
            const [stamp,frame,live,candidates,centers,pass]=result.counters
            const path=join(out,name+'.png')
            const bytes=await page.screenshot({path})
            console.log(name,{stamp,frame,live,candidates,centers,pass})
            assert.equal(stamp,tick)
            assert.equal(frame,result.frame)
            assert.equal(result.digest,state.digest)
            assert.equal(result.counters[16]+result.counters[20],live)
            if(flow===2)assert.equal(live*64,commits.find(x=>x.tick===tick).extension.channels.particles.used)
            if(tick===241&&flow===2)assert.equal(result.counters[20],Math.min(cap,288))
            assert.ok(candidates>=centers&&centers>=pass&&pass>0)
            const row={flow,seconds:t,distanceM:d,file:name+'.png',sha256:createHash('sha256').update(bytes).digest('hex'),...result}
            if(tick===241){
                if(flow===2)proof.full=row
            }else{
                proof.shots.push(row)
                pictures.push({src:bytes.toString("base64"),live,flow,t,d})
            }
        }
    }
    const restore=await page.evaluate(async()=>{g.restore(snapshot);return viewAt(3,3)})
    const match=proof.shots.find(r=>r.flow===flow&&r.seconds===3&&r.distanceM===3)
    assert.deepEqual(restore.counters.slice(2),match.counters.slice(2))
    assert.equal(restore.digest,match.digest)
    const drained=await page.evaluate(async()=>{
       command(182,{close:1});moveToTick(300)
       return viewAt(3,299/60)
    })
    assert.equal(drained.counters[2],0)
    const restart=await page.evaluate(async()=>{
        command(301,{});moveToTick(481)
        return viewAt(3,8)
    })
    assert.equal(restart.counters[20],Math.min(288,cap))
    proof['restore-'+flow]={restore,drained,restart}
 }
 assert.equal(proof.shots.length,18)
 const png=await page.evaluate(async({pictures,cap,mode,build})=>{
    const canvas=document.createElement('canvas'),ctx=canvas.getContext('2d')
    const pad=36,w=560,h=315,gap=14,top=130,row=h+52
    canvas.width=pad*2+w*3+gap*2
    canvas.height=top+row*6+36
    ctx.fillStyle='#0d171e';ctx.fillRect(0,0,canvas.width,canvas.height)
    function label(s,x,y,font="500 18px monospace",color="#bdd0d8"){
        ctx.font=font;ctx.fillStyle=color;ctx.fillText(s,x,y)
    }
    label("Falls",pad,60,"bold 46px sans-serif","#f7fafc")
    label("SPRAY CAPACITY  "+cap+"     /     "+mode.toUpperCase()+"     /     "+build,pad+180,56)
    for(const [i,d] of [3,12,40].entries())label(d+" m",pad+(w+gap)*i,111,"bold 21px sans-serif","#8ae2cf")
    for(const [i,p] of pictures.entries()){
       const img=new Image()
       img.src="data:image/png;base64,"+p.src
       await img.decode()
       const x=pad+i%3*(w+gap),y=top+Math.floor(i/3)*row
       ctx.drawImage(img,x,y,w,h)
       label(p.t.toFixed(2)+" s",x,y+h+26,"bold 18px monospace","#fbfbfd")
       label("flow "+p.flow.toFixed(1)+"     "+p.live+" live",x+132,y+h+26)
    }
    label("OUTERENGINE   /   VFX     •     60 Hz fixed step     •     WebGPU readback     •     exposure 1",pad,canvas.height-20,"16px monospace")
    return canvas.toDataURL().split(",")[1]
 },{pictures,cap,mode,build:auth.build})
 await writeFile(join(out,"sheet.png"),Buffer.from(png,'base64'))
 await writeFile(join(out,"proof.json"),JSON.stringify(proof,null,2))
 console.log('18 views and replay verified',out)
},{root:auth.export,client,content:client,width,height,compact})
