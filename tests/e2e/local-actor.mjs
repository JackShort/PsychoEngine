// A rigged actor over a cached local shadow. One mapped spot lights a post
// and the walker of the original walking controller, drawn with the
// built-in rig body. The post's depth stays in the static cache while the
// walker walks, and the walker is drawn over a restored copy each frame:
// its shadow must follow it without a trace where it stood, and the post's
// shadow must stay as it was. Readings are linear HDR from the diagnostic
// view, so indirect light does not enter them.
import {strict as check} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const [folder]=process.argv.slice(2)
const game=JSON.parse(await readFile(join(folder,'author.json')))
const content='app-'+game.build
const aspect=960/540
const round=v=>typeof v==='number'?+v.toFixed(4):v
const tidy=o=>JSON.parse(JSON.stringify(o,(k,v)=>round(v)))
const view={eye:[0,7,6],target:[0,0,0],fov:45}
// The spot stands at x = -4, 4 m up, so a walker 1.9 m tall at x0 shades
// the floor from x0 to about x0 + 0.9 m, and the 1.2 m post at (0, -1.6)
// from there to (1.7, -2.3), away from the spot. Each reading is beside its
// caster, never behind it: the walker's 0.55 m to its right, where it
// starts and 1.8 m further on.
const post=[.8,.04,-1.92],open=[.8,.04,-1.45]

const results={}
for(const compact of [false,true]){
  const profile=compact?'compact':'standard'
  await fixture(async(page,errors)=>{
    const run=await page.evaluate(async({view,aspect,post,open})=>{
      for(const p of meta.pages.slice(1))await load(p.id)
      const c={...view,jitter:false,effects:false,debug:1}
      const sub=(a,b)=>a.map((v,i)=>v-b[i]),dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
      const cross=(a,b)=>[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
      const unit=a=>a.map(v=>v/Math.hypot(...a))
      const dir=unit(sub(view.target,view.eye)),right=unit(cross(dir,[0,1,0])),up=cross(right,dir)
      const t=Math.tan(view.fov*Math.PI/360)
      const where=()=>JSON.parse(g.status()).walker.p[0]/100
      const shadows=()=>JSON.parse(r.report()).localShadows
      // Mean linear light of 3 x 3 pixels around where each point lands.
      const read=async points=>{
        const [w,h]=JSON.parse(r.report()).internal.slice(2)
        const px=await r.linearPixels(0,0,w,h)
        return points.map(p=>{
          const v=sub(p,view.eye),z=dot(v,dir)
          const u=.5+dot(v,right)/(2*z*t*aspect),q=.5-dot(v,up)/(2*z*t)
          let sum=0
          for(let dy=-1;dy<=1;dy++)for(let dx=-1;dx<=1;dx++){
            const x=Math.min(w-1,Math.max(0,Math.round(u*w-.5)+dx)),y=Math.min(h-1,Math.max(0,Math.round(q*h-.5)+dy))
            const i=3*(y*w+x);sum+=(px[i]+px[i+1]+px[i+2])/27
          }
          return sum
        })
      }
      // One tick and one frame at a time, so every frame of the walk is seen.
      const frames=[]
      const step=async n=>{for(let i=0;i<n;i++){
        g.advance(1)
        await draw({...c,seconds:g.tick()/60},1)
        const m=shadows(),a=m.assignments.find(a=>a.source==='key')
        frames.push({x:where(),updated:m.updated,composed:m.composed,state:a?.state,actors:a?.actors})
      }}
      await draw({...c,cut:true,clearGi:true},1)
      await step(40)
      const x0=where(),x1=x0+1.8
      const beside=x=>[x+.55,.04,0]
      const points=[beside(x0),beside(x1),post,open]
      const still={x:x0,light:await read(points)}
      g.command(JSON.stringify({id:'walk',action:'move',point:[Math.round(x1*100),0]}))
      const walkFrom=frames.length
      await step(90)
      const walked={x:where(),light:await read(points),report:shadows()}
      return {still,walked,frames,walkFrom}
    },{view,aspect,post,open})
    await page.screenshot({path:join(folder,'local-actor-'+profile+'.png')})
    const [first,second,shade,lit]=[0,1,2,3]
    const light={still:run.still.light,walked:run.walked.light}
    const walk=run.frames.slice(run.walkFrom)
    const row=results[profile]={
      walker:{still:run.still.x,walked:run.walked.x},
      // Floor light beside the walker where it stood and where it went,
      // and in and beside the post's shadow, before and after the walk.
      light:tidy(light),
      walk:{frames:walk.length,staticUpdates:walk.reduce((s,f)=>s+f.updated,0),
        compositions:walk.reduce((s,f)=>s+f.composed,0),states:[...new Set(walk.map(f=>f.state))]},
      key:run.walked.report.assignments.find(a=>a.source==='key'),
      staticCache:run.walked.report.staticCache,staticBytes:run.walked.report.staticBytes,
    }
    console.log(profile,'actor',tidy(row))
    check(Math.abs(run.walked.x-run.still.x-1.8)<.05,'The walker must walk: '+run.still.x+' to '+run.walked.x)
    // The walker overlaps the key's face in every frame, so the post's depth
    // is restored from the static cache and the walker drawn over it.
    check.equal(row.staticCache,true)
    check.deepEqual(row.walk.states,['composed'])
    check(walk.every(f=>f.actors&&f.composed===1),'Each frame must compose the walker over the static depth')
    check.equal(row.walk.staticUpdates,0,'The walker must not redraw static depth')
    // Its shadow follows it: dark beside it, light where it stood.
    check(light.still[first]<.35*light.walked[first],'The walker must shade the floor beside it: '+light.still[first]+' against '+light.walked[first])
    check(light.walked[second]<.35*light.still[second],'The shadow must follow the walker: '+light.walked[second]+' against '+light.still[second])
    // The post's shadow is the same before and after.
    check(light.still[shade]<.35*light.still[lit]&&light.walked[shade]<.35*light.walked[lit],'The post must stay shadowed')
    check(Math.abs(light.walked[shade]-light.still[shade])<=.05*light.still[lit],'The post shadow must not change as the walker passes')
    check(Math.abs(light.walked[lit]/light.still[lit]-1)<.02,'Open floor must keep its light')
    check.deepEqual(errors,[])
  },{root:game.export,client:content,content,width:960,height:540,compact})
}
await writeFile(join(folder,'local-actor.json'),JSON.stringify({build:game.build,results},null,2))
console.log('Local actor test passed',game.build)
