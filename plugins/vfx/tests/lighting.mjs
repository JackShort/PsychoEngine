// Use a committed waterfall. Change only diagnostic camera light inputs.
// No object reaches into the package or rewrites its shader.
import {fixture} from '../../../tests/runtime/harness.mjs'
import {strict as check} from 'node:assert'
import {createHash} from 'node:crypto'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {resolve,join} from 'node:path'

const [dir,destination]=process.argv.slice(2)
const source=resolve(dir), output=resolve(destination)
const data=async name=>JSON.parse(await readFile(join(source,name+'.json')))
const [auth,ledger,commits]=await Promise.all(['author','recording','commits'].map(data))
const root=auth.export, client='app-'+auth.build
const player=createHash('sha256').update(await readFile(join(root,client,'player_bg.wasm'))).digest('hex')
const proof={build:auth.build,release:auth.release,player,profiles:{}}
for(const compact of [false,true]){
  const profile=compact?'compact':'standard', width=compact?512:800, height=compact?288:450
  const folder=join(output,profile)
  await mkdir(folder,{recursive:true})
  const tick=181, digest=commits.find(c=>c.tick===tick).digest
  const records=proof.profiles[profile]={}
  await fixture(async(page,errors)=>{
    await page.evaluate(async({seed,tick,digest})=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      g.reset(seed,0)
      while(g.tick()<tick){
        const start=g.tick()
        g.advance(Math.min(tick-start,8))
        if(g.tick()===start)throw Error('stopped before tick '+tick)
      }
      if(g.digest()!==digest)throw Error('waterfall diverged before capture')
      const refs={}
      // A 1.42 m radius lamp at y=1.55,z=1 lies clear of the floor,
      // distant wall, lip and right-hand rock. The focal volume contains
      // water. Use paired dark frames under each identical occlusion setup.
      globalThis.measure=async({tag,tint,blocker,baseline})=>{
        const lamp={pos_radius:[0,1.55,1,1.42],color_watts:[...tint,28]}
        const box={min:[-1,.28,.70,0],max:[1,2.8,.78,0],albedo:[.3,.3,.3,0]}
        const camera={eye:[0,1.55,3],target:[0,1.5,0],fov:56,alpha:1,scale:1,
          seconds:tick/60,exposure:1,jitter:false,effects:false,cut:true,clearGi:true,
          lights:[lamp],boxes:blocker?[box]:[]}
        await draw(camera,5)
        if(g.tick()!==tick||g.digest()!==digest)throw Error('a presentation mutated the effect')
        const report=JSON.parse(r.report())
        const shot=await r.diagnosticHistory(g)
        const pixels=new Float16Array(shot.input.buffer,shot.input.byteOffset,shot.input.byteLength/2)
        const fg=JSON.parse(r.frame_graph())
        const passes=fg.stages.filter(p=>/^plugin\.vfx\.(veil|sprite|glow|mesh)$/.test(p.name))
        const h=report.internal[1], w=report.internal[0]
        if(w*h*4!==pixels.length)throw Error('unexpected attachment extent '+JSON.stringify(report.internal))
        const change=[0,0,0],outside=[0,0,0]
        const ref=refs[baseline]
        if(!ref&&baseline)throw Error('missing baseline')
        if(!baseline)refs[tag]=pixels.slice()
        let count=0,changed=0,peak=0
        if(ref)for(let y=0;y<h;y++)for(let x=0;x<w;x++){
          const i=4*(y*w+x)
          const inWater=x>=w*.35&&x<w*.65&&y>=h*.3&&y<h*.7
          const side=x<w*.06||x>=w*.94
          if(!inWater&&!side)continue
          const bins=inWater?change:outside
          let d=0
          for(let j=0;j<3;j++){
            const delta=pixels[i+j]-ref[i+j]
            if(!Number.isFinite(delta))throw Error('non-finite pixel')
            bins[j]+=Math.abs(delta)
            d=Math.max(d,Math.abs(delta))
          }
          if(inWater){
            count++
            peak=Math.max(d,peak)
            if(d>.005)changed++
          }
        }
        return {tick,digest,frame:r.frame_number(),camera,internal:[w,h],
          area:count,changed,peak,change,outside,passes:passes.map(p=>p.name),
          lighting:report.extensions.lighting}
      }
    },{seed:ledger.seed,tick,digest})
    const dark=[0,0,0],warm=[1,.09,.013],cool=[.012,.18,1]
    async function view(tag,tint,blocker=false,baseline=null){
      const observed=await page.evaluate(o=>measure(o),{tag,tint,blocker,baseline})
      const png=await page.screenshot({path:join(folder,tag+'.png')})
      records[tag]={...observed,sha256:createHash('sha256').update(png).digest('hex')}
      console.log(profile,tag,observed.changed,observed.change,observed.outside)
    }
    await view('idle',dark)
    await view('amber',warm,false,'idle')
    await view('blue',cool,false,'idle')
    await view('screen',dark,true)
    await view('occluded',warm,true,'screen')
    await view('restored',warm,false,'idle')
    check.deepEqual(errors,[])
  },{root,client,content:client,width,height,compact})
  await writeFile(join(output,'lighting.json'),JSON.stringify(proof,null,2)+'\n')
  const {amber,blue,occluded,restored}=records
  for(const v of [amber,blue,occluded,restored]){
    check(v.passes.includes('plugin.vfx.sprite')&&v.passes.includes('plugin.vfx.veil'))
    check.equal(v.lighting.localSources,1)
    check.equal(v.lighting.bytes,1200)
  }
  check(amber.changed>amber.area*.05&&blue.changed>blue.area*.05)
  check(amber.change[0]>2*amber.change[2]&&blue.change[2]>2*blue.change[0])
  check(occluded.change[0]<amber.change[0]*.05)
  check(amber.outside[0]<.001*amber.change[0])
  check.deepEqual(amber.change,restored.change)
  check.equal(amber.sha256,restored.sha256)
}
console.log('VFX local light transport passed',auth.build,auth.release)
