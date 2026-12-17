// Film can replace the player's initial 2048 shadow targets before tick 0.
// This test catches retained old bind groups that appear valid in real time.
import {strict as check} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
import {fixture} from './harness.mjs'
const [,,folder]=process.argv
const receipt=JSON.parse(await readFile(path.join(folder,'author.json')))
const root=receipt.export,client='app-'+receipt.build
const data={build:receipt.build,tests:[]}
for(const size of [2048,4096]){
 await fixture(async(page,errors)=>{
   const samples=await page.evaluate(async size=>{
     await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
     r.filmStart(size)
     g.reset(32,0)
     for(let t=0;t<=96;t++){
       if(t)g.advance(1)
       r.filmKey(g)
     }
     const samples=[]
     for(const tick of [8,36,96,8]){
        g.seek(tick)
        const digest=g.digest()
        const camera={eye:[0,1.5,4],target:[0,1.5,-1],fov:48,jitter:false,alpha:1,scale:1,
                      effects:false,cut:true,seconds:tick/60}
        await draw(camera,4)
        r.filmSample(1,true,false)
        const stripe=await r.filmPixels(0,1)
        const data=new Float32Array(stripe.buffer,stripe.byteOffset,stripe.byteLength/4)
        const graph=JSON.parse(r.frame_graph())
        const image=graph.textures.find(x=>x.id==='shadowNear')
        if(g.digest()!==digest||g.tick()!==tick)throw Error('mismatched film tick')
        samples.push({tick,digest,extent:image.extent,visible:data[4],spot:data[5],radiance:Array.from(data.slice(0,3))})
     }
     return samples
   },size)
   console.log('sun / spot',size,samples.map(x=>[x.visible,x.spot]))
   data.tests.push({size,samples})
   await writeFile(path.join(folder,'film-lighting.json'),JSON.stringify(data,null,2)+'\n')
   for(const s of samples){
     check.deepEqual(s.extent,[size,size])
     check.equal(s.visible,s.tick===36?1:0)
     check.equal(s.spot,s.tick===36?1:0)
   }
   check.deepEqual(samples[0],samples.at(-1))
   check.deepEqual(errors,[])
 },{root,client,content:client,width:256,height:160})
}
console.log('Film passes at both shadow resolutions',receipt.build)
