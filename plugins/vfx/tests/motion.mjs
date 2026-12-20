import {fixture} from "../../../tests/runtime/harness.mjs"
import {readFile,writeFile} from "node:fs/promises"
import {join,resolve} from "node:path"
import assert from "node:assert/strict"
const [root,profile="standard"]=process.argv.slice(2)
const out=resolve(root)
const loadJson=async k=>JSON.parse(await readFile(join(out,k+".json")))
const [auth,native]=await Promise.all([loadJson("author"),loadJson("native")])
const proof={profile,build:auth.build,release:auth.release}
await fixture(async page=>{
    proof.browser=page.context().browser().version()
    const test=await page.evaluate(async ({seed,commits})=>{
        await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
        g.reset(seed,0)
        let saved
        const observed=[]
        for(const {tick,digest} of [...commits,commits[3]]){
            if(g.tick()>tick)g.restore(saved)
            while(g.tick()<tick){
                const old=g.tick()
                g.advance(Math.min(tick-old,6))
                if(old===g.tick())throw Error("Stalled "+old)
            }
            if(tick===6)saved=g.save()
            if(g.digest()!==digest)throw Error("Mismatched commit "+tick)
            await draw({eye:[0,1.25,3.45],target:[0,1.08,0],fov:48,alpha:1,jitter:false,
                seconds:tick/60,cut:true,clearGi:true,exposure:1})
            const readout=await r.extensionData("vfx","counters",0,0,384,1)
            const count=new Uint32Array(readout.buffer,readout.byteOffset,96)
            if(g.digest()!==digest||count[0]!==tick)throw Error("Presentation changed the timeline")
            observed.push({tick,digest,particles:count[16],frame:count[1]})
        }
        return {observed,device:JSON.parse(r.report()).device}
    },native)
    assert.deepEqual(test.observed.map(x=>x.particles),[8,8,8,8,0,0,8])
    await writeFile(join(out,profile+".json"),JSON.stringify({...proof,...test},null,2))
    console.log(profile,"matched six native commits, independent lookahead, expiry and restore")
},{root:auth.export,client:auth.client,content:auth.client,width:640,height:360,compact:profile==="compact"})
