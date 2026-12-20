// Run a sealed export across both player profiles and a headless film camera.
// The game and WebGPU client always come from the same verified build.
import {strict as check} from 'node:assert'
import path from 'node:path'
import {serve,openGPU,observe,initFixture} from '../runtime/harness.mjs'

export async function frames(folder,builds,exercise){
  const browser=await openGPU()
  const runs=[]
  try{
    for(const [name,receipt] of Object.entries(builds)){
      const root=path.join(folder,'game/.engine/builds',receipt.build)
      const server=await serve(root,{fixture:true})
      try{
        for(const profile of ['standard','compact','film']){
          const compact=profile==='compact',film=profile==='film'
          const width=compact?480:640,height=compact?272:368
          const page=await browser.newPage({viewport:{width,height}})
          const errors=observe(page)
          try{
            await page.goto(server.url)
            const info=await initFixture(page,{compact,width,height,scale:1,fixedProducts:receipt.fixedProducts,client:receipt.client,content:receipt.client})
            await page.evaluate(async({film,width,height})=>{
              await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
              g.reset(32,0)
              if(film){
                r.filmStart(2048)
                r.filmKey(g)
                for(let i=1;i<=5;i++){g.advance(1);r.filmKey(g)}
                g.seek(0)
              }
              globalThis.submit=(options={})=>{
                const camera={eye:[0,2.7,5],target:[0,.25,0],fov:47,scale:1,jitter:false,effects:false,
                              alpha:1,seconds:g.tick()/60,cut:true,...options}
                if(!r.draw(g,JSON.stringify(camera)))throw Error('frame submission failed')
              }
              globalThis.hdr=async(points)=>{
                if(!film)return JSON.parse(await r.resolvedSamples(JSON.stringify(points))).samples.map(s=>s.rgb)
                r.filmSample(1,true,false)
                const result=[]

                for(const [u,v] of points){
                  const pixels=await r.filmPixels(Math.min(Math.floor(v*height),height-1),1)
                  const rgb=new Float32Array(pixels.buffer,pixels.byteOffset+16*Math.min(Math.floor(u*width),width-1),3)
                  result.push(Array.from(rgb))
                }
                return result
              }
            },{film,width,height})
            const evidence=await exercise(page,{name,receipt,profile,film})
            check.deepEqual(errors,[])
            runs.push({name,profile,build:receipt.build,browser:browser.version(),adapter:info.adapter,width,height,...evidence})
            console.log(name,profile,receipt.build,'passed')
          }finally{await page.close()}
        }
      }finally{await server.close()}
    }
    return runs
  }finally{await browser.close()}
}
