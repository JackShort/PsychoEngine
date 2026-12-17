// Run the portable export in the actual WebGPU client. The served root
// contains only the static export, with no policy, native guest or daemon.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {fixture} from './harness.mjs'

const out=path.resolve(process.argv[2])
const {build,samples}=JSON.parse(fs.readFileSync(path.join(out,'proof.json')))
assert(build,'Run tests/native_extensions.py without --skip-build')
const root=path.join(out,'project','dist','portable')
const app='app-'+build
await fixture(async page=>{
  const observed=await page.evaluate(async ticks=>{
    if(world.game.nativeExtensions)throw Error('Native metadata in web payload')
    if(!world.game.play.plugins['garden.shift'])throw Error('No portable query')
    const rows=[]
    const camera={eye:[4,3,6],target:[4,1.25,-1],fov:47,alpha:1,cut:true,jitter:false,audit:true}
    for(const n of ticks){
      g.advance(n-g.tick())
      await draw(camera,2)
      const status=JSON.parse(g.status())
      const actor=JSON.parse(r.report()).geometry.visuals.audit.find(v=>v.id==='marker')
      if(!actor||actor.status!=='submitted')throw Error('No transformed actor')
      await draw({...camera,debug:4})
      const pixels=await r.objectIds()
      let occupied=0
      for(const tag of pixels)if(tag===actor.tag)occupied++
      rows.push({tick:g.tick(),digest:g.digest(),state:status.play.state,world:actor.world,occupied})
    }
    const save=g.save()
    g.seek(ticks[1])
    const middle=g.digest()
    g.advance(ticks[2]-ticks[1])
    const end=g.digest()
    g.restore(save)
    return {rows,middle,end,restored:g.save()===save}
  },samples.map(s=>s.tick))
  for(const [i,s] of samples.entries()){
    const row=observed.rows[i]
    assert.equal(row.tick,s.tick)
    assert.equal(row.digest,s.digest)
    assert.deepEqual(row.state.sample,s.sample)
    assert.deepEqual(row.state.checked,[0,2,1])
    assert.deepEqual(row.world.slice(12,15),s.sample)
    assert(row.occupied>120,'Missing WebGPU coverage')
  }
  assert.equal(observed.middle,samples[1].digest)
  assert.equal(observed.end,samples[2].digest)
  assert(observed.restored)
  const result={browser:page.context().browser().version(),build,...observed}
  fs.writeFileSync(path.join(out,'browser.json'),JSON.stringify(result,null,2))
  console.log(JSON.stringify(result))
},{root,content:app,client:app,width:512,height:320,compact:true})
