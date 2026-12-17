// Measure proxy light visibility without engine instrumentation or shadow maps.
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from './harness.mjs'

const [folder] = process.argv.slice(2)
const game=JSON.parse(await readFile(join(folder,'author.json')))
const content='app-'+game.build
for(const compact of [false,true]){
  const profile=compact?'compact':'standard'
  const output=join(folder,'beam-'+profile)
  await mkdir(output,{recursive:true})
  const rows=[]
  await fixture(async(page,errors)=>{
    for(const [phase,tick] of [['clear',8],['distant',36],['blocked',66],['returned',96]]){
      const result=await page.evaluate(async tick=>{
        g.advance(tick-g.tick())
        const before=g.digest()
        const camera={eye:[0,4,10],target:[0,4,0],fov:40,jitter:false,alpha:1,scale:1,
                      effects:false,debug:1,seconds:g.tick()/60}
        await draw(camera,3)
        const info=JSON.parse(r.report())
        const [width,height]=info.internal
        const colors=await r.linearPixels((width>>1)-3,(height>>1)-3,6,6)
        const direct=[0,0,0]
        for(let i=0;i<colors.length;i++)direct[i%3]+=colors[i]/36
        if(g.digest()!==before)throw Error('Lighting changed the authoritative game')
        return {tick:g.tick(),digest:before,direct,maps:info.localShadows.requests}
      },tick)
      rows.push({phase,...result})
      check.equal(result.tick,tick)
      check.equal(result.maps,0)
      await page.screenshot({path:join(output,phase+'.png')})
    }
    check.deepEqual(errors,[])
  },{root:game.export,client:content,content,width:800,height:450,compact})
  await writeFile(join(output,'beam.json'),JSON.stringify({profile,build:game.build,rows},null,2))
  const [a,b,c,d]=rows.map(r=>r.direct[0])
  console.log(profile,{clear:a,distant:b,blocked:c,returned:d})
  check(b>.02,'An unoccluded receiver must receive measurable direct light')
  check(Math.abs(a-b)<b*.03,'Air inside the diagonal bounds cast a false shadow')
  check(c<b*.15,'The segmented occluder leaked through the beam')
  check(Math.abs(a-d)<.001,'Moving out of the light must recover the original illumination')
}
