// Compare local shader candidates on an unchanged sealed game.
// node tests/surface-study.mjs /path/to/build DIR TICK cameras.json original variant
// DIR/NAME contains WGSL fragments. Rebuild the player for release evidence.
import {serve,openGPU,observe,initFixture} from './harness.mjs'
import {readFile,writeFile,mkdir,readdir} from 'node:fs/promises'
import {join,resolve} from 'node:path'
import {createHash} from 'node:crypto'
import {strict as check} from 'node:assert'
const [root,dir,tick,source,...versions]=process.argv.slice(2)
const names=(await readdir(join(dir,versions[0]))).filter(n=>n.endsWith('.wgsl'))
const hash=b=>createHash('sha256').update(b).digest('hex')
const read=async k=>Object.fromEntries(await Promise.all(names.map(async n=>
   [n,await readFile(join(dir,k,n),'utf8')])))
const old=await read(versions[0]),cameras=JSON.parse(await readFile(source))
const compact=process.env.PROFILE==='compact',width=Number(process.env.W??960),height=Number(process.env.H??540)
const client='app-'+JSON.parse(await readFile(join(root,'manifest.json'))).build
const server=await serve(resolve(root),{fixture:true}),browser=await openGPU()
const output=join(dir,'study-'+(compact?'compact':'standard'))
await mkdir(output,{recursive:true})
const rows=[]
try{
 for(const key of versions){
    const page=await browser.newPage({viewport:{width,height}})
    const errors=observe(page),fragments=await read(key)
    await page.goto(server.url)
    await page.evaluate(({old,fragments})=>{
      const proto=GPUDevice.prototype,compile=proto.createShaderModule
      const applied=[]
      proto.createShaderModule=function(d){
        let code=d.code
        for(const [name,text] of Object.entries(old)){
          if(!code.includes(text))continue
          code=code.replace(text,()=>fragments[name])
          applied.push(name)
        }
        return compile.call(this,{...d,code})
      }
      window.restoreCompiler=()=>{proto.createShaderModule=compile;return applied}
    },{old,fragments})
    const {adapter}=await initFixture(page,{width,height,compact,scale:1,client,content:client})
    const run=await page.evaluate(async t=>{
       const applied=restoreCompiler()
       await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
       while(g.tick()<t){
         const now=g.tick()
         g.advance(Math.min(12,t-now))
         if(g.tick()===now)throw Error('Simulation stopped at '+now)
       }
       return {applied,tick:g.tick(),digest:g.digest()}
    },Number(tick))
    check.deepEqual([...new Set(run.applied)].sort(),names.slice().sort())
    if(rows.length)check.equal(rows[0].digest,run.digest)
    const images=[]
    for(const [i,cam] of cameras.entries()){
      const metrics=await page.evaluate(async cam=>{
        await draw({alpha:1,jitter:true,cut:true,clearGi:true,seconds:g.tick()/60,...cam},12)
        const [w,h]=JSON.parse(r.report()).internal
        const v=await r.linearPixels(0,0,w,h)
        if(!v.every(Number.isFinite))throw Error('Nonfinite HDR output')
        return {internal:[w,h],frame:r.frame_number(),digest:g.digest()}
      },cam)
      const file=key+'-'+i+'.png'
      const bytes=await page.screenshot({path:join(output,file)})
      images.push({file,sha256:hash(bytes),...metrics})
    }
    check.equal(errors.length,0)
    rows.push({...run,key,adapter,images,hashes:Object.fromEntries(names.map(k=>[k,hash(fragments[k])]))})
    await page.close()
 }
 await writeFile(join(output,'study.json'),JSON.stringify({client,width,height,compact,cameras,rows},null,2))
 console.log('Verified',client,versions,cameras.length,'cameras',rows[0].digest)
}finally{await browser.close();server.close()}
